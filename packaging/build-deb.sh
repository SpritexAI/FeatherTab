#!/usr/bin/env bash
# Build the FeatherTab .deb package.
#
#   ./packaging/build-deb.sh            # cargo build + package
#   SKIP_BUILD=1 ./packaging/build-deb.sh
#
# Output: dist/feathertab_<version>_<arch>.deb
#
# Install layout:
#   /usr/bin/feathertab            launcher script
#   /usr/lib/feathertab/           real binary + CEF runtime
#   /usr/share/applications/       desktop entry
#   /usr/share/icons/hicolor/      app icon
#   /usr/share/doc/feathertab/     copyright + changelog
set -euo pipefail

# shellcheck source=packaging/common.sh
. "$(dirname "$0")/common.sh"

VERSION="$(ft_version)"
ARCH="$(ft_deb_arch)"
PKG_NAME="feathertab_${VERSION}_${ARCH}.deb"

command -v dpkg-deb >/dev/null 2>&1 || {
    echo "error: dpkg-deb not found (install the dpkg package)" >&2
    exit 1
}

ft_ensure_tmpdir
ft_build_release
ft_check_release

STAGE="$FT_DIST_DIR/.staging-deb"
rm -rf "$STAGE"
trap 'rm -rf "$STAGE"' EXIT
mkdir -p "$FT_DIST_DIR"

echo "==> Staging .deb contents"
ft_stage_runtime "$STAGE/usr/lib/feathertab"
ft_install_desktop "$STAGE/usr/share/applications"
ft_install_icons "$STAGE/usr/share"

# Launcher: CEF subprocesses re-exec the real binary, so this
# script only runs for the browser process. CEF_PATH defaults to
# the runtime directory; a user-set CEF_PATH wins.
mkdir -p "$STAGE/usr/bin"
cat >"$STAGE/usr/bin/feathertab" <<'EOF'
#!/bin/sh
# FeatherTab launcher: the real binary lives with its CEF runtime
# in /usr/lib/feathertab (libcef.so must sit next to it).
CEF_PATH="${CEF_PATH:-/usr/lib/feathertab}"
LD_LIBRARY_PATH="/usr/lib/feathertab${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export LD_LIBRARY_PATH
export CEF_PATH
exec /usr/lib/feathertab/feathertab "$@"
EOF
chmod 0755 "$STAGE/usr/bin/feathertab"

# Documentation: copyright (GPL-3.0) and a minimal changelog.
DOC_DIR="$STAGE/usr/share/doc/feathertab"
mkdir -p "$DOC_DIR"
cat >"$DOC_DIR/copyright" <<'EOF'
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: FeatherTab
Source: https://github.com/SpritexAI/FeatherTab

Files: *
Copyright: Mohammad Sijan / SpritexAI
License: GPL-3.0-only

License: GPL-3.0-only
 This program is free software: you can redistribute it and/or modify
 it under the terms of the GNU General Public License as published by
 the Free Software Foundation, version 3 of the License.
 .
 On Debian systems, the complete text of the GNU General Public
 License version 3 can be found in /usr/share/common-licenses/GPL-3.
 .
 The bundled Chromium Embedded Framework runtime is covered by the
 licenses in /usr/lib/feathertab/CREDITS.html.
EOF
cat >"$DOC_DIR/changelog.Debian" <<EOF
feathertab ($VERSION) unstable; urgency=medium

  * FeatherTab $VERSION: core shell, multi-tab, history/bookmarks/
    settings, tab sleep, New Tab page, settings/history/bookmarks
    screens, downloads, .deb and AppImage packaging.

 -- Mohammad Sijan <contact@sijan.pro.bd>  $(date -R)
EOF
gzip -9n "$DOC_DIR/changelog.Debian"

# Control file. Depends covers libcef.so's DT_NEEDED entries plus
# the libraries the egui/winit shell dlopens (xkbcommon-x11,
# xcb-xkb, GL/EGL, Xcursor/Xi). The t64 alternatives cover the
# Ubuntu 24.04 / Debian trixie library transition; older releases
# (Mint 21, Ubuntu 22.04) resolve the second name.
mkdir -p "$STAGE/DEBIAN"
INSTALLED_SIZE="$(du -sk "$STAGE/usr" | cut -f1)"
cat >"$STAGE/DEBIAN/control" <<EOF
Package: feathertab
Version: $VERSION
Section: web
Priority: optional
Architecture: $ARCH
Installed-Size: $INSTALLED_SIZE
Maintainer: Mohammad Sijan <contact@sijan.pro.bd>
Homepage: https://github.com/SpritexAI/FeatherTab
Depends: libc6 (>= 2.35), libgcc-s1, libglib2.0-0t64 | libglib2.0-0, libnspr4, libnss3, libatk1.0-0t64 | libatk1.0-0, libatk-bridge2.0-0t64 | libatk-bridge2.0-0, libatspi2.0-0t64 | libatspi2.0-0, libdbus-1-3, libcups2t64 | libcups2, libx11-6, libxcomposite1, libxdamage1, libxext6, libxfixes3, libxrandr2, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libxcb-xkb1, libgbm1, libexpat1, libcairo2, libpango-1.0-0, libudev1, libasound2t64 | libasound2, libgl1, libegl1
Description: Many tabs, low RAM — a lightweight Rust browser
 FeatherTab is a Linux-first web browser with a native Rust/egui
 shell on the Chromium Embedded Framework (CEF). Inactive tabs
 sleep automatically and the toolbar always shows how much memory
 is in use, so a hundred open tabs stay calm. No tracking, no
 telemetry, no account required.
EOF

# Normalize permissions: dpkg-deb rejects a group-writable
# control directory, and checkouts can carry setgid/group-write
# bits that must not leak into the package.
find "$STAGE" -type d -exec chmod 0755 {} + -exec chmod g-s {} +
chmod -R a+rX,go-w "$STAGE"

echo "==> Building $PKG_NAME"
# xz for compatibility with older dpkg (Mint 21 / Ubuntu 22.04);
# zstd would be faster but needs a newer dpkg on the install side.
dpkg-deb --build --root-owner-group -Zxz "$STAGE" "$FT_DIST_DIR/$PKG_NAME"

echo "==> Done: $FT_DIST_DIR/$PKG_NAME ($(du -h "$FT_DIST_DIR/$PKG_NAME" | cut -f1))"
