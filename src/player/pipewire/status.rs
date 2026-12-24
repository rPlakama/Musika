//! Shared transport state between the decode worker, clock and Native façade.
//!
//! Everything here is plain atomics/mutexes plus one `eventfd`: the engine
//! thread polls that descriptor instead of re-reading the status, so a gapless
//! boundary, a stream error or a decoder lifecycle event wakes it immediately
//! (see `crate::player::engine`).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Debug, Clone, Default)]
pub(crate) struct Status {
    pub(crate) loading: bool,
    pub(crate) ended: bool,
    pub(crate) failed: Option<crate::player::PlaybackError>,
    pub(crate) position: f64,
    pub(crate) duration: f64,
    pub(crate) stream_size: u64,
    /// The worker's current decoder is seekable, so a pause can keep it alive
    /// instead of interrupting it and reopening the stream on resume.
    pub(crate) seekable: bool,
    /// The worker currently owns a decoder (live; a parked decoder is released
    /// and shows up as `false`).
    pub(crate) decoder_live: bool,
    /// A decoder opened since the last engine poll: `EngineEvent::Loaded`.
    pub(crate) loaded: bool,
}

/// PipeWire stream state as reported by the sink thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SinkState {
    #[default]
    Unconnected,
    Connecting,
    Paused,
    Streaming,
    Error,
}

impl SinkState {
    pub(crate) fn is_failed(self) -> bool {
        self == Self::Error
    }
}

/// Last stream status plus the error text of the most recent failure.
#[derive(Debug, Clone, Default)]
pub(crate) struct SinkStatus {
    pub(crate) state: SinkState,
    pub(crate) error: Option<String>,
}

pub(crate) struct Shared {
    pub(crate) status: Mutex<Status>,
    /// Absolute sink frame at which the current track started.
    pub(crate) clock_start: AtomicU64,
    /// Bumped whenever a reset/flush changes the ring's frame timeline (seek,
    /// load, sink rebuild). The playback service drops hardware-clock deltas
    /// that cross an epoch instead of correcting the playhead backwards.
    clock_epoch: AtomicU64,
    /// A decoder restarted from 0 because the stream is not seekable; the core
    /// must re-anchor the displayed position instead of showing the target.
    position_reset: Mutex<Option<f64>>,
    /// Displayed position at `clock_start` (nonzero after a seek).
    pub(crate) clock_origin: Mutex<f64>,
    /// Absolute ring frame where the next gapless track begins.
    pub(crate) boundary_frame: AtomicU64,
    /// Ring epoch in which `boundary_frame` was armed.
    pub(crate) boundary_epoch: AtomicU64,
    pub(crate) boundary_active: AtomicBool,
    pub(crate) boundary_duration: Mutex<f64>,
    /// Position (seconds) the gapless next track starts at (0.0 for gapless).
    pub(crate) boundary_origin: Mutex<f64>,
    pub(crate) boundary_stream_size: AtomicU64,
    /// Generation used to abort stale decoders.
    pub(crate) generation: AtomicU64,
    /// Interrupt flag of the decoder currently owned by the worker.
    pub(crate) current_stop: Mutex<Option<std::sync::Arc<AtomicBool>>>,
    /// The current decoder reached EOF; the sink may still be playing the
    /// final buffered frames. The engine turns this into `Ended` only after the
    /// sink drains, so a short track is never cut off.
    pub(crate) decode_done: AtomicBool,
    /// Lock-free mirror of `Status::decoder_live` so the RT audio callback can
    /// detect mid-track underruns without taking a mutex.
    pub(crate) decoder_live: AtomicBool,
    /// First PCM written for the current load (`EngineEvent::FirstPcm`).
    pub(crate) first_pcm: AtomicBool,
    /// Last PipeWire stream status.
    pub(crate) sink: Mutex<SinkStatus>,
    /// Bumped by every stream status change; the engine compares it with
    /// `sink_seen` to consume each transition exactly once.
    pub(crate) sink_seq: AtomicU64,
    pub(crate) sink_seen: AtomicU64,
    /// ReplayGain normalization mode (`Normalization::code`).
    pub(crate) normalization: AtomicU32,
    /// Forced output sample rate (`0` = native decoder rate).
    pub(crate) fixed_rate: AtomicU32,
    /// Best-effort bit-perfect: bypass EQ/ReplayGain/fixed-rate resampling.
    pub(crate) bit_perfect: AtomicBool,
    /// Active EQ profile; the worker recompiles when `eq_epoch` changes.
    pub(crate) eq: Mutex<Option<Arc<crate::eq::EqProfile>>>,
    pub(crate) eq_epoch: AtomicU64,
    /// A selected output node vanished from the registry. The sink loop
    /// clears its target and records the dead node so the engine can tell the
    /// service to persist follow-default; playback already continues on the
    /// graph's default sink.
    output_fallback: Mutex<Option<String>>,
    /// Sticky copy of the most recent sink failure. `sink` holds only the
    /// latest state; a fast Error → Connecting/Streaming transition must not
    /// erase the failure before the engine polls it.
    sink_error: Mutex<Option<String>>,
    /// Engine wakeup, written from the RT process callback (gapless boundary),
    /// the sink loop thread (stream status) and the decode worker (lifecycle).
    wake_fd: libc::c_int,
}

