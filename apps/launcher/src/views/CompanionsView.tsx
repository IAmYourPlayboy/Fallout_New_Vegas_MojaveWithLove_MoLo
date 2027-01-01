import { useEffect, useState, type FormEvent } from "react";

import type { NetSnapshot, SocialProfileConfig } from "../api";
import { RU } from "../i18n/ru";

const MIN_CALLSIGN_SCALARS = 2;
const MAX_CALLSIGN_SCALARS = 24;

export interface CompanionsViewProps {
  profile: SocialProfileConfig;
  net: NetSnapshot;
  loading: boolean;
  saving: boolean;
  loadingPresence: boolean;
  error: string | null;
  notice: string | null;
  liveStatusLabel: string;
  inGame: boolean;
  onSaveProfile: (next: SocialProfileConfig) => Promise<boolean>;
  onRefreshPresence: (page?: number, inGameOnly?: boolean) => Promise<void>;
  onSendSignal: (targetPeerId: string, kind: 1 | 2, payload?: string) => Promise<boolean>;
  onToggleIgnore: (peerId: string) => Promise<void>;
}

export function CompanionsView({
  profile,
  net,
  loading,
  saving,
  loadingPresence,
  error,
  notice,
  liveStatusLabel,
  inGame,
  onSaveProfile,
  onRefreshPresence,
  onSendSignal,
  onToggleIgnore,
}: CompanionsViewProps) {
  const [callsign, setCallsign] = useState<string>(profile.callsign);
  const [shareActivity, setShareActivity] = useState<boolean>(
    profile.share_game_activity,
  );
  const [shareLocation, setShareLocation] = useState<boolean>(
    profile.share_save_location ?? false,
  );
  const [allowInvites, setAllowInvites] = useState<boolean>(
    profile.allow_invites ?? true,
  );
  const [offlineMode, setOfflineMode] = useState<boolean>(
    !(profile.net_enabled ?? true),
  );
  const [serverUrl, setServerUrl] = useState<string>(profile.server_url ?? "");
  const [fosEncoding, setFosEncoding] = useState<string>(
    profile.fos_encoding ?? "",
  );
  const [onlyInGame, setOnlyInGame] = useState<boolean>(false);

  useEffect(() => {
    setCallsign(profile.callsign);
    setShareActivity(profile.share_game_activity);
    setShareLocation(profile.share_save_location ?? false);
    setAllowInvites(profile.allow_invites ?? true);
    setOfflineMode(!(profile.net_enabled ?? true));
    setServerUrl(profile.server_url ?? "");
    setFosEncoding(profile.fos_encoding ?? "");
  }, [profile]);

  const trimmedScalars = [...callsign.trim()].length;
  const callsignValid =
    trimmedScalars >= MIN_CALLSIGN_SCALARS && trimmedScalars <= MAX_CALLSIGN_SCALARS;
  const isConnected = net.status.kind === "connected";
  const ignoreList = profile.ignore_list ?? [];

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!callsignValid) {
      return;
    }
    const cleanUrl = serverUrl.trim();
    await onSaveProfile({
      ...profile,
      callsign,
      share_game_activity: shareActivity,
      share_save_location: shareLocation,
      allow_invites: allowInvites,
      net_enabled: !offlineMode,
      server_url: cleanUrl.length > 0 ? cleanUrl : null,
      fos_encoding: fosEncoding.length > 0 ? fosEncoding : null,
      ignore_list: ignoreList,
    });
  };

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{RU.companions.heading}</h1>
          <p className="page-subtitle">{RU.companions.subtitle}</p>
        </div>
        <span className={`badge ${isConnected ? "badge-ok" : "badge-warn"}`}>
          {isConnected
            ? RU.window.onlineBadge(net.online_total, net.in_game_total)
            : RU.companions.offlineBadge}
        </span>
      </div>

      {!isConnected ? (
        <div className="banner banner-info">{RU.companions.offlineNotice}</div>
      ) : null}

      {error ? <div className="banner banner-err">{error}</div> : null}
      {notice ? <div className="banner banner-ok">{notice}</div> : null}

      <div className="grid-2">
        <section className="panel">
          <div className="panel-header">
            <h2 className="panel-title">{RU.companions.profileHeading}</h2>
            {net.peer_tag ? (
              <span className="badge badge-accent mono">#{net.peer_tag}</span>
            ) : null}
          </div>

          <form className="list-stack" onSubmit={(e) => void handleSubmit(e)}>
            <div className="field">
              <div className="panel-header">
                <label htmlFor="companion-callsign" className="field-label">
                  {RU.companions.callsignLabel}
                </label>
                <span
                  className="muted mono"
                  style={
                    trimmedScalars > MAX_CALLSIGN_SCALARS
                      ? { color: "var(--err)" }
                      : undefined
                  }
                >
                  {trimmedScalars}/{MAX_CALLSIGN_SCALARS}
                </span>
              </div>
              <input
                id="companion-callsign"
                type="text"
                className="input"
                value={callsign}
                disabled={loading || saving}
                onChange={(e) => setCallsign(e.target.value)}
                placeholder={RU.companions.callsignPlaceholder}
              />
            </div>

            <div className="field">
              <label htmlFor="companion-server-url" className="field-label">
                {RU.companions.serverUrlLabel}
              </label>
              <input
                id="companion-server-url"
                type="text"
                className="input mono"
                value={serverUrl}
                disabled={loading || saving || offlineMode}
                onChange={(e) => setServerUrl(e.target.value)}
                placeholder={RU.companions.serverUrlPlaceholder}
              />
            </div>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={offlineMode}
                disabled={loading || saving}
                onChange={(e) => setOfflineMode(e.target.checked)}
              />
              <span>{RU.companions.offlineModeLabel}</span>
            </label>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={shareActivity}
                disabled={loading || saving}
                onChange={(e) => setShareActivity(e.target.checked)}
              />
              <span>{RU.companions.shareActivityLabel}</span>
            </label>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={shareLocation}
                disabled={loading || saving || !shareActivity}
                onChange={(e) => setShareLocation(e.target.checked)}
              />
              <span>{RU.companions.shareLocationLabel}</span>
            </label>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={allowInvites}
                disabled={loading || saving}
                onChange={(e) => setAllowInvites(e.target.checked)}
              />
              <span>{RU.companions.allowInvitesLabel}</span>
            </label>

            <div className="field">
              <label htmlFor="companion-fos-encoding" className="field-label">
                {RU.companions.fosEncodingLabel}
              </label>
              <select
                id="companion-fos-encoding"
                className="select"
                value={fosEncoding}
                disabled={loading || saving}
                onChange={(e) => setFosEncoding(e.target.value)}
              >
                <option value="">{RU.companions.fosEncodingAuto}</option>
                <option value="CP1251">CP1251 (Кириллица / SteamPCR RU)</option>
                <option value="CP1250">CP1250 (PL / CZ / Central Europe)</option>
                <option value="CP1252">CP1252 (EN / Western)</option>
              </select>
            </div>

            <div className="kv-box">
              <span className="kv-label">{RU.companions.currentStatusLabel}</span>
              <span className="kv-value">
                <span
                  className={`status-dot ${inGame ? "connected" : ""}`}
                  style={{ display: "inline-block", marginRight: 8 }}
                  aria-hidden="true"
                />
                {liveStatusLabel}
              </span>
            </div>

            {net.current_location ? (
              <div className="kv-box">
                <span className="kv-label">{RU.companions.currentLocationLabel}</span>
                <span className="kv-value">{net.current_location}</span>
              </div>
            ) : null}

            <div className="btn-row">
              <button
                type="submit"
                className="btn btn-primary"
                disabled={loading || saving || !callsignValid}
              >
                {RU.companions.saveProfileBtn}
              </button>
            </div>
          </form>
        </section>

        <section className="panel">
          <div className="panel-header">
            <h2 className="panel-title">{RU.companions.rosterHeading}</h2>
            <div className="btn-row">
              <label className="checkbox-row" style={{ fontSize: 12 }}>
                <input
                  type="checkbox"
                  checked={onlyInGame}
                  disabled={!isConnected || loadingPresence}
                  onChange={(e) => {
                    const next = e.target.checked;
                    setOnlyInGame(next);
                    if (isConnected) {
                      void onRefreshPresence(0, next);
                    }
                  }}
                />
                <span>{RU.companions.onlyInGameLabel}</span>
              </label>
              <button
                type="button"
                className="btn btn-sm"
                disabled={!isConnected || loadingPresence}
                onClick={() => void onRefreshPresence(0, onlyInGame)}
              >
                {RU.companions.refreshRosterBtn}
              </button>
            </div>
          </div>

          <div className="list-stack">
            <div className="list-card selected">
              <div>
                <div style={{ fontWeight: 600 }}>
                  {profile.callsign}
                  {net.peer_tag ? (
                    <span className="muted mono">#{net.peer_tag}</span>
                  ) : null}{" "}
                  <span className="badge badge-accent" style={{ marginLeft: 6 }}>
                    {RU.companions.youTag}
                  </span>
                </div>
                <div className="muted">
                  {liveStatusLabel}
                  {net.current_location ? ` · ${net.current_location}` : ""}
                </div>
              </div>
              <span className={`badge ${inGame ? "badge-ok" : "badge-info"}`}>
                {inGame ? RU.modules.active : RU.companions.statusInLauncher}
              </span>
            </div>

            {net.presence
              .filter((peer) => peer.peer_id !== net.peer_id)
              .map((peer) => {
                const ignored = ignoreList.includes(peer.peer_id);
                return (
                  <div key={peer.peer_id} className="list-card">
                    <div>
                      <div style={{ fontWeight: 600 }}>
                        {peer.callsign}
                        <span className="muted mono">#{peer.peer_tag}</span>{" "}
                        <span className="badge mono" style={{ marginLeft: 4 }}>
                          {RU.editionWireShort(peer.edition)}
                        </span>
                      </div>
                      <div className="muted">
                        {peer.in_game ? "В Мохаве" : RU.companions.statusInLauncher}
                        {peer.location ? ` · ${peer.location}` : ""}
                      </div>
                    </div>
                    <div className="btn-row">
                      {peer.allow_invites ? (
                        <>
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() => void onSendSignal(peer.peer_id, 2)}
                          >
                            {RU.companions.waveBtn}
                          </button>
                          <button
                            type="button"
                            className="btn btn-sm btn-primary"
                            onClick={() =>
                              void onSendSignal(peer.peer_id, 1, "Пойдём в Мохаве!")
                            }
                          >
                            {RU.companions.inviteBtn}
                          </button>
                        </>
                      ) : null}
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => void onToggleIgnore(peer.peer_id)}
                      >
                        {ignored
                          ? RU.companions.unignoreBtn
                          : RU.companions.ignoreBtn}
                      </button>
                    </div>
                  </div>
                );
              })}

            {!isConnected ? (
              <div className="muted" style={{ paddingTop: 4 }}>
                {RU.companions.rosterEmptyHint}
              </div>
            ) : null}
          </div>

          {ignoreList.length > 0 ? (
            <div style={{ marginTop: 14 }}>
              <div className="field-label" style={{ marginBottom: 6 }}>
                {RU.companions.ignoreListHeading} ({ignoreList.length}/256)
              </div>
              <div className="btn-row" style={{ flexWrap: "wrap" }}>
                {ignoreList.map((id) => (
                  <button
                    key={id}
                    type="button"
                    className="btn btn-sm mono"
                    onClick={() => void onToggleIgnore(id)}
                  >
                    {id} · {RU.companions.unignoreBtn}
                  </button>
                ))}
              </div>
            </div>
          ) : null}
        </section>
      </div>
    </>
  );
}
