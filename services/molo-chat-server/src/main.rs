mod edge;
#[allow(dead_code)]
mod hub;
#[allow(dead_code)]
mod vault;

use serde::{Deserialize, Serialize};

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
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create admin sock dir failed: {e}"))?;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }

        if path.exists() {
            // Probe existing socket: unlink STRICTLY on NotFound | ConnectionRefused (never WouldBlock!)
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
                            let res = tokio::time::timeout(Duration::from_secs(5), async {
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
                            let _ = res;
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
                        // Keep pinging WATCHDOG=1 as long as runtime & writer_alive == true (including degraded_enospc)
                        if hub.vault.writer_alive.load(Ordering::Acquire) {
                            notify_systemd("WATCHDOG=1");
                        }
                    }
                }
            }
        });
    }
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

    let _ = (
        edge::EDGE_READY,
        hub::SESSION_OUTBOX_CAP,
        vault::VAULT_CHANNEL_CAP,
    );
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
