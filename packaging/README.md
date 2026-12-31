# FeatherTab packaging

FeatherTab ships for Linux as a `.deb` (Debian / Ubuntu / Linux
Mint) and an AppImage (single-file download). Both bundle the
full CEF runtime next to the binary — there is no separate CEF
install — and both are built by the scripts in this directory,
locally or by the `Packaging` GitHub Actions workflow
(`.github/workflows/packaging.yml`, manual dispatch or a `v*`
tag; the packages land as workflow artifacts with SHA-256 sums).

Version: the workspace version in `Cargo.toml` (0.1.3).

## Install

### .deb (recommended on Debian/Ubuntu/Mint)

Download `feathertab_0.1.3_amd64.deb`, then:

```sh
sudo apt install ./feathertab_0.1.3_amd64.deb
feathertab
```

`apt install ./…` (not `dpkg -i`) so the Chromium system
libraries FeatherTab depends on — NSS, ATK, GBM, ALSA, X11/xkb —
are pulled in automatically. FeatherTab then appears in the
application menu as **FeatherTab** and can be set as the default
browser (it registers for `http`/`https` and HTML files).

Uninstall with `sudo apt remove feathertab`. Your profile
(history, bookmarks, settings) stays in
`~/.local/share/feathertab/` and the CEF cache in
`~/.cache/feathertab/`; delete those folders to remove them too.

### AppImage

Download `FeatherTab-0.1.3-x86_64.AppImage`, then:

```sh
chmod +x FeatherTab-0.1.3-x86_64.AppImage
./FeatherTab-0.1.3-x86_64.AppImage
```

No install step. Note the AppImage still uses the host's glibc
(≥ 2.35) and Chromium system libraries (NSS, ATK, X11, ALSA…),
so it targets current Debian/Ubuntu/Mint desktops rather than
being fully self-contained. If it fails to start on a minimal
system, install the same libraries the `.deb` depends on (see
`Depends:` in `build-deb.sh`).

## Run

```sh
feathertab                     # New Tab page
feathertab https://example.com # open a page (also from the menu)
```

FeatherTab is X11-first today (on Wayland it runs through
XWayland). The CEF sandbox is currently disabled in the engine
(`no_sandbox` in `crates/ft-engine`), so the bundled
`chrome-sandbox` helper is not setuid; enabling the sandbox is
future work and will be called out in release notes when it
lands.

## Build the packages yourself

Requirements: Rust (stable), the system libraries from
`.github/workflows/ci.yml`, `dpkg-deb` for the .deb, and
optionally `python3` + Pillow for resized hicolor icons
(without it the icon is installed to `share/pixmaps` instead).
`appimagetool` is downloaded automatically on first AppImage
build if it is not on `PATH`.

```sh
./packaging/build-deb.sh        # cargo build --release + .deb
./packaging/build-appimage.sh   # cargo build --release + AppImage
SKIP_BUILD=1 ./packaging/build-deb.sh   # reuse target/release
```

Output lands in `dist/` (git-ignored). Useful knobs:
`VERSION=`, `DIST_DIR=`, `CARGO_TARGET_DIR=`, `STRIP=0` (keep
symbols — the unstripped `libcef.so` is ~1.4 GB, so packages are
stripped by default), `APPIMAGETOOL=/path/to/appimagetool`.

### Layout inside both packages

```
/usr/bin/feathertab              launcher (AppRun in the AppImage)
/usr/lib/feathertab/feathertab   real binary (RUNPATH $ORIGIN)
/usr/lib/feathertab/libcef.so    CEF runtime + *.pak, icudtl.dat,
                                 v8_context_snapshot.bin, locales/,
                                 SwiftShader/Vulkan, CREDITS.html
/usr/share/applications/feathertab.desktop
/usr/share/icons/hicolor/*/apps/feathertab.png   (from assets/logo.png)
```

The launcher execs the real binary and defaults `CEF_PATH` to
the runtime directory; a `CEF_PATH` you set yourself wins.

## RAM comparison (method — not yet measured)

FeatherTab's claim is many tabs at low RAM via tab sleep, and
the toolbar pill already shows FeatherTab's own process-tree
RSS. A fair comparison against Brave/Chrome has **not** been
run yet — no Brave or Chrome was available in the packaging
environment — so no numbers are claimed here. The method to
run on the Mint daily-driver machine:

1. Same machine, fresh profiles, same 30 URLs (a fixed list:
   news, docs, video, social, webmail…) opened in each browser,
   left idle 35 minutes so FeatherTab's 30-minute tab sleep
   engages (Brave/Chrome memory-saver left at its default).
2. Measure total process-tree RSS per browser:
   `ps -o rss= -g <pgid>` summed, or `smem -t -P feathertab`
   (PSS, fairer with shared pages) — record both, plus the
   toolbar pill reading for FeatherTab as a cross-check.
3. Wake 5 tabs in each, measure again; record wake latency
   roughly (click → painted).
4. Repeat with 10 and 50 tabs. Publish the URL list, versions
   and raw numbers with any claim.
