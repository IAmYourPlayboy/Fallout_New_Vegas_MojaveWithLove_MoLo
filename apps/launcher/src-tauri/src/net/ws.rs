use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use fastwebsockets::{Frame, Payload, WebSocket, WebSocketWrite};
use http_body_util::{BodyExt, Empty, Full, Limited};
use hyper::header::{
    AUTHORIZATION, CONNECTION, CONTENT_TYPE, HOST, RETRY_AFTER, UPGRADE, USER_AGENT,
};
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use molo_net_proto::rest::{
    ChallengeResponse, ChannelMessagesResponse, PresenceResponse, TokenMintRequest,
    TokenMintResponse,
};
use molo_net_proto::token::{solve_pow_cancellable, PowChallenge};
use rand::Rng;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{CertificateError, ClientConfig, Error as RustlsError};
use rustls_platform_verifier::Verifier;
use socket2::{SockRef, TcpKeepalive};
use tokio::io::AsyncWrite;
use tokio::net::TcpStream;
use tokio::sync::Semaphore;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const TOTAL_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const DNS_TIMEOUT: Duration = Duration::from_secs(3);
const HAPPY_EYEBALLS_STAGGER: Duration = Duration::from_millis(250);
const STALE_DNS_MAX_IPS: usize = 4;
const STALE_DNS_TTL_SEC: u64 = 24 * 3600;
const RETRY_AFTER_MAX_SEC: u64 = 60;
const HTTP_RESPONSE_MAX_BYTES: usize = 512 * 1024;
pub const USER_AGENT_VALUE: &str = "MoLo/0.3.0";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedServerUrl {
    pub host: String,
    pub port: u16,
    pub base_path: String,
    pub canonical_url: String,
}

impl ParsedServerUrl {
    pub fn host_header(&self) -> String {
        let formatted_host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        if self.port == 443 {
            formatted_host
        } else {
            format!("{formatted_host}:{}", self.port)
        }
    }

    pub fn path_for(&self, suffix: &str) -> String {
        if self.base_path.is_empty() {
            suffix.to_string()
        } else {
            format!("{}{}", self.base_path, suffix)
        }
    }
}

/// Validates and normalizes `server_url`. Strictly requires `wss://` or `https://`.
pub fn validate_server_url(raw: &str) -> Result<ParsedServerUrl, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Адрес сервера не может быть пустым.".to_string());
    }
    if trimmed.len() > 256 {
        return Err("Адрес сервера не может превышать 256 символов.".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("Адрес сервера не должен содержать пробелы.".to_string());
    }
    if trimmed.contains('@') || trimmed.contains('?') || trimmed.contains('#') {
        return Err("Адрес сервера не должен содержать userinfo, query или fragment.".to_string());
    }

    let rest = if let Some(r) = trimmed.strip_prefix("wss://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else {
        return Err(
            "Поддерживаются только защищённые адреса wss:// или https:// (plaintext ws:///http:// запрещён)."
                .to_string(),
        );
    };

    let (authority, raw_path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() {
        return Err("Не указан хост сервера.".to_string());
    }

    let (host, port) = if let Some(after_open) = authority.strip_prefix('[') {
        let Some(close_idx) = after_open.find(']') else {
            return Err("Некорректный IPv6-адрес сервера.".to_string());
        };
        let host_part = &after_open[..close_idx];
        let tail = &after_open[close_idx + 1..];
        let port = if tail.is_empty() {
            443u16
        } else if let Some(p_str) = tail.strip_prefix(':') {
            p_str
                .parse::<u16>()
                .map_err(|_| "Некорректный порт сервера.".to_string())?
        } else {
            return Err("Некорректный формат хоста и порта.".to_string());
        };
        if host_part.parse::<IpAddr>().is_err() {
            return Err("Некорректный IPv6-адрес сервера.".to_string());
        }
        (host_part.to_string(), port)
    } else if let Some((h, p_str)) = authority.rsplit_once(':') {
        let port = p_str
            .parse::<u16>()
            .map_err(|_| "Некорректный порт сервера.".to_string())?;
        (h.to_ascii_lowercase(), port)
    } else {
        (authority.to_ascii_lowercase(), 443u16)
    };

    if host.is_empty() || port == 0 {
        return Err("Некорректный хост или порт сервера.".to_string());
    }
    if host.parse::<IpAddr>().is_err()
        && !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err("Недопустимые символы в имени хоста.".to_string());
    }

    let mut base_path = raw_path.trim_end_matches('/').to_string();
    if let Some(stripped) = base_path.strip_suffix("/v1/ws") {
        base_path = stripped.to_string();
    }

    let host_repr = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.clone()
    };
    let canonical_url = if port == 443 {
        format!("wss://{host_repr}{base_path}")
    } else {
        format!("wss://{host_repr}:{port}{base_path}")
    };

    Ok(ParsedServerUrl {
        host,
        port,
        base_path,
        canonical_url,
    })
}

