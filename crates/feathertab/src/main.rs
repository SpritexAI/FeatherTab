//! FeatherTab binary: the shell.
//!
//! One window, many tabs: egui chrome (`ft-ui`, dark or light
//! per the profile theme) over CEF pages rendered off-screen
//! into a texture (`ft-engine`, one browser per tab), with tab
//! state in `ft-core`. Inactive tabs are hidden from CEF so
//! they stop painting, and after the configured inactivity
//! (30 minutes by default) they sleep: their CEF browser is
//! closed and only the saved URL/title remain, until a click
//! wakes them and the browser is recreated at that URL. The
//! toolbar RAM pill shows the real process-tree PSS and the
//! asleep count. History, bookmarks and settings persist in a
//! local SQLite profile (`ft-core` store).
//!
//! A new tab (Ctrl+T, `+`, closing the last tab, startup) is
//! the native New Tab page (`about:newtab`): greeting, search
//! on the configured engine, shortcuts from bookmarks and
//! most-visited history, recent pages, and the Tab sleep card.
//! Settings (`about:settings`), History (`about:history`) and
//! Bookmarks (`about:bookmarks`) are native pages too, reached
//! from the hamburger menu, the tab context menu, or by typing
//! the address. Native pages have no CEF browser — no renderer
//! RAM — until they navigate somewhere real. Non-URL
//! address-bar text searches. Closing the last tab opens a
//! fresh New Tab page; the window stays open.
//!
//! The Settings page edits the profile live: tab-sleep switch,
//! timeout and exemptions, RAM pill, search engine, theme, and
//! clearing history. Ctrl+F finds in the page (CEF find, match
//! count, Enter/Shift+Enter, Esc). Camera, microphone,
//! geolocation, notification and other permission requests
//! prompt with Allow/Block; dismissing grants nothing.
//!
//! Shortcuts: Ctrl+T new tab, Ctrl+W close tab, Ctrl+Tab /
//! Ctrl+Shift+Tab cycle, Ctrl+1…8 jump, Ctrl+9 last tab,
//! Ctrl+L address bar, Ctrl+R / F5 reload, Ctrl+D bookmark,
//! Ctrl+F find, Ctrl+H history, Ctrl+Shift+O bookmarks,
//! Ctrl+Shift+S sleep inactive tabs now.
//!
//! Environment variables (testing and packaging hooks, not user
//! settings):
//! - `FEATHERTAB_START_URL` — first page (default: New Tab page)
//! - `FEATHERTAB_THEME` — `dark`/`light` override for this run
//!   (the profile's `theme` setting is the stored choice)
//! - `FEATHERTAB_SEARCH_ENGINE` — `google`/`duckduckgo`/`bing`
//!   override for this run (stored choice: `search_engine`)
//! - `FEATHERTAB_START_URLS` — comma-separated extra pages,
//!   opened as background tabs at startup (testing hook)
//! - `FEATHERTAB_SLEEP_AFTER_SECS` — tab-sleep timeout override
//!   in seconds, for testing (0 disables automatic sleep; manual
//!   Ctrl+Shift+S still works); the user setting is
//!   `sleep_timeout_minutes` in the profile (default 30)
//! - `FEATHERTAB_CACHE` — CEF cache directory
//! - `FEATHERTAB_DB` — profile database path (default:
//!   `$XDG_DATA_HOME/feathertab/feathertab.db`)
//! - `CEF_PATH` — CEF resources directory override
//! - `FEATHERTAB_IGNORE_CERT_ERRORS=1` — test proxies only; never
//!   a default, never for real browsing
//! - `FEATHERTAB_MARKER=/path` — rewrite a state file whenever
//!   the tab set / active tab / load state changes (screenshot
//!   timing in tests)

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use ft_core::{
    default_db_path, greeting_line, permission_prompt_text, process_tree_breakdown,
    process_tree_memory_bytes, select_recent, select_shortcuts, Bookmark, HistoryEntry,
    InternalPage, PermissionKind, SearchEngine, Settings, Shortcut, SleepPolicy, Store, Suggestion,
    TabId, Tabs, NEW_TAB_URL,
};
use ft_engine::{
    BrowserId, Engine, EngineConfig, EngineEventKind, Modifiers, MouseButton, PermissionDecision,
    PermissionKind as EnginePermissionKind, ENGINE_SWITCHES,
};
use ft_ui::{
    show_diagnostics, show_permission_prompt, theme, BookmarksAction, BookmarksData, BookmarksPage,
    Chrome, ChromeAction, ChromeData, DiagnosticsData, FindAction, FindBar, HistoryAction,
    HistoryData, HistoryPage, NewTab, NewTabAction, NewTabData, PermissionAction, SettingsAction,
    SettingsData, SettingsPage,
};

/// Shown in the main menu and Settings → About.
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A permission prompt waiting for the user's answer. Prompts
/// queue per tab and show when their tab is active; dismissing
/// one grants nothing.
struct PendingPrompt {
    tab: TabId,
    request_id: u64,
    heading: String,
    body: String,
}
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

struct Shell {
    engine: Engine,
    /// Local profile (history/bookmarks/settings). `None` when
    /// the database could not be opened: browsing continues
    /// without persistence rather than not at all.
    store: Option<Store>,
    /// Cached bookmarks for the bar, refreshed on toggle.
    bookmarks: Vec<Bookmark>,
    /// Loaded once at startup; the settings UI is a later step.
    /// Theme and search engine are used now (toggle persists
    /// the theme; the engine default is still an open decision,
    /// so it stays a setting — see REQUIREMENT.md).
    settings: Settings,
    /// Dark/light surfaces, from `settings.theme`.
    palette: theme::Palette,
    /// Engine for address-bar and New Tab searches.
    search_engine: SearchEngine,
    /// Shortcut tiles for the New Tab page, refreshed when
    /// bookmarks or history change.
    shortcuts: Vec<Shortcut>,
    /// Recent pages for the Continue card, refreshed with
    /// `shortcuts`.
    recent: Vec<HistoryEntry>,
    /// `FEATHERTAB_SLEEP_AFTER_SECS` testing override for the
    /// sleep timeout, when set (0 disables automatic sleep).
    /// Otherwise the profile's `sleep_timeout_minutes` rules,
    /// editable live on the Settings page.
    sleep_after_override: Option<u64>,
    /// Monotonic start; tab-sleep clock seconds are elapsed
    /// time since here, immune to wall-clock changes.
    started: std::time::Instant,
    /// Latest process-tree PSS sample for the RAM pill,
    /// refreshed about once a second.
    ram_bytes: Option<u64>,
    last_ram_sample: Option<std::time::Instant>,
    /// Last URL recorded to history per tab, so repeated
    /// address-change callbacks for one navigation count once.
    last_recorded: HashMap<TabId, String>,
    /// Whether the tab's current load already produced a
    /// history record. Reset when a load starts, so a reload
    /// or same-URL navigation — where the address never
    /// changes and no address callback fires — still counts
    /// once, at load end.
    recorded_this_load: HashMap<TabId, bool>,
    /// Tabs whose first page came from a native page: Back past
    /// the start of the CEF history returns to that page's URL,
    /// the way other browsers treat their new tab page. (Native
    /// pages have no CEF browser, so they cannot be real
    /// history entries.)
    back_to_internal: HashMap<TabId, String>,
    /// After going Back to a native page, where Forward
    /// returns to.
    forward_from_internal: HashMap<TabId, String>,
    tabs: Tabs,
    chrome: Chrome,
    new_tab: NewTab,
    settings_page: SettingsPage,
    history_page: HistoryPage,
    bookmarks_page: BookmarksPage,
    /// History rows for the History page, refreshed on entry,
    /// on search, and after history changes.
    history_entries: Vec<HistoryEntry>,
    history_query: String,
    find_bar: FindBar,
    permission_queue: VecDeque<PendingPrompt>,
    parent_xid: Option<u64>,
    frames: u32,
    last_size: Option<(i32, i32)>,
    /// The visible tab's page. Dropped on every tab switch so a
    /// stale page can never show under another tab's title; the
    /// engine re-hands the newly shown tab's stored frame.
    texture: Option<egui::TextureHandle>,
    /// Full page size the texture was created at; a partial
    /// upload is only valid against this size.
    texture_size: Option<(usize, usize)>,
    /// When the last page paint arrived; drives the idle
    /// repaint rate (fast while painting, slow when still).
    last_paint_at: Option<std::time::Instant>,
    page_focused: bool,
    /// Buttons whose press was forwarded to the page. Their
    /// release must be forwarded too, wherever the pointer is,
    /// or CEF keeps believing the button is held.
    page_buttons_down: [bool; 3],
    /// Frame count of each tab's last failed browser-creation
    /// attempt, so a persistent CEF failure retries every few
    /// seconds instead of every frame.
    browser_retry_at: HashMap<TabId, u32>,
    /// Last frame's paint stats, for the marker file.
    last_paint: (u64, usize),
    last_marker_key: String,
    last_marker_paints: u64,
    /// Shell GL identity for diagnostics/startup log. A
    /// SwiftShader/llvmpipe string here means the shell itself
    /// renders on CPU, whatever CEF does.
    gl_renderer: String,
    gl_vendor: String,
    gl_version: String,
    /// Upload timestamps in the last second (paint rate) and
    /// exponential averages for the diagnostics page.
    paint_uploads: VecDeque<std::time::Instant>,
    frame_ms: f32,
    upload_ms: f32,
    last_frame_at: Option<std::time::Instant>,
    /// Per-process PSS rows, refreshed with the RAM sample.
    processes: Vec<(String, u64)>,
    /// Last mouse position forwarded to the page; unchanged
    /// hovers are not re-sent every frame.
    last_mouse_pos: Option<(i32, i32)>,
    /// Paint-upload intervals (ms, activity only) for the
    /// diagnostics p50/p95 — the smoothness numbers.
    paint_intervals_ms: VecDeque<f32>,
    last_upload_at: Option<std::time::Instant>,
    /// Paints CEF produced that were coalesced into a later
    /// upload instead of being presented (paint_count gaps).
    coalesced_paints: u64,
    last_uploaded_paint_count: u64,
    /// Input-to-paint latency samples (ms): wheel/click/key
    /// forwarded -> next paint uploaded.
    input_latencies_ms: VecDeque<f32>,
    pending_input_at: Option<std::time::Instant>,
    last_input_at: Option<std::time::Instant>,
}

