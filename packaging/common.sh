# Shared helpers for the FeatherTab packaging scripts.
# Sourced by build-deb.sh and build-appimage.sh; not run directly.
#
# Layout contract (both formats): the real binary and every CEF
# runtime file live together in one private directory
# (usr/lib/feathertab). The binary's RUNPATH is $ORIGIN, so the
# loader finds libcef.so next to it, and CEF finds its .pak
# resources, icudtl.dat and locales/ next to libcef.so. A thin
# launcher (usr/bin/feathertab in the .deb, AppRun in the
# AppImage) execs the real binary and points CEF_PATH at that
# directory unless the user already set it.

# Repository root, wherever the caller invoked the script from.
FT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
FT_TARGET_DIR="${CARGO_TARGET_DIR:-$FT_ROOT/target}"
FT_RELEASE_DIR="$FT_TARGET_DIR/release"
FT_DIST_DIR="${DIST_DIR:-$FT_ROOT/dist}"

# Version comes from the workspace Cargo.toml so the package can
# never drift from the binary's own version.
ft_version() {
    if [ -n "${VERSION:-}" ]; then
        printf '%s\n' "$VERSION"
        return
    fi
    awk '
        /^\[workspace\.package\]/ { in_pkg = 1; next }
        /^\[/ { in_pkg = 0 }
        in_pkg && /^version[[:space:]]*=/ {
            gsub(/[" ]/, "", $3); print $3; exit
        }
    ' "$FT_ROOT/Cargo.toml"
}

# Debian architecture name for this machine.
ft_deb_arch() {
    if command -v dpkg >/dev/null 2>&1; then
        dpkg --print-architecture
        return
    fi
    case "$(uname -m)" in
        x86_64) echo amd64 ;;
        aarch64) echo arm64 ;;
        *) uname -m ;;
    esac
}

# dpkg-deb/mksquashfs spool the ~400 MB payload through TMPDIR;
# a small tmpfs /tmp (512 MB is common) runs out mid-compression.
# Default to a temp dir under dist/ unless the caller set TMPDIR.
ft_ensure_tmpdir() {
    if [ -z "${TMPDIR:-}" ]; then
        TMPDIR="$FT_DIST_DIR/.tmp"
        export TMPDIR
    fi
    mkdir -p "$TMPDIR"
}

# Build the release binary unless SKIP_BUILD=1 (CI builds once and
# packages both formats from the same artifacts).
ft_build_release() {
    if [ "${SKIP_BUILD:-0}" = "1" ]; then
        echo "==> SKIP_BUILD=1: reusing $FT_RELEASE_DIR"
        return
    fi
    export PATH="$HOME/.cargo/bin:$PATH"
    echo "==> cargo build --release"
    (cd "$FT_ROOT" && cargo build --release)
}

# CEF runtime files that must sit next to the binary. The cef
# crate's build copies them into target/release; if one is
# missing the package would install a browser that cannot start,
# so fail loudly instead.
FT_CEF_FILES="
libcef.so
chrome_100_percent.pak
chrome_200_percent.pak
resources.pak
icudtl.dat
v8_context_snapshot.bin
libvk_swiftshader.so
libvulkan.so.1
vk_swiftshader_icd.json
chrome-sandbox
CREDITS.html
"

ft_check_release() {
    local missing=0 f
    if [ ! -x "$FT_RELEASE_DIR/feathertab" ]; then
        echo "error: $FT_RELEASE_DIR/feathertab not found (build first)" >&2
        missing=1
    fi
    for f in $FT_CEF_FILES; do
        if [ ! -e "$FT_RELEASE_DIR/$f" ]; then
            echo "error: CEF runtime file missing: $FT_RELEASE_DIR/$f" >&2
            missing=1
        fi
    done
    if [ ! -d "$FT_RELEASE_DIR/locales" ]; then
        echo "error: CEF locales missing: $FT_RELEASE_DIR/locales" >&2
        missing=1
    fi
    [ "$missing" -eq 0 ] || exit 1
}

# Copy the binary + CEF runtime into $1 (the private lib dir) and
# strip the copies. libcef.so ships with symbols (~1.4 GB); the
# stripped copy is what every Chromium-family package installs.
# Set STRIP=0 to keep symbols for debugging a packaged build.
ft_stage_runtime() {
    local dest="$1" f
    mkdir -p "$dest"
    install -m 0755 "$FT_RELEASE_DIR/feathertab" "$dest/feathertab"
    for f in $FT_CEF_FILES; do
        case "$f" in
            *.so|*.so.1|chrome-sandbox)
                install -m 0755 "$FT_RELEASE_DIR/$f" "$dest/$f" ;;
            *)
                install -m 0644 "$FT_RELEASE_DIR/$f" "$dest/$f" ;;
        esac
    done
    cp -r "$FT_RELEASE_DIR/locales" "$dest/locales"
    chmod -R a+rX "$dest/locales"

    if [ "${STRIP:-1}" = "1" ] && command -v strip >/dev/null 2>&1; then
        echo "==> Stripping binary and CEF libraries"
        strip --strip-unneeded \
            "$dest/feathertab" \
            "$dest/libcef.so" \
            "$dest/libvk_swiftshader.so" \
            "$dest/libvulkan.so.1"
    fi
}

# Install the desktop entry into $1 (a share/applications dir).
# $2 overrides the Exec line (the AppImage desktop file at the
# AppDir root must say Exec=feathertab with no path; the .deb one
# resolves through /usr/bin on PATH — both use the same entry).
ft_install_desktop() {
    local dest_dir="$1"
    mkdir -p "$dest_dir"
    install -m 0644 "$FT_ROOT/packaging/feathertab.desktop" \
        "$dest_dir/feathertab.desktop"
}

# Install icons under $1 (a share/ dir) from assets/logo.png.
# Resizes into the hicolor theme when python3 + Pillow are
# available; otherwise installs the original into pixmaps, which
# desktop environments also search. Either way Icon=feathertab
# resolves.
ft_install_icons() {
    local share_dir="$1"
    if python3 -c 'import PIL' >/dev/null 2>&1; then
        python3 - "$FT_ROOT/assets/logo.png" "$share_dir" <<'PYEOF'
import os
import sys

from PIL import Image

src, share = sys.argv[1], sys.argv[2]
logo = Image.open(src).convert("RGBA")
for size in (256, 128, 64, 48):
    dest_dir = os.path.join(
        share, "icons", "hicolor", f"{size}x{size}", "apps"
    )
    os.makedirs(dest_dir, exist_ok=True)
    logo.resize((size, size), Image.LANCZOS).save(
        os.path.join(dest_dir, "feathertab.png")
    )
PYEOF
    else
        echo "note: python3/Pillow not found; installing icon to pixmaps only"
        mkdir -p "$share_dir/pixmaps"
        install -m 0644 "$FT_ROOT/assets/logo.png" \
            "$share_dir/pixmaps/feathertab.png"
    fi
}
