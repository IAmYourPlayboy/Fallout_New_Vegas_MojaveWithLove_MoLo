use std::io::Read;

use serde::{Deserialize, Serialize};

use crate::error::MoLoError;

pub const MAX_FRAME_BYTES: usize = 1024 * 1024;
pub const IPC_PROTOCOL_VERSION: u32 = 1;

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

pub fn validate_frame_len(len: u32) -> Result<usize, MoLoError> {
    let n = len as usize;
    if n == 0 {
        return Err(MoLoError::InvalidIpcFrame(
            "IPC frame header declares zero length".to_string(),
        ));
    }
    if n > MAX_FRAME_BYTES {
        return Err(MoLoError::InvalidIpcFrame(format!(
            "IPC frame length {n} exceeds maximum {MAX_FRAME_BYTES}"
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
    if body.is_empty() || body.len() > MAX_FRAME_BYTES {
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
                if !matches!(m.status.as_str(), "active" | "disabled" | "failed") {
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

pub fn decode_envelope_bytes(bytes: &[u8]) -> Result<IpcEnvelope, MoLoError> {
    let env: IpcEnvelope = serde_json::from_slice(bytes)
        .map_err(|e| MoLoError::InvalidIpcFrame(format!("malformed IPC JSON: {e}")))?;
    validate_envelope(&env)?;
    Ok(env)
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
}
