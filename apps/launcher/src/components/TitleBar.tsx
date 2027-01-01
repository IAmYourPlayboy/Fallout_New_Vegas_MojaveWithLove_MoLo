import {
  closeWindow,
  minimizeWindow,
  toggleMaximizeWindow,
  type BridgeSnapshot,
  type NetSnapshot,
} from "../api";
import { RU } from "../i18n/ru";

export interface TitleBarProps {
  bridge: BridgeSnapshot;
  net: NetSnapshot;
  unreadTotal: number;
  chatOpen: boolean;
  onToggleChat: () => void;
}

export function TitleBar({
  bridge,
  net,
  unreadTotal,
  chatOpen,
  onToggleChat,
}: TitleBarProps) {
  const showOnlineBadge = net.net_enabled && net.status.kind === "connected";
  const unreadCapped = Math.min(unreadTotal, 99);

  return (
    <header className="titlebar" data-tauri-drag-region>
      <div className="titlebar-brand" data-tauri-drag-region>
        <span className="titlebar-logo" aria-hidden="true" />
        <span className="titlebar-title">{RU.brandTitle}</span>
        <span className="titlebar-version">{RU.versionBadge}</span>
      </div>

      <div className="titlebar-center" data-tauri-drag-region>
        <span className={`status-dot ${bridge.state}`} aria-hidden="true" />
        <span>{RU.bridge.statusLabel(bridge.state, bridge.pid)}</span>
        {showOnlineBadge ? (
          <span className="badge badge-ok mono" style={{ marginLeft: 8 }}>
            {RU.window.onlineBadge(net.online_total, net.in_game_total)}
          </span>
        ) : null}
      </div>

      <div className="titlebar-controls">
        <button
          type="button"
          className={`titlebar-chat-btn ${chatOpen ? "active" : ""}`}
          onClick={onToggleChat}
          title={chatOpen ? RU.window.chatOpenTitle : RU.window.chatClosedTitle}
          aria-pressed={chatOpen}
        >
          <span>{RU.window.toggleChat}</span>
          {unreadCapped > 0 ? (
            <span className="badge badge-accent mono" style={{ marginLeft: 6 }}>
              {unreadCapped}
            </span>
          ) : null}
        </button>
        <button
          type="button"
          className="win-btn"
          aria-label={RU.window.minimize}
          title={RU.window.minimize}
          onClick={() => void minimizeWindow().catch(() => {})}
        >
          ─
        </button>
        <button
          type="button"
          className="win-btn"
          aria-label={RU.window.maximize}
          title={RU.window.maximize}
          onClick={() => void toggleMaximizeWindow().catch(() => {})}
        >
          □
        </button>
        <button
          type="button"
          className="win-btn close"
          aria-label={RU.window.close}
          title={RU.window.close}
          onClick={() => void closeWindow().catch(() => {})}
        >
          ✕
        </button>
      </div>
    </header>
  );
}
