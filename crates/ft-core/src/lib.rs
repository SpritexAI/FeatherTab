//! FeatherTab core logic.
//!
//! State, decisions and local persistence only: no UI, no CEF.
//! Everything here must be testable with plain
//! `cargo test -p ft-core`. This carries the multi-tab state
//! model (open / close / switch invariants), tab-sleep
//! decisions, process-tree memory measurement, address-bar
//! input resolution, and the SQLite profile store (history,
//! bookmarks, settings).

mod address;
mod memory;
mod storage;
mod tab;

pub use address::{resolve_address_input, AddressAction};
pub use memory::{format_memory, process_tree_rss_bytes};
pub use storage::{
    default_db_path, is_recordable_url, keys as setting_keys, Bookmark, HistoryEntry, Settings,
    Store, StoreError, Suggestion, SuggestionSource,
};
pub use tab::{CloseOutcome, Tab, TabId, Tabs};
