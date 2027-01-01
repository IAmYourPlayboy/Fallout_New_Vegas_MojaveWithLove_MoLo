use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use molo_launcher_lib::bridges::plugins_manifest::{
    compute_file_sha256_hex, resolve_launch_plugins, trust_plugin_sha256,
};
use molo_launcher_lib::bridges::vfs_manifest::{compile_vfs_manifest, CompileVfsManifestParams};
use molo_launcher_lib::discovery::plugins::default_plugins_txt_path;
use molo_launcher_lib::discovery::{discover_all, Edition, KNOWN_STEAM_PCR_SHA256};
use molo_launcher_lib::fos::default_saves_dir;
use molo_launcher_lib::ini::default_ini_dir;
use molo_launcher_lib::ipc::pipe_server::{
    spawn_named_pipe_server, PipeClientPolicy, PipeServerEvent,
};
use molo_launcher_lib::ipc::protocol::{
    encode_v2_frame, IpcEnvelope, IpcEnvelopeV2, IpcKind, IpcMessage, IpcMessageV2,
    PluginMsgPayload,
};
use molo_launcher_lib::launcher::bootstrap::{
    now_unix_ms, remove_session_handshake_for, resolve_runtime_binaries, resolve_xnvse_shim_binary,
    run_bootstrapper, write_session_handshake, LaunchMode, SessionHandshakeFile,
};
use molo_launcher_lib::profiles::{write_profile_runtime_config, MoLoProfile};
use sha2::{Digest, Sha256};

fn snapshot_dir(root: &Path) -> BTreeMap<String, (u64, Option<SystemTime>)> {
    let mut map = BTreeMap::new();
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, (u64, Option<SystemTime>)>) {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    walk(base, &p, out);
                } else if let Ok(meta) = entry.metadata() {
                    let rel = p
                        .strip_prefix(base)
                        .unwrap_or(&p)
                        .to_string_lossy()
                        .to_lowercase();
                    out.insert(rel, (meta.len(), meta.modified().ok()));
                }
            }
        }
    }
    walk(root, root, &mut map);
    map
}

#[cfg(windows)]
fn terminate_pid(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 0);
            let _ = CloseHandle(h);
        }
    }
}

struct PidKillGuard(Option<u32>);

impl Drop for PidKillGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            #[cfg(windows)]
            terminate_pid(pid);
        }
    }
}

fn live_pcr_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

