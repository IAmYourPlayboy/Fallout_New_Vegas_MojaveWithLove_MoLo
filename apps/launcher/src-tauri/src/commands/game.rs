use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use molo_net_proto::EditionWire;
use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use tokio::sync::Mutex;

use crate::bridges::activity_source::IpcBridgeActivitySource;
use crate::bridges::plugins_manifest::resolve_launch_plugins;
use crate::bridges::vfs_manifest::{compile_vfs_manifest, CompileVfsManifestParams};
use crate::config::{load_config, normalize_windows_path_key, save_config};
use crate::discovery::plugins::default_plugins_txt_path;
use crate::discovery::{
    discover_all, inspect_installation, list_plugins_for_dir, Edition, GameInstallation,
    PluginEntry,
};
use crate::fos::{default_saves_dir, FosActivitySource};
use crate::ini::default_ini_dir;
use crate::ipc::pipe_server::{
    spawn_named_pipe_server, PipeClientPolicy, PipeEventReceivers, PipeServerEvent,
};
use crate::ipc::protocol::{
    encode_v2_frame, CoreHelloPayload, IpcEnvelope, IpcEnvelopeV2, IpcKind, IpcLimitsPayload,
    IpcMessage, IpcMessageV2, LauncherWelcomePayload, LogEventPayload,
};
use crate::launcher::bootstrap::{
    check_steam_active_process, find_process_by_exact_path, now_unix_ms,
    remove_session_handshake_for, resolve_runtime_binaries, resolve_xnvse_shim_binary,
    run_bootstrapper, select_launch_mode, spawn_named_dump_watcher, wait_for_process_exit,
    write_session_handshake, BridgeConnectionState, BridgeSnapshot, LaunchGuard, LaunchMode,
    LaunchResult, PingResult, SessionHandshakeFile,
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

#[derive(Debug, Clone, Serialize)]
struct RevPayload<'a, T: Serialize> {
    state_rev: u64,
    #[serde(flatten)]
    inner: &'a T,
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

fn emit_rev_via_gate<T: Serialize>(
    ui_gate: Option<&UiGateHandle>,
    event_name: &'static str,
    state_rev: u64,
    payload: &T,
) {
    emit_via_gate(
        ui_gate,
        event_name,
        state_rev,
        &RevPayload {
            state_rev,
            inner: payload,
        },
    );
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
    bridge_activity: &Arc<IpcBridgeActivitySource<FosActivitySource>>,
    net: Option<&NetHandle>,
    pid: Option<u32>,
    message: String,
) {
    bridge_activity.clear_ipc_session();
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

    if matches!(inst.edition, Edition::SteamPCR | Edition::SteamWW) {
        if let Err(err) = check_steam_active_process() {
            return Err(err.to_string());
        }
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
                &state.bridge_activity,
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
                &state.bridge_activity,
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
                    &state.bridge_activity,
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

    let active_profile_id = selected_profile
        .as_ref()
        .map(|p| p.id.as_str())
        .unwrap_or("default");
    let active_dev_mode = selected_profile.as_ref().is_some_and(|p| p.dev_mode);
    let enabled_modules = selected_profile
        .as_ref()
        .map(|p| p.modules.clone())
        .unwrap_or_default();
    let resolved_plugins = match resolve_launch_plugins(
        &state.data_dir,
        active_profile_id,
        &enabled_modules,
        inst.edition.as_str(),
        active_dev_mode,
    ) {
        Ok(res) => res,
        Err(err) => {
            fail_launch(
                ui_gate_opt.as_ref(),
                &state.guard,
                &state.snapshot,
                &state.fos_source,
                &state.bridge_activity,
                net_opt.as_ref(),
                None,
                err.to_string(),
            )
            .await;
            return Err(err.to_string());
        }
    };
    let game_data_dir = PathBuf::from(&inst.install_path).join("Data");
    let docs_ini_dir = default_ini_dir().ok();
    let plugins_txt_path = default_plugins_txt_path();
    let saves_dir = default_saves_dir();
    let xnvse_shim_path = resolve_xnvse_shim_binary(resource_dir.as_deref());
    let vfs_manifest_path = match compile_vfs_manifest(&CompileVfsManifestParams {
        data_dir: &state.data_dir,
        profile_id: active_profile_id,
        session_id: &session_id,
        game_data_dir: &game_data_dir,
        docs_ini_dir: docs_ini_dir.as_deref(),
        plugins_txt_path: plugins_txt_path.as_deref(),
        saves_dir: saves_dir.as_deref(),
        xnvse_shim_path: xnvse_shim_path.as_deref(),
        extra_layers: &resolved_plugins.vfs_layers,
        native_plugins: &resolved_plugins.native_plugins,
        extra_ini_overrides: &[],
    }) {
        Ok(p) => Some(p.to_string_lossy().to_string()),
        Err(err) => {
            fail_launch(
                ui_gate_opt.as_ref(),
                &state.guard,
                &state.snapshot,
                &state.fos_source,
                &state.bridge_activity,
                net_opt.as_ref(),
                None,
                err.to_string(),
            )
            .await;
            return Err(err.to_string());
        }
    };

    let handshake = SessionHandshakeFile::new_direct(
        session_id.clone(),
        pipe_name.clone(),
        inst.edition.as_str(),
        inst.exe_path.clone(),
        now_unix_ms().saturating_add(60_000),
        runtime_config_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        vfs_manifest_path,
    );
    if let Err(err) = write_session_handshake(&state.data_dir, &handshake) {
        fail_launch(
            ui_gate_opt.as_ref(),
            &state.guard,
            &state.snapshot,
            &state.fos_source,
            &state.bridge_activity,
            net_opt.as_ref(),
            None,
            err.to_string(),
        )
        .await;
        return Err(err.to_string());
    }

    let pipe_policy = PipeClientPolicy {
        expected_pid: None,
        expected_exe_path: Some(inst.exe_path.clone()),
    };
    let (pipe_handle, mut ev_rxs) = match spawn_named_pipe_server(pipe_name.clone(), pipe_policy) {
        Ok((h, rxs)) => (Arc::new(h), rxs),
        Err(err) => {
            remove_session_handshake_for(&state.data_dir, &session_id);
            fail_launch(
                ui_gate_opt.as_ref(),
                &state.guard,
                &state.snapshot,
                &state.fos_source,
                &state.bridge_activity,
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
                &state.bridge_activity,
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
    let bridge_activity_arc = Arc::clone(&state.bridge_activity);
    let mut pipe_handle_bg = Arc::clone(&pipe_handle);
    let mut session_id_bg = session_id.clone();
    let data_dir = state.data_dir.clone();
    let inst_bg = inst.clone();
    let bootstrapper_bg = bootstrapper.clone();
    let core_dll_bg = core_dll.clone();
    let runtime_cfg_bg = runtime_config_path.clone();
    let base_handshake = handshake.clone();
    let welcome_profile_id = active_profile_id.to_string();
    let welcome_log_level = selected_profile
        .as_ref()
        .map(|p| p.log_level.clone())
        .unwrap_or_else(|| "info".to_string());
    let welcome_enabled_modules: Vec<String> = {
        let mut mods: Vec<String> = enabled_modules
            .iter()
            .filter_map(|(k, v)| if *v { Some(k.clone()) } else { None })
            .collect();
        if mods.is_empty() {
            mods.push("CoreHeartbeat".to_string());
        }
        mods
    };

    tokio::spawn(async move {
        let mut got_hello = false;
        let mut current_pid = pid;
        let mut relaunch_attempted = false;
        let launch_started = tokio::time::Instant::now();
        let mut hello_deadline = launch_started + Duration::from_secs(25);

        let (final_state, reason) = loop {
            let proc_exit_fut = wait_for_process_exit(current_pid);
            tokio::pin!(proc_exit_fut);

            let early_exit_code: Option<Option<u32>> = loop {
                let next = if !got_hello {
                    tokio::select! {
                        biased;
                        ev = recv_prioritized_pipe_event(&mut ev_rxs) => ev,
                        code = &mut proc_exit_fut => {
                            break Some(code);
                        }
                        _ = tokio::time::sleep_until(hello_deadline) => {
                            break None;
                        }
                    }
                } else {
                    recv_prioritized_pipe_event(&mut ev_rxs).await
                };

                let Some(event) = next else {
                    return_final(
                        if got_hello {
                            BridgeConnectionState::Disconnected
                        } else {
                            BridgeConnectionState::Error
                        },
                        "Канал IPC закрыт".to_string(),
                        &in_game_arc,
                        &fos_arc,
                        &bridge_activity_arc,
                        net_opt.as_ref(),
                        &data_dir,
                        &session_id_bg,
                        &pipe_arc,
                        &pipe_handle_bg,
                        &snap_arc,
                        &guard_arc,
                        ui_gate_opt.as_ref(),
                    )
                    .await;
                    return;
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
                            let (hello_rev, status_rev) = {
                                let mut snap = snap_arc.lock().await;
                                let h_rev = snap.state_rev.saturating_add(1);
                                let s_rev = h_rev.saturating_add(1);
                                snap.state_rev = s_rev;
                                snap.state = BridgeConnectionState::Connected;
                                snap.pid = Some(hello.pid);
                                snap.hello = Some(hello.clone());
                                snap.message = Some("Мост MoLo.Core активен".to_string());
                                (h_rev, s_rev)
                            };
                            emit_rev_via_gate(
                                ui_gate_opt.as_ref(),
                                "bridge:hello",
                                hello_rev,
                                &hello,
                            );
                            emit_via_gate(
                                ui_gate_opt.as_ref(),
                                "bridge:status",
                                status_rev,
                                &BridgeStatusEvent {
                                    state_rev: status_rev,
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
                            emit_rev_via_gate(ui_gate_opt.as_ref(), "bridge:log", rev, &log_ev);
                        }
                        IpcMessage::Pong(_) | IpcMessage::Ping(_) => {}
                        IpcMessage::CoreShutdown(bye) => {
                            return_final(
                                BridgeConnectionState::Disconnected,
                                format!("Игра завершена ({})", bye.reason),
                                &in_game_arc,
                                &fos_arc,
                                &bridge_activity_arc,
                                net_opt.as_ref(),
                                &data_dir,
                                &session_id_bg,
                                &pipe_arc,
                                &pipe_handle_bg,
                                &snap_arc,
                                &guard_arc,
                                ui_gate_opt.as_ref(),
                            )
                            .await;
                            return;
                        }
                    },
                    PipeServerEvent::IncomingV2(IpcEnvelopeV2 { message, .. }) => match message {
                        IpcMessageV2::CoreHello(hello_v2) => {
                            got_hello = true;
                            remove_session_handshake_for(&data_dir, &session_id_bg);
                            guard_arc.lock().await.mark_connected();
                            let hello_ed = EditionWire::from_edition_str(&hello_v2.edition) as u8;
                            fos_arc.set_in_game(true, hello_ed);
                            let _ = fos_arc.refresh_if_due(true).await;
                            if let Some(ref n) = net_opt {
                                n.notify_activity_changed().await;
                            }
                            let compat_hello = CoreHelloPayload {
                                pid: hello_v2.pid,
                                core_version: hello_v2.core_version.clone(),
                                edition: hello_v2.edition.clone(),
                                exe_sha256: hello_v2.exe_sha256.clone(),
                                is_laa_4gb: hello_v2.is_laa_4gb,
                                xnvse_active: hello_v2.capabilities.xnvse_active,
                                modules: hello_v2.modules.clone(),
                            };
                            let (hello_rev, status_rev) = {
                                let mut snap = snap_arc.lock().await;
                                let h_rev = snap.state_rev.saturating_add(1);
                                let s_rev = h_rev.saturating_add(1);
                                snap.state_rev = s_rev;
                                snap.state = BridgeConnectionState::Connected;
                                snap.pid = Some(hello_v2.pid);
                                snap.hello = Some(compat_hello.clone());
                                snap.capabilities = hello_v2.capabilities.clone();
                                snap.plugin_statuses = hello_v2.modules.clone();
                                snap.message = Some("Мост MoLo.Core (IPC v2) активен".to_string());
                                (h_rev, s_rev)
                            };
                            let welcome = IpcEnvelopeV2 {
                                v: 2,
                                kind: IpcKind::Reply,
                                id: 1,
                                ok: true,
                                error: None,
                                ts_ms: now_unix_ms(),
                                message: IpcMessageV2::LauncherWelcome(LauncherWelcomePayload {
                                    negotiated_ipc_version: 2,
                                    profile_id: welcome_profile_id.clone(),
                                    log_level: welcome_log_level.clone(),
                                    enabled_modules: welcome_enabled_modules.clone(),
                                    enabled_capabilities: vec![
                                        "log".to_string(),
                                        "ipc".to_string(),
                                        "pattern_scan".to_string(),
                                    ],
                                    limits: IpcLimitsPayload::default(),
                                }),
                            };
                            if let Ok(raw) = encode_v2_frame(&welcome) {
                                let _ = pipe_handle_bg.send_ctrl_frame(raw).await;
                            }
                            emit_rev_via_gate(
                                ui_gate_opt.as_ref(),
                                "bridge:hello",
                                hello_rev,
                                &compat_hello,
                            );
                            emit_via_gate(
                                ui_gate_opt.as_ref(),
                                "bridge:status",
                                status_rev,
                                &BridgeStatusEvent {
                                    state_rev: status_rev,
                                    state: BridgeConnectionState::Connected,
                                    pid: Some(hello_v2.pid),
                                    message: Some("Мост MoLo.Core (IPC v2) активен".to_string()),
                                },
                            );
                        }
                        IpcMessageV2::CapabilitiesChanged(cap_ev) => {
                            let rev = {
                                let mut snap = snap_arc.lock().await;
                                snap.state_rev = snap.state_rev.saturating_add(1);
                                snap.capabilities = cap_ev.capabilities.clone();
                                snap.state_rev
                            };
                            emit_rev_via_gate(
                                ui_gate_opt.as_ref(),
                                "bridge:capabilities",
                                rev,
                                &cap_ev,
                            );
                        }
                        IpcMessageV2::VfsStatus(vfs) => {
                            let rev = {
                                let mut snap = snap_arc.lock().await;
                                snap.state_rev = snap.state_rev.saturating_add(1);
                                snap.vfs_status = Some(vfs.clone());
                                snap.state_rev
                            };
                            emit_rev_via_gate(ui_gate_opt.as_ref(), "bridge:vfs_status", rev, &vfs);
                        }
                        IpcMessageV2::SaveEvent(sev) => {
                            let rev = {
                                let mut snap = snap_arc.lock().await;
                                snap.state_rev = snap.state_rev.saturating_add(1);
                                if snap.save_events.len() >= 32 {
                                    snap.save_events.pop_front();
                                }
                                snap.save_events.push_back(sev.clone());
                                snap.state_rev
                            };
                            emit_rev_via_gate(ui_gate_opt.as_ref(), "bridge:save_event", rev, &sev);
                        }
                        IpcMessageV2::ModuleStatusChanged(fault)
                        | IpcMessageV2::CoreFault(fault) => {
                            let rev = {
                                let mut snap = snap_arc.lock().await;
                                snap.state_rev = snap.state_rev.saturating_add(1);
                                if snap.faults.len() >= 32 {
                                    snap.faults.pop_front();
                                }
                                snap.faults.push_back(fault.clone());
                                snap.state_rev
                            };
                            emit_rev_via_gate(ui_gate_opt.as_ref(), "bridge:fault", rev, &fault);
                        }
                        IpcMessageV2::LogEvent(log_ev) => {
                            let rev = {
                                let mut snap = snap_arc.lock().await;
                                snap.state_rev = snap.state_rev.saturating_add(1);
                                if snap.logs.len() >= MAX_STORED_LOGS {
                                    snap.logs.pop_front();
                                }
                                snap.logs.push_back(log_ev.clone());
                                snap.state_rev
                            };
                            emit_rev_via_gate(ui_gate_opt.as_ref(), "bridge:log", rev, &log_ev);
                        }
                        IpcMessageV2::CoreShutdown(bye) => {
                            return_final(
                                BridgeConnectionState::Disconnected,
                                format!("Игра завершена ({})", bye.reason),
                                &in_game_arc,
                                &fos_arc,
                                &bridge_activity_arc,
                                net_opt.as_ref(),
                                &data_dir,
                                &session_id_bg,
                                &pipe_arc,
                                &pipe_handle_bg,
                                &snap_arc,
                                &guard_arc,
                                ui_gate_opt.as_ref(),
                            )
                            .await;
                            return;
                        }
                        IpcMessageV2::GameActivity(act) => {
                            bridge_activity_arc.update_from_ipc(act);
                            if let Some(ref n) = net_opt {
                                n.notify_activity_changed().await;
                            }
                        }
                        IpcMessageV2::LauncherWelcome(_)
                        | IpcMessageV2::CorePing(_)
                        | IpcMessageV2::CorePong(_)
                        | IpcMessageV2::PluginMsg(_) => {}
                    },
                    PipeServerEvent::Disconnected(reason) => {
                        let st = if got_hello {
                            BridgeConnectionState::Disconnected
                        } else {
                            BridgeConnectionState::Error
                        };
                        return_final(
                            st,
                            reason,
                            &in_game_arc,
                            &fos_arc,
                            &bridge_activity_arc,
                            net_opt.as_ref(),
                            &data_dir,
                            &session_id_bg,
                            &pipe_arc,
                            &pipe_handle_bg,
                            &snap_arc,
                            &guard_arc,
                            ui_gate_opt.as_ref(),
                        )
                        .await;
                        return;
                    }
                }
            };

            let Some(code) = early_exit_code else {
                break (
                    BridgeConnectionState::Error,
                    "Таймаут ожидания CoreHello от MoLo.Core.dll (25 сек)".to_string(),
                );
            };

            // Automatic relaunch_attach / steam_attach fallback if Direct exited in < 5s before CoreHello
            let is_steam = matches!(inst_bg.edition, Edition::SteamPCR | Edition::SteamWW);
            if !got_hello
                && !relaunch_attempted
                && mode == LaunchMode::Direct
                && is_steam
                && launch_started.elapsed() < Duration::from_secs(5)
            {
                relaunch_attempted = true;
                pipe_handle_bg.shutdown();
                remove_session_handshake_for(&data_dir, &session_id_bg);

                // Keep LaunchGuard in Launching and poll 2.5s for SteamStub self-relaunched FalloutNV.exe
                let mut found_pid = None;
                let poll_end = tokio::time::Instant::now() + Duration::from_millis(2500);
                while tokio::time::Instant::now() < poll_end {
                    let exe_copy = inst_bg.exe_path.clone();
                    let old_pid = current_pid;
                    if let Ok(Some(new_pid)) = tokio::task::spawn_blocking(move || {
                        find_process_by_exact_path(&exe_copy, Some(old_pid))
                    })
                    .await
                    {
                        found_pid = Some(new_pid);
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                }

                let new_sid = uuid::Uuid::new_v4().to_string();
                let new_pipe = format!(r"\\.\pipe\MoLo_IPC_{new_sid}");
                let shm_name = format!(r"Local\MoLo_CrashShm_{new_sid}");
                let req_name = format!(r"Local\MoLo_CrashReq_{new_sid}");
                let done_name = format!(r"Local\MoLo_CrashDone_{new_sid}");
                let dumps_dir = data_dir.join("dumps");

                let (next_mode, next_hs) = if let Some(new_pid) = found_pid {
                    let watcher_pid = match spawn_named_dump_watcher(
                        &bootstrapper_bg,
                        new_pid,
                        &shm_name,
                        &req_name,
                        &done_name,
                        &dumps_dir,
                    )
                    .await
                    {
                        Ok(wpid) => wpid,
                        Err(err) => {
                            let warn_ev = LogEventPayload {
                                level: "warn".to_string(),
                                module: "Launcher".to_string(),
                                message: format!(
                                    "Не удалось запустить dump-watcher при relaunch-attach: {err}"
                                ),
                            };
                            let rev = {
                                let mut snap = snap_arc.lock().await;
                                snap.state_rev = snap.state_rev.saturating_add(1);
                                if snap.logs.len() >= MAX_STORED_LOGS {
                                    snap.logs.pop_front();
                                }
                                snap.logs.push_back(warn_ev.clone());
                                snap.state_rev
                            };
                            emit_rev_via_gate(ui_gate_opt.as_ref(), "bridge:log", rev, &warn_ev);
                            0
                        }
                    };
                    (
                        LaunchMode::RelaunchAttach { pid: new_pid },
                        SessionHandshakeFile::for_relaunch_attach(
                            &base_handshake,
                            &new_sid,
                            &new_pipe,
                            new_pid,
                            watcher_pid,
                            &shm_name,
                            &req_name,
                            &done_name,
                        ),
                    )
                } else {
                    (
                        LaunchMode::SteamAttach,
                        SessionHandshakeFile::for_steam_attach(
                            &base_handshake,
                            &new_sid,
                            &new_pipe,
                            &shm_name,
                            &req_name,
                            &done_name,
                        ),
                    )
                };

                if let Err(err) = write_session_handshake(&data_dir, &next_hs) {
                    break (
                        BridgeConnectionState::Error,
                        format!("Ошибка fallback active-session.json: {err}"),
                    );
                }
                let next_policy = PipeClientPolicy {
                    expected_pid: found_pid,
                    expected_exe_path: Some(inst_bg.exe_path.clone()),
                };
                let (new_pipe_handle, new_rxs) =
                    match spawn_named_pipe_server(new_pipe.clone(), next_policy) {
                        Ok((h, rxs)) => (Arc::new(h), rxs),
                        Err(err) => {
                            remove_session_handshake_for(&data_dir, &new_sid);
                            break (
                                BridgeConnectionState::Error,
                                format!("Ошибка пересоздания IPC pipe: {err}"),
                            );
                        }
                    };
                {
                    let mut active = pipe_arc.lock().await;
                    *active = Some(Arc::clone(&new_pipe_handle));
                }
                match run_bootstrapper(
                    &bootstrapper_bg,
                    &core_dll_bg,
                    &inst_bg,
                    next_mode,
                    &new_sid,
                    &new_pipe,
                    &data_dir,
                    runtime_cfg_bg.as_deref(),
                )
                .await
                {
                    Ok(attached_pid) => {
                        session_id_bg = new_sid;
                        pipe_handle_bg = new_pipe_handle;
                        ev_rxs = new_rxs;
                        current_pid = attached_pid;
                        hello_deadline = tokio::time::Instant::now() + Duration::from_secs(25);
                        continue;
                    }
                    Err(err) => {
                        new_pipe_handle.shutdown();
                        remove_session_handshake_for(&data_dir, &new_sid);
                        break (
                            BridgeConnectionState::Error,
                            format!("Ошибка fallback-подключения ({next_mode:?}): {err}"),
                        );
                    }
                }
            }

            let code_str = code
                .map(|c| format!("код {c}"))
                .unwrap_or_else(|| "неизвестный код".to_string());
            break (
                BridgeConnectionState::Error,
                format!(
                    "FalloutNV.exe (PID {current_pid}) завершился до подключения MoLo.Core ({code_str})."
                ),
            );
        };

        return_final(
            final_state,
            reason,
            &in_game_arc,
            &fos_arc,
            &bridge_activity_arc,
            net_opt.as_ref(),
            &data_dir,
            &session_id_bg,
            &pipe_arc,
            &pipe_handle_bg,
            &snap_arc,
            &guard_arc,
            ui_gate_opt.as_ref(),
        )
        .await;
    });

    Ok(LaunchResult {
        session_id,
        pid,
        mode: mode.as_wire_str().to_string(),
    })
}

async fn recv_prioritized_pipe_event(rxs: &mut PipeEventReceivers) -> Option<PipeServerEvent> {
    tokio::select! {
        biased;
        ev = rxs.ctrl_rx.recv() => ev,
        Some(ev) = rxs.plugin_rx.recv() => Some(ev),
        Some(ev) = rxs.log_rx.recv() => Some(ev),
    }
}

#[allow(clippy::too_many_arguments)]
async fn return_final(
    final_state: BridgeConnectionState,
    reason: String,
    in_game_arc: &Arc<std::sync::atomic::AtomicBool>,
    fos_arc: &Arc<FosActivitySource>,
    bridge_activity: &Arc<IpcBridgeActivitySource<FosActivitySource>>,
    net_opt: Option<&NetHandle>,
    data_dir: &std::path::Path,
    session_id_bg: &str,
    pipe_arc: &Arc<Mutex<Option<Arc<crate::ipc::pipe_server::PipeSessionHandle>>>>,
    pipe_handle_bg: &Arc<crate::ipc::pipe_server::PipeSessionHandle>,
    snap_arc: &Arc<Mutex<BridgeSnapshot>>,
    guard_arc: &Arc<Mutex<LaunchGuard>>,
    ui_gate_opt: Option<&UiGateHandle>,
) {
    bridge_activity.clear_ipc_session();
    in_game_arc.store(false, Ordering::Release);
    fos_arc.set_in_game(false, 0);
    if let Some(n) = net_opt {
        n.notify_activity_changed().await;
    }
    remove_session_handshake_for(data_dir, session_id_bg);
    {
        let mut active = pipe_arc.lock().await;
        if active
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, pipe_handle_bg))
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
        ui_gate_opt,
        "bridge:status",
        rev,
        &BridgeStatusEvent {
            state_rev: rev,
            state: final_state,
            pid: None,
            message: Some(reason),
        },
    );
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
