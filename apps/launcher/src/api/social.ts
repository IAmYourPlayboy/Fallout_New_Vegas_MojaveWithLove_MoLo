import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { isTauriRuntime } from "./game";
import type {
  NetListeners,
  NetSnapshot,
  SocialProfileConfig,
  UiPresenceResponse,
  UiResyncPayload,
} from "./types";

export const EMPTY_NET_SNAPSHOT: NetSnapshot = {
  state_rev: 0,
  status: { kind: "offline" },
  server_url: null,
  net_enabled: true,
  peer_id: null,
  peer_tag: null,
  active_channel_id: 0,
  online_total: 0,
  in_game_total: 0,
  read_only: false,
  motd: "",
  min_client_ver: 0,
  update_recommended: false,
  clock_offset_ms: 0,
  channel_slowmodes: [0, 0, 0],
  unread_counts: [0, 0, 0],
  messages: [[], [], []],
  outbox: [],
  pending_invites: [],
  presence: [],
  presence_total: 0,
  presence_in_game_total: 0,
  current_location: null,
  last_notice: null,
};

export async function getSocialProfile(): Promise<SocialProfileConfig> {
  if (!isTauriRuntime()) {
    return {
      callsign: "Курьер",
      share_game_activity: true,
      share_save_location: false,
      allow_invites: true,
      net_enabled: true,
      server_url: null,
      fos_encoding: null,
      ignore_list: [],
    };
  }
  return invoke<SocialProfileConfig>("get_social_profile");
}

export async function saveSocialProfile(
  profile: SocialProfileConfig,
): Promise<SocialProfileConfig> {
  if (!isTauriRuntime()) {
    return profile;
  }
  return invoke<SocialProfileConfig>("save_social_profile", { profile });
}

export async function netSyncState(): Promise<NetSnapshot> {
  if (!isTauriRuntime()) {
    return EMPTY_NET_SNAPSHOT;
  }
  return invoke<NetSnapshot>("net_sync_state");
}

export async function netSwitchChannel(channelId: number): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("net_switch_channel", { channelId });
}

export async function netMarkRead(channelId: number): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("net_mark_read", { channelId });
}

export async function netSendMessage(
  channelId: number,
  body: string,
): Promise<string> {
  return invoke<string>("net_send_message", { channelId, body });
}

export async function netRetryOutbox(clientMsgId: string): Promise<void> {
  await invoke<void>("net_retry_outbox", { clientMsgId });
}

export async function netLoadOlder(
  channelId: number,
  beforeSeq: string,
): Promise<number> {
  return invoke<number>("net_load_older", { channelId, beforeSeq });
}

export async function netFetchPresence(
  page: number,
  limit: number,
  inGameOnly: boolean,
): Promise<UiPresenceResponse> {
  return invoke<UiPresenceResponse>("net_fetch_presence", {
    page,
    limit,
    inGameOnly,
  });
}

export async function netSendSignal(
  targetPeerId: string,
  kind: 1 | 2,
  payload?: string,
): Promise<void> {
  await invoke<void>("net_send_signal", {
    targetPeerId,
    kind,
    payload: payload ?? null,
  });
}

export async function netDismissInvite(signalId: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("net_dismiss_invite", { signalId });
}

export async function netManualReconnect(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke<void>("net_manual_reconnect");
}

export async function subscribeNetEvents(
  listeners: NetListeners,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const unlisteners: UnlistenFn[] = await Promise.all([
    listen<{ state_rev: number }>("net:state", (e) =>
      listeners.onStateDirty(e.payload.state_rev ?? 0),
    ),
    listen<{ state_rev: number }>("net:signal", (e) =>
      listeners.onStateDirty(e.payload.state_rev ?? 0),
    ),
    listen<{ state_rev: number }>("net:peer_id_changed", (e) =>
      listeners.onStateDirty(e.payload.state_rev ?? 0),
    ),
    listen<UiResyncPayload>("ui:resync", (e) => listeners.onResync(e.payload)),
  ]);
  return () => {
    for (const u of unlisteners) {
      u();
    }
  };
}
