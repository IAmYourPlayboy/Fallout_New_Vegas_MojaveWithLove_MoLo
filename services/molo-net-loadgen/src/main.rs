use std::collections::HashSet;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener as StdTcpListener};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use fastwebsockets::{Frame, OpCode, Payload, WebSocket, WebSocketWrite};
use http_body_util::{BodyExt, Empty, Full};
use hyper::header::{CONNECTION, CONTENT_TYPE, HOST, UPGRADE, USER_AGENT};
use hyper::{Method, Request};
use hyper_util::rt::{TokioExecutor, TokioIo};
use molo_net_proto::frame::{AckKind, AckStatus, ClientFrame, ServerFrame, SignalKind};
use molo_net_proto::rest::{ChallengeResponse, TokenMintRequest, TokenMintResponse};
use molo_net_proto::token::{
    decode_mac_b64, decode_token_b64, solve_pow_cancellable, KeyRing, PowChallenge,
};
use molo_net_proto::{
    CLOSE_DRAIN, CLOSE_SLOW_CONSUMER, MAX_TOKEN_TTL_SEC, PROTO_VERSION, TOKEN_RAW_LEN,
};
use rand::Rng;
use rusqlite::Connection;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use socket2::SockRef;
use tokio::io::AsyncWrite;
use tokio::net::{TcpSocket, TcpStream};
use tokio::process::Command;
use tokio::sync::{Notify, Semaphore};
use tokio_rustls::TlsConnector;

const DEFAULT_TARGET_CONNS: usize = 8_000;
const SLOW_READER_COUNT: usize = 50;
const RSS_LIMIT_MIB: f64 = 700.0;
const KEY_HEX: &str = "4242424242424242424242424242424242424242424242424242424242424242";

fn now_unix_sec() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(1_750_000_000)
}

fn free_loopback_port() -> Result<u16, String> {
    let l = StdTcpListener::bind("127.0.0.1:0").map_err(|e| format!("bind free port: {e}"))?;
    let port = l
        .local_addr()
        .map_err(|e| format!("local_addr: {e}"))?
        .port();
    drop(l);
    Ok(port)
}

struct TestPki {
    ca_cert: rcgen::Certificate,
    ca_key: rcgen::KeyPair,
    ca_der: CertificateDer<'static>,
}

impl TestPki {
    fn generate() -> Result<Self, String> {
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new())
            .map_err(|e| format!("ca params: {e}"))?;
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        ca_params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "MoLo Loadgen Root CA");
        let ca_key = rcgen::KeyPair::generate().map_err(|e| format!("ca key: {e}"))?;
        let ca_cert = ca_params
            .self_signed(&ca_key)
            .map_err(|e| format!("ca self_signed: {e}"))?;
        let ca_der = CertificateDer::from(ca_cert.der().to_vec());
        Ok(Self {
            ca_cert,
            ca_key,
            ca_der,
        })
    }

    fn write_leaf_cert(
        &self,
        cert_path: &Path,
        key_path: &Path,
        not_after_year: i32,
        not_after_month: u8,
    ) -> Result<(), String> {
        let mut leaf_params = rcgen::CertificateParams::new(vec![
            "127.0.0.1".to_string(),
            "127.0.0.2".to_string(),
            "127.0.0.3".to_string(),
            "127.0.0.4".to_string(),
            "localhost".to_string(),
        ])
        .map_err(|e| format!("leaf params: {e}"))?;
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        leaf_params.not_before = rcgen::date_time_ymd(2025, 1, 1);
        leaf_params.not_after = rcgen::date_time_ymd(not_after_year, not_after_month, 1);
        let leaf_key = rcgen::KeyPair::generate().map_err(|e| format!("leaf key: {e}"))?;
        let leaf_cert = leaf_params
            .signed_by(&leaf_key, &self.ca_cert, &self.ca_key)
            .map_err(|e| format!("sign leaf: {e}"))?;

        fs::write(cert_path, leaf_cert.pem()).map_err(|e| format!("write cert: {e}"))?;
        fs::write(key_path, leaf_key.serialize_pem()).map_err(|e| format!("write key: {e}"))?;
        Ok(())
    }

    fn client_tls_config(&self) -> Result<Arc<ClientConfig>, String> {
        let mut roots = RootCertStore::empty();
        roots
            .add(self.ca_der.clone())
            .map_err(|e| format!("add root CA: {e}"))?;
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("tls versions: {e}"))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Arc::new(cfg))
    }
}

