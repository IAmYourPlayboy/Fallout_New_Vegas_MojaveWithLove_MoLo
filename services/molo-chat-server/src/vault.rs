use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex as StdMutex};
use std::thread::{self, JoinHandle};

use bytes::Bytes;
use http_body_util::Full;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use molo_net_proto::rest::HistoryMessageDto;
use molo_net_proto::NUM_BUILTIN_CHANNELS;
use rusqlite::{params, Connection, OpenFlags};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Notify, Semaphore};

pub const VAULT_CHANNEL_CAP: usize = 1024;
pub const READ_POOL_SIZE: usize = 4;
const RAM_SEED_PER_CHANNEL: usize = 256;
const DIRTY_SHUTDOWN_SEQ_JUMP: u64 = 10_000;

#[derive(Debug, Clone)]
pub struct VaultRecord {
    pub channel_id: u16,
    pub seq: u64,
    pub ts_ms: u64,
    pub author_id: u64,
    pub edition: u8,
    pub callsign: String,
    pub body: String,
}

#[derive(Debug)]
#[cfg_attr(not(unix), allow(dead_code))]
pub enum VaultCmd {
    AppendMessage(VaultRecord),
    PutMeta { key: String, val: String },
    PutRevocation { peer_id: u64, expires_at: u64 },
    PutIpBan { cidr: String, expires_at: u64 },
    DeleteIpBan { cidr: String },
    PutMute { peer_id: u64, expires_at: u64 },
    DeleteMute { peer_id: u64 },
    PruneExpired { now_sec: u64, max_msgs_per_ch: u64 },
    CheckpointPassive,
    ShutdownAndFlush,
}

#[derive(Debug, Clone)]
pub struct VaultBootstrapState {
    pub server_epoch: u64,
    pub initial_head_seq: [u64; NUM_BUILTIN_CHANNELS],
    pub initial_earliest_seq: [u64; NUM_BUILTIN_CHANNELS],
    pub slowmode_s: [u16; NUM_BUILTIN_CHANNELS],
    pub motd: String,
    pub revocations: HashMap<u64, u64>,
    pub ip_bans: HashMap<String, u64>,
    pub mutes: HashMap<u64, u64>,
    pub ram_seed_messages: [Vec<HistoryMessageDto>; NUM_BUILTIN_CHANNELS],
}

#[derive(Debug, Clone, Default)]
pub struct MetricsSnapshot {
    pub active_conns: u64,
    pub online_total: u32,
    pub in_game_total: u32,
    pub degraded_enospc: bool,
    pub draining: bool,
    pub writer_alive: bool,
    pub cert_expiry_ts: i64,
    pub lock_wait_buckets: [u64; 6],
    pub lock_wait_sum_us: u64,
    pub lock_wait_count: u64,
}

pub struct VaultHandle {
    pub tx: mpsc::Sender<VaultCmd>,
    pub degraded_enospc: Arc<AtomicBool>,
    pub writer_alive: Arc<AtomicBool>,
    pub degraded_notify: Arc<Notify>,
    shutdown_flag: Arc<AtomicBool>,
    park_state: Arc<(StdMutex<bool>, Condvar)>,
    ro_pool: Arc<StdMutex<Vec<Connection>>>,
    ro_sem: Arc<Semaphore>,
    writer_join: StdMutex<Option<JoinHandle<()>>>,
    #[cfg(test)]
    pub inject_enospc: Arc<AtomicBool>,
}

fn init_schema_and_pragmas(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA cache_size = -4096;
        PRAGMA wal_autocheckpoint = 1000;
        PRAGMA journal_size_limit = 67108864;
        PRAGMA busy_timeout = 2000;

        CREATE TABLE IF NOT EXISTS meta (
            key TEXT PRIMARY KEY,
            val TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            channel_id INTEGER NOT NULL,
            seq INTEGER NOT NULL,
            ts_ms INTEGER NOT NULL,
            author_id INTEGER NOT NULL,
            edition INTEGER NOT NULL,
            callsign TEXT NOT NULL,
            body TEXT NOT NULL,
            UNIQUE(channel_id, seq)
        );
        CREATE INDEX IF NOT EXISTS idx_messages_ch_seq ON messages(channel_id, seq);
        CREATE TABLE IF NOT EXISTS revocations (
            peer_id INTEGER PRIMARY KEY,
            expires_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS ip_bans (
            cidr TEXT PRIMARY KEY,
            expires_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS mutes (
            peer_id INTEGER PRIMARY KEY,
            expires_at INTEGER NOT NULL
        );
        ",
    )
    .map_err(|e| format!("sqlite schema init failed: {e}"))
}

fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>, String> {
    let mut stmt = conn
        .prepare("SELECT val FROM meta WHERE key = ?1")
        .map_err(|e| format!("prepare get_meta failed: {e}"))?;
    let mut rows = stmt
        .query(params![key])
        .map_err(|e| format!("query get_meta failed: {e}"))?;
    if let Some(row) = rows
        .next()
        .map_err(|e| format!("next get_meta failed: {e}"))?
    {
        let v: String = row
            .get(0)
            .map_err(|e| format!("read meta val failed: {e}"))?;
        Ok(Some(v))
    } else {
        Ok(None)
    }
}

fn put_meta(conn: &Connection, key: &str, val: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta(key, val) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET val = excluded.val",
        params![key, val],
    )?;
    Ok(())
}

