import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  addCustomInstallation,
  discoverInstallations,
  getBridgeState,
  launchGame,
  openLogsDir,
  pickGameDirectory,
  pingEngine,
  removeCustomInstallation,
  subscribeBridgeEvents,
  type BridgeSnapshot,
  type GameInstallation,
} from "../api";
import { RU } from "../i18n/ru";

export interface PingStats {
  last: number | null;
  avg: number | null;
  min: number | null;
  max: number | null;
  samples: number[];
}

export interface UseMoLoBridgeResult {
  installations: GameInstallation[];
  selectedId: string | null;
  selectedInstallation: GameInstallation | null;
  loadingInstallations: boolean;
  bridge: BridgeSnapshot;
  lastPingRttMs: number | null;
  pingStats: PingStats;
  pinging: boolean;
  actionError: string | null;
  setSelectedId: (id: string) => void;
  rescan: () => Promise<void>;
  addManualFolder: () => Promise<void>;
  removeInstallation: (path: string) => Promise<void>;
  launchSelected: (profileId?: string | null) => Promise<void>;
  sendPing: () => Promise<void>;
  clearLogs: () => void;
  openLogs: () => Promise<void>;
}

const MAX_PING_SAMPLES = 10;

const INITIAL_BRIDGE: BridgeSnapshot = {
  state_rev: 0,
  state: "offline",
  pid: null,
  message: null,
  hello: null,
  heartbeat_count: 0,
  last_uptime_ms: null,
  logs: [],
  capabilities: {
    phase2_ready: false,
    xnvse_active: false,
    main_loop_tick: false,
    vfs_active: false,
  },
  vfs_status: null,
  plugin_statuses: [],
  save_events: [],
  faults: [],
};

