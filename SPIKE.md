# Spike: egui toolbar + CEF page (X11)

Step 1 from `REQUIREMENT.md`: prove an egui window can host a real
CEF page below an egui toolbar. Two rounds:

## Round 1 — native X11 child window: dead end

CEF initialized inside the eframe/winit process, the page loaded
(example.com HTTP 200), and title/address callbacks reached the
egui toolbar. But the CEF child window was destroyed almost
immediately after creation and never painted; the page area stayed
white. Chromium logged `XGetWindowAttributes failed` from its X11
software bitmap presenter once, then kept running windowless.

This was confirmed in both environments that matter:

- Xvfb in the build container (no GPU, software presenter), and
- real hardware: Linux Mint, X11/XFCE, Intel HD Graphics 520 —
  same white page area, toolbar showing "Example Domain".

Variations tried in round 1, all with the same result:
multi-threaded message loop and external pump, async and sync
browser creation, Alloy and Chrome runtime styles, parenting to
the winit/GL window and to a plain X11 container window, delayed
creation, keeping the `Browser` reference alive, `was_hidden(0)`,
`set_focus(1)`, with and without a window manager, `--disable-gpu`,
SwiftShader.

Round 1 merged as PR #1 with these findings.

## Round 2 — off-screen rendering into an egui texture: works

CEF runs windowless (`windowless_rendering_enabled`,
`WindowInfo::set_as_windowless`). `RenderHandler::on_paint`
delivers a BGRA pixel buffer; the egui thread converts it to RGBA
and uploads it as an egui texture drawn below the toolbar.
`view_rect` reports the current page-area size; resizes update the
shared size and call `was_resized()`. Mouse move/click, wheel
scroll and basic keyboard input are forwarded to the browser host
(`send_mouse_*_event`, `send_key_event`).

Verified under Xvfb (2026-12-30):

- example.com loads (HTTP 200) and the actual page content paints
  below the toolbar — screenshot shows the full Example Domain
  page with its scrollbar, toolbar showing address + title.
- Resize: window resized 1100x750 → 800x600 via xdotool; CEF
  repainted at 800x548 and the page reflowed correctly.
- Wheel scroll: synthetic wheel events scrolled the page
  (content moved, "Learn more" link came into view).
- Mouse click is forwarded (focus + click events); a link click
  navigation test was not done.

Not verified: keyboard input into a real text field (code exists,
no field on the test page), link-click navigation, popups
(blocked in the spike), context menus, cursor shapes, drag/drop,
IME (Bangla typing), HiDPI scaling, fullscreen, clean shutdown
ordering, sandbox (disabled in the spike only), performance under
heavy pages or video.

### Cost to keep in mind

Every paint copies the full frame twice: CEF buffer → owned Vec,
then BGRA→RGBA conversion + full texture upload. At 1100x698 that
is ~3 MB per frame, capped at 30 fps by `windowless_frame_rate`.
Dirty rects are ignored in the spike. The real shell should
upload only dirty regions (or use accelerated paint) and measure
CPU/RAM against the low-RAM promise; tab sleep remains the main
saving, since sleeping tabs do not paint at all.

## Versions

- rustc/cargo 1.101.0 (stable, 2026-12-22); note a dependency
  requires rustc >= 1.97, so older toolchains will not build
- `cef` / `cef-dll-sys` 158.1.1+158.0.7 (CEF 158.0.7,
  Chromium 158.0.8127.108), pinned exactly
- `egui` / `eframe` 0.38.1 (glow renderer, X11 only)
- `winit` 0.30, `raw-window-handle` 0.6

## Build and run

```sh
cargo build -p feathertab-spike
LD_LIBRARY_PATH="$PWD/target/debug:$LD_LIBRARY_PATH" \
  ./target/debug/feathertab-spike
```

The CEF runtime files (`libcef.so`, `.pak` files, `locales/`)
are copied next to the binary by the build; `LD_LIBRARY_PATH`
makes the loader find `libcef.so`. System packages needed on
Debian/Ubuntu/Mint: `libxkbcommon-x11-0`, `libxcb-xkb1`, plus the
usual Chromium runtime libraries (nss, atk, gbm, asound). On
Mint these are typically already installed; if the binary panics
with `libxkbcommon-x11.so could not be loaded`, install
`libxkbcommon-x11-0`.

Optional environment variables:

- `SPIKE_IGNORE_CERT_ERRORS=1` — only for test environments
  behind a TLS-intercepting proxy. Never for real browsing.
- `SPIKE_MARKER=/path` — writes a file once the page has loaded
  and painted non-blank content (used to time screenshots).
- `SPIKE_CACHE=/path` — CEF root cache directory.
- `CEF_PATH=/path` — CEF resources/locales location override.

## Layout

Single spike crate at `crates/feathertab-spike`. It is not the
`ft-core` / `ft-engine` / `ft-ui` structure from the requirement;
that split starts now that the embedding question is settled:
off-screen rendering into an egui texture is the path.

> Update (core shell step): the spike crate has been removed and
> its mechanism now lives in `crates/ft-engine`, behind the
> `ft-core` / `ft-ui` / `feathertab` split. This file stays as
> the record of how the embedding question was settled. The
> `SPIKE_*` environment variables above became `FEATHERTAB_*`.