fn csprng_nonzero_u64() -> u64 {
    loop {
        let v: u64 = rand::random();
        if v != 0 {
            return v;
        }
    }
}

fn load_bootstrap_state(conn: &Connection) -> Result<VaultBootstrapState, String> {
    let prev_clean = get_meta(conn, "clean_shutdown")?;
    let dirty_restart = matches!(prev_clean.as_deref(), Some("0"));

    let mut server_epoch = match get_meta(conn, "server_epoch")?
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&v| v != 0)
    {
        Some(v) => v,
        None => csprng_nonzero_u64(),
    };
    if dirty_restart {
        server_epoch = server_epoch.wrapping_add(1);
        if server_epoch == 0 {
            server_epoch = 1;
        }
    }

    let mut initial_head_seq = [0u64; NUM_BUILTIN_CHANNELS];
    let mut initial_earliest_seq = [0u64; NUM_BUILTIN_CHANNELS];
    let mut slowmode_s = [0u16; NUM_BUILTIN_CHANNELS];
    let mut ram_seed_messages: [Vec<HistoryMessageDto>; NUM_BUILTIN_CHANNELS] =
        std::array::from_fn(|_| Vec::new());

    for ch in 0..NUM_BUILTIN_CHANNELS {
        let (min_seq, max_seq): (Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT MIN(seq), MAX(seq) FROM messages WHERE channel_id = ?1",
                params![ch as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|e| format!("query min/max seq failed: {e}"))?;
        let db_max = max_seq.map(|v| v.max(0) as u64).unwrap_or(0);
        let db_min = min_seq.map(|v| v.max(0) as u64).unwrap_or(0);
        initial_head_seq[ch] = if dirty_restart {
            db_max.saturating_add(DIRTY_SHUTDOWN_SEQ_JUMP)
        } else {
            db_max
        };
        initial_earliest_seq[ch] = db_min;

        if let Some(sm) =
            get_meta(conn, &format!("slowmode_ch_{ch}"))?.and_then(|s| s.parse::<u16>().ok())
        {
            slowmode_s[ch] = sm;
        }

        let mut stmt = conn
            .prepare(
                "SELECT seq, ts_ms, author_id, edition, callsign, body
                 FROM messages WHERE channel_id = ?1
                 ORDER BY seq DESC LIMIT ?2",
            )
            .map_err(|e| format!("prepare seed failed: {e}"))?;
        let rows = stmt
            .query_map(params![ch as i64, RAM_SEED_PER_CHANNEL as i64], |r| {
                Ok(HistoryMessageDto {
                    seq: r.get::<_, i64>(0)?.max(0) as u64,
                    ts_ms: r.get::<_, i64>(1)?.max(0) as u64,
                    author_id: r.get::<_, i64>(2)? as u64,
                    edition: r.get::<_, i64>(3)?.clamp(0, 255) as u8,
                    callsign: r.get(4)?,
                    body: r.get(5)?,
                })
            })
            .map_err(|e| format!("query seed failed: {e}"))?;
        let mut items = Vec::new();
        for item in rows {
            items.push(item.map_err(|e| format!("seed row failed: {e}"))?);
        }
        items.reverse();
        ram_seed_messages[ch] = items;
    }

    let motd = get_meta(conn, "motd")?.unwrap_or_default();

    let mut revocations = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT peer_id, expires_at FROM revocations")
            .map_err(|e| format!("prepare revocations failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get::<_, i64>(1)?.max(0) as u64,
                ))
            })
            .map_err(|e| format!("query revocations failed: {e}"))?;
        for r in rows {
            let (pid, exp) = r.map_err(|e| format!("revocation row failed: {e}"))?;
            revocations.insert(pid, exp);
        }
    }

    let mut ip_bans = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT cidr, expires_at FROM ip_bans")
            .map_err(|e| format!("prepare ip_bans failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u64))
            })
            .map_err(|e| format!("query ip_bans failed: {e}"))?;
        for r in rows {
            let (cidr, exp) = r.map_err(|e| format!("ip_ban row failed: {e}"))?;
            ip_bans.insert(cidr, exp);
        }
    }

    let mut mutes = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT peer_id, expires_at FROM mutes")
            .map_err(|e| format!("prepare mutes failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    r.get::<_, i64>(1)?.max(0) as u64,
                ))
            })
            .map_err(|e| format!("query mutes failed: {e}"))?;
        for r in rows {
            let (pid, exp) = r.map_err(|e| format!("mute row failed: {e}"))?;
            mutes.insert(pid, exp);
        }
    }

    // Commit clean_shutdown = 0 and current server_epoch strictly BEFORE accept()
    put_meta(conn, "server_epoch", &server_epoch.to_string())
        .map_err(|e| format!("commit server_epoch failed: {e}"))?;
    put_meta(conn, "clean_shutdown", "0")
        .map_err(|e| format!("commit clean_shutdown=0 failed: {e}"))?;

    Ok(VaultBootstrapState {
        server_epoch,
        initial_head_seq,
        initial_earliest_seq,
        slowmode_s,
        motd,
        revocations,
        ip_bans,
        mutes,
        ram_seed_messages,
    })
}

