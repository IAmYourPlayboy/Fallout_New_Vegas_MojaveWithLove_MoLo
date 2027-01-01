import type { BridgeSnapshot } from "../api";
import { RU, type NavTabId } from "../i18n/ru";

export interface SidebarProps {
  activeTab: NavTabId;
  bridge: BridgeSnapshot;
  profilesCount: number;
  logsCount: number;
  onSelectTab: (tab: NavTabId) => void;
}

const NAV_ORDER: NavTabId[] = [
  "home",
  "profiles",
  "ini",
  "plugins",
  "saves",
  "companions",
  "diagnostics",
];

export function Sidebar({
  activeTab,
  bridge,
  profilesCount,
  logsCount,
  onSelectTab,
}: SidebarProps) {
  return (
    <aside className="sidebar">
      <nav className="sidebar-nav" aria-label={RU.brandShort}>
        {NAV_ORDER.map((tabId) => {
          const isActive = activeTab === tabId;
          const badge =
            tabId === "profiles" && profilesCount > 0
              ? String(profilesCount)
              : tabId === "diagnostics" && logsCount > 0
                ? String(logsCount)
                : null;
          return (
            <button
              key={tabId}
              type="button"
              className={`nav-item ${isActive ? "active" : ""}`}
              aria-current={isActive ? "page" : undefined}
              onClick={() => onSelectTab(tabId)}
            >
              <span className="nav-item-label">{RU.nav[tabId]}</span>
              {badge !== null ? (
                <span className="nav-badge" aria-hidden="true">
                  {badge}
                </span>
              ) : null}
            </button>
          );
        })}
      </nav>

      <div className="sidebar-footer">
        <div className="status-pill">
          <span className={`status-dot ${bridge.state}`} aria-hidden="true" />
          <span>{RU.bridge.statusLabel(bridge.state, bridge.pid)}</span>
        </div>
        <div className="legal-footnote">{RU.legalTag}</div>
      </div>
    </aside>
  );
}
