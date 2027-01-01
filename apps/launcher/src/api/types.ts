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
  share_save_location?: boolean;
  allow_invites?: boolean;
  net_enabled?: boolean;
  server_url?: string | null;
  fos_encoding?: string | null;
  ignore_list?: number[];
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
  fallout_ini_readonly: boolean;
  fallout_prefs_readonly: boolean;
  is_readonly: boolean;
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
