use bytes::{BufMut, Bytes, BytesMut};

use crate::{
    ProtoError, MAX_CALLSIGN_BYTES, MAX_CHANNELS, MAX_CHAT_BODY_BYTES, MAX_INLINE_FRAMES,
    MAX_LOCATION_BYTES, MAX_MOTD_BYTES, MAX_SIGNAL_PAYLOAD_BYTES, MAX_WS_FRAME_BYTES,
    PROTO_VERSION, TOKEN_RAW_LEN,
};

pub const OP_HELLO: u8 = 0x01;
pub const OP_WELCOME: u8 = 0x02;
pub const OP_SEND_MSG: u8 = 0x03;
pub const OP_ACK: u8 = 0x04;
pub const OP_LIVE_MSG: u8 = 0x05;
pub const OP_SET_ACTIVITY: u8 = 0x06;
pub const OP_DRAIN: u8 = 0x07;
pub const OP_PING: u8 = 0x08;
pub const OP_PONG: u8 = 0x09;
pub const OP_SIGNAL: u8 = 0x0A;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AckKind {
    Chat = 0,
    Signal = 1,
    ActivityOrSwitch = 2,
}

impl AckKind {
    pub fn from_u8(val: u8) -> Result<Self, ProtoError> {
        match val {
            0 => Ok(Self::Chat),
            1 => Ok(Self::Signal),
            2 => Ok(Self::ActivityOrSwitch),
            _ => Err(ProtoError::BadProtocol("unknown ack_kind")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AckStatus {
    Ok = 0,
    Dedup = 1,
    RateLimited = 2,
    Rejected = 3,
    ReadOnlyOrDraining = 4,
    TargetOffline = 5,
    InvitesDisabled = 6,
    Muted = 7,
}

impl AckStatus {
    pub fn from_u8(val: u8) -> Result<Self, ProtoError> {
        match val {
            0 => Ok(Self::Ok),
            1 => Ok(Self::Dedup),
            2 => Ok(Self::RateLimited),
            3 => Ok(Self::Rejected),
            4 => Ok(Self::ReadOnlyOrDraining),
            5 => Ok(Self::TargetOffline),
            6 => Ok(Self::InvitesDisabled),
            7 => Ok(Self::Muted),
            _ => Err(ProtoError::BadProtocol("unknown ack_status")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SignalKind {
    PartyInvite = 1,
    Wave = 2,
}

impl SignalKind {
    pub fn from_u8(val: u8) -> Result<Self, ProtoError> {
        match val {
            1 => Ok(Self::PartyInvite),
            2 => Ok(Self::Wave),
            _ => Err(ProtoError::BadProtocol("unknown signal_kind")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelMeta {
    pub channel_id: u16,
    pub head_seq: u64,
    pub slowmode_s: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientFrame {
    Hello {
        proto_v: u8,
        token: [u8; TOKEN_RAW_LEN],
        callsign: String,
        edition: u8,
        in_game: bool,
        allow_invites: bool,
        location: String,
        channel_id: u16,
        last_applied_seq: u64,
    },
    SendMsg {
        channel_id: u16,
        client_msg_id: u64,
        body: String,
    },
    SetActivity {
        req_id: u64,
        callsign: String,
        edition: u8,
        in_game: bool,
        allow_invites: bool,
        location: String,
        active_channel_id: u16,
    },
    Ping {
        nonce: u32,
    },
    SignalSend {
        signal_id: u64,
        target_peer_id: u64,
        kind: SignalKind,
        payload: Bytes,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerFrame {
    Welcome {
        session_id: u64,
        peer_id: u64,
        server_epoch: u64,
        server_ts_ms: u64,
        head_seq: u64,
        earliest_seq: u64,
        inline_count: u8,
        online_total: u32,
        in_game_total: u32,
        heartbeat_s: u16,
        refreshed_token: Option<[u8; TOKEN_RAW_LEN]>,
        server_flags: u8,
        min_client_ver: u32,
        channel_meta: Vec<ChannelMeta>,
        motd: String,
    },
    Ack {
        ack_kind: AckKind,
        ref_id: u64,
        seq: u64,
        ts_ms: u64,
        status: AckStatus,
    },
    LiveMsg {
        channel_id: u16,
        seq: u64,
        ts_ms: u64,
        author_id: u64,
        edition: u8,
        callsign: String,
        body: String,
    },
    Drain {
        reconnect_min_ms: u32,
        reconnect_max_ms: u32,
    },
    Pong {
        nonce: u32,
        online_total: u32,
        in_game_total: u32,
        server_flags: u8,
        ch_heads: Vec<(u16, u64)>,
    },
    SignalDeliver {
        signal_id: u64,
        from_peer_id: u64,
        from_callsign: String,
        from_edition: u8,
        kind: SignalKind,
        payload: Bytes,
        ts_ms: u64,
    },
}

fn header_byte(opcode: u8) -> u8 {
    ((PROTO_VERSION & 0x03) << 6) | (opcode & 0x3F)
}

fn put_str(buf: &mut BytesMut, s: &str, max_bytes: usize) -> Result<(), ProtoError> {
    if s.len() > max_bytes || s.len() > usize::from(u16::MAX) {
        return Err(ProtoError::BadProtocol("string exceeds byte limit"));
    }
    buf.put_u16_le(s.len() as u16);
    buf.extend_from_slice(s.as_bytes());
    Ok(())
}

fn put_bytes(buf: &mut BytesMut, b: &[u8], max_bytes: usize) -> Result<(), ProtoError> {
    if b.len() > max_bytes || b.len() > usize::from(u16::MAX) {
        return Err(ProtoError::BadProtocol("bytes exceed limit"));
    }
    buf.put_u16_le(b.len() as u16);
    buf.extend_from_slice(b);
    Ok(())
}

fn finalize_frame(buf: BytesMut) -> Result<Bytes, ProtoError> {
    if buf.len() > MAX_WS_FRAME_BYTES {
        return Err(ProtoError::BadProtocol("frame exceeds MAX_WS_FRAME_BYTES"));
    }
    Ok(buf.freeze())
}

struct Reader<'a> {
    slice: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(slice: &'a [u8]) -> Self {
        Self { slice, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.slice.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], ProtoError> {
        if self.remaining() < n {
            return Err(ProtoError::BadProtocol("truncated frame"));
        }
        let out = &self.slice[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    fn read_u8(&mut self) -> Result<u8, ProtoError> {
        Ok(self.take(1)?[0])
    }

    fn read_bool(&mut self) -> Result<bool, ProtoError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ProtoError::BadProtocol("invalid bool byte")),
        }
    }

    fn read_u16(&mut self) -> Result<u16, ProtoError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, ProtoError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, ProtoError> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_token(&mut self) -> Result<[u8; TOKEN_RAW_LEN], ProtoError> {
        let b = self.take(TOKEN_RAW_LEN)?;
        let mut out = [0u8; TOKEN_RAW_LEN];
        out.copy_from_slice(b);
        Ok(out)
    }

    fn read_bytes(&mut self, max_bytes: usize) -> Result<Bytes, ProtoError> {
        let len = usize::from(self.read_u16()?);
        if len > max_bytes {
            return Err(ProtoError::BadProtocol("bytes field exceeds max limit"));
        }
        let raw = self.take(len)?;
        Ok(Bytes::copy_from_slice(raw))
    }

    fn read_string(&mut self, max_bytes: usize) -> Result<String, ProtoError> {
        let len = usize::from(self.read_u16()?);
        if len > max_bytes {
            return Err(ProtoError::BadProtocol("string field exceeds max limit"));
        }
        let raw = self.take(len)?;
        let s = std::str::from_utf8(raw).map_err(|_| ProtoError::InvalidUtf8)?;
        Ok(s.to_string())
    }

    fn ensure_eof(&self) -> Result<(), ProtoError> {
        if self.remaining() != 0 {
            return Err(ProtoError::TrailingBytes);
        }
        Ok(())
    }
}

fn parse_header(input: &[u8]) -> Result<(u8, Reader<'_>), ProtoError> {
    if input.is_empty() {
        return Err(ProtoError::BadProtocol("empty frame"));
    }
    if input.len() > MAX_WS_FRAME_BYTES {
        return Err(ProtoError::BadProtocol("frame exceeds MAX_WS_FRAME_BYTES"));
    }
    let mut r = Reader::new(input);
    let hdr = r.read_u8()?;
    let version = hdr >> 6;
    if version != PROTO_VERSION {
        return Err(ProtoError::UnsupportedVersion(version));
    }
    let opcode = hdr & 0x3F;
    Ok((opcode, r))
}

impl ClientFrame {
    pub fn encode(&self) -> Result<Bytes, ProtoError> {
        let mut buf = BytesMut::with_capacity(128);
        match self {
            Self::Hello {
                proto_v,
                token,
                callsign,
                edition,
                in_game,
                allow_invites,
                location,
                channel_id,
                last_applied_seq,
            } => {
                buf.put_u8(header_byte(OP_HELLO));
                buf.put_u8(*proto_v);
                buf.extend_from_slice(token);
                put_str(&mut buf, callsign, MAX_CALLSIGN_BYTES)?;
                buf.put_u8(*edition);
                buf.put_u8(u8::from(*in_game));
                buf.put_u8(u8::from(*allow_invites));
                put_str(&mut buf, location, MAX_LOCATION_BYTES)?;
                buf.put_u16_le(*channel_id);
                buf.put_u64_le(*last_applied_seq);
            }
            Self::SendMsg {
                channel_id,
                client_msg_id,
                body,
            } => {
                buf.put_u8(header_byte(OP_SEND_MSG));
                buf.put_u16_le(*channel_id);
                buf.put_u64_le(*client_msg_id);
                put_str(&mut buf, body, MAX_CHAT_BODY_BYTES)?;
            }
            Self::SetActivity {
                req_id,
                callsign,
                edition,
                in_game,
                allow_invites,
                location,
                active_channel_id,
            } => {
                buf.put_u8(header_byte(OP_SET_ACTIVITY));
                buf.put_u64_le(*req_id);
                put_str(&mut buf, callsign, MAX_CALLSIGN_BYTES)?;
                buf.put_u8(*edition);
                buf.put_u8(u8::from(*in_game));
                buf.put_u8(u8::from(*allow_invites));
                put_str(&mut buf, location, MAX_LOCATION_BYTES)?;
                buf.put_u16_le(*active_channel_id);
            }
            Self::Ping { nonce } => {
                buf.put_u8(header_byte(OP_PING));
                buf.put_u32_le(*nonce);
            }
            Self::SignalSend {
                signal_id,
                target_peer_id,
                kind,
                payload,
            } => {
                buf.put_u8(header_byte(OP_SIGNAL));
                buf.put_u64_le(*signal_id);
                buf.put_u64_le(*target_peer_id);
                buf.put_u8(*kind as u8);
                put_bytes(&mut buf, payload, MAX_SIGNAL_PAYLOAD_BYTES)?;
            }
        }
        finalize_frame(buf)
    }

    pub fn decode(input: &[u8]) -> Result<Self, ProtoError> {
        let (opcode, mut r) = parse_header(input)?;
        let frame = match opcode {
            OP_HELLO => {
                let proto_v = r.read_u8()?;
                let token = r.read_token()?;
                let callsign = r.read_string(MAX_CALLSIGN_BYTES)?;
                let edition = r.read_u8()?;
                let in_game = r.read_bool()?;
                let allow_invites = r.read_bool()?;
                let location = r.read_string(MAX_LOCATION_BYTES)?;
                let channel_id = r.read_u16()?;
                let last_applied_seq = r.read_u64()?;
                Self::Hello {
                    proto_v,
                    token,
                    callsign,
                    edition,
                    in_game,
                    allow_invites,
                    location,
                    channel_id,
                    last_applied_seq,
                }
            }
            OP_SEND_MSG => {
                let channel_id = r.read_u16()?;
                let client_msg_id = r.read_u64()?;
                let body = r.read_string(MAX_CHAT_BODY_BYTES)?;
                Self::SendMsg {
                    channel_id,
                    client_msg_id,
                    body,
                }
            }
            OP_SET_ACTIVITY => {
                let req_id = r.read_u64()?;
                let callsign = r.read_string(MAX_CALLSIGN_BYTES)?;
                let edition = r.read_u8()?;
                let in_game = r.read_bool()?;
                let allow_invites = r.read_bool()?;
                let location = r.read_string(MAX_LOCATION_BYTES)?;
                let active_channel_id = r.read_u16()?;
                Self::SetActivity {
                    req_id,
                    callsign,
                    edition,
                    in_game,
                    allow_invites,
                    location,
                    active_channel_id,
                }
            }
            OP_PING => {
                let nonce = r.read_u32()?;
                Self::Ping { nonce }
            }
            OP_SIGNAL => {
                let signal_id = r.read_u64()?;
                let target_peer_id = r.read_u64()?;
                let kind = SignalKind::from_u8(r.read_u8()?)?;
                let payload = r.read_bytes(MAX_SIGNAL_PAYLOAD_BYTES)?;
                Self::SignalSend {
                    signal_id,
                    target_peer_id,
                    kind,
                    payload,
                }
            }
            _ => return Err(ProtoError::BadProtocol("unknown client opcode")),
        };
        r.ensure_eof()?;
        Ok(frame)
    }
}

impl ServerFrame {
    pub fn encode(&self) -> Result<Bytes, ProtoError> {
        let mut buf = BytesMut::with_capacity(192);
        match self {
            Self::Welcome {
                session_id,
                peer_id,
                server_epoch,
                server_ts_ms,
                head_seq,
                earliest_seq,
                inline_count,
                online_total,
                in_game_total,
                heartbeat_s,
                refreshed_token,
                server_flags,
                min_client_ver,
                channel_meta,
                motd,
            } => {
                if *inline_count > MAX_INLINE_FRAMES {
                    return Err(ProtoError::BadProtocol("inline_count exceeds max"));
                }
                if channel_meta.len() > MAX_CHANNELS {
                    return Err(ProtoError::BadProtocol("channel_meta exceeds MAX_CHANNELS"));
                }
                buf.put_u8(header_byte(OP_WELCOME));
                buf.put_u64_le(*session_id);
                buf.put_u64_le(*peer_id);
                buf.put_u64_le(*server_epoch);
                buf.put_u64_le(*server_ts_ms);
                buf.put_u64_le(*head_seq);
                buf.put_u64_le(*earliest_seq);
                buf.put_u8(*inline_count);
                buf.put_u32_le(*online_total);
                buf.put_u32_le(*in_game_total);
                buf.put_u16_le(*heartbeat_s);
                match refreshed_token {
                    Some(tok) => {
                        buf.put_u8(1);
                        buf.extend_from_slice(tok);
                    }
                    None => buf.put_u8(0),
                }
                buf.put_u8(*server_flags);
                buf.put_u32_le(*min_client_ver);
                buf.put_u8(channel_meta.len() as u8);
                for cm in channel_meta {
                    buf.put_u16_le(cm.channel_id);
                    buf.put_u64_le(cm.head_seq);
                    buf.put_u16_le(cm.slowmode_s);
                }
                put_str(&mut buf, motd, MAX_MOTD_BYTES)?;
            }
            Self::Ack {
                ack_kind,
                ref_id,
                seq,
                ts_ms,
                status,
            } => {
                buf.put_u8(header_byte(OP_ACK));
                buf.put_u8(*ack_kind as u8);
                buf.put_u64_le(*ref_id);
                buf.put_u64_le(*seq);
                buf.put_u64_le(*ts_ms);
                buf.put_u8(*status as u8);
            }
            Self::LiveMsg {
                channel_id,
                seq,
                ts_ms,
                author_id,
                edition,
                callsign,
                body,
            } => {
                let mut tpl =
                    encode_live_msg_template(*channel_id, *author_id, *edition, callsign, body)?;
                patch_live_msg_seq_ts(&mut tpl, *seq, *ts_ms)?;
                return finalize_frame(tpl);
            }
            Self::Drain {
                reconnect_min_ms,
                reconnect_max_ms,
            } => {
                buf.put_u8(header_byte(OP_DRAIN));
                buf.put_u32_le(*reconnect_min_ms);
                buf.put_u32_le(*reconnect_max_ms);
            }
            Self::Pong {
                nonce,
                online_total,
                in_game_total,
                server_flags,
                ch_heads,
            } => {
                if ch_heads.len() > MAX_CHANNELS {
                    return Err(ProtoError::BadProtocol("ch_heads exceeds MAX_CHANNELS"));
                }
                buf.put_u8(header_byte(OP_PONG));
                buf.put_u32_le(*nonce);
                buf.put_u32_le(*online_total);
                buf.put_u32_le(*in_game_total);
                buf.put_u8(*server_flags);
                buf.put_u8(ch_heads.len() as u8);
                for &(ch_id, head) in ch_heads {
                    buf.put_u16_le(ch_id);
                    buf.put_u64_le(head);
                }
            }
            Self::SignalDeliver {
                signal_id,
                from_peer_id,
                from_callsign,
                from_edition,
                kind,
                payload,
                ts_ms,
            } => {
                buf.put_u8(header_byte(OP_SIGNAL));
                buf.put_u64_le(*signal_id);
                buf.put_u64_le(*from_peer_id);
                put_str(&mut buf, from_callsign, MAX_CALLSIGN_BYTES)?;
                buf.put_u8(*from_edition);
                buf.put_u8(*kind as u8);
                put_bytes(&mut buf, payload, MAX_SIGNAL_PAYLOAD_BYTES)?;
                buf.put_u64_le(*ts_ms);
            }
        }
        finalize_frame(buf)
    }

    pub fn decode(input: &[u8]) -> Result<Self, ProtoError> {
        let (opcode, mut r) = parse_header(input)?;
        match opcode {
            OP_WELCOME => {
                let session_id = r.read_u64()?;
                let peer_id = r.read_u64()?;
                let server_epoch = r.read_u64()?;
                let server_ts_ms = r.read_u64()?;
                let head_seq = r.read_u64()?;
                let earliest_seq = r.read_u64()?;
                let inline_count = r.read_u8()?;
                if inline_count > MAX_INLINE_FRAMES {
                    return Err(ProtoError::BadProtocol("inline_count exceeds max"));
                }
                let online_total = r.read_u32()?;
                let in_game_total = r.read_u32()?;
                let heartbeat_s = r.read_u16()?;
                let has_refreshed = r.read_bool()?;
                let refreshed_token = if has_refreshed {
                    Some(r.read_token()?)
                } else {
                    None
                };
                let server_flags = r.read_u8()?;
                let min_client_ver = r.read_u32()?;
                let meta_len = usize::from(r.read_u8()?);
                if meta_len > MAX_CHANNELS {
                    return Err(ProtoError::BadProtocol("channel_meta exceeds MAX_CHANNELS"));
                }
                if r.remaining() < meta_len * 12 {
                    return Err(ProtoError::BadProtocol("truncated channel_meta"));
                }
                let mut channel_meta = Vec::with_capacity(meta_len);
                for _ in 0..meta_len {
                    let channel_id = r.read_u16()?;
                    let ch_head_seq = r.read_u64()?;
                    let slowmode_s = r.read_u16()?;
                    channel_meta.push(ChannelMeta {
                        channel_id,
                        head_seq: ch_head_seq,
                        slowmode_s,
                    });
                }
                let motd = r.read_string(MAX_MOTD_BYTES)?;
                // Forward-compat: unknown trailing bytes allowed ONLY in Welcome & Pong
                Ok(Self::Welcome {
                    session_id,
                    peer_id,
                    server_epoch,
                    server_ts_ms,
                    head_seq,
                    earliest_seq,
                    inline_count,
                    online_total,
                    in_game_total,
                    heartbeat_s,
                    refreshed_token,
                    server_flags,
                    min_client_ver,
                    channel_meta,
                    motd,
                })
            }
            OP_ACK => {
                let ack_kind = AckKind::from_u8(r.read_u8()?)?;
                let ref_id = r.read_u64()?;
                let seq = r.read_u64()?;
                let ts_ms = r.read_u64()?;
                let status = AckStatus::from_u8(r.read_u8()?)?;
                r.ensure_eof()?;
                Ok(Self::Ack {
                    ack_kind,
                    ref_id,
                    seq,
                    ts_ms,
                    status,
                })
            }
            OP_LIVE_MSG => {
                let channel_id = r.read_u16()?;
                let seq = r.read_u64()?;
                let ts_ms = r.read_u64()?;
                let author_id = r.read_u64()?;
                let edition = r.read_u8()?;
                let callsign = r.read_string(MAX_CALLSIGN_BYTES)?;
                let body = r.read_string(MAX_CHAT_BODY_BYTES)?;
                r.ensure_eof()?;
                Ok(Self::LiveMsg {
                    channel_id,
                    seq,
                    ts_ms,
                    author_id,
                    edition,
                    callsign,
                    body,
                })
            }
            OP_DRAIN => {
                let reconnect_min_ms = r.read_u32()?;
                let reconnect_max_ms = r.read_u32()?;
                r.ensure_eof()?;
                Ok(Self::Drain {
                    reconnect_min_ms,
                    reconnect_max_ms,
                })
            }
            OP_PONG => {
                let nonce = r.read_u32()?;
                let online_total = r.read_u32()?;
                let in_game_total = r.read_u32()?;
                let server_flags = r.read_u8()?;
                let heads_len = usize::from(r.read_u8()?);
                if heads_len > MAX_CHANNELS {
                    return Err(ProtoError::BadProtocol("ch_heads exceeds MAX_CHANNELS"));
                }
                if r.remaining() < heads_len * 10 {
                    return Err(ProtoError::BadProtocol("truncated ch_heads"));
                }
                let mut ch_heads = Vec::with_capacity(heads_len);
                for _ in 0..heads_len {
                    let ch_id = r.read_u16()?;
                    let head = r.read_u64()?;
                    ch_heads.push((ch_id, head));
                }
                // Forward-compat: unknown trailing bytes allowed ONLY in Welcome & Pong
                Ok(Self::Pong {
                    nonce,
                    online_total,
                    in_game_total,
                    server_flags,
                    ch_heads,
                })
            }
            OP_SIGNAL => {
                let signal_id = r.read_u64()?;
                let from_peer_id = r.read_u64()?;
                let from_callsign = r.read_string(MAX_CALLSIGN_BYTES)?;
                let from_edition = r.read_u8()?;
                let kind = SignalKind::from_u8(r.read_u8()?)?;
                let payload = r.read_bytes(MAX_SIGNAL_PAYLOAD_BYTES)?;
                let ts_ms = r.read_u64()?;
                r.ensure_eof()?;
                Ok(Self::SignalDeliver {
                    signal_id,
                    from_peer_id,
                    from_callsign,
                    from_edition,
                    kind,
                    payload,
                    ts_ms,
                })
            }
            _ => Err(ProtoError::BadProtocol("unknown server opcode")),
        }
    }
}

/// Encodes `LiveMsg` outside `broadcast_lock` with zeroed 16-byte `seq` (3..11) and `ts_ms` (11..19).
pub fn encode_live_msg_template(
    channel_id: u16,
    author_id: u64,
    edition: u8,
    callsign: &str,
    body: &str,
) -> Result<BytesMut, ProtoError> {
    let mut buf = BytesMut::with_capacity(32 + callsign.len() + body.len());
    buf.put_u8(header_byte(OP_LIVE_MSG));
    buf.put_u16_le(channel_id);
    buf.put_u64_le(0); // seq placeholder at bytes 3..11
    buf.put_u64_le(0); // ts_ms placeholder at bytes 11..19
    buf.put_u64_le(author_id);
    buf.put_u8(edition);
    put_str(&mut buf, callsign, MAX_CALLSIGN_BYTES)?;
    put_str(&mut buf, body, MAX_CHAT_BODY_BYTES)?;
    if buf.len() > MAX_WS_FRAME_BYTES {
        return Err(ProtoError::BadProtocol(
            "LiveMsg exceeds MAX_WS_FRAME_BYTES",
        ));
    }
    Ok(buf)
}

/// Patches 16 bytes (`seq` at 3..11, `ts_ms` at 11..19) inside `broadcast_lock` without reallocation.
pub fn patch_live_msg_seq_ts(buf: &mut [u8], seq: u64, ts_ms: u64) -> Result<(), ProtoError> {
    if buf.len() < 19 || buf[0] != header_byte(OP_LIVE_MSG) {
        return Err(ProtoError::BadProtocol("invalid LiveMsg template buffer"));
    }
    buf[3..11].copy_from_slice(&seq.to_le_bytes());
    buf[11..19].copy_from_slice(&ts_ms.to_le_bytes());
    Ok(())
}
