# Changelog

All notable changes to Musika, newest first. `TASKLISTMAJOR.md` tracks the
open work; this file is the release history.

## Unreleased

- **In-house playback engine:** replaced the external headless `mpv` subprocess
  and its JSON IPC transport with the in-process Rust engine
  (`src/player/pipewire/**`: FFmpeg decode/preload workers, lock-free F32 PCM
  ring, gapless boundary markers, ReplayGain and Equalizer APO biquad DSP,
  PipeWire and optional direct ALSA sinks). Queue policy, retry/offline
  recovery and output fallback stay in the existing service; the engine is
  driven by a command/wake `eventfd` poll thread. `:eq list` now reports the
  in-house DSP summary (`preamp_db`, `filters`, `graphic_bands`) instead of
  the translated MPV `af`, and the Nix package/CI/packaging no longer require
  an `mpv` runtime.
- **In-house engine verification:** 1068 default lib tests (18 ignored), 627
  headless tests (17 ignored) and 8 io_uring tests pass; `cargo fmt --check`
  and clippy are clean in both feature sets, and the Nix release build
  succeeds (`musika 0.8.9`).
- **Section header Alt board:** the board's quadrants are now `North` Select
  Section, `South` Add to Queue (the whole section), `West` Download (the whole
  section) and `East` Expand/Collapse (the focused section). Add to Queue
  appends the section in one queue edit; Download runs the per-row container
  action, with the West tile disabled on library playlist sections. Library
  album/song sections resolve their complete span in the core, so a section
  larger than the loaded row window is covered in full; artist downloads and
  playlist sections keep their row policy. Fold All / Unfold All left the
  board (and their now-unused section-index API was removed).
- **Taller page rows:** album, artist and playlist pages now run their rows
  70% taller (`PAGE_ROW_SCALE` 1.7: the adaptive step moves 6% → 10.2% of the
  page body, the baseline 36 → 61 px and the ceiling 64 → 109 px), so a page
  row reads as a card with cover and two text lines instead of a compact list
  line. Library, queue and search strides are unchanged.

## 0.8.5 - _Smooth section folds, artist entry orders & Alt section actions_

- **Section fold animation:** folding and unfolding a section now animates.
  The header chevron rotates and its `Folded` badge fades through a short
  accent pulse; unfolded rows stagger in with a 12 px fade-and-slide; folding
  retracts the rows (and later section headers) below the header; and the
  viewport follow is deferred by one layout pass so a fold near the end glides
  to the post-fold offset instead of jumping. The projection stays atomic, so
  cursor, visual range, row-window fetches, scroll stride and the retained
  row/cover caches never leave the painted rows, and reduced-motion snaps every
  channel.
- **Artist entry orders:** artist pages now share the library's sub-scope and
  ordering model. `Shift-J`/`Shift-K` switch `Albums` ↔ `Songs`; `Shift-H`/
  `Shift-L` cycle the active scope's orders (Albums: Year, Name, Recent,
  Downloaded; Songs: Album, Name, Year, Recent, Downloaded). A filter strip
  above the list names the active scope, the order, the offline badge and the
  selection count; foldable backend sections group the rows; `Enter` on a song
  plays the artist's ordered/filtered queue from that row; `[b`/`]b` restore
  the exact scope and order; and `Shift-*` no longer mutates the hidden library
  behind pages, overlays or a closed-but-cached search. The bridge carries the
  artist view and section spans (IPC v9).
- **Alt section actions:** section headers are Alt targets. `North` selects the
  whole section (unfolding it first and anchoring the range at its tail so long
  sections stay under the header), `South` folds/unfolds it, `West` folds all
  sections and `East` unfolds all of them while preserving the logical focus and
  the per-surface fold memory. A follow-up Alt hold applies the bulk verbs
  (Add to Queue, Favorite, Download) to the section: modest sections are warmed
  in one row-window request, and whole sections larger than the loaded window
  are resolved and applied in the core (`quick_selection_range`, IPC v10), so
  every row is reached; selections that still cannot be resolved report
  "(N not loaded)" instead of silently truncating.
- **Hardening and polish:** IPC protocol v9 carries the artist page view and
  backend section spans, and v10 adds the whole-section bulk request; a fold
  near a list end is clamped with the real stride; the artist page keeps its
  sub-scope across reconnects and travel; trips to Home and deleted playlists
  drop their fold state; docs cover the artist orderings and the Alt section
  board.
- **Verification:** 1008 default lib tests (1021 total, 13 ignored) and 576
  headless tests (588 total, 12 ignored) pass,
  `cargo clippy --all-targets -- -D warnings` is clean in both feature sets,
  `cargo fmt --check` is clean, `scripts/check-icons.sh` passes, and the Nix
  release build succeeds.

## 0.8.4 - _Foldable section headers & categorized settings_

- **Library section headers:** every library scope and ordering (alphabetical,
  year, recent, album-count tiers, playlists) paints grouped section headers
  between rows. The header labels, counts and row order come from the same
  bucket expressions in SQL and in memory, so sections cannot drift from the
  rows they cover, including downloaded-only and offline lists. Multi-disc
  album pages get `Disc N` separators, and short lists now fill their trailing
  gaps with the list ellipsis.
- **Foldable, focusable headers:** headers are real cursor targets with a
  chevron, a `Folded` badge and selection/hover paint. Library headers fold per
  scope/order, album page `Disc N` headers fold per page, and the queue drawer
  folds `Played`/`Up Next` while `Now Playing` always stays visible. Cursor,
  visual selection, yank/playlist-add/paste/delete/reorder, the Alt quick
  menu, `/` search hits and scroll memory all translate between painted and
  data coordinates; fold state is remembered per scope/order, page identity
  and queue session for the session's lifetime.
- **Virtualized windowing:** the library window reader fetches exactly the data
  clusters the viewport paints — several disjoint bands when folded sections
  split the viewport, each reply capped at 400 rows — keeps the cursor row
  warm across wheel scrolling, retries failed or silently dropped queries with
  a backoff, and stores covers per live band so window churn cannot misalign
  artwork.
- **Categorized settings overlay:** `Ctrl-,` groups the same actions under
  Playback, Audio & Output, Appearance, Streaming & Downloads and Sleep
  headings; keyboard movement keeps the selected row scrolled into view.
- **Hardening and polish:** IPC protocol v8 carries the library window band id
  and rejects skewed peers at the handshake; cursor and visual selections are
  re-projected across fold toggles, reloads and queue track advances; queue
  drawer position is formatted once; the selection badge counts data rows only;
  Alt anchors on the nearest selected row; and shared effective-disc and
  row-box helpers replace the duplicated copies.
- **Verification:** 896 default lib tests (909 total, 13 ignored) and 543
  headless tests (555 total, 12 ignored) pass,
  `cargo clippy --all-targets -- -D warnings` is clean in both feature sets,
  `cargo fmt --check` is clean, and the Nix release build succeeds.

## 0.8.3 - _Fullscreen redesign & lean MPV runtime_

- **Fullscreen player redesign (Design A, static cover):** the fullscreen
  top bar and full-width bottom identity strip are gone. A fixed two-column
  shell puts the cover, track identity and transport on the left and lyrics on
  the right; the cover keeps the same size and position while focus, lyrics and
  tracks change. Focus chrome is reduced to a translucent hairline ring around
  the cover and a fading underline under the focused identity line. Inline
  lyrics use a 30% larger type ramp (the floating overlay keeps its current
  size), and when the window has no lyrics column the identity and transport
  group anchors to the bottom of the player.
- **Lean MPV runtime:** ship a curated audio-only FFmpeg (no encoders,
  muxers, video/subtitle codecs, devices or external codec libraries; OpenSSL
  TLS), a client-only PipeWire (no GStreamer/libcamera/Bluetooth/PulseAudio/
  JACK/server integrations) and a trimmed MPV that no longer installs the
  `umpv` script payload/subfont (Python 3 and FreeFont leave the closure).
  The full Nix closure drops from 752.0 MiB NAR / 218 paths to 214.1 MiB NAR
  / 66 paths — 537.9 MiB (71.5%) smaller — with the MPV integration tests and
  the Navidrome playback surface unchanged. Mapping and strip matrix in
  `docs/MPV.md`.
- **Verification:** 820 default lib tests (833 total, 13 ignored) and 528
  headless tests (540 total, 12 ignored) pass,
  `cargo clippy --all-targets -- -D warnings` is clean in both feature sets,
  `cargo fmt --check` and `scripts/check-icons.sh` are clean, and the Nix
  release build succeeds.

## 0.8.2 - _Player keys, digit seeks & download profiles_

- **Absolute digit seeks:** `0`–`9` jump to that ninth of the current track
  (`0` rewinds to the start, `1` lands at 1/9, `9` at the end); `0` also works
  when the track length is unknown.
- **API-key sign-in:** the login page gains an API-key mode (`F3`), so a
  Navidrome ≥ 0.65 player key can be used instead of a password. The auth mode
  is stored per account (`accounts.json` is backward compatible) and the key is
  validated through the OpenSubsonic `apiKeyAuthentication` extension and
  `tokenInfo`.
- **Full library sync on login:** a successful interactive login now queues one
  full `sync all` pass; startup and reconnect passes stay incremental.
- **Download format setting:** `Ctrl-,` → **Download format** selects Original,
  MP3 128/192/320 or Opus 128/256/320, and every download entry point fetches
  that profile. Existing downloads record the requested profile in
  `media.quality` without a schema change.
- **Download format upgrade:** changing the download format reconciles existing
  downloads in the background, replacing only mismatched config-tier blobs,
  keeping the old copy when the new fetch fails, and noticing changes made
  while offline on the next connectivity probe.
- **Configurable parallel downloads:** the `Ctrl-,` overlay gains a **Parallel
  downloads** row (1–16, default 3) that replaces the fixed download fan-out
  limit; bulk downloads (`:download`, Alt album selections, artist/radio
  downloads) and the download-format upgrade pass all use it.
- **Verification:** 814 default lib tests (827 total, 13 ignored) and 526
  headless tests (538 total, 12 ignored) pass,
  `cargo clippy --all-targets -- -D warnings` is clean in both feature sets,
  `cargo fmt --check` and `scripts/check-icons.sh` are clean, and the Nix
  release build succeeds.

## 0.8.1 - _Song radio seed track & resize polish_

- **Song-seeded radio:** initializing a radio from a track now places the seed
  track at index `0` above the generated similar-song list across the radio
  page, playback queue, and radio actions (subject to offline download
  filtering, while keeping the seed excluded from similar-song candidates and
  leaving album-seeded radio unchanged).
- **Search index & resize recentering:** compacted `SongHit` field sizes,
  dropped obsolete playback tests, and ensured open search/queue/page/library
  lists re-center cleanly after window resizes (including unfocused tiled-WM
  resizes).
- **Verification:** 794 default lib tests (807 total, 13 ignored) and 511
  headless tests (523 total, 12 ignored) pass, and
  `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`, and
  `scripts/check-icons.sh` are clean.

## 0.8.0 - _MPV playback engine, APO→MPV EQ & core memory optimization_

- **Single-process MPV playback engine:** replaced the in-process PipeWire /
  ALSA / FFmpeg playback stack (`src/player/pipewire/**` and `pipewire`,
  `alsa`, `ffmpeg-next` crates) with a persistent, crash-isolated headless
  `mpv` subprocess (`src/player/mpv/**`, `argv[0]` = `musika-mpv`) driven over
  a private Unix-domain JSON IPC socket with `PR_SET_PDEATHSIG(SIGTERM)`
  orphan protection, native gapless `loadfile` handoffs, ReplayGain
  normalization, live output device/backend switching (`pipewire` ↔ `alsa`),
  exclusive/bit-perfect modes, fixed sample rate, and `log-message` error
  correlation.
