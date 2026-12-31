import type { BridgeSnapshot } from "../api/tauri";
import { RU } from "../i18n/ru";

interface LaunchBridgePanelProps {
  canLaunch: boolean;
  bridge: BridgeSnapshot;
  lastPingRttMs: number | null;
  pinging: boolean;
  actionError: string | null;
  onLaunch: () => void;
  onPing: () => void;
  onOpenLogs: () => void;
}

function formatUptime(ms: number | null): string {
  if (ms === null) {
    return "—";
  }
  const sec = Math.floor(ms / 1000);
  const mins = Math.floor(sec / 60);
  const rem = sec % 60;
  return `${mins}:${String(rem).padStart(2, "0")}`;
}

export function LaunchBridgePanel({
  canLaunch,
  bridge,
  lastPingRttMs,
  pinging,
  actionError,
  onLaunch,
  onPing,
  onOpenLogs,
}: LaunchBridgePanelProps) {
  const isBusy = bridge.state === "launching" || bridge.state === "connected";
  const isConnected = bridge.state === "connected";

  const statusPillClass =
    bridge.state === "connected"
      ? "molo-pill-ok"
      : bridge.state === "launching"
        ? "molo-pill-amber"
        : bridge.state === "error"
          ? "molo-pill-error"
          : "";

  const dotClass =
    bridge.state === "connected"
      ? "molo-dot-connected"
      : bridge.state === "launching"
        ? "molo-dot-launching"
        : bridge.state === "error"
          ? "molo-dot-error"
          : "";

  const ctaLabel =
    bridge.state === "launching"
      ? RU.bridge.launchingCta
      : bridge.state === "connected"
        ? RU.bridge.runningCta
        : RU.bridge.launchCta;

  return (
    <section className="molo-card molo-card-highlight">
      <div className="molo-card-header">
        <h2 className="molo-card-title">{RU.bridge.heading}</h2>
        <span className={`molo-pill ${statusPillClass}`}>
          <span className={`molo-dot ${dotClass}`} />
          {RU.bridge.statusLabel(bridge.state, bridge.pid)}
        </span>
      </div>

      <button
        type="button"
        className="molo-btn molo-btn-primary"
        disabled={!canLaunch || isBusy}
        onClick={onLaunch}
      >
        {ctaLabel}
      </button>

      <p className="molo-hint">{RU.bridge.modeHint}</p>

      <div className="molo-telemetry-grid">
        <div className="molo-stat">
          <div className="molo-stat-label">{RU.bridge.heartbeatLabel}</div>
          <div className="molo-stat-value molo-mono">{bridge.heartbeat_count}</div>
        </div>
        <div className="molo-stat">
          <div className="molo-stat-label">{RU.bridge.uptimeLabel}</div>
          <div className="molo-stat-value molo-mono">{formatUptime(bridge.last_uptime_ms)}</div>
        </div>
        <div className="molo-stat">
          <div className="molo-stat-label">{RU.bridge.rttLabel}</div>
          <div className="molo-stat-value molo-mono">
            {lastPingRttMs !== null ? `${lastPingRttMs} мс` : RU.bridge.noLatency}
          </div>
        </div>
      </div>

      <div className="molo-row">
        <button
          type="button"
          className="molo-btn"
          disabled={!isConnected || pinging}
          onClick={onPing}
        >
          {RU.bridge.pingBtn}
        </button>
        <button type="button" className="molo-btn molo-btn-ghost" onClick={onOpenLogs}>
          {RU.bridge.openLogs}
        </button>
      </div>

      {(actionError || bridge.message) && (
        <div
          className={`molo-health-item ${actionError || bridge.state === "error" ? "molo-health-error" : "molo-health-ok"}`}
          style={{ marginTop: 12 }}
        >
          {actionError ?? bridge.message}
        </div>
      )}
    </section>
  );
}
