# MPV runtime map and lean-out

This document maps Musika's MPV integration, records the Navidrome-only
assumptions it relies on, and lists what was stripped from the shipped
MPV/FFmpeg/PipeWire runtime.

## Architecture

```
Navidrome / REST                  local download cache
        │                                  │
        ▼                                  ▼
  queue.rs::track_url  ──► /rest/stream URL or file:// blob
        │
        ▼
player/core.rs         queue/playhead state, AudioCommand, gapless decisions
        │
        ▼
player/engine.rs       one engine thread; poll(2) on eventfd + IPC fd
        │
        ▼
player/mpv/transport.rs  AudioCommand → MPV commands/properties, event → EngineEvent
        │
        ▼
player/mpv/process.rs    persistent child `mpv --idle=yes`, Unix-socket JSON IPC
        │
        ▼
      mpv ──► PipeWire / ALSA / null       (gapless, seek, cache, ReplayGain, lavfi EQ)
```

Supporting modules:

- `player/mpv/protocol.rs` — argv construction, JSON command encoding,
  property observers, line parsing, launch config.
- `player/mpv/eq.rs` — Equalizer APO → MPV `af=lavfi=[…]` translation.
- `player/error.rs` — classifies MPV/FFmpeg messages (network, auth, HTTP,
  decode, unsupported, device, engine, canceled) for retry/advance policy.
- `player/mpv.rs` — cached `audio-device-list` plus the one-shot
  `mpv --audio-device=help` fallback used by `:output list`.

The engine is deliberately dumb: queue policy stays in `PlaybackCore`; the
transport only applies commands and reports events (first PCM, loaded,
boundary, ended, failed, sink failed, buffering, output fallback, loading
cleared, position reset).

## MPV surface Musika actually uses

### Launch arguments

```text
--idle=yes --no-video --vid=no --audio-display=no --no-terminal
--really-quiet --no-config --load-scripts=no --osd-level=0
--input-default-bindings=no --input-vo-keyboard=no --input-terminal=no
--gapless-audio=yes --audio-client-name=musika
--cache=yes --demuxer-max-bytes=8MiB --demuxer-max-back-bytes=2MiB
--demuxer-readahead-secs=20
--stream-lavf-o=reconnect=1,reconnect_streamed=1,reconnect_delay_max=4,timeout=120000000
--replaygain-clip=no --volume-max=100
--ao=<pipewire|alsa|null> --audio-device=<normalized target>
--audio-exclusive=<yes|no> [--audio-samplerate=<hz>]
--input-ipc-server=<private socket>
```

### JSON commands

| Command | Purpose |
| --- | --- |
| `loadfile <url> [replace|append]` | Load now, pre-queue the gapless next track |
| `playlist-clear` | Drop the pre-queued next track |
| `seek <seconds> absolute` | Absolute seek |
| `set_property` | `pause`, `volume`, `mute`, `replaygain`, `af`, `audio-samplerate`, `audio-device`, `audio-exclusive` |
| `observe_property` | `time-pos`, `duration`, `pause`, `paused-for-cache`, `seekable`, `audio-params/samplerate`, `demuxer-cache-duration`, `playlist-pos`, `audio-device`, `audio-device-list`, `file-size` |
| `request_log_messages` | Structured error text for `PlaybackError` classification |
| `quit` | Graceful shutdown (SIGKILL after 200 ms) |

No video output, OSD, subtitles, scripts, playlists, play discs, or
user-provided MPV config are used.

### Audio outputs

`pipewire` (default), `alsa`, and `null` (integration tests). The device list
comes from the live `audio-device-list` property, falling back to
`mpv --audio-device=help` when no engine is running.

### DSP

MPV applies ReplayGain and the Equalizer APO translation as an FFmpeg lavfi
chain:

```text
volume=<preamp>dB,
equalizer=f=…:width_type=q:w=…:g=…,
lowshelf=…, highshelf=…, lowpass=…, highpass=…,
bandpass=…, bandreject=…,
firequalizer=gain_entry='entry(f,g);…'
```

`--audio-samplerate` uses `aresample`. “Bit-perfect” clears `af`,
disables ReplayGain and fixed-rate resampling.

## Navidrome-maxxing assumptions

Musika only asks Navidrome for two kinds of media URLs:

1. `…/rest/stream?…` (with the configured format/bitrate, or the original
   stream) over HTTP(S); and
2. a local `file://` blob that was already downloaded.

Navidrome default transcodes are **mp3, opus, aac and flac**. Original
library files are served byte-for-byte, so the client must decode the audio
formats Navidrome indexed (any `audio/*` MIME): MP3, AAC/M4A/ALAC, FLAC,
Ogg Vorbis, Opus, WAV/AIFF PCM, WMA, APE, WavPack, Musepack, TTA and DSD are
the practical set kept below. Video containers, internet radio, HLS, DASH,
RTSP/RTMP/SRT, discs, archives and subtitle fonts are never requested.

## What was stripped

### FFmpeg

Shipped as a private `ffmpegAudio` derivation (libraries only, no
`ffmpeg`/`ffprobe`/`ffplay`, no tests, docs, encoders, muxers, video
decoders, encoders, subtitle handling, devices, or optional codec libraries):

