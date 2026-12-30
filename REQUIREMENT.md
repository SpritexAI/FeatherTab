# FeatherTab — Requirement

> Tabs as light as feathers.

I'm building FeatherTab because I keep too many tabs open and my laptop
pays for it. Chrome and Brave eat RAM. The lightweight browsers I tried
are light, but they look and feel unfinished — I don't want to use them
every day. So: a browser with real Chromium compatibility, a native Rust
shell, and a design I'd actually enjoy opening.

The promise is simple: **many tabs, low RAM.** Inactive tabs sleep
automatically, and the toolbar always shows how much memory the browser
is using and how many tabs are asleep. No marketing numbers — whatever
it measures on my machine is what I'll publish.

## Decisions

- **Name:** FeatherTab. Short, English, easy to search for.
- **Engine:** CEF (Chromium) through Rust bindings. Sites just work.
- **Shell and UI:** Rust + egui, fully native. No HTML UI, no GTK.
- **Platform:** Linux first — that's what I run and can test daily.
  Windows and macOS come later.
- **License:** GPL-3.0, public, under the SpritexAI org.
- **Data:** local only. History, bookmarks and settings in SQLite.
- **Telemetry:** none. No tracking, no accounts required.

Things I accept with these choices:

- The CEF bundle is big. The download won't be small; the RAM use will.
  That's the trade I'm making on purpose.
- No Google Sync. No Widevine/Netflix DRM until there's a real agreement.
- Wayland embedding in CEF is limited, so X11 comes first.
- egui has no blur. Panels will be solid and translucent instead of
  glassy. Bangla typing and accessibility need early testing on my
  machine, not afterthoughts.

## Structure

```
feathertab/
├── Cargo.toml              # workspace
├── REQUIREMENT.md
├── README.md
├── LICENSE                 # GPL-3.0
├── crates/
│   ├── feathertab/         # main binary
│   ├── ft-core/            # tabs, tab sleep, history, bookmarks, settings
│   ├── ft-engine/          # CEF wrapper — all unsafe code stays here
│   └── ft-ui/              # egui chrome: tab bar, address bar, menus, theme
├── assets/                 # app icon, bundled fonts
├── docs/
│   └── design/             # design screens, exported as PNGs
├── packaging/
│   ├── deb/
│   └── appimage/
└── .github/workflows/
```

Rules I want to keep:

- `ft-core` tests run without UI or CEF. Tab-sleep logic lives there and
  gets the strongest tests.
- CEF types never leak outside `ft-engine`.
- Every color, radius, spacing and font size lives in
  `ft-ui/src/theme.rs`. One place to change the whole look.

## First release

In:

- Tabs: open, close, switch, pin, overflow, restore closed tab
- Tab sleep: automatic after inactivity (30 minutes by default,
  configurable), manual sleep from menus, exceptions for audio and
  pinned tabs, wake on select, sleeping tabs dimmed with a sleep mark,
  RAM pill in the toolbar, Tab sleep card on the New Tab page
- Address bar with grouped suggestions — History, Bookmarks, Search —
  and full keyboard navigation
- History, bookmarks (bar and manager), downloads
- New Tab page: greeting, search, shortcuts, continue where I left off,
  tab sleep card, customize panel, focus mode
- Settings: General, Appearance, Tab sleep, Privacy, Downloads,
  Shortcuts, About
- Main menu, tab right-click menu, find bar, permission prompts,
  command palette
- Dark and light themes, wallpaper option
- Shortcuts: Ctrl+T/L/W/R/H/J/K, Ctrl+Shift+T/N/B/F, F2, Esc

Out, for later:

- Built-in adblock
- Extensions
- AI features
- Voice search
- Accounts and sync — local profile only
- Windows/macOS builds, Wayland polish

## How I'll build it

1. **Spike first.** An egui window with a real CEF page embedded under an
   egui toolbar, on X11. If that doesn't work cleanly, I rethink before
   writing anything else.
2. **Core shell.** Window, tab bar, address bar, navigation — one real
   browsing session, end to end.
3. **ft-core.** History, bookmarks, settings, persistence, tests.
4. **Tab sleep.** Suspend and resume, real RAM measurement, toolbar pill,
   settings, menus. Measured on my Mint laptop against Brave and Chrome
   with the same tabs open.
5. **New Tab and the rest of the screens.**
6. **Packaging.** .deb and AppImage, CI release workflow.

One branch and one PR per step. I review and merge.

## Design

- Logo: layered white feather on a teal-to-blue gradient squircle.
  Wordmark is "Feather" in white or ink, "Tab" in teal, Inter Bold.
- Colors: Teal `#08B8A8`, Blue `#0A4DEB`, Ice `#D1F5FF`, Ink `#12151C`.
  One accent color, everything else restrained.
- Type: Inter. Bold for wordmark and headings, Regular for UI.
- Screens live in `docs/design/` as PNG exports with an index README, so
  anyone can see the design without extra accounts or tools.
- Sleeping tabs have to be understandable at a glance. If it needs a
  tutorial, the design is wrong.

## Still to decide

- Default search engine
- Packaging formats, final call
- Tab-sleep default timeout, confirm while building
- A domain and website

## What "done" means for v1

- Stable enough to be my daily browser on Linux Mint (X11, Intel HD 520)
- With 30+ tabs open, measurably less RAM than Brave/Chrome on the same
  tab set — and the numbers published as measured
- Anyone can install the .deb or AppImage and browse without instructions
- Sleeping tabs wake up and I can continue where I was
