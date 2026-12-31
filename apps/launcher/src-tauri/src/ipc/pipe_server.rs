use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{PipeMode, ServerOptions};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::task::JoinHandle;

use crate::error::MoLoError;
use crate::ipc::protocol::{
    decode_envelope_bytes, encode_frame, validate_frame_len, IpcEnvelope, IpcMessage, PingPayload,
    PongPayload, IPC_PROTOCOL_VERSION,
};

#[derive(Debug, Clone)]
pub enum PipeServerEvent {
    Incoming(IpcEnvelope),
    Disconnected(String),
}

type PendingPings = Arc<Mutex<HashMap<String, (Instant, oneshot::Sender<(PongPayload, u64)>)>>>;

pub struct PipeSessionHandle {
    write_tx: mpsc::UnboundedSender<Vec<u8>>,
    pending_pings: PendingPings,
    task: Mutex<Option<JoinHandle<()>>>,
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl PipeSessionHandle {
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

        if self.write_tx.send(frame).is_err() {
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
    event_tx: mpsc::UnboundedSender<PipeServerEvent>,
) -> Result<PipeSessionHandle, MoLoError> {
    let server = ServerOptions::new()
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .pipe_mode(PipeMode::Byte)
        .create(&pipe_name)?;

    let (write_tx, mut write_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let pending_pings: PendingPings = Arc::new(Mutex::new(HashMap::new()));
    let pings_for_task = Arc::clone(&pending_pings);

    let handle = tokio::spawn(async move {
        if let Err(err) = server.connect().await {
            let _ = event_tx.send(PipeServerEvent::Disconnected(format!(
                "Pipe connect failed: {err}"
            )));
            return;
        }

        let (mut reader, mut writer) = tokio::io::split(server);

        struct AbortOnDrop(JoinHandle<()>);
        impl Drop for AbortOnDrop {
            fn drop(&mut self) {
                self.0.abort();
            }
        }

        let _writer_guard = AbortOnDrop(tokio::spawn(async move {
            while let Some(frame) = write_rx.recv().await {
                if writer.write_all(&frame).await.is_err() {
                    break;
                }
                if writer.flush().await.is_err() {
                    break;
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
            match decode_envelope_bytes(&body) {
                Ok(env) => {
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
                    let _ = event_tx.send(PipeServerEvent::Incoming(env));
                    if is_shutdown {
                        break "Clean process detach".to_string();
                    }
                }
                Err(err) => break err.to_string(),
            }
        };

        // Fail any in-flight ping immediately instead of waiting for its 3s timeout
        pings_for_task.lock().await.clear();
        let _ = event_tx.send(PipeServerEvent::Disconnected(disconnect_reason));
    });

    Ok(PipeSessionHandle {
        write_tx,
        pending_pings,
        task: Mutex::new(Some(handle)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::protocol::{CoreHelloPayload, ModuleStatusPayload};
    use tokio::net::windows::named_pipe::ClientOptions;

    #[tokio::test]
    async fn loopback_named_pipe_receives_hello_and_round_trips_ping_pong() {
        let pipe_name = format!(r"\\.\pipe\MoLo_Test_{}", uuid::Uuid::new_v4());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let handle = spawn_named_pipe_server(pipe_name.clone(), tx).expect("server spawned");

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

        let ev = tokio::time::timeout(Duration::from_secs(3), rx.recv())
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
        let (tx, mut rx) = mpsc::unbounded_channel();
        let handle = spawn_named_pipe_server(pipe_name.clone(), tx).expect("server spawned");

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
        let _ = rx.try_recv();
        client_task.await.expect("client done");
        handle.shutdown();
    }
}