| Kept | Why |
| --- | --- |
| protocols `file,http,https,tcp,tls` | local downloads + Navidrome HTTP(S) |
| demuxers `aac ac3 aiff ape asf au caf dsf dts dtshd eac3 flac loas matroska webm mp3 mpc mpc8 mov mp4 m4a ogg tta w64 wav wv` | music containers Navidrome serves |
| decoders `aac* alac ape ac3 eac3 dca dsd_* flac mp2 mp3 mpc7/8 opus vorbis speex tta wavpack wma* pcm_*` | original files + server transcodes |
| parsers `aac aac_latm ac3 dca flac mpegaudio opus vorbis` | stream framing |
| filters `volume equalizer lowshelf highshelf lowpass highpass bandpass bandreject firequalizer aresample aformat anull atrim abuffer abuffersink` | ReplayGain, AC-3/APO EQ and format conversion |
| bsfs `aac_adtstoasc extract_extradata null` | demux/container edge cases |
| OpenSSL TLS | HTTPS without adding GnuTLS/p11-kit/unbound to the closure |

Dropped: all video/subtitle/image codecs and filters, all encoders and
muxers, HLS/DASH/RTSP/RTMP/SRT/RIST/UDP/MMS/FTP/SFTP/Gopher/DAV/IPFS,
YouTube-DL, DVD/Blu-ray/CDDA/archive/ALSA-device input, GnuTLS, and every
external codec library (x264/x265, libaom/dav1d/vpx/svt-av1, lame/opus/vorbis,
SVT, zimg, libdovi, SRT, etc.).

### PipeWire

Musika is a PipeWire **client**; the system PipeWire daemon is the server.
The shipped `pipewireAudio` derivation keeps only unpacked libraries, SPA
`support`/`audioconvert`/`audiomixer`/`control` plugins, and the client
config files needed by MPV's `--ao=pipewire`:

- stripped: GStreamer, libcamera, BlueZ, PulseAudio, JACK, V4L2, ALSA SPA
  plugin, FFmpeg SPA plugins, RAOP, ROC, Avahi, WebRTC echo cancel, Vulkan,
  X11, SELinux, libsystemd/logind/udev, docs/man/tests, libmysofa, sndfile,
  ffado, readline, FFTW, ONNX, and the rest of the server-side modules.
- runtime references collapse to the package itself plus glibc.

### MPV

Kept: C player, PipeWire/ALSA/null audio outputs, libass/libplacebo (MPV
0.41 hard-depends on both), replaygain, lavfi audio filters, gapless audio,
cache, IPC, C plugins (only so the existing `--load-scripts=no` option stays
valid).

- stripped: `umpv`, `mpv_identify.sh`, `subfont.ttf` (Python 3 and FreeFont
  leave the closure), man/doc outputs, uchardet, iconv, zlib, jpeg, lcms2,
  X11 clipboard, libavdevice, Lua, JavaScript, video outputs/GPU/Vulkan/DRM/
  VAAPI/VDPAU, SDL, sixel, CACA, archive, Blu-ray, DVD, CDDA, DVB, gamepad,
  rubberband, VapourSynth, zimg.
- Disc navigation, playlists, archive inputs and browser playback are not
  reachable from Musika and are not compiled in.

## Measured package profile

Measured with `nix path-info -r --size` on the built package
(`nix build`, musika 0.8.2):

| Metric | Before | After |
| --- | --- | --- |
| full `musika` closure (NAR) | 752.0 MiB | **214.1 MiB** |
| closure path count | 218 | **66** |
| MPV closure (NAR) | 687.2 MiB | **138.9 MiB** |
| MPV closure path count | 211 | **47** |
| FFmpeg lib output (NAR) | 36.1 MiB | **7.4 MiB** |
| PipeWire closure (NAR) | 642.6 MiB | **44.8 MiB** |
| PipeWire closure path count | 203 | **5** |

That is **537.9 MiB / 71.5%** less NAR and 152 fewer closure paths. The
prototype projection was 203.7 MiB / 54 paths; the difference is the
already-present UI/runtime paths and the retained libass/libplacebo chain.

## Verification

- `scripts/check-mpv-lean.sh` — output list, keep-list codecs/protocols,
  codec fixture matrix (`flac mp3 ogg opus aac m4a-alac wav aiff wma wv tta`), HTTP
  playback, EQ, ReplayGain, samplerate and seek.
- `real_headless_mpv_plays_gapless_wavs_seeks_and_shuts_down` and
  `real_headless_mpv_applies_translated_apo_eq_live_over_ipc` with
  `MUSIKA_MPV_BIN` pointing at the shipped `mpvAudio`.
- Manual: play a Navidrome album over PipeWire and ALSA, seek, switch
  output devices, toggle EQ/normalization, play a cached download.

## Known remaining costs

- MPV 0.41 unconditionally links libass and libplacebo. Making them optional
  needs a source patch and would save roughly another 45 MiB NAR
  (harfbuzz/glib, shaderc/glslang, libdovi, lcms2). It is documented as a
  future spike, not part of this lean pass.
- The FFmpeg test-program suppression patches `ffbuild/common.mak`; recheck
  on an FFmpeg version bump.
- Formats outside the keep list (e.g. ATRAC, RealAudio) will fail with the
  normal “unsupported/decoder” error instead of playing.