fn execute_vault_cmd(
    conn: &Connection,
    cmd: VaultCmd,
    #[cfg(test)] inject_enospc: &AtomicBool,
) -> Result<bool, rusqlite::Error> {
    #[cfg(test)]
    if inject_enospc.load(Ordering::Acquire) {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code: rusqlite::ErrorCode::DiskFull,
                extended_code: 13,
            },
            Some("injected SQLITE_FULL".to_string()),
        ));
    }

    match cmd {
        VaultCmd::AppendMessage(rec) => {
            conn.execute(
                "INSERT OR IGNORE INTO messages(channel_id, seq, ts_ms, author_id, edition, callsign, body)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    i64::from(rec.channel_id),
                    rec.seq as i64,
                    rec.ts_ms as i64,
                    rec.author_id as i64,
                    i64::from(rec.edition),
                    rec.callsign,
                    rec.body
                ],
            )?;
            Ok(false)
        }
        VaultCmd::PutMeta { key, val } => {
            put_meta(conn, &key, &val)?;
            Ok(false)
        }
        VaultCmd::PutRevocation {
            peer_id,
            expires_at,
        } => {
            conn.execute(
                "INSERT INTO revocations(peer_id, expires_at) VALUES (?1, ?2)
                 ON CONFLICT(peer_id) DO UPDATE SET expires_at = excluded.expires_at",
                params![peer_id as i64, expires_at as i64],
            )?;
            Ok(false)
        }
        VaultCmd::PutIpBan { cidr, expires_at } => {
            conn.execute(
                "INSERT INTO ip_bans(cidr, expires_at) VALUES (?1, ?2)
                 ON CONFLICT(cidr) DO UPDATE SET expires_at = excluded.expires_at",
                params![cidr, expires_at as i64],
            )?;
            Ok(false)
        }
        VaultCmd::DeleteIpBan { cidr } => {
            conn.execute("DELETE FROM ip_bans WHERE cidr = ?1", params![cidr])?;
            Ok(false)
        }
        VaultCmd::PutMute {
            peer_id,
            expires_at,
        } => {
            conn.execute(
                "INSERT INTO mutes(peer_id, expires_at) VALUES (?1, ?2)
                 ON CONFLICT(peer_id) DO UPDATE SET expires_at = excluded.expires_at",
                params![peer_id as i64, expires_at as i64],
            )?;
            Ok(false)
        }
        VaultCmd::DeleteMute { peer_id } => {
            conn.execute(
                "DELETE FROM mutes WHERE peer_id = ?1",
                params![peer_id as i64],
            )?;
            Ok(false)
        }
        VaultCmd::PruneExpired {
            now_sec,
            max_msgs_per_ch,
        } => {
            for ch in 0..NUM_BUILTIN_CHANNELS {
                let max_seq: Option<i64> = conn.query_row(
                    "SELECT MAX(seq) FROM messages WHERE channel_id = ?1",
                    params![ch as i64],
                    |r| r.get(0),
                )?;
                if let Some(m) = max_seq.map(|v| v.max(0) as u64) {
                    if m > max_msgs_per_ch {
                        let cutoff = m - max_msgs_per_ch;
                        loop {
                            // Standard SQLite subquery (bundled SQLite has no DELETE ... LIMIT)
                            let deleted = conn.execute(
                                "DELETE FROM messages WHERE id IN (
                                    SELECT id FROM messages WHERE channel_id = ?1 AND seq <= ?2
                                    ORDER BY seq ASC LIMIT 500
                                )",
                                params![ch as i64, cutoff as i64],
                            )?;
                            if deleted < 500 {
                                break;
                            }
                        }
                    }
                }
            }
            for table in ["revocations", "ip_bans", "mutes"] {
                let sql = format!(
                    "DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} WHERE expires_at <= ?1 LIMIT 500)"
                );
                loop {
                    let deleted = conn.execute(&sql, params![now_sec as i64])?;
                    if deleted < 500 {
                        break;
                    }
                }
            }
            Ok(false)
        }
        VaultCmd::CheckpointPassive => {
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
            Ok(false)
        }
        VaultCmd::ShutdownAndFlush => Ok(true),
    }
}