impl Shell {
    fn new(
        cc: &eframe::CreationContext<'_>,
        engine: Engine,
        start_url: String,
        start_urls: Vec<String>,
    ) -> Self {
        // Wake-on-paint: CEF threads request a shell frame the
        // moment a paint/event/pump-work is ready, instead of
        // the shell polling every 16 ms (up to a frame of
        // latency on every input).
        let wake_ctx = cc.egui_ctx.clone();
        engine.set_wake_callback(move |delay_ms| {
            wake_ctx.request_repaint_after(std::time::Duration::from_millis(delay_ms));
        });
        let (gl_renderer, gl_vendor, gl_version) = match &cc.gl {
            Some(gl) => {
                use glow::HasContext as _;
                // SAFETY: reading GL identity strings on the
                // thread that owns the context, during creation.
                unsafe {
                    (
                        gl.get_parameter_string(glow::RENDERER),
                        gl.get_parameter_string(glow::VENDOR),
                        gl.get_parameter_string(glow::VERSION),
                    )
                }
            }
            None => (
                "unavailable".to_owned(),
                "unavailable".to_owned(),
                "unavailable".to_owned(),
            ),
        };
        eprintln!("[feathertab] shell GL renderer: {gl_renderer} ({gl_vendor}, {gl_version})");
        let parent_xid = cc.winit_window().and_then(|window| {
            let handle = window.window_handle().ok()?;
            match handle.as_raw() {
                RawWindowHandle::Xlib(h) => Some(h.window),
                RawWindowHandle::Xcb(h) => Some(h.window.get() as u64),
                _ => None,
            }
        });
        let db_path = std::env::var_os("FEATHERTAB_DB")
            .map(PathBuf::from)
            .unwrap_or_else(default_db_path);
        let (store, bookmarks, mut settings) = match Store::open(&db_path) {
            Ok(store) => {
                let bookmarks = store.bookmarks().unwrap_or_default();
                let settings = store.settings().unwrap_or_default();
                eprintln!(
                    "[feathertab] profile {} ({} bookmarks, sleep {} min, search {}, theme {})",
                    db_path.display(),
                    bookmarks.len(),
                    settings.sleep_timeout_minutes,
                    settings.search_engine,
                    settings.theme,
                );
                (Some(store), bookmarks, settings)
            }
            Err(error) => {
                eprintln!(
                    "[feathertab] profile {} unavailable ({error}); continuing without persistence",
                    db_path.display()
                );
                (None, Vec::new(), Settings::default())
            }
        };
        // Testing overrides for this run only; the profile
        // keeps the stored choice until the user toggles it.
        if let Ok(theme_name) = std::env::var("FEATHERTAB_THEME") {
            settings.theme = if theme_name.trim().eq_ignore_ascii_case("light") {
                "light".to_owned()
            } else {
                "dark".to_owned()
            };
        }
        if let Ok(engine_name) = std::env::var("FEATHERTAB_SEARCH_ENGINE") {
            settings.search_engine = SearchEngine::from_setting_name(&engine_name)
                .setting_name()
                .to_owned();
        }
        let palette = theme::palette_for(&settings.theme);
        theme::apply(&cc.egui_ctx, palette);
        let search_engine = SearchEngine::from_setting_name(&settings.search_engine);
        let (shortcuts, recent) = match &store {
            Some(store) => {
                let history = store.history(50).unwrap_or_default();
                (
                    select_shortcuts(&bookmarks, &history, 8),
                    select_recent(&history, 3),
                )
            }
            None => (Vec::new(), Vec::new()),
        };
        let sleep_after_override = std::env::var("FEATHERTAB_SLEEP_AFTER_SECS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok());
        // A parsed 0 is preserved: it disables automatic sleep
        // (ft-core treats a zero timeout that way). Only an
        // absent or unparseable override falls back to the
        // profile setting.
        match sleep_after_override {
            Some(0) => eprintln!(
                "[feathertab] automatic tab sleep disabled by override (manual sleep still works)"
            ),
            Some(secs) => eprintln!(
                "[feathertab] tab sleep after {secs}s inactive (override; Ctrl+Shift+S sleeps now)"
            ),
            None if !settings.sleep_enabled => eprintln!(
                "[feathertab] automatic tab sleep off in settings (manual sleep still works)"
            ),
            None => eprintln!(
                "[feathertab] tab sleep after {} min inactive (Ctrl+Shift+S sleeps now)",
                settings.sleep_timeout_minutes
            ),
        }
        let mut tabs = Tabs::new(start_url.clone());
        tabs.note_activity(0);
        for url in &start_urls {
            tabs.open_background(url.clone());
        }
        let start_is_internal = InternalPage::from_url(&start_url).is_some();
        let history_entries = store
            .as_ref()
            .and_then(|store| store.history(500).ok())
            .unwrap_or_default();
        Self {
            engine,
            store,
            bookmarks,
            settings,
            palette,
            search_engine,
            shortcuts,
            recent,
            sleep_after_override,
            started: std::time::Instant::now(),
            ram_bytes: None,
            last_ram_sample: None,
            last_recorded: HashMap::new(),
            recorded_this_load: HashMap::new(),
            back_to_internal: HashMap::new(),
            forward_from_internal: HashMap::new(),
            tabs,
            chrome: Chrome::new(&start_url),
            new_tab: NewTab::new(),
            settings_page: SettingsPage::new(),
            history_page: HistoryPage::new(),
            bookmarks_page: BookmarksPage::new(),
            history_entries,
            history_query: String::new(),
            find_bar: FindBar::new(),
            permission_queue: VecDeque::new(),
            parent_xid,
            frames: 0,
            last_size: None,
            texture: None,
            texture_size: None,
            last_paint_at: None,
            page_focused: !start_is_internal,
            page_buttons_down: [false; 3],
            browser_retry_at: HashMap::new(),
            last_paint: (0, 0),
            last_marker_key: String::new(),
            last_marker_paints: 0,
            gl_renderer,
            gl_vendor,
            gl_version,
            paint_uploads: VecDeque::new(),
            frame_ms: 0.0,
            upload_ms: 0.0,
            last_frame_at: None,
            processes: Vec::new(),
            last_mouse_pos: None,
            paint_intervals_ms: VecDeque::new(),
            last_upload_at: None,
            coalesced_paints: 0,
            last_uploaded_paint_count: 0,
            input_latencies_ms: VecDeque::new(),
            pending_input_at: None,
            last_input_at: None,
        }
    }

    fn active_browser(&self) -> BrowserId {
        BrowserId(self.tabs.active().id.0)
    }

    fn sync_window_title(&self, ctx: &egui::Context) {
        let title = self.tabs.active().display_title();
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
            "{title} — FeatherTab"
        )));
    }

    /// The active tab just changed (switch, open, close): hide
    /// every other browser, show the new one, and point the
    /// chrome at it. A New Tab page focuses its search box;
    /// `focus_address` focuses the address bar; otherwise the
    /// page gets the keys.
    fn after_active_changed(&mut self, ctx: &egui::Context, focus_address: bool) {
        let active_id = self.tabs.active().id;
        // Clicking (or cycling/closing onto) a sleeping tab
        // wakes it: `ensure_browsers` recreates its browser at
        // the saved URL this frame. The wake reload is not a
        // new visit, so history must not count it again.
        if self.tabs.wake(active_id, self.now_secs()) {
            self.recorded_this_load.insert(active_id, true);
            eprintln!(
                "[feathertab] woke tab {} ({})",
                active_id.0,
                self.tabs.active().url
            );
        }
        let others: Vec<TabId> = self
            .tabs
            .iter()
            .map(|tab| tab.id)
            .filter(|id| *id != active_id)
            .collect();
        for id in others {
            self.engine.hide_browser(BrowserId(id.0));
        }
        self.engine.show_browser(BrowserId(active_id.0));
        self.texture = None;
        self.page_buttons_down = [false; 3];
        self.last_mouse_pos = None;
        self.chrome
            .force_sync_address(&self.tabs.active().url.clone());
        self.chrome.close_menus();
        self.close_find_bar();
        match self.tabs.active().internal_page() {
            Some(InternalPage::NewTab) => {
                self.chrome.surrender_address_focus(ctx);
                self.new_tab.request_focus();
                self.page_focused = false;
                self.refresh_new_tab_data();
            }
            Some(_) => {
                self.chrome.surrender_address_focus(ctx);
                self.page_focused = false;
                self.refresh_history_entries();
            }
            None if focus_address => {
                self.chrome.request_focus_address();
                self.page_focused = false;
            }
            None => {
                self.chrome.surrender_address_focus(ctx);
                self.page_focused = true;
            }
        }
        self.sync_window_title(ctx);
    }

    fn open_new_tab(&mut self, ctx: &egui::Context, url: &str, background: bool) {
        if background {
            let id = self.tabs.open_background(url);
            eprintln!("[feathertab] opened background tab {} ({url})", id.0);
            return;
        }
        let id = self.tabs.open(url);
        eprintln!("[feathertab] opened tab {} ({url})", id.0);
        self.after_active_changed(ctx, url == NEW_TAB_URL);
    }

    fn close_tab(&mut self, ctx: &egui::Context, id: TabId) {
        let was_active = id == self.tabs.active().id;
        let Some(outcome) = self.tabs.close_by_id(id, NEW_TAB_URL) else {
            return;
        };
        self.engine.close_browser(BrowserId(outcome.closed_id.0));
        self.browser_retry_at.remove(&outcome.closed_id);
        self.back_to_internal.remove(&outcome.closed_id);
        self.forward_from_internal.remove(&outcome.closed_id);
        self.last_recorded.remove(&outcome.closed_id);
        self.recorded_this_load.remove(&outcome.closed_id);
        self.permission_queue
            .retain(|prompt| prompt.tab != outcome.closed_id);
        eprintln!(
            "[feathertab] closed tab {}{}",
            outcome.closed_id.0,
            if outcome.replacement_id.is_some() {
                " (last tab; fresh tab opened)"
            } else {
                ""
            }
        );
        if was_active {
            self.after_active_changed(ctx, outcome.replacement_id.is_some());
        }
    }

    fn activate_tab(&mut self, ctx: &egui::Context, id: TabId) {
        if id != self.tabs.active().id && self.tabs.activate_by_id(id) {
            self.after_active_changed(ctx, false);
        }
    }

    /// Monotonic seconds since startup: the tab-sleep clock.
    fn now_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// The live tab-sleep policy: Settings page values, with
    /// the testing timeout override when one was given.
    fn sleep_policy(&self) -> SleepPolicy {
        SleepPolicy {
            enabled: self.settings.sleep_enabled,
            timeout_secs: self
                .sleep_after_override
                .unwrap_or_else(|| u64::from(self.settings.sleep_timeout_minutes) * 60),
            never_sleep_pinned: self.settings.never_sleep_pinned,
            never_sleep_audio: self.settings.never_sleep_audio,
        }
    }

    /// Put tabs to sleep: model first (it refuses the active
    /// tab and whatever the policy exempts), then close the
    /// CEF browser of each tab that actually slept. That close
    /// is where the RAM goes back.
    fn sleep_tabs(&mut self, ids: Vec<TabId>) {
        let policy = self.sleep_policy();
        for id in ids {
            if self.tabs.sleep_tab_with_policy(id, policy) {
                self.engine.close_browser(BrowserId(id.0));
                self.browser_retry_at.remove(&id);
                let url = self
                    .tabs
                    .get(id)
                    .map(|tab| tab.url.clone())
                    .unwrap_or_default();
                eprintln!("[feathertab] tab {} asleep ({url})", id.0);
            }
        }
    }

    /// Automatic sleep: inactive tabs past the timeout.
    /// Checked every frame; the decision is a cheap scan and
    /// the clock only moves once a second.
    fn check_tab_sleep(&mut self) {
        let policy = self.sleep_policy();
        let due = self
            .tabs
            .sleep_candidates_with_policy(self.now_secs(), policy);
        if !due.is_empty() {
            self.sleep_tabs(due);
        }
    }

    /// Ctrl+Shift+S / main menu: sleep every inactive tab now.
    /// Manual sleep ignores the automatic switch and timeout,
    /// but keeps the pinned/audio exemptions from Settings.
    fn sleep_inactive_now(&mut self) {
        let policy = self.sleep_policy();
        let ids = self
            .tabs
            .sleep_inactive_with_policy(self.now_secs(), policy);
        // sleep_inactive already marked them asleep in the
        // model; close their browsers directly.
        for id in ids {
            self.engine.close_browser(BrowserId(id.0));
            self.browser_retry_at.remove(&id);
            eprintln!("[feathertab] tab {} asleep (manual)", id.0);
        }
    }

    /// Tab context menu "Sleep this tab now". Sleeping the
    /// active tab switches to a neighbour first — the window
    /// always shows a live tab.
    fn sleep_tab_now(&mut self, ctx: &egui::Context, id: TabId) {
        let policy = self.sleep_policy();
        if !self.tabs.can_sleep_manually(id, policy) {
            eprintln!("[feathertab] tab {} cannot sleep now", id.0);
            return;
        }
        if id == self.tabs.active().id {
            let index = self.tabs.active_index();
            let neighbour = if index + 1 < self.tabs.len() {
                index + 1
            } else {
                index - 1
            };
            self.tabs.activate(neighbour);
            self.after_active_changed(ctx, false);
        }
        self.sleep_tabs(vec![id]);
    }

    fn can_sleep_inactive(&self) -> bool {
        let policy = self.sleep_policy();
        let active = self.tabs.active().id;
        self.tabs
            .iter()
            .any(|tab| tab.id != active && self.tabs.can_sleep(tab.id, policy))
    }

    /// Refresh the RAM pill sample about once a second. The
    /// /proc walk is a few hundred small file reads; once a
    /// second it is noise, every frame it would not be.
    fn sample_ram(&mut self) {
        let due = self
            .last_ram_sample
            .is_none_or(|at| at.elapsed() >= std::time::Duration::from_secs(1));
        if due {
            self.last_ram_sample = Some(std::time::Instant::now());
            self.ram_bytes = process_tree_memory_bytes(std::process::id());
            if let Some(rows) = process_tree_breakdown(std::process::id()) {
                self.processes = rows
                    .into_iter()
                    .map(|row| (format!("{} (pid {})", row.role, row.pid), row.bytes))
                    .collect();
            }
        }
    }

    fn drain_engine_events(&mut self, ctx: &egui::Context) {
        let events = self.engine.poll_events();
        let had_events = !events.is_empty();
        for event in events {
            let id = TabId(event.browser.0);
            let is_active = id == self.tabs.active().id;
            match event.kind {
                EngineEventKind::BrowserCreated => {
                    eprintln!("[feathertab] browser created for tab {}", id.0);
                }
                EngineEventKind::BrowserClosed => {
                    eprintln!("[feathertab] browser closed for tab {}", id.0);
                }
                EngineEventKind::TitleChanged(title) => {
                    // Titles often arrive after the address
                    // commits; fill the history row in.
                    if let (Some(store), Some(tab)) = (&self.store, self.tabs.get(id)) {
                        let _ = store.update_history_title(&tab.url.clone(), &title);
                    }
                    self.tabs.on_title_changed(id, title);
                    if is_active {
                        self.sync_window_title(ctx);
                    }
                }
                EngineEventKind::AddressChanged(url) => {
                    // The engine only forwards main-frame address
                    // changes, so this is a navigation commit,
                    // never a subframe. The store itself drops
                    // non-http(s) URLs (about:blank, file://).
                    let title = self
                        .tabs
                        .get(id)
                        .map(|tab| tab.title.clone())
                        .unwrap_or_default();
                    self.tabs.on_address_changed(id, url.clone());
                    if self.last_recorded.get(&id) != Some(&url) {
                        if let Some(store) = &self.store {
                            match store.record_visit(&url, &title, unix_now()) {
                                Ok(true) => {
                                    self.last_recorded.insert(id, url);
                                    self.recorded_this_load.insert(id, true);
                                }
                                Ok(false) => {}
                                Err(error) => {
                                    eprintln!("[feathertab] history write failed: {error}");
                                }
                            }
                        }
                    }
                }
                EngineEventKind::FaviconUrlsChanged(urls) => {
                    self.tabs.on_favicon_urls_changed(id, urls);
                }
                EngineEventKind::LoadingChanged {
                    loading,
                    can_go_back,
                    can_go_forward,
                } => {
                    if loading {
                        // A new navigation starts: it gets its
                        // own history record even if it lands on
                        // the same URL as the last one.
                        self.recorded_this_load.insert(id, false);
                    }
                    self.tabs
                        .on_loading_changed(id, loading, can_go_back, can_go_forward);
                }
                EngineEventKind::LoadEnded { http_status } => {
                    eprintln!("[feathertab] tab {} load ended, HTTP {http_status}", id.0);
                    // Reload / same-URL navigation: the address
                    // never changed, so no address callback
                    // recorded this visit. Record it here, once
                    // per load. HTTP 0 means no response (error
                    // page), which is not a visit.
                    if http_status > 0 && self.recorded_this_load.get(&id) == Some(&false) {
                        if let (Some(store), Some(tab)) = (&self.store, self.tabs.get(id)) {
                            let (url, title) = (tab.url.clone(), tab.title.clone());
                            match store.record_visit(&url, &title, unix_now()) {
                                Ok(true) => {
                                    self.last_recorded.insert(id, url);
                                    self.recorded_this_load.insert(id, true);
                                }
                                Ok(false) => {}
                                Err(error) => {
                                    eprintln!("[feathertab] history write failed: {error}");
                                }
                            }
                        }
                    }
                }
                EngineEventKind::LoadError { code, url } => {
                    eprintln!("[feathertab] tab {} load error {code}: {url}", id.0);
                }
                EngineEventKind::PopupRequested { url, background } => {
                    // The CEF popup was refused; the URL opens as
                    // a tab instead (no window.opener link).
                    let url = if url.is_empty() {
                        NEW_TAB_URL.to_owned()
                    } else {
                        url
                    };
                    eprintln!(
                        "[feathertab] popup from tab {} -> {} tab: {url}",
                        id.0,
                        if background { "background" } else { "new" }
                    );
                    self.open_new_tab(ctx, &url, background);
                }
                EngineEventKind::FindResult { count, active, .. } => {
                    if is_active {
                        self.find_bar.on_result(count, active);
                    }
                }
                EngineEventKind::PermissionRequested(request) => {
                    let kinds: Vec<PermissionKind> = request
                        .kinds
                        .iter()
                        .map(|kind| match kind {
                            EnginePermissionKind::Camera => PermissionKind::Camera,
                            EnginePermissionKind::Microphone => PermissionKind::Microphone,
                            EnginePermissionKind::Geolocation => PermissionKind::Geolocation,
                            EnginePermissionKind::Notifications => PermissionKind::Notifications,
                            EnginePermissionKind::Other(label) => {
                                PermissionKind::Other(label.clone())
                            }
                        })
                        .collect();
                    let (heading, body) = permission_prompt_text(&request.origin, &kinds);
                    eprintln!(
                        "[feathertab] permission request {} from {}: {body}",
                        request.request_id, request.origin
                    );
                    if !self
                        .permission_queue
                        .iter()
                        .any(|prompt| prompt.request_id == request.request_id)
                    {
                        self.permission_queue.push_back(PendingPrompt {
                            tab: id,
                            request_id: request.request_id,
                            heading,
                            body,
                        });
                    }
                }
                EngineEventKind::PermissionDismissed { request_id } => {
                    self.permission_queue
                        .retain(|prompt| prompt.request_id != request_id);
                }
            }
        }
        if had_events {
            // History/titles may have changed; keep the New Tab
            // page's shortcuts and Continue card current.
            self.refresh_new_tab_data();
        }
        self.chrome.sync_address(&self.tabs.active().url.clone());
    }

    /// Navigate the active tab. A native page has no CEF
    /// browser yet, so navigation points the tab model at the
    /// target and `ensure_browsers` creates the browser there
    /// this frame; an ordinary tab navigates in place. Going
    /// to a native page (`about:settings` and friends) closes
    /// the browser and shows the native page instead.
    fn navigate_active(&mut self, ctx: &egui::Context, url: &str) {
        let active_id = self.tabs.active().id;
        if let Some(page) = InternalPage::from_url(url) {
            self.engine.close_browser(BrowserId(active_id.0));
            self.browser_retry_at.remove(&active_id);
            self.close_find_bar();
            let tab = self.tabs.active_mut();
            tab.url = page.url().to_owned();
            tab.title.clear();
            tab.favicon_urls.clear();
            tab.loading = false;
            tab.can_go_back = false;
            tab.can_go_forward = false;
            tab.asleep = false;
            self.texture = None;
            self.page_focused = false;
            self.chrome.force_sync_address(page.url());
            self.chrome.surrender_address_focus(ctx);
            if page == InternalPage::NewTab {
                self.new_tab.request_focus();
                self.refresh_new_tab_data();
            } else {
                self.new_tab.surrender_focus(ctx);
                self.refresh_history_entries();
            }
            self.sync_window_title(ctx);
            eprintln!("[feathertab] tab {} -> {}", active_id.0, page.url());
            return;
        }
        if self.tabs.active().is_internal_page() {
            // Back past the start of the CEF history returns to
            // this native page.
            let internal_url = self.tabs.active().url.clone();
            self.back_to_internal.insert(active_id, internal_url);
            self.forward_from_internal.remove(&active_id);
        }
        if self.tabs.active().asleep {
            self.tabs.wake(active_id, self.now_secs());
        }
        if self.engine.has_browser(BrowserId(active_id.0)) && !self.tabs.active().is_internal_page()
        {
            self.page_focused = true;
            self.engine.navigate(BrowserId(active_id.0), url);
            self.engine.set_focus(BrowserId(active_id.0), true);
        } else {
            let tab = self.tabs.active_mut();
            tab.url = url.to_owned();
            tab.title.clear();
            tab.favicon_urls.clear();
            tab.loading = true;
            tab.can_go_back = false;
            tab.can_go_forward = false;
            self.texture = None;
            self.page_focused = true;
            self.chrome.force_sync_address(url);
            self.chrome.surrender_address_focus(ctx);
            self.new_tab.surrender_focus(ctx);
            self.sync_window_title(ctx);
        }
        eprintln!("[feathertab] tab {} navigate {url}", active_id.0);
    }

    /// Back: the page's own history first; past its start, a
    /// tab that came from a native page returns there.
    fn go_back(&mut self, ctx: &egui::Context) {
        let active_id = self.tabs.active().id;
        if self.tabs.active().can_go_back {
            self.engine.go_back(BrowserId(active_id.0));
        } else if let Some(internal_url) = self.back_to_internal.remove(&active_id) {
            let url = self.tabs.active().url.clone();
            self.forward_from_internal.insert(active_id, url);
            self.navigate_active(ctx, &internal_url);
        }
    }

    /// Forward: from a native page back to the page Back came
    /// from, otherwise the page's own history.
    fn go_forward(&mut self, ctx: &egui::Context) {
        let active_id = self.tabs.active().id;
        if self.tabs.active().is_internal_page() {
            if let Some(url) = self.forward_from_internal.get(&active_id).cloned() {
                self.navigate_active(ctx, &url);
            }
        } else if self.tabs.active().can_go_forward {
            self.engine.go_forward(BrowserId(active_id.0));
        }
    }

    /// Dark/light toggle: flip the setting, repaint in the new
    /// palette, persist. The stored theme is respected on the
    /// next launch.
    fn toggle_theme(&mut self, ctx: &egui::Context) {
        let next = if self.palette.dark { "light" } else { "dark" };
        self.set_theme(ctx, next);
    }

    /// Apply and persist a theme by name (toggle, main menu,
    /// Settings → Appearance all land here).
    fn set_theme(&mut self, ctx: &egui::Context, name: &str) {
        self.settings.theme = if name.eq_ignore_ascii_case("light") {
            "light".to_owned()
        } else {
            "dark".to_owned()
        };
        self.palette = theme::palette_for(&self.settings.theme);
        theme::apply(ctx, self.palette);
        if let Some(store) = &self.store {
            if let Err(error) = store.set_theme(&self.settings.theme) {
                eprintln!("[feathertab] theme save failed: {error}");
            }
        }
        eprintln!("[feathertab] theme {}", self.settings.theme);
    }

    /// Reload shortcut/recent data for the New Tab page from
    /// the profile. Called when history or bookmarks change
    /// and when a New Tab page becomes active — not per frame.
    fn refresh_new_tab_data(&mut self) {
        if let Some(store) = &self.store {
            let history = store.history(50).unwrap_or_default();
            self.shortcuts = select_shortcuts(&self.bookmarks, &history, 8);
            self.recent = select_recent(&history, 3);
        }
    }

    /// Reload the History page rows for the current search.
    fn refresh_history_entries(&mut self) {
        if let Some(store) = &self.store {
            self.history_entries = store
                .search_history(&self.history_query, 500)
                .unwrap_or_default();
        }
    }

    fn history_count(&self) -> i64 {
        self.store
            .as_ref()
            .and_then(|store| store.history_count().ok())
            .unwrap_or(0)
    }

    fn clear_history(&mut self) {
        if let Some(store) = &self.store {
            match store.clear_history() {
                Ok(()) => eprintln!("[feathertab] history cleared"),
                Err(error) => eprintln!("[feathertab] clear history failed: {error}"),
            }
        }
        self.refresh_history_entries();
        self.refresh_new_tab_data();
    }

    /// Persist one settings change, logging failures instead of
    /// failing the interaction: the live value already applied.
    fn save_setting(&self, what: &str, result: Option<ft_core::StoreError>) {
        if let Some(error) = result {
            eprintln!("[feathertab] {what} save failed: {error}");
        }
    }

    fn run_settings_actions(&mut self, ctx: &egui::Context, actions: Vec<SettingsAction>) {
        for action in actions {
            match action {
                SettingsAction::SetSleepEnabled(enabled) => {
                    self.settings.sleep_enabled = enabled;
                    let result = self
                        .store
                        .as_ref()
                        .and_then(|store| store.set_sleep_enabled(enabled).err());
                    self.save_setting("sleep_enabled", result);
                    eprintln!("[feathertab] automatic tab sleep {enabled}");
                }
                SettingsAction::SetSleepTimeoutMinutes(minutes) => {
                    self.settings.sleep_timeout_minutes = minutes.max(1);
                    let result = self.store.as_ref().and_then(|store| {
                        store
                            .set_sleep_timeout_minutes(self.settings.sleep_timeout_minutes)
                            .err()
                    });
                    self.save_setting("sleep_timeout_minutes", result);
                }
                SettingsAction::SetNeverSleepPinned(never) => {
                    self.settings.never_sleep_pinned = never;
                    let result = self
                        .store
                        .as_ref()
                        .and_then(|store| store.set_never_sleep_pinned(never).err());
                    self.save_setting("never_sleep_pinned", result);
                }
                SettingsAction::SetNeverSleepAudio(never) => {
                    self.settings.never_sleep_audio = never;
                    let result = self
                        .store
                        .as_ref()
                        .and_then(|store| store.set_never_sleep_audio(never).err());
                    self.save_setting("never_sleep_audio", result);
                }
                SettingsAction::SetShowRamPill(show) => {
                    self.settings.show_ram_pill = show;
                    let result = self
                        .store
                        .as_ref()
                        .and_then(|store| store.set_show_ram_pill(show).err());
                    self.save_setting("show_ram_pill", result);
                }
                SettingsAction::SetSearchEngine(engine) => {
                    self.search_engine = engine;
                    self.settings.search_engine = engine.setting_name().to_owned();
                    let result = self
                        .store
                        .as_ref()
                        .and_then(|store| store.set_search_engine(engine.setting_name()).err());
                    self.save_setting("search_engine", result);
                    eprintln!("[feathertab] search engine {}", engine.display_name());
                }
                SettingsAction::SetTheme(name) => self.set_theme(ctx, &name),
                SettingsAction::ClearHistory => self.clear_history(),
            }
        }
    }

    fn run_history_actions(&mut self, ctx: &egui::Context, actions: Vec<HistoryAction>) {
        for action in actions {
            match action {
                HistoryAction::Navigate(url) => self.navigate_active(ctx, &url),
                HistoryAction::Delete(url) => {
                    if let Some(store) = &self.store {
                        let _ = store.delete_history(&url);
                    }
                    self.refresh_history_entries();
                    self.refresh_new_tab_data();
                }
                HistoryAction::Clear => self.clear_history(),
                HistoryAction::SearchChanged(query) => {
                    self.history_query = query;
                    self.refresh_history_entries();
                }
            }
        }
    }

    fn run_bookmarks_actions(&mut self, ctx: &egui::Context, actions: Vec<BookmarksAction>) {
        for action in actions {
            match action {
                BookmarksAction::Navigate(url) => self.navigate_active(ctx, &url),
                BookmarksAction::Delete(id) => {
                    if let Some(store) = &self.store {
                        let _ = store.delete_bookmark(id);
                    }
                    self.refresh_bookmarks();
                }
                BookmarksAction::Rename(id, title) => {
                    if let Some(store) = &self.store {
                        let _ = store.rename_bookmark(id, &title);
                    }
                    self.refresh_bookmarks();
                }
            }
        }
    }

    fn refresh_bookmarks(&mut self) {
        if let Some(store) = &self.store {
            self.bookmarks = store.bookmarks().unwrap_or_default();
        }
        self.refresh_new_tab_data();
    }

    /// Close the find bar and clear CEF's match highlight.
    fn close_find_bar(&mut self) {
        if self.find_bar.open {
            self.find_bar.close();
            self.engine.stop_finding(self.active_browser());
        }
    }

    fn run_find_actions(&mut self, actions: Vec<FindAction>) {
        for action in actions {
            match action {
                FindAction::Search {
                    text,
                    forward,
                    find_next,
                } => {
                    if text.trim().is_empty() {
                        self.engine.stop_finding(self.active_browser());
                    } else {
                        self.engine
                            .find(self.active_browser(), &text, forward, find_next);
                    }
                }
                FindAction::Close => {
                    self.close_find_bar();
                    self.page_focused = !self.tabs.active().is_internal_page();
                }
            }
        }
    }

    /// The prompt to show now: the oldest queued request whose
    /// tab is active. Background tabs' prompts wait their turn.
    fn active_prompt(&self) -> Option<&PendingPrompt> {
        let active = self.tabs.active().id;
        self.permission_queue
            .iter()
            .find(|prompt| prompt.tab == active)
    }

    fn answer_prompt(&mut self, action: PermissionAction) {
        let Some(prompt) = self.active_prompt() else {
            return;
        };
        let request_id = prompt.request_id;
        let decision = match action {
            PermissionAction::Allow => PermissionDecision::Allow,
            PermissionAction::Block => PermissionDecision::Block,
            PermissionAction::Dismiss => PermissionDecision::Dismiss,
        };
        let answered = self.engine.respond_permission(request_id, decision);
        eprintln!(
            "[feathertab] permission request {request_id} {decision:?} (delivered: {answered})"
        );
        self.permission_queue
            .retain(|prompt| prompt.request_id != request_id);
        self.page_focused = !self.tabs.active().is_internal_page() && !self.find_bar.open;
    }

    fn run_new_tab_actions(&mut self, ctx: &egui::Context, actions: Vec<NewTabAction>) {
        for action in actions {
            match action {
                NewTabAction::Navigate(url) => self.navigate_active(ctx, &url),
                NewTabAction::ToggleTheme => self.toggle_theme(ctx),
                NewTabAction::SleepInactive => self.sleep_inactive_now(),
            }
        }
    }

    fn run_chrome_actions(&mut self, ctx: &egui::Context, actions: Vec<ChromeAction>) {
        for action in actions {
            let active = self.active_browser();
            match action {
                ChromeAction::Back => self.go_back(ctx),
                ChromeAction::Forward => self.go_forward(ctx),
                ChromeAction::Reload => self.engine.reload(active),
                ChromeAction::Stop => self.engine.stop_load(active),
                ChromeAction::Navigate(url) => self.navigate_active(ctx, &url),
                ChromeAction::ToggleTheme => self.toggle_theme(ctx),
                ChromeAction::NewTab => self.open_new_tab(ctx, NEW_TAB_URL, false),
                ChromeAction::ActivateTab(id) => self.activate_tab(ctx, id),
                ChromeAction::CloseTab(id) => self.close_tab(ctx, id),
                ChromeAction::ToggleBookmark => self.toggle_bookmark_current(),
                ChromeAction::TogglePin => {
                    let id = self.tabs.active().id;
                    self.toggle_pin(id);
                }
                ChromeAction::OpenInternal(page) => {
                    self.navigate_active(ctx, page.url());
                }
                ChromeAction::OpenAbout => {
                    self.settings_page.show_about();
                    self.navigate_active(ctx, InternalPage::Settings.url());
                }
                ChromeAction::SleepInactive => self.sleep_inactive_now(),
                ChromeAction::ReloadTab(id) => {
                    if self.tabs.get(id).is_some_and(|tab| !tab.asleep) {
                        self.engine.reload(BrowserId(id.0));
                    }
                }
                ChromeAction::DuplicateTab(id) => {
                    if let Some(copy) = self.tabs.duplicate(id) {
                        eprintln!("[feathertab] duplicated tab {} as {}", id.0, copy.0);
                        self.after_active_changed(ctx, false);
                    }
                }
                ChromeAction::TogglePinTab(id) => self.toggle_pin(id),
                ChromeAction::SleepTab(id) => self.sleep_tab_now(ctx, id),
                ChromeAction::CloseOtherTabs(keep) => {
                    let closed = self.tabs.close_others(keep);
                    for id in &closed {
                        self.engine.close_browser(BrowserId(id.0));
                        self.browser_retry_at.remove(id);
                        self.back_to_internal.remove(id);
                        self.forward_from_internal.remove(id);
                        self.last_recorded.remove(id);
                        self.recorded_this_load.remove(id);
                    }
                    self.permission_queue.retain(|prompt| prompt.tab == keep);
                    if !closed.is_empty() {
                        eprintln!(
                            "[feathertab] closed {} other tab(s), kept {}",
                            closed.len(),
                            keep.0
                        );
                        self.after_active_changed(ctx, false);
                    }
                }
            }
        }
    }

    fn toggle_pin(&mut self, id: TabId) {
        if let Some(pinned) = self.tabs.toggle_pinned(id) {
            eprintln!(
                "[feathertab] tab {} {}",
                id.0,
                if pinned { "pinned" } else { "unpinned" }
            );
        }
    }

    /// Ctrl+D / star: toggle a bookmark for the active page.
    fn toggle_bookmark_current(&mut self) {
        if self.tabs.active().is_internal_page() {
            eprintln!("[feathertab] bookmark ignored: native page");
            return;
        }
        let tab = self.tabs.active();
        let (url, title) = (tab.url.clone(), tab.display_title().to_owned());
        let Some(store) = &self.store else {
            eprintln!("[feathertab] bookmark ignored: no profile store");
            return;
        };
        match store.toggle_bookmark(&url, &title, unix_now()) {
            Ok(true) => eprintln!("[feathertab] bookmarked {url}"),
            Ok(false) => eprintln!("[feathertab] bookmark removed {url}"),
            Err(error) => eprintln!("[feathertab] bookmark failed: {error}"),
        }
        self.bookmarks = store.bookmarks().unwrap_or_default();
        self.refresh_new_tab_data();
    }

    fn current_bookmarked(&self) -> bool {
        self.store.as_ref().is_some_and(|store| {
            store
                .is_bookmarked(&self.tabs.active().url)
                .unwrap_or(false)
        })
    }

    /// Suggestions for the text typed so far; empty unless the
    /// address bar is focused with something typed.
    fn current_suggestions(&self) -> Vec<Suggestion> {
        if !self.chrome.address_focused() || self.chrome.address_text().trim().is_empty() {
            return Vec::new();
        }
        self.store
            .as_ref()
            .and_then(|store| store.suggestions(self.chrome.address_text(), 8).ok())
            .unwrap_or_default()
    }

    /// Create browsers for tabs that do not have one yet (the
    /// first tab, popup tabs, a just-woken tab at its saved
    /// URL, a New Tab page that just navigated). Sleeping tabs
    /// and New Tab pages are skipped — having no browser is
    /// the point. Waits for the window to map first, like the
    /// core shell.
    fn ensure_browsers(&mut self, size: (i32, i32)) {
        if self.frames <= 15 {
            return;
        }
        let active_id = self.tabs.active().id;
        let pending: Vec<(TabId, String)> = self
            .tabs
            .iter()
            .filter(|tab| {
                !tab.asleep
                    && !tab.is_internal_page()
                    && !self.engine.has_browser(BrowserId(tab.id.0))
            })
            .map(|tab| (tab.id, tab.url.clone()))
            .collect();
        for (id, url) in pending {
            // ~3 seconds between retries (frames run at ~60fps);
            // the first attempt for a tab is always immediate.
            if let Some(last) = self.browser_retry_at.get(&id) {
                if self.frames.saturating_sub(*last) < 180 {
                    continue;
                }
            }
            let created = self.engine.create_browser(
                BrowserId(id.0),
                self.parent_xid.unwrap_or(0),
                size,
                &url,
                id != active_id,
            );
            if created {
                self.browser_retry_at.remove(&id);
            } else {
                self.browser_retry_at.insert(id, self.frames);
            }
        }
    }

    /// Record this update's work duration for diagnostics.
    /// Called on every `ui` return path; `last_frame_at` is
    /// stamped near the top of the update.
    fn note_frame_work(&mut self) {
        if let Some(at) = self.last_frame_at {
            let ms = at.elapsed().as_secs_f32() * 1000.0;
            if ms < 1000.0 {
                self.frame_ms = if self.frame_ms == 0.0 {
                    ms
                } else {
                    self.frame_ms * 0.9 + ms * 0.1
                };
            }
        }
    }

    fn note_input(&mut self) {
        let now = std::time::Instant::now();
        self.last_input_at = Some(now);
        if self.pending_input_at.is_none() {
            self.pending_input_at = Some(now);
        }
    }

    /// Drop paint-upload timestamps older than a second, so
    /// the diagnostics paint rate decays to 0 when painting
    /// stops instead of freezing at the last nonzero value.
    fn prune_paint_uploads(&mut self) {
        while self
            .paint_uploads
            .front()
            .is_some_and(|at| at.elapsed() > std::time::Duration::from_secs(1))
        {
            self.paint_uploads.pop_front();
        }
    }

    fn upload_frame(&mut self, ctx: &egui::Context) {
        let started = std::time::Instant::now();
        let Some(frame) = self.engine.take_frame(self.active_browser()) else {
            return;
        };
        self.last_paint = (frame.paint_count, frame.non_white_pixels);
        let now = std::time::Instant::now();
        self.last_paint_at = Some(now);
        self.paint_uploads.push_back(now);
        self.prune_paint_uploads();
        if let Some(prev) = self.last_upload_at {
            let interval = now.duration_since(prev).as_secs_f32() * 1000.0;
            // Only activity intervals describe smoothness; an
            // idle gap before this paint is not judder.
            if interval < 100.0 {
                self.paint_intervals_ms.push_back(interval);
                while self.paint_intervals_ms.len() > 240 {
                    self.paint_intervals_ms.pop_front();
                }
            }
        }
        self.last_upload_at = Some(now);
        if self.last_uploaded_paint_count > 0
            && frame.paint_count > self.last_uploaded_paint_count + 1
        {
            self.coalesced_paints += frame.paint_count - self.last_uploaded_paint_count - 1;
        }
        self.last_uploaded_paint_count = frame.paint_count;
        if let Some(input_at) = self.pending_input_at.take() {
            let latency = now.duration_since(input_at).as_secs_f32() * 1000.0;
            if latency < 1000.0 {
                self.input_latencies_ms.push_back(latency);
                while self.input_latencies_ms.len() > 120 {
                    self.input_latencies_ms.pop_front();
                }
            }
        }
        // Alpha is forced opaque in the engine, so premultiplied
        // == unmultiplied here; the unmultiplied constructor
        // runs per-pixel premultiply math (~ms at 1080p).
        let image =
            egui::ColorImage::from_rgba_premultiplied([frame.width, frame.height], &frame.rgba);
        let same_size = self.texture_size == Some((frame.full_width, frame.full_height));
        match &mut self.texture {
            // Partial upload: only the dirty region crosses to
            // the GPU (a blinking cursor is kilobytes, not the
            // full ~3 MB frame the old code uploaded at 30 fps).
            Some(texture) if same_size && !frame.full => {
                texture.set_partial([frame.x, frame.y], image, egui::TextureOptions::LINEAR);
            }
            Some(texture) if same_size => {
                texture.set(image, egui::TextureOptions::LINEAR);
            }
            _ => {
                self.texture =
                    Some(ctx.load_texture("ft-page", image, egui::TextureOptions::LINEAR));
                self.texture_size = Some((frame.full_width, frame.full_height));
            }
        }
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        self.upload_ms = if self.upload_ms == 0.0 {
            ms
        } else {
            self.upload_ms * 0.9 + ms * 0.1
        };
    }

    /// Test hook: keep `FEATHERTAB_MARKER` describing the current
    /// tab state, rewritten whenever that state changes.
    fn write_marker(&mut self) {
        let Ok(path) = std::env::var("FEATHERTAB_MARKER") else {
            return;
        };
        let active = self.tabs.active();
        let history = self
            .store
            .as_ref()
            .and_then(|store| store.history_count().ok())
            .unwrap_or(0);
        let key = format!(
            "tabs={} active={} loading={} painted={} bookmarks={} history={} sleep={} asleep={} ram_mb={} pinned={} search={} theme={} newtab={} shortcuts={} recent={} internal={:?} sleep_enabled={} never_pinned={} never_audio={} ram_pill={} find_open={} permissions={} url={} title={}",
            self.tabs.len(),
            self.tabs.active_index(),
            active.loading,
            self.texture.is_some() && self.last_paint.1 > 0,
            self.bookmarks.len(),
            history,
            self.settings.sleep_timeout_minutes,
            self.tabs.asleep_count(),
            self.ram_bytes.map(|b| b / (1024 * 1024)).unwrap_or(0),
            active.pinned,
            self.settings.search_engine,
            self.settings.theme,
            active.is_new_tab(),
            self.shortcuts.len(),
            self.recent.len(),
            active.internal_page(),
            self.settings.sleep_enabled,
            self.settings.never_sleep_pinned,
            self.settings.never_sleep_audio,
            self.settings.show_ram_pill,
            self.find_bar.open,
            self.permission_queue.len(),
            active.url,
            active.display_title(),
        );
        if key != self.last_marker_key || self.last_paint.0 != self.last_marker_paints {
            self.last_marker_key = key.clone();
            self.last_marker_paints = self.last_paint.0;
            let _ = std::fs::write(
                path,
                format!(
                    "{key} paints={} non_white={} paint_fps={} upload_ms={:.2} paint_p50_ms={:.1} paint_p95_ms={:.1} coalesced={} input_p50_ms={:.1} input_p95_ms={:.1} gl={}\n",
                    self.last_paint.0,
                    self.last_paint.1,
                    self.paint_uploads.len(),
                    self.upload_ms,
                    percentile(&self.paint_intervals_ms, 50.0),
                    percentile(&self.paint_intervals_ms, 95.0),
                    self.coalesced_paints,
                    percentile(&self.input_latencies_ms, 50.0),
                    percentile(&self.input_latencies_ms, 95.0),
                    self.gl_renderer
                ),
            );
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // Read modifiers off the key events themselves; the
        // frame-level modifier state can lag a fast chord.
        #[derive(Clone, Copy)]
        enum Shortcut {
            NewTab,
            CloseTab,
            CycleNext,
            CyclePrev,
            Jump(usize),
            JumpLast,
            FocusAddress,
            Reload,
            ToggleBookmark,
            SleepInactive,
            Find,
            OpenInternal(InternalPage),
        }
        let shortcuts: Vec<Shortcut> = ctx.input(|i| {
            let mut found = Vec::new();
            for event in &i.events {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                {
                    let shortcut = match key {
                        egui::Key::T if modifiers.ctrl => Some(Shortcut::NewTab),
                        egui::Key::W if modifiers.ctrl => Some(Shortcut::CloseTab),
                        egui::Key::Tab if modifiers.ctrl && modifiers.shift => {
                            Some(Shortcut::CyclePrev)
                        }
                        egui::Key::Tab if modifiers.ctrl => Some(Shortcut::CycleNext),
                        egui::Key::L if modifiers.ctrl => Some(Shortcut::FocusAddress),
                        egui::Key::R if modifiers.ctrl => Some(Shortcut::Reload),
                        egui::Key::D if modifiers.ctrl => Some(Shortcut::ToggleBookmark),
                        egui::Key::S if modifiers.ctrl && modifiers.shift => {
                            Some(Shortcut::SleepInactive)
                        }
                        egui::Key::F if modifiers.ctrl => Some(Shortcut::Find),
                        egui::Key::H if modifiers.ctrl => {
                            Some(Shortcut::OpenInternal(InternalPage::History))
                        }
                        egui::Key::O if modifiers.ctrl && modifiers.shift => {
                            Some(Shortcut::OpenInternal(InternalPage::Bookmarks))
                        }
                        egui::Key::Comma if modifiers.ctrl => {
                            Some(Shortcut::OpenInternal(InternalPage::Settings))
                        }
                        egui::Key::F5 => Some(Shortcut::Reload),
                        egui::Key::Num1 if modifiers.ctrl => Some(Shortcut::Jump(0)),
                        egui::Key::Num2 if modifiers.ctrl => Some(Shortcut::Jump(1)),
                        egui::Key::Num3 if modifiers.ctrl => Some(Shortcut::Jump(2)),
                        egui::Key::Num4 if modifiers.ctrl => Some(Shortcut::Jump(3)),
                        egui::Key::Num5 if modifiers.ctrl => Some(Shortcut::Jump(4)),
                        egui::Key::Num6 if modifiers.ctrl => Some(Shortcut::Jump(5)),
                        egui::Key::Num7 if modifiers.ctrl => Some(Shortcut::Jump(6)),
                        egui::Key::Num8 if modifiers.ctrl => Some(Shortcut::Jump(7)),
                        egui::Key::Num9 if modifiers.ctrl => Some(Shortcut::JumpLast),
                        _ => None,
                    };
                    if let Some(shortcut) = shortcut {
                        found.push(shortcut);
                    }
                }
            }
            found
        });
        for shortcut in shortcuts {
            match shortcut {
                Shortcut::NewTab => self.open_new_tab(ctx, NEW_TAB_URL, false),
                Shortcut::CloseTab => {
                    let id = self.tabs.active().id;
                    self.close_tab(ctx, id);
                }
                Shortcut::CycleNext => {
                    let before = self.tabs.active().id;
                    self.tabs.cycle_next();
                    if self.tabs.active().id != before {
                        self.after_active_changed(ctx, false);
                    }
                }
                Shortcut::CyclePrev => {
                    let before = self.tabs.active().id;
                    self.tabs.cycle_prev();
                    if self.tabs.active().id != before {
                        self.after_active_changed(ctx, false);
                    }
                }
                Shortcut::Jump(index) => {
                    let before = self.tabs.active().id;
                    self.tabs.activate(index);
                    if self.tabs.active().id != before {
                        self.after_active_changed(ctx, false);
                    }
                }
                Shortcut::JumpLast => {
                    let before = self.tabs.active().id;
                    self.tabs.activate(self.tabs.len() - 1);
                    if self.tabs.active().id != before {
                        self.after_active_changed(ctx, false);
                    }
                }
                Shortcut::FocusAddress => {
                    self.chrome.request_focus_address();
                    self.page_focused = false;
                }
                Shortcut::Reload => {
                    if !self.tabs.active().is_internal_page() {
                        self.engine.reload(self.active_browser());
                    }
                }
                Shortcut::ToggleBookmark => self.toggle_bookmark_current(),
                Shortcut::SleepInactive => self.sleep_inactive_now(),
                Shortcut::Find => {
                    if !self.tabs.active().is_internal_page() {
                        self.find_bar.open();
                        self.page_focused = false;
                    }
                }
                Shortcut::OpenInternal(page) => self.navigate_active(ctx, page.url()),
            }
        }
    }

    fn forward_input(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        // Menus, the suggestions dropdown, the find bar and the
        // permission prompt float over the page: their clicks
        // and keys are theirs, never the page's.
        let overlay =
            self.chrome.overlay_open() || self.find_bar.open || self.active_prompt().is_some();
        let active = self.active_browser();
        let ppp = ui.ctx().pixels_per_point();
        let modifiers = modifiers_of(ui);
        let to_view = |pos: egui::Pos2| {
            (
                ((pos.x - rect.min.x) * ppp) as i32,
                ((pos.y - rect.min.y) * ppp) as i32,
            )
        };
        let response = ui.interact(
            rect,
            egui::Id::unique("ft-page-input"),
            egui::Sense::click_and_drag(),
        );

        // Clicking the page focuses it; clicking the chrome (or
        // focusing the address bar) takes keyboard focus away.
        if ui.input(|i| i.pointer.primary_pressed()) && !overlay {
            let on_page = ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|pos| rect.contains(pos));
            self.page_focused = on_page;
            self.engine.set_focus(active, on_page);
        }
        if self.chrome.address_focused() || overlay {
            self.page_focused = false;
        }

        if let Some(pos) = response.hover_pos() {
            let (x, y) = to_view(pos);
            // Coalesce: a still hover re-sent every frame is a
            // CEF input event (and a page mousemove) per frame.
            if self.last_mouse_pos != Some((x, y)) {
                self.last_mouse_pos = Some((x, y));
                self.engine.mouse_move(active, x, y, modifiers);
            }
        }
        for (index, (button, engine_button)) in [
            (egui::PointerButton::Primary, MouseButton::Left),
            (egui::PointerButton::Secondary, MouseButton::Right),
            (egui::PointerButton::Middle, MouseButton::Middle),
        ]
        .into_iter()
        .enumerate()
        {
            // Note: not `is_pointer_button_down_on` — a fast click
            // can press and release inside one frame batch, by
            // which time the button is no longer "down on" the
            // widget and the press would be dropped.
            if ui.input(|i| i.pointer.button_pressed(button)) && !overlay {
                if let Some(pos) = ui
                    .input(|i| i.pointer.interact_pos())
                    .filter(|pos| rect.contains(*pos))
                {
                    let (x, y) = to_view(pos);
                    let clicks = if response.double_clicked_by(button) {
                        2
                    } else {
                        1
                    };
                    self.page_buttons_down[index] = true;
                    self.note_input();
                    self.engine
                        .mouse_click(active, x, y, engine_button, false, clicks, modifiers);
                }
            }
            if ui.input(|i| i.pointer.button_released(button)) && self.page_buttons_down[index] {
                self.page_buttons_down[index] = false;
                // Forward the release wherever the pointer is —
                // clamped to the page edge when it has left the
                // rect — so CEF never keeps a stuck button.
                let pos = ui
                    .input(|i| i.pointer.interact_pos())
                    .unwrap_or(rect.center());
                let clamped = egui::pos2(
                    pos.x.clamp(rect.min.x, rect.max.x),
                    pos.y.clamp(rect.min.y, rect.max.y),
                );
                let (x, y) = to_view(clamped);
                self.engine
                    .mouse_click(active, x, y, engine_button, true, 1, modifiers);
            }
        }
        if response.hovered() && !overlay {
            // Raw wheel events, not egui's smoothed delta:
            // Chromium does its own scroll animation, and
            // egui smoothing on top adds visible lag. One
            // coalesced CEF wheel event per frame.
            let mut scroll = egui::Vec2::ZERO;
            ui.input(|i| {
                for event in &i.events {
                    if let egui::Event::MouseWheel { unit, delta, .. } = event {
                        let scale = match unit {
                            egui::MouseWheelUnit::Line => 48.0,
                            egui::MouseWheelUnit::Page => rect.height(),
                            egui::MouseWheelUnit::Point => 1.0,
                        };
                        scroll += *delta * scale;
                    }
                }
            });
            if scroll == egui::Vec2::ZERO {
                scroll = ui.input(|i| i.smooth_scroll_delta);
            }
            if scroll != egui::Vec2::ZERO {
                if let Some(pos) = response.hover_pos() {
                    let (x, y) = to_view(pos);
                    self.note_input();
                    self.engine.mouse_wheel(
                        active,
                        x,
                        y,
                        (scroll.x * ppp) as i32,
                        (scroll.y * ppp) as i32,
                        modifiers,
                    );
                }
            }
        }

        if self.page_focused && !self.chrome.address_focused() {
            self.forward_keyboard(ui, modifiers);
        }
    }

    fn forward_keyboard(&mut self, ui: &egui::Ui, modifiers: Modifiers) {
        if ui.input(|i| !i.events.is_empty()) {
            self.note_input();
        }
        let active = self.active_browser();
        let events = ui.input(|i| i.events.clone());
        for event in events {
            match event {
                egui::Event::Text(text) => {
                    // Ctrl/Alt combos arrive as Key events; text
                    // with them held is not typing.
                    if !modifiers.control && !modifiers.alt && !modifiers.meta {
                        for ch in text.chars() {
                            self.engine.key_char(active, ch, modifiers);
                        }
                    }
                }
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers: key_modifiers,
                    ..
                } => {
                    // Shell shortcuts are not page input.
                    if key_modifiers.ctrl
                        && key_modifiers.shift
                        && matches!(key, egui::Key::S | egui::Key::O)
                    {
                        continue;
                    }
                    if key_modifiers.ctrl
                        && matches!(
                            key,
                            egui::Key::D
                                | egui::Key::F
                                | egui::Key::H
                                | egui::Key::Comma
                                | egui::Key::L
                                | egui::Key::R
                                | egui::Key::T
                                | egui::Key::W
                                | egui::Key::Tab
                                | egui::Key::Num1
                                | egui::Key::Num2
                                | egui::Key::Num3
                                | egui::Key::Num4
                                | egui::Key::Num5
                                | egui::Key::Num6
                                | egui::Key::Num7
                                | egui::Key::Num8
                                | egui::Key::Num9
                        )
                    {
                        continue;
                    }
                    let modifiers = Modifiers {
                        shift: key_modifiers.shift,
                        control: key_modifiers.ctrl,
                        alt: key_modifiers.alt,
                        meta: key_modifiers.mac_cmd,
                        ..modifiers
                    };
                    if let Some(code) = windows_key_code(key) {
                        self.engine.key_raw(active, code, pressed, modifiers);
                    }
                }
                _ => {}
            }
        }
    }
}

