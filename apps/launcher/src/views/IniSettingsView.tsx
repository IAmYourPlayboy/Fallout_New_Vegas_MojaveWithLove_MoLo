import { useEffect, useState } from "react";

import type { GameIniSettings, IniReadResponse } from "../api";
import { RU } from "../i18n/ru";

export interface IniSettingsViewProps {
  response: IniReadResponse | null;
  draft: GameIniSettings;
  dirty: boolean;
  loading: boolean;
  saving: boolean;
  restoringId: string | null;
  error: string | null;
  notice: string | null;
  onUpdateDraft: <K extends keyof GameIniSettings>(
    key: K,
    value: GameIniSettings[K],
  ) => void;
  onSave: () => Promise<boolean>;
  onReload: () => Promise<void>;
  onRestore: (backupId: string) => Promise<boolean>;
}

const RES_PRESETS: Array<{ label: string; w: number; h: number }> = [
  { label: "1280×720", w: 1280, h: 720 },
  { label: "1920×1080", w: 1920, h: 1080 },
  { label: "2560×1440", w: 2560, h: 1440 },
  { label: "3840×2160", w: 3840, h: 2160 },
];

export function IniSettingsView({
  response,
  draft,
  dirty,
  loading,
  saving,
  restoringId,
  error,
  notice,
  onUpdateDraft,
  onSave,
  onReload,
  onRestore,
}: IniSettingsViewProps) {
  const [widthText, setWidthText] = useState<string>(String(draft.width));
  const [heightText, setHeightText] = useState<string>(String(draft.height));
  const [worldFovText, setWorldFovText] = useState<string>(String(draft.world_fov));
  const [fpFovText, setFpFovText] = useState<string>(String(draft.first_person_fov));
  const [confirmReadOnly, setConfirmReadOnly] = useState<boolean>(false);

  useEffect(() => {
    setWidthText(String(draft.width));
  }, [draft.width]);
  useEffect(() => {
    setHeightText(String(draft.height));
  }, [draft.height]);
  useEffect(() => {
    setWorldFovText(String(draft.world_fov));
  }, [draft.world_fov]);
  useEffect(() => {
    setFpFovText(String(draft.first_person_fov));
  }, [draft.first_person_fov]);

  const handleNumericChange = (
    raw: string,
    setText: (v: string) => void,
    field: "width" | "height" | "world_fov" | "first_person_fov",
  ) => {
    setText(raw);
    if (raw.trim().length === 0) {
      return;
    }
    const parsed = Number(raw);
    if (Number.isFinite(parsed)) {
      onUpdateDraft(field, parsed);
    }
  };

  const handleSaveClick = () => {
    if (response?.is_readonly && !confirmReadOnly) {
      setConfirmReadOnly(true);
      return;
    }
    setConfirmReadOnly(false);
    void onSave();
  };

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{RU.ini.heading}</h1>
          <p className="page-subtitle">{RU.ini.subtitle}</p>
        </div>
        <div className="btn-row">
          <button
            type="button"
            className="btn"
            disabled={loading || saving}
            onClick={() => {
              setConfirmReadOnly(false);
              void onReload();
            }}
          >
            {RU.ini.reloadBtn}
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={loading || saving}
            onClick={handleSaveClick}
          >
            {saving ? RU.ini.savingBtn : RU.ini.saveBtn}
          </button>
        </div>
      </div>

      {error ? <div className="banner banner-err">{error}</div> : null}
      {notice ? <div className="banner banner-ok">{notice}</div> : null}

      {confirmReadOnly ? (
        <div className="panel" role="alertdialog" aria-label={RU.ini.readonlyConfirmTitle}>
          <h2 className="panel-title">{RU.ini.readonlyConfirmTitle}</h2>
          <p className="muted" style={{ margin: "6px 0 10px" }}>
            {RU.ini.readonlyConfirmBody}
          </p>
          <div className="btn-row">
            <button
              type="button"
              className="btn btn-primary"
              disabled={saving}
              onClick={() => {
                setConfirmReadOnly(false);
                void onSave();
              }}
            >
              {RU.ini.readonlyConfirmProceed}
            </button>
            <button
              type="button"
              className="btn"
              onClick={() => setConfirmReadOnly(false)}
            >
              {RU.ini.readonlyConfirmCancel}
            </button>
          </div>
        </div>
      ) : null}

      {response ? (
        <div className="panel">
          <div className="panel-header">
            <span className="muted mono">
              {RU.ini.dirLabel}: {response.ini_dir || "—"}
            </span>
            <div className="btn-row">
              {response.is_readonly ? (
                <span className="badge badge-warn">{RU.ini.readonlyBadge}</span>
              ) : null}
              <span className="badge">
                {RU.ini.filesStatus(
                  response.fallout_ini_present,
                  response.fallout_prefs_present,
                )}
              </span>
            </div>
          </div>
          {!response.fallout_ini_present && !response.fallout_prefs_present ? (
            <div className="banner banner-warn">{RU.ini.dirMissingBanner}</div>
          ) : null}
        </div>
      ) : null}

      {loading ? (
        <div className="panel muted">{RU.ini.loading}</div>
      ) : (
        <div className="grid-2">
          <section className="panel">
            <h2 className="panel-title">{RU.ini.displaySection}</h2>

            <div className="field">
              <span className="field-label">{RU.ini.resolutionLabel}</span>
              <div className="btn-row">
                {RES_PRESETS.map((preset) => (
                  <button
                    key={preset.label}
                    type="button"
                    className={`btn btn-sm ${
                      draft.width === preset.w && draft.height === preset.h
                        ? "btn-primary"
                        : ""
                    }`}
                    onClick={() => {
                      onUpdateDraft("width", preset.w);
                      onUpdateDraft("height", preset.h);
                    }}
                  >
                    {preset.label}
                  </button>
                ))}
              </div>
            </div>

            <div className="grid-2">
              <div className="field">
                <label htmlFor="ini-width" className="field-label">
                  {RU.ini.widthLabel}
                </label>
                <input
                  id="ini-width"
                  type="number"
                  className="input mono"
                  value={widthText}
                  min={640}
                  max={7680}
                  onChange={(e) => handleNumericChange(e.target.value, setWidthText, "width")}
                  onBlur={() => setWidthText(String(draft.width))}
                />
              </div>
              <div className="field">
                <label htmlFor="ini-height" className="field-label">
                  {RU.ini.heightLabel}
                </label>
                <input
                  id="ini-height"
                  type="number"
                  className="input mono"
                  value={heightText}
                  min={480}
                  max={4320}
                  onChange={(e) => handleNumericChange(e.target.value, setHeightText, "height")}
                  onBlur={() => setHeightText(String(draft.height))}
                />
              </div>
            </div>

            <div className="grid-2">
              <div className="field">
                <label htmlFor="ini-world-fov" className="field-label">
                  {RU.ini.worldFovLabel}
                </label>
                <input
                  id="ini-world-fov"
                  type="number"
                  step="1"
                  className="input mono"
                  value={worldFovText}
                  min={55}
                  max={120}
                  onChange={(e) =>
                    handleNumericChange(e.target.value, setWorldFovText, "world_fov")
                  }
                  onBlur={() => setWorldFovText(String(draft.world_fov))}
                />
              </div>
              <div className="field">
                <label htmlFor="ini-fp-fov" className="field-label">
                  {RU.ini.firstPersonFovLabel}
                </label>
                <input
                  id="ini-fp-fov"
                  type="number"
                  step="1"
                  className="input mono"
                  value={fpFovText}
                  min={45}
                  max={110}
                  onChange={(e) =>
                    handleNumericChange(e.target.value, setFpFovText, "first_person_fov")
                  }
                  onBlur={() => setFpFovText(String(draft.first_person_fov))}
                />
              </div>
            </div>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={draft.fullscreen}
                onChange={(e) => onUpdateDraft("fullscreen", e.target.checked)}
              />
              <span>{RU.ini.fullscreenLabel}</span>
            </label>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={draft.vsync}
                onChange={(e) => onUpdateDraft("vsync", e.target.checked)}
              />
              <span>{RU.ini.vsyncLabel}</span>
            </label>
          </section>

          <section className="panel">
            <h2 className="panel-title">{RU.ini.controlsSection}</h2>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={draft.disable_mouse_accel}
                onChange={(e) =>
                  onUpdateDraft("disable_mouse_accel", e.target.checked)
                }
              />
              <span>{RU.ini.disableMouseAccelLabel}</span>
            </label>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={draft.skip_intro_video}
                onChange={(e) => onUpdateDraft("skip_intro_video", e.target.checked)}
              />
              <span>{RU.ini.skipIntroVideoLabel}</span>
            </label>

            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={draft.background_audio}
                onChange={(e) => onUpdateDraft("background_audio", e.target.checked)}
              />
              <span>{RU.ini.backgroundAudioLabel}</span>
            </label>

            {dirty ? (
              <div className="muted" style={{ marginTop: 6 }}>
                * {RU.ini.saveBtn}
              </div>
            ) : null}
          </section>
        </div>
      )}

      <section className="panel">
        <h2 className="panel-title">{RU.ini.backupsHeading}</h2>
        {!response || response.backups.length === 0 ? (
          <div className="muted">{RU.ini.backupsEmpty}</div>
        ) : (
          <div className="list-stack">
            {response.backups.map((b) => (
              <div key={b.id} className="list-card">
                <div>
                  <div className="mono" style={{ fontWeight: 600 }}>
                    {b.id}
                  </div>
                  <div className="muted">
                    {new Date(b.created_unix_ms).toLocaleString("ru-RU")} ·{" "}
                    {RU.ini.filesStatus(b.has_fallout_ini, b.has_fallout_prefs)}
                  </div>
                </div>
                <button
                  type="button"
                  className="btn btn-sm"
                  disabled={restoringId !== null}
                  onClick={() => void onRestore(b.id)}
                >
                  {restoringId === b.id ? RU.ini.restoringBtn : RU.ini.restoreBtn}
                </button>
              </div>
            ))}
          </div>
        )}
      </section>
    </>
  );
}