fn is_storage_fatal_sqlite_err(err: &rusqlite::Error) -> bool {
    match err {
        rusqlite::Error::SqliteFailure(ffi, _) => matches!(
            ffi.code,
            rusqlite::ErrorCode::DiskFull
                | rusqlite::ErrorCode::SystemIoFailure
                | rusqlite::ErrorCode::ReadOnly
                | rusqlite::ErrorCode::CannotOpen
                | rusqlite::ErrorCode::DatabaseCorrupt
                | rusqlite::ErrorCode::NotADatabase
        ),
        _ => false,
    }
}

fn ensure_parent_dir(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("create vault dir failed: {e}"))?;
    }
    Ok(())
}

impl VaultHandle {
    pub fn open(db_path: &Path) -> Result<(Self, VaultBootstrapState), String> {
        ensure_parent_dir(db_path)?;
        let writer_conn =
            Connection::open(db_path).map_err(|e| format!("open writer sqlite failed: {e}"))?;
        init_schema_and_pragmas(&writer_conn)?;
        let boot = load_bootstrap_state(&writer_conn)?;

        let mut ro_conns = Vec::with_capacity(READ_POOL_SIZE);
        for _ in 0..READ_POOL_SIZE {
            let ro = Connection::open_with_flags(
                db_path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )
            .map_err(|e| format!("open read-only sqlite failed: {e}"))?;
            ro.execute_batch(
                "PRAGMA query_only = ON; PRAGMA cache_size = -1024; PRAGMA busy_timeout = 2000;",
            )
            .map_err(|e| format!("ro pragma failed: {e}"))?;
            ro_conns.push(ro);
        }

        let (tx, mut rx) = mpsc::channel::<VaultCmd>(VAULT_CHANNEL_CAP);
        let degraded_enospc = Arc::new(AtomicBool::new(false));
        let writer_alive = Arc::new(AtomicBool::new(true));
        let degraded_notify = Arc::new(Notify::new());
        let shutdown_flag = Arc::new(AtomicBool::new(false));
        let park_state = Arc::new((StdMutex::new(false), Condvar::new()));
        #[cfg(test)]
        let inject_enospc = Arc::new(AtomicBool::new(false));

        let deg_bg = Arc::clone(&degraded_enospc);
        let alive_bg = Arc::clone(&writer_alive);
        let notify_bg = Arc::clone(&degraded_notify);
        let shut_bg = Arc::clone(&shutdown_flag);
        let park_bg = Arc::clone(&park_state);
        #[cfg(test)]
        let inject_bg = Arc::clone(&inject_enospc);

        let join = thread::Builder::new()
            .name("molo-vault-writer".to_string())
            .spawn(move || {
                let mut clean_flush_requested = false;
                let mut hit_enospc = false;

                while let Some(cmd) = rx.blocking_recv() {
                    match execute_vault_cmd(
                        &writer_conn,
                        cmd,
                        #[cfg(test)]
                        &inject_bg,
                    ) {
                        Ok(true) => {
                            clean_flush_requested = true;
                            break;
                        }
                        Ok(false) => {}
                        Err(e) if is_storage_fatal_sqlite_err(&e) => {
                            hit_enospc = true;
                            deg_bg.store(true, Ordering::Release);
                            notify_bg.notify_waiters();
                            break;
                        }
                        Err(_) => {
                            // Non-storage SQLite error (e.g. constraint/busy) must not latch permanent ENOSPC
                        }
                    }
                }

                // Drain remaining buffered messages on normal shutdown
                if !hit_enospc && (clean_flush_requested || !shut_bg.load(Ordering::Acquire)) {
                    while let Ok(rem) = rx.try_recv() {
                        if matches!(rem, VaultCmd::ShutdownAndFlush) {
                            continue;
                        }
                        if execute_vault_cmd(
                            &writer_conn,
                            rem,
                            #[cfg(test)]
                            &inject_bg,
                        )
                        .is_err()
                        {
                            hit_enospc = true;
                            deg_bg.store(true, Ordering::Release);
                            notify_bg.notify_waiters();
                            break;
                        }
                    }
                }

                if hit_enospc {
                    // If shutdown already requested, exit immediately WITHOUT TRUNCATE / clean_shutdown=1
                    if !shut_bg.load(Ordering::Acquire) {
                        let (mu, cvar) = &*park_bg;
                        if let Ok(mut guard) = mu.lock() {
                            while !*guard && !shut_bg.load(Ordering::Acquire) {
                                guard = match cvar.wait(guard) {
                                    Ok(g) => g,
                                    Err(poisoned) => poisoned.into_inner(),
                                };
                            }
                        }
                    }
                } else {
                    let _ = writer_conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
                    let _ = put_meta(&writer_conn, "clean_shutdown", "1");
                }

                alive_bg.store(false, Ordering::Release);
            })
            .map_err(|e| format!("spawn vault writer thread failed: {e}"))?;

        Ok((
            Self {
                tx,
                degraded_enospc,
                writer_alive,
                degraded_notify,
                shutdown_flag,
                park_state,
                ro_pool: Arc::new(StdMutex::new(ro_conns)),
                ro_sem: Arc::new(Semaphore::new(READ_POOL_SIZE)),
                writer_join: StdMutex::new(Some(join)),
                #[cfg(test)]
                inject_enospc,
            },
            boot,
        ))
    }