impl eframe::App for Shell {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.engine.pump();
        self.drain_engine_events(&ctx);
        self.handle_shortcuts(&ctx);
        self.check_tab_sleep();
        self.sample_ram();
        // CEF callbacks arrive on CEF threads, so the shell
        // polls — but not at 60 fps forever: that kept a core
        // busy on a still page. Fast while the page is loading,
        // painting, or receiving input; slow (4 fps, still
        // enough for the 1 s RAM sample and CEF timers) when
        // idle. Input itself wakes egui immediately via winit.
        // Paints/events/CEF pump work wake us immediately via
        // the engine wake callback; this timer is only a
        // fallback (RAM sample, sleep clock), so it no longer
        // needs to poll at frame rate.
        let active = self.frames < 60
            || self.tabs.active().loading
            || self
                .last_paint_at
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(500))
            || self
                .last_input_at
                .is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(500))
            || ctx.input(|i| !i.events.is_empty());
        if active && !self.tabs.active().is_internal_page() {
            // Vsync-paced frames while the page is active: each
            // shell frame ends by asking CEF for the next frame
            // (external begin frame), so presentation intervals
            // lock to the display instead of drifting against
            // CEF's own timer. Idle pages fall back to the
            // 250 ms heartbeat below, which also restarts
            // animation that begins without input.
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(if active {
                50
            } else {
                250
            }));
        }
        // Frame *work* time is measured at the end of this
        // update (see `note_frame_work` calls on the return
        // paths); the interval between updates would mostly
        // measure the repaint timer, not rendering cost.
        self.last_frame_at = Some(std::time::Instant::now());

        if self.frames == 0 {
            self.sync_window_title(&ctx);
        }
        let suggestions = self.current_suggestions();
        let policy = self.sleep_policy();
        let sleepable: Vec<TabId> = self
            .tabs
            .iter()
            .map(|tab| tab.id)
            .filter(|id| self.tabs.can_sleep_manually(*id, policy))
            .collect();
        let data = ChromeData {
            palette: self.palette,
            search_engine: self.search_engine,
            bookmarks: &self.bookmarks,
            suggestions: &suggestions,
            current_bookmarked: self.current_bookmarked(),
            ram_bytes: self.ram_bytes,
            asleep_count: self.tabs.asleep_count(),
            can_go_back: self.tabs.active().can_go_back
                || self.back_to_internal.contains_key(&self.tabs.active().id),
            can_go_forward: self.tabs.active().can_go_forward
                || (self.tabs.active().is_internal_page()
                    && self
                        .forward_from_internal
                        .contains_key(&self.tabs.active().id)),
            show_ram_pill: self.settings.show_ram_pill,
            can_sleep_inactive: self.can_sleep_inactive(),
            sleepable: &sleepable,
            version: VERSION,
        };
        let actions = self.chrome.show(ui, &self.tabs, &data);
        self.run_chrome_actions(&ctx, actions);

        let rect = ui.available_rect_before_wrap();
        let ppp = ctx.pixels_per_point();
        let size = (
            (rect.width() * ppp).max(1.0) as i32,
            (rect.height() * ppp).max(1.0) as i32,
        );

        self.frames += 1;
        self.ensure_browsers(size);
        if self.last_size != Some(size) {
            if self.last_size.is_some() {
                self.engine.resize_all(size);
            }
            self.last_size = Some(size);
        }
        if !self.tabs.active().is_internal_page() {
            self.upload_frame(&ctx);
        }
        self.write_marker();

        // Native pages: no CEF texture, no input forwarding.
        match self.tabs.active().internal_page() {
            Some(InternalPage::NewTab) => {
                let greeting = local_greeting_line();
                let active_id = self.tabs.active().id;
                let data = NewTabData {
                    palette: self.palette,
                    search_engine: self.search_engine,
                    greeting_line: &greeting,
                    shortcuts: &self.shortcuts,
                    recent: &self.recent,
                    now_unix: unix_now(),
                    asleep_count: self.tabs.asleep_count(),
                    tab_count: self.tabs.len(),
                    ram_bytes: self.ram_bytes,
                    sleep_auto: self.settings.sleep_enabled && self.sleep_policy().timeout_secs > 0,
                    can_sleep_inactive: self.can_sleep_inactive(),
                };
                let actions = self.new_tab.show(ui, rect, active_id, &data);
                self.run_new_tab_actions(&ctx, actions);
                self.note_frame_work();
                return;
            }
            Some(InternalPage::Settings) => {
                let data = SettingsData {
                    palette: self.palette,
                    settings: &self.settings,
                    asleep_count: self.tabs.asleep_count(),
                    ram_bytes: self.ram_bytes,
                    history_count: self.history_count(),
                    version: VERSION,
                };
                let actions = self.settings_page.show(ui, rect, &data);
                self.run_settings_actions(&ctx, actions);
                self.note_frame_work();
                return;
            }
            Some(InternalPage::History) => {
                let data = HistoryData {
                    palette: self.palette,
                    entries: &self.history_entries,
                    now_unix: unix_now(),
                    utc_offset_secs: local_utc_offset_secs(),
                };
                let actions = self.history_page.show(ui, rect, &data);
                self.run_history_actions(&ctx, actions);
                self.note_frame_work();
                return;
            }
            Some(InternalPage::Bookmarks) => {
                let data = BookmarksData {
                    palette: self.palette,
                    bookmarks: &self.bookmarks,
                };
                let actions = self.bookmarks_page.show(ui, rect, &data);
                self.run_bookmarks_actions(&ctx, actions);
                self.note_frame_work();
                return;
            }
            Some(InternalPage::Diagnostics) => {
                self.prune_paint_uploads();
                let data = DiagnosticsData {
                    palette: self.palette,
                    version: VERSION,
                    gl_renderer: &self.gl_renderer,
                    gl_vendor: &self.gl_vendor,
                    gl_version: &self.gl_version,
                    engine_switches: ENGINE_SWITCHES,
                    paint_fps: self.paint_uploads.len() as f32,
                    frame_ms: self.frame_ms,
                    upload_ms: self.upload_ms,
                    tab_count: self.tabs.len(),
                    asleep_count: self.tabs.asleep_count(),
                    ram_bytes: self.ram_bytes,
                    processes: &self.processes,
                    paint_p50_ms: percentile(&self.paint_intervals_ms, 50.0),
                    paint_p95_ms: percentile(&self.paint_intervals_ms, 95.0),
                    coalesced_paints: self.coalesced_paints,
                    input_p50_ms: percentile(&self.input_latencies_ms, 50.0),
                    input_p95_ms: percentile(&self.input_latencies_ms, 95.0),
                    external_begin_frame: self.engine.external_begin_frame(),
                };
                show_diagnostics(ui, rect, &data);
                self.note_frame_work();
                return;
            }
            None => {}
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, egui::Color32::WHITE);
        if let Some(texture) = &self.texture {
            painter.image(
                texture.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Loading…",
                egui::FontId::proportional(15.0),
                egui::Color32::DARK_GRAY,
            );
        }
        self.forward_input(ui, rect);

        // Floating over the page (design 09): the permission
        // prompt first — while it is up, the find bar waits, so
        // Esc answers the prompt and nothing else.
        let prompt = self
            .active_prompt()
            .map(|prompt| (prompt.heading.clone(), prompt.body.clone()));
        if let Some((heading, body)) = prompt {
            if let Some(action) = show_permission_prompt(ui, rect, self.palette, &heading, &body) {
                self.answer_prompt(action);
            }
        } else if self.find_bar.open {
            let actions = self.find_bar.show(ui, rect, self.palette);
            self.run_find_actions(actions);
        }
        // After input forwarding, ask CEF for the next frame:
        // this vsync's input is in the frame CEF produces next.
        self.engine.begin_frame(self.active_browser());
        self.note_frame_work();
    }
}

