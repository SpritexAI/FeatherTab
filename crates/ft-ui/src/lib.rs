//! FeatherTab chrome: the egui tab strip, address bar and
//! navigation controls, the native New Tab page, the native
//! Settings/History/Bookmarks/Downloads screens, the find bar and
//! permission prompt, plus the dark/light theme they are
//! drawn from.
//!
//! The chrome is a pure view over `ft-core` state: it renders
//! [`ft_core::Tabs`] and reports [`ChromeAction`]s; the shell owns
//! the engine and decides what the actions do.

mod chrome;
mod new_tab;
mod screens;
pub mod theme;

pub use chrome::{Chrome, ChromeAction, ChromeData};
pub use new_tab::{NewTab, NewTabAction, NewTabData};
pub use screens::{
    show_permission_prompt, BookmarksAction, BookmarksData, BookmarksPage, DownloadsAction,
    DownloadsData, DownloadsPage, FindAction, FindBar, HistoryAction, HistoryData, HistoryPage,
    PermissionAction, SettingsAction, SettingsData, SettingsPage,
};
