// Musika — a keyboard-driven music player.
// Copyright (C) 2026 rPlakama <rPlakama@proton.me>
//
// This program is free software; you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation; either version 2 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program; if not, see <https://www.gnu.org/licenses/>.

//! Event-driven playback engine thread over [`Native`].
//!
//! One std thread owns the native transport (sink + decode/preload workers)
//! and a `std::sync::mpsc` command channel. It never polls the position: it
//! sleeps on an `eventfd` that the sink's RT callback writes on a gapless
//! boundary, the sink loop thread writes on a stream state change and the
//! decode worker writes on a decoder lifecycle event. The timeouts (10 ms
//! while playing/loading, 1 s idle) are a safety net, not the transport clock.
//!
//! The engine is deliberately dumb: it applies [`AudioCommand`]s to the
//! transport and reports [`EngineEvent`]s. Queue policy lives in
//! [`crate::player::core::PlaybackCore`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::Normalization;
use super::pipewire::{Native, SinkState};

/// Wake cadence while audible or loading: fast enough that a boundary or a
/// drained ring is handled within one audio period.
const ACTIVE_WAIT: Duration = Duration::from_millis(10);
/// Safety-net wake cadence while paused/stopped. Real work is event-driven:
/// the command eventfd and the shared transport eventfd wake the poll, so this
/// timeout only bounds a missed wake; it is not the transport clock.
const IDLE_WAIT: Duration = Duration::from_secs(1);

/// Transport commands the playback core emits for the engine.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum AudioCommand {
    Load {
        url: String,
        next_url: Option<String>,
        paused: bool,
        generation: u64,
    },
    SetNextUrl(Option<String>),
    Pause,
    Resume,
    Seek(f64),
    /// 0..=100 UI scale.
    SetVolume(f64),
    SetMuted(bool),
    /// ReplayGain loudness normalization mode.
    SetNormalization(Normalization),
    /// Retarget the output stream to a PipeWire sink (`None` = default).
    SetOutputTarget(Option<String>),
    /// Install/replace the EQ profile (`None` = bypass).
    SetEq(Option<Arc<crate::eq::EqProfile>>),
    SetExclusive(bool),
    SetBitPerfect(bool),
    /// Force a fixed output sample rate (`None` = native rate).
    SetSampleRate(Option<u32>),
    Stop,
}

/// Transport/decoder events the engine reports to the playback core.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum EngineEvent {
    /// First PCM of the current load was written to the ring.
    FirstPcm,
    /// A decoder opened: duration/stream size/seekability are known.
    Loaded {
        duration: f64,
        stream_size: u64,
        seekable: bool,
    },
    /// The gapless boundary was crossed: the next track is audible now.
    Boundary {
        duration: f64,
        stream_size: u64,
        /// Start position in the next track (0.0 for gapless).
        position: f64,
    },
    /// Decoder EOF and the sink drained the ring: advance the queue.
    Ended,
    /// Track/decoder failure: retry or advance depending on the kind.
    Failed { error: crate::player::PlaybackError },
    /// PipeWire/ALSA stream failure: recover the engine, do NOT advance.
    SinkFailed { message: String },
    /// The sink recovered in place; the service clears its failure streak.
    SinkRecovered,
    /// The selected output node disappeared from the PipeWire registry. The
    /// sink is already using the graph default; the service must persist
    /// follow-default instead of retrying the dead target.
    OutputFallback { target: String },
    /// The loading heuristic fired; emit once per load.
    LoadingCleared,
    /// The ring entered (`true`) or exited (`false`) pre-/re-buffering hold.
    Buffering(bool),
    /// The decoder had to restart at `position` (non-seekable stream), so the
    /// core must re-anchor the playhead instead of trusting the seek target.
    PositionReset { position: f64 },
}

/// Cheap transport clock read by the service (MPRIS/diagnostics).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct EngineClock {
    pub played_frames: u64,
    pub buffered_frames: u64,
    pub underruns: u64,
    pub sample_rate: u32,
    pub loading: bool,
    /// Hardware-clock epoch: changes on seek/load/flush/rebuild, so consumers
    /// discard `played_frames` deltas that span a timeline reset.
    pub epoch: u64,
}

#[derive(Debug, Default)]
struct ClockState {
    played_frames: AtomicU64,
    buffered_frames: AtomicU64,
    underruns: AtomicU64,
    sample_rate: AtomicU32,
    loading: AtomicBool,
    epoch: AtomicU64,
}