fn encode_ws_key_16(bytes: &[u8; 16]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(24);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

async fn connect_bound_tcp(
    source_ip: IpAddr,
    target: SocketAddr,
    tiny_rcvbuf: bool,
) -> Result<TcpStream, String> {
    let sock = TcpSocket::new_v4().map_err(|e| format!("TcpSocket::new_v4: {e}"))?;
    if tiny_rcvbuf {
        // MUST be set BEFORE connect() so the SYN advertises a tiny TCP receive window!
        let _ = sock.set_recv_buffer_size(1024);
    }
    sock.bind(SocketAddr::new(source_ip, 0))
        .map_err(|e| format!("bind {source_ip}: {e}"))?;
    let stream = sock
        .connect(target)
        .await
        .map_err(|e| format!("connect {source_ip} -> {target}: {e}"))?;
    let sr = SockRef::from(&stream);
    let _ = sr.set_nodelay(true);
    Ok(stream)
}

async fn connect_ws_client(
    source_ip: IpAddr,
    target: SocketAddr,
    tls_cfg: Arc<ClientConfig>,
    tiny_rcvbuf: bool,
) -> Result<WebSocket<TokioIo<hyper::upgrade::Upgraded>>, String> {
    let tcp = connect_bound_tcp(source_ip, target, tiny_rcvbuf).await?;
    let server_name =
        ServerName::try_from("127.0.0.1".to_string()).map_err(|_| "server name".to_string())?;
    let tls = TlsConnector::from(tls_cfg)
        .connect(server_name, tcp)
        .await
        .map_err(|e| format!("tls connect: {e}"))?;

    let mut raw_key = [0u8; 16];
    rand::thread_rng().fill(&mut raw_key);
    let req = Request::builder()
        .method(Method::GET)
        .uri("/v1/ws")
        .header(HOST, format!("127.0.0.1:{}", target.port()))
        .header(USER_AGENT, "MoLo-Loadgen/0.3.0")
        .header(UPGRADE, "websocket")
        .header(CONNECTION, "upgrade")
        .header("Sec-WebSocket-Key", encode_ws_key_16(&raw_key))
        .header("Sec-WebSocket-Version", "13")
        .body(Empty::<Bytes>::new())
        .map_err(|e| format!("build ws req: {e}"))?;

    let (mut ws, _) = fastwebsockets::handshake::client(&TokioExecutor::new(), req, tls)
        .await
        .map_err(|e| format!("ws upgrade: {e}"))?;
    ws.set_auto_pong(false);
    ws.set_auto_close(false);
    ws.set_max_message_size(4096);
    ws.set_writev(false);
    Ok(ws)
}

async fn write_binary_flush<W: AsyncWrite + Unpin>(
    ws_write: &mut WebSocketWrite<W>,
    bytes: &[u8],
) -> Result<(), String> {
    ws_write
        .write_frame(Frame::binary(Payload::Borrowed(bytes)))
        .await
        .map_err(|e| format!("write_frame: {e}"))?;
    ws_write.flush().await.map_err(|e| format!("flush: {e}"))
}

async fn http_tls_json(
    target: SocketAddr,
    tls_cfg: Arc<ClientConfig>,
    method: Method,
    path: &str,
    body: Option<Bytes>,
) -> Result<(u16, Bytes), String> {
    let tcp = connect_bound_tcp(IpAddr::V4(Ipv4Addr::LOCALHOST), target, false).await?;
    let server_name =
        ServerName::try_from("127.0.0.1".to_string()).map_err(|_| "server name".to_string())?;
    let tls = TlsConnector::from(tls_cfg)
        .connect(server_name, tcp)
        .await
        .map_err(|e| format!("http tls: {e}"))?;

    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .map_err(|e| format!("http1 handshake: {e}"))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header(HOST, format!("127.0.0.1:{}", target.port()))
        .header(USER_AGENT, "MoLo-Loadgen/0.3.0")
        .header(CONNECTION, "close");
    if body.is_some() {
        b = b.header(CONTENT_TYPE, "application/json");
    }
    let req = b
        .body(Full::new(body.unwrap_or_default()))
        .map_err(|e| format!("req build: {e}"))?;
    let resp = sender
        .send_request(req)
        .await
        .map_err(|e| format!("send_request: {e}"))?;
    let status = resp.status().as_u16();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .map_err(|e| format!("collect body: {e}"))?
        .to_bytes();
    Ok((status, bytes))
}

async fn http_plain_get(addr: SocketAddr, path: &str) -> Result<(u16, String), String> {
    let tcp = TcpStream::connect(addr)
        .await
        .map_err(|e| format!("connect health {addr}: {e}"))?;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
        .await
        .map_err(|e| format!("health handshake: {e}"))?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let req = Request::builder()
        .method(Method::GET)
        .uri(path)
        .header(HOST, addr.to_string())
        .header(CONNECTION, "close")
        .body(Empty::<Bytes>::new())
        .map_err(|e| format!("health req: {e}"))?;
    let resp = sender
        .send_request(req)
        .await
        .map_err(|e| format!("health send: {e}"))?;
    let status = resp.status().as_u16();
    let bytes = resp
        .into_body()
        .collect()
        .await
        .map_err(|e| format!("health body: {e}"))?
        .to_bytes();
    Ok((status, String::from_utf8_lossy(&bytes).into_owned()))
}

fn parse_metric_value(metrics: &str, name: &str) -> Option<f64> {
    for line in metrics.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix(name) {
            if rest.starts_with(' ') || rest.starts_with('\t') {
                return rest.trim().parse::<f64>().ok();
            }
        }
    }
    None
}

