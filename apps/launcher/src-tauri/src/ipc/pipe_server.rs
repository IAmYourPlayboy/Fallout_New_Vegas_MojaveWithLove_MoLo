use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::task::JoinHandle;

use crate::config::normalize_windows_path_key;
use crate::error::MoLoError;
use crate::ipc::protocol::{
    decode_any_envelope_bytes, encode_frame, validate_frame_len, DecodedIpcFrame, IpcEnvelope,
    IpcEnvelopeV2, IpcMessage, IpcMessageV2, PingPayload, PongPayload, IPC_PROTOCOL_VERSION,
};

pub const CTRL_QUEUE_CAP: usize = 128;
pub const PLUGIN_QUEUE_CAP: usize = 128;
pub const LOG_QUEUE_CAP: usize = 256;
pub const MAX_FRAMES_PER_FLUSH: usize = 16;

#[derive(Debug, Clone, Default)]
pub struct PipeClientPolicy {
    pub expected_pid: Option<u32>,
    pub expected_exe_path: Option<String>,
}

#[derive(Debug, Clone)]
pub enum PipeServerEvent {
    Incoming(IpcEnvelope),
    IncomingV2(IpcEnvelopeV2),
    Disconnected(String),
}

pub struct PipeEventReceivers {
    pub ctrl_rx: mpsc::Receiver<PipeServerEvent>,
    pub plugin_rx: mpsc::Receiver<PipeServerEvent>,
    pub log_rx: mpsc::Receiver<PipeServerEvent>,
}

type PendingPings = Arc<Mutex<HashMap<String, (Instant, oneshot::Sender<(PongPayload, u64)>)>>>;

pub struct PipeSessionHandle {
    ctrl_tx: mpsc::Sender<Vec<u8>>,
    plugin_tx: mpsc::Sender<Vec<u8>>,
    log_tx: mpsc::Sender<Vec<u8>>,
    pending_pings: PendingPings,
    task: Mutex<Option<JoinHandle<()>>>,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(windows)]
fn create_hardened_pipe_server(pipe_name: &str) -> Result<NamedPipeServer, MoLoError> {
    use std::ffi::c_void;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token = windows::Win32::Foundation::HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| std::io::Error::other(format!("OpenProcessToken failed: {e}")))?;

        let mut needed = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
        let mut buf = vec![0u8; needed as usize];
        let info_res = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            needed,
            &mut needed,
        );
        let _ = CloseHandle(token);
        info_res.map_err(|e| std::io::Error::other(format!("GetTokenInformation failed: {e}")))?;

        let token_user = &*(buf.as_ptr().cast::<TOKEN_USER>());
        let mut sid_pwstr = PWSTR::null();
        ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr)
            .map_err(|e| std::io::Error::other(format!("ConvertSidToStringSidW failed: {e}")))?;
        let sid_string = sid_pwstr.to_string().unwrap_or_default();
        let _ = LocalFree(HLOCAL(sid_pwstr.0.cast::<c_void>()));

        let sddl_wide: Vec<u16> = format!("D:(A;;GA;;;{sid_string})\0")
            .encode_utf16()
            .collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl_wide.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| {
            std::io::Error::other(format!(
                "ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {e}"
            ))
        })?;

        let mut sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };

        let server_res = ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .reject_remote_clients(true)
            .pipe_mode(PipeMode::Byte)
            .create_with_security_attributes_raw(
                pipe_name,
                (&mut sa as *mut SECURITY_ATTRIBUTES).cast(),
            );

        let _ = LocalFree(HLOCAL(sd.0));
        Ok(server_res?)
    }
}

#[cfg(windows)]
fn verify_pipe_client_before_split(server: &NamedPipeServer, policy: &PipeClientPolicy) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Pipes::GetNamedPipeClientProcessId;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };

    if policy.expected_pid.is_none() && policy.expected_exe_path.is_none() {
        return true;
    }

    let mut client_pid = 0u32;
    let raw_handle = HANDLE(server.as_raw_handle());
    let ok = unsafe { GetNamedPipeClientProcessId(raw_handle, &mut client_pid).is_ok() };
    if !ok || client_pid == 0 {
        return false;
    }
    if let Some(exp_pid) = policy.expected_pid {
        if client_pid != exp_pid {
            return false;
        }
    }
    if let Some(ref exp_exe) = policy.expected_exe_path {
        let actual_path = unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, client_pid) else {
                return false;
            };
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let got = QueryFullProcessImageNameW(
                h,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(h);
            if !got || len == 0 {
                return false;
            }
            buf.truncate(len as usize);
            String::from_utf16_lossy(&buf)
        };
        if normalize_windows_path_key(&actual_path) != normalize_windows_path_key(exp_exe) {
            return false;
        }
    }
    true
}

