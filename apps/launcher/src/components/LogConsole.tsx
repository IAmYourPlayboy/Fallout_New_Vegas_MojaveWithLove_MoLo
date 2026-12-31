import { useState } from "react";

import type { LogEventPayload } from "../api/tauri";
import { RU } from "../i18n/ru";

interface LogConsoleProps {
  logs: LogEventPayload[];
}

const LEVELS = ["all", "info", "warn", "error", "debug"] as const;
type LogFilter = (typeof LEVELS)[number];

export function LogConsole({ logs }: LogConsoleProps) {
  const [filter, setFilter] = useState<LogFilter>("all");

  const visible =
    filter === "all" ? logs : logs.filter((entry) => entry.level.toLowerCase() === filter);

  return (
    <section className="molo-card">
      <div className="molo-card-header">
        <h2 className="molo-card-title">{RU.logs.heading}</h2>
        <div className="molo-row">
          {LEVELS.map((lvl) => (
            <button
              key={lvl}
              type="button"
              className={`molo-btn ${filter === lvl ? "" : "molo-btn-ghost"}`}
              onClick={() => setFilter(lvl)}
              style={{ padding: "4px 9px", fontSize: 11 }}
            >
              {lvl === "all" ? RU.logs.filterAll : lvl.toUpperCase()}
            </button>
          ))}
        </div>
      </div>

      <div className="molo-console" role="log" aria-live="polite">
        {visible.length === 0 ? (
          <div className="molo-log-empty">{RU.logs.empty}</div>
        ) : (
          visible.map((entry, idx) => {
            const lvl = entry.level.toLowerCase();
            return (
              <div key={`${entry.module}-${idx}`} className="molo-log-line">
                <span className={`molo-log-level molo-log-${lvl}`}>{lvl}</span>
                <span className="molo-log-mod">[{entry.module}]</span>
                <span className="molo-log-msg">{entry.message}</span>
              </div>
            );
          })
        )}
      </div>
    </section>
  );
}