pub trait DnsResolver: Send + Sync {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, String>> + Send + 'a>>;
}

/// System DNS resolver protected by a non-blocking `Semaphore(1)` so hung `getaddrinfo` calls
/// never exhaust Tokio's blocking pool and immediately fall back to `StaleDnsCache`.
pub struct SystemDnsResolver {
    gate: Arc<Semaphore>,
}

impl SystemDnsResolver {
    pub fn new() -> Self {
        Self {
            gate: Arc::new(Semaphore::new(1)),
        }
    }
}

impl Default for SystemDnsResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl DnsResolver for SystemDnsResolver {
    fn resolve<'a>(
        &'a self,
        host: &'a str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, String>> + Send + 'a>> {
        let gate = Arc::clone(&self.gate);
        let host_owned = host.to_string();
        Box::pin(async move {
            let Ok(permit) = gate.try_acquire_owned() else {
                return Err("DNS lookup already in progress (semaphore busy)".to_string());
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let _permit = permit;
                let res = tokio::net::lookup_host((host_owned.as_str(), port))
                    .await
                    .map(|iter| iter.collect::<Vec<_>>())
                    .map_err(|e| format!("DNS lookup failed: {e}"));
                let _ = tx.send(res);
            });
            match tokio::time::timeout(DNS_TIMEOUT, rx).await {
                Ok(Ok(res)) => res,
                Ok(Err(_)) => Err("DNS lookup task cancelled".to_string()),
                Err(_) => Err("DNS lookup timed out".to_string()),
            }
        })
    }
}

/// Verified Stale-DNS cache: updated STRICTLY AFTER successful TLS handshake, max 4 IPs, 24h TTL
/// checked with `checked_sub` so clock rollbacks never produce stale infinite TTL.
#[derive(Debug, Default)]
pub struct StaleDnsCache {
    inner: StdMutex<HashMap<String, Vec<(IpAddr, u64)>>>,
}

impl StaleDnsCache {
    pub fn from_map(map: HashMap<String, Vec<(IpAddr, u64)>>) -> Self {
        Self {
            inner: StdMutex::new(map),
        }
    }

    pub fn snapshot(&self) -> HashMap<String, Vec<(IpAddr, u64)>> {
        self.inner.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn record_verified_ip(&self, host: &str, ip: IpAddr, now_sec: u64) {
        if let Ok(mut guard) = self.inner.lock() {
            let list = guard.entry(host.to_ascii_lowercase()).or_default();
            list.retain(|(existing, _)| *existing != ip);
            list.insert(0, (ip, now_sec));
            list.truncate(STALE_DNS_MAX_IPS);
        }
    }

    pub fn get_fresh_ips(&self, host: &str, port: u16, now_sec: u64) -> Vec<SocketAddr> {
        let Ok(guard) = self.inner.lock() else {
            return Vec::new();
        };
        let Some(list) = guard.get(&host.to_ascii_lowercase()) else {
            return Vec::new();
        };
        list.iter()
            .filter(|(_, ts)| {
                now_sec
                    .checked_sub(*ts)
                    .is_some_and(|age| age <= STALE_DNS_TTL_SEC)
            })
            .map(|(ip, _)| SocketAddr::new(*ip, port))
            .collect()
    }
}

#[derive(Debug, Clone)]
pub enum TransportError {
    ClockError(String),
    Connect(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ClockError(s) => write!(f, "clock error: {s}"),
            Self::Connect(s) => write!(f, "{s}"),
        }
    }
}

