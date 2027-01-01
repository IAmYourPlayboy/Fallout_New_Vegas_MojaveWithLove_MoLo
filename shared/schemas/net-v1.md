# `MoLo Net v1` — Canonical Wire Contract

> Canonical specification for `shared/molo-net-proto` (`v0.3`, Consolidated Giga-Plan `v16`).

## 1. Binary Framing (`Fixed-LE`, Binary WS Frames Only)

- **Byte 0 (Header):** `(version << 6) | (opcode & 0x3F)`, where `version = 1` (`0b01`).
  - Any `version != 1` MUST be rejected with WS close `4426` (`UnsupportedProtoVersion`).
  - Any malformed payload, unknown opcode, or unexpected trailing bytes MUST be rejected with WS close `4400` (`BadProtocol`).
- **Endianness:** All fixed-width integers are Little-Endian (`u8`, `u16`, `u32`, `u64`).
- **Strings & Bytes:** Prefixed with `u16 LE` byte length. Decoders MUST validate the field byte cap and remaining buffer length **before** allocating (`Vec::with_capacity`), then validate UTF-8 and sanitization rules.
- **Forward-Compatibility Trailing Bytes:** Unknown trailing bytes are allowed and ignored **ONLY** in `S -> C Welcome (0x02)` and `S -> C Pong (0x09)`. Every other frame requires exact length match.
- **Global Limits:**
  - `MAX_WS_FRAME_BYTES = 4096`
  - `MAX_WS_MESSAGE_BYTES = 4096`
  - `MAX_CHANNELS = 8` (built-in channels: `0 = #мохаве-общий`, `1 = #моды-и-сборки`, `2 = #поиск-компании`)
  - `MAX_INLINE_FRAMES = 16`
  - `Callsign`: `2..=24` Unicode scalars, `<= 96` UTF-8 bytes, `0` URLs
  - `Location`: `0..=48` Unicode scalars, `<= 192` UTF-8 bytes, `0` URLs
  - `ChatBody`: `1..=280` Unicode scalars, `<= 1024` UTF-8 bytes, `<= 1` URL
  - `Motd`: `0..=160` Unicode scalars, `<= 480` UTF-8 bytes, `<= 1` URL
  - `SignalPayload`: `<= 512` bytes

## 2. Opcodes (`0x01..=0x0A`)

| Opcode | Dir | Name | Fixed-LE Wire Layout (after Byte 0) |
|---|---|---|---|
| `0x01` | C -> S | `Hello` | `proto_v: u8`, `token: [u8; 34]`, `callsign: str`, `edition: u8`, `in_game: u8`, `allow_invites: u8`, `location: str`, `channel_id: u16`, `last_applied_seq: u64` |
| `0x02` | S -> C | `Welcome` | `session_id: u64`, `peer_id: u64`, `server_epoch: u64`, `server_ts_ms: u64`, `head_seq: u64`, `earliest_seq: u64`, `inline_count: u8`, `online_total: u32`, `in_game_total: u32`, `heartbeat_s: u16`, `has_refreshed: u8`, `[refreshed_token: [u8; 34]]`, `server_flags: u8`, `min_client_ver: u32`, `meta_len: u8`, `meta_len * (channel_id: u16, head_seq: u64, slowmode_s: u16)`, `motd: str`, `[trailing ignored]` |
| `0x03` | C -> S | `SendMsg` | `channel_id: u16`, `client_msg_id: u64`, `body: str` |
| `0x04` | S -> C | `Ack` | `ack_kind: u8`, `ref_id: u64`, `seq: u64`, `ts_ms: u64`, `status: u8` |
| `0x05` | S -> C | `LiveMsg` | `channel_id: u16`, `seq: u64` (bytes `3..11`), `ts_ms: u64` (bytes `11..19`), `author_id: u64`, `edition: u8`, `callsign: str`, `body: str` |
| `0x06` | C -> S | `SetActivity` | `req_id: u64`, `callsign: str`, `edition: u8`, `in_game: u8`, `allow_invites: u8`, `location: str`, `active_channel_id: u16` |
| `0x07` | S -> C | `Drain` | `reconnect_min_ms: u32`, `reconnect_max_ms: u32` |
| `0x08` | C -> S | `Ping` | `nonce: u32` |
| `0x09` | S -> C | `Pong` | `nonce: u32`, `online_total: u32`, `in_game_total: u32`, `server_flags: u8`, `heads_len: u8`, `heads_len * (channel_id: u16, head_seq: u64)`, `[trailing ignored]` |
| `0x0A` | C -> S | `SignalSend` | `signal_id: u64`, `target_peer_id: u64`, `kind: u8`, `payload: bytes` |
| `0x0A` | S -> C | `SignalDeliver` | `signal_id: u64`, `from_peer_id: u64`, `from_callsign: str`, `from_edition: u8`, `kind: u8`, `payload: bytes`, `ts_ms: u64` |

### `Ack` Kind & Status Codes
- `ack_kind`: `0 = Chat`, `1 = Signal`, `2 = ActivityOrSwitch`
- `status`: `0 = Ok`, `1 = Dedup`, `2 = RateLimited`, `3 = Rejected`, `4 = ReadOnlyOrDraining`, `5 = TargetOffline`, `6 = InvitesDisabled`, `7 = Muted`

### Peer Discriminator `#XXXX`
```text
disc = ((peer_id ^ (peer_id >> 16) ^ (peer_id >> 32) ^ (peer_id >> 48)) & 0xFFFF) as u16
```

## 3. Binary Auth Token (`34 B`) & PoW Challenge

- **Token Layout (`34 B`):** `[ver: u8 = 1][peer_id: u64 LE != 0][issued_at: u32 LE][exp: u32 LE][kid: u8][mac: [u8; 16]]`
- `mac = HMAC-SHA256(key[kid], bytes[0..18])[0..16]` (constant-time verification).
- `MAX_TOKEN_TTL_SEC = 2_592_000` (30 days), auto-refresh threshold `< 604_800` (7 days) or non-primary `kid`.
- HTTP `Authorization: Bearer <46-char Base64URL without padding>`.
- **PoW Challenge:** `mac = HMAC-SHA256(key[primary], b"molo-pow-v1:" || challenge_id LE || ts_sec LE || difficulty)[0..16]`, `CHALLENGE_TTL_SEC = 60`, `difficulty in 18..=24`.
- **PoW Solution:** `SHA-256(b"molo-pow-sol-v1:" || challenge_id LE || ts_sec LE || difficulty || mac || nonce LE)` has `>= difficulty` leading zero bits.

## 4. REST Endpoints (`HTTPS :443`)

1. `GET /v1/challenge` -> `ChallengeResponse`
2. `POST /v1/token` -> `TokenMintRequest` -> `TokenMintResponse`
3. `GET /v1/channels/{id}/messages?limit=50 | ?after={seq}&limit=50 | ?before={seq}&limit=50` (Bearer) -> `ChannelMessagesResponse`
4. `GET /v1/presence?page={u32}&limit={1..=30}&in_game={0|1}` (Bearer) -> `PresenceResponse`

## 5. WS Close Codes
- `1001` Drain (`GoingAway`)
- `4400` BadProtocol
- `4401` TokenExpired
- `4403` TokenRevoked
- `4408` SlowConsumer
- `4409` ReplacedByNewSession
- `4426` UnsupportedProtoVersion
- `4429` RateLimited