    async fn run_ro_query<F, T>(&self, f: F) -> Result<T, String>
    where
        F: FnOnce(&Connection) -> Result<T, String> + Send + 'static,
        T: Send + 'static,
    {
        let _permit = self
            .ro_sem
            .acquire()
            .await
            .map_err(|_| "ro semaphore closed".to_string())?;
        let pool = Arc::clone(&self.ro_pool);
        tokio::task::spawn_blocking(move || {
            let conn = {
                let mut guard = pool
                    .lock()
                    .map_err(|_| "ro pool mutex poisoned".to_string())?;
                guard
                    .pop()
                    .ok_or_else(|| "ro pool unexpectedly empty".to_string())?
            };
            let res = f(&conn);
            if let Ok(mut guard) = pool.lock() {
                guard.push(conn);
            }
            res
        })
        .await
        .map_err(|e| format!("ro query join error: {e}"))?
    }

    pub async fn query_messages_tail(
        &self,
        channel_id: u16,
        limit: usize,
    ) -> Result<Vec<HistoryMessageDto>, String> {
        let lim = limit.clamp(1, 50) as i64;
        self.run_ro_query(move |conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT seq, ts_ms, author_id, edition, callsign, body
                     FROM messages WHERE channel_id = ?1
                     ORDER BY seq DESC LIMIT ?2",
                )
                .map_err(|e| format!("prepare tail failed: {e}"))?;
            let rows = stmt
                .query_map(params![i64::from(channel_id), lim], |r| {
                    Ok(HistoryMessageDto {
                        seq: r.get::<_, i64>(0)?.max(0) as u64,
                        ts_ms: r.get::<_, i64>(1)?.max(0) as u64,
                        author_id: r.get::<_, i64>(2)? as u64,
                        edition: r.get::<_, i64>(3)?.clamp(0, 255) as u8,
                        callsign: r.get(4)?,
                        body: r.get(5)?,
                    })
                })
                .map_err(|e| format!("query tail failed: {e}"))?;
            let mut items = Vec::new();
            for row in rows {
                items.push(row.map_err(|e| format!("row tail failed: {e}"))?);
            }
            items.reverse();
            Ok(items)
        })
        .await
    }

    pub async fn query_messages_after(
        &self,
        channel_id: u16,
        after_seq: u64,
        limit: usize,
        latest_window: bool,
    ) -> Result<Vec<HistoryMessageDto>, String> {
        let lim = limit.clamp(1, 50) as i64;
        let sql = if latest_window {
            "SELECT seq, ts_ms, author_id, edition, callsign, body
             FROM messages WHERE channel_id = ?1 AND seq > ?2
             ORDER BY seq DESC LIMIT ?3"
        } else {
            "SELECT seq, ts_ms, author_id, edition, callsign, body
             FROM messages WHERE channel_id = ?1 AND seq > ?2
             ORDER BY seq ASC LIMIT ?3"
        };
        self.run_ro_query(move |conn| {
            let mut stmt = conn
                .prepare(sql)
                .map_err(|e| format!("prepare after failed: {e}"))?;
            let rows = stmt
                .query_map(params![i64::from(channel_id), after_seq as i64, lim], |r| {
                    Ok(HistoryMessageDto {
                        seq: r.get::<_, i64>(0)?.max(0) as u64,
                        ts_ms: r.get::<_, i64>(1)?.max(0) as u64,
                        author_id: r.get::<_, i64>(2)? as u64,
                        edition: r.get::<_, i64>(3)?.clamp(0, 255) as u8,
                        callsign: r.get(4)?,
                        body: r.get(5)?,
                    })
                })
                .map_err(|e| format!("query after failed: {e}"))?;
            let mut items = Vec::new();
            for row in rows {
                items.push(row.map_err(|e| format!("row after failed: {e}"))?);
            }
            if latest_window {
                items.reverse();
            }
            Ok(items)
        })
        .await
    }

    pub async fn query_messages_before(
        &self,
        channel_id: u16,
        before_seq: u64,
        limit: usize,
    ) -> Result<Vec<HistoryMessageDto>, String> {
        let lim = limit.clamp(1, 50) as i64;
        self.run_ro_query(move |conn| {
            let mut stmt = conn
                .prepare(
                    "SELECT seq, ts_ms, author_id, edition, callsign, body
                     FROM messages WHERE channel_id = ?1 AND seq < ?2
                     ORDER BY seq DESC LIMIT ?3",
                )
                .map_err(|e| format!("prepare before failed: {e}"))?;
            let rows = stmt
                .query_map(
                    params![i64::from(channel_id), before_seq as i64, lim],
                    |r| {
                        Ok(HistoryMessageDto {
                            seq: r.get::<_, i64>(0)?.max(0) as u64,
                            ts_ms: r.get::<_, i64>(1)?.max(0) as u64,
                            author_id: r.get::<_, i64>(2)? as u64,
                            edition: r.get::<_, i64>(3)?.clamp(0, 255) as u8,
                            callsign: r.get(4)?,
                            body: r.get(5)?,
                        })
                    },
                )
                .map_err(|e| format!("query before failed: {e}"))?;
            let mut items = Vec::new();
            for row in rows {
                items.push(row.map_err(|e| format!("row before failed: {e}"))?);
            }
            items.reverse();
            Ok(items)
        })
        .await
    }

    pub fn notify_enospc_from_closed(&self) {
        self.degraded_enospc.store(true, Ordering::Release);
        self.degraded_notify.notify_waiters();
    }

    /// Zero-TOCTOU graceful shutdown: closes read-only pool, wakes any parked ENOSPC writer,
    /// drains buffered writes on healthy shutdown, and joins writer off the async executor.
    pub async fn shutdown_graceful(&self) {
        if let Ok(mut pool) = self.ro_pool.lock() {
            pool.clear();
        }

        // Unconditionally raise shutdown_flag & wake Condvar BEFORE checking degraded_enospc
        self.shutdown_flag.store(true, Ordering::Release);
        {
            let (mu, cvar) = &*self.park_state;
            if let Ok(mut woken) = mu.lock() {
                *woken = true;
                cvar.notify_all();
            }
        }

        if !self.degraded_enospc.load(Ordering::Acquire) {
            let notified = self.degraded_notify.notified();
            tokio::pin!(notified);
            tokio::select! {
                _ = self.tx.send(VaultCmd::ShutdownAndFlush) => {}
                _ = &mut notified => {}
            }
        }

        let handle = self.writer_join.lock().ok().and_then(|mut g| g.take());
        if let Some(jh) = handle {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = jh.join();
            })
            .await;
        }
    }
}

