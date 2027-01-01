import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import App from "../App";
import type {
  BridgeListeners,
  GameInstallation,
  IniReadResponse,
  PluginEntry,
  ProfilesState,
  SocialProfileConfig,
} from "../api";

const mockDiscover = vi.fn<() => Promise<GameInstallation[]>>();
const mockGetBridge = vi.fn();
const mockLaunch = vi.fn();
const mockPing = vi.fn();
const mockOpenLogs = vi.fn();
const mockPickDir = vi.fn();
const mockAddCustom = vi.fn();
const mockRemoveCustom = vi.fn();
const mockListProfiles = vi.fn<() => Promise<ProfilesState>>();
const mockCreateProfile = vi.fn();
const mockUpdateProfile = vi.fn();
const mockDeleteProfile = vi.fn();
const mockSetActiveProfile = vi.fn();
const mockReadIni = vi.fn<() => Promise<IniReadResponse>>();
const mockSaveIni = vi.fn();
const mockRestoreIni = vi.fn();
const mockListPlugins = vi.fn<(id: string) => Promise<PluginEntry[]>>();
const mockGetSocial = vi.fn<() => Promise<SocialProfileConfig>>();
const mockSaveSocial = vi.fn();

let capturedListeners: BridgeListeners | null = null;

vi.mock("../api", () => ({
  isTauriRuntime: () => false,
  discoverInstallations: () => mockDiscover(),
  getBridgeState: () => mockGetBridge(),
  launchGame: (id: string, profileId?: string | null) => mockLaunch(id, profileId),
  pingEngine: () => mockPing(),
  openLogsDir: () => mockOpenLogs(),
  pickGameDirectory: (title: string) => mockPickDir(title),
  addCustomInstallation: (p: string) => mockAddCustom(p),
  removeCustomInstallation: (p: string) => mockRemoveCustom(p),
  listProfiles: () => mockListProfiles(),
  createProfile: (req: unknown) => mockCreateProfile(req),
  updateProfile: (req: unknown) => mockUpdateProfile(req),
  deleteProfile: (id: string) => mockDeleteProfile(id),
  setActiveProfile: (id: string) => mockSetActiveProfile(id),
  readGameIni: () => mockReadIni(),
  saveGameIni: (s: unknown) => mockSaveIni(s),
  listIniBackups: vi.fn().mockResolvedValue([]),
  restoreIniBackup: (id: string) => mockRestoreIni(id),
  listInstallationPlugins: (id: string) => mockListPlugins(id),
  getSocialProfile: () => mockGetSocial(),
  saveSocialProfile: (p: SocialProfileConfig) => mockSaveSocial(p),
  EMPTY_NET_SNAPSHOT: {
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
  },
  netSyncState: vi.fn().mockResolvedValue({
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
  }),
  netSwitchChannel: vi.fn().mockResolvedValue(undefined),
  netMarkRead: vi.fn().mockResolvedValue(undefined),
  netSendMessage: vi.fn().mockResolvedValue("1"),
  netRetryOutbox: vi.fn().mockResolvedValue(undefined),
  netLoadOlder: vi.fn().mockResolvedValue(0),
  netFetchPresence: vi.fn().mockResolvedValue({
    server_ts_ms: 0,
    online_total: 0,
    in_game_total: 0,
    page: 0,
    items: [],
  }),
  netSendSignal: vi.fn().mockResolvedValue(undefined),
  netDismissInvite: vi.fn().mockResolvedValue(undefined),
  netManualReconnect: vi.fn().mockResolvedValue(undefined),
  subscribeNetEvents: vi.fn().mockResolvedValue(() => {}),
  minimizeWindow: vi.fn().mockResolvedValue(undefined),
  toggleMaximizeWindow: vi.fn().mockResolvedValue(undefined),
  closeWindow: vi.fn().mockResolvedValue(undefined),
  subscribeBridgeEvents: async (listeners: BridgeListeners) => {
    capturedListeners = listeners;
    return () => {
      capturedListeners = null;
    };
  },
}));

const pcrInstallation: GameInstallation = {
  id: "pcr-001",
  edition: "SteamPCR",
  steam_app_id: 22490,
  steam_appid_txt_present: true,
  install_path: "D:\\SteamLibrary\\steamapps\\common\\Fallout New Vegas enplczru",
  exe_path: "D:\\SteamLibrary\\steamapps\\common\\Fallout New Vegas enplczru\\FalloutNV.exe",
  exe_version: "1.4.0.525",
  exe_size_bytes: 16549392,
  exe_sha256: "40d5a7c967a1ec5df1dc19c25f8df3ca74480aa95e8755171567f1129a3001fa",
  is_laa_4gb: false,
  is_custom: false,
  xnvse: {
    installed: false,
    loader_present: false,
    version: null,
  },
  capabilities: {
    has_base_esm: true,
    has_pcr_lang_esp: true,
    dlcs: [],
    all_plugins: ["FalloutNV.esm", "FalloutNV_lang.esp"],
  },
  health_checks: [
    {
      code: "LAA_DISABLED",
      level: "warning",
      message: "Флаг 4GB LAA не активен",
    },
  ],
};

