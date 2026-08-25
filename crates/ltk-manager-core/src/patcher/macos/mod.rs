//! Apple Silicon injection session, run alongside the Windows host without
//! touching it.
//!
//! [`super::thread::PatcherThread`] calls into here instead of
//! [`super::session::run_injection_session`] when built for macOS. The two
//! paths share nothing below that one call site: this crate's `host`,
//! `injector`, and `elevation` modules are Windows' DLL/UAC model end to end,
//! and have no equivalent here. See [`helper`] for why.
//!
//! Scoped to Apple Silicon only - the helper's native engine is Mach-O/ARM64
//! specific (see `macos-patcher/native`), and Intel Macs are out of scope.

mod helper;

pub use helper::{HelperError, MacosPreflight, MacosSessionParams, run_injection_session, run_preflight};
