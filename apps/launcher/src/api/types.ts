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
  state_rev?: number;
  pid: number;
  core_version: string;
  edition: string;
  exe_sha256: string;
  is_laa_4gb: boolean;
  xnvse_active: boolean;
  modules: ModuleStatusPayload[];
}

export interface LogEventPayload {
  state_rev?: number;
  level: "debug" | "info" | "warn" | "error" | string;
  module: string;
  message: string;
}

export interface BridgeCapabilities {
  phase2_ready: boolean;
  xnvse_active: boolean;
  main_loop_tick: boolean;
  vfs_active: boolean;
}

export interface CapabilitiesChangedPayload {
  state_rev?: number;
  capabilities: BridgeCapabilities;
  reason: string;
}

export interface VfsRecentEvent {
  ts_ms: number;
  op: string;
  path: string;
  target: string;
}

export interface VfsStatusPayload {
  state_rev?: number;
  vfs_mode: string;
  vfs_hits: number;
  vfs_cow_count: number;
  vfs_whiteouts: number;
  vfs_passthrough_count: number;
  recent_events: VfsRecentEvent[];
}

export interface SaveEventPayload {
  state_rev?: number;
  event_kind: string;
  path_utf8: string;
  source: string;
}

export interface CoreFaultPayload {
  state_rev?: number;
  module_id: string;
  status: string;
  seh_code: string | null;
  dump_path: string | null;
  detail: string;
}

export interface BridgeSnapshot {
  state_rev?: number;
  state: BridgeConnectionState;
  pid: number | null;
  message: string | null;
  hello: CoreHelloPayload | null;
  heartbeat_count: number;
  last_uptime_ms: number | null;
  logs: LogEventPayload[];
  capabilities?: BridgeCapabilities;
  vfs_status?: VfsStatusPayload | null;
  plugin_statuses?: ModuleStatusPayload[];
  save_events?: SaveEventPayload[];
  faults?: CoreFaultPayload[];
}

export interface BridgeStatusEvent {
  state_rev?: number;
  state: BridgeConnectionState;
  pid: number | null;
  message: string | null;
}

export interface HeartbeatEvent {
  state_rev?: number;
  uptime_ms: number;
  active_modules: string[];
  count: number;
}

export interface PongEvent {
  state_rev?: number;
  nonce: string;
  rtt_ms: number;
  core_uptime_ms: number;
}

export interface UiResyncPayload {
  bridge_state_rev: number;
  net_state_rev: number;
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
  dev_mode?: boolean;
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
  dev_mode?: boolean;
}

export type PluginTrustStatus =
  | "data_only"
  | "trusted"
  | "untrusted"
  | "needs_retrust"
  | "blocked_mismatch"
  | "missing_entry";

export interface DiscoveredSdkPlugin {
  id: string;
  version: string;
  tier: "data-only" | "native-x86" | string;
  priority: number;
  plugin_dir: string;
  entry_dll_path: string | null;
  current_sha256: string | null;
  trusted_sha256: string | null;
  trust_status: PluginTrustStatus;
  capabilities: string[];
  vfs_layers_count: number;
  tick_budget_us: number;
  ipc_rate_limit_per_sec: number;
}

export type SaveEdgeKind = "xnvse" | "header_monotonic" | "unlinked";

export interface SaveAtlasNode {
  id: string;
  filename: string;
  player_name: string;
  player_title: string;
  player_level: number;
  location: string;
  playtime: string;
  save_number: number;
  modified_unix_ms: number;
  has_nvse_cosave: boolean;
  parent_id: string | null;
  edge_kind: SaveEdgeKind;
  branch_tag: string | null;
  thumb_path: string | null;
  thumb_data_url?: string | null;
  backup_size_bytes: number;
}

export interface SaveAtlasSnapshot {
  saves_dir: string;
  nodes: SaveAtlasNode[];
  total_backup_bytes: number;
  backup_count: number;
}

export interface RestoredSaveResult {
  target_fos_path: string;
  target_nvse_path: string | null;
  write_order: string[];
  suppressed_names: string[];
}

export interface SocialProfileConfig {
  callsign: string;
  share_game_activity: boolean;
  share_save_location?: boolean;
  allow_invites?: boolean;
  net_enabled?: boolean;
  server_url?: string | null;
  fos_encoding?: string | null;
  ignore_list?: string[];
}

export type NetStatus =
  | { kind: "offline" }
  | { kind: "connecting" }
  | { kind: "solving_pow" }
  | { kind: "connected" }
  | { kind: "reconnecting"; attempt: number; reason: string }
  | { kind: "clock_error" }
  | { kind: "revoked" }
  | { kind: "replaced" }
  | { kind: "update_required" }
  | { kind: "rate_limited" };

export type OutboxStatus =
  | { kind: "pending" }
  | { kind: "sending" }
  | { kind: "failed"; reason: string };

export interface OutboxEntry {
  client_msg_id: string;
  channel_id: number;
  body: string;
  created_ts_ms: number;
  server_epoch: string;
  acked_seq?: string | null;
  status: OutboxStatus;
}

export interface CachedMessage {
  channel_id: number;
  seq: number;
  ts_ms: number;
  author_id: string;
  author_tag: string;
  edition: number;
  callsign: string;
  body: string;
  gap_before?: boolean;
}

export interface IncomingSignal {
  signal_id: string;
  from_peer_id: string;
  from_tag: string;
  from_callsign: string;
  from_edition: number;
  kind: number;
  payload_utf8: string;
  ts_ms: number;
}

export interface UiPeerEntry {
  peer_id: string;
  peer_tag: string;
  callsign: string;
  edition: number;
  in_game: boolean;
  allow_invites: boolean;
  location: string;
}

export interface UiPresenceResponse {
  server_ts_ms: number;
  online_total: number;
  in_game_total: number;
  page: number;
  items: UiPeerEntry[];
}

export interface NetSnapshot {
  state_rev: number;
  status: NetStatus;
  server_url: string | null;
  net_enabled: boolean;
  peer_id: string | null;
  peer_tag: string | null;
  active_channel_id: number;
  online_total: number;
  in_game_total: number;
  read_only: boolean;
  motd: string;
  min_client_ver: number;
  update_recommended: boolean;
  clock_offset_ms: number;
  channel_slowmodes: [number, number, number];
  unread_counts: [number, number, number];
  messages: [CachedMessage[], CachedMessage[], CachedMessage[]];
  outbox: OutboxEntry[];
  pending_invites: IncomingSignal[];
  presence: UiPeerEntry[];
  presence_total: number;
  presence_in_game_total: number;
  current_location: string | null;
  last_notice: string | null;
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
  onCapabilities?: (ev: CapabilitiesChangedPayload) => void;
  onVfsStatus?: (ev: VfsStatusPayload) => void;
  onSaveEvent?: (ev: SaveEventPayload) => void;
  onFault?: (ev: CoreFaultPayload) => void;
  onResync?: (ev: UiResyncPayload) => void;
}

export interface NetListeners {
  onStateDirty: (stateRev: number) => void;
  onResync: (ev: UiResyncPayload) => void;
}
