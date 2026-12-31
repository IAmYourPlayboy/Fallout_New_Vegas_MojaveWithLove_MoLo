import { useEffect, useState, type FormEvent } from "react";

import type {
  CoreLogLevel,
  CreateProfileRequest,
  MoLoProfile,
  ProfilesState,
  UpdateProfileRequest,
} from "../api/tauri";
import { RU } from "../i18n/ru";

export interface ProfilesViewProps {
  profilesState: ProfilesState;
  loading: boolean;
  saving: boolean;
  error: string | null;
  onCreate: (req: CreateProfileRequest) => Promise<MoLoProfile | null>;
  onUpdate: (req: UpdateProfileRequest) => Promise<MoLoProfile | null>;
  onDelete: (profileId: string) => Promise<boolean>;
  onSetActive: (profileId: string) => Promise<void>;
}

const LOG_LEVELS: CoreLogLevel[] = ["debug", "info", "warn", "error"];

export function ProfilesView({
  profilesState,
  loading,
  saving,
  error,
  onCreate,
  onUpdate,
  onDelete,
  onSetActive,
}: ProfilesViewProps) {
  const [selectedId, setSelectedId] = useState<string>("");
  const [editName, setEditName] = useState<string>("");
  const [editLogLevel, setEditLogLevel] = useState<string>("info");
  const [editHeartbeat, setEditHeartbeat] = useState<boolean>(true);
  const [editExtraArgs, setEditExtraArgs] = useState<string>("");
  const [savedNotice, setSavedNotice] = useState<string | null>(null);

  const [newName, setNewName] = useState<string>("");
  const [cloneFromId, setCloneFromId] = useState<string>("");

  const selectedProfile =
    profilesState.profiles.find((p) => p.id === selectedId) ??
    profilesState.profiles.find((p) => p.id === profilesState.active_profile_id) ??
    profilesState.profiles[0] ??
    null;

  useEffect(() => {
    if (!selectedProfile) {
      return;
    }
    setSelectedId(selectedProfile.id);
    setEditName(selectedProfile.name);
    setEditLogLevel(selectedProfile.log_level);
    setEditHeartbeat(selectedProfile.modules["CoreHeartbeat"] ?? true);
    setEditExtraArgs(selectedProfile.extra_args.join("\n"));
  }, [selectedProfile]);

  const handleSave = async (e: FormEvent) => {
    e.preventDefault();
    if (!selectedProfile) {
      return;
    }
    setSavedNotice(null);
    const args = editExtraArgs
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter((line) => line.length > 0);
    const res = await onUpdate({
      id: selectedProfile.id,
      name: editName,
      installation_id: selectedProfile.installation_id,
      log_level: editLogLevel,
      modules: {
        ...selectedProfile.modules,
        CoreHeartbeat: editHeartbeat,
      },
      extra_args: args,
    });
    if (res) {
      setSavedNotice(RU.profiles.savedNotice);
    }
  };

  const handleCreate = async (e: FormEvent) => {
    e.preventDefault();
    if (newName.trim().length === 0) {
      return;
    }
    const created = await onCreate({
      name: newName.trim(),
      clone_from_id: cloneFromId.length > 0 ? cloneFromId : null,
      installation_id: null,
    });
    if (created) {
      setNewName("");
      setSelectedId(created.id);
    }
  };

  const canDelete = profilesState.profiles.length > 1;

  return (
    <>
      <div className="page-header">
        <div>
          <h1 className="page-title">{RU.profiles.heading}</h1>
          <p className="page-subtitle">{RU.profiles.subtitle}</p>
        </div>
      </div>

      {error ? <div className="banner banner-err">{error}</div> : null}
      {savedNotice ? <div className="banner banner-ok">{savedNotice}</div> : null}

      <div className="grid-2">
        <section className="panel">
          <div className="panel-header">
            <h2 className="panel-title">{RU.profiles.listHeading}</h2>
          </div>

          {loading ? (
            <div className="muted">{RU.profiles.loading}</div>
          ) : (
            <div className="list-stack">
              {profilesState.profiles.map((prof) => {
                const isActive = prof.id === profilesState.active_profile_id;
                const isSelected = prof.id === selectedProfile?.id;
                return (
                  <div
                    key={prof.id}
                    className={`list-card ${isSelected ? "selected" : ""}`}
                    onClick={() => {
                      setSelectedId(prof.id);
                      setSavedNotice(null);
                    }}
                    style={{ cursor: "pointer" }}
                  >
                    <div>
                      <div style={{ fontWeight: 600 }}>{prof.name}</div>
                      <div className="muted">
                        {RU.profiles.launchStats(
                          prof.launch_count,
                          prof.last_launched_unix_ms,
                        )}
                      </div>
                    </div>
                    <div className="btn-row">
                      {isActive ? (
                        <span className="badge badge-accent">
                          {RU.profiles.activeBadge}
                        </span>
                      ) : (
                        <button
                          type="button"
                          className="btn btn-sm"
                          disabled={saving}
                          onClick={(ev) => {
                            ev.stopPropagation();
                            void onSetActive(prof.id);
                          }}
                        >
                          {RU.profiles.makeActiveBtn}
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}

          <form className="panel" style={{ padding: 12 }} onSubmit={(e) => void handleCreate(e)}>
            <h3 className="panel-title">{RU.profiles.createHeading}</h3>
            <div className="field">
              <label htmlFor="new-profile-name" className="field-label">
                {RU.profiles.nameLabel}
              </label>
              <input
                id="new-profile-name"
                type="text"
                className="input"
                value={newName}
                onChange={(e) => setNewName(e.target.value)}
                placeholder={RU.profiles.namePlaceholder}
              />
            </div>
            <div className="field">
              <label htmlFor="clone-profile-select" className="field-label">
                {RU.profiles.cloneFromLabel}
              </label>
              <select
                id="clone-profile-select"
                className="select"
                value={cloneFromId}
                onChange={(e) => setCloneFromId(e.target.value)}
              >
                <option value="">{RU.profiles.cloneNone}</option>
                {profilesState.profiles.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.name}
                  </option>
                ))}
              </select>
            </div>
            <button
              type="submit"
              className="btn btn-primary"
              disabled={saving || newName.trim().length === 0}
            >
              {RU.profiles.createBtn}
            </button>
          </form>
        </section>

        <section className="panel">
          {selectedProfile ? (
            <form className="list-stack" onSubmit={(e) => void handleSave(e)}>
              <div className="panel-header">
                <h2 className="panel-title">{selectedProfile.name}</h2>
                <button
                  type="button"
                  className="btn btn-danger btn-sm"
                  disabled={!canDelete || saving}
                  title={!canDelete ? RU.profiles.deleteDisabledHint : undefined}
                  onClick={() => void onDelete(selectedProfile.id)}
                >
                  {RU.profiles.deleteBtn}
                </button>
              </div>

              <div className="field">
                <label htmlFor="edit-profile-name" className="field-label">
                  {RU.profiles.nameLabel}
                </label>
                <input
                  id="edit-profile-name"
                  type="text"
                  className="input"
                  value={editName}
                  onChange={(e) => setEditName(e.target.value)}
                />
              </div>

              <div className="field">
                <label htmlFor="edit-profile-loglevel" className="field-label">
                  {RU.profiles.logLevelLabel}
                </label>
                <select
                  id="edit-profile-loglevel"
                  className="select"
                  value={editLogLevel}
                  onChange={(e) => setEditLogLevel(e.target.value)}
                >
                  {LOG_LEVELS.map((lvl) => (
                    <option key={lvl} value={lvl}>
                      {RU.profiles.logLevels[lvl]}
                    </option>
                  ))}
                </select>
              </div>

              <div className="field">
                <span className="field-label">{RU.profiles.modulesHeading}</span>
                <label className="checkbox-row">
                  <input
                    type="checkbox"
                    checked={editHeartbeat}
                    onChange={(e) => setEditHeartbeat(e.target.checked)}
                  />
                  <span>CoreHeartbeat (IPC Heartbeat &amp; Ping)</span>
                </label>
              </div>

              <div className="field">
                <label htmlFor="edit-profile-args" className="field-label">
                  {RU.profiles.extraArgsLabel}
                </label>
                <textarea
                  id="edit-profile-args"
                  className="textarea"
                  value={editExtraArgs}
                  disabled
                  onChange={(e) => setEditExtraArgs(e.target.value)}
                  placeholder={RU.profiles.extraArgsPlaceholder}
                />
              </div>

              <div className="btn-row">
                <button type="submit" className="btn btn-primary" disabled={saving}>
                  {RU.profiles.saveBtn}
                </button>
              </div>
            </form>
          ) : (
            <div className="muted">{RU.profiles.loading}</div>
          )}
        </section>
      </div>
    </>
  );
}
