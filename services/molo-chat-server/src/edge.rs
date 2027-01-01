use std::collections::HashMap;
use std::fs;
use std::io::BufReader;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime};

use arc_swap::ArcSwap;
use bytes::Bytes;
use fastwebsockets::{Frame, OpCode, Payload, WebSocketError, WebSocketWrite};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use ipnet::IpNet;
use molo_net_proto::frame::{ClientFrame, ServerFrame};
use molo_net_proto::rest::{ChallengeResponse, TokenMintRequest, TokenMintResponse};
use molo_net_proto::token::{
    decode_mac_b64, decode_token_b64, encode_mac_b64, encode_token_b64, KeyRing, PowChallenge,
};
use molo_net_proto::{
    ProtoError, CHALLENGE_TTL_SEC, CLOSE_BAD_PROTOCOL, CLOSE_DRAIN, CLOSE_RATE_LIMITED,
    CLOSE_TOKEN_EXPIRED, CLOSE_TOKEN_REVOKED, CLOSE_UNSUPPORTED_PROTO, MAX_TOKEN_TTL_SEC,
    MAX_WS_FRAME_BYTES, PROTO_VERSION,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::ServerConfig;
use socket2::{Domain, Protocol, SockRef, Socket, TcpKeepalive, Type};
use tokio::io::{AsyncWrite, WriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, Notify, Semaphore};
use tokio_rustls::TlsAcceptor;

use crate::hub::{ip_bucket_key, now_unix_sec, Hub, OutMsg, SessionControl};

const MAX_HTTP_BODY_BYTES: usize = 1024;
const MAX_HTTP_HEADERS: usize = 24;
const MAX_USED_CHALLENGES: usize = 50_000;
const MAX_BOUNDED_MAP_CAP: usize = 65_536;
const MAX_BATCH_FRAMES: usize = 8;
const MAX_BATCH_BYTES: usize = 8192;
const WS_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const TOKEN_REFRESH_COOLDOWN_SEC: u64 = 12 * 3600;

pub struct EdgeConfig {
    pub bind_addr: SocketAddr,
    pub cert_path: PathBuf,
    pub key_path: PathBuf,
    pub keyring: KeyRing,
    pub max_conns: usize,
    pub pow_difficulty: u8,
    pub cert_poll_interval: Duration,
    pub now_unix_offset_sec: Arc<AtomicI64>,
    pub new_conn_burst: f64,
    pub trusted_proxy_cidr: Option<IpNet>,
}

pub struct EdgeServerHandle {
    pub listen_addr: SocketAddr,
    pub shutdown: Arc<Notify>,
}

#[derive(Clone)]
struct SimpleBucket {
    tokens: f64,
    max_tokens: f64,
    refill_per_sec: f64,
    last: Instant,
}

impl SimpleBucket {
    fn new(burst: f64, refill_per_sec: f64) -> Self {
        Self {
            tokens: burst,
            max_tokens: burst,
            refill_per_sec,
            last: Instant::now(),
        }
    }

    fn take(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + dt * self.refill_per_sec).min(self.max_tokens);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct EdgeGuards {
    ip_conn_rates: HashMap<IpAddr, SimpleBucket>,
    used_challenges: HashMap<u64, u64>,
    token_refresh_at: HashMap<u64, u64>,
    rest_msg_rates: HashMap<u64, SimpleBucket>,
    rest_presence_rates: HashMap<u64, SimpleBucket>,
    new_conn_burst: f64,
}

impl EdgeGuards {
    fn new(new_conn_burst: f64) -> Self {
        Self {
            ip_conn_rates: HashMap::new(),
            used_challenges: HashMap::new(),
            token_refresh_at: HashMap::new(),
            rest_msg_rates: HashMap::new(),
            rest_presence_rates: HashMap::new(),
            new_conn_burst,
        }
    }

    fn allow_ip_conn(&mut self, ip: IpAddr, now: Instant) -> bool {
        let key = ip_bucket_key(ip);
        if self.ip_conn_rates.len() >= MAX_BOUNDED_MAP_CAP && !self.ip_conn_rates.contains_key(&key)
        {
            self.ip_conn_rates
                .retain(|_, b| now.saturating_duration_since(b.last) < Duration::from_secs(60));
            if self.ip_conn_rates.len() >= MAX_BOUNDED_MAP_CAP {
                return false;
            }
        }
        let burst = self.new_conn_burst;
        let b = self
            .ip_conn_rates
            .entry(key)
            .or_insert_with(|| SimpleBucket::new(burst, 2.0));
        b.take(now)
    }

    fn record_used_challenge(&mut self, challenge_id: u64, now_sec: u64) -> Result<bool, ()> {
        if self.used_challenges.len() >= MAX_USED_CHALLENGES {
            self.used_challenges
                .retain(|_, &mut ts| now_sec.saturating_sub(ts) <= u64::from(CHALLENGE_TTL_SEC));
            if self.used_challenges.len() >= MAX_USED_CHALLENGES {
                return Err(());
            }
        }
        if let Some(&prev_ts) = self.used_challenges.get(&challenge_id) {
            if now_sec.saturating_sub(prev_ts) <= u64::from(CHALLENGE_TTL_SEC) {
                return Ok(false);
            }
        }
        self.used_challenges.insert(challenge_id, now_sec);
        Ok(true)
    }

    /// Fail-open 1 / 12h auto-refresh throttle (never rejects a valid WS Hello if map is full!).
    fn allow_token_refresh(&mut self, peer_id: u64, now_sec: u64) -> bool {
        if self.token_refresh_at.len() >= MAX_BOUNDED_MAP_CAP
            && !self.token_refresh_at.contains_key(&peer_id)
        {
            self.token_refresh_at
                .retain(|_, &mut ts| now_sec.saturating_sub(ts) < TOKEN_REFRESH_COOLDOWN_SEC);
            if self.token_refresh_at.len() >= MAX_BOUNDED_MAP_CAP {
                return false;
            }
        }
        if let Some(&prev) = self.token_refresh_at.get(&peer_id) {
            if now_sec.saturating_sub(prev) < TOKEN_REFRESH_COOLDOWN_SEC {
                return false;
            }
        }
        self.token_refresh_at.insert(peer_id, now_sec);
        true
    }

    fn allow_rest_messages(&mut self, peer_id: u64, now: Instant) -> bool {
        if self.rest_msg_rates.len() >= MAX_BOUNDED_MAP_CAP
            && !self.rest_msg_rates.contains_key(&peer_id)
        {
            self.rest_msg_rates
                .retain(|_, b| now.saturating_duration_since(b.last) < Duration::from_secs(60));
            if self.rest_msg_rates.len() >= MAX_BOUNDED_MAP_CAP {
                return false;
            }
        }
        let b = self
            .rest_msg_rates
            .entry(peer_id)
            .or_insert_with(|| SimpleBucket::new(5.0, 0.5));
        b.take(now)
    }

    fn allow_rest_presence(&mut self, peer_id: u64, now: Instant) -> bool {
        if self.rest_presence_rates.len() >= MAX_BOUNDED_MAP_CAP
            && !self.rest_presence_rates.contains_key(&peer_id)
        {
            self.rest_presence_rates
                .retain(|_, b| now.saturating_duration_since(b.last) < Duration::from_secs(60));
            if self.rest_presence_rates.len() >= MAX_BOUNDED_MAP_CAP {
                return false;
            }
        }
        let b = self
            .rest_presence_rates
            .entry(peer_id)
            .or_insert_with(|| SimpleBucket::new(3.0, 0.2));
        b.take(now)
    }
}

struct EdgeShared {
    hub: Arc<Hub>,
    keyring: KeyRing,
    pow_difficulty: u8,
    pow_sem: Semaphore,
    guards: StdMutex<EdgeGuards>,
    now_unix_offset_sec: Arc<AtomicI64>,
    trusted_proxy_cidr: Option<IpNet>,
}

impl EdgeShared {
    fn adjusted_now_sec(&self) -> u32 {
        let base = now_unix_sec() as i64;
        let off = self.now_unix_offset_sec.load(Ordering::Acquire);
        base.saturating_add(off).clamp(1, i64::from(u32::MAX)) as u32
    }
}

#[derive(Debug)]
struct SwapCertResolver {
    current: Arc<ArcSwap<CertifiedKey>>,
}

impl ResolvesServerCert for SwapCertResolver {
    fn resolve(&self, _client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        Some(self.current.load_full())
    }
}

fn load_certified_key(cert_path: &Path, key_path: &Path) -> Result<(CertifiedKey, i64), String> {
    let cert_bytes = fs::read(cert_path)
        .map_err(|e| format!("read cert {} failed: {e}", cert_path.display()))?;
    let key_bytes =
        fs::read(key_path).map_err(|e| format!("read key {} failed: {e}", key_path.display()))?;

    let mut cert_reader = BufReader::new(cert_bytes.as_slice());
    let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut cert_reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("parse cert pem failed: {e}"))?;
    if certs.is_empty() {
        return Err("no certificates found in PEM".to_string());
    }

    let mut key_reader = BufReader::new(key_bytes.as_slice());
    let key: PrivateKeyDer<'static> = rustls_pemfile::private_key(&mut key_reader)
        .map_err(|e| format!("parse key pem failed: {e}"))?
        .ok_or_else(|| "no private key found in PEM".to_string())?;

    let provider = rustls::crypto::aws_lc_rs::default_provider();
    let signing_key = provider
        .key_provider
        .load_private_key(key)
        .map_err(|e| format!("load signing key failed: {e}"))?;

    let expiry_ts = parse_der_cert_not_after_unix(certs[0].as_ref()).unwrap_or(0);
    Ok((CertifiedKey::new(certs, signing_key), expiry_ts))
}

/// Minimal zero-dep ASN.1 DER scanner extracting `notAfter` Unix timestamp from X.509 certificate.
fn parse_der_cert_not_after_unix(der: &[u8]) -> Option<i64> {
    fn read_tlv(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let &tag = data.first()?;
        let &len_b = data.get(1)?;
        let (len, hdr) = if len_b & 0x80 == 0 {
            (usize::from(len_b), 2usize)
        } else {
            let n = usize::from(len_b & 0x7F);
            if n == 0 || n > 4 || data.len() < 2 + n {
                return None;
            }
            let mut v = 0usize;
            for &b in &data[2..2 + n] {
                v = (v << 8) | usize::from(b);
            }
            (v, 2 + n)
        };
        let end = hdr.checked_add(len)?;
        if end > data.len() {
            return None;
        }
        Some((tag, &data[hdr..end], &data[end..]))
    }

    fn parse_time(tag: u8, bytes: &[u8]) -> Option<i64> {
        let s = std::str::from_utf8(bytes).ok()?;
        let (y, rest) = if tag == 0x17 && s.len() >= 13 {
            // UTCTime: YYMMDDHHMMSSZ
            let yy: i32 = s[0..2].parse().ok()?;
            let year = if yy >= 50 { 1900 + yy } else { 2000 + yy };
            (year, &s[2..])
        } else if tag == 0x18 && s.len() >= 15 {
            // GeneralizedTime: YYYYMMDDHHMMSSZ
            (s[0..4].parse().ok()?, &s[4..])
        } else {
            return None;
        };
        let mo: i64 = rest.get(0..2)?.parse().ok()?;
        let da: i64 = rest.get(2..4)?.parse().ok()?;
        let hh: i64 = rest.get(4..6)?.parse().ok()?;
        let mm: i64 = rest.get(6..8)?.parse().ok()?;
        let ss: i64 = rest.get(8..10)?.parse().ok()?;
        // Civil date to days since 1970-01-01 (Howard Hinnant algorithm)
        let y_adj = i64::from(y) - i64::from(mo <= 2);
        let era = y_adj.div_euclid(400);
        let yoe = y_adj - era * 400;
        let mp = mo + if mo > 2 { -3 } else { 9 };
        let doy = (153 * mp + 2) / 5 + da - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
    }

    let (t_cert, cert_body, _) = read_tlv(der)?;
    if t_cert != 0x30 {
        return None;
    }
    let (t_tbs, mut cur, _) = read_tlv(cert_body)?;
    if t_tbs != 0x30 {
        return None;
    }
    // Optional [0] version
    if cur.first() == Some(&0xA0) {
        let (_, _, rest) = read_tlv(cur)?;
        cur = rest;
    }
    // Skip serialNumber, signature, issuer
    for _ in 0..3 {
        let (_, _, rest) = read_tlv(cur)?;
        cur = rest;
    }
    // Validity SEQUENCE { notBefore, notAfter }
    let (t_val, val_body, _) = read_tlv(cur)?;
    if t_val != 0x30 {
        return None;
    }
    let (_, _, rest) = read_tlv(val_body)?;
    let (t_after, after_bytes, _) = read_tlv(rest)?;
    parse_time(t_after, after_bytes)
}

fn tune_accepted_tcp(stream: &TcpStream, tcp_sndbuf: Option<usize>) {
    let sock = SockRef::from(stream);
    let _ = sock.set_nodelay(true);
    if let Some(sz) = tcp_sndbuf {
        let _ = sock.set_send_buffer_size(sz);
    }
    let ka = TcpKeepalive::new()
        .with_time(Duration::from_secs(30))
        .with_interval(Duration::from_secs(10));
    #[cfg(target_os = "linux")]
    let ka = ka.with_retries(3);
    let _ = sock.set_tcp_keepalive(&ka);
    #[cfg(target_os = "linux")]
    let _ = sock.set_tcp_user_timeout(Some(Duration::from_secs(20)));
}

struct ActiveConnGuard {
    hub: Arc<Hub>,
}

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.hub
            .metrics
            .active_conns
            .fetch_sub(1, Ordering::Relaxed);
    }
}

