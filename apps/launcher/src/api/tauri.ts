import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open } from "@tauri-apps/plugin-dialog";

export type Edition = "SteamPCR" | "SteamWW" | "GOG" | "Epic" | "Unknown";

export interface XnvseInfo {
  installed: boolean;
  loader_present: boolean;
  version: string | null;
}

export interface Capabilities {
  has_base_esm: boolean;
  has_pcr_lang_esp: boolean;
  dlcs: string[];
  all_plugins: string[];
}

export type HealthLevel = "ok" | "warning" | "error";

export interface HealthCheck {
  code: string;
  level: HealthLevel;
  message: string;
}

export interface GameInstallation {
  id: string;
  edition: Edition;
  steam_app_id: number | null;
  steam_appid_txt_present: boolean;
  install_path: string;
  exe_path: string;
  exe_version: string | null;
  exe_size_bytes: number;
  exe_sha256: string;
  is_laa_4gb: boolean;
  is_custom: boolean;
  xnvse: XnvseInfo;
  capabilities: Capabilities;
  health_checks: HealthCheck[];
}

export type BridgeConnectionState =
  | "offline"
  | "launching"
  | "connected"
  | "disconnected"
  | "error";

export interface ModuleStatusPayload {
  id: string;
  version: string;
  status: "active" | "disabled" | "failed" | string;
}

export interface CoreHelloPayload {
  pid: number;
  core_version: string;
  edition: string;
  exe_sha256: string;
  is_laa_4gb: boolean;
  xnvse_active: boolean;
  modules: ModuleStatusPayload[];
}

export interface LogEventPayload {
  level: "debug" | "info" | "warn" | "error" | string;
  module: string;
  message: string;
}

export interface BridgeSnapshot {
  state: BridgeConnectionState;
  pid: number | null;
  message: string | null;
  hello: CoreHelloPayload | null;
  heartbeat_count: number;
  last_uptime_ms: number | null;
  logs: LogEventPayload[];
}

export interface BridgeStatusEvent {
  state: BridgeConnectionState;
  pid: number | null;
  message: string | null;
}

export interface HeartbeatEvent {
  uptime_ms: number;
  active_modules: string[];
  count: number;
}

export interface PongEvent {
  nonce: string;
  rtt_ms: number;
  core_uptime_ms: number;
}

export interface LaunchResult {
  session_id: string;
  pid: number;
  mode: "direct" | "steam-attach";
}

export interface PingResult {
  nonce: string;
  rtt_ms: number;
  core_uptime_ms: number;
}

export type CoreLogLevel = "debug" | "info" | "warn" | "error";

export interface MoLoProfile {
  id: string;
  name: string;
  installation_id: string | null;
  log_level: CoreLogLevel | string;
  modules: Record<string, boolean>;
  extra_args: string[];
  launch_count: number;
  last_launched_unix_ms: number | null;
}

export interface ProfilesState {
  active_profile_id: string;
  profiles: MoLoProfile[];
}

export interface CreateProfileRequest {
  name: string;
  clone_from_id: string | null;
  installation_id: string | null;
}

export interface UpdateProfileRequest {
  id: string;
  name: string;
  installation_id: string | null;
  log_level: CoreLogLevel | string;
  modules: Record<string, boolean>;
  extra_args: string[];
}

export interface SocialProfileConfig {
  callsign: string;
  share_game_activity: boolean;
}

export interface GameIniSettings {
  width: number;
  height: number;
  fullscreen: boolean;
  vsync: boolean;
  world_fov: number;
  first_person_fov: number;
  disable_mouse_accel: boolean;
  skip_intro_video: boolean;
  background_audio: boolean;
}

export interface IniBackupInfo {
  id: string;
  created_unix_ms: number;
  has_fallout_ini: boolean;
  has_fallout_prefs: boolean;
}

export interface IniReadResponse {
  ini_dir: string;
  fallout_ini_present: boolean;
  fallout_prefs_present: boolean;
  settings: GameIniSettings;
  backups: IniBackupInfo[];
}

export interface PluginEntry {
  filename: string;
  size_bytes: number;
  is_master: boolean;
  is_active: boolean;
  is_pcr_lang: boolean;
  dlc_tag: string | null;
  load_order_index: number | null;
}

export interface BridgeListeners {
  onStatus: (ev: BridgeStatusEvent) => void;
  onHello: (ev: CoreHelloPayload) => void;
  onHeartbeat: (ev: HeartbeatEvent) => void;
  onLog: (ev: LogEventPayload) => void;
  onPong: (ev: PongEvent) => void;
}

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

export async function getSocialProfile(): Promise<SocialProfileConfig> {
  if (!isTauriRuntime()) {
    return { callsign: "Курьер", share_game_activity: true };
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
  ]);
  return () => {
    for (const u of unlisteners) {
      u();
    }
  };
}
