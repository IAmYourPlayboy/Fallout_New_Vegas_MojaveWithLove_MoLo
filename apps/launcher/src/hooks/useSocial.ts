import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  EMPTY_NET_SNAPSHOT,
  getSocialProfile,
  isTauriRuntime,
  netDismissInvite,
  netFetchPresence,
  netLoadOlder,
  netManualReconnect,
  netMarkRead,
  netRetryOutbox,
  netSendMessage,
  netSendSignal,
  netSwitchChannel,
  netSyncState,
  saveSocialProfile,
  subscribeNetEvents,
  type BridgeSnapshot,
  type CachedMessage,
  type GameInstallation,
  type NetSnapshot,
  type SocialProfileConfig,
} from "../api";
import { RU } from "../i18n/ru";

export const MAX_CHAT_MESSAGE_CHARS = 280;
export const MAX_CHAT_MESSAGE_BYTES = 1024;
const MAX_LOCAL_MESSAGES = 100;

export function utf8ByteLength(text: string): number {
  return new TextEncoder().encode(text).length;
}

export interface UseSocialResult {
  profile: SocialProfileConfig;
  net: NetSnapshot;
  activeChannelId: number;
  unreadTotal: number;
  loading: boolean;
  saving: boolean;
  loadingOlder: boolean;
  loadingPresence: boolean;
  error: string | null;
  notice: string | null;
  chatError: string | null;
  liveStatusLabel: string;
  inGame: boolean;
  saveProfile: (next: SocialProfileConfig) => Promise<boolean>;
  switchChannel: (channelId: number) => Promise<void>;
  sendMessage: (body: string) => Promise<boolean>;
  retryOutbox: (clientMsgId: string) => Promise<void>;
  loadOlder: () => Promise<void>;
  refreshPresence: (page?: number, inGameOnly?: boolean) => Promise<void>;
  sendSignal: (targetPeerId: string, kind: 1 | 2, payload?: string) => Promise<boolean>;
  dismissInvite: (signalId: string) => Promise<void>;
  toggleIgnorePeer: (peerId: string) => Promise<void>;
  manualReconnect: () => Promise<void>;
  clearLocalChannel: () => void;
}

const DEFAULT_SOCIAL: SocialProfileConfig = {
  callsign: "Курьер",
  share_game_activity: true,
  share_save_location: false,
  allow_invites: true,
  net_enabled: true,
  server_url: null,
  fos_encoding: null,
  ignore_list: [],
};