fn json_response(status: StatusCode, body: Bytes) -> Response<Full<Bytes>> {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Full::new(body))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::from_static(b"{}"))))
}

fn status_response(
    status: StatusCode,
    msg: &'static str,
    retry_after: Option<&'static str>,
) -> Response<Full<Bytes>> {
    let mut b = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "text/plain; charset=utf-8");
    if let Some(ra) = retry_after {
        b = b.header(RETRY_AFTER, ra);
    }
    b.body(Full::new(Bytes::from_static(msg.as_bytes())))
        .unwrap_or_else(|_| Response::new(Full::new(Bytes::new())))
}

fn extract_effective_ip(
    peer_ip: IpAddr,
    req: &Request<Incoming>,
    trusted_proxy: Option<IpNet>,
) -> IpAddr {
    let canonical = peer_ip.to_canonical();
    if let Some(cidr) = trusted_proxy {
        if cidr.contains(&canonical) {
            if let Some(xff) = req
                .headers()
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
            {
                if let Some(first) = xff.split(',').next().map(str::trim) {
                    if let Ok(parsed) = first.parse::<IpAddr>() {
                        return parsed.to_canonical();
                    }
                }
            }
        }
    }
    canonical
}

fn verify_bearer_auth(shared: &EdgeShared, req: &Request<Incoming>) -> Result<u64, StatusCode> {
    let hdr = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let token_b64 = hdr
        .strip_prefix("Bearer ")
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let raw = decode_token_b64(token_b64).map_err(|_| StatusCode::UNAUTHORIZED)?;
    let claims = shared
        .keyring
        .verify_token(&raw, shared.adjusted_now_sec())
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    if shared.hub.is_peer_revoked(claims.peer_id) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(claims.peer_id)
}

fn parse_query_params(query: Option<&str>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Some(q) = query else {
        return map;
    };
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            map.insert(k.to_string(), v.to_string());
        }
    }
    map
}

fn parse_opt_query_u64(q: &HashMap<String, String>, key: &str) -> Result<Option<u64>, ()> {
    match q.get(key) {
        None => Ok(None),
        Some(v) => v.parse::<u64>().map(Some).map_err(|_| ()),
    }
}

fn parse_opt_query_u32(q: &HashMap<String, String>, key: &str) -> Result<Option<u32>, ()> {
    match q.get(key) {
        None => Ok(None),
        Some(v) => v.parse::<u32>().map(Some).map_err(|_| ()),
    }
}

fn parse_opt_query_usize(q: &HashMap<String, String>, key: &str) -> Result<Option<usize>, ()> {
    match q.get(key) {
        None => Ok(None),
        Some(v) => v.parse::<usize>().map(Some).map_err(|_| ()),
    }
}