pub fn now_unix_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn build_client_tls_config(
    extra_roots: &[CertificateDer<'static>],
) -> Result<Arc<ClientConfig>, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let verifier = if extra_roots.is_empty() {
        Verifier::new().with_provider(Arc::clone(&provider))
    } else {
        Verifier::new_with_extra_roots(extra_roots.to_vec())
            .map_err(|e| format!("failed to build platform verifier with extra roots: {e}"))?
            .with_provider(Arc::clone(&provider))
    };

    let cfg = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| format!("rustls protocol versions failed: {e}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    Ok(Arc::new(cfg))
}

pub fn is_tls_clock_error(err: &std::io::Error) -> bool {
    fn inspect_rustls(e: &RustlsError) -> bool {
        matches!(
            e,
            RustlsError::InvalidCertificate(
                CertificateError::NotValidYet
                    | CertificateError::NotValidYetContext { .. }
                    | CertificateError::Expired
                    | CertificateError::ExpiredContext { .. }
            )
        )
    }

    if let Some(inner) = err.get_ref() {
        if let Some(re) = inner.downcast_ref::<RustlsError>() {
            if inspect_rustls(re) {
                return true;
            }
        }
        let mut src = inner.source();
        while let Some(s) = src {
            if let Some(re) = s.downcast_ref::<RustlsError>() {
                if inspect_rustls(re) {
                    return true;
                }
            }
            src = s.source();
        }
    }
    let msg = err.to_string().to_ascii_lowercase();
    msg.contains("notvalidyet")
        || msg.contains("not valid yet")
        || msg.contains("certificate expired")
        || msg.contains("expired")
}

fn interleave_v6_v4(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let mut v6 = Vec::new();
    let mut v4 = Vec::new();
    for a in addrs {
        if a.is_ipv6() {
            if !v6.contains(&a) {
                v6.push(a);
            }
        } else if !v4.contains(&a) {
            v4.push(a);
        }
    }
    let mut out = Vec::with_capacity(v6.len() + v4.len());
    let max_len = v6.len().max(v4.len());
    for i in 0..max_len {
        if let Some(&a) = v6.get(i) {
            out.push(a);
        }
        if let Some(&a) = v4.get(i) {
            out.push(a);
        }
    }
    out
}

fn tune_client_tcp(stream: &TcpStream) {
    let sock = SockRef::from(stream);
    let _ = sock.set_nodelay(true);
    let keepalive = TcpKeepalive::new()
        .with_time(Duration::from_secs(30))
        .with_interval(Duration::from_secs(10));
    let _ = sock.set_tcp_keepalive(&keepalive);
}

async fn connect_single_tls(
    addr: SocketAddr,
    server_name: ServerName<'static>,
    tls_cfg: Arc<ClientConfig>,
) -> Result<(TlsStream<TcpStream>, IpAddr), TransportError> {
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect(addr))
        .await
        .map_err(|_| TransportError::Connect(format!("TCP connect timeout to {addr}")))?
        .map_err(|e| TransportError::Connect(format!("TCP connect to {addr} failed: {e}")))?;

    tune_client_tcp(&tcp);

    let connector = TlsConnector::from(tls_cfg);
    match connector.connect(server_name, tcp).await {
        Ok(tls) => Ok((tls, addr.ip())),
        Err(err) => {
            if is_tls_clock_error(&err) {
                Err(TransportError::ClockError(err.to_string()))
            } else {
                Err(TransportError::Connect(format!(
                    "TLS handshake to {addr} failed: {err}"
                )))
            }
        }
    }
}

