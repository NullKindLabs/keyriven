//! Keyriven desktop launcher library. `main.rs` is a thin shim over
//! [`ui::run`]; the pure modules (search, settings, engine protocol, AI)
//! are independently testable without a display.

pub mod ai;
pub mod autostart;
pub mod catalog;
pub mod clipboard;
pub mod commands;
pub mod engine;
pub mod first_run;
pub mod present;
pub mod search;
pub mod settings;
pub mod shortcut;
pub mod snippets;
pub mod theme;
pub mod ui;
pub mod usage;
pub mod window_mgmt;
