use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{broadcast, mpsc};

use crate::net::actor::NetEvent;

const UNFOCUSED_BATCH_INTERVAL: Duration = Duration::from_millis(500);
const MODE_POLL_INTERVAL: Duration = Duration::from_millis(250);
const MAX_QUEUED_UNFOCUSED_EVENTS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiGateMode {
    Focused,
    VisibleUnfocused,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectPx {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectPx {
    pub fn width(self) -> i64 {
        i64::from(self.right)
            .saturating_sub(i64::from(self.left))
            .max(0)
    }

    pub fn height(self) -> i64 {
        i64::from(self.bottom)
            .saturating_sub(i64::from(self.top))
            .max(0)
    }

    pub fn area(self) -> i64 {
        self.width().saturating_mul(self.height())
    }
}

/// Returns `true` when foreground game window is on the same monitor and covers >= 85%
/// of the launcher window rect. Launcher on a 2nd monitor or side-by-side next to windowed FNV
/// returns `false` so live updates continue in `VisibleUnfocused` (500ms batch, 0 focus theft).
pub fn is_rect_occluded_by_foreground(
    launcher: RectPx,
    foreground: RectPx,
    same_monitor: bool,
) -> bool {
    if !same_monitor {
        return false;
    }
    let launcher_area = launcher.area();
    if launcher_area <= 0 {
        return true;
    }
    let ix1 = launcher.left.max(foreground.left);
    let iy1 = launcher.top.max(foreground.top);
    let ix2 = launcher.right.min(foreground.right);
    let iy2 = launcher.bottom.min(foreground.bottom);
    let inter = RectPx {
        left: ix1,
        top: iy1,
        right: ix2,
        bottom: iy2,
    }
    .area();
    inter.saturating_mul(100) >= launcher_area.saturating_mul(85)
}

pub fn compute_gate_mode(
    is_minimized: bool,
    is_visible: bool,
    is_focused: bool,
    in_game: bool,
    occluded_by_game: bool,
) -> UiGateMode {
    if is_minimized || !is_visible {
        return UiGateMode::Hidden;
    }
    if is_focused {
        return UiGateMode::Focused;
    }
    if in_game && occluded_by_game {
        return UiGateMode::Hidden;
    }
    UiGateMode::VisibleUnfocused
}

/// Focus-theft guard: NEVER show/focus/unminimize while `in_game && !is_focused`.
pub fn allow_focus_change(in_game: bool, is_focused: bool) -> bool {
    !in_game || is_focused
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UiResyncPayload {
    pub bridge_state_rev: u64,
    pub net_state_rev: u64,
}

#[derive(Debug, Clone)]
pub struct QueuedUiEvent {
    pub event_name: &'static str,
    pub payload: Value,
    pub is_bridge: bool,
    pub state_rev: u64,
}

/// Pure, deterministic `UiGate` state machine testable without a WebView2 window.
#[derive(Debug)]
pub struct UiGateCore {
    mode: UiGateMode,
    latest_bridge_rev: u64,
    latest_net_rev: u64,
    dirty_while_hidden: bool,
    unfocused_queue: Vec<QueuedUiEvent>,
    last_unfocused_flush: Instant,
}

impl UiGateCore {
    pub fn new(initial_mode: UiGateMode, now: Instant) -> Self {
        Self {
            mode: initial_mode,
            latest_bridge_rev: 0,
            latest_net_rev: 0,
            dirty_while_hidden: false,
            unfocused_queue: Vec::new(),
            last_unfocused_flush: now,
        }
    }

    pub fn mode(&self) -> UiGateMode {
        self.mode
    }

    /// Updates mode. Returns `Some(UiResyncPayload)` on `Hidden -> VisibleUnfocused | Focused`
    /// if any event arrived while hidden, plus any drained events.
    pub fn set_mode(
        &mut self,
        next: UiGateMode,
        now: Instant,
    ) -> (Option<UiResyncPayload>, Vec<QueuedUiEvent>) {
        let prev = self.mode;
        self.mode = next;

        if next == UiGateMode::Hidden {
            if !self.unfocused_queue.is_empty() {
                self.dirty_while_hidden = true;
                self.unfocused_queue.clear();
            }
            return (None, Vec::new());
        }

        if prev == UiGateMode::Hidden {
            let resync = if self.dirty_while_hidden {
                self.dirty_while_hidden = false;
                Some(UiResyncPayload {
                    bridge_state_rev: self.latest_bridge_rev,
                    net_state_rev: self.latest_net_rev,
                })
            } else {
                None
            };
            self.last_unfocused_flush = now;
            return (resync, Vec::new());
        }

        if next == UiGateMode::Focused && !self.unfocused_queue.is_empty() {
            let drained = std::mem::take(&mut self.unfocused_queue);
            self.last_unfocused_flush = now;
            return (None, drained);
        }

        (None, Vec::new())
    }

    /// Submits an event into the gate. Returns events that must be emitted immediately.
    pub fn push_event(&mut self, ev: QueuedUiEvent, now: Instant) -> Vec<QueuedUiEvent> {
        if ev.is_bridge {
            self.latest_bridge_rev = self.latest_bridge_rev.max(ev.state_rev);
        } else {
            self.latest_net_rev = self.latest_net_rev.max(ev.state_rev);
        }

        match self.mode {
            UiGateMode::Hidden => {
                // Strict 0 app.emit/s in Hidden mode!
                self.dirty_while_hidden = true;
                Vec::new()
            }
            UiGateMode::Focused => vec![ev],
            UiGateMode::VisibleUnfocused => {
                // Coalesce repeated snapshot ticks (`net:state`, `bridge:vfs_status`) so VisibleUnfocused never bursts WebView2
                if ev.event_name == "net:state" || ev.event_name == "bridge:vfs_status" {
                    let name = ev.event_name;
                    self.unfocused_queue.retain(|q| q.event_name != name);
                }
                if self.unfocused_queue.len() >= MAX_QUEUED_UNFOCUSED_EVENTS {
                    // Never evict critical save_event or fault records if a low-priority event can be dropped instead
                    if let Some(pos) = self.unfocused_queue.iter().position(|q| {
                        q.event_name != "bridge:save_event" && q.event_name != "bridge:fault"
                    }) {
                        self.unfocused_queue.remove(pos);
                    } else {
                        self.unfocused_queue.remove(0);
                    }
                }
                self.unfocused_queue.push(ev);
                if now.saturating_duration_since(self.last_unfocused_flush)
                    >= UNFOCUSED_BATCH_INTERVAL
                {
                    self.last_unfocused_flush = now;
                    std::mem::take(&mut self.unfocused_queue)
                } else {
                    Vec::new()
                }
            }
        }
    }

    pub fn poll_unfocused_flush(&mut self, now: Instant) -> Vec<QueuedUiEvent> {
        if self.mode == UiGateMode::VisibleUnfocused
            && !self.unfocused_queue.is_empty()
            && now.saturating_duration_since(self.last_unfocused_flush) >= UNFOCUSED_BATCH_INTERVAL
        {
            self.last_unfocused_flush = now;
            std::mem::take(&mut self.unfocused_queue)
        } else {
            Vec::new()
        }
    }
}

#[cfg(windows)]
fn detect_window_occluded_by_foreground(app: &AppHandle) -> bool {
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL};
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};

    let Some(win) = app.get_webview_window("main") else {
        return false;
    };
    let Ok(raw_hwnd) = win.hwnd() else {
        return false;
    };
    let launcher_hwnd = HWND(raw_hwnd.0);
    unsafe {
        let fg_hwnd = GetForegroundWindow();
        if fg_hwnd.0.is_null() || fg_hwnd == launcher_hwnd {
            return false;
        }
        let mon_launcher = MonitorFromWindow(launcher_hwnd, MONITOR_DEFAULTTONULL);
        let mon_fg = MonitorFromWindow(fg_hwnd, MONITOR_DEFAULTTONULL);
        let same_monitor = !mon_launcher.0.is_null() && mon_launcher == mon_fg;

        let mut lr = RECT::default();
        let mut fr = RECT::default();
        if GetWindowRect(launcher_hwnd, &mut lr).is_err()
            || GetWindowRect(fg_hwnd, &mut fr).is_err()
        {
            return false;
        }
        is_rect_occluded_by_foreground(
            RectPx {
                left: lr.left,
                top: lr.top,
                right: lr.right,
                bottom: lr.bottom,
            },
            RectPx {
                left: fr.left,
                top: fr.top,
                right: fr.right,
                bottom: fr.bottom,
            },
            same_monitor,
        )
    }
}

#[cfg(not(windows))]
fn detect_window_occluded_by_foreground(_app: &AppHandle) -> bool {
    false
}

fn probe_live_gate_mode(app: &AppHandle, in_game: &AtomicBool) -> UiGateMode {
    let Some(win) = app.get_webview_window("main") else {
        return UiGateMode::Hidden;
    };
    let is_minimized = win.is_minimized().unwrap_or(false);
    let is_visible = win.is_visible().unwrap_or(true);
    let is_focused = win.is_focused().unwrap_or(false);
    let running_game = in_game.load(Ordering::Acquire);
    let occluded = if running_game && !is_focused && is_visible && !is_minimized {
        detect_window_occluded_by_foreground(app)
    } else {
        false
    };
    compute_gate_mode(is_minimized, is_visible, is_focused, running_game, occluded)
}

/// Single emission gateway for ALL `bridge:*` and `net:*` Tauri events.
#[derive(Clone)]
pub struct UiGateHandle {
    tx: mpsc::UnboundedSender<QueuedUiEvent>,
    mode_cache: Arc<StdMutex<UiGateMode>>,
}

impl UiGateHandle {
    pub fn emit_bridge<T: Serialize>(&self, event_name: &'static str, state_rev: u64, payload: &T) {
        if let Ok(val) = serde_json::to_value(payload) {
            let _ = self.tx.send(QueuedUiEvent {
                event_name,
                payload: val,
                is_bridge: true,
                state_rev,
            });
        }
    }

    pub fn emit_net<T: Serialize>(&self, event_name: &'static str, state_rev: u64, payload: &T) {
        if let Ok(val) = serde_json::to_value(payload) {
            let _ = self.tx.send(QueuedUiEvent {
                event_name,
                payload: val,
                is_bridge: false,
                state_rev,
            });
        }
    }

    pub fn current_mode(&self) -> UiGateMode {
        self.mode_cache
            .lock()
            .map(|g| *g)
            .unwrap_or(UiGateMode::Hidden)
    }
}

/// Spawns the unconditional `UiGate` task (initialized even when `net_enabled = false`).
/// This is the ONLY module in the launcher permitted to call `app.emit(...)`.
pub fn spawn_ui_gate(
    app: AppHandle,
    in_game: Arc<AtomicBool>,
    mut net_rx: broadcast::Receiver<NetEvent>,
) -> UiGateHandle {
    let (tx, mut rx) = mpsc::unbounded_channel::<QueuedUiEvent>();
    let initial_mode = probe_live_gate_mode(&app, &in_game);
    let mode_cache = Arc::new(StdMutex::new(initial_mode));
    let mode_cache_bg = Arc::clone(&mode_cache);

    tauri::async_runtime::spawn(async move {
        let mut core = UiGateCore::new(initial_mode, Instant::now());
        let mut poll = tokio::time::interval(MODE_POLL_INTERVAL);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                Some(ev) = rx.recv() => {
                    let now = Instant::now();
                    let next_mode = probe_live_gate_mode(&app, &in_game);
                    if let Ok(mut g) = mode_cache_bg.lock() {
                        *g = next_mode;
                    }
                    let (resync, drained) = core.set_mode(next_mode, now);
                    if let Some(r) = resync {
                        let _ = app.emit("ui:resync", &r);
                    }
                    for d in drained {
                        let _ = app.emit(d.event_name, &d.payload);
                    }
                    let to_emit = core.push_event(ev, now);
                    for out in to_emit {
                        let _ = app.emit(out.event_name, &out.payload);
                    }
                }
                net_ev = net_rx.recv() => {
                    let now = Instant::now();
                    let mapped = match net_ev {
                        Ok(NetEvent::SnapshotUpdated { state_rev }) => Some(QueuedUiEvent {
                            event_name: "net:state",
                            payload: serde_json::json!({ "state_rev": state_rev }),
                            is_bridge: false,
                            state_rev,
                        }),
                        Ok(NetEvent::SignalReceived { state_rev, signal }) => serde_json::to_value(&signal).ok().map(|sig| QueuedUiEvent {
                            event_name: "net:signal",
                            payload: serde_json::json!({ "state_rev": state_rev, "signal": sig }),
                            is_bridge: false,
                            state_rev,
                        }),
                        Ok(NetEvent::PeerIdChanged { state_rev, old_peer_id, new_peer_id }) => Some(QueuedUiEvent {
                            event_name: "net:peer_id_changed",
                            payload: serde_json::json!({
                                "state_rev": state_rev,
                                "old_peer_id": old_peer_id.map(|v| v.to_string()),
                                "new_peer_id": new_peer_id.to_string(),
                            }),
                            is_bridge: false,
                            state_rev,
                        }),
                        Ok(NetEvent::StatusChanged { .. })
                        | Ok(NetEvent::MessageReceived { .. })
                        | Ok(NetEvent::Notice { .. }) => None,
                        Err(broadcast::error::RecvError::Lagged(_)) => Some(QueuedUiEvent {
                            event_name: "net:state",
                            payload: serde_json::json!({ "state_rev": 0u64, "lagged": true }),
                            is_bridge: false,
                            state_rev: 0,
                        }),
                        Err(broadcast::error::RecvError::Closed) => break,
                    };

                    if let Some(ev) = mapped {
                        let next_mode = probe_live_gate_mode(&app, &in_game);
                        if let Ok(mut g) = mode_cache_bg.lock() {
                            *g = next_mode;
                        }
                        let (resync, drained) = core.set_mode(next_mode, now);
                        if let Some(r) = resync {
                            let _ = app.emit("ui:resync", &r);
                        }
                        for d in drained {
                            let _ = app.emit(d.event_name, &d.payload);
                        }
                        let to_emit = core.push_event(ev, now);
                        for out in to_emit {
                            let _ = app.emit(out.event_name, &out.payload);
                        }
                    }
                }
                _ = poll.tick() => {
                    let now = Instant::now();
                    let next_mode = probe_live_gate_mode(&app, &in_game);
                    if let Ok(mut g) = mode_cache_bg.lock() {
                        *g = next_mode;
                    }
                    let (resync, drained) = core.set_mode(next_mode, now);
                    if let Some(r) = resync {
                        let _ = app.emit("ui:resync", &r);
                    }
                    for d in drained {
                        let _ = app.emit(d.event_name, &d.payload);
                    }
                    for flushed in core.poll_unfocused_flush(now) {
                        let _ = app.emit(flushed.event_name, &flushed.payload);
                    }
                }
            }
        }
    });

    UiGateHandle { tx, mode_cache }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_ev(name: &'static str, is_bridge: bool, rev: u64) -> QueuedUiEvent {
        QueuedUiEvent {
            event_name: name,
            payload: serde_json::json!({ "state_rev": rev }),
            is_bridge,
            state_rev: rev,
        }
    }

    #[test]
    fn hidden_emits_zero_events_and_triggers_resync_on_unhide() {
        let t0 = Instant::now();
        let mut core = UiGateCore::new(UiGateMode::Hidden, t0);
        assert!(core
            .push_event(mk_ev("bridge:status", true, 5), t0)
            .is_empty());
        assert!(core
            .push_event(mk_ev("net:state", false, 12), t0)
            .is_empty());
        assert!(core
            .poll_unfocused_flush(t0 + Duration::from_secs(5))
            .is_empty());

        let (resync, drained) = core.set_mode(UiGateMode::Focused, t0 + Duration::from_secs(6));
        assert!(drained.is_empty());
        assert_eq!(
            resync,
            Some(UiResyncPayload {
                bridge_state_rev: 5,
                net_state_rev: 12,
            })
        );
    }

    #[test]
    fn visible_unfocused_batches_on_500ms_and_coalesces_net_state() {
        let t0 = Instant::now();
        let mut core = UiGateCore::new(UiGateMode::VisibleUnfocused, t0);
        assert!(core
            .push_event(mk_ev("net:state", false, 1), t0 + Duration::from_millis(50))
            .is_empty());
        assert!(core
            .push_event(
                mk_ev("net:state", false, 2),
                t0 + Duration::from_millis(120)
            )
            .is_empty());
        assert!(core
            .push_event(
                mk_ev("bridge:heartbeat", true, 4),
                t0 + Duration::from_millis(200)
            )
            .is_empty());

        // Before 500ms: nothing flushed
        assert!(core
            .poll_unfocused_flush(t0 + Duration::from_millis(450))
            .is_empty());

        // At >= 500ms: net:state coalesced to rev 2 + bridge:heartbeat rev 4
        let flushed = core.poll_unfocused_flush(t0 + Duration::from_millis(550));
        assert_eq!(flushed.len(), 2);
        assert_eq!(flushed[0].event_name, "net:state");
        assert_eq!(flushed[0].state_rev, 2);
        assert_eq!(flushed[1].event_name, "bridge:heartbeat");
    }

    #[test]
    fn occlusion_distinguishes_single_monitor_fullscreen_vs_second_monitor() {
        let launcher = RectPx {
            left: 100,
            top: 100,
            right: 1280,
            bottom: 840,
        };
        let fullscreen_fnv = RectPx {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        // Same monitor fullscreen -> occluded -> Hidden
        assert!(is_rect_occluded_by_foreground(
            launcher,
            fullscreen_fnv,
            true
        ));
        assert_eq!(
            compute_gate_mode(false, true, false, true, true),
            UiGateMode::Hidden
        );

        // Second monitor -> NOT occluded -> VisibleUnfocused (500ms batch, 0 focus theft!)
        assert!(!is_rect_occluded_by_foreground(
            launcher,
            fullscreen_fnv,
            false
        ));
        assert_eq!(
            compute_gate_mode(false, true, false, true, false),
            UiGateMode::VisibleUnfocused
        );
        assert!(!allow_focus_change(true, false));
        assert!(allow_focus_change(false, false));
        assert!(allow_focus_change(true, true));
    }

    #[test]
    fn e4_uigate_offline_resync() {
        let t0 = Instant::now();
        let mut core = UiGateCore::new(UiGateMode::VisibleUnfocused, t0);
        // 50 vfs_status ticks must coalesce to the latest while preserving save_event and fault!
        for rev in 1..=50u64 {
            let _ = core.push_event(
                mk_ev("bridge:vfs_status", true, rev),
                t0 + Duration::from_millis(rev),
            );
        }
        let _ = core.push_event(
            mk_ev("bridge:save_event", true, 51),
            t0 + Duration::from_millis(60),
        );
        let _ = core.push_event(
            mk_ev("bridge:fault", true, 52),
            t0 + Duration::from_millis(70),
        );
        let flushed = core.poll_unfocused_flush(t0 + Duration::from_millis(600));
        let vfs_count = flushed
            .iter()
            .filter(|e| e.event_name == "bridge:vfs_status")
            .count();
        assert_eq!(
            vfs_count, 1,
            "bridge:vfs_status must coalesce in VisibleUnfocused"
        );
        assert!(flushed.iter().any(|e| e.event_name == "bridge:save_event"));
        assert!(flushed.iter().any(|e| e.event_name == "bridge:fault"));
    }
}