/// Unified Happy Eyeballs (v6/v4 stagger 250ms, instant `[::1]` fallback) + verified Stale-DNS
/// + `socket2` TCP_NODELAY/keepalive + `rustls-platform-verifier` for both WS and HTTP.
pub async fn connect_tls_happy_eyeballs(
    host: &str,
    port: u16,
    dns: &dyn DnsResolver,
    stale_cache: &StaleDnsCache,
    tls_cfg: Arc<ClientConfig>,
    now_sec: u64,
) -> Result<TlsStream<TcpStream>, TransportError> {
    let server_name = ServerName::try_from(host.to_string())
        .map_err(|_| TransportError::Connect(format!("invalid TLS server name: {host}")))?;

    let mut candidates = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        let mut live = dns.resolve(host, port).await.unwrap_or_default();
        if live.is_empty() {
            live = stale_cache.get_fresh_ips(host, port, now_sec);
        }
        interleave_v6_v4(live)
    };

    if candidates.is_empty() {
        return Err(TransportError::Connect(format!(
            "DNS returned no addresses for {host}:{port}"
        )));
    }
    candidates.truncate(8);

    let overall = tokio::time::timeout(TOTAL_HANDSHAKE_TIMEOUT, async {
        let mut join_set = tokio::task::JoinSet::new();
        let mut next_idx = 0usize;
        let mut last_err: Option<TransportError> = None;

        // Start first candidate immediately
        if let Some(&first) = candidates.get(next_idx) {
            next_idx += 1;
            join_set.spawn(connect_single_tls(
                first,
                server_name.clone(),
                Arc::clone(&tls_cfg),
            ));
        }

        loop {
            if join_set.is_empty() && next_idx >= candidates.len() {
                return Err(last_err
                    .unwrap_or_else(|| TransportError::Connect("all candidates failed".into())));
            }

            if next_idx < candidates.len() {
                tokio::select! {
                    Some(res) = join_set.join_next() => {
                        match res {
                            Ok(Ok((tls, ip))) => {
                                join_set.abort_all();
                                // Update Stale-DNS cache STRICTLY AFTER verified TLS handshake!
                                stale_cache.record_verified_ip(host, ip, now_sec);
                                return Ok(tls);
                            }
                            Ok(Err(e @ TransportError::ClockError(_))) => {
                                join_set.abort_all();
                                return Err(e);
                            }
                            Ok(Err(e)) => {
                                last_err = Some(e);
                                // Instant fallback (e.g. failed `[::1]` immediately launches IPv4!)
                                if let Some(&addr) = candidates.get(next_idx) {
                                    next_idx += 1;
                                    join_set.spawn(connect_single_tls(
                                        addr,
                                        server_name.clone(),
                                        Arc::clone(&tls_cfg),
                                    ));
                                }
                            }
                            Err(e) => {
                                last_err = Some(TransportError::Connect(e.to_string()));
                            }
                        }
                    }
                    _ = tokio::time::sleep(HAPPY_EYEBALLS_STAGGER) => {
                        if let Some(&addr) = candidates.get(next_idx) {
                            next_idx += 1;
                            join_set.spawn(connect_single_tls(
                                addr,
                                server_name.clone(),
                                Arc::clone(&tls_cfg),
                            ));
                        }
                    }
                }
            } else if let Some(res) = join_set.join_next().await {
                match res {
                    Ok(Ok((tls, ip))) => {
                        join_set.abort_all();
                        stale_cache.record_verified_ip(host, ip, now_sec);
                        return Ok(tls);
                    }
                    Ok(Err(e @ TransportError::ClockError(_))) => {
                        join_set.abort_all();
                        return Err(e);
                    }
                    Ok(Err(e)) => {
                        last_err = Some(e);
                    }
                    Err(e) => {
                        last_err = Some(TransportError::Connect(e.to_string()));
                    }
                }
            }
        }
    })
    .await;

    match overall {
        Ok(res) => res,
        Err(_) => Err(TransportError::Connect(format!(
            "TLS connect timeout ({:?}) to {host}:{port}",
            TOTAL_HANDSHAKE_TIMEOUT
        ))),
    }
}

