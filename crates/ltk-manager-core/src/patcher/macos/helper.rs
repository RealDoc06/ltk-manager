//! Client for `ltk-macos-patcher`, the Apple-Silicon injection helper.
//!
//! League on macOS has no DLL loader and no UAC: the helper is a separate,
//! administrator-elevated process (launched via `osascript`, or run directly
//! when we are already root) that fopen-hook-interposes the game and reports
//! back over a token-authenticated Unix domain socket, one JSON object per
//! line in each direction. This mirrors the shape of `super::super::host`
//! (a persistent child process driven by a line protocol) without sharing
//! its code, since the two protocols and elevation models are unrelated.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::ops::{Deref, DerefMut};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use uuid::Uuid;

use crate::diagnostics::incident::OverlayOutcome;
use crate::patcher::events::PatcherEvents;

/// Bundled helper executable name (see `resolve_helper_path` in the Tauri
/// shell for where this is looked up on disk).
pub const HELPER_EXE_NAME: &str = "ltk-macos-patcher";

const PROTOCOL_VERSION: u32 = 1;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(90);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const IO_POLL_INTERVAL: Duration = Duration::from_millis(250);
const MACOS_UNIX_SOCKET_PATH_MAX: usize = 103;
const MAX_HELPER_EVENT_BYTES: usize = 64 * 1024;