/// Nearest-rank percentile of recent samples; 0 when empty.
fn percentile(samples: &VecDeque<f32>, pct: f32) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f32> = samples.iter().copied().collect();
    sorted.sort_by(f32::total_cmp);
    let rank = ((pct / 100.0) * sorted.len() as f32).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

/// Unix seconds for history/bookmark timestamps.
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The New Tab greeting line in local time. `localtime_r`
/// reads the system timezone (the user's clock, not UTC);
/// formatting and greeting boundaries live in `ft-core`.
fn local_greeting_line() -> String {
    let secs = unix_now();
    // SAFETY: `tm` is a plain C struct; zeroed is a valid
    // starting value and localtime_r fills it or returns null.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the call; the
    // reentrant variant writes only into our `tm`.
    let result = unsafe { libc::localtime_r(&secs, &mut tm) };
    if !result.is_null() {
        return greeting_line(
            tm.tm_hour as u32,
            tm.tm_min as u32,
            tm.tm_wday as u32,
            (tm.tm_mon + 1) as u32,
            tm.tm_mday as u32,
        );
    }
    // UTC fallback (localtime_r failing is not expected on
    // Linux): civil-from-days after Howard Hinnant's algorithm.
    let days = secs.div_euclid(86_400);
    let day_secs = secs.rem_euclid(86_400);
    let weekday = (days + 4).rem_euclid(7) as u32; // 1970-01-01: Thursday
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    greeting_line(
        (day_secs / 3600) as u32,
        ((day_secs % 3600) / 60) as u32,
        weekday,
        month,
        day,
    )
}