#[derive(Debug, Clone)]
pub enum HttpClientError {
    Transport(TransportError),
    HttpStatus {
        status: u16,
        retry_after: Option<Duration>,
        body: String,
    },
    Decode(String),
}

impl std::fmt::Display for HttpClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(t) => write!(f, "{t}"),
            Self::HttpStatus { status, body, .. } => write!(f, "HTTP {status}: {body}"),
            Self::Decode(s) => write!(f, "HTTP decode error: {s}"),
        }
    }
}

pub fn parse_retry_after_with_jitter(header_val: Option<&str>) -> Option<Duration> {
    let raw = header_val?.trim();
    let secs = raw.parse::<u64>().ok()?;
    let clamped = secs.min(RETRY_AFTER_MAX_SEC);
    let jitter_ms = rand::thread_rng().gen_range(0..=1000u64);
    let total_ms = (clamped * 1000 + jitter_ms).min(RETRY_AFTER_MAX_SEC * 1000);
    Some(Duration::from_millis(total_ms))
}

#[allow(clippy::too_many_arguments)]
async fn send_http_request(
    endpoint: &ParsedServerUrl,
    method: Method,
    path_and_query: &str,
    bearer_token: Option<&str>,
    json_body: Option<Bytes>,
    dns: &dyn DnsResolver,
    stale_cache: &StaleDnsCache,
    tls_cfg: Arc<ClientConfig>,
) -> Result<(StatusCode, Option<Duration>, Bytes), HttpClientError> {
    let tls = connect_tls_happy_eyeballs(
        &endpoint.host,
        endpoint.port,
        dns,
        stale_cache,
        tls_cfg,
        now_unix_sec(),
    )
    .await
    .map_err(HttpClientError::Transport)?;

    let io = TokioIo::new(tls);
    let (mut sender, conn) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|e| HttpClientError::Transport(TransportError::Connect(e.to_string())))?;

    tokio::spawn(async move {
        let _ = conn.await;
    });

    let full_path = endpoint.path_for(path_and_query);
    let mut builder = Request::builder()
        .method(method)
        .uri(&full_path)
        .header(HOST, endpoint.host_header())
        .header(USER_AGENT, USER_AGENT_VALUE)
        .header(CONNECTION, "close");

    if let Some(tok) = bearer_token {
        builder = builder.header(AUTHORIZATION, format!("Bearer {tok}"));
    }

    let req = if let Some(body) = json_body {
        builder = builder.header(CONTENT_TYPE, "application/json");
        builder
            .body(Full::new(body))
            .map_err(|e| HttpClientError::Decode(e.to_string()))?
    } else {
        builder
            .body(Full::new(Bytes::new()))
            .map_err(|e| HttpClientError::Decode(e.to_string()))?
    };

    let resp = tokio::time::timeout(TOTAL_HANDSHAKE_TIMEOUT, sender.send_request(req))
        .await
        .map_err(|_| {
            HttpClientError::Transport(TransportError::Connect("HTTP request timeout".into()))
        })?
        .map_err(|e| HttpClientError::Transport(TransportError::Connect(e.to_string())))?;

    let status = resp.status();
    let retry_after = resp
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| parse_retry_after_with_jitter(Some(s)));

    let limited = Limited::new(resp.into_body(), HTTP_RESPONSE_MAX_BYTES);
    let collected = tokio::time::timeout(TOTAL_HANDSHAKE_TIMEOUT, limited.collect())
        .await
        .map_err(|_| {
            HttpClientError::Transport(TransportError::Connect("HTTP body read timeout".into()))
        })?
        .map_err(|e| {
            if e.downcast_ref::<http_body_util::LengthLimitError>()
                .is_some()
            {
                HttpClientError::Decode("HTTP response exceeds 512 KiB".into())
            } else {
                HttpClientError::Transport(TransportError::Connect(e.to_string()))
            }
        })?;

    let bytes = collected.to_bytes();

    Ok((status, retry_after, bytes))
}

