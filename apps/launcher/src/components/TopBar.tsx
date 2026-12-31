import { RU } from "../i18n/ru";

export function TopBar() {
  return (
    <header className="molo-topbar">
      <div className="molo-brand">
        <div className="molo-emblem" aria-hidden="true">
          MoLo
        </div>
        <div>
          <h1 className="molo-brand-title">{RU.brandTitle}</h1>
          <p className="molo-brand-sub">{RU.brandSub}</p>
        </div>
      </div>

      <div className="molo-topbar-meta">
        <span className="molo-pill">{RU.legalTag}</span>
        <span className="molo-pill molo-pill-amber">{RU.versionBadge}</span>
      </div>
    </header>
  );
}
