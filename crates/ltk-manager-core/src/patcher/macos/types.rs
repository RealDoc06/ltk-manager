//! Plain data shared with callers on every platform.
//!
//! Kept free of `std::os::unix` so [`super::super::thread::SessionParams`]
//! can hold an `Option<MacosSessionParams>` unconditionally - a Windows or
//! Linux build never constructs `Some`, but it still needs the type to exist
//! to compile the struct. The actual unix-socket implementation that
//! consumes these lives in [`super::helper`], compiled on unix targets only.

use std::path::PathBuf;

/// What one session needs to drive the helper, resolved once up front.
///
/// Deliberately excludes the overlay path: unlike this static, pre-session
/// info, the overlay root is only known after `PatcherThread::build_overlay`
/// runs on the background thread, so `run_injection_session` takes it as a
/// separate argument at the point it becomes available - mirroring how the
/// Windows path only learns its `HostConfig.prefix` there too.
pub struct MacosSessionParams {
    /// Path to the bundled `ltk-macos-patcher` binary.
    pub helper_exe: PathBuf,
    /// The League `.app` bundle root.
    pub game_bundle: PathBuf,
    /// Full path to the League game executable inside the bundle.
    pub game_executable: PathBuf,
}

/// What `run_preflight` found about the target game build.
pub struct MacosPreflight {
    pub compatible: bool,
    pub architecture: String,
    pub signature: Option<String>,
    pub reason: Option<String>,
}

/// A session-ending failure. Distinct from `PatcherEvents::error`, which is
/// for conditions the *game* reported - this is the helper process itself.
#[derive(Debug)]
pub enum HelperError {
    /// The caller's stop flag was set before the helper reported completion.
    Stopped,
    /// The helper failed to launch, misbehaved, or reported an error frame.
    Failed { code: String, detail: String },
}

impl std::fmt::Display for HelperError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HelperError::Stopped => write!(f, "stopped"),
            HelperError::Failed { code, detail } => write!(f, "[{code}] {detail}"),
        }
    }
}

impl std::error::Error for HelperError {}
