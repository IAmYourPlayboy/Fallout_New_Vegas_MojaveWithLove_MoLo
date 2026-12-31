import type {
  BridgeSnapshot,
  GameInstallation,
  MoLoProfile,
} from "../api/tauri";
import type { PingStats } from "../hooks/useMoLoBridge";
import { RU, type NavTabId } from "../i18n/ru";

export interface HomeViewProps {
  installations: GameInstallation[];
  selectedId: string | null;
  selectedInstallation: GameInstallation | null;
  loadingInstallations: boolean;
  profiles: MoLoProfile[];
  activeProfile: MoLoProfile | null;
  bridge: BridgeSnapshot;
  pingStats: PingStats;
  pinging: boolean;
  actionError: string | null;
  onSelectInstallation: (id: string) => void;
  onSelectProfile: (profileId: string) => void;
  onRescan: () => void;
  onAddManual: () => void;
  onLaunch: () => void;
  onPing: () => void;
  onOpenLogs: () => void;
  onNavigate: (tab: NavTabId) => void;
}

function formatUptime(ms: number | null): string {
  if (ms === null) {
    return RU.bridge.noLatency;
  }
  const sec = Math.floor(ms / 1000);
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${m}м ${s}с`;
}

export function HomeView({
  installations,
  selectedId,
  selectedInstallation,
  loadingInstallations,
  profiles,
  activeProfile,
  bridge,
  pingStats,
  pinging,
  actionError,
  onSelectInstallation,
  onSelectProfile,
  onRescan,
  onAddManual,
  onLaunch,
  onPing,
  onOpenLogs,
  onNavigate,
}: HomeViewProps) {
  const isLaunching = bridge.state === "launching";
  const isConnected = bridge.state === "connected";

  const launchLabel = isLaunching
    ? RU.bridge.launchingCta
    : isConnected
      ? RU.bridge.runningCta
      : RU.bridge.launchCta;

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{RU.home.heading}</h1>
          <p className="page-subtitle">{RU.brandSub}</p>
        </div>
        <div className="btn-row">
          <button
            type="button"
            className="btn"
            onClick={onRescan}
            disabled={loadingInstallations}
          >
            {RU.installations.rescan}
          </button>
          <button type="button" className="btn" onClick={onAddManual}>
            {RU.installations.addFolder}
          </button>
        </div>
      </div>

      {actionError ? <div className="banner banner-err">{actionError}</div> : null}

      <section className="panel">
        <div className="grid-2">
          <div className="field">
            <label htmlFor="home-install-select" className="field-label">
              {RU.installations.selectLabel}
            </label>
            {loadingInstallations ? (
              <div className="muted">{RU.installations.loading}</div>
            ) : installations.length === 0 ? (
              <div className="banner banner-warn">{RU.installations.empty}</div>
            ) : (
              <select
                id="home-install-select"
                className="select"
                value={selectedId ?? ""}
                onChange={(e) => onSelectInstallation(e.target.value)}
              >
                {installations.map((inst) => (
                  <option key={inst.id} value={inst.id}>
                    {RU.editionBadge(inst.edition, inst.steam_app_id)} — {inst.install_path}
                  </option>
                ))}
              </select>
            )}
          </div>

          <div className="field">
            <div className="panel-header">
              <label htmlFor="home-profile-select" className="field-label">
                {RU.home.activeProfileLabel}
              </label>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => onNavigate("profiles")}
              >
                {RU.home.manageProfilesLink}
              </button>
            </div>
            <select
              id="home-profile-select"
              className="select"
              value={activeProfile?.id ?? ""}
              onChange={(e) => onSelectProfile(e.target.value)}
              disabled={profiles.length === 0}
            >
              {profiles.length === 0 ? (
                <option value="">{RU.home.noProfileSelected}</option>
              ) : (
                profiles.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name} ({RU.home.launchesCount(p.launch_count)})
                  </option>
                ))
              )}
            </select>
          </div>
        </div>

        <div className="btn-row" style={{ marginTop: 4 }}>
          <button
            type="button"
            className="btn btn-primary btn-lg"
            disabled={!selectedInstallation || isLaunching || isConnected}
            onClick={onLaunch}
          >
            {launchLabel}
          </button>
          <button
            type="button"
            className="btn"
            disabled={!isConnected || pinging}
            onClick={onPing}
          >
            {RU.bridge.pingBtn}
          </button>
          <button type="button" className="btn" onClick={onOpenLogs}>
            {RU.bridge.openLogs}
          </button>
          <span className="muted">{RU.bridge.modeHint}</span>
        </div>

        <div className="kv-grid">
          <div className="kv-box">
            <span className="kv-label">{RU.bridge.heading}</span>
            <span className="kv-value">
              {RU.bridge.statusLabel(bridge.state, bridge.pid)}
            </span>
          </div>
          <div className="kv-box">
            <span className="kv-label">{RU.bridge.heartbeatLabel}</span>
            <span className="kv-value mono">#{bridge.heartbeat_count}</span>
          </div>
          <div className="kv-box">
            <span className="kv-label">{RU.bridge.uptimeLabel}</span>
            <span className="kv-value mono">{formatUptime(bridge.last_uptime_ms)}</span>
          </div>
          <div className="kv-box">
            <span className="kv-label">{RU.bridge.rttLabel}</span>
            <span className="kv-value mono">
              {pingStats.last !== null ? `${pingStats.last} мс` : RU.bridge.noLatency}
            </span>
          </div>
        </div>
      </section>

      {selectedInstallation ? (
        <section className="panel">
          <div className="panel-header">
            <h2 className="panel-title">{RU.home.quickPassport}</h2>
            <span className="badge badge-accent">
              {RU.editionBadge(
                selectedInstallation.edition,
                selectedInstallation.steam_app_id,
              )}
            </span>
          </div>
          <div className="kv-grid">
            <div className="kv-box">
              <span className="kv-label">{RU.diagnostics.version}</span>
              <span className="kv-value mono">
                {selectedInstallation.exe_version ?? RU.diagnostics.unknownVersion}
              </span>
            </div>
            <div className="kv-box">
              <span className="kv-label">{RU.diagnostics.laa4gb}</span>
              <span className="kv-value">
                {selectedInstallation.is_laa_4gb
                  ? RU.diagnostics.laaYes
                  : RU.diagnostics.laaNo}
              </span>
            </div>
            <div className="kv-box">
              <span className="kv-label">{RU.diagnostics.xnvse}</span>
              <span className="kv-value">
                {selectedInstallation.xnvse.installed
                  ? RU.diagnostics.xnvseInstalled
                  : RU.diagnostics.xnvseAbsent}
              </span>
            </div>
            <div className="kv-box">
              <span className="kv-label">{RU.diagnostics.plugins}</span>
              <span className="kv-value">
                {selectedInstallation.capabilities.dlcs.length === 0
                  ? RU.diagnostics.zeroDlcs
                  : selectedInstallation.capabilities.dlcs.join(", ")}
              </span>
            </div>
          </div>
        </section>
      ) : null}

      <section className="panel">
        <div className="panel-header">
          <h2 className="panel-title">{RU.home.modulesHeading}</h2>
        </div>
        <div className="list-stack">
          {RU.modules.planned.map((mod) => {
            const liveMod = bridge.hello?.modules.find((m) => m.id === mod.id);
            const profileEnabled = activeProfile?.modules[mod.id] ?? true;
            let badgeClass = "badge";
            let badgeText: string = RU.modules.roadmap;
            if (mod.implemented) {
              if (liveMod?.status === "active") {
                badgeClass = "badge badge-ok";
                badgeText = RU.modules.active;
              } else if (!profileEnabled) {
                badgeClass = "badge badge-warn";
                badgeText = RU.modules.disabled;
              } else {
                badgeClass = "badge badge-info";
                badgeText = RU.modules.standby;
              }
            }
            return (
              <div key={mod.id} className="list-card">
                <div>
                  <div style={{ fontWeight: 600 }}>
                    {mod.title}{" "}
                    <span className="muted mono">({mod.milestone})</span>
                  </div>
                  <div className="muted">{mod.desc}</div>
                </div>
                <span className={badgeClass}>{badgeText}</span>
              </div>
            );
          })}
        </div>
      </section>
    </>
  );
}
