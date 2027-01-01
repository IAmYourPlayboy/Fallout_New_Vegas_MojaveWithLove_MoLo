import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";

import type {
  BridgeListeners,
  BridgeSnapshot,
  BridgeStatusEvent,
  CapabilitiesChangedPayload,
  CoreFaultPayload,
  CoreHelloPayload,
  CreateProfileRequest,
  DiscoveredSdkPlugin,
  GameIniSettings,
  GameInstallation,
  HeartbeatEvent,
  IniBackupInfo,
  IniReadResponse,
  LaunchResult,
  LogEventPayload,
  MoLoProfile,
  PingResult,
  PluginEntry,
  PongEvent,
  ProfilesState,
  RestoredSaveResult,
  SaveAtlasSnapshot,
  SaveEventPayload,
  UiResyncPayload,
  UpdateProfileRequest,
  VfsStatusPayload,
} from "./types";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export async function discoverInstallations(): Promise<GameInstallation[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<GameInstallation[]>("discover_installations");
}

export async function addCustomInstallation(path: string): Promise<GameInstallation> {
  return invoke<GameInstallation>("add_custom_installation", { path });
}

export async function removeCustomInstallation(path: string): Promise<void> {
  return invoke<void>("remove_custom_installation", { path });
}

export async function listProfiles(): Promise<ProfilesState> {
  if (!isTauriRuntime()) {
    return {
      active_profile_id: "default-preview",
      profiles: [
        {
          id: "default-preview",
          name: "Стандартный",
          installation_id: null,
          log_level: "info",
          modules: { CoreHeartbeat: true },
          extra_args: [],
          launch_count: 0,
          last_launched_unix_ms: null,
        },
      ],
    };
  }
  return invoke<ProfilesState>("list_profiles");
}

export async function createProfile(req: CreateProfileRequest): Promise<MoLoProfile> {
  return invoke<MoLoProfile>("create_profile", { req });
}

export async function updateProfile(req: UpdateProfileRequest): Promise<MoLoProfile> {
  return invoke<MoLoProfile>("update_profile", { req });
}

export async function deleteProfile(profileId: string): Promise<ProfilesState> {
  return invoke<ProfilesState>("delete_profile", { profileId });
}

export async function setActiveProfile(profileId: string): Promise<ProfilesState> {
  return invoke<ProfilesState>("set_active_profile", { profileId });
}

export async function readGameIni(): Promise<IniReadResponse> {
  if (!isTauriRuntime()) {
    return {
      ini_dir: "",
      fallout_ini_present: false,
      fallout_prefs_present: false,
      fallout_ini_readonly: false,
      fallout_prefs_readonly: false,
      is_readonly: false,
      settings: {
        width: 1920,
        height: 1080,
        fullscreen: true,
        vsync: true,
        world_fov: 75,
        first_person_fov: 55,
        disable_mouse_accel: false,
        skip_intro_video: false,
        background_audio: false,
      },
      backups: [],
    };
  }
  return invoke<IniReadResponse>("read_game_ini");
}

export async function saveGameIni(settings: GameIniSettings): Promise<IniReadResponse> {
  return invoke<IniReadResponse>("save_game_ini", { settings });
}

export async function listIniBackups(): Promise<IniBackupInfo[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<IniBackupInfo[]>("list_ini_backups");
}

export async function restoreIniBackup(backupId: string): Promise<IniReadResponse> {
  return invoke<IniReadResponse>("restore_ini_backup", { backupId });
}

export async function listInstallationPlugins(
  installationId: string,
): Promise<PluginEntry[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<PluginEntry[]>("list_installation_plugins", { installationId });
}

export async function listSdkPlugins(
  profileId?: string | null,
): Promise<DiscoveredSdkPlugin[]> {
  if (!isTauriRuntime()) {
    return [];
  }
  return invoke<DiscoveredSdkPlugin[]>("list_sdk_plugins", {
    profileId: profileId ?? null,
  });
}

