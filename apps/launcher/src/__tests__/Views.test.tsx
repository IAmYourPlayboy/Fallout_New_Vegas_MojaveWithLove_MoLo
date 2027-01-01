import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import App from "../App";
import type {
  BridgeListeners,
  CreateProfileRequest,
  GameIniSettings,
  GameInstallation,
  IniReadResponse,
  MoLoProfile,
  PluginEntry,
  ProfilesState,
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
const mockGetSocial = vi.fn<() => Promise<SocialProfileConfig>>();
const mockSaveSocial = vi.fn<(p: SocialProfileConfig) => Promise<SocialProfileConfig>>();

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
  createProfile: (req: CreateProfileRequest) => mockCreateProfile(req),
  updateProfile: (req: UpdateProfileRequest) => mockUpdateProfile(req),
  deleteProfile: (id: string) => mockDeleteProfile(id),
  setActiveProfile: (id: string) => mockSetActiveProfile(id),
  readGameIni: () => mockReadIni(),
  saveGameIni: (s: GameIniSettings) => mockSaveIni(s),
  listIniBackups: vi.fn().mockResolvedValue([]),
  restoreIniBackup: (id: string) => mockRestoreIni(id),
  listInstallationPlugins: (id: string) => mockListPlugins(id),
  getSocialProfile: () => mockGetSocial(),
  saveSocialProfile: (p: SocialProfileConfig) => mockSaveSocial(p),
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
    mockGetSocial.mockResolvedValue({
      callsign: "Курьер",
      share_game_activity: true,
    });
    mockSaveSocial.mockImplementation(async (p) => p);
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

  it("saves callsign in Companions, shows honest offline badge without fake bots, and enforces seq & 280-char limit in GlobalChatDock", async () => {
    const user = userEvent.setup();
    render(<App />);

    await user.click(screen.getByRole("button", { name: /^Сообщники$/i }));
    expect(await screen.findByText(/Офлайн · локальный режим v0.2/i)).toBeInTheDocument();
    expect(screen.getAllByText(/В лаунчере/i).length).toBeGreaterThanOrEqual(1);

    const callsignInput = screen.getByLabelText(/Позывной/i);
    await user.clear(callsignInput);
    // 25 Unicode scalar values must disable save button even with astral emoji
    fireEvent.change(callsignInput, { target: { value: "🔥".repeat(25) } });
    expect(screen.getByText("25/24")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Сохранить позывной/i })).toBeDisabled();

    await user.clear(callsignInput);
    await user.type(callsignInput, "Рейнджер-6");
    await user.click(screen.getByRole("button", { name: /Сохранить позывной/i }));

    expect(mockSaveSocial).toHaveBeenCalledWith(
      expect.objectContaining({
        callsign: "Рейнджер-6",
        share_game_activity: true,
      }),
    );

    // Open Global Chat Dock from TitleBar
    await user.click(screen.getByRole("button", { name: /Глобальный чат/i }));
    const chatInput = await screen.findByPlaceholderText(/Сообщение в #мохаве-общий/i);

    await user.type(chatInput, "Привет, Мохаве!");
    await user.click(screen.getByRole("button", { name: /^Отправить$/i }));

    expect(await screen.findByText("Привет, Мохаве!")).toBeInTheDocument();
    expect(screen.getByText(/seq #1/i)).toBeInTheDocument();
    expect(screen.getAllByText("Рейнджер-6").length).toBeGreaterThanOrEqual(1);

    // 281 chars must be rejected
    const tooLong = "а".repeat(281);
    fireEvent.change(chatInput, { target: { value: tooLong } });
    await user.click(screen.getByRole("button", { name: /^Отправить$/i }));
    expect(await screen.findByText(/не может превышать 280 символов/i)).toBeInTheDocument();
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
});
