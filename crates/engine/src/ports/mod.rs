//! Portable launcher logic shared by the native macOS and Windows ports.
//!
//! Presentation, app/file discovery, icons, hotkeys and windowing stay native.
//! Query routing, calculator, fuzzy ranking, frecency storage and result shaping
//! live here so the Swift and C# clients never duplicate search logic.

pub mod actions;
pub mod ai;
pub mod clipboard;
pub mod ffi;
pub mod model;
pub mod personal;
pub mod session;
pub mod usage;