pub fn render_prometheus_metrics(m: &MetricsSnapshot) -> String {
    let le_labels = ["100", "250", "500", "1000", "5000", "+Inf"];
    let mut out = String::with_capacity(512);
    out.push_str("# TYPE molo_active_conns gauge\n");
    out.push_str(&format!("molo_active_conns {}\n", m.active_conns));
    out.push_str("# TYPE molo_online_total gauge\n");
    out.push_str(&format!("molo_online_total {}\n", m.online_total));
    out.push_str("# TYPE molo_in_game_total gauge\n");
    out.push_str(&format!("molo_in_game_total {}\n", m.in_game_total));
    out.push_str("# TYPE molo_degraded_enospc gauge\n");
    out.push_str(&format!(
        "molo_degraded_enospc {}\n",
        u8::from(m.degraded_enospc)
    ));
    out.push_str("# TYPE molo_cert_expiry_ts gauge\n");
    out.push_str(&format!("molo_cert_expiry_ts {}\n", m.cert_expiry_ts));
    out.push_str("# TYPE molo_broadcast_lock_wait_us histogram\n");
    let mut cum = 0u64;
    for (idx, le) in le_labels.iter().enumerate() {
        cum = cum.saturating_add(m.lock_wait_buckets[idx]);
        out.push_str(&format!(
            "molo_broadcast_lock_wait_us_bucket{{le=\"{le}\"}} {cum}\n"
        ));
    }
    out.push_str(&format!(
        "molo_broadcast_lock_wait_us_sum {}\n",
        m.lock_wait_sum_us
    ));
    out.push_str(&format!(
        "molo_broadcast_lock_wait_us_count {}\n",
        m.lock_wait_count
    ));
    out
}