- **Equalizer APO → MPV IPC translation:** extended `src/eq.rs` for AutoEq /
  Peace syntax (`Filter N:`, `LSQ`/`HSQ`, `BW Oct`, `Stage:`, up to 128
  `GraphicEQ` bands), added `src/player/mpv/eq.rs` (including `firequalizer`
  for piecewise-linear `GraphicEQ`), wired translation once in the daemon/IPC
  layer (`AudioCommand::SetEq(Option<String>)`), and added `:eq off`,
  `:eq <profile-name>`, `:eq list` JSON query (`{active, mpv_af, profiles}`),
  and `"eq"` in `status`.
- **Crossfade removal:** removed crossfade across `PlaybackCore`,
  `PlaybackSettings`, IPC commands/protocol (`ipc_protocol::VERSION` bumped to
  `7`), and UI surfaces while ignoring legacy `crossfade*` keys on restore.
- **`musika-core` memory optimization:** interned repeated `SongHit` strings
  (`Arc<str>`), compacted `most_played` (`Vec<u32>`) and `by_album` (flat CSR
  `Vec<u32>`), removed duplicate artist haystacks (`bench_100k_songs` retained
  RAM reduced from `48.7 MiB` to `39.8 MiB`), added lazy/headless `SearchIndex`
  eviction, added `PRAGMA shrink_memory` + bounded statement caches, tuned
  MPV's audio demuxer cache (`8 MiB / 2 MiB`), and exposed `rss_kib` in
  `status`.
- **Nix packaging & dev shell:** packaged stripped audio-only `mpvAudio`
  (`mpv-unwrapped.override` + `ffmpeg-headless`), removed C audio/clang build
  inputs from `musika`, and wired `kache` as `RUSTC_WRAPPER` in
  `devShells.default`.
- **Verification:** 793 default lib tests and 510 headless tests pass,
  `cargo clippy --all-targets -- -D warnings` and `scripts/check-icons.sh --strict`
  are clean, and the packaged Nix release build succeeds.

## 0.7.9 - _Stream buffering & playhead sync_

- **Stream buffering:** large remote streams now hold audio output in a
  lock-free `Ring::buffering` state (separate from user pause) until `1.0 s`
  of decoded PCM is queued on Load/Seek/reopen, or `2.0 s` after a mid-track
  ring underrun (releasing immediately at EOF so short tracks and near-end
  seeks never stall), fading in smoothly once ready.
- **Playhead freeze while loading/buffering:** `PlaybackState::position_at()`
  now freezes whenever `loading()` or `retrying()` is active and
  `PlaybackCore::snapshot()` emits `rate_milli = 0` while loading, retrying,
  or rebasing—preventing the UI and MPRIS playhead from counting seconds up
  while waiting on network data. Mid-track stalls emit `EngineEvent::Buffering`
  and snap to the exact hardware-played frame before freezing, and buffering
  time is excluded from scrobble accumulation.
- **Verification:** 825 default lib tests (844 total, 19 ignored) and 540
  headless tests pass, `cargo clippy --all-targets -- -D warnings` is clean in
  both feature sets, `cargo fmt --check` and `scripts/check-icons.sh` are
  clean, and the packaged Nix build succeeds.

## 0.7.8 - _Fast startup & clean resume_

- **Startup performance:** fixed the `5e6f435` daemon launch regression where
  `cap_cached_oversized` re-read every `> 2 MiB` cached cover in full on every
  startup. `covers` now tracks `cap_checked` in `media.db` (with legacy
  8-column `covers.db` import preserved), and unchecked blobs use a streaming
  header-only dimension probe (PNG, GIF, WebP and JPEG with seek-skipping over
  EXIF/ICC segments) before ever reading full image data. `daemon.cap` drops
  from ~366 ms (`v0.7.7`) / ~63 ms (`v0.7.6`) to ~5 ms on the one-time upgrade
  pass and `< 1 ms` steady-state (`daemon.ready` wall time ~403 ms → ~24 ms).
  Launcher socket polling tightened from 40 ms to 10 ms.
- **Playback resume:** resuming after a long pause now resets/reopens cleanly
  before unpausing the sink (no stale ring tail or backward clock jump),
  non-seekable transcoded streams restart cleanly at `0` instead of entering a
  reopen/seek retry storm, hardware clock anchoring tracks a ring epoch, and
  PipeWire rebuilds vanished/errored streams on resume.
- **UI:** an unfocused window now stays live while playing/loading/retrying
  (while idle unfocused windows still sleep at 0 fps; `MUSIKA_PAUSE_UNFOCUSED=1`
  restores strict pause-on-unfocus).
- **Packaging and internal tooling:** the Nix flake source filter excludes
  docs/README from the package source hash, and the sandbox benchmark scripts
  (`check-daemon-lean.sh`, `check-cover-load.sh`, `check-ui-memory.sh`) match
  the post-`5e6f435` `$XDG_CONFIG_HOME/musika` layout.
- **Verification:** 841 lib tests (default) and 537 headless tests pass,
  `cargo clippy --all-targets -- -D warnings` is clean in both feature sets,
  `cargo fmt --check` is clean, `MUSIKA_STARTUP_TRACE=1` and
  `scripts/check-daemon-lean.sh` verified on an isolated config snapshot, and
  the packaged Nix build succeeds.

## 0.7.7 - _Audit hardening_

- **Playback engine:** gapless boundaries are tracked in the ring read-frame
  space with an epoch guard (a seek/format flush disarms the marker), preload
  seeds from the decoded timeline position, and a live `SetNextUrl` keeps
  gapless/crossfade in sync with queue edits, repeat and shuffle. The
  8-second HTTP park/reopen loop is gone (512 KiB local / 2 MiB network AVIO
  read-ahead), internal reopens no longer re-fire `FirstPcm` or reset
  scrobbling, and fade-out/volume no longer pop or attenuate twice. Direct
  ALSA output negotiates `FloatLE -> S32_LE -> S24_3LE -> S16_LE` and survives
  Stop/format changes.
- **Audio correctness:** RBJ shelf EQ coefficients fixed (f64 state), crossfade
  interpolated per frame with a bit-perfect bypass, ReplayGain peak-capped and
  soft-clamped, sleep timer pauses and mutes before restoring volume, and the
  playhead freezes during retries while syncing against hardware frames.
- **Security and data safety:** XDG paths append `/musika`, wipes only remove
  Musika-owned files, CWD `.env` loading is debug-only and allowlisted, media
  suffixes are sanitized, an empty/shrunk sync index is rejected, IPC floats
  and sleep values are bounded, first-run key creation is serialized, account
  registry/deletion ordering is fixed, and scrobbles are single-flight with a
  capped retry budget.
- **Daemon, IPC and MPRIS:** MPRIS volume is scaled correctly with finite
  guards, shuffle toggles the persistent mode and `LoopStatus`/`Shuffle` are
  published; write timeouts, backpressured bootstrap and slow-consumer
  disconnect; SIGTERM/SIGINT graceful shutdown; cross-account state flush and
  page restore; the protocol rejects truncated headers and trailing bytes.
- **Network and media:** HTTP-200 JSON/XML error bodies are rejected in
  audio/cover fetches, transfers gain timeouts/retries/size caps, 304
  validators are refreshed, playlist appends no longer rewrite the server
  list, M3U writes are atomic, and the download state machine recovers crash
  leftovers without tier downgrades.
- **Sync and offline:** INSERT OR IGNORE staging, similarity TTL separated
  from biography invalidation, chunked `IN (...)` queries, no-op syncs skip
  FTS/Nucleo/mirror rebuilds, and offline search/radio/rows filter and count
  real downloaded content; LRC offset/sort/overflow handling fixed.
- **UI:** reconnect counters reset, `CoverImage` state persists across frames,
  the image cache no longer spins or leaks fetches, lyrics layout is memoized,
  idle RAF is eliminated (0% CPU once settled), keybinds/completion/modal
  isolation fixed, feature roles honored, the crate-wide dead-code mask is
  gone, CI gained headless/io-uring gates, and the Nix source filter only
  ships build inputs (GPU wrapper only on `musika-ui`).
- **Verification:** 813 tests pass (19 ignored), 529 headless, io-uring reader
  tests pass, `cargo clippy --all-targets -D warnings` is clean in both
  feature sets, `cargo fmt --check` is clean, the packaged Nix build succeeds,
  and the GUI was checked in niri (row colors, live MPRIS volume/shuffle/loop,
  idle CPU).

## 0.7.6 - _Layouts and virtual spacing_

- **One layout table:** the page, top bar and player bar now derive from the
  same 1200x800 window fractions. Tall narrow and short wide pages keep a cover
  pane, the adaptive row floor is 27 px, and the window cannot shrink below
  480x320 without losing the cover.
- **Lateral pages:** once the client has 130% more width than the stacked cover
  needs, the page puts the rows beside the cover instead of leaving empty side
  space. This is width-relative rather than an absolute 1440 px breakpoint, so
  wide-but-short windows use the same split.
- **Virtual chrome:** the top and player bars clamp at 90% of their reference
  height on short windows, and every child (transport, metadata, chips, icons,
  padding) inherits the bar's scale. Compact file/rate metadata in the top bar
  scrolls horizontally when it overflows. The Alt cross is now five list rows
  across (18..24 px tiles, 360 px soft cap, half-size glyphs) and spawns by
  scaling its tiles in place, so it stays centered on the selected row instead
  of drifting.
- **Shuffle queue:** `shuffle queue` permutes the visible queue and restarts at
  the new head; the settings row still toggles the separate persistent-shuffle
  mode without reordering the rows.
- **Verification:** 656 tests pass (19 ignored), `cargo clippy --all-targets`
  is clean, and the packaged Nix build opens and renders the new layout.

## 0.7.5 - _Incremental Patches_

- **One fullscreen status surface:** the page bar and fullscreen view now share
  `TopBarInfo` and the same bar styling. Fullscreen shows the live output node,
  codec and source rate/file before the track metadata, and carries crossfade,
  normalization, EQ, favorite and download marks in that row. The output label
  names the actual sink (ten-character cap), and protocol v6 adds the source
  file snapshot. The duplicate normalization badge in the player bar is gone.
- **Palette controls:** contrast is configurable (40% default) and saturation
  takes a signed HCT chroma offset (-1..1). `colors contrast|saturation` and
  the `Ctrl-,` numeric rows apply live to the current cover, and the settings
  are persisted with the palette cache tag.
- **Playlist correctness:** Enter on a playlist page starts at the cursor row.
  Server edits fetch the raw playlist order first and remove entries with
  `songIndexToRemove` (Navidrome accepts `songIdToRemove` but silently ignores
  it), highest index first in 64-entry batches; moves/inserts rebuild the
  keep-first order, duplicate cleanup collapses the server copy, and returning
  to the list reloads its count. Playlist artwork is force-refreshed after an
  edit and the same saved thumb now accompanies playlist rows in the unified
  search overlay. Local M3U edits and stale playlist-entry cover ids fall back
  to the library cover.
- **Resilient connectivity:** an offline transition pauses a live library sync,
  keeps its mode, and replays it after reconnect; an in-flight transaction
  rolls back rather than committing a partial pass. The first successful ping
  now starts an incremental pass, and a deep automatic pass warms cover art.
  A vanished PipeWire output node falls back to the default sink and persists
  `follow_default`.
- **UI and diagnostics:** search rows use one fixed 56 px scroll stride,
  command suggestions ellipsize instead of wrapping, and the debug FPS HUD
  reports the rolling average image load time.
- **Verification:** 644 tests pass (19 ignored), `cargo clippy --all-targets`
  is clean. Real-server checks: Acutes collapsed 381 → 5 and Oah 417 → 104
  duplicate entries, temporary playlist reorder/delete passed, cold-cache
  cover warming produced 60 thumbnails after an automatic incremental sync,
  and the release Nix build succeeds.

## 0.7.4 - _Deeper mechanism, various additions_

- **A real playback core:** stream failures now carry a structured kind/stage
  and retry the same row at the same position with 1/2/4 s backoff; only a
  genuinely unreachable server stops the transport and flips the app offline.
  `status` exposes retrying/retry state plus retry, reconnect, sink-rebuild,
  buffered-frame and underrun counters, and the transport shows a loading
  spinner while reconnecting. Repeat, normalization, crossfade, shuffle, EQ,
  output, stream and scrobble preferences persist in `playback_settings`
  instead of resetting on every launch.
