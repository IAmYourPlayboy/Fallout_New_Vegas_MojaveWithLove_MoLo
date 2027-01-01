use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use molo_launcher_lib::config::default_data_dir;
use molo_launcher_lib::discovery::{discover_all, Edition, KNOWN_STEAM_PCR_SHA256};
use molo_launcher_lib::ipc::pipe_server::{
    spawn_named_pipe_server, PipeClientPolicy, PipeServerEvent,
};
use molo_launcher_lib::ipc::protocol::{IpcEnvelope, IpcMessage};
use molo_launcher_lib::launcher::bootstrap::{
    now_unix_ms, remove_session_handshake_for, resolve_runtime_binaries, run_bootstrapper,
    select_launch_mode, write_session_handshake, SessionHandshakeFile,
};
use molo_launcher_lib::profiles::{write_profile_runtime_config, MoLoProfile};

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

#[tokio::test]
#[ignore = "Live integration test against locally installed Steam FNV PCR copy"]
async fn live_steam_pcr_non_destructive_bridge_smoke() {
    let installations = discover_all(&[]);
    let pcr = installations
        .into_iter()
        .find(|i| i.edition == Edition::SteamPCR)
        .expect("Steam PCR installation must be auto-discovered");

    assert_eq!(pcr.steam_app_id, Some(22490));
    assert_eq!(pcr.exe_version.as_deref(), Some("1.4.0.525"));
    assert_eq!(pcr.exe_sha256, KNOWN_STEAM_PCR_SHA256);
    assert!(pcr.capabilities.has_base_esm);
    assert!(pcr.capabilities.has_pcr_lang_esp);
    assert!(pcr.capabilities.dlcs.is_empty());

    let game_dir = Path::new(&pcr.install_path);
    let before = snapshot_dir(game_dir);

    let data_dir = default_data_dir();
    let (bootstrapper, core_dll) =
        resolve_runtime_binaries(None).expect("runtime binaries must resolve");
    let session_id = uuid::Uuid::new_v4().to_string();
    let pipe_name = format!(r"\\.\pipe\MoLo_IPC_{session_id}");
    let mode = select_launch_mode(&pcr);

    let mut modules = BTreeMap::new();
    modules.insert("CoreHeartbeat".to_string(), true);
    let smoke_profile = MoLoProfile {
        id: format!("live-smoke-{session_id}"),
        name: "Live Smoke Profile".to_string(),
        installation_id: Some(pcr.id.clone()),
        log_level: "debug".to_string(),
        modules,
        extra_args: Vec::new(),
        launch_count: 0,
        last_launched_unix_ms: None,
        dev_mode: false,
    };
    let config_path = write_profile_runtime_config(&data_dir, &smoke_profile)
        .expect("profile molo.config.json written");
    let config_path_str = config_path.to_string_lossy().into_owned();

    let hs = SessionHandshakeFile::new_direct(
        session_id.clone(),
        pipe_name.clone(),
        pcr.edition.as_str(),
        pcr.exe_path.clone(),
        now_unix_ms().saturating_add(60_000),
        Some(config_path_str.clone()),
        None,
    );
    write_session_handshake(&data_dir, &hs).expect("handshake written");

    let policy = PipeClientPolicy {
        expected_pid: None,
        expected_exe_path: Some(pcr.exe_path.clone()),
    };
    let (pipe, mut rxs) =
        spawn_named_pipe_server(pipe_name.clone(), policy).expect("pipe server spawned");

    let pid = run_bootstrapper(
        &bootstrapper,
        &core_dll,
        &pcr,
        mode,
        &session_id,
        &pipe_name,
        &data_dir,
        Some(&config_path),
    )
    .await
    .expect("bootstrapper launched FalloutNV.exe");

    println!("Spawned FalloutNV.exe PID={pid} via mode={mode:?} config={config_path_str}");

    let mut got_hello = false;
    let mut got_heartbeat = false;
    let mut ping_rtt: Option<u64> = None;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline
        && !(got_hello && got_heartbeat && ping_rtt.is_some())
    {
        let next_ev = tokio::time::timeout(Duration::from_secs(5), async {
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
                        "Received CoreHello: pid={} edition={} sha256={} laa={} xnvse={}",
                        h.pid, h.edition, h.exe_sha256, h.is_laa_4gb, h.xnvse_active
                    );
                    assert_eq!(h.core_version, "0.4.0");
                    assert_eq!(h.edition, "SteamPCR");
                    assert_eq!(h.exe_sha256, KNOWN_STEAM_PCR_SHA256);
                    assert!(
                        h.modules
                            .iter()
                            .any(|m| m.id == "CoreHeartbeat" && m.status == "active"),
                        "Expected CoreHeartbeat active per molo.config.json"
                    );
                    got_hello = true;

                    let (pong, rtt_ms) = pipe
                        .send_ping("live-smoke-nonce".to_string())
                        .await
                        .expect("Pong must arrive from MoLo.Core.dll");
                    println!(
                        "Received Pong: nonce={} rtt={}ms core_uptime={}ms",
                        pong.nonce, rtt_ms, pong.core_uptime_ms
                    );
                    assert_eq!(pong.nonce, "live-smoke-nonce");
                    ping_rtt = Some(rtt_ms);
                }
                IpcMessage::Heartbeat(hb) => {
                    println!(
                        "Received Heartbeat: uptime={}ms modules={:?}",
                        hb.uptime_ms, hb.active_modules
                    );
                    got_heartbeat = true;
                }
                IpcMessage::LogEvent(log) => {
                    println!("CoreLog [{}] [{}]: {}", log.level, log.module, log.message);
                }
                _ => {}
            },
            Ok(Some(PipeServerEvent::IncomingV2(_))) => {}
            Ok(Some(PipeServerEvent::Disconnected(reason))) => {
                panic!("Pipe disconnected prematurely before full smoke proof: {reason}");
            }
            Ok(None) | Err(_) => break,
        }
    }

    terminate_pid(pid);
    tokio::time::sleep(Duration::from_millis(500)).await;
    pipe.shutdown();
    remove_session_handshake_for(&data_dir, &session_id);
    if let Some(smoke_dir) = config_path.parent() {
        let _ = fs::remove_dir_all(smoke_dir);
    }

    assert!(got_hello, "Expected CoreHello from MoLo.Core.dll");
    assert!(ping_rtt.is_some(), "Expected Pong RTT from MoLo.Core.dll");
    assert!(got_heartbeat, "Expected Heartbeat from MoLo.Core.dll");

    let log_file = data_dir.join("logs").join("molo-core.log");
    assert!(
        log_file.is_file(),
        "molo-core.log must exist in %LOCALAPPDATA%"
    );
    let log_size = fs::metadata(&log_file).expect("log metadata").len();
    assert!(log_size > 0, "molo-core.log must be non-empty");

    let after = snapshot_dir(game_dir);
    assert_eq!(
        before, after,
        "Steam FNV directory must have ZERO files added, deleted, or modified"
    );
    println!(
        "LIVE STEAM PCR SMOKE PASSED: {} files unchanged in {}, log={} bytes",
        after.len(),
        game_dir.display(),
        log_size
    );
}

