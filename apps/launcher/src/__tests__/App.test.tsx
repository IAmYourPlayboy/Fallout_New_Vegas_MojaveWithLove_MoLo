import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";

import App from "../App";
import type { BridgeListeners, GameInstallation } from "../api/tauri";

const mockDiscover = vi.fn<() => Promise<GameInstallation[]>>();
const mockGetBridge = vi.fn();
const mockLaunch = vi.fn();
const mockPing = vi.fn();
const mockOpenLogs = vi.fn();
const mockPickDir = vi.fn();
const mockAddCustom = vi.fn();

let capturedListeners: BridgeListeners | null = null;

vi.mock("../api/tauri", () => ({
  discoverInstallations: () => mockDiscover(),
  getBridgeState: () => mockGetBridge(),
  launchGame: (id: string) => mockLaunch(id),
  pingEngine: () => mockPing(),
  openLogsDir: () => mockOpenLogs(),
  pickGameDirectory: () => mockPickDir(),
  addCustomInstallation: (p: string) => mockAddCustom(p),
  removeCustomInstallation: vi.fn(),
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

  it("renders Steam PCR diagnostics including zero DLCs, PCR lang esp, LAA status, and SHA-256", async () => {
    render(<App />);

    const pcrBadges = await screen.findAllByText(/Steam PCR · 22490/i);
    expect(pcrBadges.length).toBeGreaterThanOrEqual(2);
    expect(screen.getByText("FalloutNV.esm")).toBeInTheDocument();
    expect(screen.getByText("FalloutNV_lang.esp")).toBeInTheDocument();
    expect(screen.getByText(/0 DLC/i)).toBeInTheDocument();
    expect(screen.getByText(/40d5a7c9/i)).toBeInTheDocument();
    expect(screen.getByText(/Флаг 4GB LAA не активен/i)).toBeInTheDocument();
  });

  it("launches game, receives CoreHello + Heartbeat, pings engine, and renders live logs", async () => {
    const user = userEvent.setup();
    render(<App />);

    const launchBtn = await screen.findByRole("button", {
      name: /Запустить Fallout: New Vegas/i,
    });
    await user.click(launchBtn);

    expect(mockLaunch).toHaveBeenCalledWith("pcr-001");

    await waitFor(() => expect(capturedListeners).not.toBeNull());

    act(() => {
      capturedListeners?.onHello({
        pid: 7744,
        core_version: "0.1.0",
        edition: "SteamPCR",
        exe_sha256: pcrInstallation.exe_sha256,
        is_laa_4gb: false,
        xnvse_active: false,
        modules: [{ id: "CoreHeartbeat", version: "0.1.0", status: "active" }],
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

    expect(await screen.findByText(/Подключено · PID 7744/i)).toBeInTheDocument();
    expect(screen.getByText(/Initialized inside PID 7744/i)).toBeInTheDocument();

    const pingBtn = screen.getByRole("button", { name: /Ping движок/i });
    expect(pingBtn).toBeEnabled();
    await user.click(pingBtn);

    expect(mockPing).toHaveBeenCalledTimes(1);
    expect(await screen.findByText(/2 мс/i)).toBeInTheDocument();

    // Disconnecting must clear stale PID, and relaunching must reset old logs/heartbeat
    act(() => {
      capturedListeners?.onStatus({
        state: "disconnected",
        pid: null,
        message: "Игра завершена",
      });
    });

    expect(screen.queryByText(/Подключено · PID 7744/i)).not.toBeInTheDocument();

    const relaunchBtn = screen.getByRole("button", {
      name: /Запустить Fallout: New Vegas/i,
    });
    await user.click(relaunchBtn);
    expect(screen.queryByText(/Initialized inside PID 7744/i)).not.toBeInTheDocument();
  });
});
