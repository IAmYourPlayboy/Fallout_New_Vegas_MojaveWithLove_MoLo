use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChallengeResponse {
    pub challenge_id: u64,
    pub ts_sec: u32,
    pub difficulty: u8,
    pub mac_b64: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenMintRequest {
    pub challenge_id: u64,
    pub ts_sec: u32,
    pub difficulty: u8,
    pub mac_b64: String,
    pub nonce: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenMintResponse {
    pub peer_id: u64,
    pub token_b64: String,
    pub exp: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryMessageDto {
    pub seq: u64,
    pub ts_ms: u64,
    pub author_id: u64,
    pub edition: u8,
    pub callsign: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelMessagesResponse {
    pub server_epoch: u64,
    pub head_seq: u64,
    pub earliest_seq: u64,
    pub gap_dropped: bool,
    pub items: Vec<HistoryMessageDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerEntryDto {
    pub peer_id: u64,
    pub callsign: String,
    pub edition: u8,
    pub in_game: bool,
    pub allow_invites: bool,
    pub location: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceResponse {
    pub server_ts_ms: u64,
    pub online_total: u32,
    pub in_game_total: u32,
    pub page: u32,
    pub items: Vec<PeerEntryDto>,
}
