import { useEffect, useMemo, useState } from "react";

import {
  listSdkPlugins,
  setProfileDevMode,
  trustSdkPlugin,
  type DiscoveredSdkPlugin,
  type GameInstallation,
  type MoLoProfile,
  type PluginEntry,
  type PluginTrustStatus,
} from "../api";
import { RU } from "../i18n/ru";

export interface PluginsViewProps {
  selectedInstallation: GameInstallation | null;
  activeProfile?: MoLoProfile | null;
  plugins: PluginEntry[];
  loading: boolean;
  error: string | null;
  onReload: () => Promise<void>;
  onRemoveInstallation: (path: string) => Promise<void>;
  onProfileReload?: () => Promise<void>;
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

function trustBadge(status: PluginTrustStatus): { label: string; cls: string } {
  switch (status) {
    case "trusted":
      return { label: RU.plugins.trustTrusted, cls: "badge-ok" };
    case "data_only":
      return { label: RU.plugins.trustDataOnly, cls: "badge-ok" };
    case "needs_retrust":
      return { label: RU.plugins.trustNeedsRetrust, cls: "badge-warn" };
    case "blocked_mismatch":
      return { label: RU.plugins.trustBlocked, cls: "badge-err" };
    case "missing_entry":
      return { label: RU.plugins.trustMissing, cls: "badge-err" };
    default:
      return { label: RU.plugins.trustUntrusted, cls: "badge-warn" };
  }
}

export function PluginsView({
  selectedInstallation,
  activeProfile,
  plugins,
  loading,
  error,
  onReload,
  onRemoveInstallation,
  onProfileReload,
}: PluginsViewProps) {
  const [query, setQuery] = useState<string>("");
  const [sdkPlugins, setSdkPlugins] = useState<DiscoveredSdkPlugin[]>([]);
  const [sdkError, setSdkError] = useState<string | null>(null);
  const [busyPluginId, setBusyPluginId] = useState<string | null>(null);
  const [devModeBusy, setDevModeBusy] = useState<boolean>(false);

  const profileId = activeProfile?.id ?? null;
  const devMode = activeProfile?.dev_mode ?? false;

  useEffect(() => {
    let active = true;
    void listSdkPlugins(profileId)
      .then((list) => {
        if (active) {
          setSdkPlugins(list);
          setSdkError(null);
        }
      })
      .catch((err: unknown) => {
        if (active) {
          setSdkError(String(err));
        }
      });
    return () => {
      active = false;
    };
  }, [profileId, devMode]);

  const handleToggleDevMode = async () => {
    if (!activeProfile) {
      return;
    }
    setDevModeBusy(true);
    try {
      await setProfileDevMode(activeProfile.id, !devMode);
      await onProfileReload?.();
      const updated = await listSdkPlugins(activeProfile.id);
      setSdkPlugins(updated);
      setSdkError(null);
    } catch (err: unknown) {
      setSdkError(String(err));
    } finally {
      setDevModeBusy(false);
    }
  };

  const handleTrustPlugin = async (plugin: DiscoveredSdkPlugin) => {
    if (!plugin.current_sha256) {
      return;
    }
    setBusyPluginId(plugin.id);
    try {
      const updated = await trustSdkPlugin(
        plugin.id,
        plugin.current_sha256,
        profileId,
      );
      setSdkPlugins(updated);
      setSdkError(null);
    } catch (err: unknown) {
      setSdkError(String(err));
    } finally {
      setBusyPluginId(null);
    }
  };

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
          {devMode ? (
            <span className="badge badge-warn">{RU.plugins.devModeBadge}</span>
          ) : null}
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
      {sdkError ? <div className="banner banner-err">{sdkError}</div> : null}

      <section className="panel">
        <div className="panel-header">
          <div>
            <div style={{ fontWeight: 600 }}>{RU.plugins.sdkHeading}</div>
            <div className="muted">{RU.plugins.sdkSubtitle}</div>
          </div>
          {activeProfile ? (
            <label className="checkbox-row" style={{ gap: 8 }}>
              <input
                type="checkbox"
                checked={devMode}
                disabled={devModeBusy}
                onChange={() => void handleToggleDevMode()}
              />
              <span>{RU.plugins.devModeToggle}</span>
            </label>
          ) : null}
        </div>
        {devMode ? (
          <div className="banner banner-warn" style={{ marginTop: 8 }}>
            {RU.plugins.devModeHint}
          </div>
        ) : null}

        {sdkPlugins.length === 0 ? (
          <div className="muted" style={{ marginTop: 8 }}>
            {RU.plugins.sdkEmpty}
          </div>
        ) : (
          <table className="data-table" style={{ marginTop: 10 }}>
            <thead>
              <tr>
                <th>ID</th>
                <th>Версия</th>
                <th>Тир</th>
                <th>Приоритет</th>
                <th>SHA-256 / Доверие</th>
                <th>Действие</th>
              </tr>
            </thead>
            <tbody>
              {sdkPlugins.map((sp) => {
                const badge = trustBadge(sp.trust_status);
                const canTrust =
                  sp.tier === "native-x86" &&
                  sp.current_sha256 !== null &&
                  sp.trust_status !== "trusted";
                return (
                  <tr key={sp.id}>
                    <td className="mono" style={{ fontWeight: 600 }}>
                      {sp.id}
                    </td>
                    <td className="mono muted">{sp.version}</td>
                    <td>
                      <span className="badge">{sp.tier}</span>
                    </td>
                    <td className="mono muted">{sp.priority}</td>
                    <td>
                      <span className={`badge ${badge.cls}`}>{badge.label}</span>
                    </td>
                    <td>
                      {canTrust ? (
                        <button
                          type="button"
                          className="btn btn-sm"
                          disabled={busyPluginId === sp.id}
                          onClick={() => void handleTrustPlugin(sp)}
                        >
                          {sp.trust_status === "needs_retrust"
                            ? RU.plugins.retrustBtn
                            : RU.plugins.trustBtn}
                        </button>
                      ) : (
                        <span className="muted">—</span>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </section>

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
