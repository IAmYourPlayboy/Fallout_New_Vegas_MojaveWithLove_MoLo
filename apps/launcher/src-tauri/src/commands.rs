use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{mpsc, Mutex};

use crate::config::{default_data_dir, load_config, save_config};
use crate::discovery::{discover_all, inspect_installation, GameInstallation};
use crate::ipc::pipe_server::{spawn_named_pipe_server, PipeServerEvent, PipeSessionHandle};
use crate::ipc::protocol::{IpcEnvelope, IpcMessage};
use crate::launcher::bootstrap::{
    now_unix_ms, remove_session_handshake, resolve_runtime_binaries, run_bootstrapper,
    select_launch_mode, write_session_handshake, BridgeConnectionState, BridgeSnapshot,
    LaunchGuard, LaunchResult, PingResult, SessionHandshakeFile,
};

const MAX_STORED_LOGS: usize = 500;

#[derive(Debug, Clone, Serialize)]
struct BridgeStatusEvent {
    state: BridgeConnectionState,
    pid: Option<u32>,
    message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct HeartbeatEvent {
    uptime_ms: u64,
    active_modules: Vec<String>,
    count: u64,
}

#[derive(Debug, Clone, Serialize)]
struct PongEvent {
    nonce: String,
    rtt_ms: u64,
    core_uptime_ms: u64,
}

pub struct AppState {
    pub data_dir: PathBuf,
    pub guard: Arc<Mutex<LaunchGuard>>,
    pub snapshot: Arc<Mutex<BridgeSnapshot>>,
    pub active_pipe: Arc<Mutex<Option<Arc<PipeSessionHandle>>>>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            data_dir: default_data_dir(),
            guard: Arc::new(Mutex::new(LaunchGuard::new())),
            snapshot: Arc::new(Mutex::new(BridgeSnapshot::default())),
            active_pipe: Arc::new(Mutex::new(None)),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[tauri::command]
pub fn discover_installations(state: State<'_, AppState>) -> Result<Vec<GameInstallation>, String> {
    let cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
    Ok(discover_all(&cfg.custom_paths))
}

#[tauri::command]
pub fn add_custom_installation(
    path: String,
    state: State<'_, AppState>,
) -> Result<GameInstallation, String> {
    let pb = PathBuf::from(&path);
    let inst = inspect_installation(&pb, None).map_err(|e| e.to_string())?;
    let mut cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
    let lower = path.to_lowercase();
    if !cfg
        .custom_paths
        .iter()
        .any(|p| p.to_string_lossy().to_lowercase() == lower)
    {
        cfg.custom_paths.push(pb);
        save_config(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    }
    Ok(inst)
}

#[tauri::command]
pub fn remove_custom_installation(path: String, state: State<'_, AppState>) -> Result<(), String> {
    let mut cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
    let lower = path.to_lowercase();
    cfg.custom_paths
        .retain(|p| p.to_string_lossy().to_lowercase() != lower);
    save_config(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn get_bridge_state(state: State<'_, AppState>) -> Result<BridgeSnapshot, String> {
    let snap = state.snapshot.lock().await;
    Ok(snap.clone())
}

#[tauri::command]
pub async fn launch_game(
    installation_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<LaunchResult, String> {
    let cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
    let installations = discover_all(&cfg.custom_paths);
    let inst = installations
        .into_iter()
        .find(|i| i.id == installation_id)
        .ok_or_else(|| format!("Установка {installation_id} не найдена"))?;

    {
        let mut guard = state.guard.lock().await;
        guard.try_begin_launch().map_err(|e| e.to_string())?;
    }

    let resource_dir = app.path().resource_dir().ok();
    let (bootstrapper, core_dll) = match resolve_runtime_binaries(resource_dir.as_deref()) {
        Ok(pair) => pair,
        Err(err) => {
            state.guard.lock().await.mark_failed();
            return Err(err.to_string());
        }
    };

    let session_id = uuid::Uuid::new_v4().to_string();
    let pipe_name = format!(r"\\.\pipe\MoLo_IPC_{session_id}");
    let mode = select_launch_mode(&inst);

    {
        let mut snap = state.snapshot.lock().await;
        snap.state = BridgeConnectionState::Launching;
        snap.pid = None;
        snap.message = Some("Подготовка сессии и запуск FalloutNV.exe...".to_string());
        snap.hello = None;
        snap.heartbeat_count = 0;
        snap.last_uptime_ms = None;
        snap.logs.clear();
    }
    let _ = app.emit(
        "bridge:status",
        BridgeStatusEvent {
            state: BridgeConnectionState::Launching,
            pid: None,
            message: Some("Запуск процесса игры и внедрение MoLo.Core.dll...".to_string()),
        },
    );

    let handshake = SessionHandshakeFile {
        session_id: session_id.clone(),
        pipe_name: pipe_name.clone(),
        edition: inst.edition.as_str().to_string(),
        expected_exe_path: inst.exe_path.clone(),
        expires_at_unix_ms: now_unix_ms().saturating_add(60_000),
    };
    if let Err(err) = write_session_handshake(&state.data_dir, &handshake) {
        state.guard.lock().await.mark_failed();
        return Err(err.to_string());
    }

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let pipe_handle = match spawn_named_pipe_server(pipe_name.clone(), ev_tx) {
        Ok(h) => Arc::new(h),
        Err(err) => {
            remove_session_handshake(&state.data_dir);
            state.guard.lock().await.mark_failed();
            return Err(err.to_string());
        }
    };

    let pid = match run_bootstrapper(
        &bootstrapper,
        &core_dll,
        &inst,
        mode,
        &session_id,
        &pipe_name,
        &state.data_dir,
    )
    .await
    {
        Ok(pid) => pid,
        Err(err) => {
            pipe_handle.shutdown();
            remove_session_handshake(&state.data_dir);
            state.guard.lock().await.mark_failed();
            {
                let mut snap = state.snapshot.lock().await;
                snap.state = BridgeConnectionState::Error;
                snap.message = Some(err.to_string());
            }
            let _ = app.emit(
                "bridge:status",
                BridgeStatusEvent {
                    state: BridgeConnectionState::Error,
                    pid: None,
                    message: Some(err.to_string()),
                },
            );
            return Err(err.to_string());
        }
    };

    {
        let mut active = state.active_pipe.lock().await;
        *active = Some(Arc::clone(&pipe_handle));
    }

    let app_clone = app.clone();
    let guard_arc = Arc::clone(&state.guard);
    let snap_arc = Arc::clone(&state.snapshot);
    let pipe_arc = Arc::clone(&state.active_pipe);
    let data_dir = state.data_dir.clone();

    tokio::spawn(async move {
        let mut got_hello = false;
        let hello_deadline = tokio::time::Instant::now() + Duration::from_secs(25);

        loop {
            let next = if !got_hello {
                match tokio::time::timeout_at(hello_deadline, ev_rx.recv()).await {
                    Ok(ev) => ev,
                    Err(_) => {
                        let msg =
                            "Таймаут ожидания CoreHello от MoLo.Core.dll (25 сек)".to_string();
                        guard_arc.lock().await.mark_failed();
                        {
                            let mut snap = snap_arc.lock().await;
                            snap.state = BridgeConnectionState::Error;
                            snap.message = Some(msg.clone());
                        }
                        let _ = app_clone.emit(
                            "bridge:status",
                            BridgeStatusEvent {
                                state: BridgeConnectionState::Error,
                                pid: Some(pid),
                                message: Some(msg),
                            },
                        );
                        break;
                    }
                }
            } else {
                ev_rx.recv().await
            };

            let Some(event) = next else {
                break;
            };

            match event {
                PipeServerEvent::Incoming(IpcEnvelope { message, .. }) => match message {
                    IpcMessage::CoreHello(hello) => {
                        got_hello = true;
                        remove_session_handshake(&data_dir);
                        guard_arc.lock().await.mark_connected();
                        {
                            let mut snap = snap_arc.lock().await;
                            snap.state = BridgeConnectionState::Connected;
                            snap.pid = Some(hello.pid);
                            snap.hello = Some(hello.clone());
                            snap.message = Some("Мост MoLo.Core активен".to_string());
                        }
                        let _ = app_clone.emit("bridge:hello", &hello);
                        let _ = app_clone.emit(
                            "bridge:status",
                            BridgeStatusEvent {
                                state: BridgeConnectionState::Connected,
                                pid: Some(hello.pid),
                                message: Some("Мост MoLo.Core активен".to_string()),
                            },
                        );
                    }
                    IpcMessage::Heartbeat(hb) => {
                        let count = {
                            let mut snap = snap_arc.lock().await;
                            snap.heartbeat_count = snap.heartbeat_count.saturating_add(1);
                            snap.last_uptime_ms = Some(hb.uptime_ms);
                            snap.heartbeat_count
                        };
                        let _ = app_clone.emit(
                            "bridge:heartbeat",
                            HeartbeatEvent {
                                uptime_ms: hb.uptime_ms,
                                active_modules: hb.active_modules,
                                count,
                            },
                        );
                    }
                    IpcMessage::LogEvent(log_ev) => {
                        {
                            let mut snap = snap_arc.lock().await;
                            if snap.logs.len() >= MAX_STORED_LOGS {
                                snap.logs.remove(0);
                            }
                            snap.logs.push(log_ev.clone());
                        }
                        let _ = app_clone.emit("bridge:log", &log_ev);
                    }
                    IpcMessage::Pong(_) | IpcMessage::Ping(_) => {}
                    IpcMessage::CoreShutdown(bye) => {
                        guard_arc.lock().await.mark_disconnected();
                        {
                            let mut snap = snap_arc.lock().await;
                            snap.state = BridgeConnectionState::Disconnected;
                            snap.message = Some(format!("Игра завершена ({})", bye.reason));
                        }
                        let _ = app_clone.emit(
                            "bridge:status",
                            BridgeStatusEvent {
                                state: BridgeConnectionState::Disconnected,
                                pid: None,
                                message: Some(format!("Игра завершена ({})", bye.reason)),
                            },
                        );
                        break;
                    }
                },
                PipeServerEvent::Disconnected(reason) => {
                    let final_state = if got_hello {
                        guard_arc.lock().await.mark_disconnected();
                        BridgeConnectionState::Disconnected
                    } else {
                        guard_arc.lock().await.mark_failed();
                        BridgeConnectionState::Error
                    };
                    {
                        let mut snap = snap_arc.lock().await;
                        snap.state = final_state;
                        snap.pid = None;
                        snap.message = Some(reason.clone());
                    }
                    let _ = app_clone.emit(
                        "bridge:status",
                        BridgeStatusEvent {
                            state: final_state,
                            pid: None,
                            message: Some(reason),
                        },
                    );
                    break;
                }
            }
        }

        remove_session_handshake(&data_dir);
        let mut active = pipe_arc.lock().await;
        if let Some(h) = active.take() {
            h.shutdown();
        }
    });

    Ok(LaunchResult {
        session_id,
        pid,
        mode,
    })
}

#[tauri::command]
pub async fn ping_engine(app: AppHandle, state: State<'_, AppState>) -> Result<PingResult, String> {
    let pipe = {
        let guard = state.active_pipe.lock().await;
        guard.clone()
    }
    .ok_or_else(|| "Движок не подключён".to_string())?;

    let nonce = uuid::Uuid::new_v4().to_string();
    let (pong, rtt_ms) = pipe
        .send_ping(nonce.clone())
        .await
        .map_err(|e| e.to_string())?;

    let res = PingResult {
        nonce: pong.nonce.clone(),
        rtt_ms,
        core_uptime_ms: pong.core_uptime_ms,
    };
    let _ = app.emit(
        "bridge:pong",
        PongEvent {
            nonce: res.nonce.clone(),
            rtt_ms: res.rtt_ms,
            core_uptime_ms: res.core_uptime_ms,
        },
    );
    Ok(res)
}

#[tauri::command]
pub fn open_logs_dir(state: State<'_, AppState>) -> Result<(), String> {
    let logs = state.data_dir.join("logs");
    fs::create_dir_all(&logs).map_err(|e| e.to_string())?;
    std::process::Command::new("explorer.exe")
        .arg(&logs)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}
