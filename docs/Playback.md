# Playback engine

Musika's playback path is an in-house, in-process Rust engine. There is no
external player process and no MPV/JSON IPC layer: the headless core owns the
queue policy, decode/preload workers, PCM ring, DSP, output sinks, clock and
recovery events. The only non-Rust code reached from this path is the system
audio/codec libraries linked through Rust bindings: `libpipewire` (with the SPA
client support plugins), `libasound` for the optional direct ALSA backend, and
FFmpeg's `libavformat`/`libavcodec`/`libswresample` for demuxing, decoding and
format conversion.

## Modules

| Module | Responsibility |
| --- | --- |
| `src/player.rs` | shared queue/transport/output vocabulary (`Track`, `Repeat`, `Normalization`, `State`, `OutputDevice`), PipeWire target normalization and startup warm-up |
| `src/player/core.rs` | `PlaybackCore`: pure, deterministic queue/transport policy (`CoreCommand` → `Outcome`, `EngineEvent` → update) |
| `src/player/error.rs` | `PlaybackError` / `ErrorKind` / `ErrorStage`: structured error classification for retry/offline/advance decisions |
| `src/player/engine.rs` | `Engine`: event-driven std thread polling its command `eventfd` and the transport's shared wake `eventfd` |
| `src/player/pipewire.rs` | module root for the in-house transport |
| `src/player/pipewire/native.rs` | blocking `Native` facade over sink + worker + sink-driven clock, event accessors and wake descriptor |
| `src/player/pipewire/status.rs` | shared status/clock/boundary/EQ/eventfd state between the workers, sink and engine |
| `src/player/pipewire/ring.rs` | lock-free SPSC interleaved-F32 stereo ring, rate-scaled capacity, buffering hold, fades and RT gain fallback |
| `src/player/pipewire/decode.rs` | FFmpeg demux/decode/resample to F32 stereo at the track's native rate (capped at 192 kHz), seek trimming, stream-size/seekability, ReplayGain tags, DSD rejection |
| `src/player/pipewire/worker.rs` | long-lived decode and preload workers, prebuffer/rebuffer watermarks, gapless handoff, ReplayGain and EQ application |
| `src/player/pipewire/sink.rs` | PipeWire main-loop thread, RT process callback, per-track rate negotiation, node volume/mute, target/exclusive changes |
| `src/player/pipewire/alsa.rs` | optional direct ALSA sink (feature `alsa-backend`) |
| `src/player/pipewire/devices.rs` | PipeWire `Audio/Sink` enumeration for the output picker |
| `src/eq.rs` | Equalizer APO parser/loader and the in-engine `EqRuntime` biquad DSP chain |
| `src/daemon/playback.rs` | `PlaybackService`: retries, offline recovery, EQ profile selection, output settings, clock reconciliation and sink rebuilds |

## Architecture & data flow

```text
PlaybackCore ─► AudioCommand ─► Engine (poll thread: command eventfd + shared wake eventfd)
                                    │
                                    ▼
                                Native (blocking façade)
                                 ├─ Worker thread(s) ─► FFmpeg Decoder ─► lock-free Ring (F32 stereo)
                                 │       preload worker for the next row
                                 │       ReplayGain + EqRuntime DSP before ring write
                                 └─ PcmSink
                                       ├─ PipeWire main-loop thread + RT process callback ─► DAC
                                       └─ ALSA sink thread (feature `alsa-backend`) ─────► DAC
                                    │
                                    └── EngineEvent (Loaded, FirstPcm, Boundary, Ended, Failed,
                                                     SinkFailed, SinkRecovered, OutputFallback,
                                                     LoadingCleared, Buffering, PositionReset)
```

- **One engine thread**: the playback service sends `AudioCommand`s over a
  channel and wakes the engine through an `eventfd`. The engine also polls the
  shared transport `eventfd`, which the decode worker, sink loop and RT
  callback write for lifecycle, boundary and stream state changes. Poll
  timeouts (10 ms active, 1 s idle) are a safety net, not a transport clock.
- **No per-track process or thread**: the worker and preload worker live for
  the transport; the sink lives for the engine. Volume/mute and DSP are applied
  in-process and the published clock is driven by frames the sink actually
  consumed.
- **Gapless boundary**: when the current decoder reaches EOF and a preloaded
  decoder is ready, the worker swaps decoders without flushing the ring and
  records the absolute ring frame where the next row starts. The engine emits
  `Boundary` only after the sink's read counter crosses that frame, so index
  and playhead stay aligned with audible output. A rate change waits for the
  queued old-rate frames to drain before renegotiating the graph.
- **Recovery**: a PipeWire stream `Error` becomes `SinkFailed`. The playback
  service drops and rebuilds the engine and sends `CoreCommand::Recover`, which
  reloads the current row at the same playhead instead of skipping it.
  `SinkRecovered` clears the service's consecutive sink-failure counter when a
  rebuilt/reconnected sink comes back healthy. A vanished selected PipeWire
  node emits `OutputFallback` and the service persists follow-default.

