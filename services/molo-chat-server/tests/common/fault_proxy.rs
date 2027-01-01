use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

/// Reusable in-process TCP fault-injection proxy for chaos testing TLS/HTTP/WS.
pub struct NetFaultProxy {
    pub listen_addr: SocketAddr,
    pub blackhole_s2c: Arc<AtomicBool>,
    pub blackhole_c2s: Arc<AtomicBool>,
    pub trickle_max_bytes: Arc<AtomicUsize>,
    pub rst_after_s2c_bytes: Arc<AtomicUsize>,
    pub jitter_ms: Arc<AtomicU64>,
    shutdown: Arc<Notify>,
}

impl NetFaultProxy {
    pub async fn start(upstream: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind fault proxy");
        let listen_addr = listener.local_addr().expect("local_addr");
        let blackhole_s2c = Arc::new(AtomicBool::new(false));
        let blackhole_c2s = Arc::new(AtomicBool::new(false));
        let trickle_max_bytes = Arc::new(AtomicUsize::new(0));
        let rst_after_s2c_bytes = Arc::new(AtomicUsize::new(0));
        let jitter_ms = Arc::new(AtomicU64::new(0));
        let shutdown = Arc::new(Notify::new());

        let bh_s2c = Arc::clone(&blackhole_s2c);
        let bh_c2s = Arc::clone(&blackhole_c2s);
        let trickle = Arc::clone(&trickle_max_bytes);
        let rst_s2c = Arc::clone(&rst_after_s2c_bytes);
        let jitter = Arc::clone(&jitter_ms);
        let shut = Arc::clone(&shutdown);

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shut.notified() => break,
                    accepted = listener.accept() => {
                        let Ok((client, _)) = accepted else { break; };
                        let Ok(server) = TcpStream::connect(upstream).await else { continue; };
                        let _ = client.set_nodelay(true);
                        let _ = server.set_nodelay(true);

                        let (mut cr, mut cw) = client.into_split();
                        let (mut sr, mut sw) = server.into_split();

                        let bh_c = Arc::clone(&bh_c2s);
                        let tr_c = Arc::clone(&trickle);
                        let jit_c = Arc::clone(&jitter);
                        let c2s = tokio::spawn(async move {
                            let mut buf = [0u8; 4096];
                            loop {
                                let n = match cr.read(&mut buf).await {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => n,
                                };
                                while bh_c.load(Ordering::Acquire) {
                                    tokio::time::sleep(Duration::from_millis(10)).await;
                                }
                                let j = jit_c.load(Ordering::Acquire);
                                if j > 0 {
                                    tokio::time::sleep(Duration::from_millis(j)).await;
                                }
                                let max_chunk = tr_c.load(Ordering::Acquire);
                                if max_chunk > 0 {
                                    let mut off = 0;
                                    while off < n {
                                        let step = (max_chunk.max(1)).min(n - off);
                                        if sw.write_all(&buf[off..off + step]).await.is_err() {
                                            return;
                                        }
                                        off += step;
                                        tokio::task::yield_now().await;
                                    }
                                } else if sw.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                            let _ = sw.shutdown().await;
                        });

                        let bh_s = Arc::clone(&bh_s2c);
                        let tr_s = Arc::clone(&trickle);
                        let rst = Arc::clone(&rst_s2c);
                        let jit_s = Arc::clone(&jitter);
                        let s2c = tokio::spawn(async move {
                            let mut buf = [0u8; 4096];
                            let mut total_s2c = 0usize;
                            loop {
                                let n = match sr.read(&mut buf).await {
                                    Ok(0) | Err(_) => break,
                                    Ok(n) => n,
                                };
                                while bh_s.load(Ordering::Acquire) {
                                    tokio::time::sleep(Duration::from_millis(10)).await;
                                }
                                let j = jit_s.load(Ordering::Acquire);
                                if j > 0 {
                                    tokio::time::sleep(Duration::from_millis(j)).await;
                                }
                                let rst_limit = rst.load(Ordering::Acquire);
                                if rst_limit > 0 && total_s2c + n >= rst_limit {
                                    let allow = rst_limit.saturating_sub(total_s2c);
                                    if allow > 0 {
                                        let _ = cw.write_all(&buf[..allow]).await;
                                    }
                                    // Trigger hard abortive close
                                    drop(cw);
                                    return;
                                }
                                total_s2c += n;
                                let max_chunk = tr_s.load(Ordering::Acquire);
                                if max_chunk > 0 {
                                    let mut off = 0;
                                    while off < n {
                                        let step = (max_chunk.max(1)).min(n - off);
                                        if cw.write_all(&buf[off..off + step]).await.is_err() {
                                            return;
                                        }
                                        off += step;
                                        tokio::task::yield_now().await;
                                    }
                                } else if cw.write_all(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                            let _ = cw.shutdown().await;
                        });

                        tokio::spawn(async move {
                            let _ = tokio::join!(c2s, s2c);
                        });
                    }
                }
            }
        });

        Self {
            listen_addr,
            blackhole_s2c,
            blackhole_c2s,
            trickle_max_bytes,
            rst_after_s2c_bytes,
            jitter_ms,
            shutdown,
        }
    }
}

impl Drop for NetFaultProxy {
    fn drop(&mut self) {
        self.shutdown.notify_waiters();
    }
}
