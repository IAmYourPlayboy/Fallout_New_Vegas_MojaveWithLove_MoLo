use std::io::Read;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::MoLoError;
use crate::launcher::bootstrap::{
    BridgeCapabilities, CoreFaultPayload, SaveEventPayload, VfsStatusPayload,
};

pub const MAX_FRAME_BYTES: usize = 1024 * 1024; // 1 MiB (v1 compat)
pub const MAX_IPC_V1_COMPAT_FRAME_BYTES: usize = 1024 * 1024;
pub const MAX_IPC_FRAME_BYTES: usize = 262_144; // 256 KiB (v2 canonical)
pub const MAX_PLUGIN_FRAME_BYTES: usize = 65_536; // 64 KiB (plugin.msg cap)
pub const IPC_PROTOCOL_VERSION: u32 = 1;
pub const IPC_PROTOCOL_VERSION_V2: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModuleStatusPayload {
    pub id: String,
    pub version: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreHelloPayload {
    pub pid: u32,
    pub core_version: String,
    pub edition: String,
    pub exe_sha256: String,
    pub is_laa_4gb: bool,
    pub xnvse_active: bool,
    pub modules: Vec<ModuleStatusPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeartbeatPayload {
    pub uptime_ms: u64,
    pub active_modules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEventPayload {
    pub level: String,
    pub module: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PingPayload {
    pub nonce: String,
    pub sent_ts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PongPayload {
    pub nonce: String,
    pub sent_ts_ms: u64,
    pub core_uptime_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreShutdownPayload {
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum IpcMessage {
    CoreHello(CoreHelloPayload),
    Heartbeat(HeartbeatPayload),
    LogEvent(LogEventPayload),
    Ping(PingPayload),
    Pong(PongPayload),
    CoreShutdown(CoreShutdownPayload),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcEnvelope {
    pub v: u32,
    pub ts_ms: u64,
    #[serde(flatten)]
    pub message: IpcMessage,
}

// --- IPC v2 canonical types (13 types, 256 KiB frame cap, 64 KiB plugin.msg cap) ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IpcKind {
    Query,
    Command,
    Reply,
    Event,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcLimitsPayload {
    pub max_frame_bytes: u32,
    pub max_plugin_frame_bytes: u32,
}

impl Default for IpcLimitsPayload {
    fn default() -> Self {
        Self {
            max_frame_bytes: MAX_IPC_FRAME_BYTES as u32,
            max_plugin_frame_bytes: MAX_PLUGIN_FRAME_BYTES as u32,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoreHelloV2Payload {
    pub pid: u32,
    pub core_version: String,
    pub edition: String,
    pub exe_sha256: String,
    pub is_laa_4gb: bool,
    pub vfs_mode: String,
    pub launch_path: String,
    pub phase1_duration_ms: u32,
    pub vfs_rules_count: u32,
    pub capabilities: BridgeCapabilities,
    pub modules: Vec<ModuleStatusPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherWelcomePayload {
    pub negotiated_ipc_version: u32,
    pub profile_id: String,
    pub log_level: String,
    pub enabled_modules: Vec<String>,
    pub enabled_capabilities: Vec<String>,
    pub limits: IpcLimitsPayload,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilitiesChangedPayload {
    pub capabilities: BridgeCapabilities,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameActivityPayload {
    pub in_game: bool,
    #[serde(default)]
    pub location_utf8: Option<String>,
    #[serde(default)]
    pub player_name_utf8: Option<String>,
    #[serde(default)]
    pub level: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginMsgPayload {
    pub plugin_id: String,
    pub sub_type: String,
    pub data: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum IpcMessageV2 {
    #[serde(rename = "core.hello")]
    CoreHello(CoreHelloV2Payload),
    #[serde(rename = "launcher.welcome")]
    LauncherWelcome(LauncherWelcomePayload),
    #[serde(rename = "core.capabilities_changed")]
    CapabilitiesChanged(CapabilitiesChangedPayload),
    #[serde(rename = "core.ping")]
    CorePing(PingPayload),
    #[serde(rename = "core.pong")]
    CorePong(PongPayload),
    #[serde(rename = "core.shutdown")]
    CoreShutdown(CoreShutdownPayload),
    #[serde(rename = "log.event")]
    LogEvent(LogEventPayload),
    #[serde(rename = "module.status_changed")]
    ModuleStatusChanged(CoreFaultPayload),
    #[serde(rename = "core.fault")]
    CoreFault(CoreFaultPayload),
    #[serde(rename = "vfs.status")]
    VfsStatus(VfsStatusPayload),
    #[serde(rename = "save.event")]
    SaveEvent(SaveEventPayload),
    #[serde(rename = "game.activity")]
    GameActivity(GameActivityPayload),
    #[serde(rename = "plugin.msg")]
    PluginMsg(PluginMsgPayload),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcEnvelopeV2 {
    pub v: u32,
    pub kind: IpcKind,
    pub id: u64,
    pub ok: bool,
    pub error: Option<String>,
    pub ts_ms: u64,
    #[serde(flatten)]
    pub message: IpcMessageV2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedIpcFrame {
    V1(IpcEnvelope),
    V2(IpcEnvelopeV2),
}

pub fn negotiate_ipc_version(min_v: u32, max_v: u32) -> Result<u32, MoLoError> {
    if min_v > max_v || max_v < IPC_PROTOCOL_VERSION || min_v > IPC_PROTOCOL_VERSION_V2 {
        return Err(MoLoError::InvalidIpcFrame(format!(
            "incompatible IPC version range [{min_v}..={max_v}]"
        )));
    }
    Ok(max_v.min(IPC_PROTOCOL_VERSION_V2))
}

pub fn validate_frame_len(len: u32) -> Result<usize, MoLoError> {
    let n = len as usize;
    if n == 0 {
        return Err(MoLoError::InvalidIpcFrame(
            "IPC frame header declares zero length".to_string(),
        ));
    }
    if n > MAX_IPC_V1_COMPAT_FRAME_BYTES {
        return Err(MoLoError::InvalidIpcFrame(format!(
            "IPC frame length {n} exceeds maximum {MAX_IPC_V1_COMPAT_FRAME_BYTES}"
        )));
    }
    Ok(n)
}

pub fn encode_frame(envelope: &IpcEnvelope) -> Result<Vec<u8>, MoLoError> {
    if envelope.v != IPC_PROTOCOL_VERSION {
        return Err(MoLoError::InvalidIpcFrame(format!(
            "unsupported IPC version {}",
            envelope.v
        )));
    }
    let body = serde_json::to_vec(envelope)?;
    if body.is_empty() || body.len() > MAX_IPC_V1_COMPAT_FRAME_BYTES {
        return Err(MoLoError::InvalidIpcFrame(format!(
            "encoded IPC payload length {} out of bounds",
            body.len()
        )));
    }
    let len = u32::try_from(body.len())
        .map_err(|_| MoLoError::InvalidIpcFrame("frame length overflow".to_string()))?;
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

pub fn encode_v2_frame(envelope: &IpcEnvelopeV2) -> Result<Vec<u8>, MoLoError> {
    validate_envelope_v2(envelope)?;
    let body = serde_json::to_vec(envelope)?;
    if body.is_empty() || body.len() > MAX_IPC_FRAME_BYTES {
        return Err(MoLoError::InvalidIpcFrame(format!(
            "encoded IPC v2 payload length {} exceeds {}",
            body.len(),
            MAX_IPC_FRAME_BYTES
        )));
    }
    if matches!(envelope.message, IpcMessageV2::PluginMsg(_)) && body.len() > MAX_PLUGIN_FRAME_BYTES
    {
        return Err(MoLoError::InvalidIpcFrame(format!(
            "plugin.msg frame length {} exceeds {}",
            body.len(),
            MAX_PLUGIN_FRAME_BYTES
        )));
    }
    let len = u32::try_from(body.len())
        .map_err(|_| MoLoError::InvalidIpcFrame("frame length overflow".to_string()))?;
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_envelope(env: &IpcEnvelope) -> Result<(), MoLoError> {
    if env.v != IPC_PROTOCOL_VERSION {
        return Err(MoLoError::InvalidIpcFrame(format!(
            "unsupported IPC version {}",
            env.v
        )));
    }
    match &env.message {
        IpcMessage::CoreHello(h) => {
            if h.pid == 0 {
                return Err(MoLoError::InvalidIpcFrame(
                    "CoreHello pid must be >= 1".to_string(),
                ));
            }
            if !matches!(
                h.edition.as_str(),
                "SteamPCR" | "SteamWW" | "GOG" | "Epic" | "Unknown"
            ) {
                return Err(MoLoError::InvalidIpcFrame(format!(
                    "CoreHello invalid edition: {}",
                    h.edition
                )));
            }
            if !is_valid_sha256_hex(&h.exe_sha256) {
                return Err(MoLoError::InvalidIpcFrame(
                    "CoreHello exe_sha256 must be 64 lowercase hex chars".to_string(),
                ));
            }
            for m in &h.modules {
                if !matches!(
                    m.status.as_str(),
                    "active" | "disabled" | "failed" | "quarantined" | "budget_exceeded"
                ) {
                    return Err(MoLoError::InvalidIpcFrame(format!(
                        "CoreHello invalid module status: {}",
                        m.status
                    )));
                }
            }
        }
        IpcMessage::LogEvent(l) => {
            if !matches!(l.level.as_str(), "debug" | "info" | "warn" | "error") {
                return Err(MoLoError::InvalidIpcFrame(format!(
                    "LogEvent invalid level: {}",
                    l.level
                )));
            }
        }
        IpcMessage::Ping(p) => {
            if p.nonce.is_empty() {
                return Err(MoLoError::InvalidIpcFrame(
                    "Ping nonce must be non-empty".to_string(),
                ));
            }
        }
        IpcMessage::Pong(p) => {
            if p.nonce.is_empty() {
                return Err(MoLoError::InvalidIpcFrame(
                    "Pong nonce must be non-empty".to_string(),
                ));
            }
        }
        IpcMessage::Heartbeat(_) | IpcMessage::CoreShutdown(_) => {}
    }
    Ok(())
}

fn validate_envelope_v2(env: &IpcEnvelopeV2) -> Result<(), MoLoError> {
    if env.v != IPC_PROTOCOL_VERSION_V2 {
        return Err(MoLoError::InvalidIpcFrame(format!(
            "unsupported IPC v2 version {}",
            env.v
        )));
    }
    match &env.message {
        IpcMessageV2::CoreHello(h) => {
            if h.pid == 0 {
                return Err(MoLoError::InvalidIpcFrame(
                    "core.hello pid must be >= 1".to_string(),
                ));
            }
            if !is_valid_sha256_hex(&h.exe_sha256) {
                return Err(MoLoError::InvalidIpcFrame(
                    "core.hello exe_sha256 must be 64 lowercase hex chars".to_string(),
                ));
            }
        }
        IpcMessageV2::LogEvent(l) => {
            if !matches!(l.level.as_str(), "debug" | "info" | "warn" | "error") {
                return Err(MoLoError::InvalidIpcFrame(format!(
                    "log.event invalid level: {}",
                    l.level
                )));
            }
        }
        IpcMessageV2::CorePing(p) if p.nonce.is_empty() => {
            return Err(MoLoError::InvalidIpcFrame(
                "core.ping nonce must be non-empty".to_string(),
            ));
        }
        IpcMessageV2::CorePong(p) if p.nonce.is_empty() => {
            return Err(MoLoError::InvalidIpcFrame(
                "core.pong nonce must be non-empty".to_string(),
            ));
        }
        IpcMessageV2::PluginMsg(p) => {
            if p.plugin_id.trim().is_empty() {
                return Err(MoLoError::InvalidIpcFrame(
                    "plugin.msg plugin_id must be non-empty".to_string(),
                ));
            }
            if p.sub_type.trim().is_empty() {
                return Err(MoLoError::InvalidIpcFrame(
                    "plugin.msg sub_type must be non-empty".to_string(),
                ));
            }
            if !p.data.is_object() {
                return Err(MoLoError::InvalidIpcFrame(
                    "plugin.msg data must be a JSON object".to_string(),
                ));
            }
        }
        IpcMessageV2::SaveEvent(s)
            if s.path_utf8.is_empty()
                || !matches!(s.event_kind.as_str(), "saved" | "loaded" | "renamed")
                || !matches!(s.source.as_str(), "xnvse" | "vfs_ntclose") =>
        {
            return Err(MoLoError::InvalidIpcFrame(
                "save.event has invalid fields".to_string(),
            ));
        }
        IpcMessageV2::ModuleStatusChanged(m) | IpcMessageV2::CoreFault(m)
            if m.module_id.is_empty()
                || !matches!(
                    m.status.as_str(),
                    "active" | "disabled" | "failed" | "quarantined" | "budget_exceeded"
                ) =>
        {
            return Err(MoLoError::InvalidIpcFrame(
                "module status/fault has invalid fields".to_string(),
            ));
        }
        _ => {}
    }
    Ok(())
}

pub fn decode_envelope_bytes(bytes: &[u8]) -> Result<IpcEnvelope, MoLoError> {
    let env: IpcEnvelope = serde_json::from_slice(bytes)
        .map_err(|e| MoLoError::InvalidIpcFrame(format!("malformed IPC JSON: {e}")))?;
    validate_envelope(&env)?;
    Ok(env)
}

pub fn decode_any_envelope_bytes(bytes: &[u8]) -> Result<DecodedIpcFrame, MoLoError> {
    #[derive(Deserialize)]
    struct VersionPeek {
        v: u32,
    }
    let peek: VersionPeek = serde_json::from_slice(bytes)
        .map_err(|e| MoLoError::InvalidIpcFrame(format!("malformed IPC JSON: {e}")))?;
    match peek.v {
        IPC_PROTOCOL_VERSION => {
            if bytes.len() > MAX_IPC_V1_COMPAT_FRAME_BYTES {
                return Err(MoLoError::InvalidIpcFrame(
                    "IPC v1 frame exceeds 1 MiB".to_string(),
                ));
            }
            Ok(DecodedIpcFrame::V1(decode_envelope_bytes(bytes)?))
        }
        IPC_PROTOCOL_VERSION_V2 => {
            if bytes.len() > MAX_IPC_FRAME_BYTES {
                return Err(MoLoError::InvalidIpcFrame(format!(
                    "IPC v2 frame length {} exceeds {}",
                    bytes.len(),
                    MAX_IPC_FRAME_BYTES
                )));
            }
            let env: IpcEnvelopeV2 = serde_json::from_slice(bytes)
                .map_err(|e| MoLoError::InvalidIpcFrame(format!("malformed IPC v2 JSON: {e}")))?;
            validate_envelope_v2(&env)?;
            if matches!(env.message, IpcMessageV2::PluginMsg(_))
                && bytes.len() > MAX_PLUGIN_FRAME_BYTES
            {
                return Err(MoLoError::InvalidIpcFrame(format!(
                    "plugin.msg frame length {} exceeds {}",
                    bytes.len(),
                    MAX_PLUGIN_FRAME_BYTES
                )));
            }
            Ok(DecodedIpcFrame::V2(env))
        }
        other => Err(MoLoError::InvalidIpcFrame(format!(
            "unsupported IPC version {other}"
        ))),
    }
}

pub fn decode_frame_from_reader<R: Read>(reader: &mut R) -> Result<IpcEnvelope, MoLoError> {
    let mut hdr = [0u8; 4];
    reader
        .read_exact(&mut hdr)
        .map_err(|e| MoLoError::InvalidIpcFrame(format!("truncated frame header: {e}")))?;
    let len = validate_frame_len(u32::from_le_bytes(hdr))?;
    let mut body = vec![0u8; len];
    reader
        .read_exact(&mut body)
        .map_err(|e| MoLoError::InvalidIpcFrame(format!("truncated frame payload: {e}")))?;
    decode_envelope_bytes(&body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn round_trips_all_six_ipc_v1_messages() {
        let messages = vec![
            IpcMessage::CoreHello(CoreHelloPayload {
                pid: 4242,
                core_version: "0.1.0".into(),
                edition: "SteamPCR".into(),
                exe_sha256: "a".repeat(64),
                is_laa_4gb: false,
                xnvse_active: false,
                modules: vec![ModuleStatusPayload {
                    id: "CoreHeartbeat".into(),
                    version: "0.1.0".into(),
                    status: "active".into(),
                }],
            }),
            IpcMessage::Heartbeat(HeartbeatPayload {
                uptime_ms: 2000,
                active_modules: vec!["CoreHeartbeat".into()],
            }),
            IpcMessage::LogEvent(LogEventPayload {
                level: "info".into(),
                module: "MoLo.Core".into(),
                message: "hello".into(),
            }),
            IpcMessage::Ping(PingPayload {
                nonce: "n1".into(),
                sent_ts_ms: 100,
            }),
            IpcMessage::Pong(PongPayload {
                nonce: "n1".into(),
                sent_ts_ms: 100,
                core_uptime_ms: 2500,
            }),
            IpcMessage::CoreShutdown(CoreShutdownPayload {
                reason: "process_detach".into(),
            }),
        ];

        for msg in messages {
            let env = IpcEnvelope {
                v: 1,
                ts_ms: 1735671600000,
                message: msg,
            };
            let bytes = encode_frame(&env).expect("encode ok");
            let mut cursor = Cursor::new(bytes);
            let decoded = decode_frame_from_reader(&mut cursor).expect("decode ok");
            assert_eq!(decoded, env);
        }
    }

    #[test]
    fn rejects_zero_oversized_and_truncated_frames() {
        let mut zero = Cursor::new(0u32.to_le_bytes().to_vec());
        assert!(matches!(
            decode_frame_from_reader(&mut zero),
            Err(MoLoError::InvalidIpcFrame(_))
        ));

        let over_len = (MAX_FRAME_BYTES as u32) + 1;
        let mut over = Cursor::new(over_len.to_le_bytes().to_vec());
        assert!(matches!(
            decode_frame_from_reader(&mut over),
            Err(MoLoError::InvalidIpcFrame(_))
        ));

        let mut trunc_bytes = 50u32.to_le_bytes().to_vec();
        trunc_bytes.extend_from_slice(b"{\"v\":1");
        let mut trunc = Cursor::new(trunc_bytes);
        assert!(matches!(
            decode_frame_from_reader(&mut trunc),
            Err(MoLoError::InvalidIpcFrame(_))
        ));
    }

    #[test]
    fn rejects_invalid_ipc_v1_schema_fields() {
        let bad_pid = IpcEnvelope {
            v: 1,
            ts_ms: 100,
            message: IpcMessage::CoreHello(CoreHelloPayload {
                pid: 0,
                core_version: "0.1.0".into(),
                edition: "SteamPCR".into(),
                exe_sha256: "a".repeat(64),
                is_laa_4gb: false,
                xnvse_active: false,
                modules: vec![],
            }),
        };
        let bytes = serde_json::to_vec(&bad_pid).expect("ser");
        assert!(matches!(
            decode_envelope_bytes(&bytes),
            Err(MoLoError::InvalidIpcFrame(_))
        ));

        let bad_hash = IpcEnvelope {
            v: 1,
            ts_ms: 100,
            message: IpcMessage::CoreHello(CoreHelloPayload {
                pid: 123,
                core_version: "0.1.0".into(),
                edition: "SteamPCR".into(),
                exe_sha256: "not-hex".into(),
                is_laa_4gb: false,
                xnvse_active: false,
                modules: vec![],
            }),
        };
        let bytes2 = serde_json::to_vec(&bad_hash).expect("ser");
        assert!(matches!(
            decode_envelope_bytes(&bytes2),
            Err(MoLoError::InvalidIpcFrame(_))
        ));

        let bad_level = IpcEnvelope {
            v: 1,
            ts_ms: 100,
            message: IpcMessage::LogEvent(LogEventPayload {
                level: "verbose".into(),
                module: "MoLo.Core".into(),
                message: "hi".into(),
            }),
        };
        let bytes3 = serde_json::to_vec(&bad_level).expect("ser");
        assert!(matches!(
            decode_envelope_bytes(&bytes3),
            Err(MoLoError::InvalidIpcFrame(_))
        ));
    }

    #[test]
    fn e3_ipc_v2_validation() {
        assert_eq!(negotiate_ipc_version(1, 2).expect("neg"), 2);
        assert_eq!(negotiate_ipc_version(1, 1).expect("neg v1"), 1);
        assert!(negotiate_ipc_version(3, 4).is_err());

        // Round-trip all 13 canonical v2 message types
        let all_13 = vec![
            IpcMessageV2::CoreHello(CoreHelloV2Payload {
                pid: 100,
                core_version: "0.4.0".into(),
                edition: "SteamPCR".into(),
                exe_sha256: "b".repeat(64),
                is_laa_4gb: false,
                vfs_mode: "active".into(),
                launch_path: "direct".into(),
                phase1_duration_ms: 12,
                vfs_rules_count: 4,
                capabilities: BridgeCapabilities {
                    phase2_ready: false,
                    xnvse_active: false,
                    main_loop_tick: false,
                    vfs_active: true,
                },
                modules: vec![],
            }),
            IpcMessageV2::LauncherWelcome(LauncherWelcomePayload {
                negotiated_ipc_version: 2,
                profile_id: "default".into(),
                log_level: "info".into(),
                enabled_modules: vec!["CoreHeartbeat".into()],
                enabled_capabilities: vec!["log".into()],
                limits: IpcLimitsPayload::default(),
            }),
            IpcMessageV2::CapabilitiesChanged(CapabilitiesChangedPayload {
                capabilities: BridgeCapabilities {
                    phase2_ready: true,
                    xnvse_active: false,
                    main_loop_tick: false,
                    vfs_active: true,
                },
                reason: "phase2_ready".into(),
            }),
            IpcMessageV2::CorePing(PingPayload {
                nonce: "p1".into(),
                sent_ts_ms: 1000,
            }),
            IpcMessageV2::CorePong(PongPayload {
                nonce: "p1".into(),
                sent_ts_ms: 1000,
                core_uptime_ms: 500,
            }),
            IpcMessageV2::CoreShutdown(CoreShutdownPayload {
                reason: "exit_game".into(),
            }),
            IpcMessageV2::LogEvent(LogEventPayload {
                level: "info".into(),
                module: "MoLo.Core".into(),
                message: "ok".into(),
            }),
            IpcMessageV2::ModuleStatusChanged(CoreFaultPayload {
                module_id: "hello_molo_plugin".into(),
                status: "active".into(),
                seh_code: None,
                dump_path: None,
                detail: "loaded".into(),
            }),
            IpcMessageV2::CoreFault(CoreFaultPayload {
                module_id: "hello_molo_plugin".into(),
                status: "quarantined".into(),
                seh_code: Some("0xC0000005".into()),
                dump_path: Some(r"C:\dumps\molo-fault-hello_molo_plugin-1.dmp".into()),
                detail: "3 faults".into(),
            }),
            IpcMessageV2::VfsStatus(VfsStatusPayload {
                vfs_mode: "active".into(),
                vfs_hits: 42,
                vfs_cow_count: 1,
                vfs_whiteouts: 0,
                vfs_passthrough_count: 1000,
                recent_events: vec![],
            }),
            IpcMessageV2::SaveEvent(SaveEventPayload {
                event_kind: "saved".into(),
                path_utf8: r"D:\Документы\My Games\FalloutNV\Saves\Save1.fos".into(),
                source: "vfs_ntclose".into(),
            }),
            IpcMessageV2::GameActivity(GameActivityPayload {
                in_game: true,
                location_utf8: Some("Гудспрингс".into()),
                player_name_utf8: Some("Курьер".into()),
                level: Some(5),
            }),
            IpcMessageV2::PluginMsg(PluginMsgPayload {
                plugin_id: "hello_molo_plugin".into(),
                sub_type: "ping".into(),
                data: serde_json::json!({"seq": 1}),
            }),
        ];
        assert_eq!(all_13.len(), 13);

        for (idx, msg) in all_13.into_iter().enumerate() {
            let env = IpcEnvelopeV2 {
                v: 2,
                kind: IpcKind::Event,
                id: idx as u64 + 1,
                ok: true,
                error: None,
                ts_ms: 1_700_000_000_000,
                message: msg,
            };
            let frame = encode_v2_frame(&env).expect("encode v2 ok");
            let decoded = decode_any_envelope_bytes(&frame[4..]).expect("decode v2 ok");
            assert_eq!(decoded, DecodedIpcFrame::V2(env));
        }

        // Reject plugin.msg with plugin_id: null or empty
        let null_pid = br#"{"v":2,"kind":"event","type":"plugin.msg","id":1,"ok":true,"error":null,"ts_ms":1,"payload":{"plugin_id":null,"sub_type":"x","data":{}}}"#;
        assert!(decode_any_envelope_bytes(null_pid).is_err());

        // Reject plugin.msg > 65_536 B
        let huge_plugin = IpcEnvelopeV2 {
            v: 2,
            kind: IpcKind::Event,
            id: 2,
            ok: true,
            error: None,
            ts_ms: 1,
            message: IpcMessageV2::PluginMsg(PluginMsgPayload {
                plugin_id: "mod_a".into(),
                sub_type: "big".into(),
                data: serde_json::json!({"blob": "x".repeat(MAX_PLUGIN_FRAME_BYTES)}),
            }),
        };
        assert!(encode_v2_frame(&huge_plugin).is_err());

        // Reject v2 frame > 262_144 B, but accept v1 compat frame of 500_000 B!
        let over_v2 = format!(
            r#"{{"v":2,"kind":"event","type":"log.event","id":3,"ok":true,"error":null,"ts_ms":1,"payload":{{"level":"info","module":"M","message":"{}"}}}}"#,
            "a".repeat(MAX_IPC_FRAME_BYTES)
        );
        assert!(decode_any_envelope_bytes(over_v2.as_bytes()).is_err());

        let v1_500k = IpcEnvelope {
            v: 1,
            ts_ms: 1,
            message: IpcMessage::LogEvent(LogEventPayload {
                level: "info".into(),
                module: "Compat".into(),
                message: "a".repeat(500_000),
            }),
        };
        let v1_bytes = serde_json::to_vec(&v1_500k).expect("ser v1");
        assert!(
            v1_bytes.len() > MAX_IPC_FRAME_BYTES && v1_bytes.len() < MAX_IPC_V1_COMPAT_FRAME_BYTES
        );
        assert!(matches!(
            decode_any_envelope_bytes(&v1_bytes),
            Ok(DecodedIpcFrame::V1(_))
        ));
    }
}