fn measure_process_rss_mib(pid: u32) -> Result<f64, String> {
    #[cfg(windows)]
    {
        let out = std::process::Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                &format!("(Get-Process -Id {pid}).WorkingSet64"),
            ])
            .output()
            .map_err(|e| format!("query WorkingSet64: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let bytes = text
            .parse::<u64>()
            .map_err(|_| format!("parse WorkingSet64 '{text}'"))?;
        Ok(bytes as f64 / (1024.0 * 1024.0))
    }
    #[cfg(not(windows))]
    {
        let status = fs::read_to_string(format!("/proc/{pid}/status"))
            .map_err(|e| format!("read /proc/{pid}/status: {e}"))?;
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                let kb: f64 = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| "parse VmRSS".to_string())?;
                return Ok(kb / 1024.0);
            }
        }
        Err("VmRSS not found".to_string())
    }
}

fn resolve_server_binary() -> Result<PathBuf, String> {
    let exe_name = if cfg!(windows) {
        "molo-chat-server.exe"
    } else {
        "molo-chat-server"
    };
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join(exe_name);
            if sibling.is_file() {
                return Ok(sibling);
            }
        }
    }
    let fallback = PathBuf::from("services/target/release").join(exe_name);
    if fallback.is_file() {
        return Ok(fallback);
    }
    Err(format!(
        "could not locate {exe_name}; build services/ in --release first"
    ))
}

async fn do_hello_and_welcome(
    ws: WebSocket<TokioIo<hyper::upgrade::Upgraded>>,
    token: [u8; TOKEN_RAW_LEN],
    callsign: &str,
    channel_id: u16,
    allow_invites: bool,
) -> Result<
    (
        fastwebsockets::WebSocketRead<tokio::io::ReadHalf<TokioIo<hyper::upgrade::Upgraded>>>,
        WebSocketWrite<tokio::io::WriteHalf<TokioIo<hyper::upgrade::Upgraded>>>,
        u64,
    ),
    String,
> {
    let (mut r, mut w) = ws.split(tokio::io::split);
    let hello = ClientFrame::Hello {
        proto_v: PROTO_VERSION,
        token,
        callsign: callsign.to_string(),
        edition: 1,
        in_game: true,
        allow_invites,
        location: "Гудспрингс".to_string(),
        channel_id,
        last_applied_seq: 0,
    };
    let raw = hello.encode().map_err(|e| format!("encode Hello: {e}"))?;
    write_binary_flush(&mut w, &raw).await?;

    let mut noop = |_: Frame<'_>| async { Ok::<(), fastwebsockets::WebSocketError>(()) };
    let wf = tokio::time::timeout(Duration::from_secs(10), r.read_frame(&mut noop))
        .await
        .map_err(|_| "Welcome timeout".to_string())?
        .map_err(|e| format!("Welcome read: {e}"))?;
    if wf.opcode != OpCode::Binary {
        return Err(format!("expected Binary Welcome, got {:?}", wf.opcode));
    }
    match ServerFrame::decode(wf.payload.as_ref()) {
        Ok(ServerFrame::Welcome { peer_id, .. }) => Ok((r, w, peer_id)),
        other => Err(format!("unexpected Welcome frame: {other:?}")),
    }
}

fn parse_close_code(payload: &[u8]) -> Option<u16> {
    if payload.len() >= 2 {
        Some(u16::from_be_bytes([payload[0], payload[1]]))
    } else {
        None
    }
}

