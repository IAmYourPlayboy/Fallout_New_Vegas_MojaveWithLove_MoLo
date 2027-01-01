import { useState, type FormEvent } from "react";

import type { NetSnapshot } from "../api";
import {
  MAX_CHAT_MESSAGE_BYTES,
  MAX_CHAT_MESSAGE_CHARS,
  utf8ByteLength,
} from "../hooks/useSocial";
import { BUILTIN_CHANNELS, RU } from "../i18n/ru";

export interface GlobalChatDockProps {
  callsign: string;
  liveStatusLabel: string;
  net: NetSnapshot;
  chatError: string | null;
  loadingOlder: boolean;
  onSwitchChannel: (channelId: number) => Promise<void>;
  onSend: (body: string) => Promise<boolean>;
  onRetryOutbox: (clientMsgId: string) => Promise<void>;
  onLoadOlder: () => Promise<void>;
  onSendSignal: (targetPeerId: string, kind: 1 | 2, payload?: string) => Promise<boolean>;
  onDismissInvite: (signalId: string) => Promise<void>;
  onManualReconnect: () => Promise<void>;
  onClearLocal: () => void;
}

function escapeRegExp(raw: string): string {
  return raw.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function isMentionOfSelf(
  body: string,
  callsign: string,
  peerTag: string | null,
): boolean {
  const cs = callsign.trim();
  if (cs.length < 2) {
    return false;
  }
  const escaped = escapeRegExp(cs);
  const re = new RegExp(
    `(?:^|[^\\p{L}\\p{N}_-])@${escaped}(?:#([0-9a-f]{4}))?(?=$|[^\\p{L}\\p{N}_-])`,
    "giu",
  );
  const myTag = peerTag?.toLowerCase() ?? null;
  for (const match of body.matchAll(re)) {
    const mentionedTag = match[1]?.toLowerCase();
    if (mentionedTag === undefined) {
      return true;
    }
    if (myTag !== null && mentionedTag === myTag) {
      return true;
    }
  }
  return false;
}

export function GlobalChatDock({
  callsign,
  liveStatusLabel,
  net,
  chatError,
  loadingOlder,
  onSwitchChannel,
  onSend,
  onRetryOutbox,
  onLoadOlder,
  onSendSignal,
  onDismissInvite,
  onManualReconnect,
  onClearLocal,
}: GlobalChatDockProps) {
  const [draft, setDraft] = useState<string>("");

  const activeCh = net.active_channel_id;
  const activeChannelMeta = BUILTIN_CHANNELS[activeCh] ?? BUILTIN_CHANNELS[0];
  const messages = net.messages[activeCh] ?? [];
  const channelOutbox = net.outbox.filter((o) => o.channel_id === activeCh);
  const slowmodeSec = net.channel_slowmodes[activeCh] ?? 0;

  const trimmed = draft.trim();
  const charCount = [...trimmed].length;
  const byteCount = utf8ByteLength(trimmed);
  const overLimit =
    charCount > MAX_CHAT_MESSAGE_CHARS || byteCount > MAX_CHAT_MESSAGE_BYTES;

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    void onSend(draft).then((ok) => {
      if (ok) {
        setDraft("");
      }
    });
  };

  const insertMention = (author: string, tag: string) => {
    const token = tag ? `@${author}#${tag} ` : `@${author} `;
    setDraft((prev) => (prev.endsWith(" ") || prev.length === 0 ? `${prev}${token}` : `${prev} ${token}`));
  };

  const isConnected = net.status.kind === "connected";
  const earliestSeq = messages[0]?.seq ?? 0;

  return (
    <aside className="chat-dock" aria-label={RU.chat.heading}>
      <div className="chat-dock-header">
        <div className="chat-dock-title-row">
          <strong className="panel-title">{RU.chat.heading}</strong>
          <span
            className={`badge ${
              isConnected
                ? "badge-ok"
                : net.status.kind === "clock_error" ||
                    net.status.kind === "revoked" ||
                    net.status.kind === "update_required"
                  ? "badge-err"
                  : "badge-warn"
            }`}
          >
            {RU.chat.statusLabel(net.status)}
          </span>
        </div>

        <div className="chat-channel-tabs" role="tablist" aria-label="Каналы чата">
          {BUILTIN_CHANNELS.map((ch) => {
            const unread = net.unread_counts[ch.id] ?? 0;
            const active = activeCh === ch.id;
            return (
              <button
                key={ch.id}
                type="button"
                role="tab"
                aria-selected={active}
                className={`chat-channel-tab ${active ? "active" : ""}`}
                onClick={() => void onSwitchChannel(ch.id)}
              >
                <span>{ch.label}</span>
                {unread > 0 && !active ? (
                  <span className="badge badge-accent mono">{Math.min(unread, 99)}</span>
                ) : null}
              </button>
            );
          })}
        </div>

        <div className="chat-dock-title-row">
          <div className="muted">
            <strong style={{ color: "var(--text-primary)" }}>
              {callsign}
              {net.peer_tag ? `#${net.peer_tag}` : ""}
            </strong>{" "}
            · {liveStatusLabel}
            {slowmodeSec > 0 ? ` · slowmode ${slowmodeSec}с` : ""}
          </div>
          {!isConnected && messages.length > 0 ? (
            <button type="button" className="btn btn-sm" onClick={onClearLocal}>
              {RU.chat.clearBtn}
            </button>
          ) : null}
        </div>
      </div>

      {net.motd.length > 0 ? (
        <div className="banner banner-info" style={{ margin: "8px 12px 0" }}>
          {net.motd}
        </div>
      ) : null}

      {net.update_recommended ? (
        <div className="banner banner-warn" style={{ margin: "8px 12px 0" }}>
          {RU.chat.updateRecommendedBanner}
        </div>
      ) : null}

      {net.read_only ? (
        <div className="banner banner-warn" style={{ margin: "8px 12px 0" }}>
          {RU.chat.readOnlyBanner}
        </div>
      ) : null}

      {net.status.kind === "clock_error" ? (
        <div className="banner banner-err" style={{ margin: "8px 12px 0" }}>
          {RU.chat.clockErrorBanner}
        </div>
      ) : null}

      {net.status.kind === "replaced" ? (
        <div className="banner banner-warn" style={{ margin: "8px 12px 0" }}>
          <div>{RU.chat.replacedBanner}</div>
          <button
            type="button"
            className="btn btn-sm"
            style={{ marginTop: 6 }}
            onClick={() => void onManualReconnect()}
          >
            {RU.chat.reconnectBtn}
          </button>
        </div>
      ) : null}

      {net.status.kind === "revoked" ? (
        <div className="banner banner-err" style={{ margin: "8px 12px 0" }}>
          {RU.chat.revokedBanner}
        </div>
      ) : null}

      {net.status.kind === "update_required" ? (
        <div className="banner banner-err" style={{ margin: "8px 12px 0" }}>
          {RU.chat.updateRequiredBanner}
        </div>
      ) : null}

      {net.pending_invites.length > 0 ? (
        <div style={{ padding: "8px 12px 0", display: "flex", flexDirection: "column", gap: 6 }}>
          {net.pending_invites.map((sig) => {
            const who = `${sig.from_callsign}#${sig.from_tag}`;
            const title =
              sig.kind === 1
                ? RU.chat.inviteIncomingTitle(who)
                : RU.chat.waveIncomingTitle(who);
            return (
              <div key={sig.signal_id} className="signal-toast" role="status">
                <div style={{ fontWeight: 600, fontSize: 12 }}>{title}</div>
                {sig.payload_utf8.length > 0 ? (
                  <div className="muted" style={{ fontSize: 11.5 }}>
                    {sig.payload_utf8}
                  </div>
                ) : null}
                <div className="btn-row">
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    onClick={() => {
                      void onSendSignal(sig.from_peer_id, 2).then((ok) => {
                        if (ok) {
                          void onDismissInvite(sig.signal_id);
                        }
                      });
                    }}
                  >
                    {RU.chat.waveReplyBtn}
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={() => void onDismissInvite(sig.signal_id)}
                  >
                    {RU.chat.dismissBtn}
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      ) : null}

      <div className="chat-messages" role="log" aria-live="polite">
        {isConnected && earliestSeq > 1 ? (
          <button
            type="button"
            className="btn btn-sm"
            disabled={loadingOlder}
            onClick={() => void onLoadOlder()}
          >
            {RU.chat.loadOlderBtn}
          </button>
        ) : null}

        {messages.length === 0 ? (
          <div className="muted">{RU.chat.empty}</div>
        ) : (
          messages.map((msg) => {
            const mentioned = isMentionOfSelf(msg.body, callsign, net.peer_tag);
            return (
              <div key={`${msg.channel_id}-${msg.seq}`}>
                {msg.gap_before ? (
                  <div className="chat-gap-divider">{RU.chat.gapDivider}</div>
                ) : null}
                <article className={`chat-msg ${mentioned ? "mention" : ""}`}>
                  <div className="chat-msg-meta">
                    <button
                      type="button"
                      className="chat-msg-author"
                      onClick={() => insertMention(msg.callsign, msg.author_tag)}
                      title={`Упомянуть @${msg.callsign}#${msg.author_tag}`}
                    >
                      {msg.callsign}
                      <span className="muted mono">#{msg.author_tag}</span>
                    </button>
                    <span className="chat-msg-seq">
                      {msg.edition > 0 ? `${RU.editionWireShort(msg.edition)} · ` : ""}
                      {RU.chat.seqPrefix} #{msg.seq}
                    </span>
                  </div>
                  <p className="chat-msg-body">{msg.body}</p>
                </article>
              </div>
            );
          })
        )}

        {channelOutbox.length > 0 ? (
          <div className="chat-outbox-list">
            <div className="muted" style={{ fontSize: 11 }}>
              {RU.chat.outboxHeading} ({channelOutbox.length})
            </div>
            {channelOutbox.map((item) => (
              <article key={item.client_msg_id} className="chat-msg chat-msg-outbox">
                <div className="chat-msg-meta">
                  <span className="muted">
                    {item.status.kind === "pending"
                      ? RU.chat.outboxPending
                      : item.status.kind === "sending"
                        ? RU.chat.outboxSending
                        : item.status.reason}
                  </span>
                  {item.status.kind === "failed" ? (
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => void onRetryOutbox(item.client_msg_id)}
                    >
                      {RU.chat.retryBtn}
                    </button>
                  ) : null}
                </div>
                <p className="chat-msg-body">{item.body}</p>
              </article>
            ))}
          </div>
        ) : null}
      </div>

      <form className="chat-composer" onSubmit={handleSubmit}>
        {chatError ? <div className="banner banner-err">{chatError}</div> : null}
        <textarea
          className="textarea"
          rows={2}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          placeholder={RU.chat.inputPlaceholder(activeChannelMeta.label)}
          aria-label={RU.chat.heading}
        />
        <div className="chat-composer-footer">
          <span
            className="muted mono"
            style={overLimit ? { color: "var(--err)" } : undefined}
          >
            {RU.chat.charsCounter(
              charCount,
              MAX_CHAT_MESSAGE_CHARS,
              byteCount,
              MAX_CHAT_MESSAGE_BYTES,
            )}
          </span>
          <button
            type="submit"
            className="btn btn-primary btn-sm"
            disabled={trimmed.length === 0 || net.read_only}
          >
            {RU.chat.sendBtn}
          </button>
        </div>
      </form>
    </aside>
  );
}