/// Local offset from UTC in seconds (Dhaka: 21600), for
/// History day grouping. Falls back to UTC.
fn local_utc_offset_secs() -> i64 {
    let secs = unix_now();
    // SAFETY: same localtime_r use as `local_greeting_line`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let result = unsafe { libc::localtime_r(&secs, &mut tm) };
    if result.is_null() {
        0
    } else {
        tm.tm_gmtoff as i64
    }
}

fn modifiers_of(ui: &egui::Ui) -> Modifiers {
    let m = ui.input(|i| i.modifiers);
    let pointer = ui.input(|i| i.pointer.clone());
    Modifiers {
        shift: m.shift,
        control: m.ctrl,
        alt: m.alt,
        meta: m.mac_cmd,
        left_button: pointer.button_down(egui::PointerButton::Primary),
        middle_button: pointer.button_down(egui::PointerButton::Middle),
        right_button: pointer.button_down(egui::PointerButton::Secondary),
    }
}

/// Map egui keys to the VK_* codes Chromium expects in
/// `send_key_event`. Text characters additionally arrive as CHAR
/// events via `key_char`.
fn windows_key_code(key: egui::Key) -> Option<i32> {
    use egui::Key::*;
    let code = match key {
        Backspace => 0x08,
        Tab => 0x09,
        Enter => 0x0d,
        Escape => 0x1b,
        Space => 0x20,
        PageUp => 0x21,
        PageDown => 0x22,
        End => 0x23,
        Home => 0x24,
        ArrowLeft => 0x25,
        ArrowUp => 0x26,
        ArrowRight => 0x27,
        ArrowDown => 0x28,
        Delete => 0x2e,
        Num0 => 0x30,
        Num1 => 0x31,
        Num2 => 0x32,
        Num3 => 0x33,
        Num4 => 0x34,
        Num5 => 0x35,
        Num6 => 0x36,
        Num7 => 0x37,
        Num8 => 0x38,
        Num9 => 0x39,
        A => 0x41,
        B => 0x42,
        C => 0x43,
        D => 0x44,
        E => 0x45,
        F => 0x46,
        G => 0x47,
        H => 0x48,
        I => 0x49,
        J => 0x4a,
        K => 0x4b,
        L => 0x4c,
        M => 0x4d,
        N => 0x4e,
        O => 0x4f,
        P => 0x50,
        Q => 0x51,
        R => 0x52,
        S => 0x53,
        T => 0x54,
        U => 0x55,
        V => 0x56,
        W => 0x57,
        X => 0x58,
        Y => 0x59,
        Z => 0x5a,
        F1 => 0x70,
        F2 => 0x71,
        F3 => 0x72,
        F4 => 0x73,
        F5 => 0x74,
        F6 => 0x75,
        F7 => 0x76,
        F8 => 0x77,
        F9 => 0x78,
        F10 => 0x79,
        F11 => 0x7a,
        F12 => 0x7b,
        Semicolon => 0xba,
        Equals => 0xbb,
        Comma => 0xbc,
        Minus => 0xbd,
        Period => 0xbe,
        Slash => 0xbf,
        Backtick => 0xc0,
        OpenBracket => 0xdb,
        Backslash => 0xdc,
        CloseBracket => 0xdd,
        Quote => 0xde,
        _ => return None,
    };
    Some(code)
}