export function useSocial(
  bridge: BridgeSnapshot,
  selectedInstallation: GameInstallation | null,
): UseSocialResult {
  const [profile, setProfile] = useState<SocialProfileConfig>(DEFAULT_SOCIAL);
  const [net, setNet] = useState<NetSnapshot>(EMPTY_NET_SNAPSHOT);
  const [loading, setLoading] = useState<boolean>(true);
  const [saving, setSaving] = useState<boolean>(false);
  const [loadingOlder, setLoadingOlder] = useState<boolean>(false);
  const [loadingPresence, setLoadingPresence] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [chatError, setChatError] = useState<string | null>(null);

  const lastNetRevRef = useRef<number>(0);
  const localSeqRef = useRef<[number, number, number]>([0, 0, 0]);

  const syncNetSnapshot = useCallback(async () => {
    try {
      const snap = await netSyncState();
      if (snap.state_rev >= lastNetRevRef.current) {
        lastNetRevRef.current = snap.state_rev;
        setNet(snap);
      }
    } catch {
      // Keep cached UI snapshot on transient IPC failure
    }
  }, []);

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;

    void Promise.all([getSocialProfile(), netSyncState()])
      .then(([loadedProfile, loadedNet]) => {
        if (!active) {
          return;
        }
        setProfile({
          ...DEFAULT_SOCIAL,
          ...loadedProfile,
          ignore_list: loadedProfile.ignore_list ?? [],
        });
        lastNetRevRef.current = loadedNet.state_rev;
        setNet(loadedNet);
      })
      .catch((err: unknown) => {
        if (active) {
          setError(String(err));
        }
      })
      .finally(() => {
        if (active) {
          setLoading(false);
        }
      });

    void subscribeNetEvents({
      onStateDirty: (rev) => {
        if (rev === 0 || rev > lastNetRevRef.current) {
          void syncNetSnapshot();
        }
      },
      onResync: (ev) => {
        if (ev.net_state_rev > lastNetRevRef.current) {
          void syncNetSnapshot();
        }
      },
    }).then((fn) => {
      if (!active) {
        fn();
        return;
      }
      unlisten = fn;
    });

    return () => {
      active = false;
      if (unlisten) {
        unlisten();
      }
    };
  }, [syncNetSnapshot]);

  const saveProfile = useCallback(
    async (next: SocialProfileConfig): Promise<boolean> => {
      setSaving(true);
      setError(null);
      setNotice(null);
      try {
        const saved = await saveSocialProfile(next);
        setProfile({
          ...DEFAULT_SOCIAL,
          ...saved,
          ignore_list: saved.ignore_list ?? [],
        });
        setNotice(RU.companions.savedNotice);
        if (isTauriRuntime()) {
          await syncNetSnapshot();
        }
        return true;
      } catch (err) {
        setError(String(err));
        return false;
      } finally {
        setSaving(false);
      }
    },
    [syncNetSnapshot],
  );

  const switchChannel = useCallback(
    async (channelId: number) => {
      if (channelId < 0 || channelId > 2) {
        return;
      }
      setChatError(null);
      const isConnected = net.status.kind === "connected";
      setNet((prev) => {
        const nextUnread: [number, number, number] = [
          prev.unread_counts[0],
          prev.unread_counts[1],
          prev.unread_counts[2],
        ];
        if (!isConnected) {
          nextUnread[channelId] = 0;
        }
        return {
          ...prev,
          active_channel_id: channelId,
          unread_counts: nextUnread,
        };
      });
      if (isTauriRuntime()) {
        await netSwitchChannel(channelId).catch(() => {});
        if (!isConnected) {
          await netMarkRead(channelId).catch(() => {});
        }
        await syncNetSnapshot();
      }
    },
    [net.status.kind, syncNetSnapshot],
  );

  const sendMessage = useCallback(
    async (rawBody: string): Promise<boolean> => {
      const trimmed = rawBody.trim();
      if (trimmed.length === 0) {
        return false;
      }
      const chars = [...trimmed].length;
      const bytes = utf8ByteLength(trimmed);
      if (chars > MAX_CHAT_MESSAGE_CHARS || bytes > MAX_CHAT_MESSAGE_BYTES) {
        setChatError(RU.chat.tooLongError);
        return false;
      }
      setChatError(null);

      const ch = net.active_channel_id;
      if (isTauriRuntime()) {
        try {
          await netSendMessage(ch, trimmed);
          await syncNetSnapshot();
          return true;
        } catch (err) {
          setChatError(String(err));
          return false;
        }
      }

      // Honest browser/test local-only fallback when outside Tauri runtime
      const nextSeq = (localSeqRef.current[ch] ?? 0) + 1;
      localSeqRef.current[ch] = nextSeq;
      const localMsg: CachedMessage = {
        channel_id: ch,
        seq: nextSeq,
        ts_ms: Date.now(),
        author_id: net.peer_id ?? "0",
        author_tag: net.peer_tag ?? "0000",
        edition: 0,
        callsign: profile.callsign,
        body: trimmed,
        gap_before: false,
      };
      setNet((prev) => {
        const nextMsgs: [CachedMessage[], CachedMessage[], CachedMessage[]] = [
          [...prev.messages[0]],
          [...prev.messages[1]],
          [...prev.messages[2]],
        ];
        const bucket = nextMsgs[ch] ?? [];
        nextMsgs[ch] = [...bucket.slice(-(MAX_LOCAL_MESSAGES - 1)), localMsg];
        return { ...prev, messages: nextMsgs };
      });
      return true;
    },
    [net.active_channel_id, net.peer_id, net.peer_tag, profile.callsign, syncNetSnapshot],
  );

  const retryOutbox = useCallback(
    async (clientMsgId: string) => {
      setChatError(null);
      try {
        await netRetryOutbox(clientMsgId);
        await syncNetSnapshot();
      } catch (err) {
        setChatError(String(err));
      }
    },
    [syncNetSnapshot],
  );

  const loadOlder = useCallback(async () => {
    const ch = net.active_channel_id;
    const msgs = net.messages[ch] ?? [];
    const earliest = msgs[0]?.seq;
    if (earliest === undefined || earliest <= 1) {
      return;
    }
    setLoadingOlder(true);
    setChatError(null);
    try {
      await netLoadOlder(ch, String(earliest));
      await syncNetSnapshot();
    } catch (err) {
      setChatError(String(err));
    } finally {
      setLoadingOlder(false);
    }
  }, [net.active_channel_id, net.messages, syncNetSnapshot]);

  const refreshPresence = useCallback(
    async (page = 0, inGameOnly = false) => {
      if (!isTauriRuntime()) {
        return;
      }
      setLoadingPresence(true);
      setError(null);
      try {
        await netFetchPresence(page, 30, inGameOnly);
        await syncNetSnapshot();
      } catch (err) {
        setError(String(err));
      } finally {
        setLoadingPresence(false);
      }
    },
    [syncNetSnapshot],
  );

  const sendSignal = useCallback(
    async (targetPeerId: string, kind: 1 | 2, payload?: string): Promise<boolean> => {
      setError(null);
      setNotice(null);
      try {
        await netSendSignal(targetPeerId, kind, payload);
        setNotice(RU.companions.signalSentNotice);
        return true;
      } catch (err) {
        setError(String(err));
        return false;
      }
    },
    [],
  );

  const dismissInvite = useCallback(
    async (signalId: string) => {
      setNet((prev) => ({
        ...prev,
        pending_invites: prev.pending_invites.filter((s) => s.signal_id !== signalId),
      }));
      await netDismissInvite(signalId).catch(() => {});
    },
    [],
  );

  const toggleIgnorePeer = useCallback(
    async (peerId: string) => {
      const current = profile.ignore_list ?? [];
      const exists = current.includes(peerId);
      const nextList = exists
        ? current.filter((id) => id !== peerId)
        : [...current, peerId];
      await saveProfile({
        ...profile,
        ignore_list: nextList,
      });
    },
    [profile, saveProfile],
  );

  const manualReconnect = useCallback(async () => {
    setChatError(null);
    await netManualReconnect().catch(() => {});
    await syncNetSnapshot();
  }, [syncNetSnapshot]);

  const clearLocalChannel = useCallback(() => {
    const ch = net.active_channel_id;
    setChatError(null);
    setNet((prev) => {
      const nextMsgs: [CachedMessage[], CachedMessage[], CachedMessage[]] = [
        [...prev.messages[0]],
        [...prev.messages[1]],
        [...prev.messages[2]],
      ];
      nextMsgs[ch] = [];
      return { ...prev, messages: nextMsgs };
    });
  }, [net.active_channel_id]);

  const inGame = bridge.state === "connected";

  const liveStatusLabel = useMemo(() => {
    if (!profile.share_game_activity) {
      return RU.companions.statusHidden;
    }
    if (bridge.state === "connected") {
      const rawEdition =
        bridge.hello?.edition ?? selectedInstallation?.edition ?? "Unknown";
      const editionText =
        rawEdition === "SteamPCR" ||
        rawEdition === "SteamWW" ||
        rawEdition === "GOG" ||
        rawEdition === "Epic" ||
        rawEdition === "Unknown"
          ? RU.editionShort(rawEdition)
          : rawEdition;
      return RU.companions.statusInMojave(editionText, bridge.pid);
    }
    return RU.companions.statusInLauncher;
  }, [
    bridge.state,
    bridge.pid,
    bridge.hello,
    profile.share_game_activity,
    selectedInstallation,
  ]);

  const unreadTotal =
    (net.unread_counts[0] ?? 0) +
    (net.unread_counts[1] ?? 0) +
    (net.unread_counts[2] ?? 0);

  return {
    profile,
    net,
    activeChannelId: net.active_channel_id,
    unreadTotal,
    loading,
    saving,
    loadingOlder,
    loadingPresence,
    error,
    notice,
    chatError,
    liveStatusLabel,
    inGame,
    saveProfile,
    switchChannel,
    sendMessage,
    retryOutbox,
    loadOlder,
    refreshPresence,
    sendSignal,
    dismissInvite,
    toggleIgnorePeer,
    manualReconnect,
    clearLocalChannel,
  };
}
