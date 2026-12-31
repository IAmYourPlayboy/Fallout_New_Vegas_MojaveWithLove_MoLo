import { useCallback, useEffect, useState } from "react";

import {
  addCustomInstallation,
  discoverInstallations,
  getBridgeState,
  launchGame,
  openLogsDir,
  pickGameDirectory,
  pingEngine,
  subscribeBridgeEvents,
  type BridgeSnapshot,
  type GameInstallation,
} from "../api/tauri";

export interface UseMoLoBridgeResult {
  installations: GameInstallation[];
  selectedId: string | null;
  selectedInstallation: GameInstallation | null;
  loadingInstallations: boolean;
  bridge: BridgeSnapshot;
  lastPingRttMs: number | null;
  pinging: boolean;
  actionError: string | null;
  setSelectedId: (id: string) => void;
  rescan: () => Promise<void>;
  addManualFolder: () => Promise<void>;
  launchSelected: () => Promise<void>;
  sendPing: () => Promise<void>;
  openLogs: () => Promise<void>;
}

const INITIAL_BRIDGE: BridgeSnapshot = {
  state: "offline",
  pid: null,
  message: null,
  hello: null,
  heartbeat_count: 0,
  last_uptime_ms: null,
  logs: [],
};

export function useMoLoBridge(): UseMoLoBridgeResult {
  const [installations, setInstallations] = useState<GameInstallation[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [loadingInstallations, setLoadingInstallations] = useState<boolean>(true);
  const [bridge, setBridge] = useState<BridgeSnapshot>(INITIAL_BRIDGE);
  const [lastPingRttMs, setLastPingRttMs] = useState<number | null>(null);
  const [pinging, setPinging] = useState<boolean>(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const rescan = useCallback(async () => {
    setLoadingInstallations(true);
    setActionError(null);
    try {
      const list = await discoverInstallations();
      setInstallations(list);
      setSelectedId((prev) => {
        if (prev && list.some((i) => i.id === prev)) {
          return prev;
        }
        return list[0]?.id ?? null;
      });
    } catch (err) {
      setActionError(String(err));
    } finally {
      setLoadingInstallations(false);
    }
  }, []);

  useEffect(() => {
    void rescan();

    let unlisten: (() => void) | null = null;
    let active = true;
    let receivedLiveEvent = false;

    void subscribeBridgeEvents({
      onStatus: (ev) => {
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state: ev.state,
          pid: ev.pid,
          message: ev.message,
        }));
      },
      onHello: (hello) => {
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state: "connected",
          pid: hello.pid,
          hello,
        }));
      },
      onHeartbeat: (hb) => {
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          heartbeat_count: hb.count,
          last_uptime_ms: hb.uptime_ms,
        }));
      },
      onLog: (log) => {
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          logs: [...prev.logs.slice(-499), log],
        }));
      },
      onPong: (pong) => {
        receivedLiveEvent = true;
        setLastPingRttMs(pong.rtt_ms);
      },
    }).then((fn) => {
      if (!active) {
        fn();
        return;
      }
      unlisten = fn;
      void getBridgeState()
        .then((snap) => {
          if (active && !receivedLiveEvent) {
            setBridge(snap);
          }
        })
        .catch(() => {});
    });

    return () => {
      active = false;
      if (unlisten) {
        unlisten();
      }
    };
  }, [rescan]);

  const addManualFolder = useCallback(async () => {
    setActionError(null);
    try {
      const folder = await pickGameDirectory();
      if (!folder) {
        return;
      }
      const added = await addCustomInstallation(folder);
      await rescan();
      setSelectedId(added.id);
    } catch (err) {
      setActionError(String(err));
    }
  }, [rescan]);

  const selectedInstallation =
    installations.find((item) => item.id === selectedId) ?? installations[0] ?? null;

  const launchSelected = useCallback(async () => {
    if (!selectedInstallation) {
      return;
    }
    setActionError(null);
    setLastPingRttMs(null);
    setBridge({
      state: "launching",
      pid: null,
      message: "Запуск FalloutNV.exe и внедрение MoLo.Core.dll...",
      hello: null,
      heartbeat_count: 0,
      last_uptime_ms: null,
      logs: [],
    });
    try {
      const res = await launchGame(selectedInstallation.id);
      setBridge((prev) => ({
        ...prev,
        pid: res.pid,
      }));
    } catch (err) {
      const msg = String(err);
      setActionError(msg);
      setBridge((prev) => ({
        ...prev,
        state: "error",
        message: msg,
      }));
    }
  }, [selectedInstallation]);

  const sendPing = useCallback(async () => {
    setPinging(true);
    setActionError(null);
    try {
      const res = await pingEngine();
      setLastPingRttMs(res.rtt_ms);
    } catch (err) {
      setActionError(String(err));
    } finally {
      setPinging(false);
    }
  }, []);

  const openLogs = useCallback(async () => {
    setActionError(null);
    try {
      await openLogsDir();
    } catch (err) {
      setActionError(String(err));
    }
  }, []);

  return {
    installations,
    selectedId,
    selectedInstallation,
    loadingInstallations,
    bridge,
    lastPingRttMs,
    pinging,
    actionError,
    setSelectedId,
    rescan,
    addManualFolder,
    launchSelected,
    sendPing,
    openLogs,
  };
}
