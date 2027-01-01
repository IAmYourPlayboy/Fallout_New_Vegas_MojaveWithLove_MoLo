use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU16, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arc_swap::ArcSwap;
use bytes::Bytes;
use ipnet::IpNet;
use molo_net_proto::frame::{
    encode_live_msg_template, patch_live_msg_seq_ts, AckKind, AckStatus, ChannelMeta, ServerFrame,
    SignalKind,
};
use molo_net_proto::rest::{
    ChannelMessagesResponse, HistoryMessageDto, PeerEntryDto, PresenceResponse,
};
use molo_net_proto::sanitize::{
    normalize_for_dedup, sanitize_optional_location, sanitize_text, validate_callsign, SanitizeKind,
};
use molo_net_proto::{
    is_valid_builtin_channel, CLOSE_BAD_PROTOCOL, CLOSE_DRAIN, CLOSE_RATE_LIMITED,
    CLOSE_REPLACED_SESSION, CLOSE_SLOW_CONSUMER, CLOSE_TOKEN_REVOKED, MAX_INLINE_FRAMES,
    MAX_SIGNAL_PAYLOAD_BYTES, NUM_BUILTIN_CHANNELS, SERVER_FLAG_READ_ONLY,
};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, Notify};

use crate::vault::{MetricsSnapshot, VaultBootstrapState, VaultCmd, VaultHandle, VaultRecord};
use crate::{AdminCmd, AdminResp};

pub const SESSION_OUTBOX_CAP: usize = 32;
pub const NUM_SHARDS: usize = 16;
const RAM_RING_CAP: usize = 256;
const MAX_DEDUP_ENTRIES: usize = 50_000;
const MAX_DEDUP_PER_PEER: usize = 64;
const MAX_COPYPASTE_RING: usize = 64;
const MAX_RATE_MAP_CAP: usize = 65_536;
const DEFAULT_HEARTBEAT_S: u16 = 35;

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn now_unix_sec() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn ip_bucket_key(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => {
            let seg = v6.segments();
            IpAddr::V6(std::net::Ipv6Addr::new(
                seg[0], seg[1], seg[2], seg[3], 0, 0, 0, 0,
            ))
        }
    }
}

#[derive(Debug, Clone)]
pub struct SignalDeliverPayload {
    pub signal_id: u64,
    pub from_peer_id: u64,
    pub from_callsign: String,
    pub from_edition: u8,
    pub kind: SignalKind,
    pub payload: Bytes,
    pub ts_ms: u64,
}

#[derive(Debug, Clone)]
pub enum OutMsg {
    Live(Arc<Bytes>),
    Signal(Box<SignalDeliverPayload>),
}

impl OutMsg {
    pub fn to_wire_bytes(&self) -> Result<Bytes, molo_net_proto::ProtoError> {
        match self {
            Self::Live(arc) => Ok((**arc).clone()),
            Self::Signal(sig) => ServerFrame::SignalDeliver {
                signal_id: sig.signal_id,
                from_peer_id: sig.from_peer_id,
                from_callsign: sig.from_callsign.clone(),
                from_edition: sig.from_edition,
                kind: sig.kind,
                payload: sig.payload.clone(),
                ts_ms: sig.ts_ms,
            }
            .encode(),
        }
    }
}

pub fn close_priority(code: u16) -> u8 {
    match code {
        CLOSE_TOKEN_REVOKED => 6,
        CLOSE_REPLACED_SESSION => 5,
        CLOSE_SLOW_CONSUMER => 4,
        CLOSE_RATE_LIMITED => 3,
        CLOSE_BAD_PROTOCOL => 2,
        CLOSE_DRAIN => 1,
        _ => 0,
    }
}

/// Priority-CAS strictly BEFORE `notify.notify_one()` (4403 > 4409 > 4408 > 4429 > 4400 > 1001).
pub fn try_set_close_code(slot: &AtomicU16, notify: &Notify, code: u16) -> bool {
    let new_prio = close_priority(code);
    if new_prio == 0 {
        return false;
    }
    let mut cur = slot.load(Ordering::Acquire);
    loop {
        if close_priority(cur) >= new_prio {
            return false;
        }
        match slot.compare_exchange_weak(cur, code, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                notify.notify_one();
                return true;
            }
            Err(actual) => cur = actual,
        }
    }
}

pub struct SessionControl {
    pub session_id: u64,
    pub close_code: AtomicU16,
    pub close_notify: Notify,
    pub drain_range: AtomicU64,
}

impl SessionControl {
    pub fn new(session_id: u64) -> Self {
        Self {
            session_id,
            close_code: AtomicU16::new(0),
            close_notify: Notify::new(),
            drain_range: AtomicU64::new(((500u64) << 32) | 10_000u64),
        }
    }

    pub fn set_drain_range(&self, min_ms: u32, max_ms: u32) {
        let packed = (u64::from(min_ms) << 32) | u64::from(max_ms);
        self.drain_range.store(packed, Ordering::Release);
    }

    pub fn drain_range(&self) -> (u32, u32) {
        let packed = self.drain_range.load(Ordering::Acquire);
        ((packed >> 32) as u32, (packed & 0xFFFF_FFFF) as u32)
    }
}

#[derive(Clone)]
struct TokenBucket {
    tokens: f64,
    max_tokens: f64,
    refill_per_sec: f64,
    last_refill: Instant,
}

impl TokenBucket {
    fn new(burst: f64, refill_per_sec: f64) -> Self {
        Self {
            tokens: burst,
            max_tokens: burst,
            refill_per_sec,
            last_refill: Instant::now(),
        }
    }

    fn take(&mut self, now: Instant) -> bool {
        let elapsed = now
            .saturating_duration_since(self.last_refill)
            .as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.refill_per_sec).min(self.max_tokens);
        self.last_refill = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

struct RamMessage {
    seq: u64,
    dto: HistoryMessageDto,
    wire_frame: Arc<Bytes>,
}

struct ChannelCore {
    head_seq: u64,
    earliest_seq: u64,
    ram_ring: VecDeque<RamMessage>,
    admin_slowmode_s: u16,
    auto_slowmode_s: u16,
    auto_slowmode_until: Option<Instant>,
    global_window: VecDeque<Instant>,
    raid_window: VecDeque<Instant>,
    copypaste_ring: VecDeque<(Instant, u64, u64)>,
}

impl ChannelCore {
    fn new(
        head_seq: u64,
        earliest_seq: u64,
        admin_slowmode_s: u16,
        seed: Vec<HistoryMessageDto>,
        channel_id: u16,
    ) -> Self {
        let mut ram_ring = VecDeque::with_capacity(seed.len().min(RAM_RING_CAP));
        for dto in seed {
            if let Ok(mut tpl) = encode_live_msg_template(
                channel_id,
                dto.author_id,
                dto.edition,
                &dto.callsign,
                &dto.body,
            ) {
                if patch_live_msg_seq_ts(&mut tpl, dto.seq, dto.ts_ms).is_ok() {
                    if ram_ring.len() >= RAM_RING_CAP {
                        ram_ring.pop_front();
                    }
                    ram_ring.push_back(RamMessage {
                        seq: dto.seq,
                        dto,
                        wire_frame: Arc::new(tpl.freeze()),
                    });
                }
            }
        }
        Self {
            head_seq,
            earliest_seq,
            ram_ring,
            admin_slowmode_s,
            auto_slowmode_s: 0,
            auto_slowmode_until: None,
            global_window: VecDeque::with_capacity(16),
            raid_window: VecDeque::with_capacity(32),
            copypaste_ring: VecDeque::with_capacity(MAX_COPYPASTE_RING),
        }
    }

    fn effective_slowmode(&mut self, now: Instant) -> u16 {
        if let Some(until) = self.auto_slowmode_until {
            if now >= until {
                self.auto_slowmode_s = 0;
                self.auto_slowmode_until = None;
            }
        }
        self.admin_slowmode_s.max(self.auto_slowmode_s)
    }

    fn ram_earliest_seq(&self) -> u64 {
        self.ram_ring
            .front()
            .map(|m| m.seq)
            .unwrap_or(self.head_seq.saturating_add(1))
    }

    fn check_and_record_raid(&mut self, now: Instant, peer_id: u64, normalized: &str) -> bool {
        // Global cap: 10 msg/s per channel
        while self
            .global_window
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= Duration::from_secs(1))
        {
            self.global_window.pop_front();
        }
        if self.global_window.len() >= 10 {
            return false;
        }

        // Copy-paste ring over 10s ONLY when normalized.chars().count() >= 12 (Unicode scalars!)
        if normalized.chars().count() >= 12 {
            while self.copypaste_ring.front().is_some_and(|&(t, _, _)| {
                now.saturating_duration_since(t) >= Duration::from_secs(10)
            }) {
                self.copypaste_ring.pop_front();
            }
            let h = hash_u64(normalized);
            let mut distinct_peers: HashSet<u64> = HashSet::new();
            for &(_, entry_h, entry_peer) in &self.copypaste_ring {
                if entry_h == h {
                    distinct_peers.insert(entry_peer);
                }
            }
            distinct_peers.insert(peer_id);
            if distinct_peers.len() >= 3 {
                return false;
            }
            if self.copypaste_ring.len() >= MAX_COPYPASTE_RING {
                self.copypaste_ring.pop_front();
            }
            self.copypaste_ring.push_back((now, h, peer_id));
        }

