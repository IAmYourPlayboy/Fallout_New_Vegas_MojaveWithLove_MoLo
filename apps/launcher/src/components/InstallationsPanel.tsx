import type { GameInstallation } from "../api/tauri";
import { RU } from "../i18n/ru";

interface InstallationsPanelProps {
  installations: GameInstallation[];
  selectedId: string | null;
  loading: boolean;
  onSelect: (id: string) => void;
  onRescan: () => void;
  onAddManual: () => void;
}

export function InstallationsPanel({
  installations,
  selectedId,
  loading,
  onSelect,
  onRescan,
  onAddManual,
}: InstallationsPanelProps) {
  const active = installations.find((i) => i.id === selectedId) ?? installations[0] ?? null;

  return (
    <section className="molo-card">
      <div className="molo-card-header">
        <h2 className="molo-card-title">{RU.installations.heading}</h2>
        <div className="molo-row">
          <button
            type="button"
            className="molo-btn molo-btn-ghost"
            onClick={onRescan}
            disabled={loading}
          >
            {RU.installations.rescan}
          </button>
          <button type="button" className="molo-btn" onClick={onAddManual}>
            {RU.installations.addFolder}
          </button>
        </div>
      </div>

      {loading ? (
        <div className="molo-stat-value">{RU.installations.loading}</div>
      ) : installations.length === 0 ? (
        <div className="molo-health-item molo-health-warning">{RU.installations.empty}</div>
      ) : (
        <>
          <select
            aria-label={RU.installations.heading}
            className="molo-select"
            value={active?.id ?? ""}
            onChange={(e) => onSelect(e.target.value)}
          >
            {installations.map((inst) => (
              <option key={inst.id} value={inst.id}>
                {RU.editionBadge(inst.edition, inst.steam_app_id)} — {inst.install_path}
              </option>
            ))}
          </select>
          {active && <div className="molo-path-line">{active.exe_path}</div>}
        </>
      )}
    </section>
  );
}
