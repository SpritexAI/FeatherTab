//! FeatherTab core logic.
//!
//! State, decisions and local persistence only: no UI, no CEF.
//! Everything here must be testable with plain
//! `cargo test -p ft-core`. This carries the multi-tab state
//! model (open / close / switch invariants), tab-sleep
//! decisions, process-tree memory measurement, address-bar
//! input resolution and search, New Tab page selection logic,
//! the SQLite profile store (history, bookmarks, settings),
//! and the native-screen logic (history grouping, bookmark
//! folders, permission prompt wording), and download
//! filename/progress decisions.

mod address;
mod downloads;
mod memory;
mod new_tab;
mod pages;
mod storage;
mod tab;

pub use address::{resolve_address_input, resolve_input, AddressAction, SearchEngine};
pub use downloads::{
    collision_free_name, default_download_dir, download_status_label, filter_downloads,
    format_download_bytes, parse_user_dirs_download, progress_percent, sanitize_filename,
    DownloadRecord, DownloadStatus,
};
pub use memory::{format_memory, process_tree_rss_bytes};
pub use new_tab::{
    display_host, format_relative_time, greeting_line, select_recent, select_shortcuts, Shortcut,
};
pub use pages::{
    bookmark_folders, filter_bookmarks, filter_history, format_clock, group_history, origin_host,
    permission_prompt_text, HistoryGroup, PermissionKind,
};
pub use storage::{
    default_db_path, is_recordable_url, keys as setting_keys, Bookmark, HistoryEntry, Settings,
    Store, StoreError, Suggestion, SuggestionSource,
};
pub use tab::{
    CloseOutcome, InternalPage, SleepPolicy, Tab, TabId, Tabs, BOOKMARKS_URL, DOWNLOADS_URL,
    HISTORY_URL, NEW_TAB_URL, SETTINGS_URL,
};
