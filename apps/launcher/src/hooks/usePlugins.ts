import { useCallback, useEffect, useState } from "react";

import { listInstallationPlugins, type PluginEntry } from "../api/tauri";

export interface UsePluginsResult {
  plugins: PluginEntry[];
  loading: boolean;
  error: string | null;
  reload: () => Promise<void>;
}

export function usePlugins(installationId: string | null): UsePluginsResult {
  const [plugins, setPlugins] = useState<PluginEntry[]>([]);
  const [loading, setLoading] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);

  const reload = useCallback(async () => {
    if (!installationId) {
      setPlugins([]);
      setError(null);
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const items = await listInstallationPlugins(installationId);
      setPlugins(items);
    } catch (err) {
      setError(String(err));
      setPlugins([]);
    } finally {
      setLoading(false);
    }
  }, [installationId]);

  useEffect(() => {
    let active = true;
    if (!installationId) {
      setPlugins([]);
      setError(null);
      setLoading(false);
      return;
    }
    setLoading(true);
    setError(null);
    void listInstallationPlugins(installationId)
      .then((items) => {
        if (active) {
          setPlugins(items);
        }
      })
      .catch((err: unknown) => {
        if (active) {
          setError(String(err));
          setPlugins([]);
        }
      })
      .finally(() => {
        if (active) {
          setLoading(false);
        }
      });

    return () => {
      active = false;
    };
  }, [installationId]);

  return {
    plugins,
    loading,
    error,
    reload,
  };
}