/// What one session needs to drive the helper.
pub struct MacosSessionParams {
    /// Path to the bundled `ltk-macos-patcher` binary.
    pub helper_exe: PathBuf,
    /// The overlay directory built for this session (the fopen hook serves
    /// game-relative reads from here first).
    pub overlay_root: PathBuf,
    /// Directory the hook is allowed to serve files from; must contain
    /// `overlay_root`. Rejecting reads outside it is the helper's own
    /// defense against a compromised overlay path.
    pub allowed_root: PathBuf,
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HelperEvent {
    version: u32,
    event: String,
    code: Option<String>,
    detail: Option<String>,
    signature: Option<String>,
    architecture: Option<String>,
    pid: Option<u32>,
    helper_version: Option<String>,
    token: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartRequest<'a> {
    version: u32,
    command: &'static str,
    token: &'a str,
    overlay: &'a Path,
    allowed_root: &'a Path,
    game_bundle: &'a Path,
    game_executable: &'a Path,
    client_uid: u32,
}

#[derive(Serialize)]
struct StopRequest {
    version: u32,
    command: &'static str,
}

/// Run one macOS injection session, blocking until the game exits or
/// `stop_flag` is set. Unlike the Windows host, the helper process is not
/// persistent across sessions - each call spawns and elevates a fresh one,
/// since `task_for_pid`-equivalent access cannot be reused without the same
/// approval prompt anyway.
pub fn run_injection_session(
    params: &MacosSessionParams,
    stop: &AtomicBool,
    events: &dyn PatcherEvents,
) -> Result<(), HelperError> {
    let uid = unsafe { libc::getuid() };
    let session_dir = helper_session_dir(uid);
    fs::create_dir(&session_dir).map_err(|error| HelperError::Failed {
        code: "HELPER_SESSION_FAILED".into(),
        detail: format!("Failed to create helper session directory: {error}"),
    })?;
    fs::set_permissions(&session_dir, fs::Permissions::from_mode(0o700)).map_err(|error| {
        HelperError::Failed {
            code: "HELPER_SESSION_FAILED".into(),
            detail: format!("Failed to secure helper session directory: {error}"),
        }
    })?;
    let _cleanup = SessionCleanup(session_dir.clone());

    let socket_path = helper_socket_path(&session_dir)?;
    let listener = UnixListener::bind(&socket_path).map_err(|error| HelperError::Failed {
        code: "HELPER_SESSION_FAILED".into(),
        detail: format!("Failed to create helper control socket: {error}"),
    })?;
    fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)).map_err(|error| {
        HelperError::Failed {
            code: "HELPER_SESSION_FAILED".into(),
            detail: format!("Failed to secure helper control socket: {error}"),
        }
    })?;
    listener
        .set_nonblocking(true)
        .map_err(|error| HelperError::Failed {
            code: "HELPER_SESSION_FAILED".into(),
            detail: format!("Failed to configure helper control socket: {error}"),
        })?;

    let token = Uuid::new_v4().to_string();
    let mut child = ChildGuard::new(launch_elevated_helper(
        &params.helper_exe,
        &socket_path,
        &token,
    )?);
    let stream = accept_helper(&listener, &mut child, stop)?;
    stream
        .set_read_timeout(Some(IO_POLL_INTERVAL))
        .map_err(|error| HelperError::Failed {
            code: "HELPER_SESSION_FAILED".into(),
            detail: format!("Failed to configure helper socket timeout: {error}"),
        })?;
    let mut writer = stream.try_clone().map_err(|error| HelperError::Failed {
        code: "HELPER_SESSION_FAILED".into(),
        detail: format!("Failed to clone helper socket: {error}"),
    })?;
    let mut reader = HelperEventReader::new(stream);

    let hello = read_helper_hello(&mut reader, &mut child, stop)?;
    if hello.version != PROTOCOL_VERSION
        || hello.event != "hello"
        || hello.token.as_deref() != Some(token.as_str())
        || hello.architecture.as_deref() != Some("aarch64")
    {
        return Err(HelperError::Failed {
            code: "HELPER_VERSION_MISMATCH".into(),
            detail: "The bundled helper failed protocol, token, or architecture validation"
                .into(),
        });
    }
    tracing::info!(
        helper_version = hello.helper_version.as_deref().unwrap_or("unknown"),
        "macOS patcher helper attached"
    );

    write_request(
        &mut writer,
        &StartRequest {
            version: PROTOCOL_VERSION,
            command: "start",
            token: &token,
            overlay: &params.overlay_root,
            allowed_root: &params.allowed_root,
            game_bundle: &params.game_bundle,
            game_executable: &params.game_executable,
            client_uid: uid,
        },
    )?;

    let mut attached = false;
    let mut stop_sent = false;
    let mut stop_deadline = None;
    loop {
        if stop.load(Ordering::SeqCst) && !stop_sent {
            write_request(
                &mut writer,
                &StopRequest {
                    version: PROTOCOL_VERSION,
                    command: "stop",
                },
            )?;
            stop_sent = true;
            stop_deadline = Some(Instant::now() + STOP_TIMEOUT);
        }
        if stop_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            tracing::warn!("Elevated macOS helper did not acknowledge stop before timeout");
            return Err(HelperError::Stopped);
        }

        match reader.read_event() {
            Ok(Some(event)) => {
                if event.version != PROTOCOL_VERSION {
                    return Err(HelperError::Failed {
                        code: "HELPER_PROTOCOL_ERROR".into(),
                        detail: format!("Unsupported helper protocol version {}", event.version),
                    });
                }
                match event.event.as_str() {
                    "error" => {
                        return Err(HelperError::Failed {
                            code: event.code.unwrap_or_else(|| "PATCHER_HELPER_FAILED".into()),
                            detail: event
                                .detail
                                .unwrap_or_else(|| "The macOS helper reported an error".into()),
                        });
                    }
                    "gameFound" | "patched" => {
                        if !attached {
                            attached = true;
                            events.game_attached(event.pid.map(u64::from));
                        }
                        if event.event == "patched" {
                            events.game_overlay(OverlayOutcome::Live);
                        }
                    }
                    "stopped" => {
                        child.wait_bounded();
                        events.game_exited();
                        return if stop_sent { Err(HelperError::Stopped) } else { Ok(()) };
                    }
                    // "ready" (helper initialized) and "waitingForGame" (polling
                    // for the process) have no `PatcherEvents` equivalent yet -
                    // they carry no state a caller needs to act on.
                    _ => {}
                }
            }
            Ok(None) => {
                if reader.is_eof() {
                    return Err(HelperError::Failed {
                        code: "HELPER_DISCONNECTED".into(),
                        detail: "The elevated helper disconnected before reporting completion"
                            .into(),
                    });
                }
                if let Ok(Some(status)) = child.try_wait() {
                    return Err(HelperError::Failed {
                        code: "HELPER_EXITED".into(),
                        detail: format!(
                            "The elevated helper exited unexpectedly with status {status}"
                        ),
                    });
                }
            }
            Err(error) => return Err(error),
        }
    }
}

/// Ask the helper whether it can patch this game build, without starting a
/// session. Used by the UI to explain *why* the patcher is unavailable
/// instead of only that it is.
pub fn run_preflight(helper_exe: &Path, game_executable: &Path) -> Result<MacosPreflight, HelperError> {
    let output = Command::new(helper_exe)
        .arg("--preflight")
        .arg(game_executable)
        .output()
        .map_err(|error| HelperError::Failed {
            code: "HELPER_LAUNCH_FAILED".into(),
            detail: format!("Failed to run macOS helper preflight: {error}"),
        })?;
    let line = String::from_utf8_lossy(&output.stdout);
    let event: HelperEvent = serde_json::from_str(line.trim()).map_err(|error| HelperError::Failed {
        code: "HELPER_PROTOCOL_ERROR".into(),
        detail: format!("Invalid macOS helper preflight response: {error}"),
    })?;
    Ok(MacosPreflight {
        compatible: output.status.success() && event.event == "compatible",
        architecture: event
            .architecture
            .unwrap_or_else(|| std::env::consts::ARCH.into()),
        signature: event.signature,
        reason: event.detail,
    })
}

