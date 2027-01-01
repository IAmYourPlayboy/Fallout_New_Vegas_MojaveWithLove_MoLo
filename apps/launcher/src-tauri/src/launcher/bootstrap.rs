use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::config::{atomic_write_string, normalize_windows_path_key};

use crate::discovery::GameInstallation;
use crate::error::MoLoError;
use crate::ipc::protocol::{CoreHelloPayload, LogEventPayload};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaunchMode {
    Direct,
    RelaunchAttach { pid: u32 },
    SteamAttach,
}

impl LaunchMode {
    pub fn as_wire_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::RelaunchAttach { .. } => "relaunch-attach",
            Self::SteamAttach => "steam-attach",
        }
    }
}

fn default_min_ipc_version() -> u32 {
    1
}

fn default_max_ipc_version() -> u32 {
    2
}

fn default_launch_mode_str() -> String {
    "direct".to_string()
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
    #[serde(default = "default_min_ipc_version")]
    pub min_ipc_version: u32,
    #[serde(default = "default_max_ipc_version")]
    pub max_ipc_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vfs_manifest_path: Option<String>,
    #[serde(default = "default_launch_mode_str")]
    pub launch_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crash_shm_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crash_req_event: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crash_done_event: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watcher_pid: Option<u32>,
}

impl SessionHandshakeFile {
    pub fn new_direct(
        session_id: impl Into<String>,
        pipe_name: impl Into<String>,
        edition: impl Into<String>,
        expected_exe_path: impl Into<String>,
        expires_at_unix_ms: u64,
        config_path: Option<String>,
        vfs_manifest_path: Option<String>,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            pipe_name: pipe_name.into(),
            edition: edition.into(),
            expected_exe_path: expected_exe_path.into(),
            expires_at_unix_ms,
            config_path,
            min_ipc_version: 1,
            max_ipc_version: 2,
            vfs_manifest_path,
            launch_mode: "direct".to_string(),
            expected_pid: None,
            crash_shm_name: None,
            crash_req_event: None,
            crash_done_event: None,
            watcher_pid: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn for_relaunch_attach(
        base: &Self,
        new_session_id: impl Into<String>,
        new_pipe_name: impl Into<String>,
        expected_pid: u32,
        watcher_pid: u32,
        crash_shm_name: impl Into<String>,
        crash_req_event: impl Into<String>,
        crash_done_event: impl Into<String>,
    ) -> Self {
        Self {
            session_id: new_session_id.into(),
            pipe_name: new_pipe_name.into(),
            edition: base.edition.clone(),
            expected_exe_path: base.expected_exe_path.clone(),
            expires_at_unix_ms: now_unix_ms().saturating_add(60_000),
            config_path: base.config_path.clone(),
            min_ipc_version: 1,
            max_ipc_version: 2,
            vfs_manifest_path: base.vfs_manifest_path.clone(),
            launch_mode: "relaunch_attach".to_string(),
            expected_pid: Some(expected_pid),
            crash_shm_name: Some(crash_shm_name.into()),
            crash_req_event: Some(crash_req_event.into()),
            crash_done_event: Some(crash_done_event.into()),
            watcher_pid: Some(watcher_pid),
        }
    }

    pub fn for_steam_attach(
        base: &Self,
        new_session_id: impl Into<String>,
        new_pipe_name: impl Into<String>,
        crash_shm_name: impl Into<String>,
        crash_req_event: impl Into<String>,
        crash_done_event: impl Into<String>,
    ) -> Self {
        Self {
            session_id: new_session_id.into(),
            pipe_name: new_pipe_name.into(),
            edition: base.edition.clone(),
            expected_exe_path: base.expected_exe_path.clone(),
            expires_at_unix_ms: now_unix_ms().saturating_add(60_000),
            config_path: base.config_path.clone(),
            min_ipc_version: 1,
            max_ipc_version: 2,
            vfs_manifest_path: base.vfs_manifest_path.clone(),
            launch_mode: "steam_attach".to_string(),
            expected_pid: None,
            crash_shm_name: Some(crash_shm_name.into()),
            crash_req_event: Some(crash_req_event.into()),
            crash_done_event: Some(crash_done_event.into()),
            watcher_pid: None,
        }
    }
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeCapabilities {
    #[serde(default)]
    pub phase2_ready: bool,
    #[serde(default)]
    pub xnvse_active: bool,
    #[serde(default)]
    pub main_loop_tick: bool,
    #[serde(default)]
    pub vfs_active: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfsRecentEvent {
    pub ts_ms: u64,
    pub op: String,
    pub path: String,
    pub target: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VfsStatusPayload {
    pub vfs_mode: String,
    pub vfs_hits: u64,
    pub vfs_cow_count: u64,
    pub vfs_whiteouts: u64,
    pub vfs_passthrough_count: u64,
    #[serde(default)]
    pub recent_events: Vec<VfsRecentEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveEventPayload {
    pub event_kind: String,
    pub path_utf8: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreFaultPayload {
    pub module_id: String,
    pub status: String,
    #[serde(default)]
    pub seh_code: Option<String>,
    #[serde(default)]
    pub dump_path: Option<String>,
    pub detail: String,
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
    #[serde(default)]
    pub capabilities: BridgeCapabilities,
    #[serde(default)]
    pub vfs_status: Option<VfsStatusPayload>,
    #[serde(default)]
    pub plugin_statuses: Vec<crate::ipc::protocol::ModuleStatusPayload>,
    #[serde(default)]
    pub save_events: VecDeque<SaveEventPayload>,
    #[serde(default)]
    pub faults: VecDeque<CoreFaultPayload>,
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
            capabilities: BridgeCapabilities::default(),
            vfs_status: None,
            plugin_statuses: Vec::new(),
            save_events: VecDeque::new(),
            faults: VecDeque::new(),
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
    pub mode: String,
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

pub fn select_launch_mode(_inst: &GameInstallation) -> LaunchMode {
    // v0.4 Phase 0 Gate: always try RunDirect first (no steam_appid.txt needed);
    // orchestrator falls back automatically to relaunch_attach / steam_attach on early exit (< 5s).
    LaunchMode::Direct
}

#[cfg(windows)]
fn query_process_image_path_windows(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        buf.truncate(len as usize);
        Some(String::from_utf16_lossy(&buf))
    }
}

/// Preflight check for Steam editions: verifies `HKCU\Software\Valve\Steam\ActiveProcess`
/// has `ActiveUser != 0`, a live PID (`WaitForSingleObject(0) == WAIT_TIMEOUT`), and image `Steam.exe`.
#[cfg(windows)]
pub fn check_steam_active_process() -> Result<u32, MoLoError> {
    use windows::core::w;
    use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
        REG_VALUE_TYPE,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };

    let mut hkey = HKEY::default();
    let open_rc = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!(r"Software\Valve\Steam\ActiveProcess"),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if open_rc.is_err() {
        return Err(MoLoError::BootstrapFailed(
            "Steam не запущен. Запустите клиент Steam и войдите в аккаунт перед стартом игры."
                .to_string(),
        ));
    }

    let read_dword = |name: windows::core::PCWSTR| -> Option<u32> {
        let mut kind = REG_VALUE_TYPE::default();
        let mut val = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                name,
                None,
                Some(&mut kind),
                Some((&mut val as *mut u32).cast::<u8>()),
                Some(&mut size),
            )
        };
        if rc.is_ok() && kind == REG_DWORD {
            Some(val)
        } else {
            None
        }
    };

    let active_user = read_dword(w!("ActiveUser")).unwrap_or(0);
    let pid = read_dword(w!("pid")).unwrap_or(0);
    unsafe {
        let _ = RegCloseKey(hkey);
    }

    if active_user == 0 || pid == 0 {
        return Err(MoLoError::BootstrapFailed(
            "Steam не авторизован (ActiveUser = 0). Войдите в Steam перед запуском Fallout: New Vegas."
                .to_string(),
        ));
    }

    let alive = unsafe {
        let Ok(handle) = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        ) else {
            return Err(MoLoError::BootstrapFailed(
                "Процесс Steam из реестра не найден — запустите Steam.".to_string(),
            ));
        };
        let wait = WaitForSingleObject(handle, 0);
        let _ = CloseHandle(handle);
        wait == WAIT_TIMEOUT
    };
    if !alive {
        return Err(MoLoError::BootstrapFailed(
            "Процесс Steam завершён — запустите клиент Steam.".to_string(),
        ));
    }

    let image = query_process_image_path_windows(pid).unwrap_or_default();
    if !image.to_ascii_lowercase().ends_with(r"\steam.exe") {
        return Err(MoLoError::BootstrapFailed(
            "PID в ActiveProcess не принадлежит Steam.exe — перезапустите Steam.".to_string(),
        ));
    }
    Ok(pid)
}

#[cfg(not(windows))]
pub fn check_steam_active_process() -> Result<u32, MoLoError> {
    Ok(1)
}

#[cfg(windows)]
pub fn find_process_by_exact_path(expected_exe: &str, exclude_pid: Option<u32>) -> Option<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let target_key = normalize_windows_path_key(expected_exe);
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut pe = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        if Process32FirstW(snap, &mut pe).is_ok() {
            loop {
                let pid = pe.th32ProcessID;
                if exclude_pid != Some(pid) {
                    if let Some(path) = query_process_image_path_windows(pid) {
                        if normalize_windows_path_key(&path) == target_key {
                            found = Some(pid);
                            break;
                        }
                    }
                }
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

#[cfg(not(windows))]
pub fn find_process_by_exact_path(_expected_exe: &str, _exclude_pid: Option<u32>) -> Option<u32> {
    None
}

/// Spawns long-lived out-of-process `molo-bootstrap-x86.exe --mode dump-watcher` in named mode,
/// reads ONLY its single readiness JSON line via `BufReader::read_line` (never `cmd.output()`!),
/// and drops the stdout handle immediately so the child stays alive detached.
pub async fn spawn_named_dump_watcher(
    bootstrapper: &Path,
    target_pid: u32,
    shm_name: &str,
    req_name: &str,
    done_name: &str,
    dump_dir: &Path,
) -> Result<u32, MoLoError> {
    let mut cmd = Command::new(bootstrapper);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    cmd.arg("--mode")
        .arg("dump-watcher")
        .arg("--target-pid")
        .arg(target_pid.to_string())
        .arg("--shm-name")
        .arg(shm_name)
        .arg("--req-name")
        .arg(req_name)
        .arg("--done-name")
        .arg(done_name)
        .arg("--dump-dir")
        .arg(dump_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    let mut child = cmd.spawn()?;
    let watcher_pid = child.id().ok_or_else(|| {
        MoLoError::BootstrapFailed("Failed to obtain dump-watcher PID".to_string())
    })?;
    let stdout = child.stdout.take().ok_or_else(|| {
        MoLoError::BootstrapFailed("Failed to open dump-watcher readiness pipe".to_string())
    })?;

    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let read_res = tokio::time::timeout(Duration::from_secs(5), reader.read_line(&mut line)).await;
    drop(reader);

    match read_res {
        Ok(Ok(n)) if n > 0 => {
            let parsed: BootstrapOutput = serde_json::from_str(line.trim()).map_err(|e| {
                MoLoError::BootstrapFailed(format!(
                    "Invalid dump-watcher readiness JSON: {e} — raw: {line}"
                ))
            })?;
            if parsed.ok {
                Ok(parsed.pid.unwrap_or(watcher_pid))
            } else {
                let _ = child.kill().await;
                Err(MoLoError::BootstrapFailed(parsed.error.unwrap_or_else(
                    || "dump-watcher reported startup failure".to_string(),
                )))
            }
        }
        _ => {
            let _ = child.kill().await;
            Err(MoLoError::BootstrapFailed(
                "Timed out waiting for dump-watcher readiness".to_string(),
            ))
        }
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

fn runtime_candidate_dirs(resource_dir: Option<&Path>) -> Vec<PathBuf> {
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
    // Dev monorepo build output MUST take precedence over potentially stale staged resources/runtime
    if let Ok(cwd) = std::env::current_dir() {
        candidate_dirs.push(cwd.join("core").join("build").join("Release"));
        candidate_dirs.push(
            cwd.join("..")
                .join("..")
                .join("core")
                .join("build")
                .join("Release"),
        );
        candidate_dirs.push(
            cwd.join("..")
                .join("..")
                .join("..")
                .join("core")
                .join("build")
                .join("Release"),
        );
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidate_dirs.push(
        manifest_dir
            .join("..")
            .join("..")
            .join("..")
            .join("core")
            .join("build")
            .join("Release"),
    );
    candidate_dirs.push(manifest_dir.join("resources").join("runtime"));
    candidate_dirs
}

pub fn resolve_runtime_binaries(
    resource_dir: Option<&Path>,
) -> Result<(PathBuf, PathBuf), MoLoError> {
    for dir in runtime_candidate_dirs(resource_dir) {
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

pub fn resolve_xnvse_shim_binary(resource_dir: Option<&Path>) -> Option<PathBuf> {
    for dir in runtime_candidate_dirs(resource_dir) {
        let shim = dir.join("molo_xnvse_shim.dll");
        if shim.is_file() {
            return Some(shim);
        }
    }
    None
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
        LaunchMode::RelaunchAttach { pid } => {
            cmd.arg("--mode")
                .arg("attach-pid")
                .arg("--pid")
                .arg(pid.to_string())
                .arg("--exe")
                .arg(&inst.exe_path)
                .arg("--dll")
                .arg(core_dll);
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
    use crate::discovery::{Capabilities, Edition, XnvseInfo};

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
    fn select_launch_mode_prefers_direct_for_all_editions_including_steam_without_appid_txt() {
        assert_eq!(
            select_launch_mode(&fake_inst(Edition::SteamPCR, false, false)),
            LaunchMode::Direct
        );
        assert_eq!(
            select_launch_mode(&fake_inst(Edition::SteamWW, false, false)),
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
    }

    #[test]
    fn a2_relaunch_attach_stale_env() {
        let mut guard = LaunchGuard::new();
        guard.try_begin_launch().expect("launching");
        let first = SessionHandshakeFile::new_direct(
            "sid-1",
            r"\\.\pipe\MoLo_IPC_sid-1",
            "SteamPCR",
            r"D:\FNV\FalloutNV.exe",
            99_999,
            None,
            None,
        );
        let fallback = SessionHandshakeFile::for_relaunch_attach(
            &first,
            "sid-2",
            r"\\.\pipe\MoLo_IPC_sid-2",
            4242,
            7777,
            r"Local\MoLo_CrashShm_sid-2",
            r"Local\MoLo_CrashReq_sid-2",
            r"Local\MoLo_CrashDone_sid-2",
        );
        assert_ne!(fallback.session_id, first.session_id);
        assert_ne!(fallback.pipe_name, first.pipe_name);
        assert_eq!(fallback.expected_pid, Some(4242));
        assert_eq!(fallback.watcher_pid, Some(7777));
        assert_eq!(fallback.launch_mode, "relaunch_attach");
        assert_eq!(fallback.min_ipc_version, 1);
        assert_eq!(fallback.max_ipc_version, 2);
        assert_eq!(guard.state, BridgeConnectionState::Launching);
    }

    #[test]
    fn writes_and_removes_utf8_cyrillic_session_handshake() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let hs = SessionHandshakeFile::new_direct(
            "sid-1",
            r"\\.\pipe\MoLo_IPC_sid-1",
            "SteamPCR",
            r"D:\Игры\Fallout New Vegas enplczru\FalloutNV.exe",
            9_999_999_999_999,
            Some(r"D:\Игры\molo.config.json".into()),
            None,
        );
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
        let newer = SessionHandshakeFile::new_direct(
            "session-new",
            r"\\.\pipe\MoLo_IPC_new",
            "SteamPCR",
            r"D:\Games\FNV\FalloutNV.exe",
            9_999_999_999_999,
            None,
            None,
        );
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
