//! `rust-dock`: a native Windows 11 glass dock that coexists with `nusa.exe`.
//!
//! The library exposes every module so that pure logic can be unit-tested
//! without starting the GUI. See `ARCHITECTURE.md` for the invariants.

pub mod config;
pub mod core;
pub mod dock_store;
pub mod platform;
pub mod ui;