pub async fn serve_health_metrics(
    bind_addr: SocketAddr,
    metrics_fn: Arc<dyn Fn() -> MetricsSnapshot + Send + Sync>,
    shutdown: Arc<Notify>,
) -> Result<SocketAddr, String> {
    let listener = TcpListener::bind(bind_addr)
        .await
        .map_err(|e| format!("bind health/metrics {bind_addr} failed: {e}"))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| format!("local_addr failed: {e}"))?;

    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = shutdown.notified() => break,
                accepted = listener.accept() => {
                    let Ok((stream, _)) = accepted else {
                        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                        continue;
                    };
                    let mf = Arc::clone(&metrics_fn);
                    tokio::spawn(async move {
                        let io = TokioIo::new(stream);
                        let svc = service_fn(move |req: Request<hyper::body::Incoming>| {
                            let snap = mf();
                            async move {
                                let resp = match (req.method(), req.uri().path()) {
                                    (&Method::GET, "/healthz") => {
                                        let healthy = !snap.degraded_enospc
                                            && !snap.draining
                                            && snap.writer_alive;
                                        let status = if healthy {
                                            StatusCode::OK
                                        } else {
                                            StatusCode::SERVICE_UNAVAILABLE
                                        };
                                        let body = if healthy { "ok\n" } else { "degraded\n" };
                                        Response::builder()
                                            .status(status)
                                            .header("content-type", "text/plain; charset=utf-8")
                                            .body(Full::new(Bytes::from_static(body.as_bytes())))
                                    }
                                    (&Method::GET, "/metrics") => {
                                        let txt = render_prometheus_metrics(&snap);
                                        Response::builder()
                                            .status(StatusCode::OK)
                                            .header("content-type", "text/plain; version=0.0.4")
                                            .body(Full::new(Bytes::from(txt)))
                                    }
                                    _ => Response::builder()
                                        .status(StatusCode::NOT_FOUND)
                                        .body(Full::new(Bytes::from_static(b"not found\n"))),
                                };
                                Ok::<_, hyper::Error>(resp.unwrap_or_else(|_| {
                                    Response::new(Full::new(Bytes::from_static(b"err\n")))
                                }))
                            }
                        });
                        let _ = http1::Builder::new()
                            .timer(TokioTimer::new())
                            .header_read_timeout(std::time::Duration::from_secs(5))
                            .keep_alive(false)
                            .serve_connection(io, svc)
                            .await;
                    });
                }
            }
        }
    });

    Ok(local_addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn clean_shutdown_drains_zero_loss_and_dirty_restart_bumps_epoch_and_seq_by_10000() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("molo.sqlite");
        let (v1, boot1) = VaultHandle::open(&db).expect("open 1");
        assert_ne!(boot1.server_epoch, 0);
        assert_eq!(boot1.initial_head_seq, [0, 0, 0]);

        for seq in 1..=25u64 {
            v1.tx
                .send(VaultCmd::AppendMessage(VaultRecord {
                    channel_id: 0,
                    seq,
                    ts_ms: 1000 + seq,
                    author_id: 7,
                    edition: 1,
                    callsign: "Курьер".into(),
                    body: format!("msg {seq}"),
                }))
                .await
                .expect("send");
        }
        v1.shutdown_graceful().await;

        let (v2, boot2) = VaultHandle::open(&db).expect("open 2");
        assert_eq!(boot2.server_epoch, boot1.server_epoch);
        assert_eq!(boot2.initial_head_seq[0], 25);
        let tail = v2.query_messages_tail(0, 50).await.expect("tail");
        assert_eq!(tail.len(), 25);

        // Simulate ENOSPC -> writer parks alive, then SIGTERM exits cleanly leaving clean_shutdown = 0
        v2.inject_enospc.store(true, Ordering::Release);
        v2.tx
            .send(VaultCmd::AppendMessage(VaultRecord {
                channel_id: 0,
                seq: 26,
                ts_ms: 2000,
                author_id: 7,
                edition: 1,
                callsign: "Курьер".into(),
                body: "enospc trigger".into(),
            }))
            .await
            .expect("send");
        v2.degraded_notify.notified().await;
        assert!(v2.degraded_enospc.load(Ordering::Acquire));
        assert!(v2.writer_alive.load(Ordering::Acquire));
        v2.shutdown_graceful().await;

        let (v3, boot3) = VaultHandle::open(&db).expect("open 3");
        assert_eq!(boot3.server_epoch, boot2.server_epoch.wrapping_add(1));
        assert_eq!(boot3.initial_head_seq[0], 10_025);
        assert_eq!(boot3.initial_head_seq[1], 10_000);
        v3.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn batched_subquery_pruning_deletes_oldest_messages_without_limit_extension() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("prune.sqlite");
        let (v, _) = VaultHandle::open(&db).expect("open");
        for seq in 1..=30u64 {
            v.tx.send(VaultCmd::AppendMessage(VaultRecord {
                channel_id: 1,
                seq,
                ts_ms: seq,
                author_id: 1,
                edition: 1,
                callsign: "Курьер".into(),
                body: format!("m{seq}"),
            }))
            .await
            .expect("send");
        }
        v.tx.send(VaultCmd::PruneExpired {
            now_sec: 100,
            max_msgs_per_ch: 10,
        })
        .await
        .expect("prune");
        v.shutdown_graceful().await;

        let (v2, boot2) = VaultHandle::open(&db).expect("reopen");
        assert_eq!(boot2.initial_head_seq[1], 30);
        assert_eq!(boot2.initial_earliest_seq[1], 21);
        let items = v2.query_messages_tail(1, 50).await.expect("tail");
        assert_eq!(items.len(), 10);
        assert_eq!(items[0].seq, 21);
        v2.shutdown_graceful().await;
    }

    #[tokio::test]
    async fn mid_drain_enospc_exits_without_hanging_and_preserves_dirty_shutdown_flag() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("mid_drain.sqlite");
        let (v1, boot1) = VaultHandle::open(&db).expect("open 1");
        v1.inject_enospc.store(true, Ordering::Release);
        let _ = v1.tx.try_send(VaultCmd::AppendMessage(VaultRecord {
            channel_id: 0,
            seq: 1,
            ts_ms: 10,
            author_id: 1,
            edition: 1,
            callsign: "Курьер".into(),
            body: "boom".into(),
        }));
        tokio::time::timeout(std::time::Duration::from_secs(2), v1.shutdown_graceful())
            .await
            .expect("SIGTERM must not hang when SQLITE_FULL fires during drain");

        let (v2, boot2) = VaultHandle::open(&db).expect("open 2");
        assert_eq!(boot2.server_epoch, boot1.server_epoch.wrapping_add(1));
        assert_eq!(boot2.initial_head_seq[0], 10_000);
        v2.shutdown_graceful().await;
    }

    #[test]
    fn ensure_parent_dir_handles_bare_filename() {
        assert!(ensure_parent_dir(Path::new("molo-chat.sqlite")).is_ok());
    }
}
