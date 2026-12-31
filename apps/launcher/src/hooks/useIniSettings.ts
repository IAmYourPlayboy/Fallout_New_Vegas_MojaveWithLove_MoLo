import { useCallback, useEffect, useState } from "react";

import {
  readGameIni,
  restoreIniBackup,
  saveGameIni,
  type GameIniSettings,
  type IniReadResponse,
} from "../api/tauri";
import { RU } from "../i18n/ru";

export interface UseIniSettingsResult {
  response: IniReadResponse | null;
  draft: GameIniSettings;
  dirty: boolean;
  loading: boolean;
  saving: boolean;
  restoringId: string | null;
  error: string | null;
  notice: string | null;
  reload: () => Promise<void>;
  updateDraft: <K extends keyof GameIniSettings>(
    key: K,
    value: GameIniSettings[K],
  ) => void;
  save: () => Promise<boolean>;
  restore: (backupId: string) => Promise<boolean>;
}

const DEFAULT_SETTINGS: GameIniSettings = {
  width: 1920,
  height: 1080,
  fullscreen: true,
  vsync: true,
  world_fov: 75,
  first_person_fov: 55,
  disable_mouse_accel: false,
  skip_intro_video: false,
  background_audio: false,
};

export function useIniSettings(): UseIniSettingsResult {
  const [response, setResponse] = useState<IniReadResponse | null>(null);
  const [draft, setDraft] = useState<GameIniSettings>(DEFAULT_SETTINGS);
  const [dirty, setDirty] = useState<boolean>(false);
  const [loading, setLoading] = useState<boolean>(true);
  const [saving, setSaving] = useState<boolean>(false);
  const [restoringId, setRestoringId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const reload = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await readGameIni();
      setResponse(data);
      setDraft(data.settings);
      setDirty(false);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  const updateDraft = useCallback(
    <K extends keyof GameIniSettings>(key: K, value: GameIniSettings[K]) => {
      setDraft((prev) => ({ ...prev, [key]: value }));
      setDirty(true);
      setNotice(null);
    },
    [],
  );

  const save = useCallback(async (): Promise<boolean> => {
    setSaving(true);
    setError(null);
    setNotice(null);
    try {
      const updated = await saveGameIni(draft);
      setResponse(updated);
      setDraft(updated.settings);
      setDirty(false);
      setNotice(RU.ini.savedNotice);
      return true;
    } catch (err) {
      setError(String(err));
      return false;
    } finally {
      setSaving(false);
    }
  }, [draft]);

  const restore = useCallback(async (backupId: string): Promise<boolean> => {
    setRestoringId(backupId);
    setError(null);
    setNotice(null);
    try {
      const updated = await restoreIniBackup(backupId);
      setResponse(updated);
      setDraft(updated.settings);
      setDirty(false);
      setNotice(RU.ini.restoredNotice);
      return true;
    } catch (err) {
      setError(String(err));
      return false;
    } finally {
      setRestoringId(null);
    }
  }, []);

  return {
    response,
    draft,
    dirty,
    loading,
    saving,
    restoringId,
    error,
    notice,
    reload,
    updateDraft,
    save,
    restore,
  };
}