fn helper_session_dir(uid: u32) -> PathBuf {
    PathBuf::from("/tmp").join(format!("ltk-{uid}-{}", Uuid::new_v4().simple()))
}

fn helper_socket_path(session_dir: &Path) -> Result<PathBuf, HelperError> {
    let socket_path = session_dir.join("c");
    let path_len = socket_path.as_os_str().as_bytes().len();
    if path_len > MACOS_UNIX_SOCKET_PATH_MAX {
        return Err(HelperError::Failed {
            code: "HELPER_SESSION_FAILED".into(),
            detail: format!(
                "Helper control socket path is {path_len} bytes; macOS allows at most {MACOS_UNIX_SOCKET_PATH_MAX}"
            ),
        });
    }
    Ok(socket_path)
}

fn launch_elevated_helper(helper: &Path, socket: &Path, token: &str) -> Result<Child, HelperError> {
    if unsafe { libc::geteuid() } == 0
        || std::env::var_os("LTK_MACOS_PATCHER_NO_ELEVATION").is_some()
    {
        return Command::new(helper)
            .args(["--socket"])
            .arg(socket)
            .args(["--token", token])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| HelperError::Failed {
                code: "HELPER_LAUNCH_FAILED".into(),
                detail: format!("Failed to launch macOS helper: {error}"),
            });
    }

    let command = format!(
        "{} --socket {} --token {}",
        shell_quote(helper.as_os_str().to_string_lossy().as_ref()),
        shell_quote(socket.as_os_str().to_string_lossy().as_ref()),
        shell_quote(token)
    );
    let apple_script = format!(
        "do shell script \"{}\" with administrator privileges",
        command.replace('\\', "\\\\").replace('"', "\\\"")
    );
    Command::new("/usr/bin/osascript")
        .args(["-e", &apple_script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| HelperError::Failed {
            code: "HELPER_LAUNCH_FAILED".into(),
            detail: format!("Failed to request macOS administrator approval: {error}"),
        })
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn accept_helper(
    listener: &UnixListener,
    child: &mut Child,
    stop: &AtomicBool,
) -> Result<UnixStream, HelperError> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        if stop.load(Ordering::SeqCst) {
            let _ = child.kill();
            return Err(HelperError::Stopped);
        }
        match listener.accept() {
            Ok((stream, _)) => return Ok(stream),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(error) => {
                return Err(HelperError::Failed {
                    code: "HELPER_SESSION_FAILED".into(),
                    detail: format!("Failed to accept helper connection: {error}"),
                });
            }
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(HelperError::Failed {
                code: "HELPER_AUTHORIZATION_DENIED".into(),
                detail: format!(
                    "The helper did not start. Administrator approval may have been cancelled ({status})."
                ),
            });
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            return Err(HelperError::Failed {
                code: "HELPER_START_TIMEOUT".into(),
                detail: "Timed out waiting for the elevated macOS helper".into(),
            });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn read_helper_hello(
    reader: &mut HelperEventReader,
    child: &mut Child,
    stop: &AtomicBool,
) -> Result<HelperEvent, HelperError> {
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    loop {
        if stop.load(Ordering::SeqCst) {
            let _ = child.kill();
            return Err(HelperError::Stopped);
        }
        if let Some(event) = reader.read_event()? {
            return Ok(event);
        }
        if reader.is_eof() {
            return Err(HelperError::Failed {
                code: "HELPER_PROTOCOL_ERROR".into(),
                detail: "Helper disconnected before authentication".into(),
            });
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(HelperError::Failed {
                code: "HELPER_EXITED".into(),
                detail: format!("The elevated helper exited before authentication ({status})"),
            });
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            return Err(HelperError::Failed {
                code: "HELPER_START_TIMEOUT".into(),
                detail: "Timed out waiting for the helper authentication frame".into(),
            });
        }
    }
}

struct HelperEventReader {
    stream: UnixStream,
    buffer: Vec<u8>,
    eof: bool,
}

impl HelperEventReader {
    fn new(stream: UnixStream) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
            eof: false,
        }
    }

    fn is_eof(&self) -> bool {
        self.eof
    }

    fn read_event(&mut self) -> Result<Option<HelperEvent>, HelperError> {
        loop {
            if let Some(newline) = self.buffer.iter().position(|byte| *byte == b'\n') {
                let mut frame = self.buffer.drain(..=newline).collect::<Vec<_>>();
                frame.pop();
                if frame.last() == Some(&b'\r') {
                    frame.pop();
                }
                if frame.is_empty() {
                    continue;
                }
                return serde_json::from_slice(&frame).map(Some).map_err(|error| {
                    HelperError::Failed {
                        code: "HELPER_PROTOCOL_ERROR".into(),
                        detail: format!("Malformed helper event: {error}"),
                    }
                });
            }

            if self.buffer.len() > MAX_HELPER_EVENT_BYTES {
                return Err(HelperError::Failed {
                    code: "HELPER_PROTOCOL_ERROR".into(),
                    detail: "Helper response exceeded 64 KiB".into(),
                });
            }
            if self.eof {
                if self.buffer.is_empty() {
                    return Ok(None);
                }
                return Err(HelperError::Failed {
                    code: "HELPER_PROTOCOL_ERROR".into(),
                    detail: "Helper disconnected with an incomplete event".into(),
                });
            }

            let mut chunk = [0_u8; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) => self.eof = true,
                Ok(count) => {
                    self.buffer.extend_from_slice(&chunk[..count]);
                    if self.buffer.len() > MAX_HELPER_EVENT_BYTES {
                        return Err(HelperError::Failed {
                            code: "HELPER_PROTOCOL_ERROR".into(),
                            detail: "Helper response exceeded 64 KiB".into(),
                        });
                    }
                }
                Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    return Ok(None);
                }
                Err(error) => {
                    return Err(HelperError::Failed {
                        code: "HELPER_PROTOCOL_ERROR".into(),
                        detail: format!("Failed to read helper event: {error}"),
                    });
                }
            }
        }
    }
}

