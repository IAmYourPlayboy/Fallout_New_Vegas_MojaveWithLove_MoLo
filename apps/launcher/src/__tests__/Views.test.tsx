import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import App from "../App";
import type {
  BridgeListeners,
  CreateProfileRequest,
  DiscoveredSdkPlugin,
  GameIniSettings,
  GameInstallation,
  IniReadResponse,
  MoLoProfile,
  NetSnapshot,
  PluginEntry,
  ProfilesState,
  RestoredSaveResult,
  SaveAtlasSnapshot,
  SocialProfileConfig,
  UpdateProfileRequest,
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
const mockCreateProfile = vi.fn<(req: CreateProfileRequest) => Promise<MoLoProfile>>();
const mockUpdateProfile = vi.fn<(req: UpdateProfileRequest) => Promise<MoLoProfile>>();
const mockDeleteProfile = vi.fn<(id: string) => Promise<ProfilesState>>();
const mockSetActiveProfile = vi.fn<(id: string) => Promise<ProfilesState>>();
const mockReadIni = vi.fn<() => Promise<IniReadResponse>>();
const mockSaveIni = vi.fn<(s: GameIniSettings) => Promise<IniReadResponse>>();
const mockRestoreIni = vi.fn<(id: string) => Promise<IniReadResponse>>();
const mockListPlugins = vi.fn<(id: string) => Promise<PluginEntry[]>>();
const mockListSdkPlugins = vi.fn<(pid?: string | null) => Promise<DiscoveredSdkPlugin[]>>();
const mockTrustSdkPlugin =
  vi.fn<(id: string, sha: string, pid?: string | null) => Promise<DiscoveredSdkPlugin[]>>();
const mockSetProfileDevMode = vi.fn<(pid: string, dm: boolean) => Promise<MoLoProfile>>();
const mockGetSaveAtlas = vi.fn<() => Promise<SaveAtlasSnapshot>>();
const mockTagSaveBranch = vi.fn<(id: string, tag: string | null) => Promise<SaveAtlasSnapshot>>();
const mockRestoreSaveBranch = vi.fn<(id: string, stem: string) => Promise<RestoredSaveResult>>();
const mockGetSocial = vi.fn<() => Promise<SocialProfileConfig>>();
const mockSaveSocial = vi.fn<(p: SocialProfileConfig) => Promise<SocialProfileConfig>>();
const mockNetSyncState = vi.fn<() => Promise<NetSnapshot>>();
const mockNetSendSignal = vi.fn<(target: string, kind: 1 | 2, payload?: string) => Promise<void>>();
const mockNetDismissInvite = vi.fn<(id: string) => Promise<void>>();

let capturedListeners: BridgeListeners | null = null;

const offlineNetSnapshot: NetSnapshot = {
  state_rev: 1,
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

vi.mock("../api", () => ({
  isTauriRuntime: () => false,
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
  discoverInstallations: () => mockDiscover(),
  getBridgeState: () => mockGetBridge(),
  launchGame: (id: string, profileId?: string | null) => mockLaunch(id, profileId),
  pingEngine: () => mockPing(),
  openLogsDir: () => mockOpenLogs(),
  pickGameDirectory: (title: string) => mockPickDir(title),
  addCustomInstallation: (p: string) => mockAddCustom(p),
  removeCustomInstallation: (p: string) => mockRemoveCustom(p),
  listProfiles: () => mockListProfiles(),
  createProfile: (req: CreateProfileRequest) => mockCreateProfile(req),
  updateProfile: (req: UpdateProfileRequest) => mockUpdateProfile(req),
  deleteProfile: (id: string) => mockDeleteProfile(id),
  setActiveProfile: (id: string) => mockSetActiveProfile(id),
  readGameIni: () => mockReadIni(),
  saveGameIni: (s: GameIniSettings) => mockSaveIni(s),
  listIniBackups: vi.fn().mockResolvedValue([]),
  restoreIniBackup: (id: string) => mockRestoreIni(id),
  listInstallationPlugins: (id: string) => mockListPlugins(id),
  listSdkPlugins: (pid?: string | null) => mockListSdkPlugins(pid),
  trustSdkPlugin: (id: string, sha: string, pid?: string | null) =>
    mockTrustSdkPlugin(id, sha, pid),
  setProfileDevMode: (pid: string, dm: boolean) => mockSetProfileDevMode(pid, dm),
  getSaveAtlas: () => mockGetSaveAtlas(),
  tagSaveBranch: (id: string, tag: string | null) => mockTagSaveBranch(id, tag),
  restoreSaveBranch: (id: string, stem: string) => mockRestoreSaveBranch(id, stem),
  getSocialProfile: () => mockGetSocial(),
  saveSocialProfile: (p: SocialProfileConfig) => mockSaveSocial(p),
  netSyncState: () => mockNetSyncState(),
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
  netSendSignal: (target: string, kind: 1 | 2, payload?: string) =>
    mockNetSendSignal(target, kind, payload),
  netDismissInvite: (id: string) => mockNetDismissInvite(id),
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
  health_checks: [],
};

const defaultProfile: MoLoProfile = {
  id: "prof-default",
  name: "Стандартный",
  installation_id: null,
  log_level: "info",
  modules: { CoreHeartbeat: true },
  extra_args: [],
  launch_count: 1,
  last_launched_unix_ms: 1700000000000,
};

const baseIniResponse: IniReadResponse = {
  ini_dir: "C:\\Users\\Courier\\Documents\\My Games\\FalloutNV",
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
  backups: [
    {
      id: "ini-backup-1700000000000",
      created_unix_ms: 1700000000000,
      has_fallout_ini: true,
      has_fallout_prefs: true,
    },
  ],
};

describe("MoLo v0.2 6-View Launcher & Offline Global Chat", () => {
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
      active_profile_id: defaultProfile.id,
      profiles: [defaultProfile],
    });
    mockReadIni.mockResolvedValue(baseIniResponse);
    mockSaveIni.mockImplementation(async (settings) => ({
      ...baseIniResponse,
      settings,
    }));
    mockRestoreIni.mockResolvedValue(baseIniResponse);
    mockListPlugins.mockResolvedValue([
      {
        filename: "FalloutNV.esm",
        size_bytes: 268435456,
        is_master: true,
        is_active: true,
        is_pcr_lang: false,
        dlc_tag: null,
        load_order_index: 0,
      },
      {
        filename: "FalloutNV_lang.esp",
        size_bytes: 4194304,
        is_master: false,
        is_active: true,
        is_pcr_lang: true,
        dlc_tag: null,
        load_order_index: 1,
      },
      {
        filename: "OptionalMod.esp",
        size_bytes: 102400,
        is_master: false,
        is_active: false,
        is_pcr_lang: false,
        dlc_tag: null,
        load_order_index: null,
      },
    ]);
    mockListSdkPlugins.mockResolvedValue([]);
    mockTrustSdkPlugin.mockResolvedValue([]);
    mockSetProfileDevMode.mockResolvedValue({ ...defaultProfile, dev_mode: true });
    mockGetSaveAtlas.mockResolvedValue({
      saves_dir: "D:\\Документы\\My Games\\FalloutNV\\Saves",
      nodes: [],
      total_backup_bytes: 0,
      backup_count: 0,
    });
    mockTagSaveBranch.mockResolvedValue({
      saves_dir: "D:\\Документы\\My Games\\FalloutNV\\Saves",
      nodes: [],
      total_backup_bytes: 0,
      backup_count: 0,
    });
    mockRestoreSaveBranch.mockResolvedValue({
      target_fos_path: "D:\\Документы\\My Games\\FalloutNV\\Saves\\Branch_01.fos",
      target_nvse_path: null,
      write_order: ["Branch_01.fos"],
      suppressed_names: ["Branch_01.fos"],
    });
    mockGetSocial.mockResolvedValue({
      callsign: "Курьер",
      share_game_activity: true,
      share_save_location: false,
      allow_invites: true,
      net_enabled: true,
      server_url: null,
      fos_encoding: null,
      ignore_list: [],
    });
    mockSaveSocial.mockImplementation(async (p) => p);
    mockNetSyncState.mockResolvedValue(offlineNetSnapshot);
    mockNetSendSignal.mockResolvedValue(undefined);
    mockNetDismissInvite.mockResolvedValue(undefined);
    mockRemoveCustom.mockResolvedValue(undefined);
    mockPing.mockResolvedValueOnce({ nonce: "p1", rtt_ms: 2, core_uptime_ms: 1000 });
    mockPing.mockResolvedValueOnce({ nonce: "p2", rtt_ms: 6, core_uptime_ms: 2000 });
  });

  it("preserves live bridge PID, Heartbeat count, and logs while navigating across all 6 views", async () => {
    const user = userEvent.setup();
    render(<App />);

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
        message: "Активно",
      });
      capturedListeners?.onHeartbeat({
        uptime_ms: 4000,
        active_modules: ["CoreHeartbeat"],
        count: 3,
      });
      capturedListeners?.onLog({
        level: "warn",
        module: "CoreHeartbeat",
        message: "Heartbeat tick #3",
      });
    });

    // Navigate through all 6 tabs
    await user.click(screen.getByRole("button", { name: /^Профили$/i }));
    await user.click(screen.getByRole("button", { name: /^Настройки игры$/i }));
    await user.click(screen.getByRole("button", { name: /^Плагины и данные$/i }));
    await user.click(screen.getByRole("button", { name: /^Сообщники$/i }));
    expect(
      (await screen.findAllByText(/В Мохаве · Steam PCR · PID 7744/i)).length,
    ).toBeGreaterThanOrEqual(1);

    await user.click(screen.getByRole("button", { name: /^Диагностика и логи$/i }));
    expect(await screen.findByText(/Heartbeat tick #3/i)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: /^Главная$/i }));
    expect((await screen.findAllByText(/Подключено · PID 7744/i)).length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText("#3")).toBeInTheDocument();
  });

  it("manages Cyrillic profiles and disables deleting the last profile", async () => {
    const user = userEvent.setup();
    const created: MoLoProfile = {
      id: "prof-hardcore",
      name: "Выживание (Хардкор)",
      installation_id: null,
      log_level: "info",
      modules: { CoreHeartbeat: true },
      extra_args: [],
      launch_count: 0,
      last_launched_unix_ms: null,
    };
    mockCreateProfile.mockResolvedValue(created);
    mockListProfiles
      .mockResolvedValueOnce({ active_profile_id: defaultProfile.id, profiles: [defaultProfile] })
      .mockResolvedValueOnce({
        active_profile_id: defaultProfile.id,
        profiles: [defaultProfile, created],
      });
    mockUpdateProfile.mockResolvedValue({
      ...defaultProfile,
      log_level: "debug",
      modules: { CoreHeartbeat: false },
    });

    render(<App />);
    await user.click(screen.getByRole("button", { name: /^Профили$/i }));

    // With 1 profile, delete must be disabled
    const deleteBtn = await screen.findByRole("button", { name: /Удалить профиль/i });
    expect(deleteBtn).toBeDisabled();

    // Update log level and toggle CoreHeartbeat
    const levelSelect = screen.getByLabelText(/Уровень логов ядра/i);
    await user.selectOptions(levelSelect, "debug");
    const hbToggle = screen.getByLabelText(/CoreHeartbeat/i);
    await user.click(hbToggle);
    await user.click(screen.getByRole("button", { name: /Сохранить изменения/i }));

    expect(mockUpdateProfile).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "prof-default",
        log_level: "debug",
        modules: expect.objectContaining({ CoreHeartbeat: false }),
      }),
    );

    // Create a new Cyrillic profile
    const nameInput = screen.getByPlaceholderText(/Выживание \(Хардкор\)/i);
    await user.type(nameInput, "Выживание (Хардкор)");
    await user.click(screen.getByRole("button", { name: /Создать профиль/i }));

    expect(mockCreateProfile).toHaveBeenCalledWith(
      expect.objectContaining({ name: "Выживание (Хардкор)" }),
    );
    expect(
      (await screen.findAllByText("Выживание (Хардкор)")).length,
    ).toBeGreaterThanOrEqual(1);
  });

  it("edits Fallout INI settings, saves with backup, and restores a backup", async () => {
    const user = userEvent.setup();
    render(<App />);

    await user.click(screen.getByRole("button", { name: /^Настройки игры$/i }));
    const skipIntroCheckbox = await screen.findByLabelText(/Пропускать вступительные ролики/i);
    expect(skipIntroCheckbox).not.toBeChecked();

    await user.click(skipIntroCheckbox);
    await user.click(screen.getByRole("button", { name: /Сохранить \(с автобэкапом\)/i }));

    expect(mockSaveIni).toHaveBeenCalledWith(
      expect.objectContaining({ skip_intro_video: true, width: 1920, height: 1080 }),
    );
    expect(await screen.findByText(/Настройки INI сохранены/i)).toBeInTheDocument();

    const restoreBtn = screen.getByRole("button", { name: /Восстановить/i });
    await user.click(restoreBtn);
    expect(mockRestoreIni).toHaveBeenCalledWith("ini-backup-1700000000000");
  });

  it("displays read-only plugins table, hides remove for auto-discovered, and removes custom installations", async () => {
    const user = userEvent.setup();
    const { unmount } = render(<App />);

    await user.click(screen.getByRole("button", { name: /^Плагины и данные$/i }));
    expect(await screen.findByText("FalloutNV.esm")).toBeInTheDocument();
    expect(screen.getByText("FalloutNV_lang.esp")).toBeInTheDocument();
    expect(screen.getByText("OptionalMod.esp")).toBeInTheDocument();
    expect(screen.getAllByText(/Только чтение/i).length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText(/Найдена автоматически/i)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Убрать из списка/i })).not.toBeInTheDocument();

    unmount();

    mockDiscover.mockResolvedValue([{ ...pcrInstallation, is_custom: true }]);
    render(<App />);
    await user.click(screen.getByRole("button", { name: /^Плагины и данные$/i }));
    const removeBtn = await screen.findByRole("button", { name: /Убрать из списка/i });
    await user.click(removeBtn);
    expect(mockRemoveCustom).toHaveBeenCalledWith(pcrInstallation.install_path);
  });

  it("saves callsign and offline toggle in Companions, switches 3 channels, and enforces dual 280 chars / 1024 B limit in GlobalChatDock", async () => {
    const user = userEvent.setup();
    render(<App />);

    await user.click(screen.getByRole("button", { name: /^Сообщники$/i }));
    expect(await screen.findByText(/Автономный режим \(0 сокетов\)/i)).toBeInTheDocument();
    expect(screen.getAllByText(/В лаунчере/i).length).toBeGreaterThanOrEqual(1);

    const callsignInput = screen.getByLabelText(/Позывной/i);
    await user.clear(callsignInput);
    // 25 Unicode scalar values must disable save button even with astral emoji
    fireEvent.change(callsignInput, { target: { value: "🔥".repeat(25) } });
    expect(screen.getByText("25/24")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Сохранить профиль/i })).toBeDisabled();

    await user.clear(callsignInput);
    await user.type(callsignInput, "Рейнджер-6");
    await user.click(screen.getByLabelText(/Автономный режим/i));
    await user.click(screen.getByRole("button", { name: /Сохранить профиль/i }));

    expect(mockSaveSocial).toHaveBeenCalledWith(
      expect.objectContaining({
        callsign: "Рейнджер-6",
        share_game_activity: true,
        net_enabled: false,
      }),
    );

    // Open Global Chat Dock from TitleBar and switch channels
    await user.click(screen.getByRole("button", { name: /Глобальный чат/i }));
    const chatInput = await screen.findByPlaceholderText(/Сообщение в #мохаве-общий/i);

    await user.type(chatInput, "Привет, Мохаве!");
    await user.click(screen.getByRole("button", { name: /^Отправить$/i }));

    expect(await screen.findByText("Привет, Мохаве!")).toBeInTheDocument();
    expect(screen.getByText(/seq #1/i)).toBeInTheDocument();

    // Switch to #моды-и-сборки tab
    await user.click(screen.getByRole("tab", { name: /#моды-и-сборки/i }));
    const ch1Input = await screen.findByPlaceholderText(/Сообщение в #моды-и-сборки/i);

    // 260 4-byte astral emoji = 260 chars <= 280 BUT 1040 UTF-8 bytes > 1024 B -> MUST be rejected!
    const tooManyBytes = "🔥".repeat(260);
    fireEvent.change(ch1Input, {
      target: { value: tooManyBytes },
    });
    await user.click(screen.getByRole("button", { name: /^Отправить$/i }));
    expect(await screen.findByText(/280 символов и 1024 байта/i)).toBeInTheDocument();
  });

  it("renders connected TitleBar badge, #XXXX mentions, Wave reply toast, and ReadOnly INI confirmation dialog", async () => {
    const user = userEvent.setup();
    mockReadIni.mockResolvedValue({
      ...baseIniResponse,
      fallout_ini_readonly: true,
      is_readonly: true,
    });
    mockNetSyncState.mockResolvedValue({
      ...offlineNetSnapshot,
      state_rev: 5,
      status: { kind: "connected" },
      server_url: "wss://chat.mojavewithlove.org",
      peer_id: "18446744073709551615",
      peer_tag: "ABCD",
      online_total: 42,
      in_game_total: 17,
      motd: "Добро пожаловать в Мохаве!",
      unread_counts: [0, 3, 1],
      messages: [
        [
          {
            channel_id: 0,
            seq: 10,
            ts_ms: 1700000000000,
            author_id: "9007199254740999",
            author_tag: "BEEF",
            edition: 1,
            callsign: "Бун",
            body: "Привет @Курьер#ABCD, готов к вылазке?",
            gap_before: false,
          },
          {
            channel_id: 0,
            seq: 11,
            ts_ms: 1700000001000,
            author_id: "9007199254740999",
            author_tag: "BEEF",
            edition: 1,
            callsign: "Бун",
            body: "А ты, @Курьер#FFFF, держи фланги!",
            gap_before: false,
          },
        ],
        [],
        [],
      ],
      pending_invites: [
        {
          signal_id: "18446744073709551001",
          from_peer_id: "9007199254740999",
          from_tag: "BEEF",
          from_callsign: "Бун",
          from_edition: 1,
          kind: 2,
          payload_utf8: "",
          ts_ms: 1700000000000,
        },
      ],
    });

    render(<App />);

    // TitleBar online badge + unread pill (3 + 1 = 4)
    expect(await screen.findByText(/● 42 в сети · 17 в Мохаве/i)).toBeInTheDocument();

    // Open GlobalChatDock -> verify MOTD, @mention highlight, #BEEF click, and Wave reply
    await user.click(screen.getByRole("button", { name: /Глобальный чат/i }));
    expect(await screen.findByText("Добро пожаловать в Мохаве!")).toBeInTheDocument();
    const mentionBody = screen.getByText(/Привет @Курьер#ABCD/i);
    expect(mentionBody.closest("article")).toHaveClass("mention");
    const wrongTagBody = screen.getByText(/А ты, @Курьер#FFFF/i);
    expect(wrongTagBody.closest("article")).not.toHaveClass("mention");

    await user.click(screen.getByRole("button", { name: /Махнуть в ответ/i }));
    expect(mockNetSendSignal).toHaveBeenCalledWith("9007199254740999", 2, undefined);
    expect(mockNetDismissInvite).toHaveBeenCalledWith("18446744073709551001");

    // ReadOnly INI requires explicit confirmation before saveGameIni is called
    await user.click(screen.getByRole("button", { name: /^Настройки игры$/i }));
    expect(await screen.findByText(/Только чтение \(Read-Only\)/i)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Сохранить \(с автобэкапом\)/i }));
    expect(mockSaveIni).not.toHaveBeenCalled();
    expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: /Да, сохранить и вернуть Read-Only/i }),
    );
    expect(mockSaveIni).toHaveBeenCalledTimes(1);
  });

  it("filters, searches, clears logs, and displays average Ping RTT in DiagnosticsView", async () => {
    const user = userEvent.setup();
    render(<App />);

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
      capturedListeners?.onStatus({ state: "connected", pid: 7744, message: null });
      capturedListeners?.onLog({ level: "info", module: "MoLo.Core", message: "Bridge ready" });
      capturedListeners?.onLog({ level: "error", module: "PatternScan", message: "Pattern miss" });
    });

    await user.click(screen.getByRole("button", { name: /^Диагностика и логи$/i }));

    const pingBtn = await screen.findByRole("button", { name: /Ping движок/i });
    // Simulate real Tauri runtime where BOTH bridge:pong event AND invoke result arrive with same nonce
    act(() => {
      capturedListeners?.onPong({ nonce: "p1", rtt_ms: 2, core_uptime_ms: 1000 });
    });
    await user.click(pingBtn);
    await user.click(pingBtn);

    // Nonce "p1" must be deduplicated -> exactly 2 samples (2ms & 6ms), average = 4ms
    expect(await screen.findByText(/Замеров: 2/i)).toBeInTheDocument();
    expect(await screen.findByText(/4 мс/i)).toBeInTheDocument();

    // Search filter hides non-matching log
    const search = screen.getByPlaceholderText(/Поиск по модулю или тексту/i);
    await user.type(search, "Pattern");
    expect(screen.getByText(/Pattern miss/i)).toBeInTheDocument();
    expect(screen.queryByText(/Bridge ready/i)).not.toBeInTheDocument();

    // Clear logs removes entries
    await user.click(screen.getByRole("button", { name: /^Очистить$/i }));
    expect(screen.queryByText(/Pattern miss/i)).not.toBeInTheDocument();
  });

  it("shows yellow dev_mode badge and 1-click SHA-256 re-trust for rebuilt SDK plugins", async () => {
    const user = userEvent.setup();
    const devProfile: MoLoProfile = { ...defaultProfile, dev_mode: true };
    mockListProfiles.mockResolvedValue({
      active_profile_id: devProfile.id,
      profiles: [devProfile],
    });
    const rebuiltPlugin: DiscoveredSdkPlugin = {
      id: "hello_molo_plugin",
      version: "0.4.0",
      tier: "native-x86",
      priority: 100,
      plugin_dir: "C:\\Local\\plugins\\hello_molo_plugin",
      entry_dll_path: "C:\\Local\\plugins\\hello_molo_plugin\\hello_molo_plugin.dll",
      current_sha256: "b".repeat(64),
      trusted_sha256: "a".repeat(64),
      trust_status: "needs_retrust",
      capabilities: ["log", "ipc"],
      vfs_layers_count: 0,
      tick_budget_us: 250,
      ipc_rate_limit_per_sec: 20,
    };
    mockListSdkPlugins.mockResolvedValue([rebuiltPlugin]);
    mockTrustSdkPlugin.mockResolvedValue([{ ...rebuiltPlugin, trust_status: "trusted" }]);

    render(<App />);
    await user.click(screen.getByRole("button", { name: /^Плагины и данные$/i }));
    expect(await screen.findByText(/Режим разработчика \(dev_mode\)/i)).toBeInTheDocument();
    const retrustBtn = await screen.findByRole("button", { name: /Переподтвердить SHA-256/i });
    await user.click(retrustBtn);
    expect(mockTrustSdkPlugin).toHaveBeenCalledWith(
      "hello_molo_plugin",
      "b".repeat(64),
      devProfile.id,
    );
  });

  it("renders SaveAtlasView branch tree, tags a faction branch, and restores to a new slot", async () => {
    const user = userEvent.setup();
    const atlasSnap: SaveAtlasSnapshot = {
      saves_dir: "D:\\Документы\\My Games\\FalloutNV\\Saves",
      backup_count: 1,
      total_backup_bytes: 4096,
      nodes: [
        {
          id: "abc123",
          filename: "Save_01.fos",
          player_name: "Гиф",
          player_title: "Изгнанник",
          player_level: 12,
          location: "Дамба Гувера",
          playtime: "012.00.00",
          save_number: 42,
          modified_unix_ms: 1700000000000,
          has_nvse_cosave: true,
          parent_id: null,
          edge_kind: "header_monotonic",
          branch_tag: null,
          thumb_path: null,
          backup_size_bytes: 4096,
        },
      ],
    };
    mockGetSaveAtlas.mockResolvedValue(atlasSnap);
    mockTagSaveBranch.mockResolvedValue({
      ...atlasSnap,
      nodes: [{ ...atlasSnap.nodes[0]!, branch_tag: "НКР" }],
    });

    render(<App />);
    await user.click(screen.getByRole("button", { name: /^Атлас сохранений$/i }));
    expect(await screen.findByText(/Дамба Гувера/i)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /^НКР$/i }));
    expect(mockTagSaveBranch).toHaveBeenCalledWith("abc123", "НКР");

    const slotInput = screen.getByPlaceholderText(/Имя нового слота/i);
    await user.type(slotInput, "Branch_NCR");
    await user.click(screen.getByRole("button", { name: /Откатить в новый слот/i }));
    expect(mockRestoreSaveBranch).toHaveBeenCalledWith("abc123", "Branch_NCR");
  });
});
