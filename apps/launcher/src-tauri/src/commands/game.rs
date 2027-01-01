use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use molo_net_proto::EditionWire;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tokio::sync::{mpsc, Mutex};

use crate::config::{load_config, normalize_windows_path_key, save_config};
use crate::discovery::plugins::default_plugins_txt_path;
use crate::discovery::{
    discover_all, inspect_installation, list_plugins_for_dir, GameInstallation, PluginEntry,
};
use crate::fos::FosActivitySource;
use crate::ipc::pipe_server::{spawn_named_pipe_server, PipeServerEvent};
use crate::ipc::protocol::{IpcEnvelope, IpcMessage};
use crate::launcher::bootstrap::{
    now_unix_ms, remove_session_handshake_for, resolve_runtime_binaries, run_bootstrapper,
    select_launch_mode, wait_for_process_exit, write_session_handshake, BridgeConnectionState,
    BridgeSnapshot, LaunchGuard, LaunchResult, PingResult, SessionHandshakeFile,
};
use crate::net::actor::NetHandle;
use crate::net::ui_gate::UiGateHandle;
use crate::profiles;
use crate::state::AppState;

const MAX_STORED_LOGS: usize = 500;

#[derive(Debug, Clone, Serialize)]
struct BridgeStatusEvent {
    state_rev: u64,
    state: BridgeConnectionState,
    pid: Option<u32>,
    message: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct HeartbeatEvent {
    state_rev: u64,
    uptime_ms: u64,
    active_modules: Vec<String>,
    count: u64,
}

#[derive(Debug, Clone, Serialize)]
struct PongEvent {
    state_rev: u64,
    nonce: String,
    rtt_ms: u64,
    core_uptime_ms: u64,
}

fn emit_via_gate<T: Serialize>(
    ui_gate: Option<&UiGateHandle>,
    event_name: &'static str,
    state_rev: u64,
    payload: &T,
) {
    if let Some(gate) = ui_gate {
        gate.emit_bridge(event_name, state_rev, payload);
    }
}

#[tauri::command]
pub async fn discover_installations(
    state: State<'_, AppState>,
) -> Result<Vec<GameInstallation>, String> {
    let cfg = {
        let _lock = state
            .config_mu
            .lock()
            .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
        load_config(&state.data_dir).map_err(|e| e.to_string())?
    };
    let found = discover_all(&cfg.custom_paths);
    let mut cache = state.installations_cache.lock().await;
    *cache = found.clone();
    Ok(found)
}

#[tauri::command]
pub async fn add_custom_installation(
    path: String,
    state: State<'_, AppState>,
) -> Result<GameInstallation, String> {
    let normalized_display = path.trim().trim_end_matches(['\\', '/']).to_string();
    let pb = PathBuf::from(&normalized_display);
    let mut inst = inspect_installation(&pb, None).map_err(|e| e.to_string())?;
    let custom_paths = {
        let _lock = state
            .config_mu
            .lock()
            .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
        let mut cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
        let target_key = normalize_windows_path_key(&normalized_display);
        if !cfg
            .custom_paths
            .iter()
            .any(|p| normalize_windows_path_key(&p.to_string_lossy()) == target_key)
        {
            cfg.custom_paths.push(pb);
            save_config(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
        }
        cfg.custom_paths
    };
    let refreshed = discover_all(&custom_paths);
    if let Some(found) = refreshed.iter().find(|i| i.id == inst.id) {
        inst = found.clone();
    }
    *state.installations_cache.lock().await = refreshed;
    Ok(inst)
}

#[tauri::command]
pub async fn remove_custom_installation(
    path: String,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let custom_paths = {
        let _lock = state
            .config_mu
            .lock()
            .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
        let mut cfg = load_config(&state.data_dir).map_err(|e| e.to_string())?;
        let target_key = normalize_windows_path_key(&path);
        cfg.custom_paths
            .retain(|p| normalize_windows_path_key(&p.to_string_lossy()) != target_key);
        save_config(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
        cfg.custom_paths
    };
    let refreshed = discover_all(&custom_paths);
    *state.installations_cache.lock().await = refreshed;
    Ok(())
}

#[tauri::command]
pub async fn get_bridge_state(state: State<'_, AppState>) -> Result<BridgeSnapshot, String> {
    let snap = state.snapshot.lock().await;
    Ok(snap.clone())
}

#[allow(clippy::too_many_arguments)]
async fn fail_launch(
    ui_gate: Option<&UiGateHandle>,
    guard: &Arc<Mutex<LaunchGuard>>,
    snapshot: &Arc<Mutex<BridgeSnapshot>>,
    fos_source: &Arc<FosActivitySource>,
    net: Option<&NetHandle>,
    pid: Option<u32>,
    message: String,
) {
    fos_source.set_in_game(false, 0);
    if let Some(n) = net {
        n.notify_activity_changed().await;
    }
    let rev = {
        let mut snap = snapshot.lock().await;
        snap.state_rev = snap.state_rev.saturating_add(1);
        snap.state = BridgeConnectionState::Error;
        snap.pid = pid;
        snap.message = Some(message.clone());
        snap.state_rev
    };
    guard.lock().await.mark_failed();
    emit_via_gate(
        ui_gate,
        "bridge:status",
        rev,
        &BridgeStatusEvent {
            state_rev: rev,
            state: BridgeConnectionState::Error,
            pid,
            message: Some(message),
        },
    );
}

#[tauri::command]
pub async fn launch_game(
    installation_id: String,
    profile_id: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<LaunchResult, String> {
    let inst = {
        let cached = state.installations_cache.lock().await;
        cached.iter().find(|i| i.id == installation_id).cloned()
    };
    let inst = match inst {
        Some(found) => found,
        None => {
            let cfg = {
                let _lock = state
                    .config_mu
                    .lock()
                    .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
                load_config(&state.data_dir).map_err(|e| e.to_string())?
            };
            let installations = discover_all(&cfg.custom_paths);
            *state.installations_cache.lock().await = installations.clone();
            installations
                .into_iter()
                .find(|i| i.id == installation_id)
                .ok_or_else(|| format!("Установка {installation_id} не найдена"))?
        }
    };

    if inst
        .health_checks
        .iter()
        .any(|c| c.code == "INVALID_EXECUTABLE")
    {
        return Err(
            "Невозможно запустить повреждённый FalloutNV.exe — проверьте целостность файлов игры."
                .to_string(),
        );
    }

    {
        let mut guard = state.guard.lock().await;
        guard.try_begin_launch().map_err(|e| e.to_string())?;
    }

    let edition_wire = EditionWire::from_edition_str(inst.edition.as_str()) as u8;
    state.fos_source.set_in_game(true, edition_wire);
    let ui_gate_opt = state.ui_gate.get().cloned();
    let net_opt = state.net.get().cloned();

    let resource_dir = app.path().resource_dir().ok();
    let (bootstrapper, core_dll) = match resolve_runtime_binaries(resource_dir.as_deref()) {
        Ok(pair) => pair,
        Err(err) => {
            fail_launch(
                ui_gate_opt.as_ref(),
                &state.guard,
                &state.snapshot,
                &state.fos_source,
                net_opt.as_ref(),
                None,
                err.to_string(),
            )
            .await;
            return Err(err.to_string());
        }
    };

    let session_id = uuid::Uuid::new_v4().to_string();
    let pipe_name = format!(r"\\.\pipe\MoLo_IPC_{session_id}");
    let mode = select_launch_mode(&inst);

    let launch_rev = {
        let mut snap = state.snapshot.lock().await;
        snap.state_rev = snap.state_rev.saturating_add(1);
        snap.state = BridgeConnectionState::Launching;
        snap.pid = None;
        snap.message = Some("Подготовка сессии и запуск FalloutNV.exe...".to_string());
        snap.hello = None;
        snap.heartbeat_count = 0;
        snap.last_uptime_ms = None;
        snap.logs.clear();
        snap.state_rev
    };
    emit_via_gate(
        ui_gate_opt.as_ref(),
        "bridge:status",
        launch_rev,
        &BridgeStatusEvent {
            state_rev: launch_rev,
            state: BridgeConnectionState::Launching,
            pid: None,
            message: Some("Запуск процесса игры и внедрение MoLo.Core.dll...".to_string()),
        },
    );

    let profiles_state = match profiles::load_or_seed_profiles(&state.data_dir) {
        Ok(st) => st,
        Err(err) => {
            fail_launch(
                ui_gate_opt.as_ref(),
                &state.guard,
                &state.snapshot,
                &state.fos_source,
                net_opt.as_ref(),
                None,
                err.to_string(),
            )
            .await;
            return Err(err.to_string());
        }
    };
    let selected_profile = profile_id
        .as_deref()
        .and_then(|pid| profiles_state.profiles.iter().find(|p| p.id == pid))
        .or_else(|| {
            profiles_state
                .profiles
                .iter()
                .find(|p| p.id == profiles_state.active_profile_id)
        })
        .or_else(|| profiles_state.profiles.first())
        .cloned();

    let runtime_config_path = match &selected_profile {
        Some(prof) => match profiles::write_profile_runtime_config(&state.data_dir, prof) {
            Ok(p) => Some(p),
            Err(err) => {
                fail_launch(
                    ui_gate_opt.as_ref(),
                    &state.guard,
                    &state.snapshot,
                    &state.fos_source,
                    net_opt.as_ref(),
                    None,
                    err.to_string(),
                )
                .await;
                return Err(err.to_string());
            }
        },
        None => None,
    };

    let handshake = SessionHandshakeFile {
        session_id: session_id.clone(),
        pipe_name: pipe_name.clone(),
        edition: inst.edition.as_str().to_string(),
        expected_exe_path: inst.exe_path.clone(),
        expires_at_unix_ms: now_unix_ms().saturating_add(60_000),
        config_path: runtime_config_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
    };
    if let Err(err) = write_session_handshake(&state.data_dir, &handshake) {
        fail_launch(
            ui_gate_opt.as_ref(),
            &state.guard,
            &state.snapshot,
            &state.fos_source,
            net_opt.as_ref(),
            None,
            err.to_string(),
        )
        .await;
        return Err(err.to_string());
    }

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let pipe_handle = match spawn_named_pipe_server(pipe_name.clone(), ev_tx) {
        Ok(h) => Arc::new(h),
        Err(err) => {
            remove_session_handshake_for(&state.data_dir, &session_id);
            fail_launch(
                ui_gate_opt.as_ref(),
                &state.guard,
                &state.snapshot,
                &state.fos_source,
                net_opt.as_ref(),
                None,
                err.to_string(),
            )
            .await;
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
        runtime_config_path.as_deref(),
    )
    .await
    {
        Ok(pid) => pid,
        Err(err) => {
            pipe_handle.shutdown();
            remove_session_handshake_for(&state.data_dir, &session_id);
            fail_launch(
                ui_gate_opt.as_ref(),
                &state.guard,
                &state.snapshot,
                &state.fos_source,
                net_opt.as_ref(),
                None,
                err.to_string(),
            )
            .await;
            return Err(err.to_string());
        }
    };

    if let Some(prof) = &selected_profile {
        let _ = profiles::record_profile_launch(&state.data_dir, &prof.id, now_unix_ms());
    }

    {
        let mut active = state.active_pipe.lock().await;
        *active = Some(Arc::clone(&pipe_handle));
    }

    let guard_arc = Arc::clone(&state.guard);
    let snap_arc = Arc::clone(&state.snapshot);
    let pipe_arc = Arc::clone(&state.active_pipe);
    let in_game_arc = Arc::clone(&state.in_game);
    let fos_arc = Arc::clone(&state.fos_source);
    let pipe_handle_bg = Arc::clone(&pipe_handle);
    let session_id_bg = session_id.clone();
    let data_dir = state.data_dir.clone();

    tokio::spawn(async move {
        let mut got_hello = false;
        let hello_deadline = tokio::time::Instant::now() + Duration::from_secs(25);

        let proc_exit_fut = wait_for_process_exit(pid);
        tokio::pin!(proc_exit_fut);

        let (final_state, reason) = loop {
            let next = if !got_hello {
                tokio::select! {
                    ev = ev_rx.recv() => ev,
                    code = &mut proc_exit_fut => {
                        let code_str = code.map(|c| format!("код {c}")).unwrap_or_else(|| "неизвестный код".to_string());
                        break (
                            BridgeConnectionState::Error,
                            format!("FalloutNV.exe (PID {pid}) завершился до подключения MoLo.Core ({code_str})."),
                        );
                    }
                    _ = tokio::time::sleep_until(hello_deadline) => {
                        break (
                            BridgeConnectionState::Error,
                            "Таймаут ожидания CoreHello от MoLo.Core.dll (25 сек)".to_string(),
                        );
                    }
                }
            } else {
                ev_rx.recv().await
            };

            let Some(event) = next else {
                break (
                    if got_hello {
                        BridgeConnectionState::Disconnected
                    } else {
                        BridgeConnectionState::Error
                    },
                    "Канал IPC закрыт".to_string(),
                );
            };

            match event {
                PipeServerEvent::Incoming(IpcEnvelope { message, .. }) => match message {
                    IpcMessage::CoreHello(hello) => {
                        got_hello = true;
                        remove_session_handshake_for(&data_dir, &session_id_bg);
                        guard_arc.lock().await.mark_connected();
                        let hello_ed = EditionWire::from_edition_str(&hello.edition) as u8;
                        fos_arc.set_in_game(true, hello_ed);
                        let _ = fos_arc.refresh_if_due(true).await;
                        if let Some(ref n) = net_opt {
                            n.notify_activity_changed().await;
                        }
                        let rev = {
                            let mut snap = snap_arc.lock().await;
                            snap.state_rev = snap.state_rev.saturating_add(1);
                            snap.state = BridgeConnectionState::Connected;
                            snap.pid = Some(hello.pid);
                            snap.hello = Some(hello.clone());
                            snap.message = Some("Мост MoLo.Core активен".to_string());
                            snap.state_rev
                        };
                        emit_via_gate(ui_gate_opt.as_ref(), "bridge:hello", rev, &hello);
                        emit_via_gate(
                            ui_gate_opt.as_ref(),
                            "bridge:status",
                            rev,
                            &BridgeStatusEvent {
                                state_rev: rev,
                                state: BridgeConnectionState::Connected,
                                pid: Some(hello.pid),
                                message: Some("Мост MoLo.Core активен".to_string()),
                            },
                        );
                    }
                    IpcMessage::Heartbeat(hb) => {
                        let (count, rev) = {
                            let mut snap = snap_arc.lock().await;
                            snap.state_rev = snap.state_rev.saturating_add(1);
                            snap.heartbeat_count = snap.heartbeat_count.saturating_add(1);
                            snap.last_uptime_ms = Some(hb.uptime_ms);
                            (snap.heartbeat_count, snap.state_rev)
                        };
                        emit_via_gate(
                            ui_gate_opt.as_ref(),
                            "bridge:heartbeat",
                            rev,
                            &HeartbeatEvent {
                                state_rev: rev,
                                uptime_ms: hb.uptime_ms,
                                active_modules: hb.active_modules,
                                count,
                            },
                        );
                    }
                    IpcMessage::LogEvent(log_ev) => {
                        let rev = {
                            let mut snap = snap_arc.lock().await;
                            snap.state_rev = snap.state_rev.saturating_add(1);
                            if snap.logs.len() >= MAX_STORED_LOGS {
                                snap.logs.pop_front();
                            }
                            snap.logs.push_back(log_ev.clone());
                            snap.state_rev
                        };
                        emit_via_gate(ui_gate_opt.as_ref(), "bridge:log", rev, &log_ev);
                    }
                    IpcMessage::Pong(_) | IpcMessage::Ping(_) => {}
                    IpcMessage::CoreShutdown(bye) => {
                        break (
                            BridgeConnectionState::Disconnected,
                            format!("Игра завершена ({})", bye.reason),
                        );
                    }
                },
                PipeServerEvent::Disconnected(reason) => {
                    let st = if got_hello {
                        BridgeConnectionState::Disconnected
                    } else {
                        BridgeConnectionState::Error
                    };
                    break (st, reason);
                }
            }
        };

        in_game_arc.store(false, Ordering::Release);
        fos_arc.set_in_game(false, 0);
        if let Some(ref n) = net_opt {
            n.notify_activity_changed().await;
        }
        remove_session_handshake_for(&data_dir, &session_id_bg);
        {
            let mut active = pipe_arc.lock().await;
            if active
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &pipe_handle_bg))
            {
                if let Some(h) = active.take() {
                    h.shutdown();
                }
            } else {
                pipe_handle_bg.shutdown();
            }
        }

        let rev = {
            let mut snap = snap_arc.lock().await;
            snap.state_rev = snap.state_rev.saturating_add(1);
            snap.state = final_state;
            snap.pid = None;
            snap.message = Some(reason.clone());
            snap.state_rev
        };
        {
            let mut guard = guard_arc.lock().await;
            if final_state == BridgeConnectionState::Disconnected {
                guard.mark_disconnected();
            } else {
                guard.mark_failed();
            }
        }
        emit_via_gate(
            ui_gate_opt.as_ref(),
            "bridge:status",
            rev,
            &BridgeStatusEvent {
                state_rev: rev,
                state: final_state,
                pid: None,
                message: Some(reason),
            },
        );
    });

    Ok(LaunchResult {
        session_id,
        pid,
        mode,
    })
}

#[tauri::command]
pub async fn ping_engine(state: State<'_, AppState>) -> Result<PingResult, String> {
    {
        let guard = state.guard.lock().await;
        if guard.state != BridgeConnectionState::Connected {
            return Err("Движок не подключён".to_string());
        }
    }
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

    let rev = {
        let mut snap = state.snapshot.lock().await;
        snap.state_rev = snap.state_rev.saturating_add(1);
        snap.state_rev
    };
    let res = PingResult {
        nonce: pong.nonce.clone(),
        rtt_ms,
        core_uptime_ms: pong.core_uptime_ms,
    };
    emit_via_gate(
        state.ui_gate.get(),
        "bridge:pong",
        rev,
        &PongEvent {
            state_rev: rev,
            nonce: res.nonce.clone(),
            rtt_ms: res.rtt_ms,
            core_uptime_ms: res.core_uptime_ms,
        },
    );
    Ok(res)
}

#[tauri::command]
pub async fn list_installation_plugins(
    installation_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<PluginEntry>, String> {
    let inst = {
        let cached = state.installations_cache.lock().await;
        cached.iter().find(|i| i.id == installation_id).cloned()
    };
    let inst = match inst {
        Some(found) => found,
        None => {
            let cfg = {
                let _lock = state
                    .config_mu
                    .lock()
                    .map_err(|_| "Внутренняя блокировка конфигурации повреждена".to_string())?;
                load_config(&state.data_dir).map_err(|e| e.to_string())?
            };
            let all = discover_all(&cfg.custom_paths);
            *state.installations_cache.lock().await = all.clone();
            all.into_iter()
                .find(|i| i.id == installation_id)
                .ok_or_else(|| format!("Установка {installation_id} не найдена"))?
        }
    };
    let ptxt = default_plugins_txt_path();
    list_plugins_for_dir(std::path::Path::new(&inst.install_path), ptxt.as_deref())
        .map_err(|e| e.to_string())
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
