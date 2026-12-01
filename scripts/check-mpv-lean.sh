#!/usr/bin/env bash
# Verify the lean MPV/FFmpeg runtime against the Navidrome playback surface.
#
# Run from `nix develop` (the dev shell provides ffmpeg for fixture encoding
# and points MUSIKA_MPV_BIN at the packaged audio-only mpv). The shipped
# ffmpegAudio has no encoders by design, so fixtures are generated here, not
# by the runtime.
set -euo pipefail

MPV="${MUSIKA_MPV_BIN:-mpv}"
if ! command -v "$MPV" >/dev/null 2>&1; then
  echo "check-mpv-lean: mpv binary not found: $MPV" >&2
  exit 2
fi
if ! command -v ffmpeg >/dev/null 2>&1; then
  echo "check-mpv-lean: ffmpeg is required for fixture generation" >&2
  exit 2
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/musika-mpv-lean.XXXXXX")
server_pid=""
cleanup() {
  if [ -n "$server_pid" ]; then
    kill "$server_pid" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT

failures=0
pass() { printf '  ok   %s\n' "$*"; }
fail() { printf '  FAIL %s\n' "$*" >&2; failures=$((failures + 1)); }

echo "check-mpv-lean: $($MPV --version 2>/dev/null | head -n1)"

# --- outputs, protocols and compiled-in surface -----------------------------
ao=$("$MPV" --no-config --ao=help 2>&1 || true)
for want in pipewire alsa null; do
  if grep -Eq "(^|[[:space:]])${want}([[:space:]]|$)" <<<"$ao"; then
    pass "audio output $want"
  else
    fail "audio output $want"
  fi
done

protocols=$("$MPV" --no-config --list-protocols 2>&1 || true)
for want in file http https; do
  if grep -Eq "(^|[[:space:]])${want}://" <<<"$protocols"; then
    pass "protocol $want"
  else
    fail "protocol $want"
  fi
done
for bad in rtsp rtmp srt rist udp hls dash ftp sftp gopher ipfs; do
  if grep -Eq "(^|[[:space:]])${bad}://" <<<"$protocols"; then
    fail "unexpected protocol $bad"
  fi
done

ad=$("$MPV" --no-config --ad=help 2>&1 || true)
for want in flac mp3 opus vorbis aac alac ape wavpack tta mpc7 wmav2 dsd_msbf pcm_s16le; do
  if grep -Eq "(^|[[:space:]])${want}([[:space:]]|$)" <<<"$ad"; then
    pass "decoder $want"
  else
    fail "decoder $want"
  fi
done

vd=$("$MPV" --no-config --vd=help 2>&1 || true)
if grep -Eq "no decoders" <<<"$vd"; then
  pass "no video decoders"
else
  for bad in h264 hevc vp9 av1 mpeg2video; do
    if grep -Eq "(^|[[:space:]])${bad}([[:space:]]|$)" <<<"$vd"; then
      fail "unexpected video decoder $bad"
    fi
  done
fi

# --- codec fixture matrix ---------------------------------------------------
# 1-second stereo tone; Opus must be encoded at 48 kHz.
tone=(-f lavfi -i sine=frequency=440:duration=1 -ac 2 -ar 44100)
tone48=(-f lavfi -i sine=frequency=440:duration=1 -ac 2 -ar 48000)
enc() {
  local name=$1; shift
  ffmpeg -hide_banner -loglevel error "${tone[@]}" -c:a "$1" -y "$work/tone.$name" 2>/dev/null
}
enc flac flac
enc mp3 libmp3lame
enc ogg libvorbis
ffmpeg -hide_banner -loglevel error "${tone48[@]}" -c:a libopus -y "$work/tone.opus" 2>/dev/null
enc aac aac
enc wav pcm_s16le
enc aiff pcm_s16be
enc wma wmav2
enc wv wavpack
enc tta tta
enc m4a alac

play() {
  local label=$1; shift
  if timeout 20 "$MPV" --no-config --ao=null --no-video --really-quiet --idle=no --length=0.2 "$@" >/dev/null 2>&1; then
    pass "play $label"
  else
    fail "play $label"
  fi
}

for f in "$work"/tone.*; do
  play "$(basename "$f")" "$f"
done

# --- DSP and transport paths used by the player -----------------------------
play "EQ" --af="lavfi=[equalizer=f=1000:width_type=q:w=1.0:g=3]" "$work/tone.flac"
play "graphic EQ" --af="lavfi=[firequalizer=gain_entry='entry(20,-3);entry(1000,2);entry(10000,-4)']" "$work/tone.flac"
play "ReplayGain" --replaygain=track "$work/tone.flac"
play "fixed samplerate" --audio-samplerate=96000 "$work/tone.flac"
play "seek" --start=0.25 "$work/tone.flac"

# HTTP(S) transport: Navidrome always hands MPV an HTTP(S) stream URL.
port_file="$work/port"
python3 - "$port_file" "$work" <<'PY' >/dev/null 2>&1 &
import http.server
import socketserver
import sys

port_file, directory = sys.argv[1], sys.argv[2]
handler = lambda *args, **kwargs: http.server.SimpleHTTPRequestHandler(
    *args, directory=directory, **kwargs
)
with socketserver.TCPServer(("127.0.0.1", 0), handler) as server:
    with open(port_file, "w", encoding="utf-8") as file:
        file.write(str(server.server_address[1]))
    server.serve_forever()
PY
server_pid=$!
for _ in $(seq 1 100); do
  [ -s "$port_file" ] && break
  sleep 0.05
done
port=$(cat "$port_file" 2>/dev/null || true)
if [ -n "$port" ]; then
  play "HTTP stream" "http://127.0.0.1:${port}/tone.flac"
else
  fail "HTTP stream (could not discover the fixture server port)"
fi

# --- optional size report ---------------------------------------------------
if [ "${1:-}" = "--sizes" ] && command -v nix >/dev/null 2>&1; then
  echo "check-mpv-lean: mpv closure:"
  nix path-info -r --size "$MPV" 2>/dev/null |
    awk '{s+=$2} END {printf "  %.1f MiB NAR in %d paths\n", s/1048576, NR}'
fi

if [ "$failures" -ne 0 ]; then
  echo "check-mpv-lean: $failures check(s) failed" >&2
  exit 1
fi
echo "check-mpv-lean: ok"
