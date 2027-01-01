use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use fastwebsockets::{Frame, OpCode, Payload};
use molo_net_proto::frame::{AckKind, AckStatus, ClientFrame, ServerFrame, SignalKind};
use molo_net_proto::rest::{
    ChannelMessagesResponse, PeerEntryDto, PresenceResponse, TokenMintRequest,
};
use molo_net_proto::sanitize::{sanitize_optional_location, sanitize_text, SanitizeKind};
use molo_net_proto::token::{decode_mac_b64, decode_token_b64, encode_token_b64, PowChallenge};
use molo_net_proto::{
    CLOSE_DRAIN, CLOSE_RATE_LIMITED, CLOSE_REPLACED_SESSION, CLOSE_TOKEN_EXPIRED,
    CLOSE_TOKEN_REVOKED, CLOSE_UNSUPPORTED_PROTO, NUM_BUILTIN_CHANNELS, PROTO_VERSION,
    SERVER_FLAG_READ_ONLY, TOKEN_RAW_LEN,
};
use rand::Rng;
use rustls::pki_types::CertificateDer;
use rustls::ClientConfig;
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, oneshot, Notify};

use crate::config::{u64_serde, SocialProfileConfig};
use crate::net::os_watch::OsNetworkWatcher;
use crate::net::state::{
    delete_stored_session, load_net_cache, load_stored_session, save_net_cache,
    save_stored_session, CachedMessage, ClientSyncState, HistoryFetchMode, LiveApplyOutcome,
    NetCache, OutboxEntry, OutboxStatus, StoredSession, INVITE_SENDER_COOLDOWN_MS,
    MAX_PENDING_INVITES,
};
use crate::net::ws::{
    build_client_tls_config, connect_ws, http_get_challenge, http_get_messages, http_get_presence,
    http_post_token, now_unix_sec, solve_pow_async, validate_server_url, write_ws_binary_and_flush,
    DnsResolver, HistoryQuery, HttpClientError, ParsedServerUrl, StaleDnsCache, SystemDnsResolver,
    TransportError,
};
use crate::net::ActivitySource;

