//! Tab state model: the open tabs, which one is active, and the
//! invariants every open/close/switch must keep.
//!
//! Invariants:
//! - There is always at least one tab. Closing the last tab
//!   replaces it with a fresh one (browser-like; the window stays
//!   open) instead of leaving an empty strip.
//! - Tab ids are unique for the whole session and never reused,
//!   so engine callbacks for a closed tab can never land on a
//!   different tab that recycled its id.
//! - Engine callbacks are addressed by tab id, not "the active
//!   tab": an inactive tab keeps loading and updating its own
//!   title/address/state without touching the tab being viewed.
//!
//! Tab sleep lives here too: which tabs may sleep, and the
//! asleep/wake transitions, are pure decisions over an explicit
//! clock (seconds, supplied by the shell), so the strongest
//! tests in the workspace cover the headline feature without UI
//! or CEF. The shell owns the side effects — sleeping closes the
//! tab's CEF browser, waking recreates it at the saved URL.

/// The New Tab page's internal address. It is not a web page:
/// the shell renders the native New Tab page for it and creates
/// no CEF browser (no renderer, no RAM) until the tab navigates
/// somewhere real. Distinct from `about:blank`, which stays a
/// genuinely blank page when a site or the user asks for it.
pub const NEW_TAB_URL: &str = "about:newtab";
/// Native Settings page (design 08), rendered by the shell.
pub const SETTINGS_URL: &str = "about:settings";
/// Native History page (design 10), rendered by the shell.
pub const HISTORY_URL: &str = "about:history";
/// Native Bookmarks manager (design 11), rendered by the shell.
pub const BOOKMARKS_URL: &str = "about:bookmarks";
/// Native Diagnostics page: GPU renderer, paint rate, frame
/// time, per-process PSS and the engine switch set — what a
/// lag/RAM report from a real machine needs to be actionable.
pub const DIAGNOSTICS_URL: &str = "about:diagnostics";

/// A page FeatherTab renders itself instead of in CEF. Internal
/// pages have no browser and no renderer RAM, like the New Tab
/// page they grew from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InternalPage {
    NewTab,
    Settings,
    History,
    Bookmarks,
    Diagnostics,
}

impl InternalPage {
    /// Parse an internal address. The canonical form is
    /// `about:<name>`; `feathertab://<name>` (the form the
    /// design screens show) is accepted as an alias. Matching
    /// is case-insensitive and ignores a trailing slash.
    pub fn from_url(url: &str) -> Option<Self> {
        let lower = url.trim().to_ascii_lowercase();
        let name = lower
            .strip_prefix("about:")
            .or_else(|| lower.strip_prefix("feathertab://"))?;
        match name.trim_end_matches('/') {
            "newtab" => Some(Self::NewTab),
            "settings" => Some(Self::Settings),
            "history" => Some(Self::History),
            "bookmarks" => Some(Self::Bookmarks),
            "diagnostics" => Some(Self::Diagnostics),
            _ => None,
        }
    }

    /// The canonical address-bar form.
    pub fn url(self) -> &'static str {
        match self {
            Self::NewTab => NEW_TAB_URL,
            Self::Settings => SETTINGS_URL,
            Self::History => HISTORY_URL,
            Self::Bookmarks => BOOKMARKS_URL,
            Self::Diagnostics => DIAGNOSTICS_URL,
        }
    }

    /// Tab-strip / window title.
    pub fn title(self) -> &'static str {
        match self {
            Self::NewTab => "New Tab",
            Self::Settings => "Settings",
            Self::History => "History",
            Self::Bookmarks => "Bookmarks",
            Self::Diagnostics => "Diagnostics",
        }
    }
}

/// Tab-sleep policy from the profile settings (design 08).
/// The exemptions are settings, not constants: turning
/// "never sleep pinned tabs" off lets pinned tabs sleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepPolicy {
    /// Automatic sleep master switch. Manual sleep still works
    /// when this is off.
    pub enabled: bool,
    /// Inactivity before an inactive tab sleeps, in seconds.
    /// 0 also disables automatic sleep (testing override).
    pub timeout_secs: u64,
    pub never_sleep_pinned: bool,
    pub never_sleep_audio: bool,
}

impl SleepPolicy {
    /// The shipped defaults: sleep after `timeout_secs`,
    /// pinned and audible tabs exempt.
    pub fn new(timeout_secs: u64) -> Self {
        Self {
            enabled: true,
            timeout_secs,
            never_sleep_pinned: true,
            never_sleep_audio: true,
        }
    }
}

/// Stable identity for a tab within a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TabId(pub u64);