fn parse_opt_query_bool(q: &HashMap<String, String>, key: &str) -> Result<bool, ()> {
    match q.get(key).map(String::as_str) {
        None | Some("0") | Some("false") => Ok(false),
        Some("1") | Some("true") => Ok(true),
        Some(_) => Err(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WriteOutcome {
    Written,
    CloseRequested,
    HardDrop,
}

async fn write_batch_checked<W: AsyncWrite + Unpin>(
    ws_write: &mut WebSocketWrite<W>,
    direct: Option<Bytes>,
    pending_frame: &mut Option<OutMsg>,
    rx: &mut mpsc::Receiver<OutMsg>,
    ctrl: &Arc<SessionControl>,
) -> WriteOutcome {
    if ctrl.close_code.load(Ordering::Acquire) != 0 {
        return WriteOutcome::CloseRequested;
    }

    let mut batch: Vec<Bytes> = Vec::with_capacity(MAX_BATCH_FRAMES);
    let mut total_bytes = 0usize;

    if let Some(d) = direct {
        total_bytes += d.len();
        batch.push(d);
    }

    if let Some(p) = pending_frame.take() {
        if let Ok(raw) = p.to_wire_bytes() {
            if batch.is_empty()
                || (batch.len() < MAX_BATCH_FRAMES && total_bytes + raw.len() <= MAX_BATCH_BYTES)
            {
                total_bytes += raw.len();
                batch.push(raw);
            } else {
                *pending_frame = Some(p);
            }
        }
    }

    while batch.len() < MAX_BATCH_FRAMES && pending_frame.is_none() {
        match rx.try_recv() {
            Ok(msg) => {
                if let Ok(raw) = msg.to_wire_bytes() {
                    if batch.is_empty() || total_bytes + raw.len() <= MAX_BATCH_BYTES {
                        total_bytes += raw.len();
                        batch.push(raw);
                    } else {
                        // Overflow saved in pending_frame — drained BEFORE next select!
                        *pending_frame = Some(msg);
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }

    if batch.is_empty() {
        return WriteOutcome::Written;
    }

    write_raw_slice_checked(ws_write, &batch, ctrl).await
}

async fn write_raw_slice_checked<W: AsyncWrite + Unpin>(
    ws_write: &mut WebSocketWrite<W>,
    frames: &[Bytes],
    ctrl: &Arc<SessionControl>,
) -> WriteOutcome {
    if ctrl.close_code.load(Ordering::Acquire) != 0 {
        return WriteOutcome::CloseRequested;
    }

    let write_fut = async {
        for raw in frames {
            ws_write
                .write_frame(Frame::binary(Payload::Borrowed(raw.as_ref())))
                .await?;
        }
        ws_write.flush().await
    };
    tokio::pin!(write_fut);
    let deadline = tokio::time::sleep(WS_WRITE_TIMEOUT);
    tokio::pin!(deadline);

    tokio::select! {
        res = &mut write_fut => match res {
            Ok(()) => WriteOutcome::Written,
            Err(_) => WriteOutcome::HardDrop,
        },
        _ = &mut deadline => WriteOutcome::HardDrop,
        _ = ctrl.close_notify.notified() => {
            // 500ms grace to reach a clean frame boundary before send_close_with_timeout
            match tokio::time::timeout(Duration::from_millis(500), &mut write_fut).await {
                Ok(Ok(())) => WriteOutcome::CloseRequested,
                _ => WriteOutcome::HardDrop,
            }
        }
    }
}

/// Chunked Welcome + inline_frames (0..=16) WITHOUT rx.try_recv() between chunks!
async fn write_welcome_and_inline_chunks<W: AsyncWrite + Unpin>(
    ws_write: &mut WebSocketWrite<W>,
    welcome_bytes: Bytes,
    inline_frames: &[Arc<Bytes>],
    ctrl: &Arc<SessionControl>,
) -> WriteOutcome {
    let mut chunk: Vec<Bytes> = Vec::with_capacity(MAX_BATCH_FRAMES);
    let mut chunk_bytes = welcome_bytes.len();
    chunk.push(welcome_bytes);

    for f in inline_frames {
        let b: Bytes = (**f).clone();
        if chunk.len() >= MAX_BATCH_FRAMES || chunk_bytes + b.len() > MAX_BATCH_BYTES {
            let outcome = write_raw_slice_checked(ws_write, &chunk, ctrl).await;
            if outcome != WriteOutcome::Written {
                return outcome;
            }
            chunk.clear();
            chunk_bytes = 0;
        }
        chunk_bytes += b.len();
        chunk.push(b);
    }

    if !chunk.is_empty() {
        write_raw_slice_checked(ws_write, &chunk, ctrl).await
    } else {
        WriteOutcome::Written
    }
}

async fn send_close_with_timeout<W: AsyncWrite + Unpin>(
    ws_write: &mut WebSocketWrite<W>,
    code: u16,
    ctrl: Option<&SessionControl>,
) {
    let _ = tokio::time::timeout(Duration::from_millis(500), async {
        if code == CLOSE_DRAIN {
            let (min_ms, max_ms) = ctrl.map(|c| c.drain_range()).unwrap_or((500, 10_000));
            if let Ok(drain_bytes) = (ServerFrame::Drain {
                reconnect_min_ms: min_ms,
                reconnect_max_ms: max_ms,
            })
            .encode()
            {
                let _ = ws_write
                    .write_frame(Frame::binary(Payload::Borrowed(drain_bytes.as_ref())))
                    .await;
            }
        }
        let reason: &[u8] = match code {
            CLOSE_DRAIN => b"drain",
            CLOSE_TOKEN_EXPIRED => b"token_expired",
            CLOSE_TOKEN_REVOKED => b"revoked",
            CLOSE_UNSUPPORTED_PROTO => b"unsupported_proto",
            CLOSE_RATE_LIMITED => b"rate_limited",
            _ => b"bye",
        };
        let _ = ws_write.write_frame(Frame::close(code, reason)).await;
        let _ = ws_write.flush().await;
    })
    .await;
}

async fn ws_steady_loop<S>(
    mut ws_read: fastwebsockets::WebSocketRead<tokio::io::ReadHalf<S>>,
    mut ws_write: WebSocketWrite<WriteHalf<S>>,
    mut rx: mpsc::Receiver<OutMsg>,
    ctrl: Arc<SessionControl>,
    shared: Arc<EdgeShared>,
    session_id: u64,
    peer_id: u64,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let mut pending_frame: Option<OutMsg> = None;
    let mut last_rfc_ping: Option<Instant> = None;
    let mut last_app_ping: Option<Instant> = None;
    let mut noop_send = |_frame: Frame<'_>| async { Ok::<_, WebSocketError>(()) };

    'outer: loop {
        // Check pending_frame and close_code before starting a new read_frame
        while pending_frame.is_some() {
            match write_batch_checked(&mut ws_write, None, &mut pending_frame, &mut rx, &ctrl).await
            {
                WriteOutcome::Written => {}
                WriteOutcome::CloseRequested => {
                    let code = ctrl.close_code.load(Ordering::Acquire);
                    send_close_with_timeout(&mut ws_write, code, Some(&ctrl)).await;
                    break 'outer;
                }
                WriteOutcome::HardDrop => break 'outer,
            }
        }

        let pre_close = ctrl.close_code.load(Ordering::Acquire);
        if pre_close != 0 {
            send_close_with_timeout(&mut ws_write, pre_close, Some(&ctrl)).await;
            break 'outer;
        }

        let read_fut = ws_read.read_frame(&mut noop_send);
        tokio::pin!(read_fut);
        let idle_sleep = tokio::time::sleep(WS_IDLE_TIMEOUT);
        tokio::pin!(idle_sleep);

        let frame_res = loop {
            // Priority 1: Drain any overflow pending_frame BEFORE entering select!
            if pending_frame.is_some() {
                match write_batch_checked(&mut ws_write, None, &mut pending_frame, &mut rx, &ctrl)
                    .await
                {
                    WriteOutcome::Written => continue,
                    WriteOutcome::CloseRequested => {
                        let code = ctrl.close_code.load(Ordering::Acquire);
                        send_close_with_timeout(&mut ws_write, code, Some(&ctrl)).await;
                        break 'outer;
                    }
                    WriteOutcome::HardDrop => break 'outer,
                }
            }

            let cur_close = ctrl.close_code.load(Ordering::Acquire);
            if cur_close != 0 {
                send_close_with_timeout(&mut ws_write, cur_close, Some(&ctrl)).await;
                break 'outer;
            }

            tokio::select! {
                res = &mut read_fut => break res,
                maybe_out = rx.recv() => {
                    let Some(out_msg) = maybe_out else {
                        break 'outer;
                    };
                    pending_frame = Some(out_msg);
                }
                _ = ctrl.close_notify.notified() => {
                    let code = ctrl.close_code.load(Ordering::Acquire);
                    if code != 0 {
                        send_close_with_timeout(&mut ws_write, code, Some(&ctrl)).await;
                        break 'outer;
                    }
                }
                _ = &mut idle_sleep => {
                    send_close_with_timeout(&mut ws_write, 1000, Some(&ctrl)).await;
                    break 'outer;
                }
            }
        };

        let frame = match frame_res {
            Ok(f) => f,
            Err(_) => break 'outer,
        };

        if !frame.fin {
            send_close_with_timeout(&mut ws_write, CLOSE_BAD_PROTOCOL, Some(&ctrl)).await;
            break 'outer;
        }

        match frame.opcode {
            OpCode::Close => {
                send_close_with_timeout(&mut ws_write, 1000, Some(&ctrl)).await;
                break 'outer;
            }
            OpCode::Ping => {
                let now = Instant::now();
                if last_rfc_ping
                    .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(5))
                {
                    send_close_with_timeout(&mut ws_write, CLOSE_RATE_LIMITED, Some(&ctrl)).await;
                    break 'outer;
                }
                last_rfc_ping = Some(now);
                let pong_res = tokio::time::timeout(WS_WRITE_TIMEOUT, async {
                    ws_write
                        .write_frame(Frame::pong(Payload::Borrowed(&frame.payload)))
                        .await?;
                    ws_write.flush().await
                })
                .await;
                if !matches!(pong_res, Ok(Ok(()))) {
                    break 'outer;
                }
            }
            OpCode::Pong => {}
            OpCode::Text | OpCode::Continuation => {
                send_close_with_timeout(&mut ws_write, CLOSE_BAD_PROTOCOL, Some(&ctrl)).await;
                break 'outer;
            }
            OpCode::Binary => {
                let decoded = match ClientFrame::decode(&frame.payload) {
                    Ok(cf) => cf,
                    Err(ProtoError::UnsupportedVersion(_)) => {
                        send_close_with_timeout(
                            &mut ws_write,
                            CLOSE_UNSUPPORTED_PROTO,
                            Some(&ctrl),
                        )
                        .await;
                        break 'outer;
                    }
                    Err(_) => {
                        send_close_with_timeout(&mut ws_write, CLOSE_BAD_PROTOCOL, Some(&ctrl))
                            .await;
                        break 'outer;
                    }
                };

                let direct_reply = match decoded {
                    ClientFrame::Hello { .. } => {
                        send_close_with_timeout(&mut ws_write, CLOSE_BAD_PROTOCOL, Some(&ctrl))
                            .await;
                        break 'outer;
                    }
                    ClientFrame::SendMsg {
                        channel_id,
                        client_msg_id,
                        body,
                    } => {
                        let ack = shared.hub.handle_send_msg(
                            session_id,
                            peer_id,
                            channel_id,
                            client_msg_id,
                            &body,
                        );
                        ack.encode().ok()
                    }
                    ClientFrame::SetActivity {
                        req_id,
                        callsign,
                        edition,
                        in_game,
                        allow_invites,
                        location,
                        active_channel_id,
                    } => {
                        let ack = shared.hub.handle_set_activity(
                            session_id,
                            peer_id,
                            req_id,
                            &callsign,
                            edition,
                            in_game,
                            allow_invites,
                            &location,
                            active_channel_id,
                        );
                        ack.encode().ok()
                    }
                    ClientFrame::Ping { nonce } => {
                        let now = Instant::now();
                        if last_app_ping.is_some_and(|t| {
                            now.saturating_duration_since(t) < Duration::from_secs(5)
                        }) {
                            send_close_with_timeout(&mut ws_write, CLOSE_RATE_LIMITED, Some(&ctrl))
                                .await;
                            break 'outer;
                        }
                        last_app_ping = Some(now);
                        shared.hub.handle_ping(nonce).encode().ok()
                    }
                    ClientFrame::SignalSend {
                        signal_id,
                        target_peer_id,
                        kind,
                        payload,
                    } => {
                        let ack = shared.hub.handle_signal_send(
                            peer_id,
                            signal_id,
                            target_peer_id,
                            kind,
                            payload,
                        );
                        ack.encode().ok()
                    }
                };

                if let Some(reply_bytes) = direct_reply {
                    match write_batch_checked(
                        &mut ws_write,
                        Some(reply_bytes),
                        &mut pending_frame,
                        &mut rx,
                        &ctrl,
                    )
                    .await
                    {
                        WriteOutcome::Written => {}
                        WriteOutcome::CloseRequested => {
                            let code = ctrl.close_code.load(Ordering::Acquire);
                            send_close_with_timeout(&mut ws_write, code, Some(&ctrl)).await;
                            break 'outer;
                        }
                        WriteOutcome::HardDrop => break 'outer,
                    }
                }
            }
        }
    }
}

async fn run_ws_session(
    upgrade_fut: fastwebsockets::upgrade::UpgradeFut,
    remote_ip: IpAddr,
    shared: Arc<EdgeShared>,
    _conn_guard: ActiveConnGuard,
) {
    let Ok(Ok(mut ws)) = tokio::time::timeout(Duration::from_secs(5), upgrade_fut).await else {
        return;
    };
    ws.set_auto_pong(false);
    ws.set_auto_close(false);
    ws.set_max_message_size(MAX_WS_FRAME_BYTES);
    ws.set_writev(false);

    let (mut ws_read, mut ws_write) = ws.split(tokio::io::split);
    let mut noop_send = |_frame: Frame<'_>| async { Ok::<_, WebSocketError>(()) };

    // Wait up to 5s for mandatory initial Hello frame
    let first_frame = match tokio::time::timeout(
        Duration::from_secs(5),
        ws_read.read_frame(&mut noop_send),
    )
    .await
    {
        Ok(Ok(f)) => f,
        _ => return,
    };

    if !first_frame.fin || first_frame.opcode != OpCode::Binary {
        send_close_with_timeout(&mut ws_write, CLOSE_BAD_PROTOCOL, None).await;
        return;
    }

    let hello = match ClientFrame::decode(&first_frame.payload) {
        Ok(ClientFrame::Hello {
            proto_v,
            token,
            callsign,
            edition,
            in_game,
            allow_invites,
            location,
            channel_id,
            last_applied_seq,
        }) => (
            proto_v,
            token,
            callsign,
            edition,
            in_game,
            allow_invites,
            location,
            channel_id,
            last_applied_seq,
        ),
        Err(ProtoError::UnsupportedVersion(_)) => {
            send_close_with_timeout(&mut ws_write, CLOSE_UNSUPPORTED_PROTO, None).await;
            return;
        }
        _ => {
            send_close_with_timeout(&mut ws_write, CLOSE_BAD_PROTOCOL, None).await;
            return;
        }
    };

    let (
        proto_v,
        token,
        callsign,
        edition,
        in_game,
        allow_invites,
        location,
        channel_id,
        last_applied_seq,
    ) = hello;

    if proto_v != PROTO_VERSION {
        send_close_with_timeout(&mut ws_write, CLOSE_UNSUPPORTED_PROTO, None).await;
        return;
    }

    let now_sec = shared.adjusted_now_sec();
    let claims = match shared.keyring.verify_token(&token, now_sec) {
        Ok(c) => c,
        Err(ProtoError::InvalidToken("unsupported token version" | "zero peer_id")) => {
            send_close_with_timeout(&mut ws_write, CLOSE_BAD_PROTOCOL, None).await;
            return;
        }
        Err(ProtoError::TokenExpired | ProtoError::InvalidToken(_)) => {
            // Unknown kid (key rotated) or bad HMAC triggers client re-mint via 4401
            send_close_with_timeout(&mut ws_write, CLOSE_TOKEN_EXPIRED, None).await;
            return;
        }
        Err(_) => {
            send_close_with_timeout(&mut ws_write, CLOSE_BAD_PROTOCOL, None).await;
            return;
        }
    };

    if shared.hub.is_peer_revoked(claims.peer_id) {
        send_close_with_timeout(&mut ws_write, CLOSE_TOKEN_REVOKED, None).await;
        return;
    }

    let refreshed_token = if shared.keyring.needs_refresh(&claims, now_sec) {
        let allowed = shared
            .guards
            .lock()
            .ok()
            .is_some_and(|mut g| g.allow_token_refresh(claims.peer_id, u64::from(now_sec)));
        if allowed {
            shared
                .keyring
                .mint_token(claims.peer_id, now_sec, MAX_TOKEN_TTL_SEC)
                .ok()
        } else {
            None
        }
    } else {
        None
    };

    let sub = match shared.hub.subscribe(
        claims.peer_id,
        remote_ip,
        callsign,
        edition,
        in_game,
        allow_invites,
        location,
        channel_id,
        last_applied_seq,
        refreshed_token,
    ) {
        Ok(s) => s,
        Err(close_code) => {
            send_close_with_timeout(&mut ws_write, close_code, None).await;
            return;
        }
    };

    let Ok(welcome_bytes) = sub.welcome.encode() else {
        send_close_with_timeout(&mut ws_write, CLOSE_BAD_PROTOCOL, Some(&sub.ctrl)).await;
        return;
    };

    // Send Welcome + inline_frames in chunked batches WITHOUT rx.try_recv() between chunks
    match write_welcome_and_inline_chunks(
        &mut ws_write,
        welcome_bytes,
        &sub.inline_frames,
        &sub.ctrl,
    )
    .await
    {
        WriteOutcome::Written => {}
        WriteOutcome::CloseRequested => {
            let code = sub.ctrl.close_code.load(Ordering::Acquire);
            send_close_with_timeout(&mut ws_write, code, Some(&sub.ctrl)).await;
            return;
        }
        WriteOutcome::HardDrop => return,
    }

    let session_id = sub.ctrl.session_id;
    let peer_id = claims.peer_id;
    let _guard = sub.guard;
    ws_steady_loop(
        ws_read, ws_write, sub.rx, sub.ctrl, shared, session_id, peer_id,
    )
    .await;
}

async fn handle_http_request(
    mut req: Request<Incoming>,
    peer_ip: IpAddr,
    shared: Arc<EdgeShared>,
    conn_guard_slot: Arc<StdMutex<Option<ActiveConnGuard>>>,
) -> Result<Response<Full<Bytes>>, hyper::Error> {
    if req.headers().len() > MAX_HTTP_HEADERS {
        return Ok(status_response(
            StatusCode::REQUEST_HEADER_FIELDS_TOO_LARGE,
            "too many headers",
            None,
        ));
    }

    let remote_ip = extract_effective_ip(peer_ip, &req, shared.trusted_proxy_cidr);
    if shared.hub.is_ip_banned(remote_ip) {
        return Ok(status_response(StatusCode::FORBIDDEN, "banned", None));
    }

    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = req.uri().query().map(str::to_string);

    // WebSocket Upgrade on /v1/ws
    if method == Method::GET
        && path == "/v1/ws"
        && fastwebsockets::upgrade::is_upgrade_request(&req)
    {
        if shared.hub.is_draining() {
            return Ok(status_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "draining",
                Some("5"),
            ));
        }
        let Ok((resp, upgrade_fut)) = fastwebsockets::upgrade::upgrade(&mut req) else {
            return Ok(status_response(
                StatusCode::BAD_REQUEST,
                "ws upgrade failed",
                None,
            ));
        };
        let ws_guard = conn_guard_slot
            .lock()
            .ok()
            .and_then(|mut g| g.take())
            .unwrap_or_else(|| {
                shared
                    .hub
                    .metrics
                    .active_conns
                    .fetch_add(1, Ordering::Relaxed);
                ActiveConnGuard {
                    hub: Arc::clone(&shared.hub),
                }
            });
        let shared_c = Arc::clone(&shared);
        tokio::spawn(Box::pin(run_ws_session(
            upgrade_fut,
            remote_ip,
            shared_c,
            ws_guard,
        )));
        let (parts, _) = resp.into_parts();
        return Ok(Response::from_parts(parts, Full::new(Bytes::new())));
    }

    match (method, path.as_str()) {
        (Method::GET, "/v1/challenge") => {
            let challenge_id: u64 = rand::random();
            let now_sec = shared.adjusted_now_sec();
            let Ok(ch) =
                shared
                    .keyring
                    .issue_challenge(challenge_id, now_sec, shared.pow_difficulty)
            else {
                return Ok(status_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "challenge error",
                    None,
                ));
            };
            let dto = ChallengeResponse {
                challenge_id: ch.challenge_id,
                ts_sec: ch.ts_sec,
                difficulty: ch.difficulty,
                mac_b64: encode_mac_b64(&ch.mac),
            };
            let raw = serde_json::to_vec(&dto).unwrap_or_else(|_| b"{}".to_vec());
            Ok(json_response(StatusCode::OK, Bytes::from(raw)))
        }
        (Method::POST, "/v1/token") => {
            let limited = Limited::new(req.into_body(), MAX_HTTP_BODY_BYTES);
            let collected =
                match tokio::time::timeout(Duration::from_secs(5), limited.collect()).await {
                    Ok(Ok(c)) => c.to_bytes(),
                    Ok(Err(_)) => {
                        return Ok(status_response(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "body too large",
                            None,
                        ));
                    }
                    Err(_) => {
                        return Ok(status_response(
                            StatusCode::REQUEST_TIMEOUT,
                            "body timeout",
                            None,
                        ));
                    }
                };

            let Ok(dto) = serde_json::from_slice::<TokenMintRequest>(&collected) else {
                return Ok(status_response(StatusCode::BAD_REQUEST, "bad json", None));
            };
            let Ok(mac) = decode_mac_b64(&dto.mac_b64) else {
                return Ok(status_response(StatusCode::BAD_REQUEST, "bad mac", None));
            };
            let ch = PowChallenge {
                challenge_id: dto.challenge_id,
                ts_sec: dto.ts_sec,
                difficulty: dto.difficulty,
                mac,
            };

            let Ok(_pow_permit) = shared.pow_sem.acquire().await else {
                return Ok(status_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "busy",
                    Some("2"),
                ));
            };
            let now_sec = shared.adjusted_now_sec();
            if shared
                .keyring
                .verify_challenge_and_pow(&ch, dto.nonce, now_sec)
                .is_err()
            {
                return Ok(status_response(
                    StatusCode::BAD_REQUEST,
                    "invalid challenge or pow",
                    None,
                ));
            }

            let challenge_res = {
                let Ok(mut g) = shared.guards.lock() else {
                    return Ok(status_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "lock error",
                        None,
                    ));
                };
                g.record_used_challenge(dto.challenge_id, u64::from(now_sec))
            };
            match challenge_res {
                Ok(true) => {}
                Ok(false) => {
                    return Ok(status_response(
                        StatusCode::CONFLICT,
                        "challenge already used",
                        None,
                    ));
                }
                Err(()) => {
                    return Ok(status_response(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "challenge cache full",
                        Some("5"),
                    ));
                }
            }

            let peer_id = loop {
                let v: u64 = rand::random();
                if v != 0 {
                    break v;
                }
            };
            let Ok(raw_tok) = shared
                .keyring
                .mint_token(peer_id, now_sec, MAX_TOKEN_TTL_SEC)
            else {
                return Ok(status_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "mint failed",
                    None,
                ));
            };
            let resp_dto = TokenMintResponse {
                peer_id,
                token_b64: encode_token_b64(&raw_tok),
                exp: now_sec.saturating_add(MAX_TOKEN_TTL_SEC),
            };
            let body = serde_json::to_vec(&resp_dto).unwrap_or_else(|_| b"{}".to_vec());
            Ok(json_response(StatusCode::OK, Bytes::from(body)))
        }
        (Method::GET, "/v1/presence") => {
            let peer_id = match verify_bearer_auth(&shared, &req) {
                Ok(p) => p,
                Err(code) => return Ok(status_response(code, "unauthorized", None)),
            };
            let allowed = shared
                .guards
                .lock()
                .ok()
                .is_some_and(|mut g| g.allow_rest_presence(peer_id, Instant::now()));
            if !allowed {
                return Ok(status_response(
                    StatusCode::TOO_MANY_REQUESTS,
                    "rate limited",
                    Some("5"),
                ));
            }
            let q = parse_query_params(query.as_deref());
            let Ok(page_opt) = parse_opt_query_u32(&q, "page") else {
                return Ok(status_response(StatusCode::BAD_REQUEST, "bad page", None));
            };
            let Ok(limit_opt) = parse_opt_query_usize(&q, "limit") else {
                return Ok(status_response(StatusCode::BAD_REQUEST, "bad limit", None));
            };
            let Ok(in_game) = parse_opt_query_bool(&q, "in_game") else {
                return Ok(status_response(
                    StatusCode::BAD_REQUEST,
                    "bad in_game",
                    None,
                ));
            };
            let page = page_opt.unwrap_or(0);
            let limit = limit_opt.unwrap_or(30).clamp(1, 30);
            let json = shared.hub.query_presence_json(page, limit, in_game);
            Ok(json_response(StatusCode::OK, json))
        }
        (Method::GET, p) if p.starts_with("/v1/channels/") && p.ends_with("/messages") => {
            let peer_id = match verify_bearer_auth(&shared, &req) {
                Ok(p) => p,
                Err(code) => return Ok(status_response(code, "unauthorized", None)),
            };
            let allowed = shared
                .guards
                .lock()
                .ok()
                .is_some_and(|mut g| g.allow_rest_messages(peer_id, Instant::now()));
            if !allowed {
                return Ok(status_response(
                    StatusCode::TOO_MANY_REQUESTS,
                    "rate limited",
                    Some("2"),
                ));
            }
            let id_str = &p["/v1/channels/".len()..p.len() - "/messages".len()];
            let Ok(channel_id) = id_str.parse::<u16>() else {
                return Ok(status_response(StatusCode::NOT_FOUND, "bad channel", None));
            };
            let q = parse_query_params(query.as_deref());
            let Ok(after) = parse_opt_query_u64(&q, "after") else {
                return Ok(status_response(StatusCode::BAD_REQUEST, "bad after", None));
            };
            let Ok(before) = parse_opt_query_u64(&q, "before") else {
                return Ok(status_response(StatusCode::BAD_REQUEST, "bad before", None));
            };
            let Ok(limit_opt) = parse_opt_query_usize(&q, "limit") else {
                return Ok(status_response(StatusCode::BAD_REQUEST, "bad limit", None));
            };
            let limit = limit_opt.unwrap_or(50);

            match shared
                .hub
                .query_channel_messages(channel_id, after, before, limit)
                .await
            {
                Ok(dto) => {
                    let body = serde_json::to_vec(&dto).unwrap_or_else(|_| b"{}".to_vec());
                    Ok(json_response(StatusCode::OK, Bytes::from(body)))
                }
                Err(400) => Ok(status_response(StatusCode::BAD_REQUEST, "bad query", None)),
                Err(404) => Ok(status_response(StatusCode::NOT_FOUND, "not found", None)),
                Err(503) => Ok(status_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "degraded",
                    Some("5"),
                )),
                Err(_) => Ok(status_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    None,
                )),
            }
        }
        _ => Ok(status_response(StatusCode::NOT_FOUND, "not found", None)),
    }
}