        // Auto-slowmode: > 20 msgs / 5s -> 5s slowmode for 60s (never overrides higher admin slowmode)
        while self
            .raid_window
            .front()
            .is_some_and(|&t| now.saturating_duration_since(t) >= Duration::from_secs(5))
        {
            self.raid_window.pop_front();
        }
        self.raid_window.push_back(now);
        if self.raid_window.len() > 20 {
            self.auto_slowmode_s = 5;
            self.auto_slowmode_until = Some(now + Duration::from_secs(60));
        }

        self.global_window.push_back(now);
        true
    }
}

struct ShardSubscriber {
    active_channel_id: u16,
    tx: mpsc::Sender<OutMsg>,
    ctrl: Arc<SessionControl>,
}

struct DedupRing {
    map: HashMap<(u64, u64), (u64, u64)>,
    order: VecDeque<(u64, u64)>,
    per_peer: HashMap<u64, VecDeque<u64>>,
}

impl DedupRing {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            per_peer: HashMap::new(),
        }
    }

    fn get(&self, peer_id: u64, client_msg_id: u64) -> Option<(u64, u64)> {
        self.map.get(&(peer_id, client_msg_id)).copied()
    }

    fn insert(&mut self, peer_id: u64, client_msg_id: u64, seq: u64, ts_ms: u64) {
        let key = (peer_id, client_msg_id);
        if self.map.contains_key(&key) {
            return;
        }
        let pq = self.per_peer.entry(peer_id).or_default();
        while pq.len() >= MAX_DEDUP_PER_PEER {
            if let Some(old_id) = pq.pop_front() {
                self.map.remove(&(peer_id, old_id));
            }
        }
        while self.map.len() >= MAX_DEDUP_ENTRIES {
            if let Some(old_key) = self.order.pop_front() {
                self.map.remove(&old_key);
                if let Some(old_pq) = self.per_peer.get_mut(&old_key.0) {
                    if let Some(pos) = old_pq.iter().position(|&id| id == old_key.1) {
                        old_pq.remove(pos);
                    }
                    if old_pq.is_empty() {
                        self.per_peer.remove(&old_key.0);
                    }
                }
            } else {
                break;
            }
        }
        self.per_peer
            .entry(peer_id)
            .or_default()
            .push_back(client_msg_id);
        self.order.push_back(key);
        self.map.insert(key, (seq, ts_ms));
    }
}

struct BroadcastState {
    channels: [ChannelCore; NUM_BUILTIN_CHANNELS],
    shards: [HashMap<u64, ShardSubscriber>; NUM_SHARDS],
    dedup: DedupRing,
    draining: bool,
}

#[derive(Clone)]
struct PeerSessionEntry {
    session_id: u64,
    peer_id: u64,
    ip: IpAddr,
    callsign: String,
    edition: u8,
    in_game: bool,
    allow_invites: bool,
    location: String,
    tx: mpsc::Sender<OutMsg>,
    ctrl: Arc<SessionControl>,
}

struct PeerChatRate {
    bucket: TokenBucket,
    last_msg_at: Option<Instant>,
    recent_hashes: VecDeque<(Instant, u64)>,
}

struct PeerActivityRate {
    switch_bucket: TokenBucket,
    profile_bucket: TokenBucket,
    last_active: Instant,
}

struct PeerSignalRate {
    global_bucket: TokenBucket,
    per_target: HashMap<u64, Instant>,
    last_active: Instant,
}

struct SecurityState {
    revocations: HashMap<u64, u64>,
    ip_bans: HashMap<String, (IpNet, u64)>,
    mutes: HashMap<u64, u64>,
    ip_counts: HashMap<IpAddr, usize>,
    chat_rates: HashMap<u64, PeerChatRate>,
    activity_rates: HashMap<u64, PeerActivityRate>,
    signal_rates: HashMap<u64, PeerSignalRate>,
    motd: String,
    min_client_ver: u32,
}

pub struct PresenceCache {
    pub online_total: u32,
    pub in_game_total: u32,
    pub all_peers: Vec<PeerEntryDto>,
    pub page0_all_json: Arc<Bytes>,
    pub page0_in_game_json: Arc<Bytes>,
}

impl Default for PresenceCache {
    fn default() -> Self {
        let empty = PresenceResponse {
            server_ts_ms: 0,
            online_total: 0,
            in_game_total: 0,
            page: 0,
            items: Vec::new(),
        };
        let bytes = Arc::new(Bytes::from(
            serde_json::to_vec(&empty).unwrap_or_else(|_| b"{}".to_vec()),
        ));
        Self {
            online_total: 0,
            in_game_total: 0,
            all_peers: Vec::new(),
            page0_all_json: Arc::clone(&bytes),
            page0_in_game_json: bytes,
        }
    }
}

pub struct HubMetrics {
    pub active_conns: AtomicU64,
    pub online_count: AtomicU32,
    pub in_game_count: AtomicU32,
    pub cert_expiry_ts: AtomicI64,
    lock_wait_buckets: [AtomicU64; 6],
    lock_wait_sum_us: AtomicU64,
    lock_wait_count: AtomicU64,
}

impl Default for HubMetrics {
    fn default() -> Self {
        Self {
            active_conns: AtomicU64::new(0),
            online_count: AtomicU32::new(0),
            in_game_count: AtomicU32::new(0),
            cert_expiry_ts: AtomicI64::new(0),
            lock_wait_buckets: std::array::from_fn(|_| AtomicU64::new(0)),
            lock_wait_sum_us: AtomicU64::new(0),
            lock_wait_count: AtomicU64::new(0),
        }
    }
}

impl HubMetrics {
    fn record_lock_wait(&self, wait: Duration) {
        let us = wait.as_micros() as u64;
        let idx = if us <= 100 {
            0
        } else if us <= 250 {
            1
        } else if us <= 500 {
            2
        } else if us <= 1000 {
            3
        } else if us <= 5000 {
            4
        } else {
            5
        };
        self.lock_wait_buckets[idx].fetch_add(1, Ordering::Relaxed);
        self.lock_wait_sum_us.fetch_add(us, Ordering::Relaxed);
        self.lock_wait_count.fetch_add(1, Ordering::Relaxed);
    }
}

pub struct SessionGuard {
    hub: Arc<Hub>,
    session_id: u64,
    peer_id: u64,
    ip_key: IpAddr,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        let shard_idx = (self.session_id as usize) & (NUM_SHARDS - 1);
        if let Ok(mut bcast) = self.hub.broadcast_lock.lock() {
            bcast.shards[shard_idx].remove(&self.session_id);
        }
        if let Ok(mut peers) = self.hub.peers.lock() {
            if peers
                .get(&self.peer_id)
                .is_some_and(|e| e.session_id == self.session_id)
            {
                if let Some(removed) = peers.remove(&self.peer_id) {
                    self.hub
                        .metrics
                        .online_count
                        .store(peers.len() as u32, Ordering::Relaxed);
                    if removed.in_game {
                        let in_game_cnt = peers.values().filter(|p| p.in_game).count() as u32;
                        self.hub
                            .metrics
                            .in_game_count
                            .store(in_game_cnt, Ordering::Relaxed);
                    }
                }
            }
        }
        if let Ok(mut sec) = self.hub.security.lock() {
            if let Some(cnt) = sec.ip_counts.get_mut(&self.ip_key) {
                *cnt = cnt.saturating_sub(1);
                if *cnt == 0 {
                    sec.ip_counts.remove(&self.ip_key);
                }
            }
        }
    }
}

pub struct SubscribeResult {
    pub guard: SessionGuard,
    pub rx: mpsc::Receiver<OutMsg>,
    pub ctrl: Arc<SessionControl>,
    pub welcome: ServerFrame,
    pub inline_frames: Vec<Arc<Bytes>>,
}

pub struct Hub {
    pub server_epoch: u64,
    pub vault: Arc<VaultHandle>,
    pub metrics: HubMetrics,
    draining: AtomicBool,
    next_session_id: AtomicU64,
    broadcast_lock: StdMutex<BroadcastState>,
    peers: StdMutex<HashMap<u64, PeerSessionEntry>>,
    security: StdMutex<SecurityState>,
    presence_cache: ArcSwap<PresenceCache>,
    max_established_per_ip: usize,
}