describe("MoLo Launcher UI", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    capturedListeners = null;
    mockDiscover.mockResolvedValue([pcrInstallation]);
    mockGetBridge.mockResolvedValue({
      state: "offline",
      pid: null,
      message: null,
      hello: null,
      heartbeat_count: 0,
      last_uptime_ms: null,
      logs: [],
    });
    mockListProfiles.mockResolvedValue({
      active_profile_id: "prof-default",
      profiles: [
        {
          id: "prof-default",
          name: "Стандартный",
          installation_id: null,
          log_level: "info",
          modules: { CoreHeartbeat: true },
          extra_args: [],
          launch_count: 0,
          last_launched_unix_ms: null,
        },
      ],
    });
    mockReadIni.mockResolvedValue({
      ini_dir: "C:\\Users\\Test\\Documents\\My Games\\FalloutNV",
      fallout_ini_present: true,
      fallout_prefs_present: true,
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
    });
    mockListPlugins.mockResolvedValue([
      {
        filename: "FalloutNV.esm",
        size_bytes: 250000000,
        is_master: true,
        is_active: true,
        is_pcr_lang: false,
        dlc_tag: null,
        load_order_index: 0,
      },
      {
        filename: "FalloutNV_lang.esp",
        size_bytes: 4000000,
        is_master: false,
        is_active: true,
        is_pcr_lang: true,
        dlc_tag: null,
        load_order_index: 1,
      },
    ]);
    mockGetSocial.mockResolvedValue({
      callsign: "Курьер",
      share_game_activity: true,
    });
    mockLaunch.mockResolvedValue({
      session_id: "sess-1",
      pid: 7744,
      mode: "direct",
    });
    mockPing.mockResolvedValue({
      nonce: "n-1",
      rtt_ms: 2,
      core_uptime_ms: 4200,
    });
  });

  it("renders Steam PCR diagnostics including zero DLCs, LAA status, and SHA-256", async () => {
    const user = userEvent.setup();
    render(<App />);

    const pcrBadges = await screen.findAllByText(/Steam PCR · 22490/i);
    expect(pcrBadges.length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText(/0 DLC/i)).toBeInTheDocument();

    // Diagnostics tab shows full passport + SHA-256 + health warnings
    await user.click(screen.getByRole("button", { name: /Диагностика и логи/i }));
    expect(await screen.findByText(/40d5a7c9/i)).toBeInTheDocument();
    expect(screen.getByText(/Флаг 4GB LAA не активен/i)).toBeInTheDocument();
  });

  it("launches game with active profile, receives CoreHello + Heartbeat, pings engine, and resets on relaunch", async () => {
    const user = userEvent.setup();
    render(<App />);

    const launchBtn = await screen.findByRole("button", {
      name: /Запустить Fallout: New Vegas/i,
    });
    await user.click(launchBtn);

    expect(mockLaunch).toHaveBeenCalledWith("pcr-001", "prof-default");

    await waitFor(() => expect(capturedListeners).not.toBeNull());

    act(() => {
      capturedListeners?.onHello({
        pid: 7744,
        core_version: "0.2.0",
        edition: "SteamPCR",
        exe_sha256: pcrInstallation.exe_sha256,
        is_laa_4gb: false,
        xnvse_active: false,
        modules: [{ id: "CoreHeartbeat", version: "0.2.0", status: "active" }],
      });
      capturedListeners?.onStatus({
        state: "connected",
        pid: 7744,
        message: "Мост MoLo.Core активен",
      });
      capturedListeners?.onHeartbeat({
        uptime_ms: 2000,
        active_modules: ["CoreHeartbeat"],
        count: 1,
      });
      capturedListeners?.onLog({
        level: "info",
        module: "MoLo.Core",
        message: "Initialized inside PID 7744",
      });
    });

    const connectedBadges = await screen.findAllByText(/Подключено · PID 7744/i);
    expect(connectedBadges.length).toBeGreaterThanOrEqual(1);

    const pingBtn = screen.getByRole("button", { name: /Ping движок/i });
    expect(pingBtn).toBeEnabled();
    await user.click(pingBtn);

    expect(mockPing).toHaveBeenCalledTimes(1);
    expect(await screen.findByText(/2 мс/i)).toBeInTheDocument();

    // Open Diagnostics to verify live log line arrived
    await user.click(screen.getByRole("button", { name: /Диагностика и логи/i }));
    expect(await screen.findByText(/Initialized inside PID 7744/i)).toBeInTheDocument();

    // Disconnect clears PID and relaunching clears stale logs
    act(() => {
      capturedListeners?.onStatus({
        state: "disconnected",
        pid: null,
        message: "Игра завершена",
      });
    });
    expect(screen.queryByText(/Подключено · PID 7744/i)).not.toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /Главная/i }));
    const relaunchBtn = await screen.findByRole("button", {
      name: /Запустить Fallout: New Vegas/i,
    });
    await user.click(relaunchBtn);

    await user.click(screen.getByRole("button", { name: /Диагностика и логи/i }));
    expect(screen.queryByText(/Initialized inside PID 7744/i)).not.toBeInTheDocument();
  });
});