impl Shared {
    pub(crate) fn new() -> Self {
        // The wakeup descriptor is best-effort: if `eventfd` fails the engine
        // still pumps on its timeout, so playback stays correct (only latency
        // degrades). `poll(2)` ignores a negative descriptor.
        //
        // SAFETY: `eventfd` has no Rust-side preconditions; it creates a new
        // kernel eventfd and returns a descriptor (or -1). A successful
        // descriptor is owned by `Shared` and closed exactly once by `Drop`; a
        // failed one is stored as -1 and never dereferenced or written to
        // because every user checks for that first.
        let wake_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        let loaded = Status {
            loaded: false,
            ..Status::default()
        };
        Self {
            status: Mutex::new(loaded),
            clock_start: AtomicU64::new(0),
            clock_epoch: AtomicU64::new(0),
            position_reset: Mutex::new(None),
            clock_origin: Mutex::new(0.0),
            boundary_frame: AtomicU64::new(0),
            boundary_epoch: AtomicU64::new(0),
            boundary_active: AtomicBool::new(false),
            boundary_duration: Mutex::new(0.0),
            boundary_origin: Mutex::new(0.0),
            boundary_stream_size: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            current_stop: Mutex::new(None),
            decode_done: AtomicBool::new(false),
            decoder_live: AtomicBool::new(false),
            first_pcm: AtomicBool::new(false),
            sink: Mutex::new(SinkStatus::default()),
            sink_seq: AtomicU64::new(0),
            sink_seen: AtomicU64::new(0),
            normalization: AtomicU32::new(0),
            fixed_rate: AtomicU32::new(0),
            bit_perfect: AtomicBool::new(false),
            eq: Mutex::new(None),
            eq_epoch: AtomicU64::new(0),
            output_fallback: Mutex::new(None),
            sink_error: Mutex::new(None),
            wake_fd: if wake_fd < 0 { -1 } else { wake_fd },
        }
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// File descriptor the engine can `poll`; `-1` when the eventfd failed.
    pub(crate) fn wake_fd(&self) -> libc::c_int {
        self.wake_fd
    }

    /// Records a vanished selected output node and wakes the engine. The sink
    /// loop has already dropped its target; this is notification only.
    pub(crate) fn set_output_fallback(&self, target: String) {
        *self
            .output_fallback
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(target);
        self.signal();
    }

    pub(crate) fn take_output_fallback(&self) -> Option<String> {
        self.output_fallback
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Whether the RT audio callback may hold playback in buffering state when
    /// the ring drains completely (live decoder that has not reached EOF).
    /// Lock-free so it is safe on the RT audio thread.
    pub(crate) fn can_rebuffer(&self) -> bool {
        self.decoder_live.load(Ordering::Acquire) && !self.decode_done.load(Ordering::Acquire)
    }

    /// Wakes the engine thread. Safe to call from the RT process callback: it
    /// is a non-blocking 8-byte write with no allocation and no locks.
    pub(crate) fn signal(&self) {
        if self.wake_fd < 0 {
            return;
        }
        let one = 1u64;
        // SAFETY: `wake_fd` is the eventfd owned by this `Shared` and is
        // non-negative on this path (checked above); it is closed only in
        // `Drop`, which runs after the last `Arc<Shared>` clone is gone. `one`
        // is a live 8-byte `u64` and the requested size matches it. This is
        // called from the RT process callback, the sink loop and the decode
        // worker: all write the same fd, which the kernel serialises, and
        // `EFD_NONBLOCK` keeps the call from blocking the RT thread.
        unsafe {
            _ = libc::write(
                self.wake_fd,
                &one as *const u64 as *const libc::c_void,
                std::mem::size_of::<u64>(),
            );
        }
    }

    /// Drains a pending wakeup (the eventfd counter is coalesced).
    pub(crate) fn drain_wake(&self) {
        if self.wake_fd < 0 {
            return;
        }
        let mut value = 0u64;
        // SAFETY: `wake_fd` is non-negative (checked above) and owned by this
        // `Shared`, which keeps it open until `Drop`; `value` is a live 8-byte
        // `u64` used as eventfd's read buffer. The read is non-blocking and an
        // empty counter is intentionally ignored.
        unsafe {
            _ = libc::read(
                self.wake_fd,
                &mut value as *mut u64 as *mut libc::c_void,
                std::mem::size_of::<u64>(),
            );
        }
    }

    /// Forces the decoder to resample to `rate` (`None` = native source rate).
    pub(crate) fn set_fixed_rate(&self, rate: Option<u32>) {
        self.fixed_rate.store(
            rate.filter(|rate| *rate > 0).unwrap_or(0),
            Ordering::Release,
        );
        self.signal();
    }

    pub(crate) fn fixed_rate(&self) -> Option<u32> {
        let rate = self.fixed_rate.load(Ordering::Acquire);
        (rate > 0).then_some(rate)
    }

    /// The pipeline rate override the decoder should use: fixed-rate
    /// resampling is bypassed in bit-perfect mode.
    pub(crate) fn pipeline_rate_override(&self) -> Option<u32> {
        if self.bit_perfect.load(Ordering::Acquire) {
            None
        } else {
            self.fixed_rate()
        }
    }

    pub(crate) fn set_bit_perfect(&self, enabled: bool) {
        self.bit_perfect.store(enabled, Ordering::Release);
        self.signal();
    }

    /// Installs/replaces the EQ profile and wakes the worker so the new chain
    /// is compiled before the next PCM block.
    pub(crate) fn set_eq(&self, profile: Option<Arc<crate::eq::EqProfile>>) {
        *self.eq.lock().unwrap_or_else(PoisonError::into_inner) = profile;
        self.eq_epoch.fetch_add(1, Ordering::AcqRel);
        self.signal();
    }

    pub(crate) fn eq_snapshot(&self) -> (u64, Option<Arc<crate::eq::EqProfile>>) {
        let epoch = self.eq_epoch.load(Ordering::Acquire);
        let profile = self
            .eq
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        (epoch, profile)
    }

    /// True when the armed gapless boundary has crossed into the audible
    /// timeline. `epoch` is the sink's ring epoch and `read_frames` its
    /// absolute frame read counter (both in ring frame space).
    ///
    /// The epoch check ignores a marker armed before a `reset()`; the
    /// `boundary_active` check ignores one disarmed by a seek/flush (P-01).
    pub(crate) fn boundary_reached(&self, epoch: u64, read_frames: u64) -> bool {
        if !self.boundary_active.load(Ordering::Acquire) {
            return false;
        }
        if epoch != self.boundary_epoch.load(Ordering::Acquire) {
            return false;
        }
        read_frames >= self.boundary_frame.load(Ordering::Acquire)
    }

    /// Clears an armed gapless boundary.
    ///
    /// A seek or a format change discards the frames the boundary frame was
    /// measured in, so the marker has no meaning afterwards: keeping it armed
    /// would fire a spurious `Boundary` when the read counter reaches it in
    /// the new timeline. `reset()` is already covered by the epoch guard; a
    /// `flush()` keeps the epoch, so callers must disarm explicitly.
    pub(crate) fn disarm_boundary(&self) {
        self.boundary_active.store(false, Ordering::Release);
    }

    /// Starts a new hardware-clock epoch: old `played_frames` deltas no longer
    /// describe the current audio timeline (seek/load/flush/rebuild).
    pub(crate) fn bump_clock_epoch(&self) {
        self.clock_epoch.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn clock_epoch(&self) -> u64 {
        self.clock_epoch.load(Ordering::Acquire)
    }

    /// Records that the decoder restarted at `position` because the stream
    /// cannot seek; the engine converts this into `EngineEvent::PositionReset`.
    pub(crate) fn request_position_reset(&self, position: f64) {
        *self
            .position_reset
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(position.max(0.0));
    }

    pub(crate) fn take_position_reset(&self) -> Option<f64> {
        self.position_reset
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }

    pub(crate) fn set_sink_state(&self, state: SinkState, error: Option<String>) {
        if state.is_failed() {
            let message = error
                .clone()
                .unwrap_or_else(|| "Audio output stopped".to_string());
            *self
                .sink_error
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(message);
        }
        {
            let mut sink = self.sink.lock().unwrap_or_else(PoisonError::into_inner);
            sink.state = state;
            if error.is_some() {
                sink.error = error;
            } else if !state.is_failed() {
                sink.error = None;
            }
        }
        self.sink_seq.fetch_add(1, Ordering::AcqRel);
        self.signal();
    }

    pub(crate) fn take_sink_error(&self) -> Option<String> {
        self.sink_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        if self.wake_fd >= 0 {
            // SAFETY: `wake_fd` was created by `eventfd` in `Shared::new` and
            // is non-negative on this path; `Drop` runs exactly once, when the
            // last `Arc<Shared>` is dropped, after which no clone can use it.
            // Failing to close is intentionally ignored and there is no other
            // owner that could close the same descriptor.
            unsafe {
                _ = libc::close(self.wake_fd);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::pipewire::ring::Ring;

    #[test]
    fn boundary_reached_requires_armed_epoch_and_crossed_frame() {
        let shared = Shared::new();
        shared.boundary_frame.store(500, Ordering::Release);
        shared.boundary_epoch.store(7, Ordering::Release);
        assert!(!shared.boundary_reached(7, 499), "not crossed yet");
        shared.boundary_active.store(true, Ordering::Release);
        assert!(!shared.boundary_reached(8, 500), "stale epoch after reset");
        assert!(shared.boundary_reached(7, 500), "armed and crossed");
        shared.boundary_active.store(false, Ordering::Release);
        assert!(!shared.boundary_reached(7, 600), "disarmed marker");
    }

    #[test]
    fn flush_disarms_armed_boundary_before_read_counter_crosses_it() {
        // A seek flushes queued frames and moves the read counter; an armed
        // boundary measured in the old timeline must not fire afterwards
        // (P-01). `Ring::flush` keeps the epoch, so the explicit disarm is the
        // only guard.
        let shared = Shared::new();
        let ring = Ring::new().expect("ring");
        shared.boundary_epoch.store(ring.epoch(), Ordering::Release);
        shared
            .boundary_frame
            .store(ring.written_frames(), Ordering::Release);
        shared.boundary_active.store(true, Ordering::Release);
        shared.disarm_boundary();
        // Simulate the read counter jumping past the stale marker on flush.
        assert!(!shared.boundary_reached(ring.epoch(), u64::MAX));
    }

    #[test]
    fn sink_failure_stays_pending_across_a_fast_recovery_transition() {
        let shared = Shared::new();
        shared.set_sink_state(SinkState::Error, Some("stream lost".to_string()));
        shared.set_sink_state(SinkState::Streaming, None);
        assert_eq!(shared.take_sink_error().as_deref(), Some("stream lost"));
        assert_eq!(shared.take_sink_error(), None);
    }
}