pub async fn http_get_challenge(
    endpoint: &ParsedServerUrl,
    dns: &dyn DnsResolver,
    stale_cache: &StaleDnsCache,
    tls_cfg: Arc<ClientConfig>,
) -> Result<ChallengeResponse, HttpClientError> {
    let (status, retry_after, body) = send_http_request(
        endpoint,
        Method::GET,
        "/v1/challenge",
        None,
        None,
        dns,
        stale_cache,
        tls_cfg,
    )
    .await?;
    if !status.is_success() {
        return Err(HttpClientError::HttpStatus {
            status: status.as_u16(),
            retry_after,
            body: String::from_utf8_lossy(&body).into_owned(),
        });
    }
    serde_json::from_slice(&body).map_err(|e| HttpClientError::Decode(e.to_string()))
}

pub async fn http_post_token(
    endpoint: &ParsedServerUrl,
    req_dto: &TokenMintRequest,
    dns: &dyn DnsResolver,
    stale_cache: &StaleDnsCache,
    tls_cfg: Arc<ClientConfig>,
) -> Result<TokenMintResponse, HttpClientError> {
    let payload =
        serde_json::to_vec(req_dto).map_err(|e| HttpClientError::Decode(e.to_string()))?;
    let (status, retry_after, body) = send_http_request(
        endpoint,
        Method::POST,
        "/v1/token",
        None,
        Some(Bytes::from(payload)),
        dns,
        stale_cache,
        tls_cfg,
    )
    .await?;
    if !status.is_success() {
        return Err(HttpClientError::HttpStatus {
            status: status.as_u16(),
            retry_after,
            body: String::from_utf8_lossy(&body).into_owned(),
        });
    }
    serde_json::from_slice(&body).map_err(|e| HttpClientError::Decode(e.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryQuery {
    FreshTail { limit: u32 },
    After { after_seq: u64, limit: u32 },
    Before { before_seq: u64, limit: u32 },
}

pub async fn http_get_messages(
    endpoint: &ParsedServerUrl,
    token_b64: &str,
    channel_id: u16,
    query: HistoryQuery,
    dns: &dyn DnsResolver,
    stale_cache: &StaleDnsCache,
    tls_cfg: Arc<ClientConfig>,
) -> Result<ChannelMessagesResponse, HttpClientError> {
    let q = match query {
        HistoryQuery::FreshTail { limit } => {
            format!("/v1/channels/{channel_id}/messages?limit={limit}")
        }
        HistoryQuery::After { after_seq, limit } => {
            format!("/v1/channels/{channel_id}/messages?after={after_seq}&limit={limit}")
        }
        HistoryQuery::Before { before_seq, limit } => {
            format!("/v1/channels/{channel_id}/messages?before={before_seq}&limit={limit}")
        }
    };
    let (status, retry_after, body) = send_http_request(
        endpoint,
        Method::GET,
        &q,
        Some(token_b64),
        None,
        dns,
        stale_cache,
        tls_cfg,
    )
    .await?;
    if !status.is_success() {
        return Err(HttpClientError::HttpStatus {
            status: status.as_u16(),
            retry_after,
            body: String::from_utf8_lossy(&body).into_owned(),
        });
    }
    serde_json::from_slice(&body).map_err(|e| HttpClientError::Decode(e.to_string()))
}

#[allow(clippy::too_many_arguments)]
pub async fn http_get_presence(
    endpoint: &ParsedServerUrl,
    token_b64: &str,
    page: u32,
    limit: u32,
    in_game_only: bool,
    dns: &dyn DnsResolver,
    stale_cache: &StaleDnsCache,
    tls_cfg: Arc<ClientConfig>,
) -> Result<PresenceResponse, HttpClientError> {
    let in_game_num = u8::from(in_game_only);
    let q = format!("/v1/presence?page={page}&limit={limit}&in_game={in_game_num}");
    let (status, retry_after, body) = send_http_request(
        endpoint,
        Method::GET,
        &q,
        Some(token_b64),
        None,
        dns,
        stale_cache,
        tls_cfg,
    )
    .await?;
    if !status.is_success() {
        return Err(HttpClientError::HttpStatus {
            status: status.as_u16(),
            retry_after,
            body: String::from_utf8_lossy(&body).into_owned(),
        });
    }
    serde_json::from_slice(&body).map_err(|e| HttpClientError::Decode(e.to_string()))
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

pub async fn connect_ws(
    endpoint: &ParsedServerUrl,
    dns: &dyn DnsResolver,
    stale_cache: &StaleDnsCache,
    tls_cfg: Arc<ClientConfig>,
) -> Result<WebSocket<TokioIo<hyper::upgrade::Upgraded>>, TransportError> {
    let tls = connect_tls_happy_eyeballs(
        &endpoint.host,
        endpoint.port,
        dns,
        stale_cache,
        tls_cfg,
        now_unix_sec(),
    )
    .await?;

    let mut raw_key = [0u8; 16];
    rand::thread_rng().fill(&mut raw_key);
    let ws_key = encode_ws_key_16(&raw_key);

    let req = Request::builder()
        .method(Method::GET)
        .uri(endpoint.path_for("/v1/ws"))
        .header(HOST, endpoint.host_header())
        .header(USER_AGENT, USER_AGENT_VALUE)
        .header(UPGRADE, "websocket")
        .header(CONNECTION, "upgrade")
        .header("Sec-WebSocket-Key", ws_key)
        .header("Sec-WebSocket-Version", "13")
        .body(Empty::<Bytes>::new())
        .map_err(|e| TransportError::Connect(format!("build WS request failed: {e}")))?;

    let (mut ws, _resp) = tokio::time::timeout(
        TOTAL_HANDSHAKE_TIMEOUT,
        fastwebsockets::handshake::client(&TokioExecutor::new(), req, tls),
    )
    .await
    .map_err(|_| TransportError::Connect("WS upgrade handshake timeout".into()))?
    .map_err(|e| TransportError::Connect(format!("WS upgrade failed: {e}")))?;

    ws.set_auto_pong(false);
    ws.set_auto_close(false);
    ws.set_max_message_size(molo_net_proto::MAX_WS_MESSAGE_BYTES);
    ws.set_writev(false);
    Ok(ws)
}

/// Writes a binary WebSocket frame and ALWAYS calls `flush().await` (mandatory over `TlsStream`).
pub async fn write_ws_binary_and_flush<W: AsyncWrite + Unpin>(
    ws_write: &mut WebSocketWrite<W>,
    bytes: &[u8],
) -> Result<(), fastwebsockets::WebSocketError> {
    ws_write
        .write_frame(Frame::binary(Payload::Borrowed(bytes)))
        .await?;
    ws_write.flush().await
}

/// Solves PoW strictly off the Tokio executor (`spawn_blocking`) with fast `AtomicBool` cancel.
pub async fn solve_pow_async(
    challenge: PowChallenge,
    cancel: Arc<AtomicBool>,
) -> Result<Option<u64>, String> {
    tokio::task::spawn_blocking(move || solve_pow_cancellable(&challenge, &cancel))
        .await
        .map_err(|e| format!("PoW worker panicked: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    use std::time::Instant;

    #[test]
    fn rejects_plaintext_ws_and_http_urls() {
        assert!(validate_server_url("ws://example.com").is_err());
        assert!(validate_server_url("http://example.com").is_err());
        assert!(validate_server_url("wss://user:pass@example.com").is_err());
        assert!(validate_server_url("wss://example.com?foo=bar").is_err());

        let ok = validate_server_url("wss://chat.mojavewithlove.org/v1/ws").expect("valid wss");
        assert_eq!(ok.host, "chat.mojavewithlove.org");
        assert_eq!(ok.port, 443);
        assert_eq!(ok.canonical_url, "wss://chat.mojavewithlove.org");

        let ipv6 = validate_server_url("https://[::1]:8443/").expect("valid ipv6");
        assert_eq!(ipv6.host, "::1");
        assert_eq!(ipv6.port, 8443);
        assert_eq!(ipv6.host_header(), "[::1]:8443");
    }

    #[test]
    fn stale_dns_respects_ttl_clock_rollback_and_cap_4() {
        let cache = StaleDnsCache::default();
        for i in 1..=6u8 {
            cache.record_verified_ip(
                "chat.example",
                IpAddr::from([127, 0, 0, i]),
                10_000 + u64::from(i),
            );
        }
        let fresh = cache.get_fresh_ips("chat.example", 443, 10_100);
        assert_eq!(fresh.len(), 4);
        assert_eq!(fresh[0].ip(), IpAddr::from([127, 0, 0, 6]));

        // Clock rolled backwards (`now_sec < recorded_ts`) -> `checked_sub` returns None -> empty
        assert!(cache.get_fresh_ips("chat.example", 443, 5_000).is_empty());
        // Expired (> 24h) -> empty
        assert!(cache
            .get_fresh_ips("chat.example", 443, 10_006 + STALE_DNS_TTL_SEC + 1)
            .is_empty());
    }

    #[tokio::test]
    async fn stale_dns_not_poisoned_on_tls_failure() {
        // Bind a plain TCP listener that rejects TLS immediately (simulates captive portal / MITM)
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server_task = tokio::spawn(async move {
            if let Ok((mut s, _)) = listener.accept().await {
                use tokio::io::AsyncWriteExt;
                let _ = s.write_all(b"HTTP/1.1 302 Found\r\n\r\n").await;
            }
        });

        struct StaticDns(SocketAddr);
        impl DnsResolver for StaticDns {
            fn resolve<'a>(
                &'a self,
                _host: &'a str,
                _port: u16,
            ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, String>> + Send + 'a>>
            {
                let addr = self.0;
                Box::pin(async move { Ok(vec![addr]) })
            }
        }

        let cache = StaleDnsCache::default();
        let tls_cfg = build_client_tls_config(&[]).expect("tls cfg");
        let dns = StaticDns(SocketAddr::from(([127, 0, 0, 1], port)));
        let res = connect_tls_happy_eyeballs(
            "captive.mojave.invalid",
            port,
            &dns,
            &cache,
            tls_cfg,
            1_750_000_000,
        )
        .await;
        assert!(res.is_err());
        assert!(
            cache
                .get_fresh_ips("captive.mojave.invalid", port, 1_750_000_000)
                .is_empty(),
            "failed TLS MUST NOT poison Stale-DNS cache"
        );
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn pow_cancel_aborts_under_100ms() {
        let ch = PowChallenge {
            challenge_id: 999,
            ts_sec: 1_750_000_000,
            difficulty: 24,
            mac: [0xAA; 16],
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_clone = Arc::clone(&cancel);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            cancel_clone.store(true, Ordering::Release);
        });
        let started = Instant::now();
        let res = solve_pow_async(ch, cancel).await.expect("join ok");
        let elapsed = started.elapsed();
        assert!(res.is_none(), "PoW should have been cancelled");
        assert!(
            elapsed < Duration::from_millis(100),
            "PoW cancel took {:?} (>= 100ms)",
            elapsed
        );
    }

    #[test]
    fn retry_after_parser_caps_at_60s() {
        let d = parse_retry_after_with_jitter(Some("300")).expect("parsed");
        assert!(d <= Duration::from_secs(60));
        let d2 = parse_retry_after_with_jitter(Some("5")).expect("parsed");
        assert!(d2 >= Duration::from_secs(5) && d2 <= Duration::from_secs(6));
    }
}