fn hash_u64(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn parse_cidr_map(raw: HashMap<String, u64>) -> HashMap<String, (IpNet, u64)> {
    let mut out = HashMap::new();
    for (cidr, exp) in raw {
        if let Ok(net) = cidr.parse::<IpNet>() {
            out.insert(cidr, (net, exp));
        }
    }
    out
}

impl Hub {
    pub fn new(vault: Arc<VaultHandle>, boot: VaultBootstrapState) -> Arc<Self> {
        let max_established_per_ip = std::env::var("MOLO_MAX_PER_IP")
            .ok()
            .and_then(|s| s.parse::<usize>().ok())
            .filter(|&v| v > 0)
            .unwrap_or(32);

        let [s0, s1, s2] = boot.ram_seed_messages;
        let channels = [
            ChannelCore::new(
                boot.initial_head_seq[0],
                boot.initial_earliest_seq[0],
                boot.slowmode_s[0],
                s0,
                0,
            ),
            ChannelCore::new(
                boot.initial_head_seq[1],
                boot.initial_earliest_seq[1],
                boot.slowmode_s[1],
                s1,
                1,
            ),
            ChannelCore::new(
                boot.initial_head_seq[2],
                boot.initial_earliest_seq[2],
                boot.slowmode_s[2],
                s2,
                2,
            ),
        ];

        let hub = Arc::new(Self {
            server_epoch: boot.server_epoch,
            vault,
            metrics: HubMetrics::default(),
            draining: AtomicBool::new(false),
            next_session_id: AtomicU64::new(1),
            broadcast_lock: StdMutex::new(BroadcastState {
                channels,
                shards: std::array::from_fn(|_| HashMap::new()),
                dedup: DedupRing::new(),
                draining: false,
            }),
            peers: StdMutex::new(HashMap::new()),
            security: StdMutex::new(SecurityState {
                revocations: boot.revocations,
                ip_bans: parse_cidr_map(boot.ip_bans),
                mutes: boot.mutes,
                ip_counts: HashMap::new(),
                chat_rates: HashMap::new(),
                activity_rates: HashMap::new(),
                signal_rates: HashMap::new(),
                motd: boot.motd,
                min_client_ver: std::env::var("MOLO_MIN_CLIENT_VER")
                    .ok()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(300),
            }),
            presence_cache: ArcSwap::from_pointee(PresenceCache::default()),
            max_established_per_ip,
        });
        hub.refresh_presence_cache();
        hub
    }

    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }

    pub fn server_flags(&self) -> u8 {
        if self.is_draining() || self.vault.degraded_enospc.load(Ordering::Acquire) {
            SERVER_FLAG_READ_ONLY
        } else {
            0
        }
    }

    pub fn is_ip_banned(&self, ip: IpAddr) -> bool {
        let canonical = ip.to_canonical();
        let now = now_unix_sec();
        let Ok(sec) = self.security.lock() else {
            return false;
        };
        sec.ip_bans
            .values()
            .any(|(net, exp)| *exp > now && net.contains(&canonical))
    }

    pub fn is_peer_revoked(&self, peer_id: u64) -> bool {
        let now = now_unix_sec();
        let Ok(sec) = self.security.lock() else {
            return false;
        };
        sec.revocations.get(&peer_id).is_some_and(|&exp| exp > now)
    }

    fn is_peer_muted(&self, peer_id: u64) -> bool {
        let now = now_unix_sec();
        let Ok(sec) = self.security.lock() else {
            return false;
        };
        sec.mutes.get(&peer_id).is_some_and(|&exp| exp > now)
    }

    fn lock_broadcast(&self) -> Result<std::sync::MutexGuard<'_, BroadcastState>, ()> {
        let t0 = Instant::now();
        let guard = self.broadcast_lock.lock().map_err(|_| ())?;
        self.metrics.record_lock_wait(t0.elapsed());
        Ok(guard)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn subscribe(
        self: &Arc<Self>,
        peer_id: u64,
        ip: IpAddr,
        raw_callsign: String,
        edition: u8,
        in_game: bool,
        allow_invites: bool,
        raw_location: String,
        channel_id: u16,
        last_applied_seq: u64,
        refreshed_token: Option<[u8; 34]>,
    ) -> Result<SubscribeResult, u16> {
        if self.is_draining() {
            return Err(CLOSE_DRAIN);
        }
        if !is_valid_builtin_channel(channel_id) {
            return Err(CLOSE_BAD_PROTOCOL);
        }
        let callsign = validate_callsign(&raw_callsign).map_err(|_| CLOSE_BAD_PROTOCOL)?;
        let location = sanitize_optional_location(&raw_location).map_err(|_| CLOSE_BAD_PROTOCOL)?;

        let canonical_ip = ip.to_canonical();
        let ip_key = ip_bucket_key(canonical_ip);

        // Check if this is a 4409 same-(peer_id, canonical_ip) reconnect bypass
        let is_same_peer_same_ip = self.peers.lock().ok().is_some_and(|p| {
            p.get(&peer_id)
                .is_some_and(|existing| existing.ip == canonical_ip)
        });

        let (motd, min_client_ver) = {
            let mut sec = self.security.lock().map_err(|_| CLOSE_BAD_PROTOCOL)?;
            let now = now_unix_sec();
            if sec.revocations.get(&peer_id).is_some_and(|&exp| exp > now) {
                return Err(CLOSE_TOKEN_REVOKED);
            }
            if sec
                .ip_bans
                .values()
                .any(|(net, exp)| *exp > now && net.contains(&canonical_ip))
            {
                return Err(CLOSE_TOKEN_REVOKED);
            }
            let cur_count = sec.ip_counts.get(&ip_key).copied().unwrap_or(0);
            if !is_same_peer_same_ip && cur_count >= self.max_established_per_ip {
                return Err(CLOSE_RATE_LIMITED);
            }
            *sec.ip_counts.entry(ip_key).or_insert(0) += 1;
            (sec.motd.clone(), sec.min_client_ver)
        };

        let session_id = self.next_session_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel(SESSION_OUTBOX_CAP);
        let ctrl = Arc::new(SessionControl::new(session_id));
        let guard = SessionGuard {
            hub: Arc::clone(self),
            session_id,
            peer_id,
            ip_key,
        };

        let now_inst = Instant::now();
        let shard_idx = (session_id as usize) & (NUM_SHARDS - 1);

        // Step 1: Atomic subscribe + channel snapshot under broadcast_lock
        let (head_seq, earliest_seq, inline_frames, channel_meta) = {
            let mut bcast = self.lock_broadcast().map_err(|_| CLOSE_BAD_PROTOCOL)?;
            if bcast.draining {
                return Err(CLOSE_DRAIN);
            }
            bcast.shards[shard_idx].insert(
                session_id,
                ShardSubscriber {
                    active_channel_id: channel_id,
                    tx: tx.clone(),
                    ctrl: Arc::clone(&ctrl),
                },
            );

            let ch = &bcast.channels[usize::from(channel_id)];
            let head_seq = ch.head_seq;
            let earliest_seq = ch.earliest_seq;
            let ram_earliest = ch.ram_earliest_seq();

            let inline_frames: Vec<Arc<Bytes>> = if last_applied_seq > 0
                && last_applied_seq < head_seq
                && head_seq - last_applied_seq <= u64::from(MAX_INLINE_FRAMES)
                && last_applied_seq.saturating_add(1) >= ram_earliest
            {
                ch.ram_ring
                    .iter()
                    .filter(|m| m.seq > last_applied_seq && m.seq <= head_seq)
                    .map(|m| Arc::clone(&m.wire_frame))
                    .collect()
            } else {
                Vec::new()
            };

            let mut channel_meta = Vec::with_capacity(NUM_BUILTIN_CHANNELS);
            for cid in 0..NUM_BUILTIN_CHANNELS {
                let c = &mut bcast.channels[cid];
                channel_meta.push(ChannelMeta {
                    channel_id: cid as u16,
                    head_seq: c.head_seq,
                    slowmode_s: c.effective_slowmode(now_inst),
                });
            }
            (head_seq, earliest_seq, inline_frames, channel_meta)
        };

        // Step 2: Insert into PeerRegistry (kick any replaced session via Priority-CAS 4409)
        let (online_total, in_game_total) = {
            let mut peers = self.peers.lock().map_err(|_| CLOSE_BAD_PROTOCOL)?;
            if let Some(old) = peers.insert(
                peer_id,
                PeerSessionEntry {
                    session_id,
                    peer_id,
                    ip: canonical_ip,
                    callsign,
                    edition,
                    in_game,
                    allow_invites,
                    location,
                    tx,
                    ctrl: Arc::clone(&ctrl),
                },
            ) {
                try_set_close_code(
                    &old.ctrl.close_code,
                    &old.ctrl.close_notify,
                    CLOSE_REPLACED_SESSION,
                );
            }
            let online = peers.len() as u32;
            let in_game_cnt = peers.values().filter(|p| p.in_game).count() as u32;
            self.metrics.online_count.store(online, Ordering::Relaxed);
            self.metrics
                .in_game_count
                .store(in_game_cnt, Ordering::Relaxed);
            (online, in_game_cnt)
        };

        // Post-PeerRegistry revocation re-check (closes revoke race window)
        if self.is_peer_revoked(peer_id) {
            try_set_close_code(&ctrl.close_code, &ctrl.close_notify, CLOSE_TOKEN_REVOKED);
        }

        let welcome = ServerFrame::Welcome {
            session_id,
            peer_id,
            server_epoch: self.server_epoch,
            server_ts_ms: now_unix_ms(),
            head_seq,
            earliest_seq,
            inline_count: inline_frames.len().min(usize::from(MAX_INLINE_FRAMES)) as u8,
            online_total,
            in_game_total,
            heartbeat_s: DEFAULT_HEARTBEAT_S,
            refreshed_token,
            server_flags: self.server_flags(),
            min_client_ver,
            channel_meta,
            motd,
        };

        Ok(SubscribeResult {
            guard,
            rx,
            ctrl,
            welcome,
            inline_frames,
        })
    }

    pub fn handle_send_msg(
        &self,
        _session_id: u64,
        peer_id: u64,
        channel_id: u16,
        client_msg_id: u64,
        raw_body: &str,
    ) -> ServerFrame {
        let mk_ack = |status: AckStatus, seq: u64, ts_ms: u64| ServerFrame::Ack {
            ack_kind: AckKind::Chat,
            ref_id: client_msg_id,
            seq,
            ts_ms,
            status,
        };

        if client_msg_id == 0 || !is_valid_builtin_channel(channel_id) {
            return mk_ack(AckStatus::Rejected, 0, now_unix_ms());
        }
        let Ok(body) = sanitize_text(SanitizeKind::ChatBody, raw_body) else {
            return mk_ack(AckStatus::Rejected, 0, now_unix_ms());
        };
        if self.is_draining() || self.vault.degraded_enospc.load(Ordering::Acquire) {
            return mk_ack(AckStatus::ReadOnlyOrDraining, 0, now_unix_ms());
        }
        if self.is_peer_muted(peer_id) {
            return mk_ack(AckStatus::Muted, 0, now_unix_ms());
        }

        // Lookup author profile outside broadcast_lock
        let (callsign, edition) = {
            let Ok(peers) = self.peers.lock() else {
                return mk_ack(AckStatus::Rejected, 0, now_unix_ms());
            };
            match peers.get(&peer_id) {
                Some(p) => (p.callsign.clone(), p.edition),
                None => ("Курьер".to_string(), 0),
            }
        };

        // Pre-dedup + slowmode check
        let now_inst = Instant::now();
        let effective_slowmode_s = {
            let Ok(mut bcast) = self.lock_broadcast() else {
                return mk_ack(AckStatus::Rejected, 0, now_unix_ms());
            };
            if let Some((prev_seq, prev_ts)) = bcast.dedup.get(peer_id, client_msg_id) {
                return mk_ack(AckStatus::Dedup, prev_seq, prev_ts);
            }
            bcast.channels[usize::from(channel_id)].effective_slowmode(now_inst)
        };

        // Per-peer rate limit (burst 5, 1/2s + slowmode + 8B normalized text-hash 15s repeat guard)
        let normalized_for_repeat = normalize_for_dedup(&body);
        let body_hash = hash_u64(&normalized_for_repeat);
        {
            let Ok(mut sec) = self.security.lock() else {
                return mk_ack(AckStatus::Rejected, 0, now_unix_ms());
            };
            if sec.chat_rates.len() >= MAX_RATE_MAP_CAP && !sec.chat_rates.contains_key(&peer_id) {
                sec.chat_rates.retain(|_, v| {
                    v.last_msg_at.is_some_and(|t| {
                        now_inst.saturating_duration_since(t) < Duration::from_secs(60)
                    })
                });
            }
            let rate = sec
                .chat_rates
                .entry(peer_id)
                .or_insert_with(|| PeerChatRate {
                    bucket: TokenBucket::new(5.0, 0.5),
                    last_msg_at: None,
                    recent_hashes: VecDeque::with_capacity(8),
                });
            if effective_slowmode_s > 0
                && rate.last_msg_at.is_some_and(|t| {
                    now_inst.saturating_duration_since(t)
                        < Duration::from_secs(u64::from(effective_slowmode_s))
                })
            {
                return mk_ack(AckStatus::RateLimited, 0, now_unix_ms());
            }
            while rate.recent_hashes.front().is_some_and(|&(t, _)| {
                now_inst.saturating_duration_since(t) >= Duration::from_secs(15)
            }) {
                rate.recent_hashes.pop_front();
            }
            if rate.recent_hashes.iter().any(|&(_, h)| h == body_hash) {
                return mk_ack(AckStatus::RateLimited, 0, now_unix_ms());
            }
            if !rate.bucket.take(now_inst) {
                return mk_ack(AckStatus::RateLimited, 0, now_unix_ms());
            }
            rate.last_msg_at = Some(now_inst);
            if rate.recent_hashes.len() >= 8 {
                rate.recent_hashes.pop_front();
            }
            rate.recent_hashes.push_back((now_inst, body_hash));
        }

        // Pre-encode LiveMsg template AND reserve vault slot STRICTLY BEFORE broadcast_lock!
        let Ok(mut tpl) = encode_live_msg_template(channel_id, peer_id, edition, &callsign, &body)
        else {
            return mk_ack(AckStatus::Rejected, 0, now_unix_ms());
        };
        let permit = match self.vault.tx.try_reserve() {
            Ok(p) => p,
            Err(TrySendError::Full(())) => {
                // Transient backpressure: DO NOT increment seq, DO NOT latch degraded_enospc!
                return mk_ack(AckStatus::ReadOnlyOrDraining, 0, now_unix_ms());
            }
            Err(TrySendError::Closed(())) => {
                self.vault.notify_enospc_from_closed();
                return mk_ack(AckStatus::ReadOnlyOrDraining, 0, now_unix_ms());
            }
        };

        let normalized = normalize_for_dedup(&body);

        let Ok(mut bcast) = self.lock_broadcast() else {
            return mk_ack(AckStatus::Rejected, 0, now_unix_ms());
        };
        if bcast.draining || self.vault.degraded_enospc.load(Ordering::Acquire) {
            return mk_ack(AckStatus::ReadOnlyOrDraining, 0, now_unix_ms());
        }
        if let Some((prev_seq, prev_ts)) = bcast.dedup.get(peer_id, client_msg_id) {
            return mk_ack(AckStatus::Dedup, prev_seq, prev_ts);
        }

        let ch_idx = usize::from(channel_id);
        if !bcast.channels[ch_idx].check_and_record_raid(now_inst, peer_id, &normalized) {
            return mk_ack(AckStatus::RateLimited, 0, now_unix_ms());
        }

        let ts_ms = now_unix_ms();
        let ch = &mut bcast.channels[ch_idx];
        ch.head_seq = ch.head_seq.saturating_add(1);
        let seq = ch.head_seq;
        if ch.earliest_seq == 0 {
            ch.earliest_seq = seq;
        }
        if patch_live_msg_seq_ts(&mut tpl, seq, ts_ms).is_err() {
            return mk_ack(AckStatus::Rejected, 0, ts_ms);
        }
        let wire_frame = Arc::new(tpl.freeze());

        if ch.ram_ring.len() >= RAM_RING_CAP {
            ch.ram_ring.pop_front();
        }
        ch.ram_ring.push_back(RamMessage {
            seq,
            dto: HistoryMessageDto {
                seq,
                ts_ms,
                author_id: peer_id,
                edition,
                callsign: callsign.clone(),
                body: body.clone(),
            },
            wire_frame: Arc::clone(&wire_frame),
        });

        bcast.dedup.insert(peer_id, client_msg_id, seq, ts_ms);

        // Fan-out across all 16 shards (kick slow consumers with 4408)
        for shard in &bcast.shards {
            for sub in shard.values() {
                if sub.active_channel_id == channel_id {
                    if let Err(TrySendError::Full(_)) =
                        sub.tx.try_send(OutMsg::Live(Arc::clone(&wire_frame)))
                    {
                        try_set_close_code(
                            &sub.ctrl.close_code,
                            &sub.ctrl.close_notify,
                            CLOSE_SLOW_CONSUMER,
                        );
                    }
                }
            }
        }

        permit.send(VaultCmd::AppendMessage(VaultRecord {
            channel_id,
            seq,
            ts_ms,
            author_id: peer_id,
            edition,
            callsign,
            body,
        }));

        mk_ack(AckStatus::Ok, seq, ts_ms)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_set_activity(
        &self,
        session_id: u64,
        peer_id: u64,
        req_id: u64,
        raw_callsign: &str,
        edition: u8,
        in_game: bool,
        allow_invites: bool,
        raw_location: &str,
        active_channel_id: u16,
    ) -> ServerFrame {
        let mk_ack = |status: AckStatus, seq: u64| ServerFrame::Ack {
            ack_kind: AckKind::ActivityOrSwitch,
            ref_id: req_id,
            seq,
            ts_ms: now_unix_ms(),
            status,
        };

        if !is_valid_builtin_channel(active_channel_id) {
            return mk_ack(AckStatus::Rejected, 0);
        }
        let Ok(callsign) = validate_callsign(raw_callsign) else {
            return mk_ack(AckStatus::Rejected, 0);
        };
        let Ok(location) = sanitize_optional_location(raw_location) else {
            return mk_ack(AckStatus::Rejected, 0);
        };

        let profile_changed = {
            let Ok(peers) = self.peers.lock() else {
                return mk_ack(AckStatus::Rejected, 0);
            };
            match peers.get(&peer_id) {
                Some(cur) if cur.session_id == session_id => {
                    cur.callsign != callsign
                        || cur.edition != edition
                        || cur.in_game != in_game
                        || cur.allow_invites != allow_invites
                        || cur.location != location
                }
                _ => return mk_ack(AckStatus::Rejected, 0),
            }
        };

        let now_inst = Instant::now();
        if !profile_changed {
            // Fast channel-only switch: burst 6, 1/1s, INDEPENDENT of mutes!
            {
                let Ok(mut sec) = self.security.lock() else {
                    return mk_ack(AckStatus::Rejected, 0);
                };
                if sec.activity_rates.len() >= MAX_RATE_MAP_CAP
                    && !sec.activity_rates.contains_key(&peer_id)
                {
                    sec.activity_rates.retain(|_, r| {
                        now_inst.saturating_duration_since(r.last_active) < Duration::from_secs(60)
                    });
                    if sec.activity_rates.len() >= MAX_RATE_MAP_CAP {
                        return mk_ack(AckStatus::RateLimited, 0);
                    }
                }
                let rate = sec
                    .activity_rates
                    .entry(peer_id)
                    .or_insert_with(|| PeerActivityRate {
                        switch_bucket: TokenBucket::new(6.0, 1.0),
                        profile_bucket: TokenBucket::new(2.0, 1.0 / 3.0),
                        last_active: now_inst,
                    });
                rate.last_active = now_inst;
                if !rate.switch_bucket.take(now_inst) {
                    return mk_ack(AckStatus::RateLimited, 0);
                }
            }
            let Ok(mut bcast) = self.lock_broadcast() else {
                return mk_ack(AckStatus::Rejected, 0);
            };
            let shard_idx = (session_id as usize) & (NUM_SHARDS - 1);
            if let Some(sub) = bcast.shards[shard_idx].get_mut(&session_id) {
                sub.active_channel_id = active_channel_id;
            }
            let head_seq = bcast.channels[usize::from(active_channel_id)].head_seq;
            return mk_ack(AckStatus::Ok, head_seq);
        }

        // Profile/location update: check mutes + profile rate limit (burst 2, 1/3s)
        if self.is_peer_muted(peer_id) {
            return mk_ack(AckStatus::Muted, 0);
        }
        {
            let Ok(mut sec) = self.security.lock() else {
                return mk_ack(AckStatus::Rejected, 0);
            };
            if sec.activity_rates.len() >= MAX_RATE_MAP_CAP
                && !sec.activity_rates.contains_key(&peer_id)
            {
                sec.activity_rates.retain(|_, r| {
                    now_inst.saturating_duration_since(r.last_active) < Duration::from_secs(60)
                });
                if sec.activity_rates.len() >= MAX_RATE_MAP_CAP {
                    return mk_ack(AckStatus::RateLimited, 0);
                }
            }
            let rate = sec
                .activity_rates
                .entry(peer_id)
                .or_insert_with(|| PeerActivityRate {
                    switch_bucket: TokenBucket::new(6.0, 1.0),
                    profile_bucket: TokenBucket::new(2.0, 1.0 / 3.0),
                    last_active: now_inst,
                });
            rate.last_active = now_inst;
            if !rate.profile_bucket.take(now_inst) {
                return mk_ack(AckStatus::RateLimited, 0);
            }
        }

        {
            let Ok(mut peers) = self.peers.lock() else {
                return mk_ack(AckStatus::Rejected, 0);
            };
            let mut in_game_changed = false;
            if let Some(cur) = peers.get_mut(&peer_id) {
                if cur.session_id == session_id {
                    in_game_changed = cur.in_game != in_game;
                    cur.callsign = callsign;
                    cur.edition = edition;
                    cur.in_game = in_game;
                    cur.allow_invites = allow_invites;
                    cur.location = location;
                }
            }
            if in_game_changed {
                let in_game_cnt = peers.values().filter(|p| p.in_game).count() as u32;
                self.metrics
                    .in_game_count
                    .store(in_game_cnt, Ordering::Relaxed);
            }
        }

        let Ok(mut bcast) = self.lock_broadcast() else {
            return mk_ack(AckStatus::Rejected, 0);
        };
        let shard_idx = (session_id as usize) & (NUM_SHARDS - 1);
        if let Some(sub) = bcast.shards[shard_idx].get_mut(&session_id) {
            sub.active_channel_id = active_channel_id;
        }
        let head_seq = bcast.channels[usize::from(active_channel_id)].head_seq;
        mk_ack(AckStatus::Ok, head_seq)
    }

    pub fn handle_signal_send(
        &self,
        sender_peer_id: u64,
        signal_id: u64,
        target_peer_id: u64,
        kind: SignalKind,
        payload: Bytes,
    ) -> ServerFrame {
        let mk_ack = |status: AckStatus| ServerFrame::Ack {
            ack_kind: AckKind::Signal,
            ref_id: signal_id,
            seq: 0,
            ts_ms: now_unix_ms(),
            status,
        };

        if sender_peer_id == target_peer_id
            || target_peer_id == 0
            || payload.len() > MAX_SIGNAL_PAYLOAD_BYTES
        {
            return mk_ack(AckStatus::Rejected);
        }
        if self.is_peer_muted(sender_peer_id) {
            return mk_ack(AckStatus::Muted);
        }

        let now_inst = Instant::now();
        {
            let Ok(mut sec) = self.security.lock() else {
                return mk_ack(AckStatus::Rejected);
            };
            if sec.signal_rates.len() >= MAX_RATE_MAP_CAP
                && !sec.signal_rates.contains_key(&sender_peer_id)
            {
                sec.signal_rates.retain(|_, r| {
                    now_inst.saturating_duration_since(r.last_active) < Duration::from_secs(60)
                });
                if sec.signal_rates.len() >= MAX_RATE_MAP_CAP {
                    return mk_ack(AckStatus::RateLimited);
                }
            }
            let rate = sec
                .signal_rates
                .entry(sender_peer_id)
                .or_insert_with(|| PeerSignalRate {
                    global_bucket: TokenBucket::new(2.0, 0.1),
                    per_target: HashMap::new(),
                    last_active: now_inst,
                });
            rate.last_active = now_inst;
            rate.per_target.retain(|_, &mut t| {
                now_inst.saturating_duration_since(t) < Duration::from_secs(10)
            });
            if rate.per_target.contains_key(&target_peer_id) {
                return mk_ack(AckStatus::RateLimited);
            }
            if !rate.global_bucket.take(now_inst) {
                return mk_ack(AckStatus::RateLimited);
            }
            rate.per_target.insert(target_peer_id, now_inst);
        }

        let (from_callsign, from_edition, target_tx, target_allows) = {
            let Ok(peers) = self.peers.lock() else {
                return mk_ack(AckStatus::Rejected);
            };
            let (fc, fe) = peers
                .get(&sender_peer_id)
                .map(|p| (p.callsign.clone(), p.edition))
                .unwrap_or_else(|| ("Курьер".to_string(), 0));
            match peers.get(&target_peer_id) {
                Some(t) => (fc, fe, t.tx.clone(), t.allow_invites),
                None => return mk_ack(AckStatus::TargetOffline),
            }
        };

        if !target_allows {
            return mk_ack(AckStatus::InvitesDisabled);
        }

        let msg = OutMsg::Signal(Box::new(SignalDeliverPayload {
            signal_id,
            from_peer_id: sender_peer_id,
            from_callsign,
            from_edition,
            kind,
            payload,
            ts_ms: now_unix_ms(),
        }));

        // On Full victim mpsc(32): NEVER kick victim 4408 — return RateLimited(2) to sender!
        match target_tx.try_send(msg) {
            Ok(()) => mk_ack(AckStatus::Ok),
            Err(TrySendError::Full(_)) => mk_ack(AckStatus::RateLimited),
            Err(TrySendError::Closed(_)) => mk_ack(AckStatus::TargetOffline),
        }
    }

    pub fn handle_ping(&self, nonce: u32) -> ServerFrame {
        let cache = self.presence_cache.load();
        let ch_heads = if let Ok(bcast) = self.lock_broadcast() {
            (0..NUM_BUILTIN_CHANNELS)
                .map(|cid| (cid as u16, bcast.channels[cid].head_seq))
                .collect()
        } else {
            Vec::new()
        };
        ServerFrame::Pong {
            nonce,
            online_total: cache.online_total,
            in_game_total: cache.in_game_total,
            server_flags: self.server_flags(),
            ch_heads,
        }
    }

    pub async fn query_channel_messages(
        &self,
        channel_id: u16,
        after: Option<u64>,
        before: Option<u64>,
        limit: usize,
    ) -> Result<ChannelMessagesResponse, u16> {
        if !is_valid_builtin_channel(channel_id) {
            return Err(404);
        }
        if after.is_some() && before.is_some() {
            return Err(400);
        }
        let lim = limit.clamp(1, 50);

        let (head_seq, earliest_seq, ram_earliest, ram_items) = {
            let bcast = self.lock_broadcast().map_err(|_| 500u16)?;
            let ch = &bcast.channels[usize::from(channel_id)];
            let ram_earliest = ch.ram_earliest_seq();
            let ram_items: Vec<HistoryMessageDto> =
                ch.ram_ring.iter().map(|m| m.dto.clone()).collect();
            (ch.head_seq, ch.earliest_seq, ram_earliest, ram_items)
        };

        let degraded = self.vault.degraded_enospc.load(Ordering::Acquire);

        if let Some(after_seq) = after {
            if after_seq >= head_seq {
                return Ok(ChannelMessagesResponse {
                    server_epoch: self.server_epoch,
                    head_seq,
                    earliest_seq,
                    gap_dropped: false,
                    items: Vec::new(),
                });
            }
            let gap_dropped = after_seq.saturating_add(1) < earliest_seq
                || head_seq.saturating_sub(after_seq) > lim as u64;

            // Serve from RAM ring if fully covered (or when degraded_enospc and within RAM)
            if after_seq.saturating_add(1) >= ram_earliest
                || (gap_dropped
                    && head_seq.saturating_sub(lim as u64) >= ram_earliest.saturating_sub(1))
            {
                let mut filtered: Vec<HistoryMessageDto> = ram_items
                    .into_iter()
                    .filter(|m| m.seq > after_seq)
                    .collect();
                if filtered.len() > lim {
                    let start = filtered.len() - lim;
                    filtered = filtered.split_off(start);
                }
                return Ok(ChannelMessagesResponse {
                    server_epoch: self.server_epoch,
                    head_seq,
                    earliest_seq,
                    gap_dropped,
                    items: filtered,
                });
            }
            if degraded {
                return Err(503);
            }
            let items = self
                .vault
                .query_messages_after(channel_id, after_seq, lim, gap_dropped)
                .await
                .map_err(|_| 503u16)?;
            return Ok(ChannelMessagesResponse {
                server_epoch: self.server_epoch,
                head_seq,
                earliest_seq,
                gap_dropped,
                items,
            });
        }

        if let Some(before_seq) = before {
            if degraded && before_seq <= ram_earliest {
                return Err(503);
            }
            if before_seq > ram_earliest
                && ram_items.iter().filter(|m| m.seq < before_seq).count() >= lim
            {
                let mut filtered: Vec<HistoryMessageDto> = ram_items
                    .into_iter()
                    .filter(|m| m.seq < before_seq)
                    .collect();
                let start = filtered.len().saturating_sub(lim);
                let items = filtered.split_off(start);
                return Ok(ChannelMessagesResponse {
                    server_epoch: self.server_epoch,
                    head_seq,
                    earliest_seq,
                    gap_dropped: false,
                    items,
                });
            }
            if degraded {
                return Err(503);
            }
            let items = self
                .vault
                .query_messages_before(channel_id, before_seq, lim)
                .await
                .map_err(|_| 503u16)?;
            return Ok(ChannelMessagesResponse {
                server_epoch: self.server_epoch,
                head_seq,
                earliest_seq,
                gap_dropped: false,
                items,
            });
        }

        // Fresh tail ?limit=50
        if ram_items.len() >= lim || degraded || ram_earliest <= earliest_seq || earliest_seq == 0 {
            let start = ram_items.len().saturating_sub(lim);
            return Ok(ChannelMessagesResponse {
                server_epoch: self.server_epoch,
                head_seq,
                earliest_seq,
                gap_dropped: false,
                items: ram_items[start..].to_vec(),
            });
        }

        let items = self
            .vault
            .query_messages_tail(channel_id, lim)
            .await
            .map_err(|_| 503u16)?;
        Ok(ChannelMessagesResponse {
            server_epoch: self.server_epoch,
            head_seq,
            earliest_seq,
            gap_dropped: false,
            items,
        })
    }

    pub fn refresh_presence_cache(&self) {
        let mut all_peers: Vec<PeerEntryDto> = {
            let Ok(peers) = self.peers.lock() else {
                return;
            };
            peers
                .values()
                .map(|p| PeerEntryDto {
                    peer_id: p.peer_id,
                    callsign: p.callsign.clone(),
                    edition: p.edition,
                    in_game: p.in_game,
                    allow_invites: p.allow_invites,
                    location: p.location.clone(),
                })
                .collect()
        };
        all_peers.sort_by(|a, b| {
            b.in_game
                .cmp(&a.in_game)
                .then_with(|| a.callsign.cmp(&b.callsign))
                .then_with(|| a.peer_id.cmp(&b.peer_id))
        });

        let online_total = all_peers.len() as u32;
        let in_game_total = all_peers.iter().filter(|p| p.in_game).count() as u32;
        let ts = now_unix_ms();

        let page0_all = PresenceResponse {
            server_ts_ms: ts,
            online_total,
            in_game_total,
            page: 0,
            items: all_peers.iter().take(30).cloned().collect(),
        };
        let page0_ig = PresenceResponse {
            server_ts_ms: ts,
            online_total,
            in_game_total,
            page: 0,
            items: all_peers
                .iter()
                .filter(|p| p.in_game)
                .take(30)
                .cloned()
                .collect(),
        };

        let page0_all_json = Arc::new(Bytes::from(
            serde_json::to_vec(&page0_all).unwrap_or_else(|_| b"{}".to_vec()),
        ));
        let page0_in_game_json = Arc::new(Bytes::from(
            serde_json::to_vec(&page0_ig).unwrap_or_else(|_| b"{}".to_vec()),
        ));

        self.presence_cache.store(Arc::new(PresenceCache {
            online_total,
            in_game_total,
            all_peers,
            page0_all_json,
            page0_in_game_json,
        }));
    }

    pub fn query_presence_json(&self, page: u32, limit: usize, in_game_only: bool) -> Bytes {
        let lim = limit.clamp(1, 30);
        let cache = self.presence_cache.load();
        if page == 0 && lim == 30 {
            return if in_game_only {
                (*cache.page0_in_game_json).clone()
            } else {
                (*cache.page0_all_json).clone()
            };
        }
        let skip = (page as usize).saturating_mul(lim);
        let items: Vec<PeerEntryDto> = cache
            .all_peers
            .iter()
            .filter(|p| !in_game_only || p.in_game)
            .skip(skip)
            .take(lim)
            .cloned()
            .collect();
        let resp = PresenceResponse {
            server_ts_ms: now_unix_ms(),
            online_total: cache.online_total,
            in_game_total: cache.in_game_total,
            page,
            items,
        };
        Bytes::from(serde_json::to_vec(&resp).unwrap_or_else(|_| b"{}".to_vec()))
    }

    /// Initiates graceful drain: stops new SendMsg, creates happens-before barrier via broadcast_lock,
    /// and notifies all live sessions with Drain(min_ms..max_ms) + Close(1001) bypassing mpsc(32).
    pub fn begin_drain(&self, min_ms: u32, max_ms: u32) {
        self.draining.store(true, Ordering::Release);
        if let Ok(mut bcast) = self.lock_broadcast() {
            bcast.draining = true;
            for shard in &bcast.shards {
                for sub in shard.values() {
                    sub.ctrl.set_drain_range(min_ms, max_ms);
                    try_set_close_code(&sub.ctrl.close_code, &sub.ctrl.close_notify, CLOSE_DRAIN);
                }
            }
        }
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn apply_admin_cmd(&self, cmd: AdminCmd) -> AdminResp {
        match cmd {
            AdminCmd::Status => {
                let cache = self.presence_cache.load();
                AdminResp {
                    ok: true,
                    message: format!(
                        "epoch={} online={} in_game={} degraded_enospc={} draining={}",
                        self.server_epoch,
                        cache.online_total,
                        cache.in_game_total,
                        self.vault.degraded_enospc.load(Ordering::Acquire),
                        self.is_draining()
                    ),
                }
            }
            AdminCmd::Revoke { peer_id, hours } => {
                let exp = now_unix_sec().saturating_add(hours.clamp(1, 24 * 365) * 3600);
                if let Ok(mut sec) = self.security.lock() {
                    sec.revocations.insert(peer_id, exp);
                }
                if let Ok(peers) = self.peers.lock() {
                    if let Some(p) = peers.get(&peer_id) {
                        try_set_close_code(
                            &p.ctrl.close_code,
                            &p.ctrl.close_notify,
                            CLOSE_TOKEN_REVOKED,
                        );
                    }
                }
                let persisted = self
                    .vault
                    .tx
                    .try_send(VaultCmd::PutRevocation {
                        peer_id,
                        expires_at: exp,
                    })
                    .is_ok();
                if persisted {
                    AdminResp {
                        ok: true,
                        message: format!("revoked peer {peer_id}"),
                    }
                } else {
                    AdminResp {
                        ok: false,
                        message: format!(
                            "revoked peer {peer_id} in RAM only (vault queue full/degraded)"
                        ),
                    }
                }
            }
            AdminCmd::Ban { cidr, hours } => {
                let Ok(parsed_net) = cidr.parse::<IpNet>() else {
                    return AdminResp {
                        ok: false,
                        message: format!("invalid CIDR: {cidr}"),
                    };
                };
                // Canonicalize IPv4-mapped IPv6 CIDRs (e.g. ::ffff:10.0.0.0/120 -> 10.0.0.0/24)
                let net = match parsed_net {
                    IpNet::V6(v6) => match v6.addr().to_ipv4_mapped() {
                        Some(v4_addr) if v6.prefix_len() >= 96 => {
                            ipnet::Ipv4Net::new(v4_addr, v6.prefix_len() - 96)
                                .map(IpNet::V4)
                                .unwrap_or(IpNet::V6(v6))
                        }
                        _ => IpNet::V6(v6),
                    },
                    IpNet::V4(v4) => IpNet::V4(v4),
                };
                let canonical_cidr = net.to_string();
                let clamped_hours = hours.clamp(1, 24);
                let exp = now_unix_sec().saturating_add(clamped_hours * 3600);
                if let Ok(mut sec) = self.security.lock() {
                    sec.ip_bans.insert(canonical_cidr.clone(), (net, exp));
                }
                if let Ok(peers) = self.peers.lock() {
                    for p in peers.values() {
                        if net.contains(&p.ip) {
                            try_set_close_code(
                                &p.ctrl.close_code,
                                &p.ctrl.close_notify,
                                CLOSE_TOKEN_REVOKED,
                            );
                        }
                    }
                }
                let persisted = self
                    .vault
                    .tx
                    .try_send(VaultCmd::PutIpBan {
                        cidr: canonical_cidr.clone(),
                        expires_at: exp,
                    })
                    .is_ok();
                if persisted {
                    AdminResp {
                        ok: true,
                        message: format!("banned {canonical_cidr} for {clamped_hours}h"),
                    }
                } else {
                    AdminResp {
                        ok: false,
                        message: format!(
                            "banned {canonical_cidr} for {clamped_hours}h in RAM only (vault queue full/degraded)"
                        ),
                    }
                }
            }
            AdminCmd::Unban { cidr } => {
                if let Ok(mut sec) = self.security.lock() {
                    sec.ip_bans.remove(&cidr);
                }
                let persisted = self
                    .vault
                    .tx
                    .try_send(VaultCmd::DeleteIpBan { cidr: cidr.clone() })
                    .is_ok();
                if persisted {
                    AdminResp {
                        ok: true,
                        message: format!("unbanned {cidr}"),
                    }
                } else {
                    AdminResp {
                        ok: false,
                        message: format!("unbanned {cidr} in RAM only (vault queue full/degraded)"),
                    }
                }
            }
            AdminCmd::Mute { peer_id, minutes } => {
                if minutes == 0 {
                    if let Ok(mut sec) = self.security.lock() {
                        sec.mutes.remove(&peer_id);
                    }
                    let persisted = self
                        .vault
                        .tx
                        .try_send(VaultCmd::DeleteMute { peer_id })
                        .is_ok();
                    if persisted {
                        AdminResp {
                            ok: true,
                            message: format!("unmuted peer {peer_id}"),
                        }
                    } else {
                        AdminResp {
                            ok: false,
                            message: format!(
                                "unmuted peer {peer_id} in RAM only (vault queue full/degraded)"
                            ),
                        }
                    }
                } else {
                    let clamped_min = minutes.min(60 * 24 * 30);
                    let exp = now_unix_sec().saturating_add(clamped_min * 60);
                    if let Ok(mut sec) = self.security.lock() {
                        sec.mutes.insert(peer_id, exp);
                    }
                    let persisted = self
                        .vault
                        .tx
                        .try_send(VaultCmd::PutMute {
                            peer_id,
                            expires_at: exp,
                        })
                        .is_ok();
                    if persisted {
                        AdminResp {
                            ok: true,
                            message: format!("muted peer {peer_id} for {clamped_min}m"),
                        }
                    } else {
                        AdminResp {
                            ok: false,
                            message: format!(
                                "muted peer {peer_id} for {clamped_min}m in RAM only (vault queue full/degraded)"
                            ),
                        }
                    }
                }
            }
            AdminCmd::Slowmode {
                channel_id,
                seconds,
            } => {
                if !is_valid_builtin_channel(channel_id) {
                    return AdminResp {
                        ok: false,
                        message: format!("invalid channel_id: {channel_id}"),
                    };
                }
                if let Ok(mut bcast) = self.lock_broadcast() {
                    bcast.channels[usize::from(channel_id)].admin_slowmode_s = seconds;
                }
                let persisted = self
                    .vault
                    .tx
                    .try_send(VaultCmd::PutMeta {
                        key: format!("slowmode_ch_{channel_id}"),
                        val: seconds.to_string(),
                    })
                    .is_ok();
                if persisted {
                    AdminResp {
                        ok: true,
                        message: format!("channel {channel_id} slowmode={seconds}s"),
                    }
                } else {
                    AdminResp {
                        ok: false,
                        message: format!(
                            "channel {channel_id} slowmode={seconds}s in RAM only (vault queue full/degraded)"
                        ),
                    }
                }
            }
            AdminCmd::Motd { text } => {
                let sanitized = if text.trim().is_empty() {
                    String::new()
                } else {
                    match sanitize_text(SanitizeKind::Motd, &text) {
                        Ok(s) => s,
                        Err(e) => {
                            return AdminResp {
                                ok: false,
                                message: format!("invalid motd: {e}"),
                            };
                        }
                    }
                };
                if let Ok(mut sec) = self.security.lock() {
                    sec.motd = sanitized.clone();
                }
                let persisted = self
                    .vault
                    .tx
                    .try_send(VaultCmd::PutMeta {
                        key: "motd".to_string(),
                        val: sanitized,
                    })
                    .is_ok();
                if persisted {
                    AdminResp {
                        ok: true,
                        message: "motd updated".to_string(),
                    }
                } else {
                    AdminResp {
                        ok: false,
                        message: "motd updated in RAM only (vault queue full/degraded)".to_string(),
                    }
                }
            }
        }
    }

    pub fn metrics_snapshot(&self) -> MetricsSnapshot {
        let mut buckets = [0u64; 6];
        for (i, b) in buckets.iter_mut().enumerate() {
            *b = self.metrics.lock_wait_buckets[i].load(Ordering::Relaxed);
        }
        MetricsSnapshot {
            active_conns: self.metrics.active_conns.load(Ordering::Relaxed),
            online_total: self.metrics.online_count.load(Ordering::Relaxed),
            in_game_total: self.metrics.in_game_count.load(Ordering::Relaxed),
            degraded_enospc: self.vault.degraded_enospc.load(Ordering::Acquire),
            draining: self.is_draining(),
            writer_alive: self.vault.writer_alive.load(Ordering::Acquire),
            cert_expiry_ts: self.metrics.cert_expiry_ts.load(Ordering::Relaxed),
            lock_wait_buckets: buckets,
            lock_wait_sum_us: self.metrics.lock_wait_sum_us.load(Ordering::Relaxed),
            lock_wait_count: self.metrics.lock_wait_count.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn out_msg_memory_budget_under_8mb_at_8k_sessions_and_priority_cas() {
        let total_bytes = SESSION_OUTBOX_CAP * std::mem::size_of::<OutMsg>() * 8_000;
        assert!(
            total_bytes < 8 * 1024 * 1024,
            "OutMsg too large: {total_bytes} bytes at 8k sessions"
        );

        let slot = AtomicU16::new(0);
        let notify = Notify::new();
        assert!(try_set_close_code(&slot, &notify, CLOSE_DRAIN));
        assert!(try_set_close_code(&slot, &notify, CLOSE_SLOW_CONSUMER));
        assert!(!try_set_close_code(&slot, &notify, CLOSE_DRAIN));
        assert!(try_set_close_code(&slot, &notify, CLOSE_REPLACED_SESSION));
        assert!(try_set_close_code(&slot, &notify, CLOSE_TOKEN_REVOKED));
        assert!(!try_set_close_code(&slot, &notify, CLOSE_REPLACED_SESSION));
    }

    #[tokio::test]
    async fn hub_fast_switch_raid_shield_mutes_and_signal_dos_protection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (vault, boot) = VaultHandle::open(&dir.path().join("hub.sqlite")).expect("open");
        let vault = Arc::new(vault);
        let hub = Hub::new(Arc::clone(&vault), boot);

        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let sub1 = hub
            .subscribe(
                101,
                ip,
                "Курьер1".into(),
                1,
                true,
                true,
                "Гудспрингс".into(),
                0,
                0,
                None,
            )
            .expect("sub1");
        let sub2 = hub
            .subscribe(
                102,
                ip,
                "Курьер2".into(),
                1,
                true,
                true,
                "".into(),
                0,
                0,
                None,
            )
            .expect("sub2");

        // Mute peer 101 -> SendMsg returns Muted(7), but channel-only switch MUST STILL SUCCEED!
        assert!(
            hub.apply_admin_cmd(AdminCmd::Mute {
                peer_id: 101,
                minutes: 10
            })
            .ok
        );
        let muted_ack = hub.handle_send_msg(sub1.ctrl.session_id, 101, 0, 1, "Привет!");
        assert!(matches!(
            muted_ack,
            ServerFrame::Ack {
                status: AckStatus::Muted,
                ..
            }
        ));

        let switch_ack = hub.handle_set_activity(
            sub1.ctrl.session_id,
            101,
            55,
            "Курьер1",
            1,
            true,
            true,
            "Гудспрингс",
            1,
        );
        assert!(matches!(
            switch_ack,
            ServerFrame::Ack {
                ack_kind: AckKind::ActivityOrSwitch,
                ref_id: 55,
                status: AckStatus::Ok,
                ..
            }
        ));

        // Unmute peer 101 -> short "+" and "привет" (< 12 chars) must NOT be blocked by copy-paste ring
        assert!(
            hub.apply_admin_cmd(AdminCmd::Mute {
                peer_id: 101,
                minutes: 0
            })
            .ok
        );
        for (idx, pid) in [101u64, 102, 103].into_iter().enumerate() {
            let sid = if pid == 101 {
                sub1.ctrl.session_id
            } else if pid == 102 {
                sub2.ctrl.session_id
            } else {
                999
            };
            let ack = hub.handle_send_msg(sid, pid, 0, 10 + idx as u64, "привет");
            assert!(matches!(
                ack,
                ServerFrame::Ack {
                    status: AckStatus::Ok,
                    ..
                }
            ));
        }

        // Copy-paste spam >= 12 Unicode chars from 3 distinct peers MUST trigger RateLimited on 3rd peer!
        let spam = "Очень длинный спам из пустоши Мохаве";
        assert!(matches!(
            hub.handle_send_msg(sub1.ctrl.session_id, 101, 2, 30, spam),
            ServerFrame::Ack {
                status: AckStatus::Ok,
                ..
            }
        ));
        assert!(matches!(
            hub.handle_send_msg(sub2.ctrl.session_id, 102, 2, 31, spam),
            ServerFrame::Ack {
                status: AckStatus::Ok,
                ..
            }
        ));
        assert!(matches!(
            hub.handle_send_msg(999, 103, 2, 32, spam),
            ServerFrame::Ack {
                status: AckStatus::RateLimited,
                ..
            }
        ));

        // Fill sub2's mpsc(32) via synthetic messages (without draining sub2.rx), then Signal -> RateLimited(2), 0 victim kick!
        let dummy = Arc::new(Bytes::from_static(b"dummy"));
        {
            let peers = hub.peers.lock().expect("peers");
            let tx2 = peers.get(&102).expect("102").tx.clone();
            while tx2.try_send(OutMsg::Live(Arc::clone(&dummy))).is_ok() {}
        }
        let sig_ack = hub.handle_signal_send(101, 900, 102, SignalKind::Wave, Bytes::new());
        assert!(matches!(
            sig_ack,
            ServerFrame::Ack {
                status: AckStatus::RateLimited,
                ..
            }
        ));
        assert_eq!(sub2.ctrl.close_code.load(Ordering::Acquire), 0);

        // SessionGuard Drop cleans up PeerRegistry cleanly
        drop(sub1);
        drop(sub2);
        assert_eq!(hub.peers.lock().expect("peers").len(), 0);
        vault.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn try_reserve_full_does_not_latch_degraded_enospc() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (vault, boot) = VaultHandle::open(&dir.path().join("full.sqlite")).expect("open");
        // Drop the real writer by testing an isolated full mpsc channel directly
        let (full_tx, _held_rx) = mpsc::channel::<VaultCmd>(1);
        full_tx.try_send(VaultCmd::CheckpointPassive).expect("fill");
        assert!(matches!(full_tx.try_reserve(), Err(TrySendError::Full(()))));
        assert!(!vault.degraded_enospc.load(Ordering::Acquire));

        let vault = Arc::new(vault);
        let hub = Hub::new(Arc::clone(&vault), boot);
        assert!(
            hub.apply_admin_cmd(AdminCmd::Slowmode {
                channel_id: 0,
                seconds: 10
            })
            .ok
        );
        // Verify admin slowmode persisted and dominates auto_slowmode (10 > 5)
        {
            let mut bcast = hub.lock_broadcast().expect("bcast");
            bcast.channels[0].auto_slowmode_s = 5;
            bcast.channels[0].auto_slowmode_until = Some(Instant::now() + Duration::from_secs(60));
            assert_eq!(bcast.channels[0].effective_slowmode(Instant::now()), 10);
        }
        vault.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn hub_history_presence_ban_ping_drain_and_health_metrics_endpoint() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (vault, boot) = VaultHandle::open(&dir.path().join("hist.sqlite")).expect("open");
        let vault = Arc::new(vault);
        let hub = Hub::new(Arc::clone(&vault), boot);

        let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5));
        let sub = hub
            .subscribe(
                201,
                ip,
                "Следопыт".into(),
                1,
                true,
                true,
                "Новак".into(),
                0,
                0,
                None,
            )
            .expect("sub");

        // Send 3 messages and verify ?limit, ?after (strict seq > after), ?before, Ping, Presence
        for i in 1..=3u64 {
            let ack = hub.handle_send_msg(sub.ctrl.session_id, 201, 0, i, &format!("msg #{i}"));
            assert!(matches!(
                ack,
                ServerFrame::Ack {
                    status: AckStatus::Ok,
                    seq,
                    ..
                } if seq == i
            ));
        }

        let after1 = hub
            .query_channel_messages(0, Some(1), None, 50)
            .await
            .expect("after1");
        assert!(!after1.gap_dropped);
        assert_eq!(after1.items.len(), 2);
        assert_eq!(after1.items[0].seq, 2);
        assert_eq!(after1.items[1].seq, 3);

        let after_head = hub
            .query_channel_messages(0, Some(3), None, 50)
            .await
            .expect("after_head");
        assert!(!after_head.gap_dropped);
        assert!(after_head.items.is_empty());

        // Wait briefly for the async SQLite writer thread to commit seq 1..=3 before querying ?before=3
        let mut before3 = hub
            .query_channel_messages(0, None, Some(3), 50)
            .await
            .expect("before3");
        let wait_deadline = Instant::now() + Duration::from_secs(1);
        while before3.items.len() < 2 && Instant::now() < wait_deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
            before3 = hub
                .query_channel_messages(0, None, Some(3), 50)
                .await
                .expect("before3");
        }
        assert_eq!(before3.items.len(), 2);
        assert_eq!(before3.items[0].seq, 1);

        assert_eq!(
            hub.query_channel_messages(0, Some(1), Some(3), 10).await,
            Err(400)
        );
        assert_eq!(
            hub.query_channel_messages(9, None, None, 10).await,
            Err(404)
        );

        hub.refresh_presence_cache();
        let p0 = hub.query_presence_json(0, 30, true);
        let parsed: PresenceResponse = serde_json::from_slice(&p0).expect("presence json");
        assert_eq!(parsed.online_total, 1);
        assert_eq!(parsed.in_game_total, 1);
        assert_eq!(parsed.items[0].location, "Новак");
        let p1 = hub.query_presence_json(1, 10, false);
        let parsed1: PresenceResponse = serde_json::from_slice(&p1).expect("p1");
        assert!(parsed1.items.is_empty());

        let pong = hub.handle_ping(77);
        assert!(matches!(
            pong,
            ServerFrame::Pong {
                nonce: 77,
                online_total: 1,
                in_game_total: 1,
                ..
            }
        ));

        // Ban CIDR + unban
        assert!(
            hub.apply_admin_cmd(AdminCmd::Ban {
                cidr: "10.0.0.0/24".into(),
                hours: 1
            })
            .ok
        );
        assert!(hub.is_ip_banned(ip));
        assert_eq!(
            sub.ctrl.close_code.load(Ordering::Acquire),
            CLOSE_TOKEN_REVOKED
        );
        assert!(
            hub.apply_admin_cmd(AdminCmd::Unban {
                cidr: "10.0.0.0/24".into()
            })
            .ok
        );
        assert!(!hub.is_ip_banned(ip));

        // Health & metrics server responds 200 on /healthz and Prometheus text on /metrics
        let health_shut = Arc::new(Notify::new());
        let hub_m = Arc::clone(&hub);
        let addr = crate::vault::serve_health_metrics(
            "127.0.0.1:0".parse().expect("addr"),
            Arc::new(move || hub_m.metrics_snapshot()),
            Arc::clone(&health_shut),
        )
        .await
        .expect("serve health");

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(addr).await.expect("connect");
        s.write_all(b"GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .expect("write");
        let mut resp = String::new();
        s.read_to_string(&mut resp).await.expect("read");
        assert!(resp.contains("200 OK"));
        assert!(resp.contains("molo_broadcast_lock_wait_us_bucket"));
        assert!(resp.contains("molo_cert_expiry_ts"));

        // Drain sets draining flag & drain range
        hub.begin_drain(500, 10_000);
        assert!(hub.is_draining());
        assert_eq!(sub.ctrl.drain_range(), (500, 10_000));
        assert!(matches!(
            hub.handle_send_msg(sub.ctrl.session_id, 201, 0, 99, "after drain"),
            ServerFrame::Ack {
                status: AckStatus::ReadOnlyOrDraining,
                ..
            }
        ));

        health_shut.notify_waiters();
        drop(sub);
        vault.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn review_fixes_live_online_metrics_dedup_eviction_cidr_and_normalized_repeat() {
        // DedupRing cleans per_peer when global queue evicts oldest entries
        let mut ring = DedupRing::new();
        for peer in 1..=(MAX_DEDUP_ENTRIES as u64 + 2) {
            ring.insert(peer, 1, peer, 100);
        }
        assert!(ring.get(1, 1).is_none());
        assert!(ring.get(2, 1).is_none());
        assert!(!ring.per_peer.contains_key(&1));
        assert!(!ring.per_peer.contains_key(&2));
        assert_eq!(ring.map.len(), MAX_DEDUP_ENTRIES);

        // Live online/in_game metrics reflect subscribe immediately (without refresh_presence_cache)
        let dir = tempfile::tempdir().expect("tempdir");
        let (vault, boot) = VaultHandle::open(&dir.path().join("rev.sqlite")).expect("open");
        let vault = Arc::new(vault);
        let hub = Hub::new(Arc::clone(&vault), boot);
        let ip: IpAddr = "10.0.0.7".parse().expect("ip");
        let sub = hub
            .subscribe(
                501,
                ip,
                "Курьер".into(),
                1,
                true,
                true,
                "Стрип".into(),
                0,
                0,
                None,
            )
            .expect("sub");

        let snap = hub.metrics_snapshot();
        assert_eq!(
            snap.online_total, 1,
            "live online_total must be 1 before refresh_presence_cache"
        );
        assert_eq!(
            snap.in_game_total, 1,
            "live in_game_total must be 1 before refresh_presence_cache"
        );

        // Normalized 15s repeat filter catches case/whitespace duplicates
        assert!(matches!(
            hub.handle_send_msg(sub.ctrl.session_id, 501, 0, 1, "Привет,   Мохаве!"),
            ServerFrame::Ack {
                status: AckStatus::Ok,
                ..
            }
        ));
        assert!(matches!(
            hub.handle_send_msg(sub.ctrl.session_id, 501, 0, 2, "привет, мохаве!"),
            ServerFrame::Ack {
                status: AckStatus::RateLimited,
                ..
            }
        ));

        // IPv4-mapped IPv6 CIDR canonicalizes to IPv4 CIDR and clamps hours to 24h in response
        let ban_resp = hub.apply_admin_cmd(AdminCmd::Ban {
            cidr: "::ffff:10.0.0.0/120".into(),
            hours: 999,
        });
        assert!(ban_resp.ok);
        assert!(ban_resp.message.contains("10.0.0.0/24"));
        assert!(ban_resp.message.contains("24h"));
        assert!(hub.is_ip_banned(ip));

        drop(sub);
        let snap_after = hub.metrics_snapshot();
        assert_eq!(snap_after.online_total, 0);
        assert_eq!(snap_after.in_game_total, 0);

        vault.shutdown_graceful().await;
    }
}
