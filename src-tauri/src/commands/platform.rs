use crate::error::IpcResult;
use serde::Serialize;
use ts_rs::TS;

#[derive(Debug, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PlatformSupport {
    pub os: String,
    pub patcher_available: bool,
    pub hotkeys_available: bool,
}

/// Get platform-specific feature flags.
#[tauri::command]
pub fn get_platform_support() -> IpcResult<PlatformSupport> {
    IpcResult::ok(PlatformSupport {
        os: std::env::consts::OS.to_string(),
        patcher_available: patcher_available(),
        hotkeys_available: cfg!(target_os = "windows"),
    })
}

/// Whether this process has a patcher backend at all. Apple Silicon only on
/// macOS - the helper's native engine is ARM64-specific (see
/// `macos-patcher/native`), so an Intel Mac reports unavailable exactly like
/// Linux does, rather than reaching `start_patcher` and failing there.
fn patcher_available() -> bool {
    cfg!(target_os = "windows")
        || (cfg!(target_os = "macos") && std::env::consts::ARCH == "aarch64")
}