/// Handle to the engine thread. Dropping it shuts the engine down.
pub(crate) struct Engine {
    commands: Option<Sender<AudioCommand>>,
    clock: Arc<ClockState>,
    wake_fd: libc::c_int,
    join: Option<JoinHandle<()>>,
}

/// Callback the transport uses to report events to the playback service.
///
/// A callback (instead of a forwarding thread) sends `EngineEvent`s straight
/// into the service channel: the sender is thread-safe and per-producer order
/// is preserved.
pub(crate) type EventSink = Arc<dyn Fn(EngineEvent) -> bool + Send + Sync>;

impl Engine {
    /// `Err` when there is no usable audio transport; never panics.
    pub(crate) fn new(events: EventSink) -> Result<Self, String> {
        // Reuse the transport created by the startup warm-up
        // (`entry::init_backend` calls `player::warm_native`). Waiting for an
        // in-flight warm-up avoids racing it; if persisted settings changed
        // the backend/device, drop the warm transport before opening a fresh
        // one so only one transport is active afterwards.
        let native = match take_warm_transport() {
            Some(Ok(native)) if native.matches_current_settings() => native,
            Some(Ok(stale)) => {
                drop(stale);
                Native::new().map_err(|error| format!("cannot start the audio engine: {error}"))?
            }
            // The warm-up ran before persisted settings were restored, or it
            // failed then; retry with the current backend/device selection.
            Some(Err(_)) | None => {
                Native::new().map_err(|error| format!("cannot start the audio engine: {error}"))?
            }
        };
        let (command_tx, command_rx) = mpsc::channel::<AudioCommand>();
        let clock = Arc::new(ClockState::default());
        // SAFETY: `eventfd` has no Rust-side preconditions: it creates a new
        // kernel eventfd and returns a descriptor (or -1). The descriptor is
        // owned by the resulting `Engine` and closed exactly once by
        // `close_fd`, either on the spawn-error path below or in `Drop`.
        let wake_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        let thread_wake = if wake_fd < 0 { -1 } else { wake_fd };
        let thread_clock = Arc::clone(&clock);
        let join = match thread::Builder::new()
            .name("musika-engine".to_string())
            .spawn(move || engine_thread(native, command_rx, events, thread_clock, thread_wake))
        {
            Ok(join) => join,
            Err(error) => {
                close_fd(wake_fd);
                return Err(format!("cannot start the engine thread: {error}"));
            }
        };
        Ok(Self {
            commands: Some(command_tx),
            clock,
            wake_fd: if wake_fd < 0 { -1 } else { wake_fd },
            join: Some(join),
        })
    }

    /// Queues a transport command. Never blocks.
    pub(crate) fn send(&self, command: AudioCommand) {
        let Some(commands) = self.commands.as_ref() else {
            return;
        };
        _ = commands.send(command);
        self.signal();
    }

    /// Last pumped transport counters. While paused these are frozen at the
    /// last pump (nothing advances), so they are stable to sample.
    pub(crate) fn clock(&self) -> EngineClock {
        EngineClock {
            played_frames: self.clock.played_frames.load(Ordering::Relaxed),
            buffered_frames: self.clock.buffered_frames.load(Ordering::Relaxed),
            underruns: self.clock.underruns.load(Ordering::Relaxed),
            sample_rate: self.clock.sample_rate.load(Ordering::Relaxed),
            loading: self.clock.loading.load(Ordering::Relaxed),
            epoch: self.clock.epoch.load(Ordering::Relaxed),
        }
    }

    /// Stops the thread and releases the audio stream (joins every thread).
    pub(crate) fn shutdown(self) {
        drop(self);
    }

    fn signal(&self) {
        signal_fd(self.wake_fd);
    }
}

