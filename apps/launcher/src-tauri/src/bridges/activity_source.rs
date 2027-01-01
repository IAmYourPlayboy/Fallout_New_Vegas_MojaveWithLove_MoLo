use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use crate::ipc::protocol::GameActivityPayload;
use crate::net::{ActivitySnapshot, ActivitySource};

pub const STALE_AFTER: Duration = Duration::from_secs(30);

struct LiveIpcActivity {
    payload: GameActivityPayload,
    updated_at: Instant,
}

/// Bridges `v0.4` IPC `game.activity` events into the `v0.3` `ActivitySource` trait.
/// Automatically falls back to `FosActivitySource` if IPC has no updates for `> 30 s`
/// or when the game pipe disconnects (`clear_ipc_session`).
pub struct IpcBridgeActivitySource<F: ActivitySource> {
    fallback: Arc<F>,
    edition: Arc<AtomicU8>,
    live: StdMutex<Option<LiveIpcActivity>>,
}

impl<F: ActivitySource> IpcBridgeActivitySource<F> {
    pub fn new(fallback: Arc<F>, edition: Arc<AtomicU8>) -> Self {
        Self {
            fallback,
            edition,
            live: StdMutex::new(None),
        }
    }

    pub fn update_from_ipc(&self, payload: GameActivityPayload) {
        self.update_from_ipc_at(payload, Instant::now());
    }

    pub fn update_from_ipc_at(&self, payload: GameActivityPayload, now: Instant) {
        if let Ok(mut guard) = self.live.lock() {
            *guard = Some(LiveIpcActivity {
                payload,
                updated_at: now,
            });
        }
    }

    pub fn clear_ipc_session(&self) {
        if let Ok(mut guard) = self.live.lock() {
            *guard = None;
        }
    }

    pub fn poll_activity_at(&self, now: Instant) -> ActivitySnapshot {
        if let Ok(guard) = self.live.lock() {
            if let Some(live) = guard.as_ref() {
                if now.saturating_duration_since(live.updated_at) <= STALE_AFTER {
                    return ActivitySnapshot {
                        in_game: live.payload.in_game,
                        edition: self.edition.load(Ordering::Acquire),
                        location: live.payload.location_utf8.clone(),
                        player_name: live.payload.player_name_utf8.clone(),
                        level: live.payload.level,
                    };
                }
            }
        }
        self.fallback.poll_activity()
    }
}

impl<F: ActivitySource> ActivitySource for IpcBridgeActivitySource<F> {
    fn poll_activity(&self) -> ActivitySnapshot {
        self.poll_activity_at(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockFosSource {
        snap: ActivitySnapshot,
    }

    impl ActivitySource for MockFosSource {
        fn poll_activity(&self) -> ActivitySnapshot {
            self.snap.clone()
        }
    }

    #[test]
    fn e5_activity_source_fallback() {
        let fos = Arc::new(MockFosSource {
            snap: ActivitySnapshot {
                in_game: true,
                edition: 1,
                location: Some("Гудспрингс (FOS)".to_string()),
                player_name: Some("Курьер".to_string()),
                level: Some(3),
            },
        });
        let edition = Arc::new(AtomicU8::new(1));
        let src = IpcBridgeActivitySource::new(fos, edition);

        let t0 = Instant::now();
        // Before any IPC update: falls back to FOS
        let initial = src.poll_activity_at(t0);
        assert_eq!(initial.location.as_deref(), Some("Гудспрингс (FOS)"));

        // Fresh IPC update at t0 -> returned at t0 + 5s
        src.update_from_ipc_at(
            GameActivityPayload {
                in_game: true,
                location_utf8: Some("Стрип Нью-Вегаса (IPC)".to_string()),
                player_name_utf8: Some("Курьер-6".to_string()),
                level: Some(25),
            },
            t0,
        );
        let fresh = src.poll_activity_at(t0 + Duration::from_secs(5));
        assert_eq!(fresh.location.as_deref(), Some("Стрип Нью-Вегаса (IPC)"));
        assert_eq!(fresh.player_name.as_deref(), Some("Курьер-6"));
        assert_eq!(fresh.level, Some(25));

        // Stale at t0 + 31s -> automatically falls back to FOS
        let stale = src.poll_activity_at(t0 + Duration::from_secs(31));
        assert_eq!(stale.location.as_deref(), Some("Гудспрингс (FOS)"));
        assert_eq!(stale.level, Some(3));

        // Fresh update followed by pipe disconnect (clear_ipc_session) -> immediate FOS fallback
        src.update_from_ipc_at(
            GameActivityPayload {
                in_game: true,
                location_utf8: Some("Дамба Гувера".to_string()),
                player_name_utf8: Some("Курьер-6".to_string()),
                level: Some(30),
            },
            t0 + Duration::from_secs(32),
        );
        assert_eq!(
            src.poll_activity_at(t0 + Duration::from_secs(33))
                .location
                .as_deref(),
            Some("Дамба Гувера")
        );
        src.clear_ipc_session();
        let after_disconnect = src.poll_activity_at(t0 + Duration::from_secs(33));
        assert_eq!(
            after_disconnect.location.as_deref(),
            Some("Гудспрингс (FOS)")
        );
    }
}
