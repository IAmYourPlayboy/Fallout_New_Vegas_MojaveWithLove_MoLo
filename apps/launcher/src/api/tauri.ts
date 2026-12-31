import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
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

export interface BridgeListeners {
  onStatus: (ev: BridgeStatusEvent) => void;
  onHello: (ev: CoreHelloPayload) => void;
  onHeartbeat: (ev: HeartbeatEvent) => void;
  onLog: (ev: LogEventPayload) => void;
  onPong: (ev: PongEvent) => void;
}

function isTauriRuntime(): boolean {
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

export async function launchGame(installationId: string): Promise<LaunchResult> {
  return invoke<LaunchResult>("launch_game", { installationId });
}

export async function pingEngine(): Promise<PingResult> {
  return invoke<PingResult>("ping_engine");
}

export async function openLogsDir(): Promise<void> {
  return invoke<void>("open_logs_dir");
}

export async function pickGameDirectory(): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  const selected = await open({
    directory: true,
    multiple: false,
    title: "Выберите папку с Fallout: New Vegas",
  });
  return typeof selected === "string" ? selected : null;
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
