#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT_DIR"

VERSION="${1:-}"
if [ -z "$VERSION" ]; then
    VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)"
fi
if [ -z "$VERSION" ]; then
    echo "error: could not determine package version" >&2
    exit 1
fi

if [ ! -x "$ROOT_DIR/target/release/musika" ] || [ ! -x "$ROOT_DIR/target/release/musika-ui" ]; then
    echo "error: release binaries missing under target/release/; run cargo build --release --locked --bins first" >&2
    exit 1
fi

WORK_DIR="$ROOT_DIR/build/appimage"
APPDIR="$WORK_DIR/AppDir"
DIST_DIR="$ROOT_DIR/dist"
LINUXDEPLOY="$WORK_DIR/linuxdeploy-x86_64.AppImage"
OUTPUT_PATH="$DIST_DIR/Musika-${VERSION}-x86_64.AppImage"

rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" \
    "$APPDIR/usr/share/musika/icons" \
    "$APPDIR/usr/share/applications" \
    "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
    "$DIST_DIR"

install -m755 "$ROOT_DIR/target/release/musika" "$APPDIR/usr/bin/musika"
install -m755 "$ROOT_DIR/target/release/musika-ui" "$APPDIR/usr/bin/musika-ui"
install -m644 "$ROOT_DIR/src/icons/"*.svg "$APPDIR/usr/share/musika/icons/"

install -m644 "$ROOT_DIR/musika.desktop" "$APPDIR/usr/share/applications/musika.desktop"
desktop-file-validate "$APPDIR/usr/share/applications/musika.desktop"

install -m644 "$ROOT_DIR/src/icons/musika.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/musika.svg"
for size in 16 24 32 48 64 128 256 512; do
    install -d "$APPDIR/usr/share/icons/hicolor/${size}x${size}/apps"
    rsvg-convert -w "$size" -h "$size" \
        "$ROOT_DIR/src/icons/musika.svg" \
        -o "$APPDIR/usr/share/icons/hicolor/${size}x${size}/apps/musika.png"
done

chmod +x "$ROOT_DIR/packaging/appimage/AppRun"

if [ ! -x "$LINUXDEPLOY" ]; then
    curl -fsSL \
        -o "$LINUXDEPLOY" \
        "https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage"
    chmod +x "$LINUXDEPLOY"
fi

rm -f "$OUTPUT_PATH"
APPIMAGE_EXTRACT_AND_RUN=1 \
ARCH=x86_64 \
VERSION="$VERSION" \
OUTPUT="$OUTPUT_PATH" \
    "$LINUXDEPLOY" \
    --appdir "$APPDIR" \
    --executable "$APPDIR/usr/bin/musika" \
    --executable "$APPDIR/usr/bin/musika-ui" \
    --desktop-file "$APPDIR/usr/share/applications/musika.desktop" \
    --icon-file "$APPDIR/usr/share/icons/hicolor/256x256/apps/musika.png" \
    --custom-apprun "$ROOT_DIR/packaging/appimage/AppRun" \
    --output appimage

if [ ! -s "$OUTPUT_PATH" ]; then
    echo "error: expected AppImage at $OUTPUT_PATH was not created" >&2
    exit 1
fi

chmod +x "$OUTPUT_PATH"
version_output="$(APPIMAGE_EXTRACT_AND_RUN=1 "$OUTPUT_PATH" --version)"
echo "Smoke test output: $version_output"
case "$version_output" in
    *musika*) ;;
    *)
        echo "error: unexpected --version output: $version_output" >&2
        exit 1
        ;;
esac
