mod edge;
mod hub;
mod vault;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::AtomicI64;
use std::sync::Arc;
use std::time::Duration;

use ipnet::IpNet;
use molo_net_proto::token::KeyRing;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;

use crate::edge::{start_edge_server, EdgeConfig};
use crate::hub::Hub;
use crate::vault::{serve_health_metrics, VaultCmd, VaultHandle};

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AdminCmd {
    Status,
    Revoke { peer_id: u64, hours: u64 },
    Ban { cidr: String, hours: u64 },
    Unban { cidr: String },
    Mute { peer_id: u64, minutes: u64 },
    Slowmode { channel_id: u16, seconds: u16 },
    Motd { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminResp {
    pub ok: bool,
    pub message: String,
}

pub fn parse_ctl_args(args: &[String]) -> Result<AdminCmd, String> {
    let Some(cmd) = args.first().map(String::as_str) else {
        return Err("missing ctl subcommand".to_string());
    };
    match cmd {
        "status" => Ok(AdminCmd::Status),
        "revoke" => {
            let peer_id = args
                .get(1)
                .ok_or_else(|| "usage: ctl revoke <peer_id> [hours]".to_string())?
                .parse::<u64>()
                .map_err(|_| "invalid peer_id".to_string())?;
            let hours = args
                .get(2)
                .map(|s| s.parse::<u64>().map_err(|_| "invalid hours".to_string()))
                .transpose()?
                .unwrap_or(24 * 30);
            Ok(AdminCmd::Revoke { peer_id, hours })
        }
        "ban" => {
            let cidr = args
                .get(1)
                .ok_or_else(|| "usage: ctl ban <cidr> <hours>".to_string())?
                .clone();
            let hours = args
                .get(2)
                .ok_or_else(|| "usage: ctl ban <cidr> <hours>".to_string())?
                .parse::<u64>()
                .map_err(|_| "invalid hours".to_string())?;
            Ok(AdminCmd::Ban { cidr, hours })
        }
        "unban" => {
            let cidr = args
                .get(1)
                .ok_or_else(|| "usage: ctl unban <cidr>".to_string())?
                .clone();
            Ok(AdminCmd::Unban { cidr })
        }
        "mute" => {
            let peer_id = args
                .get(1)
                .ok_or_else(|| "usage: ctl mute <peer_id> <minutes>".to_string())?
                .parse::<u64>()
                .map_err(|_| "invalid peer_id".to_string())?;
            let minutes = args
                .get(2)
                .ok_or_else(|| "usage: ctl mute <peer_id> <minutes>".to_string())?
                .parse::<u64>()
                .map_err(|_| "invalid minutes".to_string())?;
            Ok(AdminCmd::Mute { peer_id, minutes })
        }
        "slowmode" => {
            let channel_id = args
                .get(1)
                .ok_or_else(|| "usage: ctl slowmode <channel_id> <seconds>".to_string())?
                .parse::<u16>()
                .map_err(|_| "invalid channel_id".to_string())?;
            let seconds = args
                .get(2)
                .ok_or_else(|| "usage: ctl slowmode <channel_id> <seconds>".to_string())?
                .parse::<u16>()
                .map_err(|_| "invalid seconds".to_string())?;
            Ok(AdminCmd::Slowmode {
                channel_id,
                seconds,
            })
        }
        "motd" => {
            let text = args.get(1..).map(|s| s.join(" ")).unwrap_or_default();
            Ok(AdminCmd::Motd { text })
        }
        other => Err(format!("unknown ctl command: {other}")),
    }
}

fn load_keyring_from_env() -> Result<KeyRing, String> {
    if let Ok(path) = std::env::var("MOLO_TOKEN_KEYS_FILE") {
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("read MOLO_TOKEN_KEYS_FILE {path} failed: {e}"))?;
        let mut keys = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let (kid_str, hex_str) = trimmed
                .split_once(':')
                .ok_or_else(|| "key line must be <kid>:<64-hex>".to_string())?;
            let kid = kid_str
                .trim()
                .parse::<u8>()
                .map_err(|_| "invalid kid".to_string())?;
            let secret = parse_hex_32(hex_str.trim())?;
            keys.push((kid, secret));
        }
        let primary = keys
            .first()
            .map(|(k, _)| *k)
            .ok_or_else(|| "MOLO_TOKEN_KEYS_FILE is empty".to_string())?;
        return KeyRing::new(primary, keys).map_err(|e| e.to_string());
    }

    if let Ok(hex_str) = std::env::var("MOLO_TOKEN_KEY_HEX") {
        let secret = parse_hex_32(hex_str.trim())?;
        return KeyRing::new(1, vec![(1, secret)]).map_err(|e| e.to_string());
    }

    // Ephemeral dev key when no key file/env is specified
    eprintln!(
        "WARN: MOLO_TOKEN_KEYS_FILE / MOLO_TOKEN_KEY_HEX not set — using ephemeral token key (all client tokens will invalidate on restart)"
    );
    let secret: [u8; 32] = rand::random();
    KeyRing::new(1, vec![(1, secret)]).map_err(|e| e.to_string())
}

