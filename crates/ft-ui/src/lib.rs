//! FeatherTab chrome: the egui tab strip, address bar and
//! navigation controls, plus the theme they are drawn from.
//!
//! The chrome is a pure view over `ft-core` state: it renders a
//! [`ft_core::Tab`] and reports [`ChromeAction`]s; the shell owns
//! the engine and decides what the actions do.

mod chrome;
pub mod theme;

pub use chrome::{Chrome, ChromeAction};
