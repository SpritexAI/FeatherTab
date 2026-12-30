#!/usr/bin/env bash
# Build the FeatherTab AppImage.
#
#   ./packaging/build-appimage.sh            # cargo build + package
#   SKIP_BUILD=1 ./packaging/build-appimage.sh
#
# Output: dist/FeatherTab-<version>-<arch>.AppImage
#
# appimagetool is taken from $APPIMAGETOOL or PATH when present;
# otherwise the official continuous build is downloaded into
# dist/.tools and run with --appimage-extract-and-run, so neither
# FUSE nor a system install is needed (works in CI containers).
#
# Note: an AppImage still links the host's glibc and Chromium
# system libraries (NSS, GTK/ATK, X11, ALSA — see the .deb Depends
# list). It is a single-file download, not a fully static binary;
# it targets current Debian/Ubuntu/Mint desktops.
set -euo pipefail

# shellcheck source=packaging/common.sh
. "$(dirname "$0")/common.sh"

VERSION="$(ft_version)"
case "$(uname -m)" in
    x86_64) APPIMAGE_ARCH="x86_64" ;;
    aarch64) APPIMAGE_ARCH="aarch64" ;;
    *)
        echo "error: unsupported architecture $(uname -m)" >&2
        exit 1
        ;;
esac
OUTPUT="$FT_DIST_DIR/FeatherTab-${VERSION}-${APPIMAGE_ARCH}.AppImage"

ft_ensure_tmpdir
ft_build_release
ft_check_release

APPDIR="$FT_DIST_DIR/.staging-appimage/FeatherTab.AppDir"
rm -rf "$FT_DIST_DIR/.staging-appimage"
trap 'rm -rf "$FT_DIST_DIR/.staging-appimage"' EXIT
mkdir -p "$FT_DIST_DIR"

echo "==> Staging AppDir"
ft_stage_runtime "$APPDIR/usr/lib/feathertab"
ft_install_desktop "$APPDIR/usr/share/applications"
ft_install_icons "$APPDIR/usr/share"

# appimagetool wants the desktop entry and icon at the AppDir
# root; the icon file name must match Icon= in the entry.
install -m 0644 "$FT_ROOT/packaging/feathertab.desktop" \
    "$APPDIR/feathertab.desktop"
install -m 0644 "$FT_ROOT/assets/logo.png" "$APPDIR/feathertab.png"
ln -s feathertab.png "$APPDIR/.DirIcon"

# AppRun: same launcher contract as the .deb's /usr/bin script.
cat >"$APPDIR/AppRun" <<'EOF'
#!/bin/sh
# FeatherTab AppImage entry point. The real binary lives with its
# CEF runtime in usr/lib/feathertab inside the AppImage.
APPDIR="${APPDIR:-$(dirname "$(readlink -f "$0")")}"
CEF_PATH="${CEF_PATH:-$APPDIR/usr/lib/feathertab}"
LD_LIBRARY_PATH="$APPDIR/usr/lib/feathertab${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LD_LIBRARY_PATH
export CEF_PATH
exec "$APPDIR/usr/lib/feathertab/feathertab" "$@"
EOF
chmod 0755 "$APPDIR/AppRun"

# Normalize permissions (checkouts can carry setgid/group-write
# bits that must not leak into the package).
find "$APPDIR" -type d -exec chmod 0755 {} + -exec chmod g-s {} +
chmod -R a+rX,go-w "$APPDIR"

# Resolve appimagetool.
APPIMAGETOOL_BIN="${APPIMAGETOOL:-}"
if [ -z "$APPIMAGETOOL_BIN" ] && command -v appimagetool >/dev/null 2>&1; then
    APPIMAGETOOL_BIN="$(command -v appimagetool)"
fi
if [ -z "$APPIMAGETOOL_BIN" ]; then
    TOOLS_DIR="$FT_DIST_DIR/.tools"
    APPIMAGETOOL_BIN="$TOOLS_DIR/appimagetool-${APPIMAGE_ARCH}.AppImage"
    if [ ! -x "$APPIMAGETOOL_BIN" ]; then
        mkdir -p "$TOOLS_DIR"
        URL="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${APPIMAGE_ARCH}.AppImage"
        echo "==> Downloading appimagetool: $URL"
        if command -v curl >/dev/null 2>&1; then
            curl -fL --retry 3 -o "$APPIMAGETOOL_BIN" "$URL"
        elif command -v wget >/dev/null 2>&1; then
            wget -O "$APPIMAGETOOL_BIN" "$URL"
        else
            echo "error: need curl or wget to download appimagetool" >&2
            exit 1
        fi
        chmod +x "$APPIMAGETOOL_BIN"
    fi
fi

echo "==> Building $(basename "$OUTPUT") with $APPIMAGETOOL_BIN"
# --appimage-extract-and-run lets an AppImage-packaged
# appimagetool run without FUSE (CI, containers); a plain binary
# appimagetool ignores unknown AppImage flags only via its own
# runtime, so pass it solely when the tool is itself an AppImage.
case "$APPIMAGETOOL_BIN" in
    *.AppImage)
        ARCH="$APPIMAGE_ARCH" "$APPIMAGETOOL_BIN" \
            --appimage-extract-and-run "$APPDIR" "$OUTPUT" ;;
    *)
        ARCH="$APPIMAGE_ARCH" "$APPIMAGETOOL_BIN" "$APPDIR" "$OUTPUT" ;;
esac
chmod +x "$OUTPUT"

echo "==> Done: $OUTPUT ($(du -h "$OUTPUT" | cut -f1))"
