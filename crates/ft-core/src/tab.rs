//! Tab state model.
//!
//! The core shell runs a single tab, but the model is a list with an
//! active index from the start so multi-tab work does not reshape
//! the types the UI and engine already talk to.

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
            loading: false,
            can_go_back: false,
            can_go_forward: false,
        }
    }

    /// What the tab strip shows: the page title, falling back to the
    /// host, then to a neutral label. Never an empty tab.
    pub fn display_title(&self) -> &str {
        if !self.title.trim().is_empty() {
            return self.title.trim();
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

    /// Open a new tab at `url` and make it active. Returns its id.
    /// (The core shell does not expose this yet; the model supports
    /// it so the next step does not change shapes.)
    pub fn open(&mut self, url: impl Into<String>) -> TabId {
        let id = TabId(self.next_id);
        self.next_id += 1;
        self.tabs.push(Tab::new(id, url));
        self.active = self.tabs.len() - 1;
        id
    }

    /// Make the tab at `index` active. Out-of-range is ignored so a
    /// stale UI click can never panic the shell.
    pub fn activate(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    // -- Engine callbacks, applied to the active tab. In the core
    // shell there is exactly one browser, so "active" is the tab
    // the engine is talking about.

    pub fn on_title_changed(&mut self, title: String) {
        self.active_mut().title = title;
    }

    pub fn on_address_changed(&mut self, url: String) {
        self.active_mut().url = url;
    }

    pub fn on_loading_changed(&mut self, loading: bool, can_go_back: bool, can_go_forward: bool) {
        let tab = self.active_mut();
        tab.loading = loading;
        tab.can_go_back = can_go_back;
        tab.can_go_forward = can_go_forward;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(tabs.active().display_title(), "www.example.com");
        tabs.on_title_changed("  Example Domain  ".to_owned());
        assert_eq!(tabs.active().display_title(), "Example Domain");
        tabs.on_title_changed("   ".to_owned());
        assert_eq!(tabs.active().display_title(), "www.example.com");

        let blank = Tabs::new("about:blank");
        assert_eq!(blank.active().display_title(), "New Tab");
    }

    #[test]
    fn engine_callbacks_update_active_tab() {
        let mut tabs = Tabs::new("https://example.com/");
        tabs.on_address_changed("https://example.org/".to_owned());
        tabs.on_loading_changed(true, true, false);
        assert_eq!(tabs.active().url, "https://example.org/");
        assert!(tabs.active().loading);
        assert!(tabs.active().can_go_back);
        assert!(!tabs.active().can_go_forward);
        tabs.on_loading_changed(false, true, true);
        assert!(!tabs.active().loading);
        assert!(tabs.active().can_go_forward);
    }

    #[test]
    fn open_and_activate_keep_ids_unique() {
        let mut tabs = Tabs::new("https://example.com/");
        let first = tabs.active().id;
        let second = tabs.open("https://example.org/");
        assert_ne!(first, second);
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs.active().id, second);
        tabs.activate(0);
        assert_eq!(tabs.active().id, first);
        // Out-of-range activation is a no-op, not a panic.
        tabs.activate(99);
        assert_eq!(tabs.active().id, first);
    }
}
