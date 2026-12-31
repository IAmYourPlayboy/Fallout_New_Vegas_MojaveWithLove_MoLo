import { useState, type FormEvent } from "react";

import {
  MAX_CHAT_MESSAGE_LENGTH,
  type LocalChatMessage,
} from "../hooks/useSocialPreview";
import { RU } from "../i18n/ru";

export interface GlobalChatDockProps {
  callsign: string;
  liveStatusLabel: string;
  messages: LocalChatMessage[];
  chatError: string | null;
  onSend: (body: string) => boolean;
  onClear: () => void;
}

export function GlobalChatDock({
  callsign,
  liveStatusLabel,
  messages,
  chatError,
  onSend,
  onClear,
}: GlobalChatDockProps) {
  const [draft, setDraft] = useState<string>("");

  const charCount = [...draft.trim()].length;

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (onSend(draft)) {
      setDraft("");
    }
  };

  return (
    <aside className="chat-dock" aria-label={RU.chat.heading}>
      <div className="chat-dock-header">
        <div className="chat-dock-title-row">
          <strong className="panel-title">{RU.chat.heading}</strong>
          <span className="badge badge-warn">{RU.chat.offlineBadge}</span>
        </div>
        <div className="chat-dock-title-row">
          <span className="muted mono">{RU.chat.channelLabel}</span>
          <button
            type="button"
            className="btn btn-sm"
            onClick={onClear}
            disabled={messages.length === 0}
          >
            {RU.chat.clearBtn}
          </button>
        </div>
        <div className="muted">
          <strong style={{ color: "var(--text-primary)" }}>{callsign}</strong> ·{" "}
          {liveStatusLabel}
        </div>
      </div>

      <div className="chat-messages" role="log" aria-live="polite">
        {messages.length === 0 ? (
          <div className="muted">{RU.chat.empty}</div>
        ) : (
          messages.map((msg) => (
            <article key={msg.seq} className="chat-msg">
              <div className="chat-msg-meta">
                <span className="chat-msg-author">{msg.author}</span>
                <span className="chat-msg-seq">
                  {RU.chat.seqPrefix} #{msg.seq}
                </span>
              </div>
              <p className="chat-msg-body">{msg.body}</p>
            </article>
          ))
        )}
      </div>

      <form className="chat-composer" onSubmit={handleSubmit}>
        {chatError ? <div className="banner banner-err">{chatError}</div> : null}
        <textarea
          className="textarea"
          rows={2}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          placeholder={RU.chat.inputPlaceholder}
          aria-label={RU.chat.heading}
        />
        <div className="chat-composer-footer">
          <span
            className="muted mono"
            style={
              charCount > MAX_CHAT_MESSAGE_LENGTH
                ? { color: "var(--err)" }
                : undefined
            }
          >
            {RU.chat.charsCounter(charCount, MAX_CHAT_MESSAGE_LENGTH)}
          </span>
          <button
            type="submit"
            className="btn btn-primary btn-sm"
            disabled={draft.trim().length === 0}
          >
            {RU.chat.sendBtn}
          </button>
        </div>
      </form>
    </aside>
  );
}
