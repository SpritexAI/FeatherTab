<div align="center">

<img src="assets/logo.png" width="128" alt="FeatherTab logo" />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/wordmark-dark.png" />
  <img src="assets/wordmark-light.png" width="320" alt="FeatherTab" />
</picture>

<img src="https://readme-typing-svg.demolab.com?font=Inter&weight=600&size=22&duration=2600&pause=900&color=08B8A8&center=true&vCenter=true&width=560&lines=Tabs+as+light+as+feathers.;Many+tabs.+Low+RAM.;A+lightweight+Rust+browser." alt="Tabs as light as feathers" />

<p>
  <img src="https://img.shields.io/badge/status-in%20development-08B8A8?style=flat-square" alt="Status: in development" />
  <img src="https://img.shields.io/badge/platform-Linux%20first-12151C?style=flat-square&logo=linux&logoColor=white" alt="Platform: Linux first" />
  <img src="https://img.shields.io/badge/Rust-egui%20%2B%20CEF-DEA584?style=flat-square&logo=rust&logoColor=white" alt="Rust, egui and CEF" />
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-0A4DEB?style=flat-square" alt="License: GPL-3.0" /></a>
</p>

**A browser that stays calm with a hundred tabs open.**

</div>

![FeatherTab New Tab screen](docs/design/screens/01-new-tab-dark.png)

## Why FeatherTab

I keep too many tabs open and my laptop pays for it. Chrome and Brave eat
RAM. The lightweight browsers I tried are light, but they look and feel
unfinished — I don't want to use them every day.

FeatherTab is my answer: real Chromium compatibility, a native Rust
shell, and a design I'd actually enjoy opening. The promise is simple —
**many tabs, low RAM** — and the browser proves it while you use it:
inactive tabs sleep automatically, and the toolbar always shows how much
memory is in use and how many tabs are asleep.

No tracking. No telemetry. No account required.

## Highlights

- 🪶 **Tab sleep** — inactive tabs sleep automatically (30 minutes by
  default), with exceptions for audio and pinned tabs. Sleep any tab, or
  all inactive tabs, from any menu.
- 📊 **Visible RAM** — a live memory pill in the toolbar and a Tab sleep
  card on the New Tab page showing what sleeping saved you.
- 🎨 **Designed, not assembled** — dark and light themes, wallpaper,
  focus mode, command palette, keyboard-first everything.
- 🦀 **Native Rust shell** — egui UI, CEF (Chromium) engine, SQLite for
  local data. No Electron, no HTML UI.
- 🐧 **Linux first** — built and tested daily on Linux Mint, packaged as
  .deb and AppImage. Windows and macOS later.

## Design

Every screen is designed before it's built, and the exports live in this
repo under [`docs/design/`](docs/design/README.md):

| New Tab (dark) | New Tab (light) |
|---|---|
| ![New Tab dark](docs/design/screens/01-new-tab-dark.png) | ![New Tab light](docs/design/screens/02-new-tab-light.png) |

| Search | Settings |
|---|---|
| ![Search dropdown](docs/design/screens/03-search-keyboard-focus.png) | ![Settings](docs/design/screens/08-settings.png) |

Brand: Teal `#08B8A8` · Blue `#0A4DEB` · Ice `#D1F5FF` · Ink `#12151C`,
set in Inter.

## Roadmap

- [x] **Feasibility spike** — egui window with a real CEF page embedded
      under a native toolbar (X11). Result: CEF renders off-screen
      into an egui texture; see [SPIKE.md](SPIKE.md)
- [x] Core shell — window, tab bar, address bar, navigation, one real tab
- [x] Multi-tab — open, close, switch; one CEF browser per tab
- [x] `ft-core` — history, bookmarks, settings, persistence, tests
- [x] Tab sleep — automatic after inactivity (30 min default,
      configurable), Ctrl+Shift+S to sleep inactive tabs now,
      pinned tabs exempt, wake on click, real process-tree RAM
      pill in the toolbar
- [x] New Tab page — greeting, search, shortcuts, Continue and
      Tab sleep cards, dark/light themes
- [x] Remaining screens — Settings (`about:settings`), History
      (`about:history`), Bookmarks (`about:bookmarks`), main and
      tab context menus, find bar (Ctrl+F), permission prompts
      (camera/mic/location/notifications, Block by default)
- [x] Downloads — CEF download handler saving to the XDG
      download directory with sanitized, collision-free names,
      toolbar popover with progress and cancel, Downloads page
      (`about:downloads`, Ctrl+J), open / show-in-folder, and
      download history in the SQLite profile
- [x] Packaging — .deb and AppImage build scripts with the CEF
      runtime bundled, desktop entry and icon, and a CI packaging
      workflow (manual/tag) uploading both as artifacts

The full plan, scope and reasoning are in
[REQUIREMENT.md](REQUIREMENT.md).

## Project structure

```
feathertab/
├── crates/
│   ├── feathertab/   # main binary
│   ├── ft-core/      # tabs, tab sleep, history, bookmarks, settings
│   ├── ft-engine/    # CEF wrapper — all unsafe code stays here
│   └── ft-ui/        # egui chrome: tab bar, address bar, menus, theme
├── assets/           # app icon, bundled fonts
├── docs/design/      # design screen exports
└── packaging/        # .deb and AppImage
```

## Status

Early development. There is no release yet. The spike proved CEF
off-screen rendering into an egui texture (see [SPIKE.md](SPIKE.md));
on that sit the core shell, multi-tab (one CEF browser per tab),
SQLite history/bookmarks/settings, tab sleep with a live RAM
pill, the native New Tab page, and the Settings, History and
Bookmarks screens with menus, find-in-page and permission
prompts, downloads with a toolbar popover and history
page, and .deb/AppImage packaging. Star the repo to follow
along; issues and discussion are welcome, especially from people who
also keep too many tabs open.

## Install (Linux)

Packages are built by the `Packaging` CI workflow (manual runs
and version tags) and by the scripts in
[`packaging/`](packaging/README.md):

```sh
sudo apt install ./feathertab_0.1.3_amd64.deb   # Debian/Ubuntu/Mint
chmod +x FeatherTab-0.1.3-x86_64.AppImage       # or the AppImage
./FeatherTab-0.1.3-x86_64.AppImage
```

See [`packaging/README.md`](packaging/README.md) for details,
including building the packages yourself.

## Build and run (development)

```sh
cargo build
./target/debug/feathertab
```

The CEF runtime files are copied next to the binary by the build,
and an `$ORIGIN` runpath (`.cargo/config.toml`) makes the loader
find `libcef.so` there — the same layout the .deb and AppImage
use. On Debian/Ubuntu/Mint you may need `libxkbcommon-x11-0` and
`libxcb-xkb1` plus the usual Chromium runtime libraries.

## License

[GPL-3.0](LICENSE) © Mohammad Sijan / SpritexAI

<div align="center">
<sub>Built with Rust, egui and CEF · Tabs as light as feathers 🪶</sub>
</div>
