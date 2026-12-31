import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  getSocialProfile,
  saveSocialProfile,
  type BridgeSnapshot,
  type GameInstallation,
  type SocialProfileConfig,
} from "../api/tauri";
import { RU } from "../i18n/ru";

export const MAX_CHAT_MESSAGE_LENGTH = 280;
const MAX_LOCAL_MESSAGES = 200;

export interface LocalChatMessage {
  seq: number;
  author: string;
  body: string;
  createdAtIso: string;
  localOnly: true;
}

export interface UseSocialPreviewResult {
  profile: SocialProfileConfig;
  loading: boolean;
  saving: boolean;
  error: string | null;
  notice: string | null;
  liveStatusLabel: string;
  inGame: boolean;
  messages: LocalChatMessage[];
  chatError: string | null;
  saveProfile: (next: SocialProfileConfig) => Promise<boolean>;
  sendMessage: (body: string) => boolean;
  clearMessages: () => void;
}

const DEFAULT_SOCIAL: SocialProfileConfig = {
  callsign: "Курьер",
  share_game_activity: true,
};

export function useSocialPreview(
  bridge: BridgeSnapshot,
  selectedInstallation: GameInstallation | null,
): UseSocialPreviewResult {
  const [profile, setProfile] = useState<SocialProfileConfig>(DEFAULT_SOCIAL);
  const [loading, setLoading] = useState<boolean>(true);
  const [saving, setSaving] = useState<boolean>(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [messages, setMessages] = useState<LocalChatMessage[]>([]);
  const [chatError, setChatError] = useState<string | null>(null);
  const seqRef = useRef<number>(0);

  useEffect(() => {
    let active = true;
    void getSocialProfile()
      .then((loaded) => {
        if (active) {
          setProfile(loaded);
        }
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

    return () => {
      active = false;
    };
  }, []);

  const saveProfile = useCallback(async (next: SocialProfileConfig): Promise<boolean> => {
    setSaving(true);
    setError(null);
    setNotice(null);
    try {
      const saved = await saveSocialProfile(next);
      setProfile(saved);
      setNotice(RU.companions.savedNotice);
      return true;
    } catch (err) {
      setError(String(err));
      return false;
    } finally {
      setSaving(false);
    }
  }, []);

  const sendMessage = useCallback(
    (rawBody: string): boolean => {
      const trimmed = rawBody.trim();
      if (trimmed.length === 0) {
        return false;
      }
      if ([...trimmed].length > MAX_CHAT_MESSAGE_LENGTH) {
        setChatError(RU.chat.tooLongError);
        return false;
      }
      setChatError(null);
      seqRef.current += 1;
      const msg: LocalChatMessage = {
        seq: seqRef.current,
        author: profile.callsign,
        body: trimmed,
        createdAtIso: new Date().toISOString(),
        localOnly: true,
      };
      setMessages((prev) => [...prev.slice(-(MAX_LOCAL_MESSAGES - 1)), msg]);
      return true;
    },
    [profile.callsign],
  );

  const clearMessages = useCallback(() => {
    setMessages([]);
    setChatError(null);
  }, []);

  const inGame = bridge.state === "connected";

  const liveStatusLabel = useMemo(() => {
    if (!profile.share_game_activity) {
      return RU.companions.statusHidden;
    }
    if (bridge.state === "connected") {
      const rawEdition = bridge.hello?.edition ?? selectedInstallation?.edition ?? "Unknown";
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
  }, [bridge.state, bridge.pid, bridge.hello, profile.share_game_activity, selectedInstallation]);

  return {
    profile,
    loading,
    saving,
    error,
    notice,
    liveStatusLabel,
    inGame,
    messages,
    chatError,
    saveProfile,
    sendMessage,
    clearMessages,
  };
}
