use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

use molo_net_proto::frame::{AckStatus, ChannelMeta};
use molo_net_proto::rest::{ChannelMessagesResponse, HistoryMessageDto};
use molo_net_proto::NUM_BUILTIN_CHANNELS;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{atomic_write_bytes, u64_serde};

pub const MAX_CACHED_MESSAGES_PER_CHANNEL: usize = 100;
pub const MAX_OUTBOX_LEN: usize = 20;
pub const OUTBOX_TTL_MS: u64 = 120_000;
pub const MAX_PENDING_LIVE_PER_CHANNEL: usize = 64;
pub const MAX_PENDING_INVITES: usize = 5;
pub const INVITE_SENDER_COOLDOWN_MS: u64 = 30_000;

#[derive(Clone, Serialize, Deserialize)]
pub struct StoredSession {
    pub peer_id: u64,
    pub token_b64: String,
    pub exp: u32,
}

impl fmt::Debug for StoredSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredSession")
            .field("peer_id", &self.peer_id)
            .field("token_b64", &"[REDACTED]")
            .field("exp", &self.exp)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutboxStatus {
    Pending,
    Sending,
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxEntry {
    #[serde(with = "u64_serde::u64_str")]
    pub client_msg_id: u64,
    pub channel_id: u16,
    pub body: String,
    pub created_ts_ms: u64,
    #[serde(default, with = "u64_serde::u64_str")]
    pub server_epoch: u64,
    #[serde(default, with = "u64_serde::opt_u64_str")]
    pub acked_seq: Option<u64>,
    pub status: OutboxStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedMessage {
    pub channel_id: u16,
    pub seq: u64,
    pub ts_ms: u64,
    #[serde(with = "u64_serde::u64_str")]
    pub author_id: u64,
    #[serde(default)]
    pub author_tag: String,
    pub edition: u8,
    pub callsign: String,
    pub body: String,
    #[serde(default)]
    pub gap_before: bool,
}

impl CachedMessage {
    pub fn from_history_dto(channel_id: u16, dto: HistoryMessageDto, gap_before: bool) -> Self {
        let author_tag = format!("{:04X}", molo_net_proto::peer_discriminator(dto.author_id));
        Self {
            channel_id,
            seq: dto.seq,
            ts_ms: dto.ts_ms,
            author_id: dto.author_id,
            author_tag,
            edition: dto.edition,
            callsign: dto.callsign,
            body: dto.body,
            gap_before,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetCache {
    #[serde(default)]
    pub server_url: String,
    #[serde(default)]
    pub server_epoch: u64,
    #[serde(default)]
    pub last_applied_seq: [u64; NUM_BUILTIN_CHANNELS],
    #[serde(default = "default_needs_fresh_tail")]
    pub needs_fresh_tail: [bool; NUM_BUILTIN_CHANNELS],
    #[serde(default)]
    pub last_read_seq: [u64; NUM_BUILTIN_CHANNELS],
    #[serde(default)]
    pub channels: [Vec<CachedMessage>; NUM_BUILTIN_CHANNELS],
    #[serde(default)]
    pub outbox: Vec<OutboxEntry>,
    #[serde(default)]
    pub stale_dns: HashMap<String, Vec<(IpAddr, u64)>>,
}

fn default_needs_fresh_tail() -> [bool; NUM_BUILTIN_CHANNELS] {
    [true; NUM_BUILTIN_CHANNELS]
}

impl Default for NetCache {
    fn default() -> Self {
        Self {
            server_url: String::new(),
            server_epoch: 0,
            last_applied_seq: [0; NUM_BUILTIN_CHANNELS],
            needs_fresh_tail: default_needs_fresh_tail(),
            last_read_seq: [0; NUM_BUILTIN_CHANNELS],
            channels: Default::default(),
            outbox: Vec::new(),
            stale_dns: HashMap::new(),
        }
    }
}

pub fn url_scope_dir(data_dir: &Path, server_url: &str) -> PathBuf {
    let mut h = Sha256::new();
    h.update(server_url.trim().trim_end_matches('/').as_bytes());
    let digest = h.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[0..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    data_dir.join("net").join(hex)
}

pub fn load_net_cache(data_dir: &Path, server_url: &str) -> NetCache {
    let path = url_scope_dir(data_dir, server_url).join("net-cache.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(mut cache) = serde_json::from_str::<NetCache>(&raw) {
            cache.server_url = server_url.to_string();
            for msgs in &mut cache.channels {
                for m in msgs {
                    if m.author_tag.is_empty() {
                        m.author_tag =
                            format!("{:04X}", molo_net_proto::peer_discriminator(m.author_id));
                    }
                }
            }
            return cache;
        }
    }
    NetCache {
        server_url: server_url.to_string(),
        ..NetCache::default()
    }
}

pub fn save_net_cache(data_dir: &Path, server_url: &str, cache: &NetCache) -> Result<(), String> {
    let path = url_scope_dir(data_dir, server_url).join("net-cache.json");
    let json = serde_json::to_vec_pretty(cache).map_err(|e| format!("serialize net-cache: {e}"))?;
    atomic_write_bytes(&path, &json, true).map_err(|e| format!("write net-cache: {e}"))
}

pub fn load_stored_session(data_dir: &Path, server_url: &str) -> Option<StoredSession> {
    let path = url_scope_dir(data_dir, server_url).join("net-session.json");
    let raw = fs::read_to_string(&path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_stored_session(
    data_dir: &Path,
    server_url: &str,
    session: &StoredSession,
) -> Result<(), String> {
    let path = url_scope_dir(data_dir, server_url).join("net-session.json");
    let json = serde_json::to_vec(session).map_err(|e| format!("serialize net-session: {e}"))?;
    atomic_write_bytes(&path, &json, true).map_err(|e| format!("write net-session: {e}"))
}

pub fn delete_stored_session(data_dir: &Path, server_url: &str) {
    let path = url_scope_dir(data_dir, server_url).join("net-session.json");
    let _ = fs::remove_file(path);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryFetchMode {
    FreshTail,
    After(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WelcomeDecision {
    pub drop_inline: bool,
    pub epoch_reset: bool,
    pub immediate_flush: bool,
    pub fetch_mode: Option<HistoryFetchMode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveApplyOutcome {
    IgnoredChannel,
    Duplicate,
    BufferedPending {
        channel_id: u16,
    },
    Applied {
        channel_id: u16,
        visible_messages: Vec<CachedMessage>,
    },
    OverflowNeedsFreshTail {
        channel_id: u16,
    },
}

#[derive(Debug, Clone)]
pub struct ClientSyncState {
    pub cache: NetCache,
    pub pending_live: [BTreeMap<u64, CachedMessage>; NUM_BUILTIN_CHANNELS],
    pub channel_heads: [u64; NUM_BUILTIN_CHANNELS],
    pub channel_slowmodes: [u16; NUM_BUILTIN_CHANNELS],
    pub mark_next_gap: [bool; NUM_BUILTIN_CHANNELS],
}

impl ClientSyncState {
    pub fn new(cache: NetCache) -> Self {
        let initial_heads = cache.last_applied_seq;
        Self {
            cache,
            pending_live: Default::default(),
            channel_heads: initial_heads,
            channel_slowmodes: [0; NUM_BUILTIN_CHANNELS],
            mark_next_gap: [false; NUM_BUILTIN_CHANNELS],
        }
    }

    pub fn enqueue_outbox(
        &mut self,
        channel_id: u16,
        body: String,
        now_ms: u64,
        client_msg_id: u64,
    ) -> Result<OutboxEntry, &'static str> {
        if usize::from(channel_id) >= NUM_BUILTIN_CHANNELS {
            return Err("Неизвестный канал чата.");
        }
        if self.cache.outbox.len() >= MAX_OUTBOX_LEN {
            return Err("Очередь отправки переполнена (максимум 20 сообщений). Подождите или удалите старые.");
        }
        let entry = OutboxEntry {
            client_msg_id,
            channel_id,
            body,
            created_ts_ms: now_ms,
            server_epoch: self.cache.server_epoch,
            acked_seq: None,
            status: OutboxStatus::Pending,
        };
        self.cache.outbox.push(entry.clone());
        Ok(entry)
    }

    /// Expires outbox entries older than 120s or with backwards system clock (`checked_sub == None`).
    pub fn expire_outbox(&mut self, now_ms: u64) -> bool {
        let mut changed = false;
        for entry in &mut self.cache.outbox {
            if entry.acked_seq.is_some() {
                continue;
            }
            if matches!(entry.status, OutboxStatus::Pending | OutboxStatus::Sending) {
                let expired = match now_ms.checked_sub(entry.created_ts_ms) {
                    None => true,
                    Some(age) => age > OUTBOX_TTL_MS,
                };
                if expired {
                    entry.status = OutboxStatus::Failed {
                        reason: "Истекло время отправки — повторите вручную".to_string(),
                    };
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn reset_sending_to_pending(&mut self) -> bool {
        let mut changed = false;
        for entry in &mut self.cache.outbox {
            if entry.acked_seq.is_none() && matches!(entry.status, OutboxStatus::Sending) {
                entry.status = OutboxStatus::Pending;
                changed = true;
            }
        }
        changed
    }

    /// Re-queues a failed outbox message. Reuses `client_msg_id` on same `server_epoch`, mints new ID if epoch changed.
    pub fn retry_failed_outbox(
        &mut self,
        client_msg_id: u64,
        new_random_id: u64,
        now_ms: u64,
    ) -> Option<u64> {
        let cur_epoch = self.cache.server_epoch;
        let entry = self.cache.outbox.iter_mut().find(|e| {
            e.client_msg_id == client_msg_id && matches!(e.status, OutboxStatus::Failed { .. })
        })?;
        if cur_epoch != 0 && entry.server_epoch == cur_epoch {
            entry.created_ts_ms = now_ms;
            entry.status = OutboxStatus::Pending;
            Some(entry.client_msg_id)
        } else {
            entry.client_msg_id = new_random_id;
            entry.server_epoch = cur_epoch;
            entry.created_ts_ms = now_ms;
            entry.status = OutboxStatus::Pending;
            Some(new_random_id)
        }
    }

    pub fn on_welcome(
        &mut self,
        active_channel: u16,
        welcome_server_epoch: u64,
        welcome_head_seq: u64,
        inline_count: u8,
        channel_meta: &[ChannelMeta],
    ) -> WelcomeDecision {
        for cm in channel_meta {
            let idx = usize::from(cm.channel_id);
            if idx < NUM_BUILTIN_CHANNELS {
                self.channel_heads[idx] = cm.head_seq;
                self.channel_slowmodes[idx] = cm.slowmode_s;
            }
        }
        let active_idx = usize::from(active_channel).min(NUM_BUILTIN_CHANNELS - 1);
        self.channel_heads[active_idx] = self.channel_heads[active_idx].max(welcome_head_seq);

        // First ever connection (`local_server_epoch == 0`): preserve offline outbox!
        if self.cache.server_epoch == 0 {
            self.cache.server_epoch = welcome_server_epoch;
            for entry in &mut self.cache.outbox {
                if entry.server_epoch == 0 && matches!(entry.status, OutboxStatus::Pending) {
                    entry.server_epoch = welcome_server_epoch;
                }
            }
            self.cache.needs_fresh_tail = [true; NUM_BUILTIN_CHANNELS];
            return WelcomeDecision {
                drop_inline: false,
                epoch_reset: false,
                immediate_flush: true,
                fetch_mode: Some(HistoryFetchMode::FreshTail),
            };
        }

        // Subsequent connections: detect server_epoch change OR any channel head rollback (cold backup restore)
        let any_head_rolled_back = welcome_head_seq < self.cache.last_applied_seq[active_idx]
            || channel_meta.iter().any(|cm| {
                self.cache
                    .last_applied_seq
                    .get(usize::from(cm.channel_id))
                    .is_some_and(|&local| cm.head_seq < local)
            });

        if welcome_server_epoch != self.cache.server_epoch || any_head_rolled_back {
            self.cache.server_epoch = welcome_server_epoch;
            self.cache.channels = Default::default();
            self.cache.last_applied_seq = [0; NUM_BUILTIN_CHANNELS];
            self.cache.last_read_seq = [0; NUM_BUILTIN_CHANNELS];
            self.pending_live = Default::default();
            self.cache.needs_fresh_tail = [true; NUM_BUILTIN_CHANNELS];
            self.mark_next_gap = [true; NUM_BUILTIN_CHANNELS];
            // Drop stale acked-but-undelivered outbox entries from the previous epoch/backup
            self.cache.outbox.retain(|e| e.acked_seq.is_none());
            for entry in &mut self.cache.outbox {
                if matches!(entry.status, OutboxStatus::Pending | OutboxStatus::Sending) {
                    entry.status = OutboxStatus::Failed {
                        reason: "Сервер перезапущен — повторите отправку вручную".to_string(),
                    };
                }
            }
            return WelcomeDecision {
                drop_inline: true,
                epoch_reset: true,
                immediate_flush: true,
                fetch_mode: Some(HistoryFetchMode::FreshTail),
            };
        }

        // Same epoch normal reconnect
        if self.cache.needs_fresh_tail[active_idx] {
            return WelcomeDecision {
                drop_inline: false,
                epoch_reset: false,
                immediate_flush: false,
                fetch_mode: Some(HistoryFetchMode::FreshTail),
            };
        }

        let local_seq = self.cache.last_applied_seq[active_idx];
        let fetch_mode = if inline_count > 0 {
            None
        } else if welcome_head_seq > local_seq {
            Some(HistoryFetchMode::After(local_seq))
        } else {
            None
        };

        WelcomeDecision {
            drop_inline: false,
            epoch_reset: false,
            immediate_flush: false,
            fetch_mode,
        }
    }

    pub fn update_channel_heads_from_pong(&mut self, ch_heads: &[(u16, u64)]) {
        for &(ch, head) in ch_heads {
            let idx = usize::from(ch);
            if idx < NUM_BUILTIN_CHANNELS {
                self.channel_heads[idx] = self.channel_heads[idx].max(head);
            }
        }
    }

    /// Applies `LiveMsg` strictly in `+1` contiguous seq order; buffers out-of-order frames
    /// and frames arriving while `needs_fresh_tail[ch] == true` into `pending_live[ch]` (cap 64).
    pub fn on_live_msg(
        &mut self,
        msg: CachedMessage,
        active_channel: u16,
        ignore_list: &[u64],
    ) -> LiveApplyOutcome {
        let ch = usize::from(msg.channel_id);
        if ch >= NUM_BUILTIN_CHANNELS {
            return LiveApplyOutcome::IgnoredChannel;
        }
        self.channel_heads[ch] = self.channel_heads[ch].max(msg.seq);

        if self.cache.needs_fresh_tail[ch] {
            self.pending_live[ch].insert(msg.seq, msg);
            if self.pending_live[ch].len() > MAX_PENDING_LIVE_PER_CHANNEL {
                self.pending_live[ch].clear();
                self.mark_next_gap[ch] = true;
                return LiveApplyOutcome::OverflowNeedsFreshTail {
                    channel_id: ch as u16,
                };
            }
            return LiveApplyOutcome::BufferedPending {
                channel_id: ch as u16,
            };
        }

        let current_seq = self.cache.last_applied_seq[ch];
        if msg.seq <= current_seq {
            return LiveApplyOutcome::Duplicate;
        }

        if msg.seq > current_seq + 1 {
            self.pending_live[ch].insert(msg.seq, msg);
            if self.pending_live[ch].len() > MAX_PENDING_LIVE_PER_CHANNEL {
                self.pending_live[ch].clear();
                self.cache.needs_fresh_tail[ch] = true;
                self.mark_next_gap[ch] = true;
                return LiveApplyOutcome::OverflowNeedsFreshTail {
                    channel_id: ch as u16,
                };
            }
            return LiveApplyOutcome::BufferedPending {
                channel_id: ch as u16,
            };
        }

        // Contiguous `msg.seq == current_seq + 1`
        let mut visible = Vec::new();
        self.apply_contiguous_single(ch, msg, active_channel, ignore_list, &mut visible);
        self.drain_contiguous_pending(ch, active_channel, ignore_list, &mut visible);
        self.prune_acked_outbox(ch as u16);

        LiveApplyOutcome::Applied {
            channel_id: ch as u16,
            visible_messages: visible,
        }
    }

    fn apply_contiguous_single(
        &mut self,
        ch: usize,
        mut msg: CachedMessage,
        active_channel: u16,
        ignore_list: &[u64],
        visible: &mut Vec<CachedMessage>,
    ) {
        self.cache.last_applied_seq[ch] = msg.seq;
        let is_ignored = ignore_list.contains(&msg.author_id);

        if is_ignored {
            if self.cache.last_read_seq[ch] + 1 == msg.seq || ch == usize::from(active_channel) {
                self.cache.last_read_seq[ch] = self.cache.last_read_seq[ch].max(msg.seq);
            }
            return;
        }

        if self.mark_next_gap[ch] {
            msg.gap_before = true;
            self.mark_next_gap[ch] = false;
        }
        if !self.cache.channels[ch].iter().any(|m| m.seq == msg.seq) {
            self.cache.channels[ch].push(msg.clone());
            self.trim_channel_cache(ch);
        }
        if ch == usize::from(active_channel) {
            self.cache.last_read_seq[ch] = self.cache.last_read_seq[ch].max(msg.seq);
        }
        visible.push(msg);
    }

    fn drain_contiguous_pending(
        &mut self,
        ch: usize,
        active_channel: u16,
        ignore_list: &[u64],
        visible: &mut Vec<CachedMessage>,
    ) {
        loop {
            let next_expected = self.cache.last_applied_seq[ch] + 1;
            let Some(next_msg) = self.pending_live[ch].remove(&next_expected) else {
                break;
            };
            self.apply_contiguous_single(ch, next_msg, active_channel, ignore_list, visible);
        }
    }

    fn trim_channel_cache(&mut self, ch: usize) {
        self.cache.channels[ch].sort_by_key(|m| m.seq);
        self.cache.channels[ch].dedup_by_key(|m| m.seq);
        let len = self.cache.channels[ch].len();
        if len > MAX_CACHED_MESSAGES_PER_CHANNEL {
            self.cache.channels[ch].drain(0..(len - MAX_CACHED_MESSAGES_PER_CHANNEL));
        }
    }

    fn prune_acked_outbox(&mut self, channel_id: u16) {
        let idx = usize::from(channel_id);
        if idx >= NUM_BUILTIN_CHANNELS {
            return;
        }
        let applied = self.cache.last_applied_seq[idx];
        self.cache
            .outbox
            .retain(|e| !(e.channel_id == channel_id && e.acked_seq.is_some_and(|s| s <= applied)));
    }

    /// Processes Chat `Ack`. NEVER advances `last_applied_seq[ch]` on `Ack(0)`!
    pub fn on_chat_ack(
        &mut self,
        ref_id: u64,
        seq: u64,
        status: AckStatus,
        active_channel: u16,
    ) -> bool {
        let Some(pos) = self
            .cache
            .outbox
            .iter()
            .position(|e| e.client_msg_id == ref_id)
        else {
            return false;
        };
        let ch = usize::from(self.cache.outbox[pos].channel_id);
        match status {
            AckStatus::Ok | AckStatus::Dedup => {
                if ch < NUM_BUILTIN_CHANNELS {
                    self.channel_heads[ch] = self.channel_heads[ch].max(seq);
                }
                if ch < NUM_BUILTIN_CHANNELS
                    && (self.cache.last_applied_seq[ch] >= seq || ch != usize::from(active_channel))
                {
                    self.cache.outbox.remove(pos);
                } else {
                    self.cache.outbox[pos].acked_seq = Some(seq);
                    self.cache.outbox[pos].status = OutboxStatus::Sending;
                }
                true
            }
            AckStatus::RateLimited => {
                self.cache.outbox[pos].status = OutboxStatus::Failed {
                    reason: "Слишком частая отправка (slowmode / rate-limit)".to_string(),
                };
                true
            }
            AckStatus::Rejected => {
                self.cache.outbox[pos].status = OutboxStatus::Failed {
                    reason: "Сообщение отклонено сервером".to_string(),
                };
                true
            }
            AckStatus::ReadOnlyOrDraining => {
                self.cache.outbox[pos].status = OutboxStatus::Failed {
                    reason: "Сервер временно в режиме только чтение".to_string(),
                };
                true
            }
            AckStatus::Muted => {
                self.cache.outbox[pos].status = OutboxStatus::Failed {
                    reason: "Вам временно ограничена отправка сообщений".to_string(),
                };
                true
            }
            AckStatus::TargetOffline | AckStatus::InvitesDisabled => {
                self.cache.outbox[pos].status = OutboxStatus::Failed {
                    reason: "Неожиданный ответ сервера".to_string(),
                };
                true
            }
        }
    }

    /// Applies HTTP `GET /v1/channels/{id}/messages` (`?limit=50` or `?after=X`).
    pub fn apply_http_messages(
        &mut self,
        channel_id: u16,
        resp: ChannelMessagesResponse,
        is_fresh_tail: bool,
        active_channel: u16,
        ignore_list: &[u64],
    ) -> Result<Vec<CachedMessage>, &'static str> {
        let ch = usize::from(channel_id);
        if ch >= NUM_BUILTIN_CHANNELS {
            return Err("invalid channel");
        }
        if self.cache.server_epoch != 0 && resp.server_epoch != self.cache.server_epoch {
            return Err("stale server_epoch in HTTP response");
        }

        self.channel_heads[ch] = self.channel_heads[ch].max(resp.head_seq);
        let mut newly_visible = Vec::new();

        if is_fresh_tail || resp.gap_dropped {
            let show_gap = resp.gap_dropped || self.mark_next_gap[ch];
            if is_fresh_tail && !resp.items.is_empty() && resp.gap_dropped {
                // Keep older local context only when same epoch and no fresh reset
            }
            let mut gap_attached = false;
            for dto in resp.items {
                if ignore_list.contains(&dto.author_id) {
                    continue;
                }
                let attach = show_gap && !gap_attached;
                if attach {
                    gap_attached = true;
                }
                let msg = CachedMessage::from_history_dto(channel_id, dto, attach);
                if !self.cache.channels[ch].iter().any(|m| m.seq == msg.seq) {
                    self.cache.channels[ch].push(msg.clone());
                    newly_visible.push(msg);
                }
            }
            self.mark_next_gap[ch] = false;
            self.cache.last_applied_seq[ch] = self.cache.last_applied_seq[ch].max(resp.head_seq);
            if ch == usize::from(active_channel) {
                self.cache.last_read_seq[ch] = self.cache.last_applied_seq[ch];
            }
            self.cache.needs_fresh_tail[ch] = false;
            self.trim_channel_cache(ch);

            // Drop pending_live entries already covered by HTTP head_seq, then apply contiguous +1
            let applied = self.cache.last_applied_seq[ch];
            self.pending_live[ch].retain(|&seq, _| seq > applied);
            self.drain_contiguous_pending(ch, active_channel, ignore_list, &mut newly_visible);
        } else {
            // `?after=X` without gap_dropped: strictly `seq > last_applied_seq`
            let mut items = resp.items;
            items.sort_by_key(|i| i.seq);
            for dto in items {
                if dto.seq <= self.cache.last_applied_seq[ch] {
                    continue;
                }
                let msg = CachedMessage::from_history_dto(channel_id, dto, false);
                self.apply_contiguous_single(
                    ch,
                    msg,
                    active_channel,
                    ignore_list,
                    &mut newly_visible,
                );
            }
            self.drain_contiguous_pending(ch, active_channel, ignore_list, &mut newly_visible);
        }

        self.prune_acked_outbox(channel_id);
        Ok(newly_visible)
    }

    /// Applies lazy scroll-up `?before=seq` without touching `last_applied_seq`.
    pub fn apply_before_history(
        &mut self,
        channel_id: u16,
        resp: ChannelMessagesResponse,
        ignore_list: &[u64],
    ) -> usize {
        let ch = usize::from(channel_id);
        if ch >= NUM_BUILTIN_CHANNELS {
            return 0;
        }
        let mut added = 0usize;
        for dto in resp.items {
            if ignore_list.contains(&dto.author_id) {
                continue;
            }
            if !self.cache.channels[ch].iter().any(|m| m.seq == dto.seq) {
                self.cache.channels[ch]
                    .push(CachedMessage::from_history_dto(channel_id, dto, false));
                added += 1;
            }
        }
        self.cache.channels[ch].sort_by_key(|m| m.seq);
        self.cache.channels[ch].dedup_by_key(|m| m.seq);
        added
    }

    pub fn mark_channel_read(&mut self, channel_id: u16) -> bool {
        let ch = usize::from(channel_id);
        if ch >= NUM_BUILTIN_CHANNELS {
            return false;
        }
        let target = self.cache.last_applied_seq[ch].max(self.channel_heads[ch]);
        if self.cache.last_read_seq[ch] < target {
            self.cache.last_read_seq[ch] = target;
            true
        } else {
            false
        }
    }

    pub fn unread_counts(&self) -> [u32; NUM_BUILTIN_CHANNELS] {
        let mut out = [0u32; NUM_BUILTIN_CHANNELS];
        for (ch, slot) in out.iter_mut().enumerate().take(NUM_BUILTIN_CHANNELS) {
            *slot = self.channel_heads[ch]
                .saturating_sub(self.cache.last_read_seq[ch])
                .min(99) as u32;
        }
        out
    }

    pub fn filter_ignored_from_cache(&mut self, ignore_list: &[u64]) {
        if ignore_list.is_empty() {
            return;
        }
        for ch in 0..NUM_BUILTIN_CHANNELS {
            self.cache.channels[ch].retain(|m| !ignore_list.contains(&m.author_id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_live(ch: u16, seq: u64, author: u64, body: &str) -> CachedMessage {
        CachedMessage {
            channel_id: ch,
            seq,
            ts_ms: 1_700_000_000_000 + seq * 1000,
            author_id: author,
            author_tag: format!("{:04X}", molo_net_proto::peer_discriminator(author)),
            edition: 1,
            callsign: "Courier".into(),
            body: body.into(),
            gap_before: false,
        }
    }

    #[test]
    fn stored_session_redacts_token_in_debug() {
        let s = StoredSession {
            peer_id: 42,
            token_b64: "SECRET_TOKEN_MATERIAL".into(),
            exp: 999999,
        };
        let dbg = format!("{s:?}");
        assert!(!dbg.contains("SECRET_TOKEN_MATERIAL"));
        assert!(dbg.contains("[REDACTED]"));
    }

    #[test]
    fn outbox_enforces_max_20_and_clock_rollback_expiry() {
        let mut st = ClientSyncState::new(NetCache::default());
        for i in 1..=MAX_OUTBOX_LEN {
            st.enqueue_outbox(0, format!("msg {i}"), 100_000, i as u64)
                .expect("enqueue within limit");
        }
        assert!(st
            .enqueue_outbox(0, "overflow".into(), 100_000, 99)
            .is_err());

        // Clock rolled backwards (now_ms < created_ts_ms) must fail cleanly without underflow panic
        assert!(st.expire_outbox(50_000));
        assert!(st
            .cache
            .outbox
            .iter()
            .all(|e| matches!(e.status, OutboxStatus::Failed { .. })));

        // Manual retry on same server_epoch reuses client_msg_id; new epoch mints fresh ID
        st.cache.server_epoch = 777;
        st.cache.outbox[0].server_epoch = 777;
        assert_eq!(st.retry_failed_outbox(1, 5555, 200_000), Some(1));
        assert_eq!(st.retry_failed_outbox(2, 6666, 200_000), Some(6666));
    }

    #[test]
    fn ack_zero_never_advances_last_applied_seq() {
        let mut st = ClientSyncState::new(NetCache::default());
        st.cache.server_epoch = 10;
        st.cache.needs_fresh_tail = [false; 3];
        st.cache.last_applied_seq[0] = 5;

        st.enqueue_outbox(0, "hello".into(), 10_000, 777)
            .expect("enqueue");
        assert!(st.on_chat_ack(777, 6, AckStatus::Ok, 0));
        // Ack(0) arrived BEFORE LiveMsg: last_applied_seq MUST still be 5!
        assert_eq!(st.cache.last_applied_seq[0], 5);
        assert_eq!(st.cache.outbox.len(), 1);

        // Now LiveMsg(seq=6) arrives -> advances seq to 6 and prunes acked outbox entry
        let res = st.on_live_msg(mk_live(0, 6, 1, "hello"), 0, &[]);
        assert!(matches!(res, LiveApplyOutcome::Applied { .. }));
        assert_eq!(st.cache.last_applied_seq[0], 6);
        assert!(st.cache.outbox.is_empty());

        // Inactive-channel Ack(0) clears outbox cleanly without advancing last_applied_seq
        st.enqueue_outbox(2, "inactive ch msg".into(), 10_000, 888)
            .expect("enqueue ch2");
        assert!(st.on_chat_ack(888, 9, AckStatus::Ok, 0));
        assert_eq!(st.cache.last_applied_seq[2], 0);
        assert_eq!(st.channel_heads[2], 9);
        assert!(st.cache.outbox.is_empty());
    }

    #[test]
    fn epoch_resync_and_head_rollback_reset_all_channels_and_buffer_live_until_fresh_tail() {
        let mut st = ClientSyncState::new(NetCache::default());
        // First connect preserves offline outbox
        st.enqueue_outbox(0, "offline msg".into(), 10_000, 101)
            .expect("enqueue");
        let first = st.on_welcome(
            0,
            500,
            10,
            0,
            &[
                ChannelMeta {
                    channel_id: 0,
                    head_seq: 10,
                    slowmode_s: 0,
                },
                ChannelMeta {
                    channel_id: 1,
                    head_seq: 20,
                    slowmode_s: 0,
                },
                ChannelMeta {
                    channel_id: 2,
                    head_seq: 30,
                    slowmode_s: 0,
                },
            ],
        );
        assert!(!first.epoch_reset);
        assert_eq!(first.fetch_mode, Some(HistoryFetchMode::FreshTail));
        assert!(matches!(st.cache.outbox[0].status, OutboxStatus::Pending));
        assert_eq!(st.cache.outbox[0].server_epoch, 500);

        // Simulate synced state across channels
        st.cache.needs_fresh_tail = [false; 3];
        st.cache.last_applied_seq = [10, 20, 30];
        st.cache.last_read_seq = [10, 20, 30];

        // Cold backup rollback on inactive channel 2 (`head_seq = 5 < local 30`) with SAME epoch!
        let rollback = st.on_welcome(
            0,
            500,
            10,
            3,
            &[
                ChannelMeta {
                    channel_id: 0,
                    head_seq: 10,
                    slowmode_s: 0,
                },
                ChannelMeta {
                    channel_id: 1,
                    head_seq: 20,
                    slowmode_s: 0,
                },
                ChannelMeta {
                    channel_id: 2,
                    head_seq: 5,
                    slowmode_s: 0,
                },
            ],
        );
        assert!(rollback.epoch_reset);
        assert!(rollback.drop_inline);
        assert_eq!(st.cache.last_applied_seq, [0, 0, 0]);
        assert_eq!(st.cache.last_read_seq, [0, 0, 0]);
        assert_eq!(st.cache.needs_fresh_tail, [true, true, true]);
        assert!(matches!(
            st.cache.outbox[0].status,
            OutboxStatus::Failed { .. }
        ));

        // LiveMsg arriving while `needs_fresh_tail[0] == true` MUST buffer, NOT apply early
        let buffered = st.on_live_msg(mk_live(0, 1, 9, "new live"), 0, &[]);
        assert_eq!(
            buffered,
            LiveApplyOutcome::BufferedPending { channel_id: 0 }
        );
        assert_eq!(st.cache.last_applied_seq[0], 0);

        // Empty fresh tail (`head_seq = 0`) completes -> buffered `seq = 1` drains immediately with gap marker!
        let applied = st
            .apply_http_messages(
                0,
                ChannelMessagesResponse {
                    server_epoch: 500,
                    head_seq: 0,
                    earliest_seq: 0,
                    gap_dropped: false,
                    items: vec![],
                },
                true,
                0,
                &[],
            )
            .expect("fresh tail");
        assert!(!st.cache.needs_fresh_tail[0]);
        assert_eq!(st.cache.last_applied_seq[0], 1);
        assert_eq!(applied.len(), 1);
        assert_eq!(applied[0].seq, 1);
    }

    #[test]
    fn pending_live_buffers_out_of_order_and_overflow_triggers_fresh_tail() {
        let mut st = ClientSyncState::new(NetCache::default());
        st.cache.server_epoch = 42;
        st.cache.needs_fresh_tail = [false; 3];
        st.cache.last_applied_seq[1] = 10;

        // Out-of-order seq 12 and 13 buffer; then HTTP catchup seq 11 drains 12 & 13 with 0 holes!
        assert_eq!(
            st.on_live_msg(mk_live(1, 12, 2, "m12"), 1, &[]),
            LiveApplyOutcome::BufferedPending { channel_id: 1 }
        );
        assert_eq!(
            st.on_live_msg(mk_live(1, 13, 2, "m13"), 1, &[]),
            LiveApplyOutcome::BufferedPending { channel_id: 1 }
        );
        assert_eq!(st.cache.last_applied_seq[1], 10);

        let vis = st
            .apply_http_messages(
                1,
                ChannelMessagesResponse {
                    server_epoch: 42,
                    head_seq: 11,
                    earliest_seq: 1,
                    gap_dropped: false,
                    items: vec![HistoryMessageDto {
                        seq: 11,
                        ts_ms: 1000,
                        author_id: 2,
                        edition: 1,
                        callsign: "A".into(),
                        body: "m11".into(),
                    }],
                },
                false,
                1,
                &[],
            )
            .expect("http catchup");
        assert_eq!(st.cache.last_applied_seq[1], 13);
        assert_eq!(
            vis.iter().map(|m| m.seq).collect::<Vec<_>>(),
            vec![11, 12, 13]
        );

        // Now overflow pending_live (> 64 out-of-order frames) -> must clear buffer & set needs_fresh_tail!
        for seq in 20..(20 + MAX_PENDING_LIVE_PER_CHANNEL as u64) {
            assert_eq!(
                st.on_live_msg(mk_live(1, seq, 2, "gap"), 1, &[]),
                LiveApplyOutcome::BufferedPending { channel_id: 1 }
            );
        }
        let overflow = st.on_live_msg(
            mk_live(1, 20 + MAX_PENDING_LIVE_PER_CHANNEL as u64, 2, "overflow"),
            1,
            &[],
        );
        assert_eq!(
            overflow,
            LiveApplyOutcome::OverflowNeedsFreshTail { channel_id: 1 }
        );
        assert!(st.cache.needs_fresh_tail[1]);
        assert!(st.pending_live[1].is_empty());
    }

    #[test]
    fn epoch_reset_wipes_ghost_cached_messages_and_outbox_u64_fields_serialize_as_strings() {
        let mut st = ClientSyncState::new(NetCache::default());
        st.cache.server_epoch = 100;
        st.cache.needs_fresh_tail = [false; 3];
        st.cache.last_applied_seq = [5, 0, 0];
        st.cache.channels[0].push(mk_live(0, 5, 1, "ghost from old epoch"));
        st.enqueue_outbox(0, "acked old".into(), 1000, 11)
            .expect("enq 1");
        st.on_chat_ack(11, 6, AckStatus::Ok, 0);
        st.enqueue_outbox(0, "unacked pending".into(), 1000, 12)
            .expect("enq 2");

        let dec = st.on_welcome(
            0,
            200,
            1,
            0,
            &[ChannelMeta {
                channel_id: 0,
                head_seq: 1,
                slowmode_s: 0,
            }],
        );
        assert!(dec.epoch_reset);
        assert!(
            st.cache.channels[0].is_empty(),
            "old epoch cached messages must be wiped so ghosts cannot linger"
        );
        assert_eq!(st.cache.outbox.len(), 1);
        assert_eq!(st.cache.outbox[0].client_msg_id, 12);
        assert!(matches!(
            st.cache.outbox[0].status,
            OutboxStatus::Failed { .. }
        ));

        // Verify OutboxEntry u64 fields > 2^53 - 1 round-trip losslessly as JSON strings
        let big_entry = OutboxEntry {
            client_msg_id: 18_446_744_073_709_551_001,
            channel_id: 0,
            body: "hi".into(),
            created_ts_ms: 1000,
            server_epoch: 18_446_744_073_709_551_002,
            acked_seq: Some(18_446_744_073_709_551_003),
            status: OutboxStatus::Sending,
        };
        let json = serde_json::to_string(&big_entry).expect("ser");
        assert!(json.contains("\"18446744073709551002\""));
        assert!(json.contains("\"18446744073709551003\""));
        let decoded: OutboxEntry = serde_json::from_str(&json).expect("de");
        assert_eq!(decoded, big_entry);
    }
}