#[test]
#[ignore = "Read-only live check against local My Games\\FalloutNV\\Saves and ReadOnly Fallout.ini"]
fn live_read_only_fos_and_ini_integrity_smoke() {
    use molo_launcher_lib::fos::{default_saves_dir, poll_latest_fos_in_dir};
    use molo_launcher_lib::ini::{default_ini_dir, read_game_ini_in_dir};
    use sha2::{Digest, Sha256};

    let ini_dir = default_ini_dir().expect("resolve Documents/My Games/FalloutNV");
    let fallout_ini = ini_dir.join("Fallout.ini");
    let ini_bytes_before = fs::read(&fallout_ini).expect("read Fallout.ini");
    let ini_ro_before = fs::metadata(&fallout_ini)
        .expect("meta Fallout.ini")
        .permissions()
        .readonly();
    let hash_before = format!("{:x}", Sha256::digest(&ini_bytes_before));

    let read_res =
        read_game_ini_in_dir(&ini_dir, &default_data_dir()).expect("read_game_ini_in_dir");
    assert!(read_res.fallout_ini_present);
    assert_eq!(read_res.fallout_ini_readonly, ini_ro_before);

    if let Some(saves_dir) = default_saves_dir() {
        if saves_dir.is_dir() {
            let started = std::time::Instant::now();
            if let Some(hdr) = poll_latest_fos_in_dir(&saves_dir, 1251) {
                let elapsed_ms = started.elapsed().as_millis();
                println!(
                    "LIVE FOS PARSE ({elapsed_ms} ms): player='{}' lvl={} loc='{}' playtime='{}' ({}x{})",
                    hdr.player_name, hdr.player_level, hdr.location, hdr.playtime, hdr.width, hdr.height
                );
                assert!(!hdr.location.is_empty());
            } else {
                println!("No .fos files present in {}", saves_dir.display());
            }
        }
    }

    let ini_bytes_after = fs::read(&fallout_ini).expect("re-read Fallout.ini");
    let ini_ro_after = fs::metadata(&fallout_ini)
        .expect("re-meta Fallout.ini")
        .permissions()
        .readonly();
    let hash_after = format!("{:x}", Sha256::digest(&ini_bytes_after));
    assert_eq!(
        hash_before, hash_after,
        "Fallout.ini bytes must never change"
    );
    assert_eq!(
        ini_ro_before, ini_ro_after,
        "Fallout.ini ReadOnly attr must never change"
    );
    println!(
        "LIVE INI + FOS READ-ONLY CHECK PASSED: Fallout.ini readonly={ini_ro_after}, sha256={hash_after}"
    );
}
