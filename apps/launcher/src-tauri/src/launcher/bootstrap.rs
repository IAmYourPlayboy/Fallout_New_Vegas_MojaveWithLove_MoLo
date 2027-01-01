use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::config::atomic_write_string;

use crate::discovery::{Edition, GameInstallation};
use crate::error::MoLoError;
use crate::ipc::protocol::{CoreHelloPayload, LogEventPayload};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchMode {
    Direct,
    SteamAttach,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionHandshakeFile {
    pub session_id: String,
    pub pipe_name: String,
    pub edition: String,
    pub expected_exe_path: String,
    pub expires_at_unix_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BridgeConnectionState {
    Offline,
    Launching,
    Connected,
    Disconnected,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeSnapshot {
    #[serde(default)]
    pub state_rev: u64,
    pub state: BridgeConnectionState,
    pub pid: Option<u32>,
    pub message: Option<String>,
    pub hello: Option<CoreHelloPayload>,
    pub heartbeat_count: u64,
    pub last_uptime_ms: Option<u64>,
    pub logs: VecDeque<LogEventPayload>,
}

impl Default for BridgeSnapshot {
    fn default() -> Self {
        Self {
            state_rev: 0,
            state: BridgeConnectionState::Offline,
            pid: None,
            message: None,
            hello: None,
            heartbeat_count: 0,
            last_uptime_ms: None,
            logs: VecDeque::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapOutput {
    pub ok: bool,
    pub pid: Option<u32>,
    pub mode: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchResult {
    pub session_id: String,
    pub pid: u32,
    pub mode: LaunchMode,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PingResult {
    pub nonce: String,
    pub rtt_ms: u64,
    pub core_uptime_ms: u64,
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn select_launch_mode(inst: &GameInstallation) -> LaunchMode {
    let is_steam = matches!(inst.edition, Edition::SteamPCR | Edition::SteamWW);
    if is_steam && !inst.steam_appid_txt_present && !inst.is_laa_4gb {
        LaunchMode::SteamAttach
    } else {
        LaunchMode::Direct
    }
}

pub fn session_handshake_path(data_dir: &Path) -> PathBuf {
    data_dir.join("runtime").join("active-session.json")
}

pub fn write_session_handshake(
    data_dir: &Path,
    hs: &SessionHandshakeFile,
) -> Result<PathBuf, MoLoError> {
    let path = session_handshake_path(data_dir);
    let json = serde_json::to_string_pretty(hs)?;
    atomic_write_string(&path, &json)?;
    Ok(path)
}

pub fn remove_session_handshake(data_dir: &Path) {
    let _ = fs::remove_file(session_handshake_path(data_dir));
}

pub fn remove_session_handshake_for(data_dir: &Path, session_id: &str) {
    let path = session_handshake_path(data_dir);
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(parsed) = serde_json::from_str::<SessionHandshakeFile>(&raw) {
            if parsed.session_id == session_id {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

#[cfg(windows)]
pub async fn wait_for_process_exit(pid: u32) -> Option<u32> {
    tokio::task::spawn_blocking(move || {
        use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, WaitForSingleObject, INFINITE,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        };
        unsafe {
            let Ok(handle) = OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            ) else {
                return Some(0);
            };
            let wait_rc = WaitForSingleObject(handle, INFINITE);
            let mut exit_code = 0u32;
            let code =
                if wait_rc == WAIT_OBJECT_0 && GetExitCodeProcess(handle, &mut exit_code).is_ok() {
                    Some(exit_code)
                } else {
                    None
                };
            let _ = CloseHandle(handle);
            code
        }
    })
    .await
    .ok()
    .flatten()
}

#[cfg(not(windows))]
pub async fn wait_for_process_exit(_pid: u32) -> Option<u32> {
    std::future::pending().await
}

pub fn resolve_runtime_binaries(
    resource_dir: Option<&Path>,
) -> Result<(PathBuf, PathBuf), MoLoError> {
    let mut candidate_dirs = Vec::new();
    if let Some(res) = resource_dir {
        candidate_dirs.push(res.join("runtime"));
        candidate_dirs.push(res.join("resources").join("runtime"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidate_dirs.push(dir.join("runtime"));
            candidate_dirs.push(dir.join("resources").join("runtime"));
        }
    }
    // Dev monorepo fallback relative to cwd or CARGO_MANIFEST_DIR
    if let Ok(cwd) = std::env::current_dir() {
        candidate_dirs.push(cwd.join("core").join("build").join("Release"));
        candidate_dirs.push(
            cwd.join("..")
                .join("..")
                .join("core")
                .join("build")
                .join("Release"),
        );
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidate_dirs.push(manifest_dir.join("resources").join("runtime"));
    candidate_dirs.push(
        manifest_dir
            .join("..")
            .join("..")
            .join("..")
            .join("core")
            .join("build")
            .join("Release"),
    );

    for dir in candidate_dirs {
        let bootstrapper = dir.join("molo-bootstrap-x86.exe");
        let core_dll = dir.join("MoLo.Core.dll");
        if bootstrapper.is_file() && core_dll.is_file() {
            return Ok((bootstrapper, core_dll));
        }
    }

    Err(MoLoError::BootstrapFailed(
        "molo-bootstrap-x86.exe and MoLo.Core.dll not found. Build core/ first.".to_string(),
    ))
}

#[allow(clippy::too_many_arguments)]
pub async fn run_bootstrapper(
    bootstrapper: &Path,
    core_dll: &Path,
    inst: &GameInstallation,
    mode: LaunchMode,
    session_id: &str,
    pipe_name: &str,
    data_dir: &Path,
    config_path: Option<&Path>,
) -> Result<u32, MoLoError> {
    let mut cmd = Command::new(bootstrapper);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW prevents flashing a black console window when launching from the GUI
        cmd.creation_flags(0x0800_0000);
    }
    match mode {
        LaunchMode::Direct => {
            cmd.arg("--mode")
                .arg("direct")
                .arg("--exe")
                .arg(&inst.exe_path)
                .arg("--workdir")
                .arg(&inst.install_path)
                .arg("--dll")
                .arg(core_dll);
            if let Some(appid) = inst.steam_app_id {
                cmd.arg("--steam-appid").arg(appid.to_string());
            }
        }
        LaunchMode::SteamAttach => {
            let appid = inst.steam_app_id.unwrap_or(22380);
            cmd.arg("--mode")
                .arg("steam-attach")
                .arg("--appid")
                .arg(appid.to_string())
                .arg("--exe")
                .arg(&inst.exe_path)
                .arg("--dll")
                .arg(core_dll)
                .arg("--timeout-ms")
                .arg("25000");
        }
    }

    cmd.env("MOLO_SESSION_ID", session_id)
        .env("MOLO_PIPE_NAME", pipe_name)
        .env("MOLO_DATA_DIR", data_dir)
        .env("MOLO_EDITION", inst.edition.as_str());
    if let Some(cfg_path) = config_path {
        cmd.env("MOLO_CONFIG_PATH", cfg_path);
    }

    let output = cmd.output().await?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: BootstrapOutput = serde_json::from_str(stdout.trim()).map_err(|e| {
        MoLoError::BootstrapFailed(format!(
            "Invalid bootstrapper output (exit {:?}): {e} — raw: {stdout}",
            output.status.code()
        ))
    })?;

    if parsed.ok {
        parsed.pid.ok_or_else(|| {
            MoLoError::BootstrapFailed("Bootstrapper succeeded without PID".to_string())
        })
    } else {
        Err(MoLoError::BootstrapFailed(parsed.error.unwrap_or_else(
            || "Unknown bootstrapper error".to_string(),
        )))
    }
}

pub struct LaunchGuard {
    pub state: BridgeConnectionState,
}

impl LaunchGuard {
    pub fn new() -> Self {
        Self {
            state: BridgeConnectionState::Offline,
        }
    }

    pub fn try_begin_launch(&mut self) -> Result<(), MoLoError> {
        if matches!(
            self.state,
            BridgeConnectionState::Launching | BridgeConnectionState::Connected
        ) {
            return Err(MoLoError::AlreadyRunning);
        }
        self.state = BridgeConnectionState::Launching;
        Ok(())
    }

    pub fn mark_connected(&mut self) {
        self.state = BridgeConnectionState::Connected;
    }

    pub fn mark_disconnected(&mut self) {
        self.state = BridgeConnectionState::Disconnected;
    }

    pub fn mark_failed(&mut self) {
        self.state = BridgeConnectionState::Error;
    }
}

impl Default for LaunchGuard {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::{Capabilities, XnvseInfo};

    fn fake_inst(edition: Edition, appid_txt: bool, laa: bool) -> GameInstallation {
        GameInstallation {
            id: "test".into(),
            edition,
            steam_app_id: match edition {
                Edition::SteamPCR => Some(22490),
                Edition::SteamWW => Some(22380),
                _ => None,
            },
            steam_appid_txt_present: appid_txt,
            install_path: r"D:\Игры\Fallout New Vegas enplczru".into(),
            exe_path: r"D:\Игры\Fallout New Vegas enplczru\FalloutNV.exe".into(),
            exe_version: Some("1.4.0.525".into()),
            exe_size_bytes: 16_549_392,
            exe_sha256: "a".repeat(64),
            is_laa_4gb: laa,
            is_custom: false,
            xnvse: XnvseInfo {
                installed: false,
                loader_present: false,
                version: None,
            },
            capabilities: Capabilities {
                has_base_esm: true,
                has_pcr_lang_esp: true,
                dlcs: vec![],
                all_plugins: vec![],
            },
            health_checks: vec![],
        }
    }

    #[test]
    fn selects_direct_vs_steam_attach_without_writing_to_game_dir() {
        assert_eq!(
            select_launch_mode(&fake_inst(Edition::SteamPCR, true, false)),
            LaunchMode::Direct
        );
        assert_eq!(
            select_launch_mode(&fake_inst(Edition::GOG, false, false)),
            LaunchMode::Direct
        );
        assert_eq!(
            select_launch_mode(&fake_inst(Edition::Epic, false, false)),
            LaunchMode::Direct
        );
        assert_eq!(
            select_launch_mode(&fake_inst(Edition::SteamWW, false, true)),
            LaunchMode::Direct
        );
        assert_eq!(
            select_launch_mode(&fake_inst(Edition::SteamWW, false, false)),
            LaunchMode::SteamAttach
        );
    }

    #[test]
    fn writes_and_removes_utf8_cyrillic_session_handshake() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let hs = SessionHandshakeFile {
            session_id: "sid-1".into(),
            pipe_name: r"\\.\pipe\MoLo_IPC_sid-1".into(),
            edition: "SteamPCR".into(),
            expected_exe_path: r"D:\Игры\Fallout New Vegas enplczru\FalloutNV.exe".into(),
            expires_at_unix_ms: 9_999_999_999_999,
            config_path: Some(r"D:\Игры\molo.config.json".into()),
        };
        let path = write_session_handshake(tmp.path(), &hs).expect("write ok");
        assert!(path.is_file());
        let raw = std::fs::read_to_string(&path).expect("read ok");
        let parsed: SessionHandshakeFile = serde_json::from_str(&raw).expect("parse ok");
        assert_eq!(parsed, hs);

        remove_session_handshake(tmp.path());
        assert!(!path.exists());
    }

    #[test]
    fn launch_guard_rejects_concurrent_launch_and_recovers_on_failure() {
        let mut guard = LaunchGuard::new();
        guard.try_begin_launch().expect("first launch ok");
        assert_eq!(guard.state, BridgeConnectionState::Launching);
        assert!(matches!(
            guard.try_begin_launch(),
            Err(MoLoError::AlreadyRunning)
        ));

        guard.mark_failed();
        assert_eq!(guard.state, BridgeConnectionState::Error);
        guard
            .try_begin_launch()
            .expect("retry after error should succeed");
    }

    #[test]
    fn remove_session_handshake_for_id_preserves_newer_session() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let newer = SessionHandshakeFile {
            session_id: "session-new".into(),
            pipe_name: r"\\.\pipe\MoLo_IPC_new".into(),
            edition: "SteamPCR".into(),
            expected_exe_path: r"D:\Games\FNV\FalloutNV.exe".into(),
            expires_at_unix_ms: 9_999_999_999_999,
            config_path: None,
        };
        let path = write_session_handshake(tmp.path(), &newer).expect("write ok");
        remove_session_handshake_for(tmp.path(), "session-old");
        assert!(
            path.is_file(),
            "old session must not delete newer handshake"
        );
        remove_session_handshake_for(tmp.path(), "session-new");
        assert!(!path.exists(), "matching session must delete handshake");
    }
}