fn write_request(writer: &mut UnixStream, request: &impl Serialize) -> Result<(), HelperError> {
    serde_json::to_writer(&mut *writer, request).map_err(|error| HelperError::Failed {
        code: "HELPER_PROTOCOL_ERROR".into(),
        detail: format!("Failed to encode helper request: {error}"),
    })?;
    writer
        .write_all(b"\n")
        .and_then(|_| writer.flush())
        .map_err(|error| HelperError::Failed {
            code: "HELPER_PROTOCOL_ERROR".into(),
            detail: format!("Failed to send helper request: {error}"),
        })
}

fn wait_for_child(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

struct ChildGuard {
    child: Child,
    reaped: bool,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self {
            child,
            reaped: false,
        }
    }

    fn wait_bounded(&mut self) {
        wait_for_child(&mut self.child);
        self.reaped = true;
    }
}

impl Deref for ChildGuard {
    type Target = Child;

    fn deref(&self) -> &Self::Target {
        &self.child
    }
}

impl DerefMut for ChildGuard {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.child
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

struct SessionCleanup(PathBuf);

impl Drop for SessionCleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_quoting_handles_apostrophes() {
        assert_eq!(shell_quote("/tmp/a'b"), "'/tmp/a'\\''b'");
    }

    #[test]
    fn helper_control_socket_uses_a_short_bindable_path() {
        let session_dir = helper_session_dir(501);
        let socket_path = helper_socket_path(&session_dir).unwrap();
        assert!(socket_path.as_os_str().as_bytes().len() <= MACOS_UNIX_SOCKET_PATH_MAX);

        fs::create_dir(&session_dir).unwrap();
        let _cleanup = SessionCleanup(session_dir);
        UnixListener::bind(socket_path).unwrap();
    }

    #[test]
    fn helper_control_socket_rejects_overlong_paths_before_bind() {
        let session_dir = PathBuf::from("/tmp").join("x".repeat(MACOS_UNIX_SOCKET_PATH_MAX));
        assert!(matches!(
            helper_socket_path(&session_dir),
            Err(HelperError::Failed { code, .. }) if code == "HELPER_SESSION_FAILED"
        ));
    }

    #[test]
    fn helper_event_reader_preserves_partial_frames_across_timeouts() {
        let (reader_stream, mut writer) = UnixStream::pair().unwrap();
        reader_stream
            .set_read_timeout(Some(Duration::from_millis(10)))
            .unwrap();
        let mut reader = HelperEventReader::new(reader_stream);

        writer.write_all(br#"{"version":1,"event":"wait"#).unwrap();
        assert!(reader.read_event().unwrap().is_none());

        writer.write_all(b"ingForGame\"}\n").unwrap();
        let event = reader.read_event().unwrap().unwrap();
        assert_eq!(event.event, "waitingForGame");
    }

    #[test]
    fn helper_event_reader_returns_buffered_frames_one_at_a_time() {
        let (reader_stream, mut writer) = UnixStream::pair().unwrap();
        let mut reader = HelperEventReader::new(reader_stream);
        writer
            .write_all(
                b"{\"version\":1,\"event\":\"ready\"}\n{\"version\":1,\"event\":\"patched\",\"pid\":42}\n",
            )
            .unwrap();

        let ready = reader.read_event().unwrap().unwrap();
        let patched = reader.read_event().unwrap().unwrap();
        assert_eq!(ready.event, "ready");
        assert_eq!(patched.event, "patched");
        assert_eq!(patched.pid, Some(42));
    }
}