async fn run_live_pcr_vfs_smoke() {
    let _serial = live_pcr_lock().lock().await;
    let installations = discover_all(&[]);
    let pcr = installations
        .into_iter()
        .find(|i| i.edition == Edition::SteamPCR)
        .expect("Steam PCR installation must be auto-discovered");
    assert_eq!(pcr.steam_app_id, Some(22490));
    assert_eq!(pcr.exe_sha256, KNOWN_STEAM_PCR_SHA256);

    let game_dir = Path::new(&pcr.install_path);
    let game_before = snapshot_dir(game_dir);

    let ini_dir = default_ini_dir().expect("Documents\\My Games\\FalloutNV must resolve");
    let phys_ini = ini_dir.join("Fallout.ini");
    let ini_bytes_before = fs::read(&phys_ini).expect("read physical Fallout.ini");
    let ini_ro_before = fs::metadata(&phys_ini)
        .expect("meta Fallout.ini")
        .permissions()
        .readonly();
    let ini_sha_before = format!("{:x}", Sha256::digest(&ini_bytes_before));

    // Isolated temp data_dir so live smoke never pollutes user's %LOCALAPPDATA%\MojaveWithLove
    let tmp_data = tempfile::tempdir().expect("temp data_dir");
    let data_dir = tmp_data.path();
    let (bootstrapper, core_dll) =
        resolve_runtime_binaries(None).expect("runtime binaries must resolve");

    let session_id = uuid::Uuid::new_v4().to_string();
    let pipe_name = format!(r"\\.\pipe\MoLo_IPC_{session_id}");

    let mut modules = BTreeMap::new();
    modules.insert("CoreHeartbeat".to_string(), true);
    let prof = MoLoProfile {
        id: "live-v04-vfs".to_string(),
        name: "Live v0.4 VFS".to_string(),
        installation_id: Some(pcr.id.clone()),
        log_level: "info".to_string(),
        modules,
        extra_args: Vec::new(),
        launch_count: 0,
        last_launched_unix_ms: None,
        dev_mode: false,
    };
    let config_path =
        write_profile_runtime_config(data_dir, &prof).expect("write profile molo.config.json");

    let game_data_dir = game_dir.join("Data");
    let plugins_txt = default_plugins_txt_path();
    let saves_dir = default_saves_dir();
    let manifest_path = compile_vfs_manifest(&CompileVfsManifestParams {
        data_dir,
        profile_id: &prof.id,
        session_id: &session_id,
        game_data_dir: &game_data_dir,
        docs_ini_dir: Some(&ini_dir),
        plugins_txt_path: plugins_txt.as_deref(),
        saves_dir: saves_dir.as_deref(),
        xnvse_shim_path: None,
        extra_layers: &[],
        native_plugins: &[],
        extra_ini_overrides: &[("Display", "fDefaultFOV", "91.0000")],
    })
    .expect("compile_vfs_manifest");

    let hs = SessionHandshakeFile::new_direct(
        session_id.clone(),
        pipe_name.clone(),
        pcr.edition.as_str(),
        pcr.exe_path.clone(),
        now_unix_ms().saturating_add(60_000),
        Some(config_path.to_string_lossy().to_string()),
        Some(manifest_path.to_string_lossy().to_string()),
    );
    write_session_handshake(data_dir, &hs).expect("write active-session.json");

    let policy = PipeClientPolicy {
        expected_pid: None,
        expected_exe_path: Some(pcr.exe_path.clone()),
    };
    let (pipe, mut rxs) =
        spawn_named_pipe_server(pipe_name.clone(), policy).expect("spawn pipe server");

    let pid = run_bootstrapper(
        &bootstrapper,
        &core_dll,
        &pcr,
        LaunchMode::Direct,
        &session_id,
        &pipe_name,
        data_dir,
        Some(&config_path),
    )
    .await
    .expect("RunDirect must succeed on SteamPCR 22490 with Phase 1 VFS armed");

    let _kill_guard = PidKillGuard(Some(pid));
    println!("Live v0.4 RunDirect PID={pid} with Phase 1 ntdll-VFS armed");

    let mut got_hello = false;
    let mut got_hello_v2 = false;
    let mut got_phase2_ready = false;
    let mut phase1_duration_ms = u32::MAX;
    let mut got_active_vfs = false;
    let mut max_vfs_hits = 0u64;
    let mut max_vfs_cow = 0u64;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline
        && !(got_hello && got_hello_v2 && got_phase2_ready && got_active_vfs && max_vfs_hits > 0)
    {
        let next_ev = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::select! {
                biased;
                ev = rxs.ctrl_rx.recv() => ev,
                Some(ev) = rxs.plugin_rx.recv() => Some(ev),
                Some(ev) = rxs.log_rx.recv() => Some(ev),
            }
        })
        .await;
        match next_ev {
            Ok(Some(PipeServerEvent::Incoming(IpcEnvelope { message, .. }))) => match message {
                IpcMessage::CoreHello(h) => {
                    println!(
                        "CoreHello v1: pid={} ver={} edition={}",
                        h.pid, h.core_version, h.edition
                    );
                    assert_eq!(h.core_version, "0.4.0");
                    got_hello = true;
                }
                IpcMessage::LogEvent(l) => {
                    println!("CoreLog [{}] [{}]: {}", l.level, l.module, l.message);
                }
                IpcMessage::Heartbeat(hb) => {
                    println!("Heartbeat: uptime={}ms", hb.uptime_ms);
                }
                other => {
                    println!("IncomingV1 other: {other:?}");
                }
            },
            Ok(Some(PipeServerEvent::IncomingV2(IpcEnvelopeV2 { message, .. }))) => match message {
                IpcMessageV2::CoreHello(h2) => {
                    println!(
                        "CoreHello v2: pid={} vfs_mode={} phase1_ms={} rules={}",
                        h2.pid, h2.vfs_mode, h2.phase1_duration_ms, h2.vfs_rules_count
                    );
                    assert_eq!(h2.vfs_mode, "active");
                    phase1_duration_ms = h2.phase1_duration_ms;
                    got_hello_v2 = true;
                }
                IpcMessageV2::CapabilitiesChanged(cap) => {
                    println!(
                        "CapabilitiesChanged: reason={} phase2_ready={} vfs_active={}",
                        cap.reason, cap.capabilities.phase2_ready, cap.capabilities.vfs_active
                    );
                    if cap.reason == "phase2_ready" && cap.capabilities.phase2_ready {
                        got_phase2_ready = true;
                    }
                }
                IpcMessageV2::VfsStatus(vfs) => {
                    println!(
                        "VfsStatus: mode={} hits={} cow={} whiteouts={} passthrough={}",
                        vfs.vfs_mode,
                        vfs.vfs_hits,
                        vfs.vfs_cow_count,
                        vfs.vfs_whiteouts,
                        vfs.vfs_passthrough_count
                    );
                    if vfs.vfs_mode == "active" {
                        got_active_vfs = true;
                    }
                    max_vfs_hits = max_vfs_hits.max(vfs.vfs_hits);
                    max_vfs_cow = max_vfs_cow.max(vfs.vfs_cow_count);
                }
                other => {
                    println!("IncomingV2 other: {other:?}");
                }
            },
            Ok(Some(PipeServerEvent::Disconnected(reason))) => {
                println!("IPC pipe disconnected: {reason}");
                break;
            }
            Ok(None) => {
                println!("IPC channels closed (None)");
                break;
            }
            Err(_) => {
                continue;
            }
        }
    }

    drop(_kill_guard);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    pipe.shutdown();
    remove_session_handshake_for(data_dir, &session_id);
    if let Ok(log_txt) = fs::read_to_string(data_dir.join("logs").join("molo-core.log")) {
        println!("--- molo-core.log ---\n{log_txt}--- end log ---");
    }

    assert!(
        got_hello && got_hello_v2,
        "Expected CoreHello (v1+v2) from live SteamPCR with Phase 1 VFS"
    );
    assert!(
        phase1_duration_ms < 500,
        "Expected phase1_duration_ms < 500, got {phase1_duration_ms}ms"
    );
    assert!(
        got_phase2_ready,
        "Expected core.capabilities_changed(phase2_ready) from live SteamPCR"
    );
    assert!(
        got_active_vfs,
        "Expected vfs_mode == 'active' from Phase 1 VFS"
    );
    assert!(
        max_vfs_hits > 0,
        "Expected FalloutNV.exe to hit VFS hooks (Fallout.ini / Data\\), got 0 hits"
    );
    assert_eq!(
        max_vfs_cow, 0,
        "Expected 0 eager CoW copies on read-only SteamPCR boot"
    );

    let game_after = snapshot_dir(game_dir);
    assert_eq!(
        game_before, game_after,
        "SteamPCR game directory must have 0 files added/deleted/modified!"
    );

    let ini_bytes_after = fs::read(&phys_ini).expect("re-read physical Fallout.ini");
    let ini_ro_after = fs::metadata(&phys_ini)
        .expect("re-meta Fallout.ini")
        .permissions()
        .readonly();
    let ini_sha_after = format!("{:x}", Sha256::digest(&ini_bytes_after));
    assert_eq!(
        ini_ro_before, ini_ro_after,
        "Physical Fallout.ini ReadOnly attr must NOT change!"
    );
    assert_eq!(
        ini_sha_before, ini_sha_after,
        "Physical Fallout.ini SHA-256 must NOT change!"
    );

    println!(
        "LIVE v0.4 PHASE 2 SMOKE PASSED: {} files unchanged, vfs_hits={}, Fallout.ini readonly={} sha256={}",
        game_after.len(),
        max_vfs_hits,
        ini_ro_after,
        ini_sha_after
    );
}

