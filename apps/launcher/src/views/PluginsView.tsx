import { useMemo, useState } from "react";

import type { GameInstallation, PluginEntry } from "../api/tauri";
import { RU } from "../i18n/ru";

export interface PluginsViewProps {
  selectedInstallation: GameInstallation | null;
  plugins: PluginEntry[];
  loading: boolean;
  error: string | null;
  onReload: () => Promise<void>;
  onRemoveInstallation: (path: string) => Promise<void>;
}

function formatSize(bytes: number): string {
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} МБ`;
  }
  if (bytes >= 1024) {
    return `${(bytes / 1024).toFixed(1)} КБ`;
  }
  return `${bytes} Б`;
}

export function PluginsView({
  selectedInstallation,
  plugins,
  loading,
  error,
  onReload,
  onRemoveInstallation,
}: PluginsViewProps) {
  const [query, setQuery] = useState<string>("");

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) {
      return plugins;
    }
    return plugins.filter(
      (p) =>
        p.filename.toLowerCase().includes(q) ||
        (p.dlc_tag?.toLowerCase().includes(q) ?? false),
    );
  }, [plugins, query]);

  const activeCount = useMemo(
    () => plugins.filter((p) => p.is_active).length,
    [plugins],
  );

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{RU.plugins.heading}</h1>
          <p className="page-subtitle">{RU.plugins.subtitle}</p>
        </div>
        <div className="btn-row">
          <span className="badge badge-ok">{RU.plugins.readOnlyBadge}</span>
          <button
            type="button"
            className="btn"
            disabled={!selectedInstallation || loading}
            onClick={() => void onReload()}
          >
            {RU.plugins.refreshBtn}
          </button>
        </div>
      </div>

      {error ? <div className="banner banner-err">{error}</div> : null}

      {!selectedInstallation ? (
        <div className="panel muted">{RU.plugins.noInstallation}</div>
      ) : (
        <>
          <section className="panel">
            <div className="panel-header">
              <div>
                <div style={{ fontWeight: 600 }}>
                  {RU.editionBadge(
                    selectedInstallation.edition,
                    selectedInstallation.steam_app_id,
                  )}
                </div>
                <div className="muted mono">{selectedInstallation.install_path}</div>
              </div>
              {selectedInstallation.is_custom ? (
                <button
                  type="button"
                  className="btn btn-danger btn-sm"
                  onClick={() =>
                    void onRemoveInstallation(selectedInstallation.install_path)
                  }
                >
                  {RU.installations.removeFolder}
                </button>
              ) : (
                <span className="badge">{RU.installations.autoDiscoveredBadge}</span>
              )}
            </div>

            <div className="panel-header">
              <input
                type="search"
                className="input"
                style={{ maxWidth: 340 }}
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={RU.plugins.searchPlaceholder}
                aria-label={RU.plugins.searchPlaceholder}
              />
              <span className="muted mono">
                {RU.plugins.summaryCount(plugins.length, activeCount)}
              </span>
            </div>
          </section>

          <section className="panel" style={{ padding: 0, overflow: "hidden" }}>
            {loading ? (
              <div className="muted" style={{ padding: 16 }}>
                {RU.plugins.loading}
              </div>
            ) : filtered.length === 0 ? (
              <div className="muted" style={{ padding: 16 }}>
                {RU.plugins.empty}
              </div>
            ) : (
              <table className="data-table">
                <thead>
                  <tr>
                    <th>{RU.plugins.colOrder}</th>
                    <th>{RU.plugins.colFile}</th>
                    <th>{RU.plugins.colType}</th>
                    <th>{RU.plugins.colStatus}</th>
                    <th>{RU.plugins.colTag}</th>
                    <th>{RU.plugins.colSize}</th>
                  </tr>
                </thead>
                <tbody>
                  {filtered.map((entry) => {
                    const tag = entry.is_pcr_lang
                      ? RU.plugins.tagPcrLang
                      : entry.dlc_tag
                        ? entry.dlc_tag
                        : entry.filename.toLowerCase() === "falloutnv.esm"
                          ? RU.plugins.tagBaseGame
                          : RU.plugins.tagCustom;
                    return (
                      <tr key={entry.filename}>
                        <td className="mono muted">
                          {entry.load_order_index !== null
                            ? String(entry.load_order_index).padStart(2, "0")
                            : "—"}
                        </td>
                        <td className="mono" style={{ fontWeight: 500 }}>
                          {entry.filename}
                        </td>
                        <td>
                          <span className="badge">
                            {entry.is_master
                              ? RU.plugins.typeMaster
                              : RU.plugins.typePlugin}
                          </span>
                        </td>
                        <td>
                          <span
                            className={`badge ${
                              entry.is_active ? "badge-ok" : "badge-warn"
                            }`}
                          >
                            {entry.is_active
                              ? RU.plugins.statusActive
                              : RU.plugins.statusInactive}
                          </span>
                        </td>
                        <td>{tag}</td>
                        <td className="mono muted">{formatSize(entry.size_bytes)}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            )}
          </section>
        </>
      )}
    </>
  );
}