fn parse_hex_32(hex: &str) -> Result<[u8; 32], String> {
    if hex.len() != 64 {
        return Err("token key must be 64 hex chars (32 bytes)".to_string());
    }
    let mut out = [0u8; 32];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16)
            .map_err(|_| "invalid hex byte in token key".to_string())?;
    }
    Ok(out)
}

#[cfg(unix)]
pub mod unix_ctl {
    use std::io::ErrorKind;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixDatagram;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::Ordering;
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::sync::Notify;

    use crate::hub::Hub;
    use crate::{AdminCmd, AdminResp};

    pub const DEFAULT_ADMIN_SOCK: &str = "/run/molo/admin.sock";
    const MAX_CTL_BYTES: usize = 4096;

    pub fn bind_admin_socket(path: &Path) -> Result<UnixListener, String> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create admin sock dir failed: {e}"))?;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }

        if path.exists() {
            match std::os::unix::net::UnixStream::connect(path) {
                Ok(_) => {
                    return Err(format!(
                        "another molo-chat-server is already listening on {}",
                        path.display()
                    ));
                }
                Err(e)
                    if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) =>
                {
                    let _ = std::fs::remove_file(path);
                }
                Err(e) => {
                    return Err(format!(
                        "refusing to unlink active/busy admin socket {}: {e}",
                        path.display()
                    ));
                }
            }
        }

        let listener = UnixListener::bind(path)
            .map_err(|e| format!("bind admin UDS {} failed: {e}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("chmod 0600 admin UDS failed: {e}"))?;
        Ok(listener)
    }

    pub fn spawn_admin_server(
        listener: UnixListener,
        sock_path: PathBuf,
        hub: Arc<Hub>,
        shutdown: Arc<Notify>,
    ) {
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown.notified() => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { continue; };
                        let hub_c = Arc::clone(&hub);
                        tokio::spawn(async move {
                            let _ = tokio::time::timeout(Duration::from_secs(5), async {
                                let mut buf = Vec::with_capacity(256);
                                let mut chunk = [0u8; 512];
                                loop {
                                    let n = stream.read(&mut chunk).await.unwrap_or(0);
                                    if n == 0 {
                                        break;
                                    }
                                    if buf.len() + n > MAX_CTL_BYTES {
                                        let resp = AdminResp {
                                            ok: false,
                                            message: "command exceeds 4096 bytes".into(),
                                        };
                                        if let Ok(raw) = serde_json::to_vec(&resp) {
                                            let _ = stream.write_all(&raw).await;
                                        }
                                        return;
                                    }
                                    buf.extend_from_slice(&chunk[..n]);
                                    if buf.contains(&b'\n') {
                                        break;
                                    }
                                }
                                let resp = match serde_json::from_slice::<AdminCmd>(&buf) {
                                    Ok(cmd) => hub_c.apply_admin_cmd(cmd),
                                    Err(e) => AdminResp {
                                        ok: false,
                                        message: format!("invalid ctl JSON: {e}"),
                                    },
                                };
                                if let Ok(mut raw) = serde_json::to_vec(&resp) {
                                    raw.push(b'\n');
                                    let _ = stream.write_all(&raw).await;
                                    let _ = stream.flush().await;
                                }
                            }).await;
                        });
                    }
                }
            }
            let _ = std::fs::remove_file(&sock_path);
        });
    }

    pub async fn run_ctl_client(sock_path: &Path, cmd: AdminCmd) -> Result<AdminResp, String> {
        let mut stream =
            tokio::time::timeout(Duration::from_secs(5), UnixStream::connect(sock_path))
                .await
                .map_err(|_| "ctl connect timeout".to_string())?
                .map_err(|e| format!("ctl connect {} failed: {e}", sock_path.display()))?;
        let mut payload =
            serde_json::to_vec(&cmd).map_err(|e| format!("serialize ctl cmd failed: {e}"))?;
        payload.push(b'\n');
        stream
            .write_all(&payload)
            .await
            .map_err(|e| format!("ctl write failed: {e}"))?;
        stream
            .flush()
            .await
            .map_err(|e| format!("ctl flush failed: {e}"))?;

        let mut resp_buf = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut resp_buf))
            .await
            .map_err(|_| "ctl read timeout".to_string())?
            .map_err(|e| format!("ctl read failed: {e}"))?;
        serde_json::from_slice(&resp_buf).map_err(|e| format!("invalid ctl response: {e}"))
    }

    pub fn notify_systemd(msg: &str) {
        if let Ok(sock) = std::env::var("NOTIFY_SOCKET") {
            if let Ok(dgram) = UnixDatagram::unbound() {
                let _ = dgram.send_to(msg.as_bytes(), sock);
            }
        }
    }

    pub fn spawn_systemd_watchdog(hub: Arc<Hub>, shutdown: Arc<Notify>) {
        if std::env::var("NOTIFY_SOCKET").is_err() {
            return;
        }
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_secs(10));
            loop {
                tokio::select! {
                    _ = shutdown.notified() => break,
                    _ = ticker.tick() => {
                        if hub.vault.writer_alive.load(Ordering::Acquire) {
                            notify_systemd("WATCHDOG=1");
                        }
                    }
                }
            }
        });
    }
}

