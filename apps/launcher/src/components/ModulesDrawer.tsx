import type { CoreHelloPayload } from "../api/tauri";
import { RU } from "../i18n/ru";

interface ModulesDrawerProps {
  hello: CoreHelloPayload | null;
}

export function ModulesDrawer({ hello }: ModulesDrawerProps) {
  const activeIds = new Set(
    (hello?.modules ?? []).filter((m) => m.status === "active").map((m) => m.id),
  );

  return (
    <section className="molo-card">
      <div className="molo-card-header">
        <h2 className="molo-card-title">{RU.modules.heading}</h2>
      </div>

      <div className="molo-modules-list">
        {RU.modules.planned.map((mod) => {
          const isActive = activeIds.has(mod.id);
          return (
            <div
              key={mod.id}
              className={`molo-module-row ${isActive ? "molo-module-row-active" : ""}`}
            >
              <div>
                <div className="molo-module-title">
                  {mod.title}{" "}
                  <span className="molo-mono" style={{ color: "var(--text-muted)", fontSize: 11 }}>
                    ({mod.version})
                  </span>
                </div>
                <div className="molo-module-desc">{mod.desc}</div>
              </div>

              {mod.implemented ? (
                <span className={`molo-pill ${isActive ? "molo-pill-ok" : "molo-pill-amber"}`}>
                  {isActive ? RU.modules.active : RU.modules.standby}
                </span>
              ) : (
                <span className="molo-pill">{mod.milestone} · {RU.modules.roadmap}</span>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}