export function useMoLoBridge(): UseMoLoBridgeResult {
  const [installations, setInstallations] = useState<GameInstallation[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [loadingInstallations, setLoadingInstallations] = useState<boolean>(true);
  const [bridge, setBridge] = useState<BridgeSnapshot>(INITIAL_BRIDGE);
  const [pingSamples, setPingSamples] = useState<number[]>([]);
  const [pinging, setPinging] = useState<boolean>(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const seenPingNoncesRef = useRef<Set<string>>(new Set());
  const stateRevRef = useRef<number>(0);

  const appendPingSample = useCallback((nonce: string, rttMs: number) => {
    if (nonce.length > 0) {
      if (seenPingNoncesRef.current.has(nonce)) {
        return;
      }
      seenPingNoncesRef.current.add(nonce);
      if (seenPingNoncesRef.current.size > 64) {
        const first = seenPingNoncesRef.current.values().next().value;
        if (first !== undefined) {
          seenPingNoncesRef.current.delete(first);
        }
      }
    }
    setPingSamples((prev) => [...prev.slice(-(MAX_PING_SAMPLES - 1)), rttMs]);
  }, []);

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

    const acceptRev = (evRev: number | undefined): boolean => {
      if (evRev === undefined || evRev === 0) {
        return true;
      }
      if (evRev <= stateRevRef.current) {
        return false;
      }
      stateRevRef.current = evRev;
      return true;
    };

    const syncSnapshot = () => {
      void getBridgeState()
        .then((snap) => {
          if (!active) {
            return;
          }
          const snapRev = snap.state_rev ?? 0;
          if (snapRev > stateRevRef.current || !receivedLiveEvent) {
            stateRevRef.current = Math.max(stateRevRef.current, snapRev);
            setBridge(snap);
          }
        })
        .catch(() => {});
    };

    const onWindowFocus = () => {
      syncSnapshot();
    };
    const onVisibilityChange = () => {
      if (document.visibilityState === "visible") {
        syncSnapshot();
      }
    };
    window.addEventListener("focus", onWindowFocus);
    document.addEventListener("visibilitychange", onVisibilityChange);

    void subscribeBridgeEvents({
      onStatus: (ev) => {
        if (!acceptRev(ev.state_rev)) {
          return;
        }
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state_rev: ev.state_rev ?? prev.state_rev,
          state: ev.state,
          pid: ev.pid,
          message: ev.message,
        }));
      },
      onHello: (hello) => {
        if (!acceptRev(hello.state_rev)) {
          return;
        }
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state_rev: hello.state_rev ?? prev.state_rev,
          state: "connected",
          pid: hello.pid,
          hello,
        }));
      },
      onHeartbeat: (hb) => {
        if (!acceptRev(hb.state_rev)) {
          return;
        }
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state_rev: hb.state_rev ?? prev.state_rev,
          heartbeat_count: hb.count,
          last_uptime_ms: hb.uptime_ms,
        }));
      },
      onLog: (log) => {
        if (!acceptRev(log.state_rev)) {
          return;
        }
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state_rev: log.state_rev ?? prev.state_rev,
          logs: [...prev.logs.slice(-499), log],
        }));
      },
      onPong: (pong) => {
        if (!acceptRev(pong.state_rev)) {
          return;
        }
        receivedLiveEvent = true;
        appendPingSample(pong.nonce, pong.rtt_ms);
      },
      onCapabilities: (ev) => {
        if (!acceptRev(ev.state_rev)) {
          return;
        }
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state_rev: ev.state_rev ?? prev.state_rev,
          capabilities: ev.capabilities,
        }));
      },
      onVfsStatus: (vfs) => {
        if (!acceptRev(vfs.state_rev)) {
          return;
        }
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state_rev: vfs.state_rev ?? prev.state_rev,
          vfs_status: vfs,
        }));
      },
      onSaveEvent: (sev) => {
        if (!acceptRev(sev.state_rev)) {
          return;
        }
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state_rev: sev.state_rev ?? prev.state_rev,
          save_events: [...(prev.save_events ?? []).slice(-31), sev],
        }));
      },
      onFault: (fault) => {
        if (!acceptRev(fault.state_rev)) {
          return;
        }
        receivedLiveEvent = true;
        setBridge((prev) => ({
          ...prev,
          state_rev: fault.state_rev ?? prev.state_rev,
          faults: [...(prev.faults ?? []).slice(-31), fault],
        }));
      },
      onResync: (ev) => {
        if (ev.bridge_state_rev > stateRevRef.current) {
          syncSnapshot();
        }
      },
    }).then((fn) => {
      if (!active) {
        fn();
        return;
      }
      unlisten = fn;
      if (!receivedLiveEvent) {
        syncSnapshot();
      }
    });

    return () => {
      active = false;
      window.removeEventListener("focus", onWindowFocus);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      if (unlisten) {
        unlisten();
      }
    };
  }, [rescan, appendPingSample]);

  const addManualFolder = useCallback(async () => {
    setActionError(null);
    try {
      const folder = await pickGameDirectory(RU.installations.pickFolderTitle);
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

  const removeInstallation = useCallback(
    async (path: string) => {
      setActionError(null);
      try {
        await removeCustomInstallation(path);
        await rescan();
      } catch (err) {
        setActionError(String(err));
      }
    },
    [rescan],
  );

  const selectedInstallation =
    installations.find((item) => item.id === selectedId) ?? installations[0] ?? null;

  const launchSelected = useCallback(
    async (profileId?: string | null) => {
      if (!selectedInstallation) {
        return;
      }
      setActionError(null);
      seenPingNoncesRef.current.clear();
      setPingSamples([]);
      setBridge((prev) => ({
        state_rev: prev.state_rev,
        state: "launching",
        pid: null,
        message: RU.bridge.launchingMessage,
        hello: null,
        heartbeat_count: 0,
        last_uptime_ms: null,
        logs: [],
      }));
      try {
        const res = await launchGame(selectedInstallation.id, profileId ?? null);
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
    },
    [selectedInstallation],
  );

  const sendPing = useCallback(async () => {
    setPinging(true);
    setActionError(null);
    try {
      const res = await pingEngine();
      appendPingSample(res.nonce, res.rtt_ms);
    } catch (err) {
      setActionError(String(err));
    } finally {
      setPinging(false);
    }
  }, [appendPingSample]);

  const clearLogs = useCallback(() => {
    setBridge((prev) => ({ ...prev, logs: [] }));
  }, []);

  const openLogs = useCallback(async () => {
    setActionError(null);
    try {
      await openLogsDir();
    } catch (err) {
      setActionError(String(err));
    }
  }, []);

  const pingStats = useMemo<PingStats>(() => {
    if (pingSamples.length === 0) {
      return { last: null, avg: null, min: null, max: null, samples: [] };
    }
    const last = pingSamples[pingSamples.length - 1] ?? null;
    let sum = 0;
    let min = pingSamples[0] ?? 0;
    let max = pingSamples[0] ?? 0;
    for (const s of pingSamples) {
      sum += s;
      if (s < min) min = s;
      if (s > max) max = s;
    }
    return {
      last,
      avg: Math.round((sum / pingSamples.length) * 10) / 10,
      min,
      max,
      samples: pingSamples,
    };
  }, [pingSamples]);

  return {
    installations,
    selectedId,
    selectedInstallation,
    loadingInstallations,
    bridge,
    lastPingRttMs: pingStats.last,
    pingStats,
    pinging,
    actionError,
    setSelectedId,
    rescan,
    addManualFolder,
    removeInstallation,
    launchSelected,
    sendPing,
    clearLogs,
    openLogs,
  };
}