pub async fn start_edge_server(cfg: EdgeConfig, hub: Arc<Hub>) -> Result<EdgeServerHandle, String> {
    let (initial_ck, initial_exp) = load_certified_key(&cfg.cert_path, &cfg.key_path)?;
    hub.metrics
        .cert_expiry_ts
        .store(initial_exp, Ordering::Relaxed);

    let cert_swap = Arc::new(ArcSwap::from_pointee(initial_ck));
    let resolver = Arc::new(SwapCertResolver {
        current: Arc::clone(&cert_swap),
    });

    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let ticketer = rustls::crypto::aws_lc_rs::Ticketer::new()
        .map_err(|e| format!("create rustls ticketer failed: {e}"))?;
    let mut tls_cfg = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| format!("tls versions failed: {e}"))?
        .with_no_client_auth()
        .with_cert_resolver(resolver);
    tls_cfg.ticketer = ticketer;
    let tls_acceptor = TlsAcceptor::from(Arc::new(tls_cfg));

    let tcp_sndbuf = std::env::var("MOLO_TCP_SNDBUF")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|&v| v >= 4096);

    let sock = Socket::new(
        Domain::for_address(cfg.bind_addr),
        Type::STREAM,
        Some(Protocol::TCP),
    )
    .map_err(|e| format!("create edge socket failed: {e}"))?;
    #[cfg(unix)]
    let _ = sock.set_reuse_address(true);
    sock.set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking failed: {e}"))?;
    sock.bind(&cfg.bind_addr.into())
        .map_err(|e| format!("bind edge {} failed: {e}", cfg.bind_addr))?;
    sock.listen(4096)
        .map_err(|e| format!("listen(4096) edge {} failed: {e}", cfg.bind_addr))?;
    let std_listener: std::net::TcpListener = sock.into();
    let listener = TcpListener::from_std(std_listener)
        .map_err(|e| format!("tokio TcpListener::from_std failed: {e}"))?;
    let listen_addr = listener
        .local_addr()
        .map_err(|e| format!("edge local_addr failed: {e}"))?;

    let shutdown = Arc::new(Notify::new());

    // Zero-downtime TLS cert hot-swap background poller (cert+key mtime + Unix SIGHUP)
    {
        let cert_path = cfg.cert_path.clone();
        let key_path = cfg.key_path.clone();
        let swap_c = Arc::clone(&cert_swap);
        let hub_c = Arc::clone(&hub);
        let shut_c = Arc::clone(&shutdown);
        let poll_iv = cfg.cert_poll_interval;
        let read_mtimes = |cp: &Path, kp: &Path| -> (Option<SystemTime>, Option<SystemTime>) {
            (
                fs::metadata(cp).and_then(|m| m.modified()).ok(),
                fs::metadata(kp).and_then(|m| m.modified()).ok(),
            )
        };
        let mut last_mtimes = read_mtimes(&cert_path, &key_path);

        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(poll_iv);
            ticker.tick().await;
            #[cfg(unix)]
            let mut sighup =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();
            loop {
                let candidate_mtimes: Option<(Option<SystemTime>, Option<SystemTime>)> = {
                    #[cfg(unix)]
                    {
                        if let Some(ref mut sig) = sighup {
                            tokio::select! {
                                _ = shut_c.notified() => break,
                                _ = ticker.tick() => {
                                    let cur = read_mtimes(&cert_path, &key_path);
                                    if cur != last_mtimes { Some(cur) } else { None }
                                }
                                _ = sig.recv() => Some(read_mtimes(&cert_path, &key_path)),
                            }
                        } else {
                            tokio::select! {
                                _ = shut_c.notified() => break,
                                _ = ticker.tick() => {
                                    let cur = read_mtimes(&cert_path, &key_path);
                                    if cur != last_mtimes { Some(cur) } else { None }
                                }
                            }
                        }
                    }
                    #[cfg(not(unix))]
                    {
                        tokio::select! {
                            _ = shut_c.notified() => break,
                            _ = ticker.tick() => {
                                let cur = read_mtimes(&cert_path, &key_path);
                                if cur != last_mtimes { Some(cur) } else { None }
                            }
                        }
                    }
                };
                if let Some(cur) = candidate_mtimes {
                    // Only advance last_mtimes AFTER load_certified_key succeeds so split cert/key writes retry on next tick
                    if let Ok((new_ck, new_exp)) = load_certified_key(&cert_path, &key_path) {
                        swap_c.store(Arc::new(new_ck));
                        hub_c
                            .metrics
                            .cert_expiry_ts
                            .store(new_exp, Ordering::Relaxed);
                        last_mtimes = cur;
                    }
                }
            }
        });
    }

    let shared = Arc::new(EdgeShared {
        hub: Arc::clone(&hub),
        keyring: cfg.keyring,
        pow_difficulty: cfg.pow_difficulty,
        pow_sem: Semaphore::new(4),
        guards: StdMutex::new(EdgeGuards::new(cfg.new_conn_burst)),
        now_unix_offset_sec: cfg.now_unix_offset_sec,
        trusted_proxy_cidr: cfg.trusted_proxy_cidr,
    });
    let handshake_sem = Arc::new(Semaphore::new(256));
    let max_conns = cfg.max_conns;
    let shut_accept = Arc::clone(&shutdown);

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shut_accept.notified() => break,
                accepted = listener.accept() => {
                    let (tcp, peer_addr) = match accepted {
                        Ok(pair) => pair,
                        Err(_) => {
                            // Backoff against 100% CPU busy-loop on EMFILE/ENFILE/ENOBUFS
                            tokio::time::sleep(Duration::from_millis(75)).await;
                            continue;
                        }
                    };
                    if shared.hub.is_draining() {
                        drop(tcp);
                        continue;
                    }
                    let cur_conns = shared.hub.metrics.active_conns.fetch_add(1, Ordering::Relaxed) + 1;
                    let conn_guard = ActiveConnGuard {
                        hub: Arc::clone(&shared.hub),
                    };
                    if cur_conns > max_conns as u64 {
                        drop(conn_guard);
                        drop(tcp);
                        continue;
                    }

                    tune_accepted_tcp(&tcp, tcp_sndbuf);
                    let peer_ip = peer_addr.ip().to_canonical();
                    if shared.hub.is_ip_banned(peer_ip) {
                        drop(conn_guard);
                        drop(tcp);
                        continue;
                    }
                    let rate_ok = shared
                        .guards
                        .lock()
                        .ok()
                        .is_some_and(|mut g| g.allow_ip_conn(peer_ip, Instant::now()));
                    if !rate_ok {
                        drop(conn_guard);
                        drop(tcp);
                        continue;
                    }

                    let acceptor = tls_acceptor.clone();
                    let hs_sem = Arc::clone(&handshake_sem);
                    let shared_c = Arc::clone(&shared);
                    tokio::spawn(async move {
                        let _hs_permit = match tokio::time::timeout(
                            Duration::from_secs(5),
                            hs_sem.acquire_owned(),
                        )
                        .await
                        {
                            Ok(Ok(p)) => p,
                            _ => {
                                drop(conn_guard);
                                return;
                            }
                        };
                        let tls_stream = match tokio::time::timeout(
                            Duration::from_secs(5),
                            acceptor.accept_with(tcp, |conn| conn.set_buffer_limit(Some(8192))),
                        )
                        .await
                        {
                            Ok(Ok(s)) => s,
                            _ => {
                                drop(conn_guard);
                                return;
                            }
                        };
                        drop(_hs_permit);

                        let guard_slot = Arc::new(StdMutex::new(Some(conn_guard)));
                        let io = TokioIo::new(tls_stream);
                        let svc = service_fn(move |req: Request<Incoming>| {
                            handle_http_request(
                                req,
                                peer_ip,
                                Arc::clone(&shared_c),
                                Arc::clone(&guard_slot),
                            )
                        });
                        let _ = http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(Duration::from_secs(5))
                            .keep_alive(false)
                            .max_buf_size(8192)
                            .serve_connection(io, svc)
                            .with_upgrades()
                            .await;
                    });
                }
            }
        }
    });

    Ok(EdgeServerHandle {
        listen_addr,
        shutdown,
    })
}

