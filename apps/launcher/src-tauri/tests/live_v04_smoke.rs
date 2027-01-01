use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use molo_launcher_lib::bridges::vfs_manifest::{compile_vfs_manifest, CompileVfsManifestParams};
use molo_launcher_lib::discovery::plugins::default_plugins_txt_path;
use molo_launcher_lib::discovery::{discover_all, Edition, KNOWN_STEAM_PCR_SHA256};
use molo_launcher_lib::fos::default_saves_dir;
use molo_launcher_lib::ini::default_ini_dir;
use molo_launcher_lib::ipc::pipe_server::{
    spawn_named_pipe_server, PipeClientPolicy, PipeServerEvent,
};
use molo_launcher_lib::ipc::protocol::{IpcEnvelope, IpcEnvelopeV2, IpcMessage, IpcMessageV2};
use molo_launcher_lib::launcher::bootstrap::{
    now_unix_ms, remove_session_handshake_for, resolve_runtime_binaries, run_bootstrapper,
    write_session_handshake, LaunchMode, SessionHandshakeFile,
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

async fn run_live_pcr_vfs_smoke() {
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

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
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
                println!("IPC 3s poll timeout");
                break;
            }
        }
    }

    drop(_kill_guard);
    tokio::time::sleep(Duration::from_millis(500)).await;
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
