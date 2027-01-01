#![forbid(unsafe_code)]

pub mod frame;
pub mod rest;
pub mod sanitize;
pub mod token;

use thiserror::Error;

pub const PROTO_VERSION: u8 = 1;
pub const NUM_BUILTIN_CHANNELS: usize = 3;
pub const MAX_CHANNELS: usize = 8;
pub const MAX_INLINE_FRAMES: u8 = 16;

pub const BUILTIN_CHANNELS: [(u16, &str); NUM_BUILTIN_CHANNELS] = [
    (0, "#мохаве-общий"),
    (1, "#моды-и-сборки"),
    (2, "#поиск-компании"),
];

pub const MAX_WS_FRAME_BYTES: usize = 4096;
pub const MAX_WS_MESSAGE_BYTES: usize = 4096;
pub const MAX_CHAT_BODY_CHARS: usize = 280;
pub const MAX_CHAT_BODY_BYTES: usize = 1024;
pub const MAX_SIGNAL_PAYLOAD_BYTES: usize = 512;
pub const MIN_CALLSIGN_CHARS: usize = 2;
pub const MAX_CALLSIGN_CHARS: usize = 24;
pub const MAX_CALLSIGN_BYTES: usize = 96;
pub const MAX_LOCATION_CHARS: usize = 48;
pub const MAX_LOCATION_BYTES: usize = 192;
pub const MAX_MOTD_CHARS: usize = 160;
pub const MAX_MOTD_BYTES: usize = 480;

pub const TOKEN_RAW_LEN: usize = 34;
pub const TOKEN_B64_LEN: usize = 46;
pub const MAX_TOKEN_TTL_SEC: u32 = 30 * 86_400;
pub const TOKEN_REFRESH_WINDOW_SEC: u32 = 7 * 86_400;
pub const CHALLENGE_TTL_SEC: u32 = 60;
pub const MIN_POW_DIFFICULTY: u8 = 18;
pub const MAX_POW_DIFFICULTY: u8 = 24;

pub const SERVER_FLAG_READ_ONLY: u8 = 1 << 0;

pub const CLOSE_DRAIN: u16 = 1001;
pub const CLOSE_BAD_PROTOCOL: u16 = 4400;
pub const CLOSE_TOKEN_EXPIRED: u16 = 4401;
pub const CLOSE_TOKEN_REVOKED: u16 = 4403;
pub const CLOSE_SLOW_CONSUMER: u16 = 4408;
pub const CLOSE_REPLACED_SESSION: u16 = 4409;
pub const CLOSE_UNSUPPORTED_PROTO: u16 = 4426;
pub const CLOSE_RATE_LIMITED: u16 = 4429;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EditionWire {
    Unknown = 0,
    SteamPCR = 1,
    SteamWW = 2,
    Gog = 3,
    Epic = 4,
}

impl EditionWire {
    pub fn from_u8(val: u8) -> Self {
        match val {
            1 => Self::SteamPCR,
            2 => Self::SteamWW,
            3 => Self::Gog,
            4 => Self::Epic,
            _ => Self::Unknown,
        }
    }

    pub fn from_edition_str(s: &str) -> Self {
        match s {
            "SteamPCR" => Self::SteamPCR,
            "SteamWW" => Self::SteamWW,
            "GOG" => Self::Gog,
            "Epic" => Self::Epic,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::SteamPCR => "SteamPCR",
            Self::SteamWW => "SteamWW",
            Self::Gog => "GOG",
            Self::Epic => "Epic",
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtoError {
    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u8),
    #[error("bad protocol frame: {0}")]
    BadProtocol(&'static str),
    #[error("trailing bytes in frame")]
    TrailingBytes,
    #[error("invalid utf-8 in frame")]
    InvalidUtf8,
    #[error("text validation failed: {0}")]
    Sanitize(&'static str),
    #[error("invalid token: {0}")]
    InvalidToken(&'static str),
    #[error("token expired")]
    TokenExpired,
    #[error("invalid challenge or PoW: {0}")]
    InvalidChallenge(&'static str),
}

pub fn peer_discriminator(peer_id: u64) -> u16 {
    ((peer_id ^ (peer_id >> 16) ^ (peer_id >> 32) ^ (peer_id >> 48)) & 0xFFFF) as u16
}

pub fn format_peer_tag(callsign: &str, peer_id: u64) -> String {
    format!("{callsign}#{:04X}", peer_discriminator(peer_id))
}

pub fn is_valid_builtin_channel(channel_id: u16) -> bool {
    (channel_id as usize) < NUM_BUILTIN_CHANNELS
}