/// Current client version encoded as `major * 10000 + minor * 100 + patch` (v0.3.0 -> 300).
pub const CLIENT_VERSION_NUM: u32 = 300;
const PROFILE_DEBOUNCE: Duration = Duration::from_secs(1);
const LIVE_CACHE_FLUSH_DEBOUNCE: Duration = Duration::from_secs(5);
const REMINT_COOLDOWN: Duration = Duration::from_secs(60);
const STABLE_SESSION_FOR_BACKOFF_RESET: Duration = Duration::from_secs(10);
const KEEPALIVE_PONG_TIMEOUT: Duration = Duration::from_secs(10);
const SWITCH_RATE_LIMIT_RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NetStatus {
    Offline,
    Connecting,
    SolvingPow,
    Connected,
    Reconnecting { attempt: u32, reason: String },
    ClockError,
    Revoked,
    Replaced,
    UpdateRequired,
    RateLimited,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncomingSignal {
    #[serde(with = "u64_serde::u64_str")]
    pub signal_id: u64,
    #[serde(with = "u64_serde::u64_str")]
    pub from_peer_id: u64,
    #[serde(default)]
    pub from_tag: String,
    pub from_callsign: String,
    pub from_edition: u8,
    pub kind: u8,
    pub payload_utf8: String,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiPeerEntry {
    #[serde(with = "u64_serde::u64_str")]
    pub peer_id: u64,
    pub peer_tag: String,
    pub callsign: String,
    pub edition: u8,
    pub in_game: bool,
    pub allow_invites: bool,
    pub location: String,
}

impl From<PeerEntryDto> for UiPeerEntry {
    fn from(dto: PeerEntryDto) -> Self {
        let peer_tag = format!("{:04X}", molo_net_proto::peer_discriminator(dto.peer_id));
        Self {
            peer_id: dto.peer_id,
            peer_tag,
            callsign: dto.callsign,
            edition: dto.edition,
            in_game: dto.in_game,
            allow_invites: dto.allow_invites,
            location: dto.location,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiPresenceResponse {
    pub server_ts_ms: u64,
    pub online_total: u32,
    pub in_game_total: u32,
    pub page: u32,
    pub items: Vec<UiPeerEntry>,
}

impl From<PresenceResponse> for UiPresenceResponse {
    fn from(resp: PresenceResponse) -> Self {
        Self {
            server_ts_ms: resp.server_ts_ms,
            online_total: resp.online_total,
            in_game_total: resp.in_game_total,
            page: resp.page,
            items: resp.items.into_iter().map(UiPeerEntry::from).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetSnapshot {
    pub state_rev: u64,
    pub status: NetStatus,
    pub server_url: Option<String>,
    pub net_enabled: bool,
    #[serde(default, with = "u64_serde::opt_u64_str")]
    pub peer_id: Option<u64>,
    #[serde(default)]
    pub peer_tag: Option<String>,
    pub active_channel_id: u16,
    pub online_total: u32,
    pub in_game_total: u32,
    pub read_only: bool,
    pub motd: String,
    pub min_client_ver: u32,
    pub update_recommended: bool,
    pub clock_offset_ms: i64,
    pub channel_slowmodes: [u16; NUM_BUILTIN_CHANNELS],
    pub unread_counts: [u32; NUM_BUILTIN_CHANNELS],
    pub messages: [Vec<CachedMessage>; NUM_BUILTIN_CHANNELS],
    pub outbox: Vec<OutboxEntry>,
    pub pending_invites: Vec<IncomingSignal>,
    pub presence: Vec<UiPeerEntry>,
    pub presence_total: u32,
    pub presence_in_game_total: u32,
    pub current_location: Option<String>,
    pub last_notice: Option<String>,
}

impl Default for NetSnapshot {
    fn default() -> Self {
        Self {
            state_rev: 0,
            status: NetStatus::Offline,
            server_url: None,
            net_enabled: true,
            peer_id: None,
            peer_tag: None,
            active_channel_id: 0,
            online_total: 0,
            in_game_total: 0,
            read_only: false,
            motd: String::new(),
            min_client_ver: 0,
            update_recommended: false,
            clock_offset_ms: 0,
            channel_slowmodes: [0; NUM_BUILTIN_CHANNELS],
            unread_counts: [0; NUM_BUILTIN_CHANNELS],
            messages: Default::default(),
            outbox: Vec::new(),
            pending_invites: Vec::new(),
            presence: Vec::new(),
            presence_total: 0,
            presence_in_game_total: 0,
            current_location: None,
            last_notice: None,
        }
    }
}

/// Read-only event bus for `UiGate` and future `v0.4` System Bridges.
#[derive(Debug, Clone)]
pub enum NetEvent {
    SnapshotUpdated {
        state_rev: u64,
    },
    StatusChanged {
        state_rev: u64,
        status: NetStatus,
    },
    MessageReceived {
        state_rev: u64,
        channel_id: u16,
        msg: CachedMessage,
    },
    SignalReceived {
        state_rev: u64,
        signal: IncomingSignal,
    },
    PeerIdChanged {
        state_rev: u64,
        old_peer_id: Option<u64>,
        new_peer_id: u64,
    },
    Notice {
        state_rev: u64,
        text: String,
    },
}

pub enum NetCmd {
    UpdateProfile(SocialProfileConfig),
    ActivityChanged,
    SwitchChannel(u16),
    MarkChannelRead(u16),
    SendMessage {
        channel_id: u16,
        body: String,
        reply: oneshot::Sender<Result<u64, String>>,
    },
    RetryOutbox {
        client_msg_id: u64,
        reply: oneshot::Sender<Result<(), String>>,
    },
    LoadOlderHistory {
        channel_id: u16,
        before_seq: u64,
        reply: oneshot::Sender<Result<usize, String>>,
    },
    FetchPresence {
        page: u32,
        limit: u32,
        in_game_only: bool,
        reply: oneshot::Sender<Result<PresenceResponse, String>>,
    },
    SendSignal {
        target_peer_id: u64,
        kind: SignalKind,
        payload: Vec<u8>,
        reply: oneshot::Sender<Result<(), String>>,
    },
    DismissInvite(u64),
    ManualReconnect,
    FlushAndShutdown(oneshot::Sender<()>),
}

pub struct NetActorConfig {
    pub data_dir: PathBuf,
    pub initial_profile: SocialProfileConfig,
    pub activity_source: Arc<dyn ActivitySource>,
    pub dns_resolver: Arc<dyn DnsResolver>,
    pub extra_roots: Vec<CertificateDer<'static>>,
    pub pow_cancel: Arc<AtomicBool>,
    pub enable_os_watch: bool,
    pub sleep_tick_interval: Duration,
    pub ack_probe_min: Duration,
    pub ping_probe_min: Duration,
    pub min_ping_interval: Duration,
}

impl NetActorConfig {
    pub fn production(
        data_dir: PathBuf,
        initial_profile: SocialProfileConfig,
        activity_source: Arc<dyn ActivitySource>,
        pow_cancel: Arc<AtomicBool>,
    ) -> Self {
        Self {
            data_dir,
            initial_profile,
            activity_source,
            dns_resolver: Arc::new(SystemDnsResolver::new()),
            extra_roots: Vec::new(),
            pow_cancel,
            enable_os_watch: true,
            sleep_tick_interval: Duration::from_secs(5),
            ack_probe_min: Duration::from_secs(4),
            ping_probe_min: Duration::from_millis(1500),
            min_ping_interval: Duration::from_millis(5200),
        }
    }
}

/// Narrow cloneable handle used by Tauri commands, `UiGate`, and future `v0.4` bridges.
#[derive(Clone)]
pub struct NetHandle {
    cmd_tx: mpsc::Sender<NetCmd>,
    snapshot: Arc<RwLock<NetSnapshot>>,
    events: broadcast::Sender<NetEvent>,
    pow_cancel: Arc<AtomicBool>,
}

impl NetHandle {
    pub fn snapshot(&self) -> NetSnapshot {
        self.snapshot.read().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<NetEvent> {
        self.events.subscribe()
    }

    pub async fn update_profile(&self, profile: SocialProfileConfig) {
        let _ = self.cmd_tx.send(NetCmd::UpdateProfile(profile)).await;
    }

    pub async fn notify_activity_changed(&self) {
        let _ = self.cmd_tx.send(NetCmd::ActivityChanged).await;
    }

    pub async fn switch_channel(&self, channel_id: u16) {
        let _ = self.cmd_tx.send(NetCmd::SwitchChannel(channel_id)).await;
    }

    pub async fn mark_channel_read(&self, channel_id: u16) {
        let _ = self.cmd_tx.send(NetCmd::MarkChannelRead(channel_id)).await;
    }

    pub async fn send_message(&self, channel_id: u16, body: String) -> Result<u64, String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(NetCmd::SendMessage {
                channel_id,
                body,
                reply: tx,
            })
            .await
            .map_err(|_| "Сетевой модуль остановлен.".to_string())?;
        rx.await
            .map_err(|_| "Сетевой модуль не ответил.".to_string())?
    }

    pub async fn retry_outbox(&self, client_msg_id: u64) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(NetCmd::RetryOutbox {
                client_msg_id,
                reply: tx,
            })
            .await
            .map_err(|_| "Сетевой модуль остановлен.".to_string())?;
        rx.await
            .map_err(|_| "Сетевой модуль не ответил.".to_string())?
    }

    pub async fn load_older_history(
        &self,
        channel_id: u16,
        before_seq: u64,
    ) -> Result<usize, String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(NetCmd::LoadOlderHistory {
                channel_id,
                before_seq,
                reply: tx,
            })
            .await
            .map_err(|_| "Сетевой модуль остановлен.".to_string())?;
        rx.await
            .map_err(|_| "Сетевой модуль не ответил.".to_string())?
    }

    pub async fn fetch_presence(
        &self,
        page: u32,
        limit: u32,
        in_game_only: bool,
    ) -> Result<PresenceResponse, String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(NetCmd::FetchPresence {
                page,
                limit,
                in_game_only,
                reply: tx,
            })
            .await
            .map_err(|_| "Сетевой модуль остановлен.".to_string())?;
        rx.await
            .map_err(|_| "Сетевой модуль не ответил.".to_string())?
    }

    pub async fn send_signal(
        &self,
        target_peer_id: u64,
        kind: SignalKind,
        payload: Vec<u8>,
    ) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(NetCmd::SendSignal {
                target_peer_id,
                kind,
                payload,
                reply: tx,
            })
            .await
            .map_err(|_| "Сетевой модуль остановлен.".to_string())?;
        rx.await
            .map_err(|_| "Сетевой модуль не ответил.".to_string())?
    }

    pub async fn dismiss_invite(&self, signal_id: u64) {
        let _ = self.cmd_tx.send(NetCmd::DismissInvite(signal_id)).await;
    }

    pub async fn manual_reconnect(&self) {
        let _ = self.cmd_tx.send(NetCmd::ManualReconnect).await;
    }

    pub async fn flush_and_shutdown(&self) {
        self.pow_cancel.store(true, Ordering::Release);
        let (tx, rx) = oneshot::channel();
        if self.cmd_tx.send(NetCmd::FlushAndShutdown(tx)).await.is_ok() {
            let _ = tokio::time::timeout(Duration::from_millis(1500), rx).await;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProfileWire {
    callsign: String,
    edition: u8,
    in_game: bool,
    allow_invites: bool,
    location: String,
}

#[derive(Debug)]
struct PendingActivity {
    profile: ProfileWire,
    channel_id: u16,
    is_switch: bool,
}

#[derive(Debug)]
struct PendingSignal {
    sent_at: Instant,
    reply: oneshot::Sender<Result<(), String>>,
}

#[derive(Debug)]
enum SessionStop {
    Shutdown,
    ConfigChanged,
    OfflineRequested,
    Closed {
        code: Option<u16>,
        drain_range: Option<(u32, u32)>,
        reason: String,
    },
    ClockError,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn now_unix_ms_signed() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i128)
        .unwrap_or(0)
}

fn random_nonzero_u64() -> u64 {
    let mut rng = rand::thread_rng();
    loop {
        let v: u64 = rng.gen();
        if v != 0 {
            return v;
        }
    }
}

fn full_jitter_backoff_ms(attempt: u32) -> u64 {
    let exp = attempt.min(6);
    let cap_ms = (500u64.saturating_mul(1u64 << exp)).min(30_000);
    rand::thread_rng().gen_range(200..=cap_ms.max(200))
}

struct NetActor {
    cfg: NetActorConfig,
    tls_cfg: Option<Arc<ClientConfig>>,
    cmd_rx: mpsc::Receiver<NetCmd>,
    snapshot: Arc<RwLock<NetSnapshot>>,
    events: broadcast::Sender<NetEvent>,
    rev_counter: AtomicU64,

    profile: SocialProfileConfig,
    endpoint: Option<ParsedServerUrl>,
    sync: ClientSyncState,
    stale_dns: Arc<StaleDnsCache>,
    session: Option<StoredSession>,

    status: NetStatus,
    active_channel_id: u16,
    online_total: u32,
    in_game_total: u32,
    read_only: bool,
    motd: String,
    min_client_ver: u32,
    clock_offset_ms: i64,
    pending_invites: Vec<IncomingSignal>,
    invite_sender_cooldowns: HashMap<u64, u64>,
    presence: Vec<PeerEntryDto>,
    presence_total: u32,
    presence_in_game_total: u32,
    last_notice: Option<String>,

    link_up: Arc<Notify>,
    _os_watcher: Option<OsNetworkWatcher>,
    last_remint_at: Option<Instant>,
    cache_dirty_since: Option<Instant>,
    next_req_id: u64,
}

impl NetActor {
    fn spawn(cfg: NetActorConfig) -> NetHandle {
        let (cmd_tx, cmd_rx) = mpsc::channel(128);
        let (events, _) = broadcast::channel(64);
        let snapshot = Arc::new(RwLock::new(NetSnapshot::default()));
        let pow_cancel = Arc::clone(&cfg.pow_cancel);

        let handle = NetHandle {
            cmd_tx,
            snapshot: Arc::clone(&snapshot),
            events: events.clone(),
            pow_cancel,
        };

        let tls_cfg = build_client_tls_config(&cfg.extra_roots)
            .or_else(|_| build_client_tls_config(&[]))
            .ok();

        let link_up = Arc::new(Notify::new());
        let os_watcher = if cfg.enable_os_watch {
            OsNetworkWatcher::start(Arc::clone(&link_up)).ok()
        } else {
            None
        };

        let profile = cfg.initial_profile.clone();
        let endpoint = profile
            .server_url
            .as_deref()
            .and_then(|u| validate_server_url(u).ok());

        let (cache, session) = if let Some(ref ep) = endpoint {
            (
                load_net_cache(&cfg.data_dir, &ep.canonical_url),
                load_stored_session(&cfg.data_dir, &ep.canonical_url),
            )
        } else {
            (NetCache::default(), None)
        };
        let stale_dns = Arc::new(StaleDnsCache::from_map(cache.stale_dns.clone()));

        let mut actor = NetActor {
            cfg,
            tls_cfg,
            cmd_rx,
            snapshot,
            events,
            rev_counter: AtomicU64::new(0),
            profile,
            endpoint,
            sync: ClientSyncState::new(cache),
            stale_dns,
            session,
            status: NetStatus::Offline,
            active_channel_id: 0,
            online_total: 0,
            in_game_total: 0,
            read_only: false,
            motd: String::new(),
            min_client_ver: 0,
            clock_offset_ms: 0,
            pending_invites: Vec::new(),
            invite_sender_cooldowns: HashMap::new(),
            presence: Vec::new(),
            presence_total: 0,
            presence_in_game_total: 0,
            last_notice: None,
            link_up,
            _os_watcher: os_watcher,
            last_remint_at: None,
            cache_dirty_since: None,
            next_req_id: 1,
        };
        actor.publish_snapshot(None);

        tokio::spawn(async move {
            actor.run().await;
        });

        handle
    }

    fn next_req_id(&mut self) -> u64 {
        let id = self.next_req_id;
        self.next_req_id = self.next_req_id.wrapping_add(1).max(1);
        id
    }

    /// Single privacy filter inside `actor.rs`: enforces `share_game_activity`, `share_save_location`,
    /// and `SanitizeKind::Location` (0 URLs, <= 48 chars / 192 B).
    fn compute_profile_wire(&self) -> ProfileWire {
        let act = self.cfg.activity_source.poll_activity();
        let effective_in_game = self.profile.share_game_activity && act.in_game;
        let effective_location = if effective_in_game && self.profile.share_save_location {
            act.location
                .as_deref()
                .and_then(|raw| sanitize_optional_location(raw).ok())
                .unwrap_or_default()
        } else {
            String::new()
        };
        ProfileWire {
            callsign: self.profile.callsign.clone(),
            edition: act.edition,
            in_game: effective_in_game,
            allow_invites: self.profile.allow_invites,
            location: effective_location,
        }
    }

    fn publish_snapshot(&mut self, extra_event: Option<NetEvent>) -> u64 {
        let rev = self.rev_counter.fetch_add(1, Ordering::AcqRel) + 1;
        let act = self.cfg.activity_source.poll_activity();
        let current_location = if self.profile.share_game_activity
            && self.profile.share_save_location
            && act.in_game
        {
            act.location
                .as_deref()
                .and_then(|raw| sanitize_optional_location(raw).ok())
                .filter(|s| !s.is_empty())
        } else {
            None
        };

        let snap = NetSnapshot {
            state_rev: rev,
            status: self.status.clone(),
            server_url: self.endpoint.as_ref().map(|e| e.canonical_url.clone()),
            net_enabled: self.profile.net_enabled,
            peer_id: self.session.as_ref().map(|s| s.peer_id),
            peer_tag: self
                .session
                .as_ref()
                .map(|s| format!("{:04X}", molo_net_proto::peer_discriminator(s.peer_id))),
            active_channel_id: self.active_channel_id,
            online_total: self.online_total,
            in_game_total: self.in_game_total,
            read_only: self.read_only,
            motd: self.motd.clone(),
            min_client_ver: self.min_client_ver,
            update_recommended: self.min_client_ver > CLIENT_VERSION_NUM,
            clock_offset_ms: self.clock_offset_ms,
            channel_slowmodes: self.sync.channel_slowmodes,
            unread_counts: self.sync.unread_counts(),
            messages: self.sync.cache.channels.clone(),
            outbox: self.sync.cache.outbox.clone(),
            pending_invites: self.pending_invites.clone(),
            presence: self
                .presence
                .iter()
                .cloned()
                .map(UiPeerEntry::from)
                .collect(),
            presence_total: self.presence_total,
            presence_in_game_total: self.presence_in_game_total,
            current_location,
            last_notice: self.last_notice.clone(),
        };

        if let Ok(mut guard) = self.snapshot.write() {
            *guard = snap;
        }
        let _ = self
            .events
            .send(NetEvent::SnapshotUpdated { state_rev: rev });
        if let Some(ev) = extra_event {
            let _ = self.events.send(ev);
        }
        rev
    }

    fn set_status(&mut self, status: NetStatus) {
        if self.status != status {
            self.status = status.clone();
            let rev = self.publish_snapshot(None);
            let _ = self.events.send(NetEvent::StatusChanged {
                state_rev: rev,
                status,
            });
        }
    }

    fn flush_cache_now(&mut self) {
        self.cache_dirty_since = None;
        if let Some(ref ep) = self.endpoint {
            self.sync.cache.stale_dns = self.stale_dns.snapshot();
            let _ = save_net_cache(&self.cfg.data_dir, &ep.canonical_url, &self.sync.cache);
        }
    }

    fn mark_cache_dirty(&mut self) {
        if self.cache_dirty_since.is_none() {
            self.cache_dirty_since = Some(Instant::now());
        }
    }

    fn flush_cache_if_debounced(&mut self) {
        if self
            .cache_dirty_since
            .is_some_and(|t| t.elapsed() >= LIVE_CACHE_FLUSH_DEBOUNCE)
        {
            self.flush_cache_now();
        }
    }

    fn apply_profile_update(&mut self, new_profile: SocialProfileConfig) -> bool {
        let old_url = self.endpoint.as_ref().map(|e| e.canonical_url.clone());
        let old_enabled = self.profile.net_enabled;

        self.profile = new_profile;
        self.sync
            .filter_ignored_from_cache(&self.profile.ignore_list);
        self.pending_invites
            .retain(|s| !self.profile.ignore_list.contains(&s.from_peer_id));

        let new_ep = self
            .profile
            .server_url
            .as_deref()
            .and_then(|u| validate_server_url(u).ok());
        let new_url = new_ep.as_ref().map(|e| e.canonical_url.clone());

        let endpoint_changed = old_url != new_url;
        if endpoint_changed {
            self.flush_cache_now();
            self.endpoint = new_ep;
            if let Some(ref ep) = self.endpoint {
                let cache = load_net_cache(&self.cfg.data_dir, &ep.canonical_url);
                self.stale_dns = Arc::new(StaleDnsCache::from_map(cache.stale_dns.clone()));
                self.sync = ClientSyncState::new(cache);
                self.session = load_stored_session(&self.cfg.data_dir, &ep.canonical_url);
            } else {
                self.sync = ClientSyncState::new(NetCache::default());
                self.stale_dns = Arc::new(StaleDnsCache::default());
                self.session = None;
            }
            self.online_total = 0;
            self.in_game_total = 0;
            self.motd.clear();
            self.read_only = false;
            self.min_client_ver = 0;
            self.clock_offset_ms = 0;
            self.presence.clear();
            self.presence_total = 0;
            self.presence_in_game_total = 0;
            self.pending_invites.clear();
            self.invite_sender_cooldowns.clear();
            self.last_notice = None;
            self.last_remint_at = None;
        }

        if !self.profile.net_enabled || self.endpoint.is_none() {
            self.cfg.pow_cancel.store(true, Ordering::Release);
            self.set_status(NetStatus::Offline);
        } else {
            self.cfg.pow_cancel.store(false, Ordering::Release);
        }

        self.publish_snapshot(None);
        endpoint_changed || old_enabled != self.profile.net_enabled
    }

    fn is_online_configured(&self) -> bool {
        self.profile.net_enabled && self.endpoint.is_some()
    }

    /// Handles commands that can always execute even while offline or reconnecting.
    /// Returns `Some(true)` if shutdown requested, `Some(false)` if reconnection should wake up.
    fn handle_offline_or_local_cmd(&mut self, cmd: NetCmd) -> Option<bool> {
        match cmd {
            NetCmd::UpdateProfile(p) => {
                let changed = self.apply_profile_update(p);
                if changed {
                    return Some(false);
                }
            }
            NetCmd::ActivityChanged => {
                self.publish_snapshot(None);
            }
            NetCmd::SwitchChannel(ch) => {
                if usize::from(ch) < NUM_BUILTIN_CHANNELS {
                    self.active_channel_id = ch;
                    if self.sync.mark_channel_read(ch) {
                        self.flush_cache_now();
                    }
                    self.publish_snapshot(None);
                }
            }
            NetCmd::MarkChannelRead(ch) => {
                if self.sync.mark_channel_read(ch) {
                    self.flush_cache_now();
                    self.publish_snapshot(None);
                }
            }
            NetCmd::SendMessage {
                channel_id,
                body,
                reply,
            } => {
                let res = match sanitize_text(SanitizeKind::ChatBody, &body) {
                    Ok(clean) => {
                        let id = random_nonzero_u64();
                        match self
                            .sync
                            .enqueue_outbox(channel_id, clean, now_unix_ms(), id)
                        {
                            Ok(_) => {
                                self.flush_cache_now();
                                self.publish_snapshot(None);
                                Ok(id)
                            }
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Err(e) => Err(format!("Некорректное сообщение: {e}")),
                };
                let _ = reply.send(res);
            }
            NetCmd::RetryOutbox {
                client_msg_id,
                reply,
            } => {
                let new_id = random_nonzero_u64();
                let res = if self
                    .sync
                    .retry_failed_outbox(client_msg_id, new_id, now_unix_ms())
                    .is_some()
                {
                    self.flush_cache_now();
                    self.publish_snapshot(None);
                    Ok(())
                } else {
                    Err("Сообщение для повтора не найдено.".to_string())
                };
                let _ = reply.send(res);
            }
            NetCmd::LoadOlderHistory { reply, .. } => {
                let _ = reply.send(Err("Нет подключения к серверу.".to_string()));
            }
            NetCmd::FetchPresence { reply, .. } => {
                let _ = reply.send(Err("Нет подключения к серверу.".to_string()));
            }
            NetCmd::SendSignal { reply, .. } => {
                let _ = reply.send(Err("Нет подключения к серверу.".to_string()));
            }
            NetCmd::DismissInvite(sig_id) => {
                self.pending_invites.retain(|s| s.signal_id != sig_id);
                self.publish_snapshot(None);
            }
            NetCmd::ManualReconnect => {
                if self.is_online_configured() {
                    return Some(false);
                }
            }
            NetCmd::FlushAndShutdown(done) => {
                self.flush_cache_now();
                let _ = done.send(());
                return Some(true);
            }
        }
        None
    }

    async fn run(&mut self) {
        let mut attempt: u32 = 0;
        let mut forced_wait: Option<Duration> = None;
        let mut terminal_stop: Option<NetStatus> = None;

        loop {
            // Zero-ms Offline Fallback: 0 sockets, 0 DNS when offline or stopped terminally
            if !self.is_online_configured() {
                self.set_status(NetStatus::Offline);
                terminal_stop = None;
                attempt = 0;
                forced_wait = None;
                let Some(cmd) = self.cmd_rx.recv().await else {
                    self.flush_cache_now();
                    return;
                };
                if let Some(true) = self.handle_offline_or_local_cmd(cmd) {
                    return;
                }
                continue;
            }

            if let Some(ref stopped) = terminal_stop {
                self.set_status(stopped.clone());
                let Some(cmd) = self.cmd_rx.recv().await else {
                    self.flush_cache_now();
                    return;
                };
                match self.handle_offline_or_local_cmd(cmd) {
                    Some(true) => return,
                    Some(false) => {
                        // ManualReconnect or config change exits terminal stop
                        terminal_stop = None;
                        attempt = 0;
                        forced_wait = None;
                    }
                    None => {}
                }
                continue;
            }

            if let Some(wait) = forced_wait.take() {
                let allow_link_up_reset = !matches!(
                    self.status,
                    NetStatus::Revoked
                        | NetStatus::Replaced
                        | NetStatus::UpdateRequired
                        | NetStatus::RateLimited
                        | NetStatus::ClockError
                );
                let sleep = tokio::time::sleep(wait);
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        _ = &mut sleep => break,
                        _ = self.link_up.notified(), if allow_link_up_reset => {
                            attempt = 0;
                            break;
                        }
                        maybe_cmd = self.cmd_rx.recv() => {
                            let Some(cmd) = maybe_cmd else {
                                self.flush_cache_now();
                                return;
                            };
                            match self.handle_offline_or_local_cmd(cmd) {
                                Some(true) => return,
                                Some(false) => {
                                    attempt = 0;
                                    break;
                                }
                                None => {}
                            }
                        }
                    }
                }
                if !self.is_online_configured() {
                    continue;
                }
            }

            // Ensure valid session token (or mint via PoW in spawn_blocking)
            let Some(ep) = self.endpoint.clone() else {
                continue;
            };
            self.cfg.pow_cancel.store(false, Ordering::Release);

            let token_raw = match self.ensure_session_token(&ep).await {
                Ok(raw) => raw,
                Err(EnsureTokenErr::CancelledOrOffline) => continue,
                Err(EnsureTokenErr::Shutdown) => return,
                Err(EnsureTokenErr::ClockError) => {
                    self.set_status(NetStatus::ClockError);
                    attempt = attempt.saturating_add(1);
                    forced_wait = Some(Duration::from_millis(full_jitter_backoff_ms(attempt)));
                    continue;
                }
                Err(EnsureTokenErr::RetryAfter(wait, reason)) => {
                    attempt = attempt.saturating_add(1);
                    self.set_status(NetStatus::Reconnecting { attempt, reason });
                    forced_wait = Some(wait);
                    continue;
                }
                Err(EnsureTokenErr::Transient(reason)) => {
                    attempt = attempt.saturating_add(1);
                    self.set_status(NetStatus::Reconnecting { attempt, reason });
                    forced_wait = Some(Duration::from_millis(full_jitter_backoff_ms(attempt)));
                    continue;
                }
            };

            let session_started = Instant::now();
            self.set_status(NetStatus::Connecting);
            let stop = self.run_ws_session(&ep, token_raw).await;

            // Any in-flight Sending outbox messages return to Pending on disconnect
            if self.sync.reset_sending_to_pending() {
                self.flush_cache_now();
            }

            if session_started.elapsed() >= STABLE_SESSION_FOR_BACKOFF_RESET {
                attempt = 0;
            }

            match stop {
                SessionStop::Shutdown => {
                    self.flush_cache_now();
                    return;
                }
                SessionStop::OfflineRequested => {
                    self.set_status(NetStatus::Offline);
                }
                SessionStop::ConfigChanged => {
                    attempt = 0;
                    forced_wait = None;
                }
                SessionStop::ClockError => {
                    self.set_status(NetStatus::ClockError);
                    attempt = attempt.saturating_add(1);
                    forced_wait = Some(Duration::from_millis(full_jitter_backoff_ms(attempt)));
                }
                SessionStop::Closed {
                    code,
                    drain_range,
                    reason,
                } => match code {
                    Some(CLOSE_TOKEN_REVOKED) => {
                        delete_stored_session(&self.cfg.data_dir, &ep.canonical_url);
                        self.session = None;
                        terminal_stop = Some(NetStatus::Revoked);
                    }
                    Some(CLOSE_REPLACED_SESSION) => {
                        terminal_stop = Some(NetStatus::Replaced);
                    }
                    Some(CLOSE_UNSUPPORTED_PROTO) => {
                        terminal_stop = Some(NetStatus::UpdateRequired);
                    }
                    Some(CLOSE_TOKEN_EXPIRED) => {
                        delete_stored_session(&self.cfg.data_dir, &ep.canonical_url);
                        self.session = None;
                        attempt = attempt.saturating_add(1);
                        let cooldown_rem = self
                            .last_remint_at
                            .map(|t| REMINT_COOLDOWN.saturating_sub(t.elapsed()))
                            .unwrap_or(Duration::ZERO);
                        let backoff = Duration::from_millis(full_jitter_backoff_ms(attempt));
                        forced_wait = Some(cooldown_rem.max(backoff));
                        self.set_status(NetStatus::Reconnecting {
                            attempt,
                            reason: "Токен истёк — перевыпуск сессии".to_string(),
                        });
                    }
                    Some(CLOSE_RATE_LIMITED) => {
                        attempt = attempt.max(3).saturating_add(1);
                        self.set_status(NetStatus::RateLimited);
                        forced_wait = Some(Duration::from_millis(full_jitter_backoff_ms(attempt)));
                    }
                    Some(CLOSE_DRAIN) => {
                        let (min_ms, max_ms) = drain_range.unwrap_or((500, 10_000));
                        let lo = u64::from(min_ms.min(max_ms)).max(200);
                        let hi = u64::from(max_ms.max(min_ms)).max(lo);
                        let jitter = rand::thread_rng().gen_range(lo..=hi);
                        self.set_status(NetStatus::Reconnecting {
                            attempt: 1,
                            reason: "Плановая перезагрузка сервера".to_string(),
                        });
                        forced_wait = Some(Duration::from_millis(jitter));
                    }
                    _ => {
                        attempt = attempt.saturating_add(1);
                        self.set_status(NetStatus::Reconnecting { attempt, reason });
                        forced_wait = Some(Duration::from_millis(full_jitter_backoff_ms(attempt)));
                    }
                },
            }
        }
    }

    async fn ensure_session_token(
        &mut self,
        ep: &ParsedServerUrl,
    ) -> Result<[u8; TOKEN_RAW_LEN], EnsureTokenErr> {
        if let Some(ref s) = self.session {
            if let Ok(raw) = decode_token_b64(&s.token_b64) {
                if u64::from(s.exp) > now_unix_sec().saturating_add(60) {
                    return Ok(raw);
                }
            }
        }

        // Cooldown: max 1 PoW re-mint per 60s
        if let Some(last) = self.last_remint_at {
            if last.elapsed() < REMINT_COOLDOWN {
                return Err(EnsureTokenErr::RetryAfter(
                    REMINT_COOLDOWN.saturating_sub(last.elapsed()),
                    "Пауза перед повторным выпуском токена".to_string(),
                ));
            }
        }

        let Some(tls_cfg) = self.tls_cfg.clone() else {
            return Err(EnsureTokenErr::Transient(
                "TLS configuration unavailable".to_string(),
            ));
        };

        self.set_status(NetStatus::SolvingPow);
        let ch_resp = match http_get_challenge(
            ep,
            self.cfg.dns_resolver.as_ref(),
            &self.stale_dns,
            Arc::clone(&tls_cfg),
        )
        .await
        {
            Ok(c) => c,
            Err(HttpClientError::Transport(TransportError::ClockError(_))) => {
                return Err(EnsureTokenErr::ClockError);
            }
            Err(HttpClientError::HttpStatus {
                retry_after: Some(d),
                body,
                ..
            }) => return Err(EnsureTokenErr::RetryAfter(d, body)),
            Err(e) => return Err(EnsureTokenErr::Transient(e.to_string())),
        };

        let mac = decode_mac_b64(&ch_resp.mac_b64)
            .map_err(|e| EnsureTokenErr::Transient(format!("challenge mac decode: {e}")))?;
        let pow_ch = PowChallenge {
            challenge_id: ch_resp.challenge_id,
            ts_sec: ch_resp.ts_sec,
            difficulty: ch_resp.difficulty,
            mac,
        };

        let pow_fut = solve_pow_async(pow_ch, Arc::clone(&self.cfg.pow_cancel));
        tokio::pin!(pow_fut);

        let nonce = loop {
            tokio::select! {
                res = &mut pow_fut => {
                    match res {
                        Ok(Some(n)) => break n,
                        Ok(None) => return Err(EnsureTokenErr::CancelledOrOffline),
                        Err(e) => return Err(EnsureTokenErr::Transient(e)),
                    }
                }
                maybe_cmd = self.cmd_rx.recv() => {
                    let Some(cmd) = maybe_cmd else {
                        self.cfg.pow_cancel.store(true, Ordering::Release);
                        return Err(EnsureTokenErr::Shutdown);
                    };
                    if let Some(shutdown) = self.handle_offline_or_local_cmd(cmd) {
                        self.cfg.pow_cancel.store(true, Ordering::Release);
                        if shutdown {
                            return Err(EnsureTokenErr::Shutdown);
                        }
                        return Err(EnsureTokenErr::CancelledOrOffline);
                    }
                }
            }
        };

        let mint_req = TokenMintRequest {
            challenge_id: ch_resp.challenge_id,
            ts_sec: ch_resp.ts_sec,
            difficulty: ch_resp.difficulty,
            mac_b64: ch_resp.mac_b64,
            nonce,
        };

        let minted = match http_post_token(
            ep,
            &mint_req,
            self.cfg.dns_resolver.as_ref(),
            &self.stale_dns,
            Arc::clone(&tls_cfg),
        )
        .await
        {
            Ok(m) => m,
            Err(HttpClientError::Transport(TransportError::ClockError(_))) => {
                return Err(EnsureTokenErr::ClockError);
            }
            Err(HttpClientError::HttpStatus {
                retry_after: Some(d),
                body,
                ..
            }) => return Err(EnsureTokenErr::RetryAfter(d, body)),
            Err(e) => return Err(EnsureTokenErr::Transient(e.to_string())),
        };

        self.last_remint_at = Some(Instant::now());
        let raw = decode_token_b64(&minted.token_b64)
            .map_err(|e| EnsureTokenErr::Transient(format!("minted token decode: {e}")))?;

        let old_peer_id = self.session.as_ref().map(|s| s.peer_id);
        let new_session = StoredSession {
            peer_id: minted.peer_id,
            token_b64: minted.token_b64,
            exp: minted.exp,
        };
        let _ = save_stored_session(&self.cfg.data_dir, &ep.canonical_url, &new_session);
        self.session = Some(new_session);

        if old_peer_id.is_some() && old_peer_id != Some(minted.peer_id) {
            self.last_notice = Some(format!(
                "Выдан новый сетевой идентификатор #{:04X}",
                molo_net_proto::peer_discriminator(minted.peer_id)
            ));
            let rev = self.publish_snapshot(None);
            let _ = self.events.send(NetEvent::PeerIdChanged {
                state_rev: rev,
                old_peer_id,
                new_peer_id: minted.peer_id,
            });
        } else {
            self.publish_snapshot(None);
        }

        Ok(raw)
    }

    async fn run_ws_session(
        &mut self,
        ep: &ParsedServerUrl,
        token_raw: [u8; TOKEN_RAW_LEN],
    ) -> SessionStop {
        let Some(tls_cfg) = self.tls_cfg.clone() else {
            return SessionStop::Closed {
                code: None,
                drain_range: None,
                reason: "TLS configuration unavailable".to_string(),
            };
        };

        let ws = match connect_ws(
            ep,
            self.cfg.dns_resolver.as_ref(),
            &self.stale_dns,
            Arc::clone(&tls_cfg),
        )
        .await
        {
            Ok(w) => w,
            Err(TransportError::ClockError(_)) => return SessionStop::ClockError,
            Err(TransportError::Connect(reason)) => {
                return SessionStop::Closed {
                    code: None,
                    drain_range: None,
                    reason,
                };
            }
        };

        let (mut ws_read, mut ws_write) = ws.split(tokio::io::split);

        let initial_profile = self.compute_profile_wire();
        let initial_ch = self.active_channel_id;
        let last_seq = self
            .sync
            .cache
            .last_applied_seq
            .get(usize::from(initial_ch))
            .copied()
            .unwrap_or(0);

        let hello = ClientFrame::Hello {
            proto_v: PROTO_VERSION,
            token: token_raw,
            callsign: initial_profile.callsign.clone(),
            edition: initial_profile.edition,
            in_game: initial_profile.in_game,
            allow_invites: initial_profile.allow_invites,
            location: initial_profile.location.clone(),
            channel_id: initial_ch,
            last_applied_seq: last_seq,
        };
        let Ok(hello_bytes) = hello.encode() else {
            return SessionStop::Closed {
                code: None,
                drain_range: None,
                reason: "Hello encode error".to_string(),
            };
        };
        if let Err(e) = write_ws_binary_and_flush(&mut ws_write, &hello_bytes).await {
            return SessionStop::Closed {
                code: None,
                drain_range: None,
                reason: format!("Hello send failed: {e}"),
            };
        }

        // Wait for Welcome (5s timeout)
        let mut noop_send = |_: Frame<'_>| async { Ok::<(), fastwebsockets::WebSocketError>(()) };
        let welcome_frame =
            match tokio::time::timeout(Duration::from_secs(5), ws_read.read_frame(&mut noop_send))
                .await
            {
                Ok(Ok(frame)) => frame,
                Ok(Err(e)) => {
                    return SessionStop::Closed {
                        code: None,
                        drain_range: None,
                        reason: format!("Welcome read failed: {e}"),
                    };
                }
                Err(_) => {
                    return SessionStop::Closed {
                        code: None,
                        drain_range: None,
                        reason: "Welcome timeout".to_string(),
                    };
                }
            };

        if welcome_frame.opcode == OpCode::Close {
            let code = parse_close_code(welcome_frame.payload.as_ref());
            return SessionStop::Closed {
                code,
                drain_range: None,
                reason: format!("closed during handshake ({code:?})"),
            };
        }
        if welcome_frame.opcode != OpCode::Binary {
            return SessionStop::Closed {
                code: None,
                drain_range: None,
                reason: "expected Binary Welcome frame".to_string(),
            };
        }

        let (
            peer_id,
            server_epoch,
            server_ts_ms,
            head_seq,
            inline_count,
            online_total,
            in_game_total,
            heartbeat_s,
            refreshed_token,
            server_flags,
            min_client_ver,
            channel_meta,
            motd,
        ) = match ServerFrame::decode(welcome_frame.payload.as_ref()) {
            Ok(ServerFrame::Welcome {
                peer_id,
                server_epoch,
                server_ts_ms,
                head_seq,
                inline_count,
                online_total,
                in_game_total,
                heartbeat_s,
                refreshed_token,
                server_flags,
                min_client_ver,
                channel_meta,
                motd,
                ..
            }) => (
                peer_id,
                server_epoch,
                server_ts_ms,
                head_seq,
                inline_count,
                online_total,
                in_game_total,
                heartbeat_s,
                refreshed_token,
                server_flags,
                min_client_ver,
                channel_meta,
                motd,
            ),
            _ => {
                return SessionStop::Closed {
                    code: None,
                    drain_range: None,
                    reason: "invalid Welcome frame".to_string(),
                };
            }
        };

        // Atomically persist refreshed token if server issued one in Welcome
        if let Some(new_tok) = refreshed_token {
            let exp = u32::from_le_bytes([new_tok[13], new_tok[14], new_tok[15], new_tok[16]]);
            let updated = StoredSession {
                peer_id,
                token_b64: encode_token_b64(&new_tok),
                exp,
            };
            let _ = save_stored_session(&self.cfg.data_dir, &ep.canonical_url, &updated);
            self.session = Some(updated);
        }

        self.online_total = online_total;
        self.in_game_total = in_game_total;
        self.read_only = (server_flags & SERVER_FLAG_READ_ONLY) != 0;
        self.min_client_ver = min_client_ver;
        self.motd = motd;
        self.clock_offset_ms = (server_ts_ms as i128 - now_unix_ms_signed())
            .clamp(i128::from(i64::MIN), i128::from(i64::MAX))
            as i64;

        let welcome_decision = self.sync.on_welcome(
            initial_ch,
            server_epoch,
            head_seq,
            inline_count,
            &channel_meta,
        );
        if welcome_decision.immediate_flush {
            self.flush_cache_now();
        }
        self.set_status(NetStatus::Connected);

        // Tracking state for split SetActivity & symmetric reconciliation
        let mut last_accepted_profile = initial_profile.clone();
        let mut last_accepted_active_channel_id = initial_ch;
        let mut desired_profile = initial_profile;
        let mut desired_active_channel_id = initial_ch;
        let mut in_flight_activities: HashMap<u64, PendingActivity> = HashMap::new();
        let mut latest_switch_req_id: u64 = 0;
        let mut profile_sync_deadline: Option<Instant> = None;
        let mut switch_retry_deadline: Option<Instant> = None;

        // Pending inline drop count after epoch reset
        let mut inline_drop_remaining: u8 = if welcome_decision.drop_inline {
            inline_count
        } else {
            0
        };

        // Background HTTP catchup channel so WS loop never stalls on HTTP
        let (http_tx, mut http_rx) =
            mpsc::channel::<(u16, bool, Result<ChannelMessagesResponse, HttpClientError>)>(8);

        if let Some(mode) = welcome_decision.fetch_mode {
            self.spawn_history_fetch(ep, initial_ch, mode, http_tx.clone());
        }

        // Track in-flight SendMsg / SignalSend timestamps for Ack-blackhole detection
        let mut in_flight_chat_sent: HashMap<u64, Instant> = HashMap::new();
        let mut in_flight_signals: HashMap<u64, PendingSignal> = HashMap::new();

        // Drain any Pending outbox immediately on Welcome
        self.flush_pending_outbox(&mut ws_write, &mut in_flight_chat_sent)
            .await;

        // Keepalive, sleep-jump & adaptive RTT probe state
        let mut last_rx = Instant::now();
        let mut last_sleep_tick_inst = Instant::now();
        let mut last_sleep_tick_sys = now_unix_ms_signed();
        let mut ewma_rtt_ms: f64 = 200.0;
        let mut active_ping: Option<(u32, Instant, Instant)> = None; // (nonce, sent_at, deadline)
        let mut last_app_ping_sent_at: Option<Instant> = None;
        let mut ping_nonce: u32 = 1;
        let heartbeat_base = u64::from(heartbeat_s.max(5));
        let heartbeat_jitter = rand::thread_rng().gen_range(0..=5u64);
        let heartbeat_interval =
            Duration::from_secs(heartbeat_base.saturating_sub(2) + heartbeat_jitter);
        let mut drain_range: Option<(u32, u32)> = None;

        let mut tick =
            tokio::time::interval(self.cfg.sleep_tick_interval.min(Duration::from_millis(250)));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_sleep_check = Instant::now();

        loop {
            let read_fut = ws_read.read_frame(&mut noop_send);
            tokio::pin!(read_fut);

            loop {
                tokio::select! {
                    frame_res = &mut read_fut => {
                        last_rx = Instant::now();
                        match frame_res {
                            Ok(frame) => {
                                match frame.opcode {
                                    OpCode::Close => {
                                        let code = parse_close_code(frame.payload.as_ref());
                                        return SessionStop::Closed {
                                            code,
                                            drain_range,
                                            reason: format!("server closed WS ({code:?})"),
                                        };
                                    }
                                    OpCode::Ping => {
                                        let _ = ws_write
                                            .write_frame(Frame::pong(Payload::Borrowed(frame.payload.as_ref())))
                                            .await;
                                        let _ = ws_write.flush().await;
                                    }
                                    OpCode::Pong => {}
                                    OpCode::Binary => {
                                        if let Ok(srv) = ServerFrame::decode(frame.payload.as_ref()) {
                                            match srv {
                                                ServerFrame::LiveMsg {
                                                    channel_id,
                                                    seq,
                                                    ts_ms,
                                                    author_id,
                                                    edition,
                                                    callsign,
                                                    body,
                                                } => {
                                                    if inline_drop_remaining > 0 {
                                                        inline_drop_remaining -= 1;
                                                    } else {
                                                        let msg = CachedMessage {
                                                            channel_id,
                                                            seq,
                                                            ts_ms,
                                                            author_id,
                                                            author_tag: format!(
                                                                "{:04X}",
                                                                molo_net_proto::peer_discriminator(author_id)
                                                            ),
                                                            edition,
                                                            callsign,
                                                            body,
                                                            gap_before: false,
                                                        };
                                                        match self.sync.on_live_msg(
                                                            msg,
                                                            self.active_channel_id,
                                                            &self.profile.ignore_list,
                                                        ) {
                                                            LiveApplyOutcome::Applied { channel_id: ch, visible_messages } => {
                                                                self.mark_cache_dirty();
                                                                let rev = self.publish_snapshot(None);
                                                                for vm in visible_messages {
                                                                    let _ = self.events.send(NetEvent::MessageReceived {
                                                                        state_rev: rev,
                                                                        channel_id: ch,
                                                                        msg: vm,
                                                                    });
                                                                }
                                                            }
                                                            LiveApplyOutcome::OverflowNeedsFreshTail { channel_id: ch } => {
                                                                self.flush_cache_now();
                                                                self.spawn_history_fetch(
                                                                    ep,
                                                                    ch,
                                                                    HistoryFetchMode::FreshTail,
                                                                    http_tx.clone(),
                                                                );
                                                            }
                                                            LiveApplyOutcome::BufferedPending { .. }
                                                            | LiveApplyOutcome::Duplicate
                                                            | LiveApplyOutcome::IgnoredChannel => {}
                                                        }
                                                    }
                                                }
                                                ServerFrame::Ack { ack_kind, ref_id, seq, ts_ms: _, status } => {
                                                    match ack_kind {
                                                        AckKind::Chat => {
                                                            in_flight_chat_sent.remove(&ref_id);
                                                            if self.sync.on_chat_ack(ref_id, seq, status, self.active_channel_id) {
                                                                self.flush_cache_now();
                                                                self.publish_snapshot(None);
                                                            }
                                                        }
                                                        AckKind::Signal => {
                                                            if let Some(pending) = in_flight_signals.remove(&ref_id) {
                                                                let r = match status {
                                                                    AckStatus::Ok | AckStatus::Dedup => Ok(()),
                                                                    AckStatus::TargetOffline => Err("Игрок сейчас не в сети.".to_string()),
                                                                    AckStatus::InvitesDisabled => Err("Игрок отключил приглашения.".to_string()),
                                                                    AckStatus::RateLimited => Err("Слишком частая отправка сигналов.".to_string()),
                                                                    AckStatus::Muted => Err("Отправка сигналов временно ограничена.".to_string()),
                                                                    _ => Err("Сигнал отклонён сервером.".to_string()),
                                                                };
                                                                let _ = pending.reply.send(r);
                                                            }
                                                        }
                                                        AckKind::ActivityOrSwitch => {
                                                            if let Some(sent) = in_flight_activities.remove(&ref_id) {
                                                                match status {
                                                                    AckStatus::Ok => {
                                                                        last_accepted_profile = sent.profile;
                                                                        last_accepted_active_channel_id = sent.channel_id;

                                                                        // Symmetric reconciliation of BOTH fields on any accepted Ack(0)!
                                                                        if desired_profile != last_accepted_profile && profile_sync_deadline.is_none() {
                                                                            profile_sync_deadline = Some(Instant::now() + PROFILE_DEBOUNCE);
                                                                        }
                                                                        if desired_active_channel_id != last_accepted_active_channel_id {
                                                                            let new_req_id = self.next_req_id();
                                                                            latest_switch_req_id = new_req_id;
                                                                            let frame = ClientFrame::SetActivity {
                                                                                req_id: new_req_id,
                                                                                callsign: last_accepted_profile.callsign.clone(),
                                                                                edition: last_accepted_profile.edition,
                                                                                in_game: last_accepted_profile.in_game,
                                                                                allow_invites: last_accepted_profile.allow_invites,
                                                                                location: last_accepted_profile.location.clone(),
                                                                                active_channel_id: desired_active_channel_id,
                                                                            };
                                                                            if let Ok(raw) = frame.encode() {
                                                                                if write_ws_binary_and_flush(&mut ws_write, &raw).await.is_ok() {
                                                                                    in_flight_activities.insert(
                                                                                        new_req_id,
                                                                                        PendingActivity {
                                                                                            profile: last_accepted_profile.clone(),
                                                                                            channel_id: desired_active_channel_id,
                                                                                            is_switch: true,
                                                                                        },
                                                                                    );
                                                                                }
                                                                            }
                                                                        }

                                                                        // Sync switched channel feed ONLY for `latest_switch_req_id`
                                                                        if sent.is_switch && ref_id == latest_switch_req_id {
                                                                            let ch_idx = usize::from(sent.channel_id);
                                                                            if ch_idx < NUM_BUILTIN_CHANNELS {
                                                                                self.sync.channel_heads[ch_idx] = self.sync.channel_heads[ch_idx].max(seq);
                                                                                if self.sync.cache.needs_fresh_tail[ch_idx] {
                                                                                    self.spawn_history_fetch(
                                                                                        ep,
                                                                                        sent.channel_id,
                                                                                        HistoryFetchMode::FreshTail,
                                                                                        http_tx.clone(),
                                                                                    );
                                                                                } else if seq > self.sync.cache.last_applied_seq[ch_idx] {
                                                                                    self.spawn_history_fetch(
                                                                                        ep,
                                                                                        sent.channel_id,
                                                                                        HistoryFetchMode::After(self.sync.cache.last_applied_seq[ch_idx]),
                                                                                        http_tx.clone(),
                                                                                    );
                                                                                } else if self.sync.mark_channel_read(sent.channel_id) {
                                                                                    self.flush_cache_now();
                                                                                }
                                                                            }
                                                                            self.publish_snapshot(None);
                                                                        }
                                                                    }
                                                                    AckStatus::RateLimited => {
                                                                        // Do NOT consider channel switched; schedule 1s retry!
                                                                        if sent.is_switch && ref_id == latest_switch_req_id {
                                                                            switch_retry_deadline = Some(Instant::now() + SWITCH_RATE_LIMIT_RETRY_DELAY);
                                                                        } else if desired_profile != last_accepted_profile {
                                                                            profile_sync_deadline = Some(Instant::now() + PROFILE_DEBOUNCE);
                                                                        }
                                                                    }
                                                                    _ => {}
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                                ServerFrame::Pong {
                                                    nonce,
                                                    online_total,
                                                    in_game_total,
                                                    server_flags,
                                                    ch_heads,
                                                } => {
                                                    if let Some((expected, sent_at, _)) = active_ping {
                                                        if expected == nonce {
                                                            let rtt = sent_at.elapsed().as_secs_f64() * 1000.0;
                                                            ewma_rtt_ms = 0.7 * ewma_rtt_ms + 0.3 * rtt;
                                                            active_ping = None;
                                                        }
                                                    }
                                                    self.online_total = online_total;
                                                    self.in_game_total = in_game_total;
                                                    self.read_only = (server_flags & SERVER_FLAG_READ_ONLY) != 0;
                                                    self.sync.update_channel_heads_from_pong(&ch_heads);
                                                    self.publish_snapshot(None);
                                                }
                                                ServerFrame::Drain {
                                                    reconnect_min_ms,
                                                    reconnect_max_ms,
                                                } => {
                                                    drain_range = Some((reconnect_min_ms, reconnect_max_ms));
                                                    self.read_only = true;
                                                    self.publish_snapshot(None);
                                                }
                                                ServerFrame::SignalDeliver {
                                                    signal_id,
                                                    from_peer_id,
                                                    from_callsign,
                                                    from_edition,
                                                    kind,
                                                    payload,
                                                    ts_ms,
                                                } => {
                                                    if self.accept_incoming_signal(
                                                        signal_id,
                                                        from_peer_id,
                                                        from_callsign,
                                                        from_edition,
                                                        kind as u8,
                                                        payload,
                                                        ts_ms,
                                                    ) {
                                                        let sig = self.pending_invites.last().cloned();
                                                        let rev = self.publish_snapshot(None);
                                                        if let Some(signal) = sig {
                                                            let _ = self.events.send(NetEvent::SignalReceived {
                                                                state_rev: rev,
                                                                signal,
                                                            });
                                                        }
                                                    }
                                                }
                                                ServerFrame::Welcome { .. } => {}
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            Err(e) => {
                                return SessionStop::Closed {
                                    code: None,
                                    drain_range,
                                    reason: format!("WS read error: {e}"),
                                };
                            }
                        }
                        break; // Re-enter outer loop to create fresh read_fut
                    }

                    Some((ch, is_fresh_tail, http_res)) = http_rx.recv() => {
                        if let Ok(resp) = http_res {
                            if self.sync.apply_http_messages(
                                ch,
                                resp,
                                is_fresh_tail,
                                self.active_channel_id,
                                &self.profile.ignore_list,
                            ).is_ok() {
                                self.flush_cache_now();
                                self.publish_snapshot(None);
                            }
                        }
                    }

                    maybe_cmd = self.cmd_rx.recv() => {
                        let Some(cmd) = maybe_cmd else {
                            return SessionStop::Shutdown;
                        };
                        match cmd {
                            NetCmd::UpdateProfile(p) => {
                                let conn_changed = self.apply_profile_update(p);
                                if !self.is_online_configured() {
                                    return SessionStop::OfflineRequested;
                                }
                                if conn_changed {
                                    return SessionStop::ConfigChanged;
                                }
                                desired_profile = self.compute_profile_wire();
                                if desired_profile != last_accepted_profile {
                                    profile_sync_deadline = Some(Instant::now() + PROFILE_DEBOUNCE);
                                }
                            }
                            NetCmd::ActivityChanged => {
                                desired_profile = self.compute_profile_wire();
                                if desired_profile != last_accepted_profile && profile_sync_deadline.is_none() {
                                    profile_sync_deadline = Some(Instant::now() + PROFILE_DEBOUNCE);
                                }
                                self.publish_snapshot(None);
                            }
                            NetCmd::SwitchChannel(ch) => {
                                if usize::from(ch) < NUM_BUILTIN_CHANNELS {
                                    self.active_channel_id = ch;
                                    desired_active_channel_id = ch;
                                    switch_retry_deadline = None;
                                    // 0ms debounce channel switch using `last_accepted_profile`!
                                    let req_id = self.next_req_id();
                                    latest_switch_req_id = req_id;
                                    let frame = ClientFrame::SetActivity {
                                        req_id,
                                        callsign: last_accepted_profile.callsign.clone(),
                                        edition: last_accepted_profile.edition,
                                        in_game: last_accepted_profile.in_game,
                                        allow_invites: last_accepted_profile.allow_invites,
                                        location: last_accepted_profile.location.clone(),
                                        active_channel_id: ch,
                                    };
                                    if let Ok(raw) = frame.encode() {
                                        if write_ws_binary_and_flush(&mut ws_write, &raw).await.is_err() {
                                            return SessionStop::Closed {
                                                code: None,
                                                drain_range,
                                                reason: "SetActivity write failed".into(),
                                            };
                                        }
                                        in_flight_activities.insert(
                                            req_id,
                                            PendingActivity {
                                                profile: last_accepted_profile.clone(),
                                                channel_id: ch,
                                                is_switch: true,
                                            },
                                        );
                                    }
                                    self.publish_snapshot(None);
                                }
                            }
                            NetCmd::MarkChannelRead(ch) => {
                                if self.sync.mark_channel_read(ch) {
                                    self.flush_cache_now();
                                    self.publish_snapshot(None);
                                }
                            }
                            NetCmd::SendMessage { channel_id, body, reply } => {
                                let res = match sanitize_text(SanitizeKind::ChatBody, &body) {
                                    Ok(clean) => {
                                        let id = random_nonzero_u64();
                                        match self.sync.enqueue_outbox(channel_id, clean, now_unix_ms(), id) {
                                            Ok(_) => {
                                                self.flush_cache_now();
                                                self.publish_snapshot(None);
                                                Ok(id)
                                            }
                                            Err(e) => Err(e.to_string()),
                                        }
                                    }
                                    Err(e) => Err(format!("Некорректное сообщение: {e}")),
                                };
                                let _ = reply.send(res);
                                self.flush_pending_outbox(&mut ws_write, &mut in_flight_chat_sent).await;
                            }
                            NetCmd::RetryOutbox { client_msg_id, reply } => {
                                let new_id = random_nonzero_u64();
                                let res = if self.sync.retry_failed_outbox(client_msg_id, new_id, now_unix_ms()).is_some() {
                                    self.flush_cache_now();
                                    self.publish_snapshot(None);
                                    Ok(())
                                } else {
                                    Err("Сообщение для повтора не найдено.".to_string())
                                };
                                let _ = reply.send(res);
                                self.flush_pending_outbox(&mut ws_write, &mut in_flight_chat_sent).await;
                            }
                            NetCmd::LoadOlderHistory { channel_id, before_seq, reply } => {
                                if let Some(tok) = self.session.as_ref().map(|s| s.token_b64.clone()) {
                                    let res = http_get_messages(
                                        ep,
                                        &tok,
                                        channel_id,
                                        HistoryQuery::Before { before_seq, limit: 50 },
                                        self.cfg.dns_resolver.as_ref(),
                                        &self.stale_dns,
                                        Arc::clone(&tls_cfg),
                                    )
                                    .await;
                                    match res {
                                        Ok(resp) => {
                                            let added = self.sync.apply_before_history(
                                                channel_id,
                                                resp,
                                                &self.profile.ignore_list,
                                            );
                                            self.mark_cache_dirty();
                                            self.publish_snapshot(None);
                                            let _ = reply.send(Ok(added));
                                        }
                                        Err(e) => {
                                            let _ = reply.send(Err(e.to_string()));
                                        }
                                    }
                                } else {
                                    let _ = reply.send(Err("Нет активной сессии.".into()));
                                }
                            }
                            NetCmd::FetchPresence { page, limit, in_game_only, reply } => {
                                if let Some(tok) = self.session.as_ref().map(|s| s.token_b64.clone()) {
                                    let res = http_get_presence(
                                        ep,
                                        &tok,
                                        page,
                                        limit,
                                        in_game_only,
                                        self.cfg.dns_resolver.as_ref(),
                                        &self.stale_dns,
                                        Arc::clone(&tls_cfg),
                                    )
                                    .await;
                                    match res {
                                        Ok(resp) => {
                                            self.presence = resp.items.clone();
                                            self.presence_total = resp.online_total;
                                            self.presence_in_game_total = resp.in_game_total;
                                            self.online_total = resp.online_total;
                                            self.in_game_total = resp.in_game_total;
                                            self.publish_snapshot(None);
                                            let _ = reply.send(Ok(resp));
                                        }
                                        Err(e) => {
                                            let _ = reply.send(Err(e.to_string()));
                                        }
                                    }
                                } else {
                                    let _ = reply.send(Err("Нет активной сессии.".into()));
                                }
                            }
                            NetCmd::SendSignal { target_peer_id, kind, payload, reply } => {
                                let signal_id = random_nonzero_u64();
                                let frame = ClientFrame::SignalSend {
                                    signal_id,
                                    target_peer_id,
                                    kind,
                                    payload: Bytes::from(payload),
                                };
                                match frame.encode() {
                                    Ok(raw) => {
                                        if write_ws_binary_and_flush(&mut ws_write, &raw).await.is_err() {
                                            let _ = reply.send(Err("Ошибка отправки сигнала.".into()));
                                            return SessionStop::Closed {
                                                code: None,
                                                drain_range,
                                                reason: "SignalSend write failed".into(),
                                            };
                                        }
                                        in_flight_signals.insert(
                                            signal_id,
                                            PendingSignal {
                                                sent_at: Instant::now(),
                                                reply,
                                            },
                                        );
                                    }
                                    Err(e) => {
                                        let _ = reply.send(Err(format!("Некорректный сигнал: {e}")));
                                    }
                                }
                            }
                            NetCmd::DismissInvite(sig_id) => {
                                self.pending_invites.retain(|s| s.signal_id != sig_id);
                                self.publish_snapshot(None);
                            }
                            NetCmd::ManualReconnect => {
                                return SessionStop::ConfigChanged;
                            }
                            NetCmd::FlushAndShutdown(done) => {
                                self.flush_cache_now();
                                let _ = done.send(());
                                return SessionStop::Shutdown;
                            }
                        }
                    }

                    _ = tick.tick() => {
                        let now = Instant::now();

                        // 1. Outbox expiry (checked_sub protects against backwards clock!)
                        if self.sync.expire_outbox(now_unix_ms()) {
                            self.flush_cache_now();
                            self.publish_snapshot(None);
                        }

                        // 2. Debounced LiveMsg cache flush (5s)
                        self.flush_cache_if_debounced();

                        // 3. Debounced profile-only SetActivity (1s) carrying `last_accepted_active_channel_id`
                        if profile_sync_deadline.is_some_and(|d| now >= d) {
                            profile_sync_deadline = None;
                            if desired_profile != last_accepted_profile {
                                let req_id = self.next_req_id();
                                let frame = ClientFrame::SetActivity {
                                    req_id,
                                    callsign: desired_profile.callsign.clone(),
                                    edition: desired_profile.edition,
                                    in_game: desired_profile.in_game,
                                    allow_invites: desired_profile.allow_invites,
                                    location: desired_profile.location.clone(),
                                    active_channel_id: last_accepted_active_channel_id,
                                };
                                if let Ok(raw) = frame.encode() {
                                    if write_ws_binary_and_flush(&mut ws_write, &raw).await.is_err() {
                                        return SessionStop::Closed {
                                            code: None,
                                            drain_range,
                                            reason: "profile SetActivity write failed".into(),
                                        };
                                    }
                                    in_flight_activities.insert(
                                        req_id,
                                        PendingActivity {
                                            profile: desired_profile.clone(),
                                            channel_id: last_accepted_active_channel_id,
                                            is_switch: false,
                                        },
                                    );
                                }
                            }
                        }

                        // 4. Delayed retry of rate-limited channel switch (`Ack(status=2)`)
                        if switch_retry_deadline.is_some_and(|d| now >= d) {
                            switch_retry_deadline = None;
                            if desired_active_channel_id != last_accepted_active_channel_id {
                                let req_id = self.next_req_id();
                                latest_switch_req_id = req_id;
                                let frame = ClientFrame::SetActivity {
                                    req_id,
                                    callsign: last_accepted_profile.callsign.clone(),
                                    edition: last_accepted_profile.edition,
                                    in_game: last_accepted_profile.in_game,
                                    allow_invites: last_accepted_profile.allow_invites,
                                    location: last_accepted_profile.location.clone(),
                                    active_channel_id: desired_active_channel_id,
                                };
                                if let Ok(raw) = frame.encode() {
                                    if write_ws_binary_and_flush(&mut ws_write, &raw).await.is_err() {
                                        return SessionStop::Closed {
                                            code: None,
                                            drain_range,
                                            reason: "switch retry write failed".into(),
                                        };
                                    }
                                    in_flight_activities.insert(
                                        req_id,
                                        PendingActivity {
                                            profile: last_accepted_profile.clone(),
                                            channel_id: desired_active_channel_id,
                                            is_switch: true,
                                        },
                                    );
                                }
                            }
                        }

                        // 5. Check active Ping probe deadline
                        if let Some((_, _, deadline)) = active_ping {
                            if now >= deadline {
                                return SessionStop::Closed {
                                    code: None,
                                    drain_range,
                                    reason: "Ping probe timeout (blackhole/sleep)".into(),
                                };
                            }
                        }

                        // 6. S3/S0ix sleep-jump detector every `sleep_tick_interval` (signed i128 ms!)
                        if last_sleep_check.elapsed() >= self.cfg.sleep_tick_interval {
                            last_sleep_check = now;
                            let inst_delta_ms = now.saturating_duration_since(last_sleep_tick_inst).as_millis() as i128;
                            let cur_sys = now_unix_ms_signed();
                            let sys_delta_ms = cur_sys - last_sleep_tick_sys;
                            last_sleep_tick_inst = now;
                            last_sleep_tick_sys = cur_sys;

                            let drift = (sys_delta_ms - inst_delta_ms).abs();
                            if (drift > 15_000 || inst_delta_ms > 20_000)
                                && active_ping.is_none()
                                && can_send_app_ping(last_app_ping_sent_at, self.cfg.min_ping_interval)
                            {
                                let probe_budget = self.adaptive_ping_probe_deadline(ewma_rtt_ms);
                                if send_ping_probe(
                                    &mut ws_write,
                                    &mut ping_nonce,
                                    &mut active_ping,
                                    &mut last_app_ping_sent_at,
                                    probe_budget,
                                )
                                .await
                                .is_err()
                                {
                                    return SessionStop::Closed {
                                        code: None,
                                        drain_range,
                                        reason: "sleep-jump Ping send failed".into(),
                                    };
                                }
                            }
                        }

                        // 7. Ack-blackhole probe (`max(4000ms, 4 * ewma_rtt)`), respecting >= 5.2s server Ping cooldown
                        let ack_threshold = self.adaptive_ack_probe_threshold(ewma_rtt_ms);
                        let oldest_unacked = in_flight_chat_sent
                            .values()
                            .copied()
                            .chain(in_flight_signals.values().map(|s| s.sent_at))
                            .min();
                        if let Some(oldest) = oldest_unacked {
                            if oldest.elapsed() >= ack_threshold
                                && active_ping.is_none()
                                && can_send_app_ping(last_app_ping_sent_at, self.cfg.min_ping_interval)
                            {
                                let probe_budget = self.adaptive_ping_probe_deadline(ewma_rtt_ms);
                                if send_ping_probe(
                                    &mut ws_write,
                                    &mut ping_nonce,
                                    &mut active_ping,
                                    &mut last_app_ping_sent_at,
                                    probe_budget,
                                )
                                .await
                                .is_err()
                                {
                                    return SessionStop::Closed {
                                        code: None,
                                        drain_range,
                                        reason: "Ack-blackhole Ping send failed".into(),
                                    };
                                }
                            }
                        }

                        // 8. Normal keepalive Ping (`35 +/- 5s` from `last_rx` + 10s timeout)
                        if last_rx.elapsed() >= heartbeat_interval
                            && active_ping.is_none()
                            && can_send_app_ping(last_app_ping_sent_at, self.cfg.min_ping_interval)
                            && send_ping_probe(
                                &mut ws_write,
                                &mut ping_nonce,
                                &mut active_ping,
                                &mut last_app_ping_sent_at,
                                KEEPALIVE_PONG_TIMEOUT,
                            )
                            .await
                            .is_err()
                        {
                            return SessionStop::Closed {
                                code: None,
                                drain_range,
                                reason: "keepalive Ping send failed".into(),
                            };
                        }
                    }
                }
            }
        }
    }

    fn adaptive_ping_probe_deadline(&self, ewma_rtt_ms: f64) -> Duration {
        let adaptive_ms = (3.0 * ewma_rtt_ms).round() as u64;
        self.cfg
            .ping_probe_min
            .max(Duration::from_millis(adaptive_ms))
    }

    fn adaptive_ack_probe_threshold(&self, ewma_rtt_ms: f64) -> Duration {
        let adaptive_ms = (4.0 * ewma_rtt_ms).round() as u64;
        self.cfg
            .ack_probe_min
            .max(Duration::from_millis(adaptive_ms))
    }

    async fn flush_pending_outbox<W: tokio::io::AsyncWrite + Unpin>(
        &mut self,
        ws_write: &mut fastwebsockets::WebSocketWrite<W>,
        in_flight_chat_sent: &mut HashMap<u64, Instant>,
    ) {
        let to_send: Vec<(u64, u16, String)> = self
            .sync
            .cache
            .outbox
            .iter()
            .filter(|e| e.acked_seq.is_none() && matches!(e.status, OutboxStatus::Pending))
            .map(|e| (e.client_msg_id, e.channel_id, e.body.clone()))
            .collect();

        let mut changed = false;
        for (client_msg_id, channel_id, body) in to_send {
            let frame = ClientFrame::SendMsg {
                channel_id,
                client_msg_id,
                body,
            };
            if let Ok(raw) = frame.encode() {
                if write_ws_binary_and_flush(ws_write, &raw).await.is_ok() {
                    if let Some(entry) = self
                        .sync
                        .cache
                        .outbox
                        .iter_mut()
                        .find(|e| e.client_msg_id == client_msg_id)
                    {
                        entry.status = OutboxStatus::Sending;
                        changed = true;
                    }
                    in_flight_chat_sent.insert(client_msg_id, Instant::now());
                } else {
                    break;
                }
            }
        }
        if changed {
            self.flush_cache_now();
            self.publish_snapshot(None);
        }
    }

    fn spawn_history_fetch(
        &self,
        ep: &ParsedServerUrl,
        channel_id: u16,
        mode: HistoryFetchMode,
        tx: mpsc::Sender<(u16, bool, Result<ChannelMessagesResponse, HttpClientError>)>,
    ) {
        let Some(tok) = self.session.as_ref().map(|s| s.token_b64.clone()) else {
            return;
        };
        let Some(tls_cfg) = self.tls_cfg.clone() else {
            return;
        };
        let ep = ep.clone();
        let dns = Arc::clone(&self.cfg.dns_resolver);
        let stale = Arc::clone(&self.stale_dns);
        let (query, is_fresh) = match mode {
            HistoryFetchMode::FreshTail => (HistoryQuery::FreshTail { limit: 50 }, true),
            HistoryFetchMode::After(after_seq) => (
                HistoryQuery::After {
                    after_seq,
                    limit: 50,
                },
                false,
            ),
        };
        tokio::spawn(async move {
            let res =
                http_get_messages(&ep, &tok, channel_id, query, dns.as_ref(), &stale, tls_cfg)
                    .await;
            let _ = tx.send((channel_id, is_fresh, res)).await;
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn accept_incoming_signal(
        &mut self,
        signal_id: u64,
        from_peer_id: u64,
        from_callsign: String,
        from_edition: u8,
        kind: u8,
        payload: Bytes,
        ts_ms: u64,
    ) -> bool {
        if self.profile.ignore_list.contains(&from_peer_id) {
            return false;
        }
        let now_ms = now_unix_ms();
        if let Some(&last_ms) = self.invite_sender_cooldowns.get(&from_peer_id) {
            if now_ms.saturating_sub(last_ms) < INVITE_SENDER_COOLDOWN_MS {
                return false;
            }
        }
        if self.pending_invites.len() >= MAX_PENDING_INVITES {
            return false;
        }
        self.invite_sender_cooldowns.insert(from_peer_id, now_ms);
        self.pending_invites.push(IncomingSignal {
            signal_id,
            from_peer_id,
            from_tag: format!("{:04X}", molo_net_proto::peer_discriminator(from_peer_id)),
            from_callsign,
            from_edition,
            kind,
            payload_utf8: String::from_utf8_lossy(&payload).into_owned(),
            ts_ms,
        });
        true
    }
}

enum EnsureTokenErr {
    CancelledOrOffline,
    Shutdown,
    ClockError,
    RetryAfter(Duration, String),
    Transient(String),
}

fn can_send_app_ping(last_sent: Option<Instant>, min_interval: Duration) -> bool {
    last_sent.is_none_or(|t| t.elapsed() >= min_interval)
}

async fn send_ping_probe<W: tokio::io::AsyncWrite + Unpin>(
    ws_write: &mut fastwebsockets::WebSocketWrite<W>,
    ping_nonce: &mut u32,
    active_ping: &mut Option<(u32, Instant, Instant)>,
    last_app_ping_sent_at: &mut Option<Instant>,
    budget: Duration,
) -> Result<(), fastwebsockets::WebSocketError> {
    let nonce = *ping_nonce;
    *ping_nonce = ping_nonce.wrapping_add(1).max(1);
    let raw = ClientFrame::Ping { nonce }
        .encode()
        .map_err(|_| fastwebsockets::WebSocketError::InvalidValue)?;
    write_ws_binary_and_flush(ws_write, &raw).await?;
    let now = Instant::now();
    *last_app_ping_sent_at = Some(now);
    *active_ping = Some((nonce, now, now + budget));
    Ok(())
}

fn parse_close_code(payload: &[u8]) -> Option<u16> {
    if payload.len() >= 2 {
        Some(u16::from_be_bytes([payload[0], payload[1]]))
    } else {
        None
    }
}

pub fn spawn_net_actor(cfg: NetActorConfig) -> NetHandle {
    NetActor::spawn(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::net::SocketAddr;
    use std::pin::Pin;
    use std::sync::atomic::AtomicUsize;

    use http_body_util::{BodyExt, Full};
    use hyper::body::Incoming;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper::{Request, Response, StatusCode};
    use hyper_util::rt::{TokioIo, TokioTimer};
    use molo_net_proto::frame::ChannelMeta;
    use molo_net_proto::rest::{
        ChallengeResponse, ChannelMessagesResponse, HistoryMessageDto, TokenMintResponse,
    };
    use molo_net_proto::token::{encode_mac_b64, KeyRing};
    use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    use crate::net::ActivitySnapshot;

    struct CountingDns {
        calls: Arc<AtomicUsize>,
    }
    impl DnsResolver for CountingDns {
        fn resolve<'a>(
            &'a self,
            _host: &'a str,
            _port: u16,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, String>> + Send + 'a>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(vec![]) })
        }
    }

    struct StaticActivity(ActivitySnapshot);
    impl ActivitySource for StaticActivity {
        fn poll_activity(&self) -> ActivitySnapshot {
            self.0.clone()
        }
    }

    fn make_test_tls_chain(expired: bool) -> (TlsAcceptor, CertificateDer<'static>) {
        // 2-tier PKI (Root CA + Leaf signed by Root CA): required for Windows CryptoAPI
        // `CERT_TRUST_IS_PARTIAL_CHAIN` fallback into `rustls-platform-verifier::new_with_extra_roots`.
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).expect("ca params");
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        ca_params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "MoLo Test Root CA");
        let ca_key = rcgen::KeyPair::generate().expect("ca key");
        let ca_cert = ca_params.self_signed(&ca_key).expect("ca cert");

        let mut leaf_params =
            rcgen::CertificateParams::new(vec!["127.0.0.1".to_string(), "localhost".to_string()])
                .expect("leaf params");
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        if expired {
            leaf_params.not_before = rcgen::date_time_ymd(2020, 1, 1);
            leaf_params.not_after = rcgen::date_time_ymd(2020, 1, 2);
        }
        let leaf_key = rcgen::KeyPair::generate().expect("leaf key");
        let leaf_cert = leaf_params
            .signed_by(&leaf_key, &ca_cert, &ca_key)
            .expect("sign leaf");

        let ca_der = CertificateDer::from(ca_cert.der().to_vec());
        let leaf_der = CertificateDer::from(leaf_cert.der().to_vec());
        let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let srv_cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(vec![leaf_der], key_der)
            .expect("single cert");
        (TlsAcceptor::from(Arc::new(srv_cfg)), ca_der)
    }

    fn make_test_tls() -> (TlsAcceptor, CertificateDer<'static>) {
        make_test_tls_chain(false)
    }

    #[tokio::test]
    async fn offline_mode_opens_zero_sockets_and_zero_dns() {
        let tmp = tempfile::tempdir().expect("tmp");
        let dns_calls = Arc::new(AtomicUsize::new(0));
        let profile = SocialProfileConfig {
            net_enabled: false,
            server_url: Some("wss://chat.mojave.invalid".into()),
            ..Default::default()
        };
        let handle = spawn_net_actor(NetActorConfig {
            data_dir: tmp.path().to_path_buf(),
            initial_profile: profile,
            activity_source: Arc::new(StaticActivity(ActivitySnapshot::default())),
            dns_resolver: Arc::new(CountingDns {
                calls: Arc::clone(&dns_calls),
            }),
            extra_roots: vec![],
            pow_cancel: Arc::new(AtomicBool::new(false)),
            enable_os_watch: false,
            sleep_tick_interval: Duration::from_secs(5),
            ack_probe_min: Duration::from_secs(4),
            ping_probe_min: Duration::from_millis(1500),
            min_ping_interval: Duration::from_millis(5200),
        });

        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(handle.snapshot().status, NetStatus::Offline);
        assert_eq!(dns_calls.load(Ordering::SeqCst), 0);

        // Sending while offline still stores in local outbox (0ms local-first!)
        let msg_id = handle
            .send_message(0, "Оффлайн проверка".into())
            .await
            .expect("local outbox");
        assert_ne!(msg_id, 0);
        assert_eq!(handle.snapshot().outbox.len(), 1);
        handle.flush_and_shutdown().await;
    }

    #[tokio::test]
    async fn end_to_end_switch_ack2_retry_muted_profile_and_ack_blackhole_dedup() {
        let (acceptor, root_cert) = make_test_tls();
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();

        let keyring = KeyRing::new(1, vec![(1, [0x42; 32])]).expect("keyring");
        let switch_attempts = Arc::new(AtomicUsize::new(0));
        let switch_callsign_seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_msg_ids = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
        let conn_counter = Arc::new(AtomicUsize::new(0));

        let srv_switch_attempts = Arc::clone(&switch_attempts);
        let srv_switch_callsign = Arc::clone(&switch_callsign_seen);
        let srv_seen_msg_ids = Arc::clone(&seen_msg_ids);
        let srv_conn_counter = Arc::clone(&conn_counter);

        let server_task = tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    break;
                };
                let acceptor = acceptor.clone();
                let kr = keyring.clone();
                let sw_att = Arc::clone(&srv_switch_attempts);
                let sw_cs = Arc::clone(&srv_switch_callsign);
                let msg_ids = Arc::clone(&srv_seen_msg_ids);
                let cc = Arc::clone(&srv_conn_counter);

                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let svc = service_fn(move |mut req: Request<Incoming>| {
                        let kr = kr.clone();
                        let sw_att = Arc::clone(&sw_att);
                        let sw_cs = Arc::clone(&sw_cs);
                        let msg_ids = Arc::clone(&msg_ids);
                        let cc = Arc::clone(&cc);
                        async move {
                            let path = req.uri().path().to_string();
                            if path == "/v1/challenge" {
                                let ch = kr
                                    .issue_challenge(123, now_unix_sec() as u32, 18)
                                    .expect("ch");
                                let dto = ChallengeResponse {
                                    challenge_id: ch.challenge_id,
                                    ts_sec: ch.ts_sec,
                                    difficulty: ch.difficulty,
                                    mac_b64: encode_mac_b64(&ch.mac),
                                };
                                return Ok::<_, hyper::Error>(
                                    Response::builder()
                                        .status(StatusCode::OK)
                                        .body(Full::new(Bytes::from(
                                            serde_json::to_vec(&dto).expect("j"),
                                        )))
                                        .expect("resp"),
                                );
                            }
                            if path == "/v1/token" {
                                let _ = req.into_body().collect().await;
                                let now = now_unix_sec() as u32;
                                let raw = kr.mint_token(777, now, 86_400).expect("mint");
                                let dto = TokenMintResponse {
                                    peer_id: 777,
                                    token_b64: encode_token_b64(&raw),
                                    exp: now + 86_400,
                                };
                                return Ok(Response::builder()
                                    .status(StatusCode::OK)
                                    .body(Full::new(Bytes::from(
                                        serde_json::to_vec(&dto).expect("j"),
                                    )))
                                    .expect("resp"));
                            }
                            if path.starts_with("/v1/channels/") && path.ends_with("/messages") {
                                let ch: u16 = path
                                    .trim_start_matches("/v1/channels/")
                                    .trim_end_matches("/messages")
                                    .parse()
                                    .unwrap_or(0);
                                let items = if ch == 1 {
                                    vec![HistoryMessageDto {
                                        seq: 1,
                                        ts_ms: now_unix_ms(),
                                        author_id: 500,
                                        edition: 1,
                                        callsign: "Ranger".into(),
                                        body: "History msg 1".into(),
                                    }]
                                } else {
                                    vec![]
                                };
                                let head = if ch == 1 { 1 } else { 0 };
                                let dto = ChannelMessagesResponse {
                                    server_epoch: 1001,
                                    head_seq: head,
                                    earliest_seq: if head > 0 { 1 } else { 0 },
                                    gap_dropped: false,
                                    items,
                                };
                                return Ok(Response::builder()
                                    .status(StatusCode::OK)
                                    .body(Full::new(Bytes::from(
                                        serde_json::to_vec(&dto).expect("j"),
                                    )))
                                    .expect("resp"));
                            }
                            if path == "/v1/ws" && fastwebsockets::upgrade::is_upgrade_request(&req)
                            {
                                let (resp, fut) =
                                    fastwebsockets::upgrade::upgrade(&mut req).expect("upg");
                                tokio::spawn(async move {
                                    let Ok(mut ws) = fut.await else { return };
                                    ws.set_auto_pong(false);
                                    ws.set_auto_close(false);
                                    let (mut r, mut w) = ws.split(tokio::io::split);
                                    let mut noop = |_: Frame<'_>| async {
                                        Ok::<(), fastwebsockets::WebSocketError>(())
                                    };
                                    let Ok(hello_f) = r.read_frame(&mut noop).await else {
                                        return;
                                    };
                                    let Ok(ClientFrame::Hello {
                                        channel_id: hello_ch,
                                        ..
                                    }) = ClientFrame::decode(hello_f.payload.as_ref())
                                    else {
                                        return;
                                    };
                                    let conn_no = cc.fetch_add(1, Ordering::SeqCst) + 1;
                                    let ch1_head = if conn_no >= 2 { 2 } else { 1 };
                                    let welcome_head = if hello_ch == 1 { ch1_head } else { 0 };

                                    let welcome = ServerFrame::Welcome {
                                        session_id: conn_no as u64,
                                        peer_id: 777,
                                        server_epoch: 1001,
                                        server_ts_ms: now_unix_ms(),
                                        head_seq: welcome_head,
                                        earliest_seq: if welcome_head > 0 { 1 } else { 0 },
                                        inline_count: 0,
                                        online_total: 5,
                                        in_game_total: 2,
                                        heartbeat_s: 35,
                                        refreshed_token: None,
                                        server_flags: 0,
                                        min_client_ver: 300,
                                        channel_meta: vec![
                                            ChannelMeta {
                                                channel_id: 0,
                                                head_seq: 0,
                                                slowmode_s: 0,
                                            },
                                            ChannelMeta {
                                                channel_id: 1,
                                                head_seq: ch1_head,
                                                slowmode_s: 0,
                                            },
                                            ChannelMeta {
                                                channel_id: 2,
                                                head_seq: 0,
                                                slowmode_s: 0,
                                            },
                                        ],
                                        motd: "Добро пожаловать в Мохаве".into(),
                                    };
                                    let _ = write_ws_binary_and_flush(
                                        &mut w,
                                        &welcome.encode().expect("enc"),
                                    )
                                    .await;

                                    let mut blackhole = false;
                                    while let Ok(f) = r.read_frame(&mut noop).await {
                                        if f.opcode != OpCode::Binary {
                                            break;
                                        }
                                        let Ok(cf) = ClientFrame::decode(f.payload.as_ref()) else {
                                            break;
                                        };
                                        if blackhole {
                                            // Drop ALL replies including Ping -> forces Ack-blackhole reconnect!
                                            continue;
                                        }
                                        match cf {
                                            ClientFrame::SetActivity {
                                                req_id,
                                                callsign,
                                                active_channel_id,
                                                ..
                                            } => {
                                                sw_cs.lock().expect("lock").push(callsign);
                                                let n = sw_att.fetch_add(1, Ordering::SeqCst) + 1;
                                                if n == 1 {
                                                    // First switch attempt gets Ack(2 = RateLimited)
                                                    let ack = ServerFrame::Ack {
                                                        ack_kind: AckKind::ActivityOrSwitch,
                                                        ref_id: req_id,
                                                        seq: 0,
                                                        ts_ms: now_unix_ms(),
                                                        status: AckStatus::RateLimited,
                                                    };
                                                    let _ = write_ws_binary_and_flush(
                                                        &mut w,
                                                        &ack.encode().expect("enc"),
                                                    )
                                                    .await;
                                                } else {
                                                    // Push out-of-order LiveMsg seq=2 BEFORE Ack(0) (tests buffering!)
                                                    let live2 = ServerFrame::LiveMsg {
                                                        channel_id: active_channel_id,
                                                        seq: 2,
                                                        ts_ms: now_unix_ms(),
                                                        author_id: 500,
                                                        edition: 1,
                                                        callsign: "Ranger".into(),
                                                        body: "Out-of-order live 2".into(),
                                                    };
                                                    let _ = write_ws_binary_and_flush(
                                                        &mut w,
                                                        &live2.encode().expect("enc"),
                                                    )
                                                    .await;
                                                    let ack = ServerFrame::Ack {
                                                        ack_kind: AckKind::ActivityOrSwitch,
                                                        ref_id: req_id,
                                                        seq: 1,
                                                        ts_ms: now_unix_ms(),
                                                        status: AckStatus::Ok,
                                                    };
                                                    let _ = write_ws_binary_and_flush(
                                                        &mut w,
                                                        &ack.encode().expect("enc"),
                                                    )
                                                    .await;
                                                }
                                            }
                                            ClientFrame::SendMsg {
                                                channel_id,
                                                client_msg_id,
                                                body,
                                            } => {
                                                msg_ids.lock().expect("lock").push(client_msg_id);
                                                if conn_no == 1 {
                                                    // Blackhole first connection on SendMsg!
                                                    blackhole = true;
                                                } else {
                                                    // Reconnected session acks & broadcasts LiveMsg (seq=3 on active channel 1)
                                                    let ack = ServerFrame::Ack {
                                                        ack_kind: AckKind::Chat,
                                                        ref_id: client_msg_id,
                                                        seq: 3,
                                                        ts_ms: now_unix_ms(),
                                                        status: AckStatus::Ok,
                                                    };
                                                    let _ = write_ws_binary_and_flush(
                                                        &mut w,
                                                        &ack.encode().expect("enc"),
                                                    )
                                                    .await;
                                                    let live = ServerFrame::LiveMsg {
                                                        channel_id,
                                                        seq: 3,
                                                        ts_ms: now_unix_ms(),
                                                        author_id: 777,
                                                        edition: 1,
                                                        callsign: "Курьер".into(),
                                                        body,
                                                    };
                                                    let _ = write_ws_binary_and_flush(
                                                        &mut w,
                                                        &live.encode().expect("enc"),
                                                    )
                                                    .await;
                                                }
                                            }
                                            ClientFrame::Ping { nonce } => {
                                                let pong = ServerFrame::Pong {
                                                    nonce,
                                                    online_total: 5,
                                                    in_game_total: 2,
                                                    server_flags: 0,
                                                    ch_heads: vec![(0, 0), (1, 2), (2, 0)],
                                                };
                                                let _ = write_ws_binary_and_flush(
                                                    &mut w,
                                                    &pong.encode().expect("enc"),
                                                )
                                                .await;
                                            }
                                            _ => {}
                                        }
                                    }
                                });
                                return Ok(resp.map(|_| Full::new(Bytes::new())));
                            }
                            Ok(Response::builder()
                                .status(StatusCode::NOT_FOUND)
                                .body(Full::new(Bytes::new()))
                                .expect("404"))
                        }
                    });
                    let _ = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .serve_connection(TokioIo::new(tls), svc)
                        .with_upgrades()
                        .await;
                });
            }
        });

        let tmp = tempfile::tempdir().expect("tmp");
        let profile = SocialProfileConfig {
            callsign: "Курьер".into(),
            net_enabled: true,
            server_url: Some(format!("wss://127.0.0.1:{port}")),
            share_game_activity: true,
            share_save_location: true,
            ..Default::default()
        };

        let handle = spawn_net_actor(NetActorConfig {
            data_dir: tmp.path().to_path_buf(),
            initial_profile: profile.clone(),
            activity_source: Arc::new(StaticActivity(ActivitySnapshot {
                in_game: true,
                edition: 1,
                location: Some("https://evil.example/blocked".into()), // MUST be stripped by privacy filter!
                player_name: None,
                level: None,
            })),
            dns_resolver: Arc::new(SystemDnsResolver::new()),
            extra_roots: vec![root_cert],
            pow_cancel: Arc::new(AtomicBool::new(false)),
            enable_os_watch: false,
            sleep_tick_interval: Duration::from_secs(5),
            ack_probe_min: Duration::from_millis(250),
            ping_probe_min: Duration::from_millis(200),
            min_ping_interval: Duration::from_millis(200),
        });

        // Wait until Connected
        let deadline = Instant::now() + Duration::from_secs(8);
        while handle.snapshot().status != NetStatus::Connected && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert_eq!(handle.snapshot().status, NetStatus::Connected);
        assert_eq!(
            handle.snapshot().current_location,
            None,
            "URL location must be sanitized out"
        );

        // Change desired callsign locally (within 1s debounce, not yet accepted!) and switch channel immediately!
        // Switch MUST send `last_accepted_profile` ("Курьер"), NOT the unaccepted new callsign!
        let mut updated = profile.clone();
        updated.callsign = "НовыйНик".into();
        handle.update_profile(updated).await;
        handle.switch_channel(1).await;

        // First switch gets Ack(2 = RateLimited), retries after 1s -> gets out-of-order seq=2 + Ack(0) -> HTTP seq=1 -> drains seq=2 with 0 holes!
        let sw_deadline = Instant::now() + Duration::from_secs(6);
        while handle.snapshot().messages[1].len() < 2 && Instant::now() < sw_deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let ch1_seqs: Vec<u64> = handle.snapshot().messages[1]
            .iter()
            .map(|m| m.seq)
            .collect();
        assert_eq!(
            ch1_seqs,
            vec![1, 2],
            "0 seq holes across Ack(2) retry + out-of-order live + HTTP catchup"
        );
        assert!(switch_attempts.load(Ordering::SeqCst) >= 2);
        assert_eq!(
            switch_callsign_seen.lock().expect("lock")[0],
            "Курьер",
            "switch SetActivity must carry last_accepted_profile"
        );

        // Now send a chat message on active channel 1 -> connection 1 blackholes -> adaptive Ack-blackhole probe triggers reconnect -> resends SAME client_msg_id!
        let sent_id = handle
            .send_message(1, "Проверка blackhole dedup".into())
            .await
            .expect("send msg");

        let bh_deadline = Instant::now() + Duration::from_secs(8);
        while handle.snapshot().messages[1].len() < 3 && Instant::now() < bh_deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let final_seqs: Vec<u64> = handle.snapshot().messages[1]
            .iter()
            .map(|m| m.seq)
            .collect();
        assert_eq!(final_seqs, vec![1, 2, 3]);
        assert_eq!(
            handle.snapshot().messages[1][2].body,
            "Проверка blackhole dedup"
        );
        assert!(
            conn_counter.load(Ordering::SeqCst) >= 2,
            "blackhole must force reconnect"
        );
        let ids = seen_msg_ids.lock().expect("lock").clone();
        assert!(
            ids.len() >= 2 && ids[0] == sent_id && ids[1] == sent_id,
            "reconnect MUST reuse exact same client_msg_id for dedup: {ids:?}"
        );

        handle.flush_and_shutdown().await;
        server_task.abort();
    }

    #[tokio::test]
    async fn tls_expired_cert_surfaces_clock_error_status() {
        let (acceptor, root_cert) = make_test_tls_chain(true);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server_task = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acc = acceptor.clone();
                tokio::spawn(async move {
                    let _ = acc.accept(tcp).await;
                });
            }
        });

        let tmp = tempfile::tempdir().expect("tmp");
        let profile = SocialProfileConfig {
            net_enabled: true,
            server_url: Some(format!("wss://127.0.0.1:{port}")),
            ..Default::default()
        };
        let handle = spawn_net_actor(NetActorConfig {
            data_dir: tmp.path().to_path_buf(),
            initial_profile: profile,
            activity_source: Arc::new(StaticActivity(ActivitySnapshot::default())),
            dns_resolver: Arc::new(SystemDnsResolver::new()),
            extra_roots: vec![root_cert],
            pow_cancel: Arc::new(AtomicBool::new(false)),
            enable_os_watch: false,
            sleep_tick_interval: Duration::from_secs(5),
            ack_probe_min: Duration::from_secs(4),
            ping_probe_min: Duration::from_millis(1500),
            min_ping_interval: Duration::from_millis(5200),
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        while handle.snapshot().status != NetStatus::ClockError && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        assert_eq!(handle.snapshot().status, NetStatus::ClockError);
        handle.flush_and_shutdown().await;
        server_task.abort();
    }

    #[test]
    fn ignore_list_filters_live_msg_without_stalling_seq_and_caps_signals() {
        let mut sync = ClientSyncState::new(NetCache::default());
        sync.cache.server_epoch = 1;
        sync.cache.needs_fresh_tail = [false; 3];
        let ignore = vec![666u64];

        let r1 = sync.on_live_msg(
            CachedMessage {
                channel_id: 0,
                seq: 1,
                ts_ms: 1000,
                author_id: 666,
                author_tag: format!("{:04X}", molo_net_proto::peer_discriminator(666)),
                edition: 1,
                callsign: "Troll".into(),
                body: "spam".into(),
                gap_before: false,
            },
            0,
            &ignore,
        );
        assert_eq!(sync.cache.last_applied_seq[0], 1);
        assert!(matches!(
            r1,
            LiveApplyOutcome::Applied { ref visible_messages, .. } if visible_messages.is_empty()
        ));
        assert!(sync.cache.channels[0].is_empty());

        let r2 = sync.on_live_msg(
            CachedMessage {
                channel_id: 0,
                seq: 2,
                ts_ms: 2000,
                author_id: 777,
                author_tag: format!("{:04X}", molo_net_proto::peer_discriminator(777)),
                edition: 1,
                callsign: "Friend".into(),
                body: "hello".into(),
                gap_before: false,
            },
            0,
            &ignore,
        );
        assert_eq!(sync.cache.last_applied_seq[0], 2);
        assert!(matches!(
            r2,
            LiveApplyOutcome::Applied { ref visible_messages, .. } if visible_messages.len() == 1
        ));
    }

    #[test]
    fn min_ping_interval_prevents_4429_burst_pings() {
        let now = Instant::now();
        assert!(can_send_app_ping(None, Duration::from_millis(5200)));
        assert!(
            !can_send_app_ping(Some(now), Duration::from_millis(5200)),
            "second app Ping within 5.2s must be suppressed to avoid server Close(4429)"
        );
        assert!(can_send_app_ping(
            now.checked_sub(Duration::from_millis(5300)),
            Duration::from_millis(5200)
        ));
    }
}