#[cfg(test)]
#[path = "../tests/common/fault_proxy.rs"]
mod fault_proxy;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::{SessionGuard, SubscribeResult};
    use crate::vault::VaultHandle;
    use fastwebsockets::{Role, WebSocket};
    use hyper_util::rt::TokioExecutor;
    use molo_net_proto::frame::{AckKind, AckStatus};
    use molo_net_proto::rest::{ChannelMessagesResponse, PresenceResponse};
    use molo_net_proto::token::solve_pow_cancellable;
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, RootCertStore};
    use std::sync::atomic::AtomicBool;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::TlsConnector;

    fn write_test_cert(dir: &Path, name: &str) -> (PathBuf, PathBuf, Vec<u8>) {
        let cert = rcgen::generate_simple_self_signed(vec![
            "127.0.0.1".to_string(),
            "127.0.0.2".to_string(),
            "localhost".to_string(),
        ])
        .expect("rcgen");
        let cert_pem = cert.cert.pem();
        let key_pem = cert.key_pair.serialize_pem();
        let cert_path = dir.join(format!("{name}.crt"));
        let key_path = dir.join(format!("{name}.key"));
        fs::write(&cert_path, &cert_pem).expect("write crt");
        fs::write(&key_path, &key_pem).expect("write key");
        (cert_path, key_path, cert.cert.der().to_vec())
    }

    fn make_tls_connector(root_ders: &[Vec<u8>]) -> TlsConnector {
        let mut store = RootCertStore::empty();
        for der in root_ders {
            store
                .add(CertificateDer::from(der.clone()))
                .expect("add root");
        }
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("vers")
            .with_root_certificates(store)
            .with_no_client_auth();
        TlsConnector::from(Arc::new(cfg))
    }

    async fn https_request(
        addr: SocketAddr,
        connector: &TlsConnector,
        raw_http: &str,
    ) -> (u16, String) {
        let tcp = TcpStream::connect(addr).await.expect("tcp");
        let sn = ServerName::try_from("127.0.0.1").expect("sn");
        let mut tls = connector.connect(sn, tcp).await.expect("tls");
        tls.write_all(raw_http.as_bytes()).await.expect("write");
        tls.flush().await.expect("flush");
        let mut buf = Vec::new();
        tls.read_to_end(&mut buf).await.expect("read");
        let text = String::from_utf8_lossy(&buf).into_owned();
        let status = text
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        let body = text
            .split_once("\r\n\r\n")
            .map(|(_, b)| b.to_string())
            .unwrap_or_default();
        (status, body)
    }

    async fn mint_via_rest(addr: SocketAddr, connector: &TlsConnector) -> ([u8; 34], String, u64) {
        let (st, ch_body) = https_request(
            addr,
            connector,
            "GET /v1/challenge HTTP/1.1\r\nHost: 127.0.0.1\r\nUser-Agent: MoLo/0.3.0\r\n\r\n",
        )
        .await;
        assert_eq!(st, 200);
        let ch_dto: ChallengeResponse = serde_json::from_str(&ch_body).expect("ch json");
        let ch = PowChallenge {
            challenge_id: ch_dto.challenge_id,
            ts_sec: ch_dto.ts_sec,
            difficulty: ch_dto.difficulty,
            mac: decode_mac_b64(&ch_dto.mac_b64).expect("mac"),
        };
        let nonce = solve_pow_cancellable(&ch, &AtomicBool::new(false)).expect("solve pow 18");
        let req_dto = TokenMintRequest {
            challenge_id: ch_dto.challenge_id,
            ts_sec: ch_dto.ts_sec,
            difficulty: ch_dto.difficulty,
            mac_b64: ch_dto.mac_b64,
            nonce,
        };
        let payload = serde_json::to_string(&req_dto).expect("json");
        let http = format!(
            "POST /v1/token HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            payload.len(),
            payload
        );
        let (st2, tok_body) = https_request(addr, connector, &http).await;
        assert_eq!(st2, 200);
        let mint: TokenMintResponse = serde_json::from_str(&tok_body).expect("mint json");
        let raw = decode_token_b64(&mint.token_b64).expect("decode tok");
        (raw, mint.token_b64, mint.peer_id)
    }

    async fn connect_ws(
        addr: SocketAddr,
        connector: &TlsConnector,
    ) -> WebSocket<TokioIo<hyper::upgrade::Upgraded>> {
        let tcp = TcpStream::connect(addr).await.expect("tcp ws");
        let _ = tcp.set_nodelay(true);
        let sn = ServerName::try_from("127.0.0.1").expect("sn");
        let tls = connector.connect(sn, tcp).await.expect("tls ws");
        let req = hyper::Request::builder()
            .method("GET")
            .uri("wss://127.0.0.1/v1/ws")
            .header("Host", "127.0.0.1")
            .header("Upgrade", "websocket")
            .header("Connection", "Upgrade")
            .header(
                "Sec-WebSocket-Key",
                fastwebsockets::handshake::generate_key(),
            )
            .header("Sec-WebSocket-Version", "13")
            .body(http_body_util::Empty::<Bytes>::new())
            .expect("ws req");
        let (mut ws, _) = fastwebsockets::handshake::client(&TokioExecutor::new(), req, tls)
            .await
            .expect("ws handshake");
        ws.set_auto_pong(false);
        ws.set_auto_close(false);
        ws.set_writev(false);
        ws
    }

    #[tokio::test]
    async fn ws_session_future_size_is_under_4096_bytes_and_ipv6_64_rate_limit_works() {
        // Measure actual steady-state per-connection future size (hard gate: <= 4096 bytes)
        let dir = tempfile::tempdir().expect("tempdir");
        let (vault, boot) = VaultHandle::open(&dir.path().join("size.sqlite")).expect("open");
        let vault = Arc::new(vault);
        let hub = Hub::new(Arc::clone(&vault), boot);
        let shared = Arc::new(EdgeShared {
            hub: Arc::clone(&hub),
            keyring: KeyRing::new(1, vec![(1, [1u8; 32])]).expect("kr"),
            pow_difficulty: 18,
            pow_sem: Semaphore::new(4),
            guards: StdMutex::new(EdgeGuards::new(2.0)),
            now_unix_offset_sec: Arc::new(AtomicI64::new(0)),
            trusted_proxy_cidr: None,
        });

        let (a, _b) = tokio::io::duplex(64);
        let ws = WebSocket::after_handshake(a, Role::Server);
        let (ws_r, ws_w) = ws.split(tokio::io::split);
        let (_tx, rx) = mpsc::channel::<OutMsg>(32);
        let ctrl = Arc::new(SessionControl::new(1));
        let fut = ws_steady_loop(ws_r, ws_w, rx, ctrl, Arc::clone(&shared), 1, 1);
        let fut_size = std::mem::size_of_val(&fut);
        assert!(
            fut_size <= 4096,
            "ws_steady_loop future exceeds 4096 bytes: {fut_size}"
        );
        drop(fut);

        // Verify IPv6 /64 bucketing: two addresses in the same /64 share one burst=2 bucket
        {
            let mut g = shared.guards.lock().expect("g");
            let now = Instant::now();
            let ip_a: IpAddr = "2001:db8:abcd:1234::1".parse().expect("ip");
            let ip_b: IpAddr = "2001:db8:abcd:1234::beef".parse().expect("ip");
            assert!(g.allow_ip_conn(ip_a, now));
            assert!(g.allow_ip_conn(ip_b, now));
            assert!(
                !g.allow_ip_conn(ip_b, now),
                "3rd conn in same /64 must be limited"
            );
        }
        vault.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn edge_rest_pow_ws_trickle_tls_swap_auto_refresh_inline_chunks_and_drain() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (cert_path, key_path, root1_der) = write_test_cert(dir.path(), "srv");
        let (vault, boot) = VaultHandle::open(&dir.path().join("edge.sqlite")).expect("open");
        let vault = Arc::new(vault);
        let hub = Hub::new(Arc::clone(&vault), boot);
        let offset = Arc::new(AtomicI64::new(0));
        let cfg = EdgeConfig {
            bind_addr: "127.0.0.1:0".parse().expect("addr"),
            cert_path: cert_path.clone(),
            key_path: key_path.clone(),
            keyring: KeyRing::new(1, vec![(1, [0x42u8; 32])]).expect("kr"),
            max_conns: 200,
            pow_difficulty: 18,
            cert_poll_interval: Duration::from_millis(50),
            now_unix_offset_sec: Arc::clone(&offset),
            new_conn_burst: 100.0,
            trusted_proxy_cidr: None,
        };
        let srv = start_edge_server(cfg, Arc::clone(&hub))
            .await
            .expect("start edge");
        assert!(hub.metrics.cert_expiry_ts.load(Ordering::Relaxed) > 0);

        let conn1 = make_tls_connector(std::slice::from_ref(&root1_der));
        let (tok, tok_b64, peer_id) = mint_via_rest(srv.listen_addr, &conn1).await;

        // Connect WS through NetFaultProxy with 7-byte trickle fragmentation + small jitter!
        let proxy = fault_proxy::NetFaultProxy::start(srv.listen_addr).await;
        proxy.trickle_max_bytes.store(7, Ordering::Release);
        proxy.jitter_ms.store(1, Ordering::Release);
        assert!(!proxy.blackhole_s2c.load(Ordering::Acquire));
        assert!(!proxy.blackhole_c2s.load(Ordering::Acquire));

        let mut ws = connect_ws(proxy.listen_addr, &conn1).await;
        let hello = ClientFrame::Hello {
            proto_v: PROTO_VERSION,
            token: tok,
            callsign: "Курьер".into(),
            edition: 1,
            in_game: true,
            allow_invites: true,
            location: "Гудспрингс".into(),
            channel_id: 0,
            last_applied_seq: 0,
        }
        .encode()
        .expect("enc");
        ws.write_frame(Frame::binary(Payload::Borrowed(&hello)))
            .await
            .expect("send hello");
        ws.flush().await.expect("flush hello");

        let f_wel = ws.read_frame().await.expect("read welcome");
        let ServerFrame::Welcome {
            peer_id: w_pid,
            refreshed_token,
            ..
        } = ServerFrame::decode(&f_wel.payload).expect("dec welcome")
        else {
            panic!("expected Welcome");
        };
        assert_eq!(w_pid, peer_id);
        assert!(refreshed_token.is_none());

        // Turn off trickle & jitter for fast multi-message & chunk tests
        proxy.trickle_max_bytes.store(0, Ordering::Release);
        proxy.jitter_ms.store(0, Ordering::Release);

        // Send 5 messages of ~1000 B each from peer 1 (tests immediate Ack+LiveMsg), then verify 6th hits per-peer burst=5 RateLimited!
        let valid_body = "🔥".repeat(245); // 245 scalars, 980 UTF-8 B (~1015 B wire frame)
        for seq_i in 1..=5u64 {
            let sm = ClientFrame::SendMsg {
                channel_id: 0,
                client_msg_id: 1000 + seq_i,
                body: format!("{valid_body}-{seq_i}"),
            }
            .encode()
            .expect("enc");
            ws.write_frame(Frame::binary(Payload::Borrowed(&sm)))
                .await
                .expect("write sm");
            ws.flush().await.expect("flush");
            let mut got_ack = false;
            let mut got_live = false;
            while !(got_ack && got_live) {
                let fr = ws.read_frame().await.expect("read");
                match ServerFrame::decode(&fr.payload).expect("dec") {
                    ServerFrame::Ack {
                        ack_kind: AckKind::Chat,
                        status: AckStatus::Ok,
                        seq,
                        ..
                    } => {
                        assert_eq!(seq, seq_i);
                        got_ack = true;
                    }
                    ServerFrame::LiveMsg { seq, .. } => {
                        assert_eq!(seq, seq_i);
                        got_live = true;
                    }
                    other => panic!("unexpected frame: {other:?}"),
                }
            }
        }
        // 6th immediate message from same peer must receive Ack(RateLimited)
        let sm6 = ClientFrame::SendMsg {
            channel_id: 0,
            client_msg_id: 1006,
            body: format!("{valid_body}-6"),
        }
        .encode()
        .expect("enc");
        ws.write_frame(Frame::binary(Payload::Borrowed(&sm6)))
            .await
            .expect("write sm6");
        ws.flush().await.expect("flush");
        let fr6 = ws.read_frame().await.expect("read rl");
        assert!(matches!(
            ServerFrame::decode(&fr6.payload).expect("dec rl"),
            ServerFrame::Ack {
                status: AckStatus::RateLimited,
                ..
            }
        ));

        // Send 5 more ~1000 B messages from peer 2 (seq 6..=10, total 9 inline frames = ~9200 B > 8192 B!)
        for seq_i in 6..=10u64 {
            let ack = hub.handle_send_msg(
                999_999,
                999_999,
                0,
                2000 + seq_i,
                &format!("{valid_body}-{seq_i}"),
            );
            assert!(matches!(
                ack,
                ServerFrame::Ack {
                    status: AckStatus::Ok,
                    seq,
                    ..
                } if seq == seq_i
            ));
            let fl = ws.read_frame().await.expect("read peer2 live");
            assert!(matches!(
                ServerFrame::decode(&fl.payload).expect("dec"),
                ServerFrame::LiveMsg { seq, .. } if seq == seq_i
            ));
        }

        // Verify Ping -> immediate Pong
        let ping = ClientFrame::Ping { nonce: 9876 }.encode().expect("enc");
        ws.write_frame(Frame::binary(Payload::Borrowed(&ping)))
            .await
            .expect("write ping");
        ws.flush().await.expect("flush");
        let f_pong = ws.read_frame().await.expect("read pong");
        assert!(matches!(
            ServerFrame::decode(&f_pong.payload).expect("dec pong"),
            ServerFrame::Pong { nonce: 9876, .. }
        ));

        // Verify REST /v1/channels/0/messages?after=5 returns strictly seq > 5 (6..=10)
        let (st_m, body_m) = https_request(
            srv.listen_addr,
            &conn1,
            &format!("GET /v1/channels/0/messages?after=5&limit=50 HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {tok_b64}\r\n\r\n"),
        )
        .await;
        assert_eq!(st_m, 200);
        let hist: ChannelMessagesResponse = serde_json::from_str(&body_m).expect("hist");
        assert!(!hist.gap_dropped);
        assert_eq!(hist.items.len(), 5);
        assert_eq!(hist.items[0].seq, 6);
        assert_eq!(hist.items[4].seq, 10);

        hub.refresh_presence_cache();
        let (st_p, body_p) = https_request(
            srv.listen_addr,
            &conn1,
            &format!("GET /v1/presence?page=0&limit=30&in_game=1 HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {tok_b64}\r\n\r\n"),
        )
        .await;
        assert_eq!(st_p, 200);
        let pres: PresenceResponse = serde_json::from_str(&body_p).expect("pres");
        assert_eq!(pres.online_total, 1);

        // Hot-swap TLS cert via mtime poller while ws1 stays open!
        tokio::time::sleep(Duration::from_millis(40)).await;
        let (cert2_tmp, key2_tmp, root2_der) = write_test_cert(dir.path(), "srv2");
        fs::copy(&cert2_tmp, &cert_path).expect("swap cert");
        fs::copy(&key2_tmp, &key_path).expect("swap key");
        tokio::time::sleep(Duration::from_millis(160)).await;

        // Advance server clock by 24 days -> reconnect using NEW cert, gets Welcome.refreshed_token AND 9 inline_frames (> 8192 B chunked!)
        offset.store(24 * 86_400, Ordering::Release);
        let conn2 = make_tls_connector(&[root2_der]);
        let (tok2, _, peer2) = mint_via_rest(srv.listen_addr, &conn2).await;
        let mut ws2 = connect_ws(srv.listen_addr, &conn2).await;
        let hello2 = ClientFrame::Hello {
            proto_v: PROTO_VERSION,
            token: tok,
            callsign: "Курьер".into(),
            edition: 1,
            in_game: true,
            allow_invites: true,
            location: "Гудспрингс".into(),
            channel_id: 0,
            last_applied_seq: 1,
        }
        .encode()
        .expect("enc");
        ws2.write_frame(Frame::binary(Payload::Borrowed(&hello2)))
            .await
            .expect("send hello2");
        ws2.flush().await.expect("flush");

        let f_w2 = ws2.read_frame().await.expect("read w2");
        let ServerFrame::Welcome {
            inline_count,
            refreshed_token: rt2,
            ..
        } = ServerFrame::decode(&f_w2.payload).expect("dec w2")
        else {
            panic!("expected Welcome 2");
        };
        assert_eq!(inline_count, 9);
        assert!(rt2.is_some(), "expected seamless token refresh in Welcome");
        for expected_seq in 2..=10u64 {
            let fi = ws2.read_frame().await.expect("inline frame");
            let ServerFrame::LiveMsg { seq, .. } = ServerFrame::decode(&fi.payload).expect("dec")
            else {
                panic!("expected inline LiveMsg");
            };
            assert_eq!(seq, expected_seq);
        }

        // First ws was replaced by 4409 (same peer_id), verify it received Close(4409)
        let f_close1 = ws.read_frame().await.expect("read close 4409");
        assert_eq!(f_close1.opcode, OpCode::Close);
        let code1 = u16::from_be_bytes([f_close1.payload[0], f_close1.payload[1]]);
        assert_eq!(code1, 4409);

        // Trigger Drain on ws2 -> must receive Drain binary frame followed by Close(1001)!
        let _ = (tok2, peer2);
        hub.begin_drain(500, 10_000);
        let f_drain = ws2.read_frame().await.expect("read drain");
        assert!(matches!(
            ServerFrame::decode(&f_drain.payload).expect("dec drain"),
            ServerFrame::Drain {
                reconnect_min_ms: 500,
                reconnect_max_ms: 10_000
            }
        ));
        let f_c2 = ws2.read_frame().await.expect("read close 1001");
        assert_eq!(f_c2.opcode, OpCode::Close);
        let code2 = u16::from_be_bytes([f_c2.payload[0], f_c2.payload[1]]);
        assert_eq!(code2, CLOSE_DRAIN);

        // Verify Slowloris / incomplete headers close cleanly within <= 6s (test on fresh port before shutdown)
        srv.shutdown.notify_waiters();
        vault.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn slowloris_headers_timeout_and_mid_tls_rst_clean_cleanup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (cert_path, key_path, root_der) = write_test_cert(dir.path(), "slow");
        let (vault, boot) = VaultHandle::open(&dir.path().join("slow.sqlite")).expect("open");
        let vault = Arc::new(vault);
        let hub = Hub::new(Arc::clone(&vault), boot);
        let cfg = EdgeConfig {
            bind_addr: "127.0.0.1:0".parse().expect("addr"),
            cert_path,
            key_path,
            keyring: KeyRing::new(1, vec![(1, [0x77u8; 32])]).expect("kr"),
            max_conns: 50,
            pow_difficulty: 18,
            cert_poll_interval: Duration::from_secs(60),
            now_unix_offset_sec: Arc::new(AtomicI64::new(0)),
            new_conn_burst: 50.0,
            trusted_proxy_cidr: None,
        };
        let srv = start_edge_server(cfg, Arc::clone(&hub))
            .await
            .expect("start");
        let conn = make_tls_connector(&[root_der]);

        // Mid-TLS RST via NetFaultProxy
        let proxy = fault_proxy::NetFaultProxy::start(srv.listen_addr).await;
        proxy.rst_after_s2c_bytes.store(64, Ordering::Release);
        let tcp_rst = TcpStream::connect(proxy.listen_addr).await.expect("tcp");
        let sn = ServerName::try_from("127.0.0.1").expect("sn");
        assert!(conn.connect(sn.clone(), tcp_rst).await.is_err());

        // Slowloris partial HTTP headers must be closed by header_read_timeout (5s)
        let tcp = TcpStream::connect(srv.listen_addr).await.expect("tcp");
        let mut tls = conn.connect(sn, tcp).await.expect("tls");
        let t0 = Instant::now();
        tls.write_all(b"GET /v1/challenge HTTP/1.1\r\nHost: 127.0.0.1\r\n")
            .await
            .expect("partial hdr");
        tls.flush().await.expect("flush");
        let mut buf = [0u8; 64];
        let _ = tokio::time::timeout(Duration::from_secs(7), tls.read(&mut buf))
            .await
            .expect("slowloris must close before 7s");
        assert!(t0.elapsed() >= Duration::from_secs(4));

        // Active connections counter returns to 0
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(hub.metrics.active_conns.load(Ordering::Relaxed), 0);

        srv.shutdown.notify_waiters();
        vault.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn pending_frame_overflow_drains_without_starvation_or_loss() {
        let (client_io, server_io) = tokio::io::duplex(65_536);
        let srv_ws = WebSocket::after_handshake(server_io, Role::Server);
        let (_, mut ws_w) = srv_ws.split(tokio::io::split);
        let mut cli_ws = WebSocket::after_handshake(client_io, Role::Client);

        let (tx, mut rx) = mpsc::channel::<OutMsg>(32);
        let ctrl = Arc::new(SessionControl::new(1));
        // Enqueue 12 frames of ~1035 bytes each (250 4-byte emoji = 1000 UTF-8 B) -> 7 frames = ~7245 B, 8th exceeds 8192 B!
        let payload_body = "🔥".repeat(250);
        for i in 0..12u64 {
            let f = ServerFrame::LiveMsg {
                channel_id: 0,
                seq: i + 1,
                ts_ms: 100,
                author_id: 1,
                edition: 1,
                callsign: "Курьер".into(),
                body: format!("{payload_body}{i}"),
            }
            .encode()
            .expect("enc");
            tx.try_send(OutMsg::Live(Arc::new(f))).expect("send");
        }

        let reader = tokio::spawn(async move {
            let mut seqs = Vec::new();
            for _ in 0..12 {
                let fr = cli_ws.read_frame().await.expect("read");
                if let ServerFrame::LiveMsg { seq, .. } =
                    ServerFrame::decode(&fr.payload).expect("dec")
                {
                    seqs.push(seq);
                }
            }
            seqs
        });

        let mut pending: Option<OutMsg> = None;
        // First batch hits 8192 B cap and saves overflow in pending_frame
        assert_eq!(
            write_batch_checked(&mut ws_w, None, &mut pending, &mut rx, &ctrl).await,
            WriteOutcome::Written
        );
        assert!(
            pending.is_some(),
            "overflow frame must be stashed in pending_frame"
        );

        // Drain remaining via pending_frame loop (mirrors inner loop priority!)
        while pending.is_some() || !rx.is_empty() {
            assert_eq!(
                write_batch_checked(&mut ws_w, None, &mut pending, &mut rx, &ctrl).await,
                WriteOutcome::Written
            );
        }

        let seqs = reader.await.expect("join");
        assert_eq!(seqs, (1..=12u64).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn malformed_rest_query_returns_400_and_unknown_kid_closes_with_4401() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (cert_path, key_path, root_der) = write_test_cert(dir.path(), "q400");
        let (vault, boot) = VaultHandle::open(&dir.path().join("q400.sqlite")).expect("open");
        let vault = Arc::new(vault);
        let hub = Hub::new(Arc::clone(&vault), boot);
        let cfg = EdgeConfig {
            bind_addr: "127.0.0.1:0".parse().expect("addr"),
            cert_path,
            key_path,
            keyring: KeyRing::new(2, vec![(2, [0x42u8; 32])]).expect("kr"),
            max_conns: 50,
            pow_difficulty: 18,
            cert_poll_interval: Duration::from_secs(60),
            now_unix_offset_sec: Arc::new(AtomicI64::new(0)),
            new_conn_burst: 50.0,
            trusted_proxy_cidr: None,
        };
        let srv = start_edge_server(cfg, Arc::clone(&hub))
            .await
            .expect("start");
        let conn = make_tls_connector(&[root_der]);
        let (_tok, tok_b64, _peer_id) = mint_via_rest(srv.listen_addr, &conn).await;

        let (st_after, _) = https_request(
            srv.listen_addr,
            &conn,
            &format!("GET /v1/channels/0/messages?after=abc HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {tok_b64}\r\n\r\n"),
        )
        .await;
        assert_eq!(st_after, 400);

        let (st_pres, _) = https_request(
            srv.listen_addr,
            &conn,
            &format!("GET /v1/presence?in_game=maybe HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {tok_b64}\r\n\r\n"),
        )
        .await;
        assert_eq!(st_pres, 400);

        // Token minted with retired kid=1 must close with CLOSE_TOKEN_EXPIRED (4401)
        let old_kr = KeyRing::new(1, vec![(1, [0x11u8; 32])]).expect("old kr");
        let old_tok = old_kr
            .mint_token(777, now_unix_sec() as u32, MAX_TOKEN_TTL_SEC)
            .expect("mint");
        let mut ws = connect_ws(srv.listen_addr, &conn).await;
        let hello = ClientFrame::Hello {
            proto_v: PROTO_VERSION,
            token: old_tok,
            callsign: "Курьер".into(),
            edition: 1,
            in_game: false,
            allow_invites: false,
            location: String::new(),
            channel_id: 0,
            last_applied_seq: 0,
        }
        .encode()
        .expect("enc");
        ws.write_frame(Frame::binary(Payload::Borrowed(&hello)))
            .await
            .expect("write");
        ws.flush().await.expect("flush");
        let fr = ws.read_frame().await.expect("read close");
        assert_eq!(fr.opcode, OpCode::Close);
        let code = u16::from_be_bytes([fr.payload[0], fr.payload[1]]);
        assert_eq!(code, CLOSE_TOKEN_EXPIRED);

        srv.shutdown.notify_waiters();
        vault.shutdown_graceful().await;
    }

    #[allow(dead_code)]
    fn _ensure_subscribe_types(_: SubscribeResult, _: SessionGuard) {}
}
