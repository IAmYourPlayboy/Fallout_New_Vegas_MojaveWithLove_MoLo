import { useEffect, useState, type FormEvent } from "react";

import type { SocialProfileConfig } from "../api";
import { RU } from "../i18n/ru";

const MIN_CALLSIGN_SCALARS = 2;
const MAX_CALLSIGN_SCALARS = 24;

export interface CompanionsViewProps {
  profile: SocialProfileConfig;
  loading: boolean;
  saving: boolean;
  error: string | null;
  notice: string | null;
  liveStatusLabel: string;
  inGame: boolean;
  onSaveProfile: (next: SocialProfileConfig) => Promise<boolean>;
}

export function CompanionsView({
  profile,
  loading,
  saving,
  error,
  notice,
  liveStatusLabel,
  inGame,
  onSaveProfile,
}: CompanionsViewProps) {
  const [callsign, setCallsign] = useState<string>(profile.callsign);
  const [shareActivity, setShareActivity] = useState<boolean>(
    profile.share_game_activity,
  );

  useEffect(() => {
    setCallsign(profile.callsign);
    setShareActivity(profile.share_game_activity);
  }, [profile]);

  const trimmedScalars = [...callsign.trim()].length;
  const callsignValid =
    trimmedScalars >= MIN_CALLSIGN_SCALARS && trimmedScalars <= MAX_CALLSIGN_SCALARS;

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!callsignValid) {
      return;
    }
    await onSaveProfile({
      ...profile,
      callsign,
      share_game_activity: shareActivity,
    });
  };

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{RU.companions.heading}</h1>
          <p className="page-subtitle">{RU.companions.subtitle}</p>
        </div>
        <span className="badge badge-warn">{RU.companions.offlineBadge}</span>
      </div>

      <div className="banner banner-info">{RU.companions.offlineNotice}</div>

      {error ? <div className="banner banner-err">{error}</div> : null}
      {notice ? <div className="banner banner-ok">{notice}</div> : null}

      <div className="grid-2">
        <section className="panel">
          <h2 className="panel-title">{RU.companions.profileHeading}</h2>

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

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={shareActivity}
                disabled={loading || saving}
                onChange={(e) => setShareActivity(e.target.checked)}
              />
              <span>{RU.companions.shareActivityLabel}</span>
            </label>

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
            <span className="badge mono">1</span>
          </div>

          <div className="list-stack">
            <div className="list-card selected">
              <div>
                <div style={{ fontWeight: 600 }}>
                  {profile.callsign}{" "}
                  <span className="badge badge-accent" style={{ marginLeft: 6 }}>
                    {RU.companions.youTag}
                  </span>
                </div>
                <div className="muted">{liveStatusLabel}</div>
              </div>
              <span className={`badge ${inGame ? "badge-ok" : "badge-info"}`}>
                {inGame ? RU.modules.active : RU.companions.statusInLauncher}
              </span>
            </div>

            <div className="muted" style={{ paddingTop: 4 }}>
              {RU.companions.rosterEmptyHint}
            </div>
          </div>
        </section>
      </div>
    </>
  );
}