/// Takes the startup warm-up transport, waiting while it is still connecting.
///
/// `None` means no warm-up was started (a direct `Native::new` is then the only
/// transport). `Some(Err(..))` means the warm-up failed; the engine retries
/// with the now-restored settings.
fn take_warm_transport() -> Option<Result<Native, String>> {
    if let Some(result) = crate::player::take_warm_native() {
        return Some(result);
    }
    if !crate::player::warm_native_pending() {
        return None;
    }
    // The warm-up thread is bounded by the sink's connect timeout.
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    while std::time::Instant::now() < deadline {
        if let Some(result) = crate::player::take_warm_native() {
            return Some(result);
        }
        if !crate::player::warm_native_pending() {
            return crate::player::take_warm_native();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    None
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Closing the command channel makes the thread break out of its loop;
        // the wakeup cuts the current `poll` short so shutdown is bounded.
        drop(self.commands.take());
        self.signal();
        if let Some(join) = self.join.take() {
            _ = join.join();
        }
        close_fd(self.wake_fd);
    }
}

fn engine_thread(
    native: Native,
    commands: Receiver<AudioCommand>,
    events: EventSink,
    clock: Arc<ClockState>,
    wake_fd: libc::c_int,
) {
    let shared_fd = native.wake_fd();
    let mut paused = true;
    let mut sink_failed = false;
    let mut was_buffering = false;
    loop {
        let timeout = if !paused || native.loading() {
            ACTIVE_WAIT
        } else {
            IDLE_WAIT
        };
        wait(wake_fd, shared_fd, timeout);
        // Both descriptors are level-triggered eventfds; drain them so the next
        // `poll` blocks instead of spinning.
        drain_fd(wake_fd);
        native.drain_wake();

        let mut disconnected = false;
        loop {
            match commands.try_recv() {
                Ok(command) => apply_command(&native, command, &mut paused),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected {
            break;
        }

        if !pump(
            &native,
            events.as_ref(),
            &paused,
            &mut sink_failed,
            &mut was_buffering,
        ) {
            break;
        }

        clock
            .played_frames
            .store(native.played_frames(), Ordering::Relaxed);
        clock
            .buffered_frames
            .store(native.buffered_frames(), Ordering::Relaxed);
        clock.underruns.store(native.underruns(), Ordering::Relaxed);
        clock.sample_rate.store(native.rate(), Ordering::Relaxed);
        clock.loading.store(native.loading(), Ordering::Relaxed);
        clock.epoch.store(native.clock_epoch(), Ordering::Relaxed);
    }
}

/// Applies one transport command. `paused` mirrors the transport so the wait
/// cadence and the loading heuristic stay honest.
fn apply_command(native: &Native, command: AudioCommand, paused: &mut bool) {
    match command {
        AudioCommand::Load {
            url,
            next_url,
            paused: load_paused,
            generation,
        } => {
            native.load_with_next_generation(&url, next_url, load_paused, generation);
            *paused = load_paused;
        }
        AudioCommand::SetNextUrl(next_url) => native.set_next_url(next_url),
        AudioCommand::Pause => {
            native.set_paused(true);
            *paused = true;
        }
        AudioCommand::Resume => {
            native.set_paused(false);
            *paused = false;
        }
        AudioCommand::Seek(seconds) => native.seek_to(seconds),
        AudioCommand::SetVolume(volume) => {
            // Volume/mute are ring atomics plus a loop-thread stream control,
            // so they apply while paused too.
            native.set_volume(volume);
        }
        AudioCommand::SetMuted(muted) => native.set_muted(muted),
        AudioCommand::SetNormalization(mode) => native.set_normalization(mode),
        AudioCommand::SetOutputTarget(target) => {
            if let Err(error) = native.set_output_target(crate::player::pipewire_target(target)) {
                crate::debug_log!("pipewire: cannot change output device: {error}");
            }
        }
        AudioCommand::SetEq(profile) => native.set_eq(profile),
        AudioCommand::SetExclusive(exclusive) => {
            if let Err(error) = native.set_exclusive(exclusive) {
                crate::debug_log!("pipewire: cannot change exclusive mode: {error}");
            }
        }
        AudioCommand::SetBitPerfect(enabled) => native.set_bit_perfect(enabled),
        AudioCommand::SetSampleRate(rate) => native.set_sample_rate(rate),
        AudioCommand::Stop => {
            native.stop();
            *paused = true;
        }
    }
}

/// Drains the native transport into events. Returns `false` when the event
/// receiver closed (the engine must end).
fn pump(
    native: &Native,
    events: &(dyn Fn(EngineEvent) -> bool + Send + Sync),
    paused: &bool,
    sink_failed: &mut bool,
    was_buffering: &mut bool,
) -> bool {
    let emit = |event: EngineEvent| -> bool { events(event) };

    if let Some((duration, stream_size, position)) = native.take_boundary_event()
        && !emit(EngineEvent::Boundary {
            duration,
            stream_size,
            position,
        })
    {
        return false;
    }
    if let Some((duration, stream_size, seekable)) = native.take_loaded()
        && !emit(EngineEvent::Loaded {
            duration,
            stream_size,
            seekable,
        })
    {
        return false;
    }
    if let Some(position) = native.take_position_reset()
        && !emit(EngineEvent::PositionReset { position })
    {
        return false;
    }
    if native.take_first_pcm() && !emit(EngineEvent::FirstPcm) {
        return false;
    }
    if let Some(error) = native.take_failed()
        && !emit(EngineEvent::Failed { error })
    {
        return false;
    }
    if !*paused && native.take_ended() && !emit(EngineEvent::Ended) {
        return false;
    }
    if let Some(target) = native.take_output_fallback()
        && !emit(EngineEvent::OutputFallback { target })
    {
        return false;
    }
    let mut reported_error = false;
    if let Some(message) = native.take_sink_error() {
        reported_error = true;
        *sink_failed = true;
        if !emit(EngineEvent::SinkFailed { message }) {
            return false;
        }
    }
    if let Some(status) = native.take_sink_transition() {
        if status.state == SinkState::Error {
            if !reported_error && !*sink_failed {
                *sink_failed = true;
                let message = status
                    .error
                    .unwrap_or_else(|| "Audio output stopped".to_string());
                if !emit(EngineEvent::SinkFailed { message }) {
                    return false;
                }
            }
        } else if *sink_failed && !reported_error {
            // A rebuilt or auto-reconnected stream is live again. The service
            // replays the current row (`CoreCommand::Recover`).
            *sink_failed = false;
            if !emit(EngineEvent::SinkRecovered) {
                return false;
            }
        }
    }
    let is_buffering = !*paused && native.buffering();
    if is_buffering != *was_buffering {
        *was_buffering = is_buffering;
        if !emit(EngineEvent::Buffering(is_buffering)) {
            return false;
        }
    }
    // The loading heuristic lives in `Native`; the engine emits the transition
    // once per load.
    if native.loading_clear(!*paused) && !emit(EngineEvent::LoadingCleared) {
        return false;
    }
    true
}

/// Blocks until a command fd, a shared wake fd or the timeout fires.
fn wait(command_fd: libc::c_int, shared_fd: libc::c_int, timeout: Duration) {
    let mut fds = [
        libc::pollfd {
            fd: command_fd,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: shared_fd,
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let millis = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: `fds` is a valid array of two `pollfd`s for the duration of the
    // call; a negative descriptor is ignored by `poll(2)`.
    unsafe {
        _ = libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, millis);
    }
}

fn signal_fd(fd: libc::c_int) {
    if fd < 0 {
        return;
    }
    let one = 1u64;
    // SAFETY: `fd` is the eventfd owned by `Engine` and it is closed only when
    // the engine is dropped, so it cannot be closed while a signal is in
    // flight from the engine thread or its command senders. `one` is a live
    // `u64` and the requested length matches it; the descriptor was created
    // with `EFD_NONBLOCK`, so the write cannot block.
    unsafe {
        _ = libc::write(
            fd,
            &one as *const u64 as *const libc::c_void,
            std::mem::size_of::<u64>(),
        );
    }
}

fn drain_fd(fd: libc::c_int) {
    if fd < 0 {
        return;
    }
    let mut value = 0u64;
    // SAFETY: `fd` is the engine's owned eventfd (still open; only `Drop`
    // closes it) and `value` is a live `u64` used as the 8-byte output buffer
    // eventfd expects. The descriptor is non-blocking, and an empty counter is
    // reported as an error that is intentionally ignored.
    unsafe {
        _ = libc::read(
            fd,
            &mut value as *mut u64 as *mut libc::c_void,
            std::mem::size_of::<u64>(),
        );
    }
}

fn close_fd(fd: libc::c_int) {
    if fd < 0 {
        return;
    }
    // SAFETY: `fd` is a valid open descriptor owned by the engine; the caller
    // closes it exactly once (the `Engine::new` spawn-error path or
    // `Engine::drop`, never both), and no other code uses it afterwards.
    unsafe {
        _ = libc::close(fd);
    }
}
