import { useCallback, useEffect, useMemo, useState } from "react";

import {
  createProfile,
  deleteProfile,
  listProfiles,
  setActiveProfile,
  updateProfile,
  type CreateProfileRequest,
  type MoLoProfile,
  type ProfilesState,
  type UpdateProfileRequest,
} from "../api/tauri";

export interface UseProfilesResult {
  state: ProfilesState;
  activeProfile: MoLoProfile | null;
  loading: boolean;
  saving: boolean;
  error: string | null;
  reload: () => Promise<void>;
  create: (req: CreateProfileRequest) => Promise<MoLoProfile | null>;
  update: (req: UpdateProfileRequest) => Promise<MoLoProfile | null>;
  remove: (profileId: string) => Promise<boolean>;
  selectActive: (profileId: string) => Promise<void>;
}

const EMPTY_STATE: ProfilesState = {
  active_profile_id: "",
  profiles: [],
};

export function useProfiles(): UseProfilesResult {
  const [state, setState] = useState<ProfilesState>(EMPTY_STATE);
  const [loading, setLoading] = useState<boolean>(true);
  const [saving, setSaving] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const next = await listProfiles();
      setState(next);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  const create = useCallback(
    async (req: CreateProfileRequest): Promise<MoLoProfile | null> => {
      setSaving(true);
      setError(null);
      try {
        const created = await createProfile(req);
        const next = await listProfiles();
        setState(next);
        return created;
      } catch (err) {
        setError(String(err));
        return null;
      } finally {
        setSaving(false);
      }
    },
    [],
  );

  const update = useCallback(
    async (req: UpdateProfileRequest): Promise<MoLoProfile | null> => {
      setSaving(true);
      setError(null);
      try {
        const updated = await updateProfile(req);
        setState((prev) => ({
          ...prev,
          profiles: prev.profiles.map((p) => (p.id === updated.id ? updated : p)),
        }));
        return updated;
      } catch (err) {
        setError(String(err));
        return null;
      } finally {
        setSaving(false);
      }
    },
    [],
  );

  const remove = useCallback(async (profileId: string): Promise<boolean> => {
    setSaving(true);
    setError(null);
    try {
      const next = await deleteProfile(profileId);
      setState(next);
      return true;
    } catch (err) {
      setError(String(err));
      return false;
    } finally {
      setSaving(false);
    }
  }, []);

  const selectActive = useCallback(async (profileId: string) => {
    setSaving(true);
    setError(null);
    try {
      const next = await setActiveProfile(profileId);
      setState(next);
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  }, []);

  const activeProfile = useMemo<MoLoProfile | null>(() => {
    return (
      state.profiles.find((p) => p.id === state.active_profile_id) ??
      state.profiles[0] ??
      null
    );
  }, [state]);

  return {
    state,
    activeProfile,
    loading,
    saving,
    error,
    reload,
    create,
    update,
    remove,
    selectActive,
  };
}
