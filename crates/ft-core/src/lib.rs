//! FeatherTab core logic.
//!
//! Pure state and decisions only: no UI, no CEF, no I/O. Everything
//! here must be testable with plain `cargo test -p ft-core`.
//! Tab sleep, history, bookmarks and settings land here in later
//! steps; this carries the multi-tab state model (open / close /
//! switch invariants) and address-bar input resolution.

mod address;
mod tab;

pub use address::{resolve_address_input, AddressAction};
pub use tab::{CloseOutcome, Tab, TabId, Tabs};
