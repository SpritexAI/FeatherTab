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
        }
    }

    /// What the tab strip shows: the page title, falling back to the
    /// host, then to a neutral label. Never an empty tab.
    pub fn display_title(&self) -> &str {
        // CEF reports the literal "about:blank" as a fresh tab's
        // title; that is not a title worth showing.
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
}

impl Tabs {
    /// Start a session with one tab open at `url`.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            tabs: vec![Tab::new(TabId(1), url)],
            active: 0,
            next_id: 2,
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
        let id = self.fresh_id();
        self.tabs.push(Tab::new(id, url));
        self.active = self.tabs.len() - 1;
        id
    }

    /// Open a new tab at `url` without switching to it (a
    /// background popup / Ctrl+click). Returns its id.
    pub fn open_background(&mut self, url: impl Into<String>) -> TabId {
        let id = self.fresh_id();
        self.tabs.push(Tab::new(id, url));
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
            self.active = 0;
            return Some(CloseOutcome {
                closed_id,
                replacement_id: Some(replacement_id),
            });
        }
        let closed = self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        } else if index == self.active && self.active >= self.tabs.len() {
            // Closed the active last tab: fall back to the left.
            self.active = self.tabs.len() - 1;
        }
        // index == active (not last): the right neighbour slides
        // into `active`. index > active: nothing moves.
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
            self.active = index;
        }
    }

    /// Make the tab with `id` active. Returns false if there is
    /// no such tab (already closed).
    pub fn activate_by_id(&mut self, id: TabId) -> bool {
        match self.index_of(id) {
            Some(index) => {
                self.active = index;
                true
            }
            None => false,
        }
    }

    /// Ctrl+Tab: activate the next tab, wrapping at the end.
    pub fn cycle_next(&mut self) {
        self.active = (self.active + 1) % self.tabs.len();
    }

    /// Ctrl+Shift+Tab: activate the previous tab, wrapping.
    pub fn cycle_prev(&mut self) {
        self.active = (self.active + self.tabs.len() - 1) % self.tabs.len();
    }

    // -- Engine callbacks, addressed by tab id. A callback for a
    // tab that has since closed is dropped, never applied to
    // whichever tab happens to be active.

    fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn on_title_changed(&mut self, id: TabId, title: String) {
        if let Some(tab) = self.tab_mut(id) {
            tab.title = title;
        }
    }

    pub fn on_address_changed(&mut self, id: TabId, url: String) {
        if let Some(tab) = self.tab_mut(id) {
            tab.url = url;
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
}