## Pipeline format and buffers

- FFmpeg decodes to packed F32 stereo; swresample only converts sample format,
  channel layout and rates above `MAX_PIPELINE_RATE` (192 kHz). Tracks keep
  their source rate (44.1 kHz, 96 kHz, ...) and the sink renegotiates the graph
  rate before any PCM for that track is written.
- The PCM ring is allocated for 2,097,152 frames (16 MiB at stereo F32). Its
  usable limit scales with the active rate so the ~10.9 s budget is constant
  across rates.
- The worker reads in ~20 ms chunks (`rate / 50`, clamped), so seek/stop
  latency stays time-constant even at high rates. Remote loads, seeks and
  reopens hold the ring in buffering state until 1.0 s of PCM is queued
  (`PREBUFFER_REMOTE_SECS`); mid-track underrun recovery waits for 2.0 s
  (`REBUFFER_SECS`). EOF always releases a shorter tail so short tracks do not
  stall.
- A seekable decoder pauses in place with its buffered ring intact; pauses
  longer than 30 s reopen and seek back to the paused playhead. Non-seekable
  streams restart at the paused/seek position and report `PositionReset`.
- URL/materialisation and local `file://` downloads are opened by FFmpeg with
  bounded probe/read-ahead and a defaults retry for exotic inputs; the decode
  layer exposes duration, stream size, seekability and ReplayGain tags.

## DSP, normalization and EQ

- **ReplayGain**: track/album gain and peak tags are read from FFmpeg metadata
  at open. The worker applies a linear gain capped by `1/peak` (positive makeup
  capped at +12 dB) and clamps samples to `[-1, 1]`. `bit-perfect` bypasses it.
- **Equalizer APO profiles**: `src/eq.rs` parses `Preamp:`, numbered/plain
  `Filter:` lines (`PK/PEQ`, `LS/LSC/LSQ`, `HS/HSC/HSQ`, `LP/LPQ`, `HP/HPQ`,
  `BP`, `NO|NOTCH`, Q or `BW Oct`), `GraphicEQ:` control points (up to 128) and
  accepts `Device:`/`Channel:`/`Stage:` scoping directives. The parsed
  `EqProfile` is handed directly to the engine, which builds an `EqRuntime`
  biquad chain per channel/rate. `GraphicEQ` points are compiled as peaking
  bands whose bandwidth follows the spacing of neighbouring control
  points, the historical in-house DSP approximation; no FFmpeg/MPV filter graph
  is constructed.
- The active profile, `bit-perfect`, normalization mode and forced pipeline
  rate can change live. Because DSP is applied as PCM enters the ring, EQ or
  ReplayGain changes while a row is active rebuild the engine and resume at the
  current playhead instead of replaying old-DSP buffered audio; fixed-rate,
  bit-perfect and backend/device changes use the same rebuild path.
- **Fixed pipeline rate**: `SetSampleRate` forces the decoder's resample rate
  (`:stream fixed <Hz|off>`); `None` follows each track's native rate.
- `:eq list` exposes the active profile name plus the in-house DSP summary
  (`preamp_db`, `filters`, `graphic_bands`) and available profile names.

## Output backends and device selection

- **PipeWire (default)**: a client stream is rebuilt at each track rate and
  follows the graph default unless a `node.name` target is pinned. The sink
  enumerates `Audio/Sink` nodes for `:output list`; a persisted
  `pipewire/<node>` target from older releases is normalized to the bare node
  name. Volume/mute are mirrored to the PipeWire node controls with an RT
  gain fallback, and a node unplug falls back to the default sink.
- **Direct ALSA**: `output backend alsa` / `output alsa <device>` selects the
  ALSA sink at engine creation; `exclusive` is a best-effort request and
  `bitperfect` bypasses EQ, ReplayGain and fixed-rate resampling. Backend or
  ALSA-device changes rebuild the engine at the current playhead.
- **Output fallback**: when a pinned PipeWire node disappears from the device
  registry, the sink switches to the default and reports `OutputFallback`; the
  service clears the persisted target once so the dead node is not retried.

## Verification commands

```sh
nix develop --command cargo fmt --check
nix develop --command cargo clippy --all-targets -- -D warnings
nix develop --command cargo clippy --all-targets --no-default-features -- -D warnings
nix develop --command cargo test --lib
nix develop --command cargo test --lib --no-default-features
nix develop --command cargo test --lib --features io-uring io_uring_read
nix build . --print-out-paths
```

The default test suite exercises the pure queue policy, ring buffer, biquad/EQ
runtime, FFmpeg decode/seek fixtures and error classification without needing a
live audio server. Live PipeWire engine/worker tests remain `#[ignore]`d and can
be run explicitly on a machine with a PipeWire session:

```sh
nix develop --command cargo test --lib -- --ignored
```
