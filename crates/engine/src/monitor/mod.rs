//! Keyriven Monitor: optional, local-only remote host monitoring.
//!
//! The shared Rust core owns configuration validation, the read-only Linux
//! JSON metrics collector (also shipped as the `keyriven-monitor` helper
//! binary), snapshot validation and opt-in alert evaluation. The macOS client
//! only runs the local system `ssh` binary, parses validated snapshots and
//! renders the dashboard. Nothing in this module opens a network connection.

pub mod alerts;
pub mod collect;
pub mod config;
pub mod model;
pub mod parse;

pub use alerts::{evaluate_alerts, AlertEvaluation, AlertRequest};
pub use config::MonitorConfig;
pub use model::*;
pub use parse::parse_snapshot_payload;