/// Everything the chrome needs to draw one tab and its toolbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub id: TabId,
    /// Page title from the engine; empty until the page reports one.
    pub title: String,
    /// Current address from the engine (after redirects).
    pub url: String,
    /// Favicon URLs the page declared. The chrome draws a letter
    /// placeholder for now; fetching/decoding is a later step.
    pub favicon_urls: Vec<String>,
    /// True while the main frame is loading.
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// Pinned tabs never sleep (REQUIREMENT.md).
    pub pinned: bool,
    /// Asleep: no CEF browser exists for this tab; only the
    /// saved `url`/`title` above remain. Clicking wakes it and
    /// the shell recreates the browser at `url`.
    pub asleep: bool,
    /// The page is playing audio; audible tabs never sleep.
    /// CEF exposes no audible-state callback in the bindings we
    /// use (only an audio *capture* handler, which would divert
    /// the sound away from the user), so the engine does not set
    /// this yet — the exemption is modelled and tested here so
    /// wiring a future signal is a one-line change.
    pub audible: bool,
    /// Clock second (shell-supplied, monotonic) when this tab
    /// was last active or opened. Inactivity is measured from
    /// here; the active tab is stamped continuously and is
    /// never a sleep candidate regardless.
    pub last_active_secs: u64,
}

impl Tab {
    fn new(id: TabId, url: impl Into<String>) -> Self {
        Self {
            id,
            title: String::new(),
            url: url.into(),
            favicon_urls: Vec::new(),
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            pinned: false,
            asleep: false,
            audible: false,
            last_active_secs: 0,
        }
    }

    /// True while this tab shows the native New Tab page.
    pub fn is_new_tab(&self) -> bool {
        self.url == NEW_TAB_URL
    }

    /// The native page this tab shows, if any.
    pub fn internal_page(&self) -> Option<InternalPage> {
        InternalPage::from_url(&self.url)
    }

    /// True for every native page (New Tab, Settings, History,
    /// Bookmarks): no CEF browser exists for these tabs.
    pub fn is_internal_page(&self) -> bool {
        self.internal_page().is_some()
    }

    /// What the tab strip shows: the page title, falling back to the
    /// host, then to a neutral label. Never an empty tab.
    pub fn display_title(&self) -> &str {
        // CEF reports the literal "about:blank" as a blank
        // page's title; that is not a title worth showing. The
        // New Tab page has no engine title at all.
        if let Some(page) = self.internal_page() {
            return page.title();
        }
        let title = self.title.trim();
        if !title.is_empty() && title != "about:blank" {
            return title;
        }
        let host = host_of(&self.url);
        if !host.is_empty() {
            return host;
        }
        "New Tab"
    }
}

/// Extract the host part of a URL for display, without pulling in a
/// URL parser. Returns "" for URLs with no host (`about:blank`).
fn host_of(url: &str) -> &str {
    let after_scheme = match url.split_once("://") {
        Some((_, rest)) => rest,
        None => return "",
    };
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    // Strip userinfo and port.
    let host = authority.rsplit('@').next().unwrap_or_default();
    host.split(':').next().unwrap_or_default()
}

/// What a [`Tabs::close`] did, so the shell can tear down the
/// closed tab's browser and create one for a replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloseOutcome {
    /// The tab that was closed.
    pub closed_id: TabId,
    /// `Some` when the closed tab was the last one and a fresh
    /// tab replaced it (now the only, active tab).
    pub replacement_id: Option<TabId>,
}

/// The set of open tabs and which one is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tabs {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    /// Latest clock second the shell reported. Open/activate
    /// stamp tabs from it, so callers only thread time through
    /// [`Tabs::note_activity`] / [`Tabs::sleep_candidates`].
    clock_secs: u64,
}

impl Tabs {
    /// Start a session with one tab open at `url`.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            tabs: vec![Tab::new(TabId(1), url)],
            active: 0,
            next_id: 2,
            clock_secs: 0,
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter()
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn active_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn fresh_id(&mut self) -> TabId {
        let id = TabId(self.next_id);
        self.next_id += 1;
        id
    }

    /// Open a new tab at `url` (appended at the end, like Ctrl+T)
    /// and make it active. Returns its id.
    pub fn open(&mut self, url: impl Into<String>) -> TabId {
        // The outgoing tab was active until now; its inactivity
        // clock starts at this switch, not when it was opened.
        self.tabs[self.active].last_active_secs = self.clock_secs;
        let id = self.fresh_id();
        let mut tab = Tab::new(id, url);
        tab.last_active_secs = self.clock_secs;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
        id
    }

    /// Open a new tab at `url` without switching to it (a
    /// background popup / Ctrl+click). Returns its id.
    pub fn open_background(&mut self, url: impl Into<String>) -> TabId {
        let id = self.fresh_id();
        let mut tab = Tab::new(id, url);
        // A background tab's inactivity runs from when it opened.
        tab.last_active_secs = self.clock_secs;
        self.tabs.push(tab);
        id
    }

