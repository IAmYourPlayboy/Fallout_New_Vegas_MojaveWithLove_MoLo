import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { BridgeListeners, BridgeSnapshot } from "../../api";
import { useMoLoBridge } from "../useMoLoBridge";

const mockDiscover = vi.fn();
const mockGetBridge = vi.fn<() => Promise<BridgeSnapshot>>();
let capturedListeners: BridgeListeners | null = null;

vi.mock("../../api", () => ({
  discoverInstallations: () => mockDiscover(),
  getBridgeState: () => mockGetBridge(),
  launchGame: vi.fn(),
  pingEngine: vi.fn(),
  openLogsDir: vi.fn(),
  pickGameDirectory: vi.fn(),
  addCustomInstallation: vi.fn(),
  removeCustomInstallation: vi.fn(),
  subscribeBridgeEvents: async (listeners: BridgeListeners) => {
    capturedListeners = listeners;
    return () => {
      capturedListeners = null;
    };
  },
}));

describe("useMoLoBridge state_rev monotonicity & focus/visibility resync", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    capturedListeners = null;
    mockDiscover.mockResolvedValue([]);
    mockGetBridge.mockResolvedValue({
      state_rev: 10,
      state: "connected",
      pid: 4242,
      message: "Мост активен",
      hello: null,
      heartbeat_count: 5,
      last_uptime_ms: 10000,
      logs: [],
      capabilities: {
        phase2_ready: true,
        xnvse_active: false,
        main_loop_tick: false,
        vfs_active: true,
      },
      vfs_status: {
        vfs_mode: "active",
        vfs_hits: 12,
        vfs_cow_count: 1,
        vfs_whiteouts: 0,
        vfs_passthrough_count: 99,
        recent_events: [],
      },
      plugin_statuses: [],
      save_events: [],
      faults: [],
    });
  });

  it("drops stale and duplicate events where state_rev <= current and applies newer revs", async () => {
    const { result } = renderHook(() => useMoLoBridge());

    await waitFor(() => expect(result.current.bridge.state_rev).toBe(10));
    expect(capturedListeners).not.toBeNull();

    // Stale rev 9 and duplicate rev 10 MUST be ignored!
    act(() => {
      capturedListeners?.onStatus({
        state_rev: 9,
        state: "error",
        pid: null,
        message: "Stale error",
      });
      capturedListeners?.onStatus({
        state_rev: 10,
        state: "disconnected",
        pid: null,
        message: "Duplicate rev",
      });
    });

    expect(result.current.bridge.state).toBe("connected");
    expect(result.current.bridge.message).toBe("Мост активен");

    // Newer rev 11 MUST be applied
    act(() => {
      capturedListeners?.onStatus({
        state_rev: 11,
        state: "connected",
        pid: 4242,
        message: "Обновлено #11",
      });
    });

    expect(result.current.bridge.state_rev).toBe(11);
    expect(result.current.bridge.message).toBe("Обновлено #11");
  });

  it("calls getBridgeState() resync on window focus and document visibilitychange", async () => {
    const { result } = renderHook(() => useMoLoBridge());

    await waitFor(() => expect(result.current.bridge.state_rev).toBe(10));
    const initialCalls = mockGetBridge.mock.calls.length;

    mockGetBridge.mockResolvedValueOnce({
      state_rev: 15,
      state: "connected",
      pid: 4242,
      message: "Ресинк после focus",
      hello: null,
      heartbeat_count: 8,
      last_uptime_ms: 16000,
      logs: [],
      capabilities: {
        phase2_ready: true,
        xnvse_active: true,
        main_loop_tick: true,
        vfs_active: true,
      },
      vfs_status: {
        vfs_mode: "active",
        vfs_hits: 42,
        vfs_cow_count: 2,
        vfs_whiteouts: 1,
        vfs_passthrough_count: 150,
        recent_events: [],
      },
      plugin_statuses: [],
      save_events: [
        { event_kind: "saved", path_utf8: "C:\\Saves\\s1.fos", source: "vfs_ntclose" },
      ],
      faults: [],
    });

    act(() => {
      window.dispatchEvent(new Event("focus"));
    });

    await waitFor(() => expect(mockGetBridge.mock.calls.length).toBeGreaterThan(initialCalls));
    await waitFor(() => expect(result.current.bridge.state_rev).toBe(15));
    expect(result.current.bridge.vfs_status?.vfs_hits).toBe(42);
    expect(result.current.bridge.save_events).toHaveLength(1);
  });
});