- **Output and stream control:** `output list` enumerates the PipeWire sinks,
  `output default` follows the system default (live, via default-sink
  metadata), and `output <node.name>` retargets without dropping queued PCM.
  `output exclusive on|off` requests PipeWire exclusive access and
  `output bitperfect on|off` bypasses EQ, ReplayGain and crossfade. An optional
  direct F32-stereo ALSA `PcmSink` is selectable with `output backend alsa` /
  `output alsa hw:0,0`, and falls back to PipeWire when the device cannot be
  configured. Stream controls add `stream quality`, `format`, `cache on|off`,
  `size <MiB>` and `fixed <Hz|off>`; the first remote PCM warms a purgeable
  playback cache so later plays resolve locally.
- **Listening mechanism:** shuffle is now a persistent plan rather than a
  queue reorder, Previous follows real play history, and `sleep <minutes|off>`
  fades out, pauses and restores the user volume. Scrobbling submits a
  now-playing notification and one completed play, queues offline failures in
  `pending_scrobble`, and flushes them oldest-first after the health probe.
  `Ctrl-E` cycles Equalizer APO profiles (`PK/PEQ`, shelf, LP/HP/BP/NO,
  `GraphicEQ`, preamp) through OFF; crossfade length (1–12 s), equal-power or
  linear curve and the album-only gate are configurable and persisted.
  Native DSD is rejected explicitly instead of being retried as a decoder
  error.
- **Offline-first library:** `Shift-H`/`Shift-L` cycle a `Downloaded` filter
  after the normal orders in Albums, Songs and Artists (and after `Name` in
  Playlists); the same filter backs offline mode. A 5 s server probe flips the
  whole app to downloaded rows, pages, search and queues without toast spam,
  and the first success restores the library and header. Startup performs one
  `SyncMode::All` after the first reachable probe (or immediately after an
  online login), reconnects do not repeat it, and a remote row that never
  opened stops with the canonical “Unable to play track, server unavailable”
  message instead of skipping through the queue. Local radio now expands
  similar artists and songs entirely from `library.db`, so it works offline.
- **Cover pipeline:** display-sized decoding uses JPEG DCT scaling and SIMD
  resizing, writes small derivatives for later opens, and keeps hero/window/
  fullscreen sizes on shared decode buckets; the bounded cache retains the
  last three large covers while everything else is released after it stops
  painting. The transient decode high-water is bounded by allocator trimming
  and a non-rayon JPEG path. Artist portraits are downloaded into the covers
  store as a detached post-sync background pass, and playlist/radio headers
  build a deterministic full-resolution album collage (including cold panes);
  the provider's pre-rendered ~600 px playlist mosaic is only a fallback.
- **Settings surface and platform:** `Ctrl-,` opens a keyboard-driven settings
  panel generated from the core's persisted snapshot: crossfade policy,
  normalization, EQ, scrobble, bit-perfect/exclusive, cache/quality/format/
  fixed-rate and sleep controls, with `j/k`, Enter and Esc. MPRIS gains
  Raise/Quit, and playback holds a logind idle inhibitor until pause/stop.
- **Leaner core:** the daemon no longer links GPUI (`musika --ui` execs the
  sibling `musika-ui`), the packaged FFmpeg is headless, the PipeWire node
  starts suspended, engine events reach the service directly, playback/decode
  loops block when idle, the FTS pool opens lazily, and SQLite pools reap
  burst connections. The core/UI protocol is v5: settings requests go direct
  to the playback service instead of through core→UI `Event`s. Status schema
  has one owner (the library migration tree), and shipped migrations carry a
  SHA-384 immutability test after a comment edit changed SQLx's checksum.
- **Known limits:** multichannel output and native DSD/DoP remain gated;
  exclusive/bit-perfect is a best-effort PipeWire request, not a guaranteed
  direct-ALSA path. Non-crossfade rate changes can still have the small
  boundary gap (use `stream fixed` to trade native rate for gapless); the
  crossfade path preloads at the current pipeline rate.
- **Verification:** 622 tests pass (19 ignored), `cargo clippy --all-targets`
  is clean, the real-database migration path starts, and the release Nix build
  succeeds.

## 0.7.3 - _F32 pipeline and float headroom_

- **F32 end-to-end audio:** the decoder/swresampler now emits packed F32
  stereo normalised to [-1, 1], the lock-free ring stores F32 (16 MiB for the
  same 2,097,152 frames / ~10.9 s at 192 kHz), and PipeWire negotiates
  `F32LE`. Volume, mute, the anti-click envelopes, crossfade mixing and
  ReplayGain normalization all run in float; normalization no longer clips
  samples to S16 before the sink, so gain staging has real headroom. The
  graph/device performs final clipping.
- **Verification:** a monitor capture during the live crossfade test decoded
  768,000 F32 samples and was non-silent (peak 0.056 / RMS 0.003 at the
  default volume). The previous 16-bit ring was 8 MiB; the extra 8 MiB is the
  fixed cost of keeping the same buffer duration in float.
- **Known follow-up:** there is no S16 fallback negotiation if a graph refuses
  F32LE (PipeWire graphs normally accept it); final-device clipping remains
  the graph's job.

## 0.7.2 - _Goodies and more goodies_

- **Audible polish:** pause, resume, seek, manual track changes and fresh
  loads now use a 20 ms anti-click output envelope; `Ctrl+F` toggles an
  optional 5 s equal-length crossfade (off by default) that preloads the next
  decoder at the current pipeline rate, mixes the old tail with the new head,
  and reports the next track's already-played offset through the boundary
  event so position/MPRIS stay correct. Crossfade mode also closes the
  rate-change gap by keeping the graph rate stable for that transition.
- **ReplayGain normalization:** `Ctrl+Shift+N` cycles off → track → album
  (`Ctrl+N` stays next-track). The decoder reads track/album gain tags at open
  and the worker applies the linear gain with S16 clipping; default off. A
  bold `N` chip sits on the top bar, in the bottom bar left of the volume
  meter, and right of the fullscreen repeat insight; the crossfade icon
  appears beside repeat and left of the volume meter when enabled. Mode
  changes are echoed as toasts.
- **IPC commands:** `crossfade [on|off]`, `normalize [off|track|album]` work
  from `ipc.sock` and the `:` line through the same registry; `status` now
  reports `normalization` and `crossfade`. Queue saving by command was added
  as `playlist add queue; <name>`.
- **Playlists never hold duplicates:** stale M3U/server/cached entries are
  deduplicated keep-first, local files are physically rewritten, server lists
  are rebuilt, and pages hide/persist the deduplicated rows even offline.
  "Adding an existing song moves it to the end" is unchanged.
- **Cover memory:** hero art still paints the original cover source, but it is
  decoded at its on-screen physical size instead of a fixed 4096 px texture;
  retired pages purge their cover entries/atlas textures immediately. The
  virtual `CoverImage` element paints every cover surface through one shared
  cache, and same-album track changes reuse the cover identity (no reload or
  refade). Measured 20-page RSS plateau dropped from ~468 MiB peak to ~233 MiB
  in the debug harness (release page-open 418 → 183 MiB).
- **Responsiveness:** gzip is negotiated for JSON API responses (media/covers
  keep identity encoding); BounceFX is a slight ~3 % overshoot instead of a
  clamped bounce; long top-bar identities auto-marquee like the bottom bar;
  the display-copy cover tier is gone.

## 0.7.1 - _Format-aware audio pipeline and strict lint gate_

- Present every track at its own sample rate: the decoder now only converts
  sample format/channel layout to packed S16 stereo and keeps the source rate
  (resampling only above 192 kHz). The PipeWire sink rebuilds its stream at that
  rate on the loop thread — old-rate PCM flushed, stream state re-reported,
  volume/mute replayed, synchronous ack — while the PCM ring keeps its 192 kHz
  allocation but scales the usable size to hold the same ~10.9 s. The decode
  worker scales its read chunks, park/low-water thresholds and clock math with
  the rate; a rate change at a gapless boundary drains the old-rate ring before
  renegotiating (a small gap only then, same-rate handoffs stay gapless), and
  the paused-position math uses the current rate. `docs/Playback.md` describes
  the new flow and its trade-offs.
- Adopt a strict lint configuration and make the crate warning-free:
  `Cargo.toml` gains `[lints.rust]`/`[lints.clippy]` (unsafe hygiene, panics,
  swallowed results, enum drift, cheap perf smells) with `clippy.toml` test
  allowances. Every `unsafe` block now states its invariant and blocks mixing
  several unsafe operations are split; every suppression is a reasoned
  `#[expect]`; production `unwrap`s are gone; enum matches enumerate their
  variants instead of wildcarding; the numeric-cast lints are scoped to the
  audio and IPC hot paths (132 warnings reported, deliberately not gated).
  `cargo clippy --all-targets -- -D warnings` exits 0, and `expect_used` stays
  a warning with startup-invariant expects annotated.
- Add CI: one Nix dev-shell job installs Nix, restores `Swatinem/rust-cache`,
  runs the strict clippy gate (`-D warnings`) and `cargo test --lib`. The flake
  shell remains the single source of truth for PipeWire/FFmpeg/GPUI tooling.
- Fix MPRIS `Next`/`Previous`: they submitted the two-word commands
  `track next`/`track previous` through the single-word `mpris_*` alias path,
  producing `mpris_track next`, which the dispatcher rejected. Both now submit
  the canonical command (regression-tested), so media keys and `playerctl`
  skip again.
- Put the fullscreen artist next to the title using measured marquee slots
  instead of a right-edge block, add the repeat insight ("one"/"all") beside
  it, and keep the favourite/pending/download marks on the right edge.
- Animate the pending-download insight: it reuses the same `loading-loop` glyph
  as stream buffering but was painted statically. A self-animating spinner now
  drives the page-bar download chip, list-row pending marks and the fullscreen
  mark.

## 0.7.0 - _Somewhere betwheen... Six and Seven._

- Identify Musika to Subsonic/Navidrome: every request (and the login `ping`)
  now sends the client flag `c=MUSIKA`, so servers and panels show the app by
  name.
- Echo every IPC call in a toast: commands the core runs from `ipc.sock`
  (including the tray items) are announced to the attached window, and `:`
  commands are echoed as they execute (`IPC · <canonical command>`). Typing the
  read-only `status`/`queue` queries on the `:` line now works too — the window
  asks the core over the text socket in the background and shows the JSON reply
  in a toast (it used to hit a core-only `unreachable!` path).
- Keep the bottom player bar on its 0.6.9 design (metadata, centred transport,
  elapsed/total readout and the fixed-width volume bar), minus the speaker
  icon: the bar no longer draws a volume glyph, and the fullscreen playback
  block carries the new squashed layout instead. The sticky muted toast no
  longer shows a speaker icon either.
- Squash the fullscreen playback block: the artist shares the title line, the
  transport buttons, progress bar, times and a new volume meter share one
  control row (the key-hints line is gone; the hints stay in
  `docs/Keybinds.md`), and its volume meter greys out while muted.
- Make the core's tray icon a playback indicator: the panel shows the pause
  glyph while audio is playing and the play glyph while the core is paused or
  stopped. Both come from the transport's own assets, rasterized from the
  runtime asset dir into StatusNotifier `IconPixmap` sizes 16–64 px, so the
  glyph does not depend on the panel's icon theme; the core repaints it only
  when the playback state flips. A missing or broken asset is not fatal — the
  tray still registers.
- Pop toast bubbles in with a slight bezier overshoot: the card fades in while
  rising a few pixels on the `OutBack` curve and settles back (the sticky mute
  bubble pops in the same way), instead of a linear alpha ramp. The queued
  toasts still fade out at the end of their lifetime.
