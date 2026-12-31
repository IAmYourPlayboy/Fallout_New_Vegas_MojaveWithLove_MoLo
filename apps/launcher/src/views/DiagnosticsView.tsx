import { useEffect, useMemo, useRef, useState } from "react";

import type { BridgeSnapshot, GameInstallation } from "../api/tauri";
import type { PingStats } from "../hooks/useMoLoBridge";
import { RU } from "../i18n/ru";

export interface DiagnosticsViewProps {
  installation: GameInstallation | null;
  bridge: BridgeSnapshot;
  pingStats: PingStats;
  pinging: boolean;
  onPing: () => void;
  onClearLogs: () => void;
  onOpenLogs: () => void;
}

type LogLevelFilter = "all" | "info" | "warn" | "error" | "debug";

const LEVEL_FILTERS: Array<{ id: LogLevelFilter; label: string }> = [
  { id: "all", label: RU.logs.filterAll },
  { id: "info", label: "INFO" },
  { id: "warn", label: "WARN" },
  { id: "error", label: "ERROR" },
  { id: "debug", label: "DEBUG" },
];

export function DiagnosticsView({
  installation,
  bridge,
  pingStats,
  pinging,
  onPing,
  onClearLogs,
  onOpenLogs,
}: DiagnosticsViewProps) {
  const [copied, setCopied] = useState<boolean>(false);
  const [levelFilter, setLevelFilter] = useState<LogLevelFilter>("all");
  const [search, setSearch] = useState<string>("");
  const [autoScroll, setAutoScroll] = useState<boolean>(true);
  const copyTimerRef = useRef<number | null>(null);
  const consoleRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const filteredLogs = useMemo(() => {
    const q = search.trim().toLowerCase();
    return bridge.logs.filter((entry) => {
      if (levelFilter !== "all" && entry.level.toLowerCase() !== levelFilter) {
        return false;
      }
      if (q.length > 0) {
        return (
          entry.module.toLowerCase().includes(q) ||
          entry.message.toLowerCase().includes(q)
        );
      }
      return true;
    });
  }, [bridge.logs, levelFilter, search]);

  useEffect(() => {
    if (autoScroll && consoleRef.current) {
      consoleRef.current.scrollTop = consoleRef.current.scrollHeight;
    }
  }, [filteredLogs, autoScroll]);

  const handleCopySha = () => {
    if (!installation) {
      return;
    }
    const clipboard = navigator.clipboard;
    if (clipboard) {
      void clipboard
        .writeText(installation.exe_sha256)
        .then(() => {
          setCopied(true);
          if (copyTimerRef.current !== null) {
            window.clearTimeout(copyTimerRef.current);
          }
          copyTimerRef.current = window.setTimeout(() => {
            setCopied(false);
          }, 1500);
        })
        .catch(() => {});
    }
  };

  const isConnected = bridge.state === "connected";

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{RU.diagnostics.pageHeading}</h1>
          <p className="page-subtitle">
            {RU.bridge.statusLabel(bridge.state, bridge.pid)}
          </p>
        </div>
        <div className="btn-row">
          <button
            type="button"
            className="btn btn-primary"
            disabled={!isConnected || pinging}
            onClick={onPing}
          >
            {RU.bridge.pingBtn}
          </button>
          <button type="button" className="btn" onClick={onOpenLogs}>
            {RU.bridge.openLogs}
          </button>
        </div>
      </div>

      {installation ? (
        <section className="panel">
          <div className="panel-header">
            <h2 className="panel-title">{RU.diagnostics.heading}</h2>
            <span className="badge badge-accent">
              {RU.editionBadge(installation.edition, installation.steam_app_id)}
            </span>
          </div>

          <div className="kv-grid">
            <div className="kv-box">
              <span className="kv-label">{RU.diagnostics.version}</span>
              <span className="kv-value mono">
                {installation.exe_version ?? RU.diagnostics.unknownVersion}
              </span>
            </div>
            <div className="kv-box">
              <span className="kv-label">{RU.diagnostics.size}</span>
              <span className="kv-value mono">
                {(installation.exe_size_bytes / (1024 * 1024)).toFixed(2)} МБ
              </span>
            </div>
            <div className="kv-box">
              <span className="kv-label">{RU.diagnostics.laa4gb}</span>
              <span className="kv-value">
                {installation.is_laa_4gb
                  ? RU.diagnostics.laaYes
                  : RU.diagnostics.laaNo}
              </span>
            </div>
            <div className="kv-box">
              <span className="kv-label">{RU.diagnostics.xnvse}</span>
              <span className="kv-value">
                {bridge.hello?.xnvse_active
                  ? RU.diagnostics.xnvseActive
                  : installation.xnvse.installed
                    ? RU.diagnostics.xnvseInstalled
                    : RU.diagnostics.xnvseAbsent}
              </span>
            </div>
          </div>

          <div className="kv-box">
            <div className="panel-header">
              <span className="kv-label">{RU.diagnostics.sha256}</span>
              <button type="button" className="btn btn-sm" onClick={handleCopySha}>
                {copied ? RU.diagnostics.copied : RU.diagnostics.copy}
              </button>
            </div>
            <span className="kv-value mono" style={{ fontSize: 12 }}>
              {installation.exe_sha256}
            </span>
          </div>

          {installation.health_checks.length > 0 ? (
            <div className="list-stack">
              <span className="field-label">{RU.diagnostics.healthHeading}</span>
              {installation.health_checks.map((hc) => (
                <div
                  key={hc.code}
                  className={`banner ${
                    hc.level === "error"
                      ? "banner-err"
                      : hc.level === "warning"
                        ? "banner-warn"
                        : "banner-ok"
                  }`}
                >
                  <strong className="mono">{hc.code}</strong>: {hc.message}
                </div>
              ))}
            </div>
          ) : null}
        </section>
      ) : null}

      <section className="panel">
        <div className="panel-header">
          <h2 className="panel-title">{RU.diagnostics.pingHistoryHeading}</h2>
          <span className="muted mono">
            {RU.diagnostics.pingCount}: {pingStats.samples.length}
          </span>
        </div>
        <div className="kv-grid">
          <div className="kv-box">
            <span className="kv-label">{RU.bridge.rttLabel}</span>
            <span className="kv-value mono">
              {pingStats.last !== null ? `${pingStats.last} мс` : RU.bridge.noLatency}
            </span>
          </div>
          <div className="kv-box">
            <span className="kv-label">{RU.diagnostics.pingAvg}</span>
            <span className="kv-value mono">
              {pingStats.avg !== null ? `${pingStats.avg} мс` : RU.bridge.noLatency}
            </span>
          </div>
          <div className="kv-box">
            <span className="kv-label">{RU.diagnostics.pingMin}</span>
            <span className="kv-value mono">
              {pingStats.min !== null ? `${pingStats.min} мс` : RU.bridge.noLatency}
            </span>
          </div>
          <div className="kv-box">
            <span className="kv-label">{RU.diagnostics.pingMax}</span>
            <span className="kv-value mono">
              {pingStats.max !== null ? `${pingStats.max} мс` : RU.bridge.noLatency}
            </span>
          </div>
        </div>
      </section>

      <section className="panel">
        <div className="panel-header">
          <h2 className="panel-title">{RU.logs.heading}</h2>
          <div className="btn-row">
            {LEVEL_FILTERS.map((f) => (
              <button
                key={f.id}
                type="button"
                className={`btn btn-sm ${levelFilter === f.id ? "btn-primary" : ""}`}
                onClick={() => setLevelFilter(f.id)}
              >
                {f.label}
              </button>
            ))}
          </div>
        </div>

        <div className="panel-header">
          <input
            type="search"
            className="input"
            style={{ maxWidth: 320 }}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={RU.logs.searchPlaceholder}
            aria-label={RU.logs.searchPlaceholder}
          />
          <div className="btn-row">
            <label className="checkbox-row" style={{ fontSize: 12 }}>
              <input
                type="checkbox"
                checked={autoScroll}
                onChange={(e) => setAutoScroll(e.target.checked)}
              />
              <span>{RU.logs.autoScroll}</span>
            </label>
            <button
              type="button"
              className="btn btn-sm"
              onClick={onClearLogs}
              disabled={bridge.logs.length === 0}
            >
              {RU.logs.clearBtn}
            </button>
          </div>
        </div>

        <div
          ref={consoleRef}
          className="log-console"
          role="log"
          aria-live="polite"
        >
          {filteredLogs.length === 0 ? (
            <div className="muted">{RU.logs.empty}</div>
          ) : (
            filteredLogs.map((entry, idx) => (
              <div key={`${entry.module}-${idx}`} className="log-line">
                <span className={`log-lvl-${entry.level.toLowerCase()}`}>
                  [{entry.level.toUpperCase()}]
                </span>
                <span className="muted">[{entry.module}]</span>
                <span>{entry.message}</span>
              </div>
            ))
          )}
        </div>
      </section>
    </>
  );
}