impl PipeSessionHandle {
    pub async fn send_ctrl_frame(&self, frame: Vec<u8>) -> Result<(), MoLoError> {
        self.ctrl_tx
            .send(frame)
            .await
            .map_err(|_| MoLoError::NotConnected)
    }

    pub fn try_send_plugin_frame(&self, frame: Vec<u8>) -> bool {
        self.plugin_tx.try_send(frame).is_ok()
    }

    pub fn try_send_log_frame(&self, frame: Vec<u8>) -> bool {
        self.log_tx.try_send(frame).is_ok()
    }

    pub async fn send_ping(&self, nonce: String) -> Result<(PongPayload, u64), MoLoError> {
        let env = IpcEnvelope {
            v: IPC_PROTOCOL_VERSION,
            ts_ms: now_unix_ms(),
            message: IpcMessage::Ping(PingPayload {
                nonce: nonce.clone(),
                sent_ts_ms: now_unix_ms(),
            }),
        };
        let frame = encode_frame(&env)?;

        let (tx, rx) = oneshot::channel();
        {
            let mut map = self.pending_pings.lock().await;
            map.insert(nonce.clone(), (Instant::now(), tx));
        }

        if self.ctrl_tx.send(frame).await.is_err() {
            let mut map = self.pending_pings.lock().await;
            map.remove(&nonce);
            return Err(MoLoError::NotConnected);
        }

        match tokio::time::timeout(Duration::from_secs(3), rx).await {
            Ok(Ok(res)) => Ok(res),
            Ok(Err(_)) => Err(MoLoError::NotConnected),
            Err(_) => {
                let mut map = self.pending_pings.lock().await;
                map.remove(&nonce);
                Err(MoLoError::HandshakeTimeout(
                    "Timed out waiting for Pong from MoLo.Core".to_string(),
                ))
            }
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut guard) = self.task.try_lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
    }
}