fn engine_config() -> EngineConfig {
    let cache_dir = std::env::var_os("FEATHERTAB_CACHE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp"));
            home.join(".cache/feathertab")
        });
    EngineConfig {
        cache_dir,
        resources_dir: std::env::var_os("CEF_PATH").map(PathBuf::from),
        // Test environments behind a TLS-intercepting proxy only.
        ignore_certificate_errors: std::env::var("FEATHERTAB_IGNORE_CERT_ERRORS").as_deref()
            == Ok("1"),
        // A/B measurement overrides; defaults are the product
        // behaviour (external begin frame on, zygote on).
        external_begin_frame: std::env::var("FEATHERTAB_EXTERNAL_BEGIN_FRAME").as_deref()
            != Ok("0"),
        no_zygote: std::env::var("FEATHERTAB_NO_ZYGOTE").as_deref() == Ok("1"),
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // CEF subprocesses re-exec this binary; they exit here.
    if let Some(code) = ft_engine::run_subprocess_if_needed() {
        std::process::exit(code);
    }

    let engine = Engine::initialize(&engine_config())?;
    eprintln!("[feathertab] CEF initialized (windowless)");

    let normalize = |url: &str| {
        InternalPage::from_url(url).map_or_else(|| url.to_owned(), |page| page.url().to_owned())
    };
    let start_url = normalize(
        &std::env::var("FEATHERTAB_START_URL").unwrap_or_else(|_| NEW_TAB_URL.to_owned()),
    );
    let start_urls: Vec<String> = std::env::var("FEATHERTAB_START_URLS")
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|url| !url.is_empty())
                .map(normalize)
                .collect()
        })
        .unwrap_or_default();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FeatherTab")
            .with_inner_size([1100.0, 750.0])
            .with_min_inner_size([480.0, 360.0]),
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::x11::EventLoopBuilderExtX11;
            builder.with_x11();
        })),
        ..Default::default()
    };

    let result = eframe::run_native(
        "FeatherTab",
        options,
        Box::new(move |cc| Ok(Box::new(Shell::new(cc, engine, start_url, start_urls)))),
    );

    ft_engine::shutdown();
    result.map_err(|e| e.into())
}
