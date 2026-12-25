//! Keyriven shared core: local, offline capabilities behind a newline-delimited
//! JSON protocol. The desktop applications own windows, native discovery and
//! launch; this crate owns calculations, fuzzy ranking, local file search,
//! privacy-preserving usage/frecency, protocol handling, confirmed shell
//! commands and configured stdio MCP tools.
//!
//! The `ports` module exposes the portable launcher session and a small C ABI
//! used by the native macOS (Swift/AppKit) and Windows (C#/WPF) ports. The
//! Linux `keyriven-engine` binary keeps using the existing JSON Lines engine.

pub mod calculator;
pub mod commands;
pub mod config;
pub mod engine;
pub mod fuzzy;
pub mod history;
pub mod mcp;
pub mod monitor;
pub mod ports;
pub mod process;
pub mod protocol;
pub mod search;
pub mod util;
pub mod windows;