async fn run_server_main() -> Result<(), String> {
    let bind_addr: SocketAddr = std::env::var("MOLO_BIND_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:443".to_string())
        .parse()
        .map_err(|e| format!("invalid MOLO_BIND_ADDR: {e}"))?;
    let health_addr: SocketAddr = std::env::var("MOLO_HEALTH_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:9100".to_string())
        .parse()
        .map_err(|e| format!("invalid MOLO_HEALTH_ADDR: {e}"))?;
    let db_path = PathBuf::from(
        std::env::var("MOLO_DB_PATH").unwrap_or_else(|_| "molo-chat.sqlite".to_string()),
    );
    let cert_path =
        PathBuf::from(std::env::var("MOLO_TLS_CERT").unwrap_or_else(|_| "server.crt".to_string()));
    let key_path =
        PathBuf::from(std::env::var("MOLO_TLS_KEY").unwrap_or_else(|_| "server.key".to_string()));
    let max_conns = std::env::var("MOLO_MAX_CONNS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(8_000);
    let pow_difficulty = std::env::var("MOLO_POW_DIFFICULTY")
        .ok()
        .and_then(|s| s.parse::<u8>().ok())
        .unwrap_or(18)
        .clamp(18, 24);
    let new_conn_burst = std::env::var("MOLO_NEW_CONN_BURST")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(12.0);
    let cert_poll_ms = std::env::var("MOLO_CERT_POLL_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(600_000);
    let trusted_proxy_cidr = std::env::var("MOLO_TRUSTED_PROXY_CIDR")
        .ok()
        .and_then(|s| s.parse::<IpNet>().ok());

    let keyring = load_keyring_from_env()?;
    let (vault, boot) = VaultHandle::open(&db_path)?;
    let vault = Arc::new(vault);
    let hub = Hub::new(Arc::clone(&vault), boot);

    let bg_shutdown = Arc::new(Notify::new());

    // Start health/metrics endpoint on 127.0.0.1:9100
    let hub_metrics = Arc::clone(&hub);
    let bound_health = serve_health_metrics(
        health_addr,
        Arc::new(move || hub_metrics.metrics_snapshot()),
        Arc::clone(&bg_shutdown),
    )
    .await?;

    // Start TLS/HTTP/WS edge server
    let edge_handle = start_edge_server(
        EdgeConfig {
            bind_addr,
            cert_path,
            key_path,
            keyring,
            max_conns,
            pow_difficulty,
            cert_poll_interval: Duration::from_millis(cert_poll_ms),
            now_unix_offset_sec: Arc::new(AtomicI64::new(0)),
            new_conn_burst,
            trusted_proxy_cidr,
        },
        Arc::clone(&hub),
    )
    .await?;

    // Unix UDS admin socket + systemd READY=1 / WATCHDOG=1
    #[cfg(unix)]
    {
        let sock_path = PathBuf::from(
            std::env::var("MOLO_ADMIN_SOCK")
                .unwrap_or_else(|_| unix_ctl::DEFAULT_ADMIN_SOCK.to_string()),
        );
        let listener = unix_ctl::bind_admin_socket(&sock_path)?;
        unix_ctl::spawn_admin_server(
            listener,
            sock_path,
            Arc::clone(&hub),
            Arc::clone(&bg_shutdown),
        );
        unix_ctl::notify_systemd("READY=1");
        unix_ctl::spawn_systemd_watchdog(Arc::clone(&hub), Arc::clone(&bg_shutdown));
    }

    // Periodic 5s PresenceCache refresh + 5m PASSIVE checkpoint + hourly batched pruning
    {
        let hub_bg = Arc::clone(&hub);
        let shut_bg = Arc::clone(&bg_shutdown);
        tokio::spawn(async move {
            let mut pres_tick = tokio::time::interval(Duration::from_secs(5));
            let mut ckpt_tick = tokio::time::interval(Duration::from_secs(300));
            let mut prune_tick = tokio::time::interval(Duration::from_secs(3600));
            loop {
                tokio::select! {
                    _ = shut_bg.notified() => break,
                    _ = pres_tick.tick() => hub_bg.refresh_presence_cache(),
                    _ = ckpt_tick.tick() => {
                        let _ = hub_bg.vault.tx.try_send(VaultCmd::CheckpointPassive);
                    }
                    _ = prune_tick.tick() => {
                        let _ = hub_bg.vault.tx.try_send(VaultCmd::PruneExpired {
                            now_sec: hub::now_unix_sec(),
                            max_msgs_per_ch: 50_000,
                        });
                    }
                }
            }
        });
    }

    println!(
        "molo-chat-server listening on {} (health: {}, epoch={})",
        edge_handle.listen_addr, bound_health, hub.server_epoch
    );

    // Wait for Ctrl-C / SIGTERM (or optional MOLO_STOP_ON_STDIN_EOF=1 for cross-platform loadgen drain testing)
    let stop_on_stdin_eof = std::env::var("MOLO_STOP_ON_STDIN_EOF").is_ok_and(|v| v == "1");
    let stdin_eof_fut = async move {
        if !stop_on_stdin_eof {
            std::future::pending::<()>().await;
            return;
        }
        let _ = tokio::task::spawn_blocking(|| {
            use std::io::Read;
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 16];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        })
        .await;
    };

    #[cfg(unix)]
    {
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|e| format!("sigterm handler failed: {e}"))?;
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = sigterm.recv() => {}
            _ = stdin_eof_fut => {}
        }
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = stdin_eof_fut => {}
        }
    }

    // Zero-Loss Graceful Shutdown (v16 §3.3)
    hub.begin_drain(500, 10_000);
    edge_handle.shutdown.notify_waiters();
    tokio::time::sleep(Duration::from_secs(2)).await;
    bg_shutdown.notify_waiters();
    vault.shutdown_graceful().await;
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("ctl") {
        let cmd = match parse_ctl_args(&args[1..]) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("ctl error: {e}");
                std::process::exit(2);
            }
        };
        #[cfg(unix)]
        {
            let sock = std::env::var("MOLO_ADMIN_SOCK")
                .unwrap_or_else(|_| unix_ctl::DEFAULT_ADMIN_SOCK.to_string());
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("tokio init error: {e}");
                    std::process::exit(1);
                }
            };
            match rt.block_on(unix_ctl::run_ctl_client(std::path::Path::new(&sock), cmd)) {
                Ok(resp) => {
                    println!("{}", resp.message);
                    if !resp.ok {
                        std::process::exit(1);
                    }
                }
                Err(e) => {
                    eprintln!("ctl error: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }
        #[cfg(not(unix))]
        {
            eprintln!("ctl UDS transport is supported on Unix targets only (parsed: {cmd:?})");
            std::process::exit(2);
        }
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("tokio runtime error: {e}");
            std::process::exit(1);
        }
    };
    if let Err(err) = rt.block_on(run_server_main()) {
        eprintln!("molo-chat-server fatal: {err}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_ctl_admin_commands() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_ctl_args(&s(&["status"])), Ok(AdminCmd::Status));
        assert_eq!(
            parse_ctl_args(&s(&["mute", "42", "15"])),
            Ok(AdminCmd::Mute {
                peer_id: 42,
                minutes: 15
            })
        );
        assert_eq!(
            parse_ctl_args(&s(&["mute", "42", "0"])),
            Ok(AdminCmd::Mute {
                peer_id: 42,
                minutes: 0
            })
        );
        assert_eq!(
            parse_ctl_args(&s(&["slowmode", "0", "5"])),
            Ok(AdminCmd::Slowmode {
                channel_id: 0,
                seconds: 5
            })
        );
        assert_eq!(
            parse_ctl_args(&s(&["motd", "Привет", "Мохаве"])),
            Ok(AdminCmd::Motd {
                text: "Привет Мохаве".into()
            })
        );
        assert!(parse_ctl_args(&s(&["unknown"])).is_err());
    }
}
