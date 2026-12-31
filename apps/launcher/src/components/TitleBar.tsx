import {
  closeWindow,
  minimizeWindow,
  toggleMaximizeWindow,
  type BridgeSnapshot,
} from "../api/tauri";
import { RU } from "../i18n/ru";

export interface TitleBarProps {
  bridge: BridgeSnapshot;
  chatOpen: boolean;
  onToggleChat: () => void;
}

export function TitleBar({ bridge, chatOpen, onToggleChat }: TitleBarProps) {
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
      </div>

      <div className="titlebar-controls">
        <button
          type="button"
          className={`titlebar-chat-btn ${chatOpen ? "active" : ""}`}
          onClick={onToggleChat}
          title={chatOpen ? RU.window.chatOpenTitle : RU.window.chatClosedTitle}
          aria-pressed={chatOpen}
        >
          {RU.window.toggleChat}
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