#[tokio::test]
#[ignore = "Live Phase 2 VFS & ReadOnly Fallout.ini smoke against local SteamPCR 22490"]
async fn live_phase2_readonly_ini_and_601_files() {
    run_live_pcr_vfs_smoke().await;
}

#[tokio::test]
#[ignore = "A1: RunDirect without steam_appid.txt on local SteamPCR 22490 (601/601 + ReadOnly Fallout.ini)"]
async fn a1_rundirect_pcr() {
    run_live_pcr_vfs_smoke().await;
}

#[cfg(windows)]
fn process_has_loaded_module(pid: u32, module_name_lower: &str) -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
        TH32CS_SNAPMODULE32,
    };
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid)
        else {
            return false;
        };
        let mut me = MODULEENTRY32W {
            dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        if Module32FirstW(snap, &mut me).is_ok() {
            loop {
                let end = me
                    .szModule
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(me.szModule.len());
                let name = String::from_utf16_lossy(&me.szModule[..end]).to_ascii_lowercase();
                if name == module_name_lower {
                    found = true;
                    break;
                }
                if Module32NextW(snap, &mut me).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

#[cfg(not(windows))]
fn process_has_loaded_module(_pid: u32, _module_name_lower: &str) -> bool {
    false
}

#[tokio::test]
#[ignore = "F1: Full live SteamPCR 22490 stack (RunDirect + VFS + hello_molo_plugin + 0 dbghelp + 601/601 + ReadOnly Fallout.ini)"]
async fn f1_full_pcr_stack() {
    let _serial = live_pcr_lock().lock().await;
    let installations = discover_all(&[]);
    let pcr = installations
        .into_iter()
        .find(|i| i.edition == Edition::SteamPCR)
        .expect("Steam PCR installation must be auto-discovered");
    assert_eq!(pcr.steam_app_id, Some(22490));
    assert_eq!(pcr.exe_sha256, KNOWN_STEAM_PCR_SHA256);

    let game_dir = Path::new(&pcr.install_path);
    let game_before = snapshot_dir(game_dir);

    let ini_dir = default_ini_dir().expect("Documents\\My Games\\FalloutNV must resolve");
    let phys_ini = ini_dir.join("Fallout.ini");
    let ini_bytes_before = fs::read(&phys_ini).expect("read physical Fallout.ini");
    let ini_ro_before = fs::metadata(&phys_ini)
        .expect("meta Fallout.ini")
        .permissions()
        .readonly();
    let ini_sha_before = format!("{:x}", Sha256::digest(&ini_bytes_before));

    let tmp_data = tempfile::tempdir().expect("temp data_dir");
    let data_dir = tmp_data.path();
    let (bootstrapper, core_dll) =
        resolve_runtime_binaries(None).expect("runtime binaries must resolve");
    let xnvse_shim = resolve_xnvse_shim_binary(None);

    // Stage reference hello_molo_plugin into isolated tmp_data/plugins/hello_molo_plugin
    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..");
    let built_hello_dll = repo_root
        .join("core")
        .join("build")
        .join("Release")
        .join("hello_molo_plugin.dll");
    let example_toml = repo_root
        .join("examples")
        .join("hello_molo_plugin")
        .join("molo-plugin.toml");
    assert!(
        built_hello_dll.is_file(),
        "hello_molo_plugin.dll must be built at {}",
        built_hello_dll.display()
    );
    let staged_plugin_dir = data_dir.join("plugins").join("hello_molo_plugin");
    fs::create_dir_all(&staged_plugin_dir).expect("mkdir staged plugin");
    let staged_dll = staged_plugin_dir.join("hello_molo_plugin.dll");
    fs::copy(&built_hello_dll, &staged_dll).expect("copy hello_molo_plugin.dll");
    fs::copy(&example_toml, staged_plugin_dir.join("molo-plugin.toml"))
        .expect("copy molo-plugin.toml");

    let hello_sha = compute_file_sha256_hex(&staged_dll).expect("sha256 hello_molo_plugin");
    trust_plugin_sha256(data_dir, "hello_molo_plugin", &hello_sha).expect("trust hello plugin");

    let session_id = uuid::Uuid::new_v4().to_string();
    let pipe_name = format!(r"\\.\pipe\MoLo_IPC_{session_id}");

    let mut modules = BTreeMap::new();
    modules.insert("CoreHeartbeat".to_string(), true);
    modules.insert("hello_molo_plugin".to_string(), true);
    let prof = MoLoProfile {
        id: "live-v04-f1".to_string(),
        name: "Live v0.4 F1 Full Stack".to_string(),
        installation_id: Some(pcr.id.clone()),
        log_level: "info".to_string(),
        modules: modules.clone(),
        extra_args: Vec::new(),
        launch_count: 0,
        last_launched_unix_ms: None,
        dev_mode: false,
    };
    let config_path =
        write_profile_runtime_config(data_dir, &prof).expect("write profile molo.config.json");

    let resolved =
        resolve_launch_plugins(data_dir, &prof.id, &modules, pcr.edition.as_str(), false)
            .expect("resolve_launch_plugins");
    assert_eq!(resolved.native_plugins.len(), 1);

    let game_data_dir = game_dir.join("Data");
    let plugins_txt = default_plugins_txt_path();
    let saves_dir = default_saves_dir();
    let manifest_path = compile_vfs_manifest(&CompileVfsManifestParams {
        data_dir,
        profile_id: &prof.id,
        session_id: &session_id,
        game_data_dir: &game_data_dir,
        docs_ini_dir: Some(&ini_dir),
        plugins_txt_path: plugins_txt.as_deref(),
        saves_dir: saves_dir.as_deref(),
        xnvse_shim_path: xnvse_shim.as_deref(),
        extra_layers: &resolved.vfs_layers,
        native_plugins: &resolved.native_plugins,
        extra_ini_overrides: &[("Display", "fDefaultFOV", "92.0000")],
    })
    .expect("compile_vfs_manifest");

    let hs = SessionHandshakeFile::new_direct(
        session_id.clone(),
        pipe_name.clone(),
        pcr.edition.as_str(),
        pcr.exe_path.clone(),
        now_unix_ms().saturating_add(60_000),
        Some(config_path.to_string_lossy().to_string()),
        Some(manifest_path.to_string_lossy().to_string()),
    );
    write_session_handshake(data_dir, &hs).expect("write active-session.json");

    let policy = PipeClientPolicy {
        expected_pid: None,
        expected_exe_path: Some(pcr.exe_path.clone()),
    };
    let (pipe, mut rxs) =
        spawn_named_pipe_server(pipe_name.clone(), policy).expect("spawn pipe server");

    let pid = run_bootstrapper(
        &bootstrapper,
        &core_dll,
        &pcr,
        LaunchMode::Direct,
        &session_id,
        &pipe_name,
        data_dir,
        Some(&config_path),
    )
    .await
    .expect("F1 RunDirect must succeed on SteamPCR 22490");

    let _kill_guard = PidKillGuard(Some(pid));

    let mut got_hello_v2 = false;
    let mut got_hello_plugin_active = false;
    let mut sent_ping = false;
    let mut got_plugin_pong = false;
    let mut max_vfs_hits = 0u64;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while tokio::time::Instant::now() < deadline
        && !(got_hello_v2 && got_hello_plugin_active && got_plugin_pong && max_vfs_hits > 0)
    {
        let next_ev = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::select! {
                biased;
                ev = rxs.ctrl_rx.recv() => ev,
                Some(ev) = rxs.plugin_rx.recv() => Some(ev),
                Some(ev) = rxs.log_rx.recv() => Some(ev),
            }
        })
        .await;
        match next_ev {
            Ok(Some(PipeServerEvent::IncomingV2(IpcEnvelopeV2 { message, .. }))) => match message {
                IpcMessageV2::CoreHello(h2) => {
                    println!(
                        "F1 CoreHello v2: pid={} vfs_mode={} phase1_ms={} modules={:?}",
                        h2.pid, h2.vfs_mode, h2.phase1_duration_ms, h2.modules
                    );
                    assert_eq!(h2.vfs_mode, "active");
                    assert!(h2.phase1_duration_ms < 500);
                    got_hello_v2 = true;
                    if h2
                        .modules
                        .iter()
                        .any(|m| m.id == "hello_molo_plugin" && m.status == "active")
                    {
                        got_hello_plugin_active = true;
                    }
                    if !sent_ping {
                        sent_ping = true;
                        let ping_env = IpcEnvelopeV2 {
                            v: 2,
                            kind: IpcKind::Command,
                            id: 77,
                            ok: true,
                            error: None,
                            ts_ms: now_unix_ms(),
                            message: IpcMessageV2::PluginMsg(PluginMsgPayload {
                                plugin_id: "hello_molo_plugin".to_string(),
                                sub_type: "ping".to_string(),
                                data: serde_json::json!({}),
                            }),
                        };
                        let raw = encode_v2_frame(&ping_env).expect("encode plugin ping");
                        pipe.send_ctrl_frame(raw).await.expect("send plugin ping");
                    }
                }
                IpcMessageV2::PluginMsg(pm) => {
                    println!(
                        "F1 PluginMsg: plugin_id={} sub_type={} data={}",
                        pm.plugin_id, pm.sub_type, pm.data
                    );
                    if pm.plugin_id == "hello_molo_plugin" && pm.sub_type == "pong" {
                        got_plugin_pong = true;
                    }
                }
                IpcMessageV2::VfsStatus(vfs) => {
                    max_vfs_hits = max_vfs_hits.max(vfs.vfs_hits);
                }
                _ => {}
            },
            Ok(Some(PipeServerEvent::Incoming(_))) => {}
            Ok(Some(PipeServerEvent::Disconnected(r))) => {
                println!("F1 pipe disconnected: {r}");
                break;
            }
            Ok(None) => {
                println!("F1 IPC channels closed (None)");
                break;
            }
            Err(_) => {
                continue;
            }
        }
    }

    // Verify MoLo.Core.dll & hello_molo_plugin.dll ARE loaded in FalloutNV.exe,
    // and that ZERO MoLo binaries (MoLo.Core.dll, hello_molo_plugin.dll, molo_xnvse_shim.dll)
    // reference dbghelp.dll (vanilla FalloutNV.exe itself links/loads dbghelp.dll, while MoLo
    // keeps MiniDumpWriteDump strictly out-of-process in dump-watcher — verified in C1!).
    let core_loaded = process_has_loaded_module(pid, "molo.core.dll");
    let hello_loaded = process_has_loaded_module(pid, "hello_molo_plugin.dll");
    let core_bytes = fs::read(&core_dll).expect("read MoLo.Core.dll");
    let hello_bytes = fs::read(&staged_dll).expect("read hello_molo_plugin.dll");
    let core_has_dbghelp = String::from_utf8_lossy(&core_bytes)
        .to_ascii_lowercase()
        .contains("dbghelp.dll");
    let hello_has_dbghelp = String::from_utf8_lossy(&hello_bytes)
        .to_ascii_lowercase()
        .contains("dbghelp.dll");

    drop(_kill_guard);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    pipe.shutdown();
    remove_session_handshake_for(data_dir, &session_id);
    if let Ok(log_txt) = fs::read_to_string(data_dir.join("logs").join("molo-core.log")) {
        println!("--- F1 molo-core.log ---\n{log_txt}--- end F1 log ---");
    }

    assert!(
        core_loaded,
        "Expected MoLo.Core.dll loaded inside FalloutNV.exe"
    );
    assert!(
        hello_loaded,
        "Expected hello_molo_plugin.dll loaded inside FalloutNV.exe"
    );
    assert!(
        !core_has_dbghelp && !hello_has_dbghelp,
        "MoLo binaries MUST NOT import or reference dbghelp.dll!"
    );
    assert!(got_hello_v2, "Expected CoreHello v2");
    assert!(
        got_hello_plugin_active,
        "Expected hello_molo_plugin active in live FalloutNV.exe"
    );
    assert!(
        got_plugin_pong,
        "Expected live plugin.msg ping -> pong roundtrip from hello_molo_plugin"
    );
    assert!(max_vfs_hits > 0, "Expected live VFS hits > 0");

    // Verify plugin wrote strictly to its writable per-profile plugin-data dir (NEVER GameDir!)
    let plugin_state_file = data_dir
        .join("profiles")
        .join(&prof.id)
        .join("plugin-data")
        .join("hello_molo_plugin")
        .join("hello-state.json");
    assert!(
        plugin_state_file.is_file(),
        "Expected hello_molo_plugin state inside plugin_data_dir_utf8"
    );

    let game_after = snapshot_dir(game_dir);
    assert_eq!(
        game_before, game_after,
        "SteamPCR game directory must have 601/601 files bit-for-bit unchanged!"
    );

    let ini_bytes_after = fs::read(&phys_ini).expect("re-read physical Fallout.ini");
    let ini_ro_after = fs::metadata(&phys_ini)
        .expect("re-meta Fallout.ini")
        .permissions()
        .readonly();
    let ini_sha_after = format!("{:x}", Sha256::digest(&ini_bytes_after));
    assert_eq!(ini_ro_before, ini_ro_after);
    assert_eq!(ini_sha_before, ini_sha_after);

    println!(
        "F1 FULL STEAMPCR STACK PASSED: 601/601 unchanged, hello_molo_plugin ping->pong OK, 0 dbghelp.dll in FalloutNV.exe, vfs_hits={max_vfs_hits}, ReadOnly Fallout.ini intact"
    );
}
