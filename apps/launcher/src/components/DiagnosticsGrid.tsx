import { useState } from "react";

import type { CoreHelloPayload, GameInstallation } from "../api/tauri";
import { RU } from "../i18n/ru";

interface DiagnosticsGridProps {
  installation: GameInstallation | null;
  hello: CoreHelloPayload | null;
}

function formatMegabytes(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(2)} МБ`;
}

export function DiagnosticsGrid({ installation, hello }: DiagnosticsGridProps) {
  const [copied, setCopied] = useState(false);

  if (!installation) {
    return null;
  }

  const shortHash = installation.exe_sha256.slice(0, 12);
  const copyHash = () => {
    if (typeof navigator !== "undefined" && navigator.clipboard) {
      void navigator.clipboard.writeText(installation.exe_sha256);
    }
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1800);
  };

  const xnvseLabel = hello?.xnvse_active
    ? RU.diagnostics.xnvseActive
    : installation.xnvse.installed
      ? `${RU.diagnostics.xnvseInstalled}${installation.xnvse.version ? ` (${installation.xnvse.version})` : ""}`
      : RU.diagnostics.xnvseAbsent;

  return (
    <section className="molo-card">
      <div className="molo-card-header">
        <h2 className="molo-card-title">{RU.diagnostics.heading}</h2>
        <span className="molo-pill molo-pill-amber">
          {RU.editionBadge(installation.edition, installation.steam_app_id)}
        </span>
      </div>

      <div className="molo-diag-grid">
        <div className="molo-stat">
          <div className="molo-stat-label">{RU.diagnostics.version}</div>
          <div className="molo-stat-value molo-mono">
            {installation.exe_version ?? RU.diagnostics.unknownVersion}
          </div>
        </div>

        <div className="molo-stat">
          <div className="molo-stat-label">{RU.diagnostics.size}</div>
          <div className="molo-stat-value molo-mono">
            {formatMegabytes(installation.exe_size_bytes)}
          </div>
        </div>

        <div className="molo-stat">
          <div className="molo-stat-label">{RU.diagnostics.laa4gb}</div>
          <div className="molo-stat-value">
            <span
              className={`molo-pill ${installation.is_laa_4gb ? "molo-pill-ok" : "molo-pill-warn"}`}
            >
              {installation.is_laa_4gb ? RU.diagnostics.laaYes : RU.diagnostics.laaNo}
            </span>
          </div>
        </div>

        <div className="molo-stat">
          <div className="molo-stat-label">{RU.diagnostics.xnvse}</div>
          <div className="molo-stat-value">
            <span
              className={`molo-pill ${hello?.xnvse_active || installation.xnvse.installed ? "molo-pill-ok" : ""}`}
            >
              {xnvseLabel}
            </span>
          </div>
        </div>
      </div>

      <div className="molo-stat" style={{ marginTop: 10 }}>
        <div className="molo-stat-label">{RU.diagnostics.sha256}</div>
        <div className="molo-sha-row">
          <span className="molo-stat-value molo-mono" title={installation.exe_sha256}>
            {shortHash}…{installation.exe_sha256.slice(-8)}
          </span>
          <button type="button" className="molo-btn molo-btn-ghost" onClick={copyHash}>
            {copied ? RU.diagnostics.copied : RU.diagnostics.copy}
          </button>
        </div>
      </div>

      <div style={{ marginTop: 12 }}>
        <div className="molo-stat-label">{RU.diagnostics.plugins}</div>
        <div className="molo-plugins-list">
          {installation.capabilities.all_plugins.map((plugin) => (
            <span key={plugin} className="molo-pill molo-mono">
              {plugin}
            </span>
          ))}
          {installation.capabilities.dlcs.length === 0 ? (
            <span className="molo-pill molo-pill-amber">{RU.diagnostics.zeroDlcs}</span>
          ) : (
            installation.capabilities.dlcs.map((dlc) => (
              <span key={dlc} className="molo-pill molo-pill-ok">
                {dlc}
              </span>
            ))
          )}
        </div>
      </div>

      {installation.health_checks.length > 0 && (
        <div className="molo-health-list">
          {installation.health_checks.map((chk) => (
            <div key={chk.code} className={`molo-health-item molo-health-${chk.level}`}>
              {chk.message}
            </div>
          ))}
        </div>
      )}
    </section>
  );
}