pub fn spawn_named_pipe_server(
    pipe_name: String,
    policy: PipeClientPolicy,
) -> Result<(PipeSessionHandle, PipeEventReceivers), MoLoError> {
    let server = create_hardened_pipe_server(&pipe_name)?;

    let (ctrl_out_tx, mut ctrl_out_rx) = mpsc::channel::<Vec<u8>>(CTRL_QUEUE_CAP);
    let (plugin_out_tx, mut plugin_out_rx) = mpsc::channel::<Vec<u8>>(PLUGIN_QUEUE_CAP);
    let (log_out_tx, mut log_out_rx) = mpsc::channel::<Vec<u8>>(LOG_QUEUE_CAP);

    let (ctrl_in_tx, ctrl_in_rx) = mpsc::channel::<PipeServerEvent>(CTRL_QUEUE_CAP);
    let (plugin_in_tx, plugin_in_rx) = mpsc::channel::<PipeServerEvent>(PLUGIN_QUEUE_CAP);
    let (log_in_tx, log_in_rx) = mpsc::channel::<PipeServerEvent>(LOG_QUEUE_CAP);

    let pending_pings: PendingPings = Arc::new(Mutex::new(HashMap::new()));
    let pings_for_task = Arc::clone(&pending_pings);

    let handle = tokio::spawn(async move {
        // Verify client PID/image and disconnect rogue clients STRICTLY BEFORE tokio::io::split(server)!
        loop {
            if let Err(err) = server.connect().await {
                let _ = ctrl_in_tx
                    .send(PipeServerEvent::Disconnected(format!(
                        "Pipe connect failed: {err}"
                    )))
                    .await;
                return;
            }
            if verify_pipe_client_before_split(&server, &policy) {
                break;
            }
            let _ = server.disconnect();
        }

        let (mut reader, mut writer) = tokio::io::split(server);

        struct AbortOnDrop(JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }

        // Strict priority writer (`biased;` Ctrl > Plugin > Log) with per-flush cap <= 16 frames
        let _writer_guard = AbortOnDrop(tokio::spawn(async move {
            let mut batch: Vec<Vec<u8>> = Vec::with_capacity(MAX_FRAMES_PER_FLUSH);
            loop {
                batch.clear();
                let first = tokio::select! {
                    biased;
                    Some(f) = ctrl_out_rx.recv() => Some(f),
                    Some(f) = plugin_out_rx.recv() => Some(f),
                    Some(f) = log_out_rx.recv() => Some(f),
                    else => None,
                };
                let Some(f0) = first else {
                    break;
                };
                batch.push(f0);

                while batch.len() < MAX_FRAMES_PER_FLUSH {
                    if let Ok(f) = ctrl_out_rx.try_recv() {
                        batch.push(f);
                    } else if let Ok(f) = plugin_out_rx.try_recv() {
                        batch.push(f);
                    } else if let Ok(f) = log_out_rx.try_recv() {
                        batch.push(f);
                    } else {
                        break;
                    }
                }

                for frame in &batch {
                    if writer.write_all(frame).await.is_err() {
                        return;
                    }
                }
                if writer.flush().await.is_err() {
                    return;
                }
            }
        }));

        let disconnect_reason = loop {
            let mut hdr = [0u8; 4];
            if let Err(err) = reader.read_exact(&mut hdr).await {
                break format!("Pipe closed: {err}");
            }
            let len = match validate_frame_len(u32::from_le_bytes(hdr)) {
                Ok(n) => n,
                Err(err) => break err.to_string(),
            };
            let mut body = vec![0u8; len];
            if let Err(err) = reader.read_exact(&mut body).await {
                break format!("Truncated IPC payload: {err}");
            }
            match decode_any_envelope_bytes(&body) {
                Ok(DecodedIpcFrame::V1(env)) => {
                    // Resolve pending_pings IMMEDIATELY before ctrl_in_tx.send().await!
                    if let IpcMessage::Pong(ref pong) = env.message {
                        let entry = {
                            let mut map = pings_for_task.lock().await;
                            map.remove(&pong.nonce)
                        };
                        if let Some((started, tx)) = entry {
                            let rtt_ms = started.elapsed().as_millis() as u64;
                            let _ = tx.send((pong.clone(), rtt_ms));
                        }
                    }
                    let is_shutdown = matches!(env.message, IpcMessage::CoreShutdown(_));
                    match env.message {
                        IpcMessage::LogEvent(_) => {
                            let _ = log_in_tx.try_send(PipeServerEvent::Incoming(env));
                        }
                        _ => {
                            let _ = ctrl_in_tx.send(PipeServerEvent::Incoming(env)).await;
                        }
                    }
                    if is_shutdown {
                        break "Clean process detach".to_string();
                    }
                }
                Ok(DecodedIpcFrame::V2(env)) => {
                    if let IpcMessageV2::CorePong(ref pong) = env.message {
                        let entry = {
                            let mut map = pings_for_task.lock().await;
                            map.remove(&pong.nonce)
                        };
                        if let Some((started, tx)) = entry {
                            let rtt_ms = started.elapsed().as_millis() as u64;
                            let _ = tx.send((pong.clone(), rtt_ms));
                        }
                    }
                    let is_shutdown = matches!(env.message, IpcMessageV2::CoreShutdown(_));
                    match env.message {
                        IpcMessageV2::LogEvent(_) => {
                            let _ = log_in_tx.try_send(PipeServerEvent::IncomingV2(env));
                        }
                        IpcMessageV2::PluginMsg(_) => {
                            let _ = plugin_in_tx.try_send(PipeServerEvent::IncomingV2(env));
                        }
                        _ => {
                            let _ = ctrl_in_tx.send(PipeServerEvent::IncomingV2(env)).await;
                        }
                    }
                    if is_shutdown {
                        break "Clean process detach".to_string();
                    }
                }
                Err(err) => break err.to_string(),
            }
        };

        // Keep plugin_in_tx alive for the duration of the connection so receiver does not close early
        drop(plugin_in_tx);
        pings_for_task.lock().await.clear();
        let _ = ctrl_in_tx
            .send(PipeServerEvent::Disconnected(disconnect_reason))
            .await;
    });

    Ok((
        PipeSessionHandle {
            ctrl_tx: ctrl_out_tx,
            plugin_tx: plugin_out_tx,
            log_tx: log_out_tx,
            pending_pings,
            task: Mutex::new(Some(handle)),
        },
        PipeEventReceivers {
            ctrl_rx: ctrl_in_rx,
            plugin_rx: plugin_in_rx,
            log_rx: log_in_rx,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::{
        decode_envelope_bytes, CoreHelloPayload, LogEventPayload, ModuleStatusPayload,
    };
    use tokio::net::windows::named_pipe::ClientOptions;

    #[tokio::test]
    async fn loopback_named_pipe_receives_hello_and_round_trips_ping_pong() {
        let pipe_name = format!(r"\\.\pipe\MoLo_Test_{}", uuid::Uuid::new_v4());
        let (handle, mut rxs) =
            spawn_named_pipe_server(pipe_name.clone(), PipeClientPolicy::default())
                .expect("server spawned");

        let client_pipe = pipe_name.clone();
        let client_task = tokio::spawn(async move {
            let mut client = ClientOptions::new()
                .open(&client_pipe)
                .expect("client open");
            let hello = IpcEnvelope {
                v: 1,
                ts_ms: 1000,
                message: IpcMessage::CoreHello(CoreHelloPayload {
                    pid: 999,
                    core_version: "0.4.0".into(),
                    edition: "SteamPCR".into(),
                    exe_sha256: "a".repeat(64),
                    is_laa_4gb: false,
                    xnvse_active: false,
                    modules: vec![ModuleStatusPayload {
                        id: "CoreHeartbeat".into(),
                        version: "0.4.0".into(),
                        status: "active".into(),
                    }],
                }),
            };
            let bytes = encode_frame(&hello).expect("encode");
            client.write_all(&bytes).await.expect("write hello");

            let mut hdr = [0u8; 4];
            client.read_exact(&mut hdr).await.expect("read ping hdr");
            let len = u32::from_le_bytes(hdr) as usize;
            let mut body = vec![0u8; len];
            client.read_exact(&mut body).await.expect("read ping body");
            let env = decode_envelope_bytes(&body).expect("decode ping");
            if let IpcMessage::Ping(p) = env.message {
                let pong = IpcEnvelope {
                    v: 1,
                    ts_ms: 1010,
                    message: IpcMessage::Pong(PongPayload {
                        nonce: p.nonce,
                        sent_ts_ms: p.sent_ts_ms,
                        core_uptime_ms: 1234,
                    }),
                };
                let pbytes = encode_frame(&pong).expect("encode pong");
                client.write_all(&pbytes).await.expect("write pong");
            } else {
                panic!("expected Ping");
            }
        });

        let ev = tokio::time::timeout(Duration::from_secs(3), rxs.ctrl_rx.recv())
            .await
            .expect("hello timeout")
            .expect("hello event");
        assert!(matches!(
            ev,
            PipeServerEvent::Incoming(IpcEnvelope {
                message: IpcMessage::CoreHello(_),
                ..
            })
        ));

        let (pong, _rtt_ms) = handle.send_ping("nonce-42".into()).await.expect("pong ok");
        assert_eq!(pong.nonce, "nonce-42");
        assert_eq!(pong.core_uptime_ms, 1234);

        client_task.await.expect("client done");
        handle.shutdown();
    }

    #[tokio::test]
    async fn send_ping_fails_immediately_when_pipe_disconnects() {
        let pipe_name = format!(r"\\.\pipe\MoLo_Test_{}", uuid::Uuid::new_v4());
        let (handle, mut rxs) =
            spawn_named_pipe_server(pipe_name.clone(), PipeClientPolicy::default())
                .expect("server spawned");

        let client_pipe = pipe_name.clone();
        let client_task = tokio::spawn(async move {
            let mut client = ClientOptions::new()
                .open(&client_pipe)
                .expect("client open");
            let mut hdr = [0u8; 4];
            let _ = client.read_exact(&mut hdr).await;
            drop(client);
        });

        tokio::time::sleep(Duration::from_millis(50)).await;
        let started = Instant::now();
        let res = handle.send_ping("drop-me".into()).await;
        let elapsed = started.elapsed();

        assert!(res.is_err());
        assert!(
            elapsed < Duration::from_millis(1000),
            "send_ping waited {:?} instead of failing immediately on disconnect",
            elapsed
        );
        let _ = rxs.ctrl_rx.try_recv();
        client_task.await.expect("client done");
        handle.shutdown();
    }

    #[tokio::test]
    async fn e1_pipe_rogue_client() {
        let pipe_name = format!(r"\\.\pipe\MoLo_Test_E1_{}", uuid::Uuid::new_v4());
        let policy = PipeClientPolicy {
            expected_pid: Some(999_999),
            expected_exe_path: None,
        };
        let (handle, mut rxs) =
            spawn_named_pipe_server(pipe_name.clone(), policy).expect("server spawned");

        // Second pipe instance with same name MUST fail (first_pipe_instance + max_instances(1))
        assert!(ServerOptions::new().create(&pipe_name).is_err());

        // Rogue client (wrong PID) connects -> server disconnects it BEFORE split and keeps accepting!
        let mut rogue = ClientOptions::new().open(&pipe_name).expect("rogue open");
        let mut buf = [0u8; 4];
        let read_res = tokio::time::timeout(Duration::from_secs(2), rogue.read_exact(&mut buf))
            .await
            .expect("rogue must be disconnected promptly");
        assert!(read_res.is_err(), "rogue client must see EOF/broken pipe");
        assert!(
            rxs.ctrl_rx.try_recv().is_err(),
            "server must stay alive in accept loop after rejecting rogue client"
        );
        handle.shutdown();
    }

    #[tokio::test]
    async fn e2_queue_flood_starvation() {
        let pipe_name = format!(r"\\.\pipe\MoLo_Test_E2_{}", uuid::Uuid::new_v4());
        let (handle, mut rxs) =
            spawn_named_pipe_server(pipe_name.clone(), PipeClientPolicy::default())
                .expect("server spawned");

        let client_pipe = pipe_name.clone();
        let client_task = tokio::spawn(async move {
            let mut client = ClientOptions::new()
                .open(&client_pipe)
                .expect("client open");

            // Flood 400 incoming LogEvents without draining log_rx -> reader must NOT block!
            let log_env = IpcEnvelope {
                v: 1,
                ts_ms: 1000,
                message: IpcMessage::LogEvent(LogEventPayload {
                    level: "info".into(),
                    module: "Flood".into(),
                    message: "log spam".into(),
                }),
            };
            let log_frame = encode_frame(&log_env).expect("enc log");
            for _ in 0..400 {
                client.write_all(&log_frame).await.expect("write log");
            }

            // Read first outgoing frame from server: must be Ping (Ctrl priority) even if log frames were queued
            let mut hdr = [0u8; 4];
            client.read_exact(&mut hdr).await.expect("read hdr");
            let len = u32::from_le_bytes(hdr) as usize;
            let mut body = vec![0u8; len];
            client.read_exact(&mut body).await.expect("read body");
            let env = decode_envelope_bytes(&body).expect("dec");
            if let IpcMessage::Ping(p) = env.message {
                let pong = IpcEnvelope {
                    v: 1,
                    ts_ms: 1010,
                    message: IpcMessage::Pong(PongPayload {
                        nonce: p.nonce,
                        sent_ts_ms: p.sent_ts_ms,
                        core_uptime_ms: 55,
                    }),
                };
                client
                    .write_all(&encode_frame(&pong).expect("enc pong"))
                    .await
                    .expect("write pong");
            } else {
                panic!("expected Ctrl Ping ahead of lower-priority frames, got {env:?}");
            }
        });

        let started = Instant::now();
        let (pong, _) = handle
            .send_ping("flood-ping".into())
            .await
            .expect("pong must resolve under log flood");
        assert_eq!(pong.nonce, "flood-ping");
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(rxs.log_rx.try_recv().is_ok());

        client_task.await.expect("client done");
        handle.shutdown();
    }
}