    /// Close the tab at `index`.
    ///
    /// Activation after the close follows the usual browser rule:
    /// closing an inactive tab keeps the same tab active; closing
    /// the active tab activates its right neighbour, or the left
    /// one when it was last. Closing the only tab replaces it
    /// with a fresh tab at `fresh_url` (the window stays open).
    /// Out-of-range is `None`, so a stale UI click can never
    /// panic the shell.
    pub fn close(&mut self, index: usize, fresh_url: &str) -> Option<CloseOutcome> {
        if index >= self.tabs.len() {
            return None;
        }
        if self.tabs.len() == 1 {
            let closed_id = self.tabs[0].id;
            let replacement_id = self.fresh_id();
            self.tabs[0] = Tab::new(replacement_id, fresh_url);
            self.tabs[0].last_active_secs = self.clock_secs;
            self.active = 0;
            return Some(CloseOutcome {
                closed_id,
                replacement_id: Some(replacement_id),
            });
        }
        self.tabs[self.active].last_active_secs = self.clock_secs;
        let closed = self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        } else if index == self.active && self.active >= self.tabs.len() {
            // Closed the active last tab: fall back to the left.
            self.active = self.tabs.len() - 1;
        }
        // index == active (not last): the right neighbour slides
        // into `active`. index > active: nothing moves.
        self.tabs[self.active].last_active_secs = self.clock_secs;
        Some(CloseOutcome {
            closed_id: closed.id,
            replacement_id: None,
        })
    }

    /// Close the tab with `id`; see [`Tabs::close`].
    pub fn close_by_id(&mut self, id: TabId, fresh_url: &str) -> Option<CloseOutcome> {
        let index = self.index_of(id)?;
        self.close(index, fresh_url)
    }

    /// Make the tab at `index` active. Out-of-range is ignored so
    /// a stale UI click can never panic the shell.
    pub fn activate(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.set_active(index);
        }
    }

    /// Switch the active tab, stamping both sides with the
    /// clock: the outgoing tab's inactivity starts now, the
    /// incoming one is active now.
    fn set_active(&mut self, index: usize) {
        if index != self.active {
            self.tabs[self.active].last_active_secs = self.clock_secs;
            self.active = index;
        }
        self.tabs[self.active].last_active_secs = self.clock_secs;
    }

    /// Make the tab with `id` active. Returns false if there is
    /// no such tab (already closed).
    pub fn activate_by_id(&mut self, id: TabId) -> bool {
        match self.index_of(id) {
            Some(index) => {
                self.set_active(index);
                true
            }
            None => false,
        }
    }

    /// Duplicate a tab (tab context menu): a fresh tab at the
    /// same URL, inserted right after the original and made
    /// active. The copy starts awake and unpinned; a sleeping
    /// original stays asleep. Unknown id is `None`.
    pub fn duplicate(&mut self, id: TabId) -> Option<TabId> {
        let index = self.index_of(id)?;
        let (url, title, favicon_urls) = {
            let original = &self.tabs[index];
            (
                original.url.clone(),
                original.title.clone(),
                original.favicon_urls.clone(),
            )
        };
        self.tabs[self.active].last_active_secs = self.clock_secs;
        let new_id = self.fresh_id();
        let mut tab = Tab::new(new_id, url);
        tab.title = title;
        tab.favicon_urls = favicon_urls;
        tab.last_active_secs = self.clock_secs;
        self.tabs.insert(index + 1, tab);
        self.active = index + 1;
        Some(new_id)
    }

    /// Close every tab except `keep` (tab context menu), which
    /// becomes the active tab. Returns the closed ids so the
    /// shell can tear their browsers down. Unknown keep id
    /// closes nothing.
    pub fn close_others(&mut self, keep: TabId) -> Vec<TabId> {
        if self.index_of(keep).is_none() {
            return Vec::new();
        }
        let closed: Vec<TabId> = self
            .tabs
            .iter()
            .map(|tab| tab.id)
            .filter(|id| *id != keep)
            .collect();
        self.tabs.retain(|tab| tab.id == keep);
        self.active = 0;
        self.tabs[0].last_active_secs = self.clock_secs;
        closed
    }

    /// Ctrl+Tab: activate the next tab, wrapping at the end.
    pub fn cycle_next(&mut self) {
        let next = (self.active + 1) % self.tabs.len();
        self.set_active(next);
    }

    /// Ctrl+Shift+Tab: activate the previous tab, wrapping.
    pub fn cycle_prev(&mut self) {
        let prev = (self.active + self.tabs.len() - 1) % self.tabs.len();
        self.set_active(prev);
    }

    // -- Tab sleep -------------------------------------------------
    //
    // Decisions only; the shell closes/recreates CEF browsers.
    // A tab may sleep when it is inactive, awake, unpinned,
    // silent and not loading. The active tab never sleeps.

    /// Report the current clock second and stamp the active
    /// tab with it. The shell calls this about once a second;
    /// open/switch stamping uses the latest reported clock.
    pub fn note_activity(&mut self, now_secs: u64) {
        self.clock_secs = now_secs;
        self.tabs[self.active].last_active_secs = now_secs;
    }

    fn may_sleep(&self, index: usize, policy: SleepPolicy) -> bool {
        let tab = &self.tabs[index];
        index != self.active
            && !tab.asleep
            && !tab.loading
            && !(policy.never_sleep_pinned && tab.pinned)
            && !(policy.never_sleep_audio && tab.audible)
            // Native pages have no browser; sleeping one would
            // only dim its title for no RAM back.
            && !tab.is_internal_page()
    }

    /// Whether `id` could sleep under `policy` right now
    /// (context-menu enablement). The active tab never sleeps;
    /// the shell switches away first for "sleep this tab now".
    pub fn can_sleep(&self, id: TabId, policy: SleepPolicy) -> bool {
        self.index_of(id)
            .is_some_and(|index| self.may_sleep(index, policy))
    }

    /// Whether "sleep this tab now" can work on `id`: like
    /// [`Self::can_sleep`], but the active tab qualifies when
    /// another tab exists for the shell to switch to first.
    /// The only tab can never sleep — the window would have
    /// nothing to show.
    pub fn can_sleep_manually(&self, id: TabId, policy: SleepPolicy) -> bool {
        let Some(index) = self.index_of(id) else {
            return false;
        };
        if index == self.active {
            if self.tabs.len() < 2 {
                return false;
            }
            let tab = &self.tabs[index];
            !tab.asleep
                && !tab.loading
                && !(policy.never_sleep_pinned && tab.pinned)
                && !(policy.never_sleep_audio && tab.audible)
                && !tab.is_internal_page()
        } else {
            self.may_sleep(index, policy)
        }
    }

    /// Tabs whose inactivity reached the policy timeout and may
    /// sleep now. Automatic sleep off (or a zero timeout, the
    /// testing override) means no candidates; manual sleep
    /// still works. Inactivity is measured from when the tab
    /// was last active or opened.
    pub fn sleep_candidates_with_policy(
        &mut self,
        now_secs: u64,
        policy: SleepPolicy,
    ) -> Vec<TabId> {
        self.note_activity(now_secs);
        if !policy.enabled || policy.timeout_secs == 0 {
            return Vec::new();
        }
        (0..self.tabs.len())
            .filter(|&index| {
                self.may_sleep(index, policy)
                    && now_secs.saturating_sub(self.tabs[index].last_active_secs)
                        >= policy.timeout_secs
            })
            .map(|index| self.tabs[index].id)
            .collect()
    }

    /// [`Self::sleep_candidates_with_policy`] with the default
    /// exemptions (pinned/audible never sleep).
    pub fn sleep_candidates(&mut self, now_secs: u64, timeout_secs: u64) -> Vec<TabId> {
        self.sleep_candidates_with_policy(now_secs, SleepPolicy::new(timeout_secs))
    }

    /// Put one tab to sleep, keeping its saved URL/title.
    /// Refuses (returns false) for the active tab and for
    /// tabs the policy exempts, so a stale candidate list can
    /// never sleep the wrong tab.
    pub fn sleep_tab_with_policy(&mut self, id: TabId, policy: SleepPolicy) -> bool {
        let Some(index) = self.index_of(id) else {
            return false;
        };
        if !self.may_sleep(index, policy) {
            return false;
        }
        self.tabs[index].asleep = true;
        self.tabs[index].loading = false;
        self.tabs[index].audible = false;
        true
    }

    /// [`Self::sleep_tab_with_policy`] with default exemptions.
    pub fn sleep_tab(&mut self, id: TabId) -> bool {
        self.sleep_tab_with_policy(id, SleepPolicy::new(0))
    }

    /// Manual "sleep inactive tabs now" (Ctrl+Shift+S, main
    /// menu): every tab that may sleep under the policy's
    /// exemptions, regardless of the automatic switch/timeout.
    /// Returns the tabs actually put to sleep.
    pub fn sleep_inactive_with_policy(&mut self, now_secs: u64, policy: SleepPolicy) -> Vec<TabId> {
        self.note_activity(now_secs);
        let ids: Vec<TabId> = (0..self.tabs.len())
            .filter(|&index| self.may_sleep(index, policy))
            .map(|index| self.tabs[index].id)
            .collect();
        ids.into_iter()
            .filter(|id| self.sleep_tab_with_policy(*id, policy))
            .collect()
    }

    /// [`Self::sleep_inactive_with_policy`] with default
    /// exemptions.
    pub fn sleep_inactive(&mut self, now_secs: u64) -> Vec<TabId> {
        self.sleep_inactive_with_policy(now_secs, SleepPolicy::new(0))
    }

    /// Wake a sleeping tab: it is awake and active-now again;
    /// the shell recreates its browser at the saved URL.
    /// Returns false when the tab was not asleep.
    pub fn wake(&mut self, id: TabId, now_secs: u64) -> bool {
        self.clock_secs = now_secs;
        let Some(tab) = self.tab_mut(id) else {
            return false;
        };
        if !tab.asleep {
            return false;
        }
        tab.asleep = false;
        tab.last_active_secs = now_secs;
        true
    }

    pub fn asleep_count(&self) -> usize {
        self.tabs.iter().filter(|tab| tab.asleep).count()
    }

    /// Pin/unpin a tab. Pinned tabs never sleep. Pinning a
    /// sleeping tab wakes it — a pinned tab is one the user
    /// wants kept alive, not a saved URL. Returns the new
    /// pinned state, or `None` for an unknown id.
    pub fn toggle_pinned(&mut self, id: TabId) -> Option<bool> {
        let tab = self.tab_mut(id)?;
        tab.pinned = !tab.pinned;
        if tab.pinned {
            tab.asleep = false;
        }
        Some(tab.pinned)
    }

    /// Engine audible-state report (see [`Tab::audible`] for why
    /// nothing calls this yet).
    pub fn on_audible_changed(&mut self, id: TabId, audible: bool) {
        if let Some(tab) = self.tab_mut(id) {
            if !tab.asleep {
                tab.audible = audible;
            }
        }
    }

    // -- Engine callbacks, addressed by tab id. A callback for a
    // tab that has since closed is dropped, never applied to
    // whichever tab happens to be active.

    fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn on_title_changed(&mut self, id: TabId, title: String) {
        if let Some(tab) = self.tab_mut(id) {
            if !tab.asleep {
                tab.title = title;
            }
        }
    }

    pub fn on_address_changed(&mut self, id: TabId, url: String) {
        if let Some(tab) = self.tab_mut(id) {
            // An asleep tab's saved URL is its wake target; a
            // late callback from the closing browser must not
            // overwrite it.
            if !tab.asleep {
                tab.url = url;
            }
        }
    }

    pub fn on_favicon_urls_changed(&mut self, id: TabId, urls: Vec<String>) {
        if let Some(tab) = self.tab_mut(id) {
            tab.favicon_urls = urls;
        }
    }

    pub fn on_loading_changed(
        &mut self,
        id: TabId,
        loading: bool,
        can_go_back: bool,
        can_go_forward: bool,
    ) {
        if let Some(tab) = self.tab_mut(id) {
            if tab.asleep {
                return;
            }
            tab.loading = loading;
            tab.can_go_back = can_go_back;
            tab.can_go_forward = can_go_forward;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three_tabs() -> Tabs {
        let mut tabs = Tabs::new("https://one.example/");
        tabs.open("https://two.example/");
        tabs.open("https://three.example/");
        tabs
    }

    fn ids(tabs: &Tabs) -> Vec<TabId> {
        tabs.iter().map(|tab| tab.id).collect()
    }

    #[test]
    fn new_session_has_one_active_tab() {
        let tabs = Tabs::new("https://example.com/");
        assert_eq!(tabs.len(), 1);
        assert!(!tabs.is_empty());
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.active().url, "https://example.com/");
        assert!(!tabs.active().loading);
        assert!(!tabs.active().can_go_back);
        assert!(!tabs.active().can_go_forward);
    }

    #[test]
    fn display_title_falls_back_to_host_then_new_tab() {
        let mut tabs = Tabs::new("https://www.example.com:8443/path?q=1");
        let id = tabs.active().id;
        assert_eq!(tabs.active().display_title(), "www.example.com");
        tabs.on_title_changed(id, "  Example Domain  ".to_owned());
        assert_eq!(tabs.active().display_title(), "Example Domain");
        tabs.on_title_changed(id, "   ".to_owned());
        assert_eq!(tabs.active().display_title(), "www.example.com");

        let mut blank = Tabs::new("about:blank");
        assert_eq!(blank.active().display_title(), "New Tab");
        let blank_id = blank.active().id;
        blank.on_title_changed(blank_id, "about:blank".to_owned());
        assert_eq!(blank.active().display_title(), "New Tab");
    }

    #[test]
    fn new_tab_url_is_a_new_tab_not_a_blank_page() {
        let tabs = Tabs::new(NEW_TAB_URL);
        assert!(tabs.active().is_new_tab());
        assert_eq!(tabs.active().display_title(), "New Tab");
        let blank = Tabs::new("about:blank");
        assert!(!blank.active().is_new_tab());
        // Closing the last tab can replace it with a New Tab page.
        let mut single = Tabs::new("https://example.com/");
        let outcome = single.close(0, NEW_TAB_URL).unwrap();
        assert!(outcome.replacement_id.is_some());
        assert!(single.active().is_new_tab());
    }

    #[test]
    fn open_appends_and_activates_background_open_does_not() {
        let mut tabs = Tabs::new("https://example.com/");
        let first = tabs.active().id;
        let second = tabs.open("https://example.org/");
        assert_ne!(first, second);
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.active().id, second);
        assert_eq!(tabs.active_index(), 1);

        let third = tabs.open_background("https://example.net/");
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs.active().id, second, "background open must not switch");
        assert_eq!(ids(&tabs), vec![first, second, third]);
    }

    #[test]
    fn activate_by_index_and_id_ignore_stale_targets() {
        let mut tabs = three_tabs();
        let all = ids(&tabs);
        tabs.activate(0);
        assert_eq!(tabs.active().id, all[0]);
        tabs.activate(99);
        assert_eq!(tabs.active().id, all[0], "out-of-range is a no-op");
        assert!(tabs.activate_by_id(all[2]));
        assert_eq!(tabs.active_index(), 2);
        assert!(!tabs.activate_by_id(TabId(999)));
        assert_eq!(tabs.active().id, all[2]);
    }

    #[test]
    fn cycle_wraps_in_both_directions() {
        let mut tabs = three_tabs();
        tabs.activate(0);
        tabs.cycle_next();
        assert_eq!(tabs.active_index(), 1);
        tabs.cycle_next();
        tabs.cycle_next();
        assert_eq!(tabs.active_index(), 0, "wraps past the last tab");
        tabs.cycle_prev();
        assert_eq!(tabs.active_index(), 2, "wraps before the first tab");
        tabs.cycle_prev();
        assert_eq!(tabs.active_index(), 1);

        let mut single = Tabs::new("about:blank");
        single.cycle_next();
        single.cycle_prev();
        assert_eq!(single.active_index(), 0);
    }

    #[test]
    fn closing_inactive_tab_keeps_the_same_tab_active() {
        // Inactive tab before the active one.
        let mut tabs = three_tabs();
        let all = ids(&tabs);
        tabs.activate(2);
        let outcome = tabs.close(0, "about:blank").unwrap();
        assert_eq!(outcome.closed_id, all[0]);
        assert_eq!(outcome.replacement_id, None);
        assert_eq!(tabs.active().id, all[2]);
        assert_eq!(tabs.active_index(), 1);

        // Inactive tab after the active one.
        let mut tabs = three_tabs();
        let all = ids(&tabs);
        tabs.activate(0);
        tabs.close(2, "about:blank").unwrap();
        assert_eq!(tabs.active().id, all[0]);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(ids(&tabs), vec![all[0], all[1]]);
    }

    #[test]
    fn closing_active_tab_activates_right_then_left_neighbour() {
        let mut tabs = three_tabs();
        let all = ids(&tabs);
        tabs.activate(1);
        tabs.close(1, "about:blank").unwrap();
        assert_eq!(tabs.active().id, all[2], "right neighbour takes over");
        assert_eq!(tabs.active_index(), 1);

        // Now the active tab is last; closing it falls back left.
        tabs.close(1, "about:blank").unwrap();
        assert_eq!(tabs.active().id, all[0]);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.len(), 1);
    }

    #[test]
    fn closing_the_last_tab_opens_a_fresh_one() {
        let mut tabs = Tabs::new("https://example.com/");
        let only = tabs.active().id;
        let outcome = tabs.close(0, "about:blank").unwrap();
        assert_eq!(outcome.closed_id, only);
        let replacement = outcome.replacement_id.expect("fresh tab replaces it");
        assert_ne!(replacement, only);
        assert_eq!(tabs.len(), 1, "never zero tabs");
        assert_eq!(tabs.active().id, replacement);
        assert_eq!(tabs.active().url, "about:blank");
        assert_eq!(tabs.active().display_title(), "New Tab");
    }

    #[test]
    fn close_out_of_range_and_unknown_id_are_noops() {
        let mut tabs = three_tabs();
        let before = ids(&tabs);
        assert_eq!(tabs.close(3, "about:blank"), None);
        assert_eq!(tabs.close_by_id(TabId(999), "about:blank"), None);
        assert_eq!(ids(&tabs), before);
    }

    #[test]
    fn ids_are_never_reused_after_close() {
        let mut tabs = three_tabs();
        let closed = ids(&tabs)[1];
        tabs.close_by_id(closed, "about:blank").unwrap();
        let opened = tabs.open("https://example.com/");
        assert_ne!(opened, closed);
        assert!(!ids(&tabs).contains(&closed));
        // Even the fresh replacement for the last tab is new.
        let mut single = Tabs::new("about:blank");
        let first = single.active().id;
        let outcome = single.close(0, "about:blank").unwrap();
        assert_ne!(outcome.replacement_id.unwrap(), first);
    }

    #[test]
    fn engine_callbacks_only_touch_their_own_tab() {
        let mut tabs = three_tabs();
        let all = ids(&tabs);
        tabs.activate(0);

        // The inactive second tab finishes loading in the
        // background; the viewed tab must not change.
        tabs.on_title_changed(all[1], "Two".to_owned());
        tabs.on_address_changed(all[1], "https://two.example/landed".to_owned());
        tabs.on_loading_changed(all[1], false, true, false);
        tabs.on_favicon_urls_changed(all[1], vec!["https://two.example/favicon.ico".into()]);

        assert_eq!(tabs.active().title, "");
        assert_eq!(tabs.active().url, "https://one.example/");
        assert!(!tabs.active().can_go_back);
        let second = tabs.get(all[1]).unwrap();
        assert_eq!(second.title, "Two");
        assert_eq!(second.url, "https://two.example/landed");
        assert!(second.can_go_back);
        assert_eq!(second.favicon_urls.len(), 1);

        // Callbacks for a closed tab are dropped, not redirected.
        tabs.close_by_id(all[1], "about:blank").unwrap();
        tabs.on_title_changed(all[1], "Ghost".to_owned());
        tabs.on_address_changed(all[1], "https://ghost.example/".to_owned());
        assert_eq!(tabs.active().title, "");
        assert_eq!(tabs.active().url, "https://one.example/");
        assert_eq!(tabs.get(all[2]).unwrap().title, "");
    }
    // -- Tab sleep -------------------------------------------------

    /// Three tabs opened at t=0/10/20, third active, clock at 20.
    fn sleepy_tabs() -> (Tabs, Vec<TabId>) {
        let mut tabs = Tabs::new("https://one.example/");
        tabs.note_activity(0);
        tabs.note_activity(10);
        tabs.open("https://two.example/");
        tabs.note_activity(20);
        tabs.open("https://three.example/");
        let all = ids(&tabs);
        (tabs, all)
    }

    #[test]
    fn inactive_tabs_sleep_after_timeout_active_never_does() {
        let (mut tabs, all) = sleepy_tabs();
        // t=100, timeout 90: tab1 inactive since 10 (90s, due),
        // tab2 inactive since 20 (80s, not yet), tab3 active.
        assert_eq!(tabs.sleep_candidates(100, 90), vec![all[0]]);
        assert!(tabs.sleep_tab(all[0]));
        assert!(tabs.get(all[0]).unwrap().asleep);
        assert_eq!(tabs.asleep_count(), 1);
        // Already asleep: not a candidate again, cannot re-sleep.
        assert_eq!(tabs.sleep_candidates(1000, 90), vec![all[1]]);
        assert!(!tabs.sleep_tab(all[0]));
        // The active tab never sleeps, however old, and a direct
        // sleep request for it is refused.
        assert!(!tabs.sleep_tab(all[2]));
        assert!(!tabs.active().asleep);
        // Timeout 0 disables automatic sleep.
        assert!(tabs.sleep_candidates(100_000, 0).is_empty());
    }

    #[test]
    fn inactivity_runs_from_last_switch_not_from_open() {
        let (mut tabs, all) = sleepy_tabs();
        // View tab1 again at t=500, leave at t=600.
        tabs.note_activity(500);
        tabs.activate(0);
        tabs.note_activity(600);
        tabs.activate(2);
        // At t=650 with a 90s timeout tab1 has been inactive
        // 50s — awake — even though it opened at t=0.
        let due = tabs.sleep_candidates(650, 90);
        assert!(!due.contains(&all[0]), "recently viewed tab stays awake");
        assert!(due.contains(&all[1]), "tab2 untouched since t=20 sleeps");
        // At t=690 tab1 reaches 90s inactive and is due.
        assert!(tabs.sleep_candidates(690, 90).contains(&all[0]));
    }

    #[test]
    fn background_tab_inactivity_runs_from_open() {
        let mut tabs = Tabs::new("https://one.example/");
        tabs.note_activity(100);
        let bg = tabs.open_background("https://bg.example/");
        assert!(tabs.sleep_candidates(189, 90).is_empty());
        assert_eq!(tabs.sleep_candidates(190, 90), vec![bg]);
    }

    #[test]
    fn pinned_audible_and_loading_tabs_are_exempt() {
        let (mut tabs, all) = sleepy_tabs();
        assert_eq!(tabs.toggle_pinned(all[0]), Some(true));
        tabs.on_audible_changed(all[1], true);
        // Both inactive tabs exempt, however long.
        assert!(tabs.sleep_candidates(100_000, 90).is_empty());
        assert!(!tabs.sleep_tab(all[0]), "pinned refuses direct sleep");
        assert!(!tabs.sleep_tab(all[1]), "audible refuses direct sleep");
        // Manual sleep respects the same exemptions.
        assert!(tabs.sleep_inactive(100_000).is_empty());
        // Unpin + silence: both become candidates again.
        assert_eq!(tabs.toggle_pinned(all[0]), Some(false));
        tabs.on_audible_changed(all[1], false);
        assert_eq!(tabs.sleep_candidates(100_000, 90), vec![all[0], all[1]]);
        // A loading tab is not slept mid-load.
        tabs.on_loading_changed(all[0], true, false, false);
        assert_eq!(tabs.sleep_candidates(100_000, 90), vec![all[1]]);
        assert!(!tabs.sleep_tab(all[0]));
    }

    #[test]
    fn manual_sleep_sleeps_all_inactive_now() {
        let (mut tabs, all) = sleepy_tabs();
        // No waiting for the timeout.
        assert_eq!(tabs.sleep_inactive(21), vec![all[0], all[1]]);
        assert_eq!(tabs.asleep_count(), 2);
        assert!(!tabs.active().asleep);
        // Nothing left to sleep.
        assert!(tabs.sleep_inactive(22).is_empty());
    }

    #[test]
    fn sleeping_keeps_url_and_title_and_ignores_late_callbacks() {
        let (mut tabs, all) = sleepy_tabs();
        tabs.on_title_changed(all[0], "One".to_owned());
        tabs.on_address_changed(all[0], "https://one.example/landed".to_owned());
        assert!(tabs.sleep_tab(all[0]));
        // Late callbacks from the closing browser are dropped.
        tabs.on_title_changed(all[0], "Ghost".to_owned());
        tabs.on_address_changed(all[0], "https://ghost.example/".to_owned());
        tabs.on_loading_changed(all[0], true, true, true);
        let tab = tabs.get(all[0]).unwrap();
        assert_eq!(tab.title, "One");
        assert_eq!(tab.url, "https://one.example/landed");
        assert!(!tab.loading);
        assert_eq!(tab.display_title(), "One");
    }

    #[test]
    fn wake_restores_tab_and_restarts_inactivity() {
        let (mut tabs, all) = sleepy_tabs();
        assert!(tabs.sleep_tab(all[0]));
        assert!(!tabs.wake(all[1], 500), "awake tab does not wake");
        assert!(!tabs.wake(TabId(999), 500));
        assert!(tabs.wake(all[0], 500));
        let tab = tabs.get(all[0]).unwrap();
        assert!(!tab.asleep);
        assert_eq!(tab.url, "https://one.example/");
        // Woken at t=500: not due again until t=590 (timeout 90),
        // while tab2 (inactive since t=20) is long due.
        let due = tabs.sleep_candidates(589, 90);
        assert!(!due.contains(&all[0]));
        assert!(due.contains(&all[1]));
        assert!(tabs.sleep_candidates(590, 90).contains(&all[0]));
    }

    #[test]
    fn pinning_a_sleeping_tab_wakes_it() {
        let (mut tabs, all) = sleepy_tabs();
        assert!(tabs.sleep_tab(all[0]));
        assert_eq!(tabs.toggle_pinned(all[0]), Some(true));
        let tab = tabs.get(all[0]).unwrap();
        assert!(tab.pinned && !tab.asleep);
        assert_eq!(tabs.toggle_pinned(TabId(999)), None);
    }

    #[test]
    fn closing_active_tab_onto_asleep_neighbour_keeps_it_asleep_until_wake() {
        let (mut tabs, all) = sleepy_tabs();
        assert!(tabs.sleep_tab(all[1]));
        // Close active tab3: tab2 (asleep) becomes active. The
        // model leaves it asleep; the shell wakes on activation.
        tabs.close(2, "about:blank").unwrap();
        assert_eq!(tabs.active().id, all[1]);
        assert!(tabs.active().asleep);
        assert!(tabs.wake(all[1], 100));
        assert!(!tabs.active().asleep);
        // Closing an asleep tab outright is ordinary.
        assert!(tabs.sleep_tab(all[0]));
        tabs.close_by_id(all[0], "about:blank").unwrap();
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs.asleep_count(), 0);
    }
    #[test]
    fn internal_pages_parse_and_title() {
        assert_eq!(
            InternalPage::from_url("about:settings"),
            Some(InternalPage::Settings)
        );
        assert_eq!(
            InternalPage::from_url("ABOUT:History"),
            Some(InternalPage::History)
        );
        assert_eq!(
            InternalPage::from_url("feathertab://bookmarks/"),
            Some(InternalPage::Bookmarks)
        );
        assert_eq!(InternalPage::from_url("about:blank"), None);
        assert_eq!(InternalPage::from_url("https://example.com/"), None);
        for page in [
            InternalPage::NewTab,
            InternalPage::Settings,
            InternalPage::History,
            InternalPage::Bookmarks,
            InternalPage::Diagnostics,
        ] {
            assert_eq!(InternalPage::from_url(page.url()), Some(page));
            let tabs = Tabs::new(page.url());
            assert!(tabs.active().is_internal_page());
            assert_eq!(tabs.active().display_title(), page.title());
        }
    }

    #[test]
    fn duplicate_and_close_others() {
        let mut tabs = three_tabs();
        let all = ids(&tabs);
        tabs.activate(0);
        let copy = tabs.duplicate(all[0]).unwrap();
        assert_ne!(copy, all[0]);
        assert_eq!(tabs.len(), 4);
        assert_eq!(tabs.active().id, copy, "the copy becomes active");
        assert_eq!(tabs.active().url, "https://one.example/");
        assert_eq!(tabs.index_of(copy), Some(1), "inserted after the original");
        assert!(tabs.duplicate(TabId(999)).is_none());

        let closed = tabs.close_others(all[2]);
        assert_eq!(closed.len(), 3);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs.active().id, all[2]);
        assert!(tabs.close_others(TabId(999)).is_empty());
        assert_eq!(tabs.len(), 1, "unknown keep id closes nothing");
    }

    #[test]
    fn sleep_policy_switches_and_exemptions() {
        let mut tabs = three_tabs();
        let all = ids(&tabs);
        tabs.activate(2);
        tabs.toggle_pinned(all[0]);
        tabs.on_audible_changed(all[1], true);

        // Defaults: pinned and audible are exempt, automatic on.
        let policy = SleepPolicy::new(90);
        assert!(tabs
            .sleep_candidates_with_policy(100_000, policy)
            .is_empty());
        assert!(!tabs.can_sleep(all[0], policy));
        assert!(!tabs.can_sleep(all[1], policy));
        assert!(!tabs.can_sleep(all[2], policy), "active never sleeps");
        assert!(
            tabs.can_sleep_manually(all[2], policy),
            "but sleep-now can switch away first"
        );
        let single = Tabs::new("https://example.com/");
        assert!(!single.can_sleep_manually(single.active().id, policy));

        // Exemptions off: both may sleep, manually and
        // automatically.
        let open_policy = SleepPolicy {
            never_sleep_pinned: false,
            never_sleep_audio: false,
            ..policy
        };
        assert!(tabs.can_sleep(all[0], open_policy));
        assert_eq!(
            tabs.sleep_candidates_with_policy(100_000, open_policy),
            vec![all[0], all[1]]
        );

        // Automatic switch off: no candidates, manual still works.
        let manual_only = SleepPolicy {
            enabled: false,
            ..open_policy
        };
        assert!(tabs
            .sleep_candidates_with_policy(100_000, manual_only)
            .is_empty());
        assert_eq!(
            tabs.sleep_inactive_with_policy(100_001, manual_only),
            vec![all[0], all[1]]
        );
        assert_eq!(tabs.asleep_count(), 2);
    }

    #[test]
    fn internal_pages_never_sleep() {
        let mut tabs = Tabs::new(SETTINGS_URL);
        tabs.open("https://example.com/");
        let settings = tabs.iter().next().unwrap().id;
        assert!(!tabs.can_sleep(settings, SleepPolicy::new(0)));
        assert!(tabs.sleep_inactive(100_000).is_empty());
    }
}