- Keep the lyric highlight still while the lyrics move: the follow glide now
  anchors on the previously painted line using the real row heights (and the
  pane's centring offset), so wrapped rows no longer jump or bounce the column
  — and the highlighted (focused) lyrics pane is no longer translated with it,
  only the lyric column inside it glides. A manual scroll snaps an in-flight
  glide off instead of letting it keep dragging the column.
- Send every star-row increase/decrease to the core immediately instead of one
  final commit on the Alt release: the header star row now follows each
  `Shift-H`/`Shift-L` rating step (and each IPC `quick_cycle` step), a clamped
  step at 0 or 5 sends nothing, and the release no longer repeats the level.
  A rating step still owns the release, so it never also toggles the favourite
  underneath it.
- Add `playlist add selected; <playlist>`: append the UI's live selection to a
  playlist, covering the visual range of the active surface (the floating
  search, the queue, an open page or the library) or the cursor row when no
  range is active, like `yank`/`delete_row`. Selected album and artist rows
  expand to their songs and playlist rows are skipped. The command line
  suggests `selected` before the `;` cutoff. The selection lives in the UI, so
  the command is forwarded to `musika-ui` and does nothing without an attached
  window.
- Inherit shared data instead of restating it: the bridge RPC surface, command
  grammar, search/list payloads, item vocabulary, row/track identity and
  download marks each have a single declaration now. Core↔UI payloads are
  typed end to end (the secondary JSON schema is gone), the command line's
  completion rides the same registry as its parser, and the list surfaces share
  one state/follow/row-chrome implementation. Intended behaviour is unchanged.

## 0.6.9 - _Engine rework and UI extras_

- Load the restored queue paused without reporting `loading`, so opening the app
  shows the transport as "Paused" immediately instead of spinning until the
  decoder reports ready (which may never happen offline). Only a load that is
  about to start audio sets the loading flag.
- Show a 30% opacity ghost band on the progress bar while a seek key is held, so
  the bar previews where the playhead will land before the release commits it.
  It is drawn in the player bar and in the fullscreen progress bar.
- Decouple the fullscreen lyrics's follow glide from the played-line highlight:
  the column pan no longer runs while a manual scroll holds the pane, so the
  highlight is no longer dragged along by the lyrics.
- Show a live counter toast while a playback key is held: `,`/`.` and `-`/`+`
  refresh one bubble with the repeat count and the net distance or the
  resulting volume level (e.g. `Seek forward x3 (+15 s)`), which fades out a
  moment after the key is released. The two keys of a pair share one
  accumulator, so spamming `,` and `.` together keeps counting instead of
  restarting (a net-zero spam still reports its count). Volume bubbles carry an
  up/down chevron, and the mute state leaves a sticky toast on screen until it
  is turned off. Repeats are now timed instead of read from
  `KeyDownEvent::is_held`, which fixes held keys never accumulating on X11, and
  a hold interrupted by a focus change is dropped instead of jumping on the
  next tap.
- Move the toast stack to the bottom-right corner so it no longer covers the
  player bar and progress readout.
- Remove the idle repaint ticker and its 10 Hz/1 Hz/30 Hz demand throttle now
  that playback lives in the headless core. The UI requests the next frame for
  moving transport, loaders, sync, toasts and marquee/wrapping text itself, so
  animation runs at the renderer's rate regardless of focus or idle state;
  idle windows that have nothing moving stop repainting entirely.
- Replace the daemon/UI JSON-lines protocol with framed IPC v2 over
  `daemon.sock`: an 8-byte header, binary hot-path payloads (48-byte
  anchor-based playback state, typed player requests/replies, queue deltas) and
  JSON for the bridge surface and handshake. Versioned `Hello`/`Welcome`
  rejects mismatched builds, every request is correlated by id, and each client
  has a bounded writer queue where state frames coalesce while deltas, events
  and replies are never silently dropped. A 5 s heartbeat plus a 50 ms → 1 s
  reconnect/resync keeps the UI honest; `musika` and `musika-ui` must be built
  together.
- Make seeks land on the requested second: the FFmpeg decoder now trims the
  samples between the previous keyframe and the target, so Opus/Ogg playback no
  longer starts up to half a second before the displayed position.
- Make playback one event-driven `musika-playback` thread: `PlaybackCore` owns
  the queue policy and the `Engine` actor owns the PipeWire sink and the FFmpeg
  decode/preload workers, so the daemon no longer polls `Player::pump()` at
  10 Hz. Gapless boundaries, EOF, decoder failures and PipeWire stream errors
  arrive as engine events; a stream error rebuilds the sink and resumes the
  current track at the same position instead of skipping it, and pause keeps
  the decoder for seekable streams instead of reopening on resume. Volume/mute
  stay a fixed-point gain in the RT callback and are mirrored to the PipeWire
  node controls (`SPA_PROP_channelVolumes` / soft mute) so system mixers show
  the app volume.
- Add the read-only `status` and `queue` IPC commands: each answers with one
  JSON line (state/index/queue revision/position/volume/current/last error, or
  the queue ids), so scripts can query a headless core.
- Make `musika-ui` a pure view: it drops the optimistic `Player` mirror, renders
  only the `PlaybackState`/`QueueDelta`/event frames the core sends, and emits
  typed requests for every transport and queue action.

## 0.6.8 - _Under the hood polish_

- Let the horizontal marquee labels keep their 30 Hz travel cadence even when
  the window is unfocused/idle; the idle 1 Hz policy no longer freezes scrolling
  text. The exact wake schedule still holds through the initial/end pauses.
- Keep the bottom player bar's cover mounted across skips within the same
  album: the cover source is cached by album id (album/artist fallback for
  queue rows without one), and the fade/reload is skipped when the identity
  did not change.
- Replace the first-party playback C with Rust: the FFmpeg decode/resample
  orchestration, PipeWire stream/process callback, PCM ring and io_uring batch
  reader now live in Rust (`src/player/pipewire/`, `src/io_uring_read.rs`).
  The sink wakes its producer with an eventfd instead of a 1 ms sleep-poll, the
  decode and preload workers live for the whole transport (no thread-per-track
  or `malloc_trim` churn), predecode arms early and for unknown-duration streams,
  and the gapless track/position boundary now follows frames actually played by
  the sink. System PipeWire/FFmpeg remain the external C libraries; no Musika
  C source is compiled. See docs/Playback.md.
- Split Musika into a headless core daemon (`musika`) and a disposable GPUI
  child (`musika-ui`): databases, playback, sync, MPRIS, the external IPC socket
  and the StatusNotifierItem tray live in the core; the window is a child that
  talks JSON-lines IPC over `daemon.sock` and exits when closed. Closing the
  window now leaves the core playing in the tray; launching `musika` again or
  left-clicking the tray icon reopens the window against the live queue/page.
  The tray menu has Shuffle (current queue), Radio (current track), Random
  (random album from `library.db`) and Quit (stop the core). `qq` at Home and
  `quit` over IPC remain the true quit; add the core-safe `show` and `random`
  IPC commands and docs/Daemon.md.
- Align idle frame pacing with the retired QML runner
  (`idleBehavior = !active && !nowPlayingVisible`): only an unfocused window
  drops to the 1 Hz upkeep cadence, and the fullscreen player / lyrics overlay
  keeps the normal playing cadence even while another compositor window has
  focus. Window activation changes are observed immediately instead of waiting
  for the next incidental render.

## 0.6.7 - _Better commands internals and better UIX_

- Add the row clipboard: `y`/`Y` yank the visual range or cursor row from the
  queue, library lists, page rows and floating search; `p`/`P` paste it below
  or above the queue cursor, expanding album/artist clipboard rows into their
  tracks exactly like Add to Queue. Pasting consumes the clipboard, so the same
  yanked rows cannot duplicate the queue, and a failed paste restores it for a
  retry. On the queue a visual selection makes `d d` remove the whole range.
- Make playlist pages editable in place: `p`/`P` insert the clipboard below or
  above the cursor, `d d` deletes the selected rows or cursor row, and
  `Ctrl-Shift-K`/`Ctrl-Shift-J` reorder the cursor entry — or the whole visual
  selection as one block. Local M3U files are edited by position; server
  playlists rebuild their order through `updatePlaylist` and reload the entries.
  The page keeps its selection and parks the cursor on the edited row.
- Rework the playlist command grammar around the `;` cutoff:
  `playlist add <target...>; <playlist>` and
  `playlist rm <target...>; <playlist>` make multi-word names quote-free, keep
  the legacy last-argument form, and switch command-line suggestions to
  playlist names after the cutoff. `playlist rm; <playlist>` deletes a whole
  playlist (local file removal or server `deletePlaylist`), closing its open
  page and toasting the deletion.
- Keep playlist pages honest after edits made elsewhere: a cached row count
  that disagrees with the list's `song_count` triggers a `getPlaylist` refetch,
  and server add/rm now reload the ordered entries before refreshing the list,
  so the header count, rows and collage cannot drift apart.
- Backing out of a page now returns Home even after another page was opened in
  between: reaching Home clears the travel log, so `q` from the new page cannot
  resurrect the previous trip's back target.
- Fix `Shift-Tab` in search to reverse the scope cycle on platforms that report
  it as `tab` with the shift modifier; the cycle wraps, so Songs → Playlists.
- Document the cutoff grammar, playlist editing keys and one-shot clipboard in
  `docs/Commands.md` and `docs/Keybinds.md`; the new row clipboard and playlist
  row edits are also available as the `yank`, `yank_row`, `paste_below`,
  `paste_above` and `delete_row` IPC commands for automation.

## 0.6.6 - _Perf upgrades_

- Replace the per-frame playback repaint chain with a ticker: playback repaints
  and native pumps run at 10 Hz while playing, 1 Hz when inactive, with a
  250 ms idle poll. Marquee frames follow their travel/pause timeline, loading
  and sync spinners run at 30 Hz, and toasts request frames only during their
  fades.
- Add `MUSIKA_FRAME_STATS` frame counters with per-site request attribution and
  gate the debug HUD behind the environment.
- Resolve row covers once per visible window/page instead of every frame,
  sharing cached cover sources behind an `Arc` and taking one store lock per
  batch. Gate the marks window on a content hash so unchanged windows do not
  rebuild requests.
- Keep generated hero display copies through the orphan sweep, avoiding a cold
  re-encode after synchronisation, and request row-size `size=320` provider
  fallbacks instead of decoding full-size art. Add `MUSIKA_COVER_STATS` for
  first-paint cover latency.
- Re-center on the first stable frame after a resize instead of forcing a
  100 ms settle, and hide the top-bar sync spinner as soon as no sync is
  running.
- Shuffle the live queue in place and restart from its new head, without a
  database round-trip that could drop or reorder rows.
- Add manual lyric and description-reader scrolling with `j`/`k`, page motions,
  `g g`/`G`, and the wheel; the lyrics pane returns to following playback after
  a short hold and the keybind guide documents the full grammar.

## 0.6.5 - _Better streaming insights and internals_

- Show a rotating loading spinner in the player bar and fullscreen transport
  while a stream opens and buffers. End loading once a song-size-based
  read-ahead is available instead of waiting for playback to start.
- Raise network read-ahead to a bounded 32 MiB and use a 2 MiB decoded-audio
  ring, with a 2 MiB minimum reference for unknown stream lengths.
- Fix seeking in downloaded tracks by using FFmpeg's native seekable file I/O.
- Make radio pages and their playback queue share one cached expansion, so the
  row order stays consistent. Opening radio from a command now shows its page
  immediately, and radio collages reuse cached high-resolution covers.
- Add multi-select Alt actions in the queue, downloaded/favorite markers, a
  pending-download indicator in library rows, and clearer download/lyrics
  feedback toasts.
- Let `playlist add` suggest and accept `current` plus mixed playlist, track,
  album, and artist targets. Skip duplicate consecutive page entries so Back
  does not appear stuck.
- Glide lyric centering with the phrase rhythm instead of front-loading the
  motion, and snap search scrolling to the active row during keyboard repeat.
- Split keybind and command/IPC documentation into dedicated guides, with
  corrected radio and account command details.

## 0.6.4 - _Everything Is A Command_

- Add multi-account/multi-server storage: a global account registry, isolated
  per-account databases/caches/playlists, and migration of the existing
  single-account data root into the first account.
- Add `logout`, `add_account`, and `remove_account` commands, an add-account
  login mode, automatic account switching, and per-account session restoration.
  Remove the top-bar Wipe icon while keeping every `wipe` command available;
  move the last-sync time beside the sync action.
- Rework local playlist creation around command names: `playlist create` takes
  the current track, `playlist add` accepts multiple search-resolved targets
  for local M3U or Subsonic playlists, and mix files use deterministic
  origin/named filenames that overwrite instead of timestamping duplicates.
  Add `radio save [--offline]`.
- Add scoped `shuffle`, `radio`, and `download` IPC commands, including
  current-context defaults, named shuffle/radio targets, artist → album → track
  download paths, local download removal, and current-track download fallback.
- Use the unified Search-overlay engine for command-line argument
  autosuggestions, scoped by the previous command argument, with stale-result
  suppression and quoted completions.
- Make Ctrl-J/Ctrl-K act as universal down/up navigation across lists, search,
  line search, command suggestions and insert modes; keep the smaller command
  line font while restoring the Search overlay's readable font size.
- Fix Tab completion to insert the highlighted auto-suggestion instead of
  always taking the first candidate in the list.
- Smooth the Spotify-style lyric phrase rhythm to 400 ms, marquee overflowing
  now-playing names, keep the queue overlay above playback, dismiss the search
  overlay after a successful Alt action, and soften the queue/search motion.

## 0.6.3 - _Faster Strong Better_

- Fall back to the provider's authenticated `getCoverArt` URL whenever a cached
  cover is missing or fails to decode: library and search rows, album/artist
  page headers and rows, playlist/radio collages and rows, the player bar, the
  queue and fullscreen playback.
- Retain row text, covers and marks across scroll frames, paint the list
  allocation-free with readahead hints, and automatically recenter the list
  after a window resize.
- Route every text box through the shared `TextModal` editor, restore the FPS
  HUD, and darken the lyrics backdrop.
- Add the 100k-row GPUI list benchmark used to compare scroll strategies.

## 0.6.2 - _small fix_

- Restore keyboard focus and key routing on the login screen: the login view
  was returned outside the root key handler, so typing, Tab and Backspace did
  nothing. The form now renders inside the focused root and is editable again.

## 0.6.1 - _Patching_

A patch release for the GPUI shell: smaller modules, calmer search updates, and
one central `Visuals` config for row typography and motion.

- Split the UI monolith into focused `app/`, `views/`, `widgets/` and
  request-family `bridge/` modules; split the test monolith by production
  module and remove the stale dead-code allowance from the UI root.
- Search results now merge by row equality: identical payloads keep their
  rows, cursor, selection and scroll position, and settled rows stay visible
  while the next query is in flight instead of flashing a skeleton.
- Centralize row/queue/search fonts, selected scales, durations and easing in
  `Visuals`. Covers scale in 80 ms; text emphasis settles in 144 ms (80%
  slower), both linear.
- Add regression tests for search-row merging and the visual tokens.
- Bake `dots-fill.svg` and `save-outline.svg` white so the Nix pre-build icon
  check passes again.

## 0.6.0 - _Rework, rewrite. Changing, QT is dropped, gpuUI is implemented. Adjusts to the UI and various other changes._

The Qt/QML front end is gone. Musika now runs on GPUI, Zed's GPU-accelerated
hybrid immediate/retained UI framework, with the whole interface ported to the
new renderer. The backend also gets a leaner memory profile, a reconciling
sync, and a new cover pipeline.

- Retire the QML frontend: `gpuui` is the default build and the only main path.
  Remove `qtbridge`, `qml.rs`, `qml_backend`, the QML tree, the QML keybind and
  palette singletons, QML lint/bench scripts and `.qmllint.ini`; strip Qt from
  the flake and dev shell.
- Port the UI to GPUI: window shell, account header, library scopes and rows,
  album/artist/playlist/radio pages, fullscreen player and lyrics, queue
  drawer, login, search overlay, `/` line search, description overlay, toasts,
  IPC, session restore and the double-q exit flow.
- Bring the QML look across: 72 px list header, 3 px row radius, adaptive row
  heights, hero covers and ambience, hover/selection cover scaling, row marks,
  text wrapping, cover fade-ins, press FX, springy lyrics overlay and a
  cover-seeded dynamic palette.
- Rebuild the motion layer with QML-style behaviour clocks, retarget-from-
  current animations, colour transitions, reduce-motion gates and lyric
  animation driving.
- Add the Spotlight search overlay and a QML-faithful `/` in-surface search:
  topmost routing, Songs/Albums/Artists/Playlists scopes, smartcase match
  painting on library/page/queue/search rows, scrolling, visual selection and
  row-anchored Alt actions.
- Replace the separate scroll paths with one `ScrollModal` engine for library,
  page, queue and search: virtual Rust row windows, adaptive heights, scrolloff
  centre-follow, exact `gg`/`G` landings, stable resize anchoring, band-only
  marks and preload/cover-path caching.
- Keep the native player coupled to the new UI: decoder threads start paused,
  session restore loads paused, album playback replaces the queue, the queue
  opens on the current track, and Radio page rows are cached so Enter plays
  the selected row.
- Cut memory use: streaming `file://` playback in 64 KiB AVIO chunks instead
  of a whole-track buffer, top-K search heaps with a 32 MiB default budget,
  chunked sync that no longer retains two catalog copies, smaller SQLite pools
  and caches, cover sampling instead of full-size decode probes, and a capped
  rayon fan-out.
- Make sync reconcile instead of replace: always fetch the full manifest,
  re-fetch only changed albums, upsert songs and delete stale rows, refuse
  suspicious empty manifests, detect server rescans that re-key album ids and
  fall into a deep pass, with periodic deep syncs catching silent edits.
- Harden the cover pipeline: atomic display-copy writes with truncation
  validation, hero-safe size buckets, thumbnail fallback and backfill,
  resize dedupe/cancellation, async hero loads and no oversized fallbacks.
- Add IPC playback diagnostics and scroll test commands, quiet decoder/cache
  log noise, optimise image codecs in the dev profile, and vendor a Linux
  `xattr` shim for GPUI's `zed-async-tar` dependency.
- Update the README for GPUI, the new build/dev shell and the current startup
  trace marks.

## 0.5.9 - _Squash, simplify, remake, retouch_

The four entry pages become one `PageEntry`, the scroll body is rebuilt around
a single cursor target, and the page headers now carry useful library counts
instead of generic metadata.

- Squash `AlbumEntry`, `ArtistEntry`, `PlaylistEntry` and `RadioEntry` into one
  `PageEntry`: one row model and `ScrollContent`, one header with kind-specific
  slots, one reload/apply funnel and one Home page component. Album notes and
  artist biography share the new home-owned `DescriptionOverlay` reader.
- Reduce the inline description to a three-line preview that opens the shared
  full-window reader with `?`, Enter or a click; the full-page inline notes
  reader is gone.
- Scale the page header from the available width, so wide windows get a larger
  hero title, stars, metadata, subtitle and artist chips.
- Show album metadata as track count, year and whole-hour runtime (or minutes
  below an hour), and artist metadata as album count, year or year span and
  summed runtime.
- Let `Shift-J`/`Shift-K` switch an artist page in place between its album wall
  and complete track list, with Home routing the scope keys to the page first.
- Unify scroll type inserts: Home declares the four global library types,
  `PageEntry` declares Albums/Tracks limited to the artist, and the queue
  declares Queue. Coverless rows scale their type up 1.15x, while `PageEntry`
  rows use the queue's full-page 6% sizing.
- Rewrite `ScrollContent` around `targetY(i) = clamp(i*stride + rowHeight/2 -
  viewHeight/2, minY, maxY)`, with one `NumberAnimation` glide and one
  `sync()` writer; remove the resize timers, anchors, realisation loops,
  teleport flags and persistent scroll offsets.
- Round uniform rows to whole pixels and derive `minY` from the header height
  so Top and G land exactly; drive the cursor target with the pre-refactor
  OutCubic glide feel.
- Drive row highlights from the modal cursor instead of `ListView.currentIndex`.
- Cache Radio page rows for playback, so Enter plays the selected row instead of
  re-running `getSimilarSongs` and starting a different song.
- Document the shared description overlay and artist row scope in the README
  **Binds** page.

## 0.5.8 - _Better login, stuff and new (bind) for Radio - alt arm_

Startup no longer waits for the auth round-trip, the native decoder preloads
the next queue track for gapless playback, and Radio finally plays: a song or
album row seeds a similar-song page from the Alt menu, with its own bind.

- Open Home immediately with the local catalog when stored credentials are
  present and no downloads are needed, while authentication continues in the
  background; give the startup ping an 8 second timeout so a stalled Navidrome
  cannot leave the session pending forever.
- Predecode the next queue track once the current one enters its final 1.5
  seconds. At EOF the decoder switches to it and keeps writing PCM, the sink
  clock is re-anchored and the Player advances its queue index on the next
  pump; repeat-one and repeat-all supply the next URL, and a failed predecode
  falls back to the normal reload.
- Add `getSimilarSongs` to the Subsonic client and a radio page that resolves
  an album seed to its first track or a song seed to its id, renders the
  similar songs through the album/playlist shell with a cover collage, and
  reports the reason when offline or empty.
- Add **Start Radio** to the Alt menu on song and album rows. The north slot
  now carries Add to Queue and Start Radio; `Shift-H`/`Shift-L` cycle the
  aimed slot's verbs, while the favourite slot still steps its rating.
  Visual selections keep their range verbs and do not offer radio.
- Replace the placeholder Radio scope with the real radio page: library
  scopes are Albums, Songs, Artists and Playlists again, and radio opens from
  the row's Alt arm instead of a fifth tab.
- Expose the Alt gesture to the IPC socket with `quick_hold on` / `off`, so
  scripts can arm, aim, cycle and confirm the same menu.
- Add the new `Shift-H`/`Shift-L` Alt bindings and the radio route to the
  README **Binds** page, and clamp a restored session segment to the four
  library scopes.

## 0.5.7 - _More Ergonomics and UIX, then, in under the hood engine stuff_

Album and artist pages now share one live entry page, Alt quick actions stay
available wherever the cursor is, and the player's loading state finally
matches what playback is doing. Under the hood, media streams straight through
FFmpeg and release builds are LTO'd and compressed.

- Keep one live album/artist entry page: same-kind routes update the header and
  row source in place, cross-kind routes replace the page, and a descriptor
  history rehydrates Back without retaining the old QML objects. Reopening the
  current page only refreshes focus.
- Build the artist album wall from the shared `MediaList`/`RowBody` surface
  instead of a duplicate `ScrollPanel` delegate, and size its rows from the
  full Home-sized column rather than the shortened area below the header.
- Keep Alt quick actions armed when the cursor row is outside the realised
  band by anchoring on the viewport, route Alt to Home's active library/radio
  view directly, and pass `rowAccess` into `ScrollContent` so virtual and
  source-model rows stop falling back to the integer model.
- Break the lyrics overscan binding loop: variable-height rows now derive
  `renderOverscan` from the declared row unit instead of measuring the current
  delegate, so `cacheBuffer` no longer feeds back into delegate measurement.
- Stop forcing idle repaint frames: remove the unfocused-window 33 ms timer
  and one-pixel pulse; Qt now repaints only on real changes while idle state
  stays available to diagnostics.
- Re-anchor the track clock on every seek, including while paused, and reset
  the played-frame count on sink reset. Seeking shows the loading affordance
  until the decoder writes the next PCM; loading clears only when the player
  is playing and PipeWire has consumed frames.
- Stream media through the FFmpeg URL path with an AVIO interrupt callback
  bound to the stop flag instead of prefetching the whole file, so first audio
  starts sooner and skipped tracks cancel an in-flight network read. Trace
  `play.requested`, `fetch.first_chunk`, `first.pcm.written` and `fetch.done`.
- Build release binaries with fat LTO, one codegen unit and stripped symbols.
- Enable reqwest's zstd feature for Subsonic JSON/API responses and force
  `Accept-Encoding: identity` on media downloads so byte ranges stay exact.

## 0.5.6 - _Small Ergonomic Patches._

Three small ergonomic fixes keep navigation and playback predictable, and every
bind is now written down in the README.

- Add a README **Binds** page covering the global keymap, list motions, queue
  drawer, fullscreen player, floating search, `/` line search, Alt quick
  actions and the mouse gestures, including count prefixes and sequence
  timeouts.
- Clear repeat mode whenever a new queue starts or the queue cursor jumps to a
  track.
- Make the lyrics overlay a persistent toggle: it remembers that it was
  enabled across the wide inline split, and `?` now closes it as well as
  opening it.
- Leave fullscreen playback when a song, album, artist or playlist search
  result opens its page.
- Add `Shift-Q` as a direct Home jump: it closes the line search, floating
  search and queue drawer, leaves fullscreen and pops every page back to the
  current library scope.

## 0.5.5 - _Warm the live databases, trace the first frame, and prebuild the search catalog._

Startup is measured and warmed end to end: the live databases are opened on
the startup path, release builds can trace the first frame, and the search
catalog is ready by the time the search bar is used. The SQLite write path also
gets per-database durability and a demoted background sync writer.

- Warm `library.db`, `media.db` and their WAL files during database open,
  treating missing files as a normal first run, and move the developer
  diagnostics print off the startup path.
- Split the legacy database absorption into independent library/media halves
  and keep a pre-existing 0-byte older-version file from confusing the
  importer; legacy files are still not deleted automatically.
- Add always-compiled startup marks (`main`, `db.init`, `session.restore`,
  `qapp.new`, `qml.loaded`, `frontend.ready`), enabled by
  `MUSIKA_STARTUP_TRACE=1`.
- Add `MUSIKA_STARTUP_EXIT=1` so the release binary closes after the first
  rendered frame, making the whole startup run easy to measure with
  `hyperfine`.
- Trace cold search results and catalog builds in release builds.
- Prebuild the in-memory search catalog 500 ms after the first frame for the
  hybrid/Nucleo engines, skipping FTS-only and over-budget libraries; the first
  search no longer pays the catalog build cost.
- Keep `library.db` on `FULL` durability (it also holds credentials and
  user-authored state), use WAL `NORMAL` for the media/search pools, bound the
  journal at 64 MiB, run `optimize_on_close`, and checkpoint-truncate only
  after a successful sync.
- Give the background sync write a dedicated single connection and demote its
  SQLx worker to `SCHED_IDLE` + `IOPRIO_CLASS_IDLE`; GUI reads keep their own
  pools.
- Keep Vulkan as the default RHI backend: it measured 515.8 ms versus 527.3 ms
  for OpenGL and 543.2 ms for software in the 15-run release startup
  benchmark, and `QSG_RHI_BACKEND` remains the override.

## 0.5.4 - _How fast can it be? Faster, how fast it needs to be? Even faster, how can I make it faster? I need to research! The *fastest* release yet!_

The fastest release yet. Native playback replaces MPV, the home lists and
queue drawer move onto Rust-owned viewport windows, and the storage, cover and
decoder paths are tuned for a lower, flatter footprint.

- Make the native PipeWire/FFmpeg player the only backend: remove the MPV
  process/socket transport, the Lua MPRIS script and the MPV-only tests and
  runtime packaging.
- Require libpipewire >= 1.6.6, audit the thread-loop/POD-builder path, keep
  Capability Params out of fixed-format setup, and record that FFmpeg owns
  resampling.
- Materialize the current file or HTTP stream in memory once, then seek inside
  the buffer; local and remote tracks no longer reconnect on every seek, and
  the buffer is dropped when the track changes.
- Advance the queue on native end-of-stream, coalesce rapid held seeks without
  holding the seek lock, flush the sink ring immediately on seek, and make
  flush/stale writes callback-owned through a sink write epoch.
- Keep track loads off the Qt thread: a reaper worker owns decoder joins and
  sink resets, HTTP fetches share a client with chunk timeouts and
  cancellation, and QML gets a loading icon with the seek bar disabled.
- Reclaim decoder buffers between skipped tracks by capping glibc at one malloc
  arena, streaming HTTP bodies into the decoder buffer and trimming after the
  join, so skip RSS plateaus instead of accumulating one track per skip.
- Move Albums, Artists and Songs onto Rust count/range viewport windows and a
  count-only QML row provider; only the live viewport keeps row values, and no
  placeholder row is allocated per logical index.
- Virtualize the queue drawer: identity is a lightweight count/index/revision
  message and the drawer requests only its visible row window, removing the
  library-wide queue payload that stalled playback from the Songs tab.
- Share one library MediaList/ListView across Albums, Songs, Artists and
  Playlists, swapping the profile, row source and memory key instead of
  instantiating a per-scope QML view; retire the four scope wrappers.
- Disable ListView delegate reuse and release hidden row slots so scope, order
  and scroll changes no longer retain old delegates, row objects and covers;
  preload requests fetch only the count.
- Stop caching decoded cover pixmaps in Qt's image cache while keeping the
  320 px thumbnail files cached on disk, and keep the fullscreen cover across
  same-album skips.
- Add the gated io_uring cover reader, then reuse one ring with batched reads;
  keep a thread-local reader for single-file calls and add correctness and
  batch benchmark coverage.
- Tune SQLite: FULL durability for library.db, WAL NORMAL for media/search, a
  64 MiB journal limit, `optimize_on_close(400)`, checkpoint-truncate after
  successful syncs only, and a background buffered catalog/WAL warmup.
- Route the bulk replace and FTS rebuild through a dedicated sync pool and
  demote its sqlx worker to SCHED_IDLE plus IOPRIO_CLASS_IDLE, matching the
  truncated Linux comm name and using SYS_ioprio_set directly.
- Parse full queue payloads on the async runtime and hand only a prepared
  generation to the main thread, so mashing play cannot apply a stale queue.
- Recentre the cursor on width resizes as well as height changes, with a
  second 16 ms settle pass after the final row geometry lands.
- Fix the mark-window null fallback expression, keep virtual row role types
  stable, let virtual surfaces override `rowAccess`, and give the artist
  biography the same blurred shadow and translucent panel as AlbumEntry.
- Add module-talk images to the docs.

## 0.5.2 - _Playlists aren't my bunisses_

- Add a real PlaylistEntry page: AlbumEntry's anchors, adaptive rows,
  selection and keys, with per-row song covers and playlist playback.
- Add the golden-ratio playlist header collage. It renders one full cover for
  a single album origin and splits into two or three panes only when the
  playlist draws from multiple albums.
- Playlist tab rows stay coverless; playlist entry rows keep their covers.
- Fetch Subsonic playlist contents lazily on first page open, then build the
  playlist queue from the ordered entries.
- Playlist playback preserves order and duplicates, supports non-local
  Subsonic songs, and routes Enter through `playPlaylist`.
- Add Playlists to the unified search payload and SearchOverlay scope strip,
  including playlist activation.
- Add playlist Alt verbs: Play Playlist and Add to Queue, on both tab rows
  and the page header.
- Persist and restore the last opened playlist page through the session.
- Recentre the cursor row on height changes; width changes keep their
  existing resize anchor.
- Ignore undefined cover URLs in `CoverImage`.
- Back out the sparse `RowModel`/`RowCache` list surfaces and the vendored
  qtbridge patch because the sparse QListModel path triggered a release-only
  reentrancy abort; list surfaces use the stable full-ListModel paths.

## 0.5.1 - _Sparse row windows and range-backed lists_

- Add the `RowModel` sparse QML model and the `RowCache` budget core with
  per-surface generations, LRU eviction, visible-row pinning and a 120-row
  resident ceiling.
- Move Albums, Songs, Artists and the ArtistEntry album wall to 30-row
  virtual windows backed by count/range queries, preserving absolute counts,
  cursor indices, scroll memory and row activation.
- Add album, artist and artist-album count/range queries, including the
  filtered album range path.
- Fix the virtual home lists: import `Theme` into the Album/Artist wrappers,
  bind the virtual model directly, fill rows before the count reset, centre
  the clamped window on the viewport, and bind the optional album filter with
  the correct SQL placeholders.
- Guard `CoverImage` against an undefined cover URL instead of constructing a
  `qrc:/app/qml/undefined` thumbnail.
- Deduplicate the download id filters, completion reporter, album/artist
  selection tail, search row type and SQL column list, generic IN-list binder,
  and offline guard; fix two copied player doc comments.

## 0.5.0 - _First 'Stable' Release._

The first stable release. It gathers the 0.4.12 cover/album work and the
scroll, preload and row-cost stabilization that followed it.

- `AlbumEntry` opens from a search song hit without building a queue, and
the album page is pushed before the playback queue is serialized.

- DPI covers stay stable across width changes, cold display copies no longer
blank the painted cover, and a session-restored cover decodes once.

- The `ScrollModal` is list-only again: row-unit follow, pinned first/last
screenful, realised-tail bottom anchoring, settled resize anchors and the
pre-positioning `gg`/`G` landing path.

- The cover-wall/grid mode is removed; Albums, Songs and the artist page
are list-only.

- Preload heads stay dormant behind a restored page and no longer turn the
startup sync into full hidden-scope loads; row `FontMetrics` are shared per
surface and hover/click lives at the list level.

- `RowMarks` creates its buttons only for rows with a mark, and the album
header got an implicit-width 40% backdrop with a soft blurred shadow.

## 0.4.12 - _Shared QML ownership and screen-sized covers_

- `c8908ea` Share the QML row, motion and mark seams
- `70183b0` Reset the key register when the navigation context changes
- `c6adc6f` Load display-sized cover art for large surfaces

  Cover loading for the album page, artist page and fullscreen player now
  picks a screen/DPR bucket from the painted box instead of decoding the
  provider's full-resolution art. Buckets are reused across resizes, and a
  late full-size payload can no longer overwrite an already-loaded display
  copy.

- Keep display-sized covers stable across width changes: resized files no
  longer derive a missing `.thumb.jpg`, and a late reply for an older size
  bucket is discarded instead of replacing the current cover.

- A song search hit is now a navigation jump: its album page opens with the
  cursor parked on the hit. No queue is built and nothing plays until Enter
  on the album row.

- Open that page from the hit metadata itself, scope album row/info payloads
  to their album id, and keep a cold display cover from swapping in after
  the original has painted.
- Let the cover box settle before decoding, and never swap a display copy in
  after the original has painted: the session-restored AlbumEntry cover now
  loads once instead of reloading through the startup geometry changes.
- Use the old settled resize-anchor pass (next frame + 100 ms) instead of
  snapping on every height event: write contentY directly, preserve a
  manually scrolled Library viewport by its visual top row, and finish the
  repair when an idle window becomes active.
- Rebuild the list follow from the row unit: pin the first/last screenful,
  derive maxY from the row extent (the realised tail wins once it exists),
  clamp contentHeight churn, and keep the cursor visible on settle — so the
  bottom row stays flush and height changes no longer chase stale delegate
  geometry.
- Land `gg`/`G` through the reveal path again: pre-position to the
  row-unit extent, let the target row realise, then settle it, so `G`
  actually loads the bottom instead of waiting for the delegate.
- Capture the row base once and derive rows through Theme.adaptiveRow again,
  so a height resize cannot change the row grid underneath the viewport;
  restore the old count repair and stride-based mark band too.
- After a height resize, if the manual top-row anchor left the cursor
  outside the viewport, recentre it on its target row.
- Remove the grid/cover-wall layout mode: Albums, Songs and ArtistEntry
  are list-only, and Shift-C no longer applies.
- Keep dormant library loaders dormant behind a restored page and skip
  full reloads on preload heads; only the visible scope loads on return to
  Home, and hidden heads warm afterward.
- Share row FontMetrics per surface, move row hover/tap to one list-level
  handler, create mark buttons only when needed, and drop the duplicate
  delegate display margins.
- Give the AlbumEntry identity header a 40% dark backdrop with a soft
  drop shadow so the title, stars and metadata stay legible over the art.

## 0.4.11 - _Cover improvements and other minor_

-  `54beb51`  Use DPI for CoverLoading
-  `f9b588c`  Bound QML cover and search result memory
-  `f2ff9c3`  Keep album track rows out of the Tab cycle
-  `7c80aae`  Add a Recent order backed by created timestamps
-  `74c883f`  Fix for index err
-  `63507c9`  Load the album cover on a background task
-  `d918965`  Restore the saved page and spawn the queue as an overlay
-  `73f1a7e`  Warm the library tabs behind the restored page
-  `9617df0`  Restore the saved album before the first Home frame
-  `f27c552`  Open Home directly when stored credentials exist

## 0.4.10 - _Internal Mechanism, Polishing Search and smaller things_

Notable changes since `v0.4.9`:


- `e027ed5` Sanitize Nucleo query syntax and cover typo matches
- `7709c8e` Log search result latency in debug builds
- `51110a2` proper debug tag in Download/Render sights
- `6919758` Patch only changed search result rows
- `889c4f6` Run DB search readers in parallel
- `35ded39` Render search scopes as raw text
- `2f2872f`  Give the queue drawer a dark 80 percent tint
- `c593951`  Return to Home in the scope an entry was opened from
- `c961c84`  Fix album tab activation after preload
- `65254bf`  Centralize row typography in one row-size function
- `3e2349e`  Preload the first 50 rows of each library tab
- `4c4a366` Load scopes in parallel and make Esc a vi cancel

    - Songs scope loads the whole list instead of a 300-row page.
    - Album, artist and full song payloads shape rows on rayon's full-core
      pool, bypassing the quarter-core background budget (order preserved).
    - Queue drawer: Esc/Ctrl-[ cancel the selection; only q/Ctrl-Q close.
    - Add ARC-46: preload the first 150 rows of each scope at startup.

- `90a9df1ab` Rowbody increase minimal
- `2148e58e3` Scale up Rowbody fontSize

## 0.4.9 — _Rust scroll memory, fullscreen playback, queue/MPV fixes_

Notable changes since `v0.4.8`:

- `5e124b9` Move scroll memory and row shaping into Rust
- `c30c933` Add the fullscreen playback scene with a black stage
- `b511ef5` Fix lyric band follow, track-title actions, and the Alt/Search handoff
- `11e0734` Shape queue rows, throttle astats metadata, and let the cover take the freed lyric width
- `9d73979` Fix the astats filter label and drop the cover underlay
- `5726a2c` Center the lyrics overlay
- `e2e48c1` Reset lyrics scroll on new-track init

## 0.4.8 — _Native QML controls, lighter rendering, quarter-core background cap_

Notable changes since `v0.4.7`:

- Restore the lyric edge fade so the stage no longer paints opaque gradient bands over the text
- Fix the cover backdrop loader by using the low-resolution GPU blur instead of missing `.blur.jpg` files
- Remove the QML WorkerScript row pipeline (Qt 6.11 null QJSEngine warning)
- `b638cdc` Cap background work at a quarter of the cores
- `c9bcdfb` Trim QML rendering and row layout work
- `d766d8a` Show writers in queue rows too
- `716ef82` Show track writers under album track titles
- `0da5f50` Base the icon button on native AbstractButton
- `447156b` Replace the last mouse areas with native scrub sliders
- `ad7d8c4` Start the native QML audit
- `0552c70` Raise the row and cell size clamps by forty percent
- `36138b9` Clamp row text scaling at a readable minimum
- `f38e3ac` Lay out scroll panel segments with Qt Layouts
- `754d806` Route all app text through one smooth AppText

## 0.4.7 — _Well, UI still needs loads of work;_

All commits since `v0.4.6`:

- `37294d3` Render lyrics with curve rasterization at device resolution
- `cae968c` Bottom-align short album track lists
- `a7d396a` Center row titles in their row
- `716a197` Fit and wrap row titles inside their row
- `21b532f` Paint selected rows above their neighbours
- `e4bb449` Use a blurred cover copy with an 80% shadow
- `fbed9ed` Let the blurred cover read through the tone
- `1f67ada` Tone the blurred backdrop with the second-darkest surface
- `06cef85` Stop washing the NowPlaying cover

## 0.4.6 — _Small fixes, small ribcages, small hips, aren't all they easy to grab?_

All commits since `v0.4.5`:

- `d238008` Share one thumbnail decode per cover
- `d3f4b46` Keep the transport core centered around repeat
- `a1677fe` Make album tracks Tab-selectable and deepen the cover shadow
- `a69630d` Anchor the album track scroller to the bottom
- `9c7bff5` Restore a blurred, shadowed cover backdrop
- `becc25f` Restore smooth cover filtering
- `26ef704` Stop washing the page covers
- `b713298` Remove the cover vignette

## 0.4.5 — _Under the flesh, under the clothes..._

All commits since `v0.4.4`:

- `9b84550` Show transient action badges in the lower-right corner
- `ac54f0a` Keep q immediate and quit after the bye animation
- `4db7c34` Shut down as soon as the bye animation ends
- `42fa90e` Add an elegant qq shutdown
- `07501e2` Scale search rows to their available height
- `092f7ee` Log idle transitions in debug builds
- `504e32c` Pace idle frames while the window is unfocused
- `f7662c4` Bounce and fade the repeat control
- `aed6c1a` Add repeat modes and a transport control
- `e5f8f1b` Trim FPS overlay precision
- `1962abf` Add a debug FPS overlay
- `ffa4874` Apply numeric counts to track skipping
- `1eb1f15` Add a debug startup report under the test module
- `534d7fb` Add vulkan-tools to the development shell
- `9f7b995` Add a Vulkan and GPU probe to the test module
- `c40ffb0` Add database and album benchmarks to the test module
- `663b262` Reuse list delegates and skip cover smoothing
- `82d3df8` Extract library state and info slots from the bridge
- `a96c551` Extract auth and download slot bodies from the bridge
- `d1d8341` Propagate digest failures instead of panicking
- `6626ce1` Replace production unwraps with handled failures
- `24acf53` Give each row segment its own box

## 0.4.4 — _I am really starting to like it now, good work Deepseek-chan_

All commits since `v0.4.3`:

- `5ad92b6` Keep rows and grid cells above their minimum size
- `abfd375` Use gradient vignette instead of canvas
- `ba23c5f` Replace the blurred surround with a vignette
- `ed9cd9e` Scale the cover to the rows band
- `7e599bf` Cap the album cover push at three quarters
- `336ece1` Push the album rows below the displayed cover
- `559b59c` Contain the page covers and blur their surround

## 0.4.3 — _Somewhere with defined style_

All commits since `v0.4.2`:

- `7b768a3` Make the artist title and biography Tab stops
- `0caa6eb` Restyle the artist header after the album header
- `1a6395e` Finish paged lists before jumping to the true end
- `82b572a` Teleport numeric scrolls above fifteen rows
- `721043c` Record the bridge helper extraction
- `5e4e5b8` Extract queue publishing and player sync from the bridge
- `3332cd3` Record the mark-window extraction
- `463b674` Extract the mark window from the QML bridge
- `1551451` Record the modularization pass in the task list
- `155152e` Split the mpv process out of the player queue
- `93064dc` Split browse rows and search payloads
- `97339a7` Split library sync and info caches out of the query module
- `aa20d7b` Move process state out of main into app
- `59f7370` Extract session, digest, offline and cache primitives

## 0.4.2 — _Wouldn't that be strange to have so much information?_

All commits since `v0.4.1`:

- `00f5e73` Polish the album page and consolidate tests into test.rs

## 0.4.1 — _Leaner enough to grab by the hips_

All commits since `v0.4.0`:

- `d6d2e4c` Reduce the Rust memory footprint across cache, sync and payloads

## 0.4.0 — _Now its quite charming, how cute_

All commits since `v0.3.16`:

- `0445f61` Add the VI-8a row clipboard: yank anywhere, paste in the queue
- `5ac2d56` Decouple the queue drawer from the fullscreen player
- `a48a215` Close the FIX-UPS audit: reap mpv, dedupe async work

## 0.3.16 — _Scopes, masks and seated headers_

All commits since `v0.3.15`:

- `34def41` rm quit chip
- `d05b142` Seat the album Tracks header against its rows
- `9da668b` Hide artists and playlists with no rows
- `a50fc34` Fade the lyrics edges and hide empty artists
- `61e7a79` Unify library scopes behind Shift-J/K

## 0.3.15 — _A native scroll modal and covers on demand_

All commits since `v0.3.14`:

- `87a3895` Keep deferred scroll work alive with owned timers
- `fbec9e0` Increase lyric fontSize(clamp)
- `fd2becb` Start switched segments at the first row
- `ce651aa` Drop the ambient cover vignette
- `35b7f1b` Fill large list payloads in event-loop batches
- `6fbcdfa` Rebuild the scroll modal on native Qt positioning
- `592a689` Cache covers on demand and decouple the pass from sync
- `28d536d` Rework the fullscreen player around the album name and a queue drawer
- `566c9dc` non-ambient instead
- `ab10402` Rm Q/ESc chip

## 0.3.14 — _Fixups and better AlbumEntry desing_

All commits since `v0.3.13`:

- `111dac4` Make the album art the full-page ambience
- `440bde6` Keep the sync progress bar collapsed
- `e01649c` Keep the sidebar as a collapsed icon rail
- `34a771e` Compute uniform scroll extent from expected rows

## 0.3.13 — _Better UI, and more general stuff_

All commits since `v0.3.12`:

- `7fbbbd2` Rework fullscreen playback layout and glide queue skips

## 0.3.12 — _Leaning, reducing, correcting_

All commits since `v0.3.11`:

- `b13b00d` Keep the startup auto-login when no music is downloaded
- `b8867ff` Wrap the search overlay keybind tips when the panel is narrow
- `109f631` Drive scroll metrics and flags from context profiles
- `a5e9939` Cache cover thumbnails and fix decode DPR
- `653b70a` Use CoverImage in the inferior bar
- `9bc2782` Track MPRIS playback progress and emit seeks
- `bb9f899` Add an mpv Lua MPRIS service
- `c81aaad` Fold four small dependencies into the source
- `bdae1f9` Keep library scroll steady across resizes
- `320b51c` Unify search into one scoped result list
- `0a9d5ef` Bold the title of the cursor row

## 0.3.11 — _A prefetched scroll band and an invisible remainder_

All commits since `v0.3.10`:

- `104b171` Keep the snapped scroll remainder transparent
- `5a4bb72` Prefetch the scroll band and break the row-unit resize loop

## 0.3.10 — _A continuous row unit and a plain scroll follow_

All commits since `v0.3.9`:

- `e920245` Cap rendering and marks to the visible rows
- `abdcae7` Raise the search row height by 30%
- `8a09736` Fold the queue drawer into the fullscreen player
- `34eedd5` Floor adaptive rows during transient pane layout
- `361bad4` Animate queue removals and keep the cursor steady
- `8f75f72` Make adaptive rows continuous and simplify the scroll follow

## 0.3.9 — _The scroll, rebuilt from the row up_

All commits since `v0.3.8`:

- `1b3c891` Lay the search results out in columns
- `7c3fef3` Rebuild the scroll body around whole-row centring
- `4dce9dc` Stabilise the scroll follow across rebuilds, resizes and the content end
- `2ee3c85` Pin the scroll follow at the content ends instead of padding it
- `d072d75` Remake the scroll body around an always-centred follow
- `713fbe4` Restore Qt contentHeight as the scroll extent authority
- `bab6e0f` Glue the end of the scroll to the last row
- `a19b4f9` Re-snap the cursor through multi-frame resize relayouts
- `4d4957f` Make the scroll follow a live frame retarget instead of a fixed animation
- `e9ee8af` Snap the scroll position after a resize instead of gliding
- `e23a005` Reload library lists on width changes, keeping the cursor
- `abad2d3` Refresh derived caches with album changes; fix squeezed scroll tail

## 0.3.8 — _Improving general search and row conformity_

All commits since `v0.3.7`:

- `a588f7e` Scroll: re-centre the cursor after a row-unit resize
- `659ea69` Search: default to the hybrid Nucleo + FTS engine
- `81af5af` Restore the FTS table and keep debug logs gated
- `43623b8` Revert "Search: make Tantivy the only engine"
- `bf31f11` Search: make Tantivy the only engine

## 0.3.7 — _Rouding the Edge... Balling the steel... Run._

All commits since `v0.3.6`:

- `bb462b9` Re-centre lyrics quickly on width changes
- `8da2a5b` ARC-SEARCH: default to the in-process Nucleo index
- `5be6eda` Fix the G/k end-of-list gap in ScrollModal
- `516ed0e` ScrollRevamp phases 1-3 and smoother search/glide feedback
- `a4d95ea` Decouple search and finish the search empty state
- `40c2a3f` Start ScrollRevamp: scroll quick wins and QML warning fixes

## 0.3.6 — _Navigation history and one scroll row model_

All commits since `v0.3.5`:

- `4bfa646` ARC-45 travel history and one scroll row model

## 0.3.5 — _Performance and playback pass_

All commits since `v0.3.4`:

- `3ed4304` Launch mpv with safe hardware decoding
- `de4b10b` PATH: index and chunk the DB paths, trim QML, cache offline, batch ratings
- `a2cef7f` PATH: coalesce mark reads and trim queue, status and metadata paths
- `0704fd8` PATH: share the API client, target maps, page Songs, bound marks

## 0.3.4 — _Local-first rating stars, cover actions and lenient search_

All commits since `v0.3.3`:

- `da196e8` Local-first rating stars, cover cycles and lenient search
- `ac2b5c7` Share the favourite button and put album actions on the cover

## 0.3.3 — _Improve in Favorite System_

All commits since `v0.3.2`:

- `4beeacc` Merge favourite and rating into one system
- `8f625a3` Fix album download mark erased at pass end

## 0.3.2 — _Extras and engine stuff_

All commits since `v0.3.1`:

- `cc14325` Engine optimizations: Vulkan default, lazy segments, NowPlaying loader and acrylic gating
- `4c63971` ARC-IDK1: search UI breathing room and opaque acrylic tint
- `8aa7fc5` Anchor album song title to the duration box

## 0.3.1 — _Optimizing and reducing_

All commits since `v0.3.0`:

- `ff826b0` Combine logical databases into two
- `981704f` Forget the previous queue scroll memory
- `3c4d3c2` Predict offscreen rows and fix queue edge jumps
- `b571eb5` Share one row body across lists and queue
- `bd58920` Split QML backend helpers by purpose

## 0.3.0 — _Reciclagem eh amor_

All commits since `v0.2.2`:

- `85dd21c` Track ARC note and note icon
- `799f391` Share QML spawn, auth and song JSON helpers
- `3e9b786` Share time, directory, atomic-write and QML slot helpers
- `010a398` Recycle colors, QML plumbing and row builders (REC-20..27)
- `9871c50` Recycle persistence, sockets, player and palette (REC-12..19)
- `cadff52` Recycle selects, DB setup and SQL assembly (REC-8..11)
- `973ec2e` Recycle HTTP, lyrics, deletes and song queries (REC-4..7)
- `c4c6424` Dedup API envelopes and fan-out (REC-1..3)
- `724a543` Config flag and configurator groundwork

## 0.2.2 — _Small fixes and patches_

All commits since `v0.2.1`:

- `a7d4bda` Order swaps force a true ScrollContent reset (#bug 4)
- `b99d55a` security build path
- `6373988` tracking

## 0.2.1 — _Scary downloads (and Super Corrections)_

All commits since `v0.2.0`:

- `8ffdf62` README: features, databases, sections, contributions, installation
- `83b22e8` Theme.radius everywhere; favourite lands per row (#bug 3)
- `a10145e` Selection download toggle; wipe all media; bigger biography

## 0.2.0 — _Woah, its pretty usable now! From Garbage to Trash_

All commits since `v0.1.9`:

- `99c7d3d` Queue revision gate; rule-owned downloads; whole-queue shuffle
- `f07aa5f` Tab walks the shell's small actions; ARC-REV filed
- `5e22614` Tab stop for the shuffle chip; endless passes of 30
- `b834c61` VI-7 count register; reusable tab shuffle (rolling 30)

## 0.1.8 — _Push push push!_

All commits since `v0.1.7`:

- `2aecca8` Login: log the online mode on a successful ping

## 0.1.7 — _Talk! Lyrics, Arguments...!_

All commits since `v0.1.61`:

- `67951ac` NowPlaying: lyrics ride the shared scroll modal — soothing 300
  ms follow
- `60a3284` TASKLIST: LYR-8 now rides the shared scroll body (followMs 300)
- `051bbd7` Lyrics: soothing follow 500 ms (was 300)

## 0.1.61 — _Small fix Patch_

All commits since `v0.1.6`:

- `bcdfe1f` AlbumEntry: "Tracks" wording; land row 0 on open (the second-J
  bug)
- `9fb0412` Icon: launcher wordmark black-on-white (white bg, black
  letters)

## 0.1.6 — _Patching a worried heart!_

All commits since `v0.1.5`:

- `7958335` Scroll: keep-alive segment host + far-landing snap
  (SCROLLMODELANALYSIS.md)
- `64746d3` ScrollContent: rewrite the body around SCROLLMODELANALYSIS.md
- `4643500` Scroll: instant landing — a far cursor never walks back
  (analysis §3)

## 0.1.5 — _I am no Model Man_, but here I give everything for you! (A Lie!)

All commits since `v0.1.4`:

- `0d3eff5` Wipe: reload the UI after any wipe — queue covers, palette,
  counts
- `d097c0f` Fullscreen: contained transport/volume bar; lyrics re-centre on
  seek
- `0763115` Search: instant gg/G snaps; retire the mode chip (centred
  placeholder, outline flash)
- `5decec2` TASKLIST: fold the REC batch into Quick wins
- `ccd41fe` Fullscreen: centre the transport until the volume box pushes it
  left
- `1968f0a` AlbumEntry: blink-and-fade the hero cover across the compact flip
- `a6dfcc2` AlbumEntry: dim-and-blur the hero cover across the compact flip
- `03599a5` Search: open the / command line over every surface (ARC-UI-2 M0)
- `8a98d80` NowPlaying: ramp the track title with the window width (UI-57)
- `6967313` Search: row matching with Tab cycling and context-Enter commit
  (ARC-UI-2 M1)
- `1e69c0f` Search: shared input/pop FX, global targets, brand artwork, cache
  probes
- `56a35c5` Search: whole-window buffer, viewport matching, hlsearch blocks,
  slide pop-ups
- `42e4a6a` ScrollContent: adaptive rows — cut a row past a 30% squeeze
  (UI-58)
- `0f028fc` Chrome: retire Ctrl-W (up-edge, H/L scope); ramp bar type; breathe
  collapsed rows
- `fe1421a` Chrome: batch favorite on visual selections; LeftCenter the bar
  title
- `92247ba` Chrome: optimistic favourite heart; centre the empty bar title
- `49a8136` TASKLIST: ARC-44 — playlist.db plan (Subsonic + M3U), P-4
  absorbed
- `d558c44` ScrollContent: ARC-UI-3 list/grid modes — ArtistEntry rides the
  shared body
- `5a4cc4f` ScrollContent: one modal everywhere — MediaList grid,
  ArtistEntry on the panel, sooner squeeze
- `04a5ba2` Icons: rebake the set white; add heart-add-fill, heart-minus and
  the Spinlogo source
- `0875321` TASKLIST: ARC-UI-4 — queue add/remove row marks on the favourite
  scheme
- `5f8662d` Favourites: local flag write + in-place hearts; Playlists:
  playlist.db M0 + the Subsonic list (ARC-44)
- `e1f33be` Lists: filter/order swaps reset to row 0 on an instant snap (no
  follow walk)

## 0.1.4 — _Inertia Creeps_ (Width! Height! All that moves, creeping in our eyes, perhaps, recollect me!)

All commits since `v0.1.3`:

- `93ac03b` UI-57: shared widthScale ramp — status/player chrome; header band
  −30%
- `f5c2ba9` rm unecessary copy of navidrome ref
- `3c5545b` UI-57: responsive list header — title ramp + shrinking band in
  narrow viewports
- `bbcb975` ARC-8: one sync pipeline (spawn_sync) for manual, login and
  auto-login

## 0.1.3 — _Actions! Actions! It's all talk! Talk! Chitat! <-- ifuk, uk_

All commits since `v0.1.2`:

- `031832e` ArtistEntry: Tab cycles the Download/Shuffle/Favorite chip scope
  (shared ring)
- `6817ea4` Alt menu: release-over-neutral cancels (Esc swallowed); click
  tiles fire, click outside closes
- `cff7020` Toast: grows with the message — wrap, near-fullscreen cap, scroll
  fallback
- `3a6ee16` Wipe menu: scoped quadrants via the trashcan Alt menu; SuperiorBar
  panes + Tab scope
- `c5cbfab` DB: fix the artists INSERT (6 values for 7 columns); replace
  regression test
- `a9bc3d8` ARC-7: trim api.rs to the 14 used endpoints — 1894 → 514 lines
- `03b2517` ARC-UI-1: springy zoom-in spawn; arrow-move neutral glyph
- `12a279c` UI-46/VI-4: view-owned follow + model-owned selection; ARC-7/8
  inits
- `9f5da76` VI-4: visual row selection (v/V) — count badge, batch Alt
  queue-add
- `4ea3695` Q-5: windowed mpv playlist — gapless transitions, stream-error
  retry/auto-advance
- `0603994` UI-56: +30% cover-corner favourite mark; ARC-I-4 favourite toggle
  task
- `e7eed95` ARC-I-2: Alt menu in AlbumEntry, album favourite mark;
  cover-corner star in ArtistEntry
- `7bdff13` ARC-I-2/3: initialise AlbumEntry Alt menu and ArtistEntry chip
  keybinds
- `b2f1e90` UI-56: favourites lead with a white heart before the meta in every
  region
- `ff6bdda` ARC-I: Alt menu in the Search overlay (recycled verbs, artist
  hits)

## 0.1.2 — _Alting_ my way into shortcuts!

All commits since `v0.1.1`:

- `10abacd` ARC-UI-1: square Alt frame with bounded gap; halve the option tiles
- `81c1c55` ARC-UI-1: fullscreen Alt menu, recycled QuickActions, SVG verb tiles
- `da6d2d1` ARC-UI-1: board-owned overlay layout — square tiles, window clamp +
  scale ramp
- `bfcedc6` ARC-UI-1: four fixed Alt menu verbs; album_id in song rows for Go
  to Artist
- `7b8a9d5` REC-1..27: initialise all recycler findings in TASKLISTMAJOR
- `ac75c98` Initial Alt_Actions Commit

## 0.1.1 — MUSIKA, Sloppy Release! Amazing Update!

All commits since `v0.1.0`:

- `f81668f` CACHE-9: offline-first auto-login, downloaded-only catalog; UI-55
  quick-win reorg
- `726a462` UI-49/UI-13: search mode chip beside the bar; retire the scroll
  hint
- `891964e` S-9/AUTH-3/DOC-1: Most-played empty search + usage boost, login
  status roles, docs sync
- `bb39e88` UI-55: acrylic panes over ambience; tiled-PNG grain;
  statusRestored fix
- `c6c8c2f` UI-55/LYR-8: acrylic drawer, lyric resume timeout, shared
  ScrollPanel
- `ea78ed3` UI-54: one-step scroll recall (kill the restore flick); held-key
  acceleration
- `aae5d65` UI-54/UI-47: shared ListScroll memory seam, highlight recall;
  search divider z-order
- `221fa26` UI-13/UI-40/UI-54: scroll hints everywhere, palette crossfade,
  page scroll memory
