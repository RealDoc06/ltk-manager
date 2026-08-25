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
//!
//! [`types`] (plain data, no `std::os::unix`) compiles on every platform so
//! [`super::thread::SessionParams`] can hold an `Option<MacosSessionParams>`
//! unconditionally. [`helper`] (the actual socket/process handling) is
//! unix-only, which still covers the Linux CI runner for `cargo test`.

mod league_install;
mod types;

#[cfg(unix)]
mod helper;

pub use league_install::{MacosLeagueInstall, resolve as resolve_league_install};
pub use types::{HelperError, MacosPreflight, MacosSessionParams};

#[cfg(unix)]
pub use helper::{HELPER_EXE_NAME, run_injection_session, run_preflight};