export async function trustSdkPlugin(
  pluginId: string,
  sha256: string,
  profileId?: string | null,
): Promise<DiscoveredSdkPlugin[]> {
  return invoke<DiscoveredSdkPlugin[]>("trust_sdk_plugin", {
    pluginId,
    sha256,
    profileId: profileId ?? null,
  });
}

export async function setProfileDevMode(
  profileId: string,
  devMode: boolean,
): Promise<MoLoProfile> {
  return invoke<MoLoProfile>("set_profile_dev_mode", {
    profileId,
    devMode,
  });
}

export async function getSaveAtlas(): Promise<SaveAtlasSnapshot> {
  if (!isTauriRuntime()) {
    return {
      saves_dir: "",
      nodes: [],
      total_backup_bytes: 0,
      backup_count: 0,
    };
  }
  return invoke<SaveAtlasSnapshot>("get_save_atlas");
}

export async function tagSaveBranch(
  nodeId: string,
  tag: string | null,
): Promise<SaveAtlasSnapshot> {
  return invoke<SaveAtlasSnapshot>("tag_save_branch", { nodeId, tag });
}

export async function restoreSaveBranch(
  nodeId: string,
  targetStem: string,
): Promise<RestoredSaveResult> {
  return invoke<RestoredSaveResult>("restore_save_branch", {
    nodeId,
    targetStem,
  });
}

export async function getBridgeState(): Promise<BridgeSnapshot> {
  if (!isTauriRuntime()) {
    return {
      state: "offline",
      pid: null,
      message: null,
      hello: null,
      heartbeat_count: 0,
      last_uptime_ms: null,
      logs: [],
    };
  }
  return invoke<BridgeSnapshot>("get_bridge_state");
}

export async function launchGame(
  installationId: string,
  profileId?: string | null,
): Promise<LaunchResult> {
  return invoke<LaunchResult>("launch_game", {
    installationId,
    profileId: profileId ?? null,
  });
}

export async function pingEngine(): Promise<PingResult> {
  return invoke<PingResult>("ping_engine");
}

export async function openLogsDir(): Promise<void> {
  return invoke<void>("open_logs_dir");
}

export async function pickGameDirectory(dialogTitle: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const selected = await open({
    directory: true,
    multiple: false,
    title: dialogTitle,
  });
  return typeof selected === "string" ? selected : null;
}

export async function minimizeWindow(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await getCurrentWindow().minimize();
}

export async function toggleMaximizeWindow(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await getCurrentWindow().toggleMaximize();
}

export async function closeWindow(): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await getCurrentWindow().close();
}

export async function subscribeBridgeEvents(
  listeners: BridgeListeners,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => {};
  }
  const unlisteners: UnlistenFn[] = await Promise.all([
    listen<BridgeStatusEvent>("bridge:status", (e) => listeners.onStatus(e.payload)),
    listen<CoreHelloPayload>("bridge:hello", (e) => listeners.onHello(e.payload)),
    listen<HeartbeatEvent>("bridge:heartbeat", (e) => listeners.onHeartbeat(e.payload)),
    listen<LogEventPayload>("bridge:log", (e) => listeners.onLog(e.payload)),
    listen<PongEvent>("bridge:pong", (e) => listeners.onPong(e.payload)),
    listen<CapabilitiesChangedPayload>("bridge:capabilities", (e) =>
      listeners.onCapabilities?.(e.payload),
    ),
    listen<VfsStatusPayload>("bridge:vfs_status", (e) => listeners.onVfsStatus?.(e.payload)),
    listen<SaveEventPayload>("bridge:save_event", (e) => listeners.onSaveEvent?.(e.payload)),
    listen<CoreFaultPayload>("bridge:fault", (e) => listeners.onFault?.(e.payload)),
    listen<UiResyncPayload>("ui:resync", (e) => listeners.onResync?.(e.payload)),
  ]);
  return () => {
    for (const u of unlisteners) {
      u();
    }
  };
}