async fn run_proving_ground(target_conns: usize) -> Result<(), String> {
    let server_bin = resolve_server_binary()?;
    let tmp = tempfile::tempdir().map_err(|e| format!("tempdir: {e}"))?;
    let db_path = tmp.path().join("loadgen.sqlite");
    let cert_path = tmp.path().join("server.crt");
    let key_path = tmp.path().join("server.key");
    let keys_file = tmp.path().join("token_keys.txt");
    fs::write(&keys_file, format!("1:{KEY_HEX}\n")).map_err(|e| format!("write keys: {e}"))?;

    let pki = TestPki::generate()?;
    pki.write_leaf_cert(&cert_path, &key_path, 2028, 1)?;
    let tls_cfg = pki.client_tls_config()?;

    let edge_port = free_loopback_port()?;
    let health_port = free_loopback_port()?;
    let edge_addr = SocketAddr::from(([127, 0, 0, 1], edge_port));
    let health_addr = SocketAddr::from(([127, 0, 0, 1], health_port));

    let max_conns = (target_conns + 500).max(8_500);
    let max_per_ip = (target_conns / 4 + 500).max(2_500);

    println!("=== MoLo Net v1 Proving Ground (target_conns={target_conns}) ===");
    println!(
        "Spawning {} on {edge_addr} (health {health_addr})",
        server_bin.display()
    );

    let mut child = Command::new(&server_bin)
        .env("MOLO_BIND_ADDR", edge_addr.to_string())
        .env("MOLO_HEALTH_ADDR", health_addr.to_string())
        .env("MOLO_DB_PATH", &db_path)
        .env("MOLO_TLS_CERT", &cert_path)
        .env("MOLO_TLS_KEY", &key_path)
        .env("MOLO_TOKEN_KEYS_FILE", &keys_file)
        .env("MOLO_MAX_CONNS", max_conns.to_string())
        .env("MOLO_MAX_PER_IP", max_per_ip.to_string())
        .env("MOLO_NEW_CONN_BURST", "20000")
        .env("MOLO_CERT_POLL_MS", "200")
        .env("MOLO_POW_DIFFICULTY", "18")
        .env("MOLO_TCP_SNDBUF", "8192")
        .env("MOLO_STOP_ON_STDIN_EOF", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("spawn molo-chat-server: {e}"))?;

    let child_pid = child.id().ok_or_else(|| "missing server PID".to_string())?;
    let child_stdin = child.stdin.take();

    // Wait for /healthz == 200
    let ready_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok((200, _)) = http_plain_get(health_addr, "/healthz").await {
            break;
        }
        if Instant::now() >= ready_deadline {
            let _ = child.kill().await;
            return Err("server failed to become healthy within 15s".to_string());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // [1/6] Real REST PoW Challenge + Token Mint (4 clients)
    for i in 0..4usize {
        let (st, ch_raw) = http_tls_json(
            edge_addr,
            Arc::clone(&tls_cfg),
            Method::GET,
            "/v1/challenge",
            None,
        )
        .await?;
        if st != 200 {
            return Err(format!("GET /v1/challenge #{i} returned HTTP {st}"));
        }
        let ch_dto: ChallengeResponse =
            serde_json::from_slice(&ch_raw).map_err(|e| format!("decode challenge: {e}"))?;
        let mac = decode_mac_b64(&ch_dto.mac_b64).map_err(|e| format!("decode mac: {e}"))?;
        let pow_ch = PowChallenge {
            challenge_id: ch_dto.challenge_id,
            ts_sec: ch_dto.ts_sec,
            difficulty: ch_dto.difficulty,
            mac,
        };
        let cancel = AtomicBool::new(false);
        let nonce = solve_pow_cancellable(&pow_ch, &cancel)
            .ok_or_else(|| "PoW solve failed".to_string())?;
        let mint_req = TokenMintRequest {
            challenge_id: ch_dto.challenge_id,
            ts_sec: ch_dto.ts_sec,
            difficulty: ch_dto.difficulty,
            mac_b64: ch_dto.mac_b64,
            nonce,
        };
        let (st2, tok_raw) = http_tls_json(
            edge_addr,
            Arc::clone(&tls_cfg),
            Method::POST,
            "/v1/token",
            Some(Bytes::from(
                serde_json::to_vec(&mint_req).map_err(|e| e.to_string())?,
            )),
        )
        .await?;
        if st2 != 200 {
            return Err(format!("POST /v1/token #{i} returned HTTP {st2}"));
        }
        let tok_dto: TokenMintResponse =
            serde_json::from_slice(&tok_raw).map_err(|e| format!("decode token: {e}"))?;
        decode_token_b64(&tok_dto.token_b64).map_err(|e| format!("token b64: {e}"))?;
    }
    println!("[1/6] Real REST /v1/challenge + PoW + /v1/token: 4/4 PASS");

    let keyring = KeyRing::new(1, vec![(1, [0x42u8; 32])]).map_err(|e| e.to_string())?;
    let now_sec = now_unix_sec();

    // [2/6] Ramp target_conns real TLS 1.3 + WS sessions across 127.0.0.1..=127.0.0.4
    let ramp_start = Instant::now();
    let stop_all = Arc::new(Notify::new());
    let established = Arc::new(AtomicUsize::new(0));
    let unexpected_drops = Arc::new(AtomicUsize::new(0));
    let drain_received = Arc::new(AtomicUsize::new(0));
    let ramp_sem = Arc::new(Semaphore::new(128));

    let source_ips: [IpAddr; 4] = [
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2)),
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 3)),
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 4)),
    ];

    let mut handles = Vec::with_capacity(target_conns);
    for i in 0..target_conns {
        let permit = ramp_sem
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| "ramp sem closed".to_string())?;
        let src_ip = source_ips[i % 4];
        let ch = (i % 3) as u16;
        let peer_id = 100_000u64 + i as u64;
        let token = keyring
            .mint_token(peer_id, now_sec, MAX_TOKEN_TTL_SEC)
            .map_err(|e| e.to_string())?;
        let tls_c = Arc::clone(&tls_cfg);
        let est = Arc::clone(&established);
        let drops = Arc::clone(&unexpected_drops);
        let drained = Arc::clone(&drain_received);
        let stop = Arc::clone(&stop_all);

        handles.push(tokio::spawn(async move {
            let mut connected = None;
            let mut last_err = String::new();
            for attempt in 0..3u32 {
                match connect_ws_client(src_ip, edge_addr, Arc::clone(&tls_c), false).await {
                    Ok(ws) => {
                        match do_hello_and_welcome(ws, token, &format!("Courier{i}"), ch, true)
                            .await
                        {
                            Ok(pair) => {
                                connected = Some(pair);
                                break;
                            }
                            Err(e) => last_err = e,
                        }
                    }
                    Err(e) => last_err = e,
                }
                if attempt < 2 {
                    let jitter_ms = rand::thread_rng().gen_range(25..=75u64);
                    tokio::time::sleep(Duration::from_millis(jitter_ms)).await;
                }
            }
            let Some((mut r, mut w, _)) = connected else {
                eprintln!("ramp worker #{i} ({src_ip}) failed after 3 attempts: {last_err}");
                drop(permit);
                return;
            };
            est.fetch_add(1, Ordering::Relaxed);
            drop(permit);

            let mut noop = |_: Frame<'_>| async { Ok::<(), fastwebsockets::WebSocketError>(()) };
            let mut keepalive = tokio::time::interval(Duration::from_secs(30));
            keepalive.tick().await;
            let mut nonce = 1u32;

            loop {
                tokio::select! {
                    _ = stop.notified() => break,
                    _ = keepalive.tick() => {
                        if let Ok(raw) = (ClientFrame::Ping { nonce }).encode() {
                            nonce = nonce.wrapping_add(1).max(1);
                            if write_binary_flush(&mut w, &raw).await.is_err() {
                                drops.fetch_add(1, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                    fr = r.read_frame(&mut noop) => {
                        match fr {
                            Ok(f) if f.opcode == OpCode::Close => {
                                if parse_close_code(f.payload.as_ref()) == Some(CLOSE_DRAIN) {
                                    drained.fetch_add(1, Ordering::Relaxed);
                                } else {
                                    drops.fetch_add(1, Ordering::Relaxed);
                                }
                                break;
                            }
                            Ok(f) if f.opcode == OpCode::Binary => {
                                if let Ok(ServerFrame::Drain { .. }) = ServerFrame::decode(f.payload.as_ref()) {
                                    drained.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            Ok(_) => {}
                            Err(_) => {
                                drops.fetch_add(1, Ordering::Relaxed);
                                break;
                            }
                        }
                    }
                }
            }
        }));
    }

    let wait_est_deadline = Instant::now() + Duration::from_secs(60);
    while established.load(Ordering::Relaxed) < target_conns && Instant::now() < wait_est_deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let est_count = established.load(Ordering::Relaxed);
    if est_count < target_conns {
        stop_all.notify_waiters();
        let _ = child.kill().await;
        return Err(format!(
            "established only {est_count}/{target_conns} TLS+WS sessions"
        ));
    }

    let rss_mib = measure_process_rss_mib(child_pid)?;
    let (hz_status, _) = http_plain_get(health_addr, "/healthz").await?;
    let (_, metrics_before) = http_plain_get(health_addr, "/metrics").await?;
    let expiry_before = parse_metric_value(&metrics_before, "molo_cert_expiry_ts").unwrap_or(0.0);
    let active_metric = parse_metric_value(&metrics_before, "molo_active_conns").unwrap_or(0.0);
    let online_metric = parse_metric_value(&metrics_before, "molo_online_total").unwrap_or(0.0);
    println!(
        "[2/6] Established {est_count}/{target_conns} TLS 1.3 + WS sessions across 127.0.0.1..4 in {:.2}s | Server RSS={rss_mib:.1} MiB (limit {RSS_LIMIT_MIB:.0} MiB) | healthz={hz_status} | molo_active_conns={active_metric:.0} | molo_online_total={online_metric:.0} | cert_expiry={expiry_before:.0}",
        ramp_start.elapsed().as_secs_f64()
    );
    if hz_status != 200 {
        return Err(format!("/healthz returned {hz_status}"));
    }
    if rss_mib > RSS_LIMIT_MIB {
        return Err(format!(
            "server RSS {rss_mib:.1} MiB exceeded {RSS_LIMIT_MIB:.0} MiB limit"
        ));
    }
    if expiry_before <= 0.0 {
        return Err("molo_cert_expiry_ts was not populated in /metrics".to_string());
    }
    if online_metric < est_count as f64 {
        return Err(format!(
            "molo_online_total ({online_metric:.0}) < established ({est_count})"
        ));
    }

    // [3/6] Multi-channel chat broadcast integrity across channels 0, 1, 2 (0 holes, 0 dups)
    let mut expected_total_db_msgs = 0usize;
    for ch in 0u16..3 {
        let obs_tok = keyring
            .mint_token(900_000 + u64::from(ch), now_sec, MAX_TOKEN_TTL_SEC)
            .map_err(|e| e.to_string())?;
        let obs_ws =
            connect_ws_client(source_ips[0], edge_addr, Arc::clone(&tls_cfg), false).await?;
        let (mut obs_r, _obs_w, _) =
            do_hello_and_welcome(obs_ws, obs_tok, &format!("Obs{ch}"), ch, true).await?;

        let snd_tok = keyring
            .mint_token(910_000 + u64::from(ch), now_sec, MAX_TOKEN_TTL_SEC)
            .map_err(|e| e.to_string())?;
        let snd_ws =
            connect_ws_client(source_ips[1], edge_addr, Arc::clone(&tls_cfg), false).await?;
        let (mut snd_r, mut snd_w, _) =
            do_hello_and_welcome(snd_ws, snd_tok, &format!("Sender{ch}"), ch, true).await?;

        let mut noop = |_: Frame<'_>| async { Ok::<(), fastwebsockets::WebSocketError>(()) };
        for n in 1u64..=5 {
            let msg = ClientFrame::SendMsg {
                channel_id: ch,
                client_msg_id: 50_000 + u64::from(ch) * 100 + n,
                body: format!("MoLo loadgen ch{ch} message #{n} unique"),
            };
            write_binary_flush(&mut snd_w, &msg.encode().map_err(|e| e.to_string())?).await?;
            // Wait for Ack(Ok)
            let mut got_ack = false;
            while !got_ack {
                let f = tokio::time::timeout(Duration::from_secs(5), snd_r.read_frame(&mut noop))
                    .await
                    .map_err(|_| "sender ack timeout".to_string())?
                    .map_err(|e| format!("sender read: {e}"))?;
                if f.opcode == OpCode::Binary {
                    if let Ok(ServerFrame::Ack {
                        ack_kind: AckKind::Chat,
                        status: AckStatus::Ok,
                        ..
                    }) = ServerFrame::decode(f.payload.as_ref())
                    {
                        got_ack = true;
                    }
                }
            }
            expected_total_db_msgs += 1;
        }

        let mut seqs = Vec::new();
        while seqs.len() < 5 {
            let f = tokio::time::timeout(Duration::from_secs(5), obs_r.read_frame(&mut noop))
                .await
                .map_err(|_| format!("observer ch{ch} timeout"))?
                .map_err(|e| format!("observer read: {e}"))?;
            if f.opcode == OpCode::Binary {
                if let Ok(ServerFrame::LiveMsg {
                    channel_id, seq, ..
                }) = ServerFrame::decode(f.payload.as_ref())
                {
                    if channel_id == ch {
                        seqs.push(seq);
                    }
                }
            }
        }
        let unique: HashSet<u64> = seqs.iter().copied().collect();
        if seqs != vec![1, 2, 3, 4, 5] || unique.len() != 5 {
            return Err(format!("ch{ch} seq integrity failed: {seqs:?}"));
        }
    }
    println!(
        "[3/6] 3-channel broadcast integrity under {target_conns} conns: 0 holes, 0 dups PASS"
    );

    // [4/6] 50 slow-reader eviction (4408) + Signal DoS protection (0 victim kicks)
    let mut slow_sockets = Vec::with_capacity(SLOW_READER_COUNT);
    for i in 0..SLOW_READER_COUNT {
        let tok = keyring
            .mint_token(950_000 + i as u64, now_sec, MAX_TOKEN_TTL_SEC)
            .map_err(|e| e.to_string())?;
        let ws =
            connect_ws_client(source_ips[i % 4], edge_addr, Arc::clone(&tls_cfg), true).await?;
        let (r, w, _) = do_hello_and_welcome(ws, tok, &format!("Slow{i}"), 0, false).await?;
        // Deliberately stop reading after Welcome!
        slow_sockets.push((r, w));
    }

    // Pre-connect 70 Signal senders BEFORE pausing/firing against SignalVictim so the burst
    // completes in < 250ms (well under WS_WRITE_TIMEOUT = 5s) and fills victim's mpsc(32)!
    let mut sig_senders = Vec::with_capacity(70);
    for i in 0..70u64 {
        let stok = keyring
            .mint_token(970_000 + i, now_sec, MAX_TOKEN_TTL_SEC)
            .map_err(|e| e.to_string())?;
        let sws = connect_ws_client(
            source_ips[(i % 4) as usize],
            edge_addr,
            Arc::clone(&tls_cfg),
            false,
        )
        .await?;
        let (sr, sw, _) = do_hello_and_welcome(sws, stok, &format!("SigSpam{i}"), 2, false).await?;
        sig_senders.push((i, sr, sw));
    }

    // Paused Signal victim on channel 2 (small rcvbuf, stops reading after Welcome)
    let victim_peer_id = 960_001u64;
    let victim_tok = keyring
        .mint_token(victim_peer_id, now_sec, MAX_TOKEN_TTL_SEC)
        .map_err(|e| e.to_string())?;
    let victim_ws = connect_ws_client(source_ips[2], edge_addr, Arc::clone(&tls_cfg), true).await?;
    let (mut victim_r, mut victim_w, _) =
        do_hello_and_welcome(victim_ws, victim_tok, "SignalVictim", 2, true).await?;

    // Fire all 45 signals concurrently in < 200ms -> saturates victim mpsc(32) without kicking victim!
    let payload_500 = Bytes::from(vec![b'W'; 500]);
    let mut sig_join = tokio::task::JoinSet::new();
    for (i, mut sr, mut sw) in sig_senders {
        let payload_c = payload_500.clone();
        sig_join.spawn(async move {
            let sig = ClientFrame::SignalSend {
                signal_id: 700_000 + i,
                target_peer_id: victim_peer_id,
                kind: SignalKind::Wave,
                payload: payload_c,
            };
            let Ok(raw) = sig.encode() else {
                return false;
            };
            if write_binary_flush(&mut sw, &raw).await.is_err() {
                return false;
            }
            let mut noop = |_: Frame<'_>| async { Ok::<(), fastwebsockets::WebSocketError>(()) };
            if let Ok(Ok(f)) =
                tokio::time::timeout(Duration::from_secs(3), sr.read_frame(&mut noop)).await
            {
                if f.opcode == OpCode::Binary {
                    if let Ok(ServerFrame::Ack {
                        ack_kind: AckKind::Signal,
                        status: AckStatus::RateLimited,
                        ..
                    }) = ServerFrame::decode(f.payload.as_ref())
                    {
                        return true;
                    }
                }
            }
            false
        });
    }
    let mut signal_rate_limited = 0usize;
    while let Some(res) = sig_join.join_next().await {
        if res.unwrap_or(false) {
            signal_rate_limited += 1;
        }
    }

    // Now unpause victim: send Ping and drain until Pong proves victim was NEVER kicked with 4408!
    write_binary_flush(
        &mut victim_w,
        &(ClientFrame::Ping { nonce: 777 })
            .encode()
            .map_err(|e| e.to_string())?,
    )
    .await?;
    let mut victim_alive_pong = false;
    let mut noop = |_: Frame<'_>| async { Ok::<(), fastwebsockets::WebSocketError>(()) };
    let victim_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < victim_deadline {
        match tokio::time::timeout(Duration::from_secs(2), victim_r.read_frame(&mut noop)).await {
            Ok(Ok(f)) if f.opcode == OpCode::Binary => {
                if let Ok(ServerFrame::Pong { nonce: 777, .. }) =
                    ServerFrame::decode(f.payload.as_ref())
                {
                    victim_alive_pong = true;
                    break;
                }
            }
            Ok(Ok(f)) if f.opcode == OpCode::Close => {
                return Err(format!(
                    "Signal DoS kicked victim with close code {:?}",
                    parse_close_code(f.payload.as_ref())
                ));
            }
            _ => break,
        }
    }
    if !victim_alive_pong {
        return Err("Signal victim failed to respond with Pong after burst".to_string());
    }

    // Pre-connect 85 distinct Burst peers on channel 0 (1st msg per peer -> immune to auto_slowmode),
    // then pace at 115ms (< 10 msg/s channel cap) to saturate 8 KiB SO_SNDBUF + 1 KiB SO_RCVBUF + mpsc(32) on all 50 slow-readers!
    let mut burst_senders = Vec::with_capacity(85);
    for i in 0..85u64 {
        let tok = keyring
            .mint_token(980_000 + i, now_sec, MAX_TOKEN_TTL_SEC)
            .map_err(|e| e.to_string())?;
        let ws = connect_ws_client(
            source_ips[(i % 4) as usize],
            edge_addr,
            Arc::clone(&tls_cfg),
            false,
        )
        .await?;
        let (r, w, _) = do_hello_and_welcome(ws, tok, &format!("Burst{i}"), 0, false).await?;
        burst_senders.push((i, r, w));
    }

    let big_prefix = "🔥".repeat(240); // 960 UTF-8 bytes, 240 chars <= 280
    for (i, mut r, mut w) in burst_senders {
        let body = format!("{big_prefix} msg-{i}-unique");
        let send = ClientFrame::SendMsg {
            channel_id: 0,
            client_msg_id: 800_000 + i,
            body,
        };
        write_binary_flush(&mut w, &send.encode().map_err(|e| e.to_string())?).await?;
        let ack_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < ack_deadline {
            match tokio::time::timeout(Duration::from_secs(2), r.read_frame(&mut noop)).await {
                Ok(Ok(f)) if f.opcode == OpCode::Binary => {
                    if let Ok(ServerFrame::Ack {
                        ack_kind: AckKind::Chat,
                        ref_id,
                        status: AckStatus::Ok,
                        ..
                    }) = ServerFrame::decode(f.payload.as_ref())
                    {
                        if ref_id == 800_000 + i {
                            expected_total_db_msgs += 1;
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
        tokio::time::sleep(Duration::from_millis(115)).await;
    }

    // Wait up to 6s for slow-readers to be closed/evicted (either 4408 Close or HardDrop after 5s write timeout)
    let mut slow_evicted = 0usize;
    let evicted_4408 = Arc::new(AtomicUsize::new(0));
    let mut slow_checks = Vec::new();
    for (mut r, _w) in slow_sockets {
        let c4408 = Arc::clone(&evicted_4408);
        slow_checks.push(tokio::spawn(async move {
            let mut noop = |_: Frame<'_>| async { Ok::<(), fastwebsockets::WebSocketError>(()) };
            let deadline = Instant::now() + Duration::from_secs(7);
            while Instant::now() < deadline {
                match tokio::time::timeout(Duration::from_secs(2), r.read_frame(&mut noop)).await {
                    Ok(Ok(f)) if f.opcode == OpCode::Close => {
                        if parse_close_code(f.payload.as_ref()) == Some(CLOSE_SLOW_CONSUMER) {
                            c4408.fetch_add(1, Ordering::Relaxed);
                        }
                        return true;
                    }
                    Ok(Err(_)) => return true, // HardDrop after 5s write deadline
                    Ok(Ok(_)) => {}
                    Err(_) => {}
                }
            }
            false
        }));
    }
    for h in slow_checks {
        if h.await.unwrap_or(false) {
            slow_evicted += 1;
        }
    }
    println!(
        "[4/6] Slow-reader eviction: {slow_evicted}/{SLOW_READER_COUNT} evicted ({} explicit 4408) | Signal DoS victim alive=true (rate_limited_acks={signal_rate_limited})",
        evicted_4408.load(Ordering::Relaxed)
    );
    if signal_rate_limited == 0 {
        return Err("Signal DoS burst triggered 0 Ack(RateLimited) replies".to_string());
    }
    if slow_evicted < SLOW_READER_COUNT {
        return Err(format!(
            "only {slow_evicted}/{SLOW_READER_COUNT} slow-readers were evicted"
        ));
    }

    // [5/6] Live mtime TLS cert swap with 0 dropped healthy connections
    let drops_before_swap = unexpected_drops.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(1100)).await; // ensure distinct mtime second
    pki.write_leaf_cert(&cert_path, &key_path, 2029, 6)?;
    let swap_deadline = Instant::now() + Duration::from_secs(5);
    let mut expiry_after = expiry_before;
    while Instant::now() < swap_deadline {
        if let Ok((_, m)) = http_plain_get(health_addr, "/metrics").await {
            expiry_after = parse_metric_value(&m, "molo_cert_expiry_ts").unwrap_or(0.0);
            if expiry_after > expiry_before {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    if expiry_after <= expiry_before {
        return Err(format!(
            "TLS mtime hot-swap did not advance molo_cert_expiry_ts ({expiry_before} -> {expiry_after})"
        ));
    }
    // Verify a new client connects cleanly with the rotated cert
    let post_swap_ws =
        connect_ws_client(source_ips[3], edge_addr, Arc::clone(&tls_cfg), false).await?;
    let post_tok = keyring
        .mint_token(999_999, now_sec, MAX_TOKEN_TTL_SEC)
        .map_err(|e| e.to_string())?;
    let _ = do_hello_and_welcome(post_swap_ws, post_tok, "PostSwap", 0, false).await?;
    let drops_after_swap = unexpected_drops.load(Ordering::Relaxed);
    if drops_after_swap != drops_before_swap {
        return Err(format!(
            "TLS hot-swap dropped {} healthy WS connections",
            drops_after_swap - drops_before_swap
        ));
    }
    println!(
        "[5/6] Live mtime TLS rotation: expiry {expiry_before:.0} -> {expiry_after:.0}, 0 dropped connections PASS"
    );

    // [6/6] Graceful shutdown drain -> 0 lost messages & clean_shutdown == 1 in SQLite
    let (_, metrics_peak) = http_plain_get(health_addr, "/metrics").await?;
    let lock_count =
        parse_metric_value(&metrics_peak, "molo_broadcast_lock_wait_us_count").unwrap_or(0.0);
    let lock_sum =
        parse_metric_value(&metrics_peak, "molo_broadcast_lock_wait_us_sum").unwrap_or(0.0);
    let lock_avg_us = if lock_count > 0.0 {
        lock_sum / lock_count
    } else {
        0.0
    };

    // Trigger graceful server shutdown via stdin EOF (identical Drain + 2s + vault.shutdown_graceful path)
    drop(child_stdin);
    let status = tokio::time::timeout(Duration::from_secs(15), child.wait())
        .await
        .map_err(|_| "server did not exit cleanly within 15s".to_string())?
        .map_err(|e| format!("wait child: {e}"))?;
    stop_all.notify_waiters();
    for h in handles {
        h.abort();
    }
    if !status.success() {
        return Err(format!("server exited with non-zero status: {status}"));
    }

    let conn = Connection::open(&db_path).map_err(|e| format!("open sqlite: {e}"))?;
    let db_msg_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .map_err(|e| format!("count messages: {e}"))?;
    let clean_flag: String = conn
        .query_row(
            "SELECT val FROM meta WHERE key = 'clean_shutdown'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| format!("read clean_shutdown: {e}"))?;
    if db_msg_count as usize != expected_total_db_msgs {
        return Err(format!(
            "SQLite WAL lost messages: expected {expected_total_db_msgs}, got {db_msg_count}"
        ));
    }
    if clean_flag != "1" {
        return Err(format!("expected clean_shutdown='1', got '{clean_flag}'"));
    }

    println!(
        "[6/6] Graceful drain: clean_shutdown=1, SQLite messages={db_msg_count}/{expected_total_db_msgs} (0 lost), drain_frames_seen={}, avg broadcast_lock={lock_avg_us:.1} us PASS",
        drain_received.load(Ordering::Relaxed)
    );
    println!("=== PROVING GROUND PASSED ===");
    Ok(())
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut target_conns = DEFAULT_TARGET_CONNS;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--conns" {
            if let Some(val) = args.get(i + 1).and_then(|s| s.parse::<usize>().ok()) {
                target_conns = val;
            }
            i += 2;
        } else {
            i += 1;
        }
    }

    if let Err(err) = run_proving_ground(target_conns).await {
        eprintln!("LOADGEN FAILED: {err}");
        std::process::exit(1);
    }
}
