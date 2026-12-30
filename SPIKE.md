# Spike: egui toolbar + embedded CEF page (X11)

Step 1 from `REQUIREMENT.md`: prove an egui window can host a real
CEF page as a native X11 child window below an egui toolbar.

## Verdict: partially proven — page loads, child window does not stay visible in the test environment

What works:

- CEF initializes inside an eframe/winit process, subprocess
  re-exec handled before any UI state exists.
- A browser is created parented to the winit window's XID
  (`WindowInfo::set_as_child`, Alloy runtime style), and
  `on_after_created` reports a child XID.
- The page really loads: `https://example.com/` finished with
  HTTP 200, and title/address callbacks reached the egui toolbar
  (the toolbar shows "Example Domain").
- The egui toolbar renders above a correctly positioned container
  window (1100x698 at y=52, verified with `xwininfo -tree`).

What does not work yet:

- The CEF child window is destroyed almost immediately after
  creation. It never appears in the X window tree and nothing
  paints in the page area. Chromium logs
  `XGetWindowAttributes failed for window <child XID>` from
  `x11_software_bitmap_presenter.cc` once, then the browser keeps
  running windowless (loads and callbacks continue).

Things already tried, same result every time:

- `multi_threaded_message_loop` and `external_message_pump` +
  `do_message_loop_work()` per frame (current code uses the pump).
- Async `browser_host_create_browser` and sync
  `browser_host_create_browser_sync`.
- Alloy and Chrome runtime styles.
- Parenting directly to the winit/GL window, and parenting to a
  plain mapped X11 container window created by the spike
  (current code).
- Delaying browser creation until the parent window is mapped.
- Keeping the `Browser` reference alive, `was_hidden(0)`,
  `set_focus(1)`, disabling the resize path.
- With and without a window manager (Openbox under Xvfb).
- `--disable-gpu`, `--use-angle=swiftshader`.

Environment caveat: this was tested under Xvfb (no GPU, software
presenter) in a container missing some X11 libraries. The failure
may be specific to that environment. The next test that matters
is the same binary on real hardware (Linux Mint, X11, Intel
HD 520). If the child window also dies there, the fallback paths
are CEF off-screen rendering into an egui texture (proven by
existing egui+CEF integrations, at a CPU/copy cost) or the CEF
Views framework with overlay views (CEF owns the top-level
window, which fights the egui-toolbar design).

Not verified: resize behaviour of the page, input/focus,
navigation, popups (blocked in the spike), fullscreen, clean
shutdown ordering, sandbox (disabled in the spike only).

## Versions

- rustc/cargo 1.101.0 (stable, 2026-12-22)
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
Debian/Ubuntu: `libxkbcommon-x11-0`, `libxcb-xkb1`, plus the
usual Chromium runtime libraries (nss, atk, gbm, asound).

Optional environment variables:

- `SPIKE_IGNORE_CERT_ERRORS=1` — only for test environments
  behind a TLS-intercepting proxy. Never for real browsing.
- `SPIKE_MARKER=/path` — writes a file when the main frame
  finishes loading (used to time screenshots).
- `SPIKE_CACHE=/path` — CEF root cache directory.
- `CEF_PATH=/path` — CEF resources/locales location override.

## Layout

Single spike crate at `crates/feathertab-spike`. It is not the
`ft-core` / `ft-engine` / `ft-ui` structure from the requirement;
that split starts once the embedding question is settled.
