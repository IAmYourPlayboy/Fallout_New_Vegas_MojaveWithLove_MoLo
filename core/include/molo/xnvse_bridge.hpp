#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <atomic>
#include <cstdint>
#include <deque>
#include <functional>
#include <mutex>
#include <string>
#include <vector>

#include "molo/hook_slab.hpp"
#include "molo/molo_plugin_v1.h"

namespace molo::xnvse {

inline constexpr uint32_t kNvseInterface_Messaging = 3U;

enum NvseMessageType : uint32_t {
    kMessage_PostLoad = 0U,
    kMessage_PostPostLoad = 1U,
    kMessage_ExitGame = 2U,
    kMessage_ExitToMainMenu = 3U,
    kMessage_LoadGame = 4U,
    kMessage_SaveGame = 6U,
    kMessage_PostLoadGame = 8U,
    kMessage_DeferredInit = 12U,
    kMessage_MainGameLoop = 13U,
};

struct NvsePluginInfo {
    uint32_t infoVersion;
    const char* name;
    uint32_t version;
};

struct NvseMessage {
    const char* sender;
    uint32_t type;
    uint32_t dataLen;
    void* data;
};

using NvseEventCallback = void(__cdecl*)(NvseMessage* msg);

struct NvseMessagingInterface {
    uint32_t version;
    bool(__cdecl* RegisterListener)(
        uint32_t listener,
        const char* sender,
        NvseEventCallback handler);
    bool(__cdecl* Dispatch)(
        uint32_t sender,
        uint32_t msgType,
        void* data,
        uint32_t dataLen,
        const char* receiver);
};

struct NvseInterface {
    uint32_t nvseVersion;
    uint32_t runtimeVersion;
    uint32_t editorVersion;
    uint32_t isEditor;
    void*(__cdecl* QueryInterface)(uint32_t id);
    uint32_t(__cdecl* GetPluginHandle)(void);
    uint32_t(__cdecl* GetReleaseIndex)(void);
};

using XnvseQueryInterfaceFn = void*(__cdecl*)(uint32_t iface_id);

struct MainThreadTask {
    sdk::HookOwnerState* owner = nullptr;
    MoLoMainThreadTaskFn fn = nullptr;
    void* user_data = nullptr;
};

struct CapabilityListenerEntry {
    uint64_t handle = 0;
    sdk::HookOwnerState* owner = nullptr;
    MoLoCapabilityFn fn = nullptr;
    void* user_data = nullptr;
};

struct XnvseRuntimeCallbacks {
    std::function<void(std::string_view reason, bool xnvse_active, bool main_loop_tick)>
        on_capabilities_changed;
    std::function<void(std::string_view event_kind, std::string_view path_utf8)> on_save_event;
    std::function<void()> on_exit_game;
    std::function<void()> on_drain_game_tick_ipc;
    std::function<void(const std::string& plugin_id, std::string_view status, std::string_view detail)>
        on_budget_event;
};

/// Host-side bridge coordinating xNVSE shim messages, Phase 2 readiness, main-loop ticks,
/// capability listeners, and scheduled main-thread plugin tasks.
class XnvseBridgeState final {
public:
    static XnvseBridgeState& Global();

    void ResetForTest();
    void BindCallbacks(XnvseRuntimeCallbacks cbs);
    void SetPhase2Ready(bool ready) noexcept;
    void SetXnvseInstalled(bool installed) noexcept;

    void OnShimRegistered(
        uint32_t nvse_version,
        uint32_t plugin_handle,
        XnvseQueryInterfaceFn query_fn);
    void OnShimMessage(uint32_t msg_type, const void* data, uint32_t data_len);

    [[nodiscard]] bool IsPhase2Ready() const noexcept {
        return phase2_ready_.load(std::memory_order_acquire);
    }
    [[nodiscard]] bool IsXnvseInstalled() const noexcept {
        return xnvse_installed_.load(std::memory_order_acquire);
    }
    [[nodiscard]] bool IsXnvseActive() const noexcept {
        return xnvse_active_.load(std::memory_order_acquire);
    }
    [[nodiscard]] bool IsMainLoopTickActive() const noexcept {
        return main_loop_tick_.load(std::memory_order_acquire);
    }
    [[nodiscard]] uint32_t NvseVersion() const noexcept {
        return nvse_version_.load(std::memory_order_acquire);
    }
    [[nodiscard]] uint32_t PluginHandle() const noexcept {
        return plugin_handle_.load(std::memory_order_acquire);
    }
    [[nodiscard]] const void* QueryXnvseInterface(uint32_t iface_id) const noexcept;

    int32_t RegisterCapabilityListener(
        sdk::HookOwnerState* owner,
        MoLoCapabilityFn fn,
        void* user_data,
        uint64_t* out_handle);
    int32_t ScheduleMainThreadTask(
        sdk::HookOwnerState* owner,
        MoLoMainThreadTaskFn fn,
        void* user_data);

    sdk::TickRegistry& Ticks() noexcept { return tick_registry_; }
    sdk::TickBudgetWatchdog& Watchdog() noexcept { return watchdog_; }

private:
    XnvseBridgeState() = default;
    void NotifyCapabilityListeners(bool xnvse_active, bool main_loop_tick);
    void DrainMainThreadTasks();

    std::atomic<bool> phase2_ready_{false};
    std::atomic<bool> xnvse_installed_{false};
    std::atomic<bool> xnvse_active_{false};
    std::atomic<bool> main_loop_tick_{false};
    std::atomic<uint32_t> nvse_version_{0};
    std::atomic<uint32_t> plugin_handle_{0};
    std::atomic<XnvseQueryInterfaceFn> query_fn_{nullptr};
    std::atomic<uint64_t> last_tick_qpc_{0};

    mutable std::mutex cb_mu_;
    XnvseRuntimeCallbacks callbacks_;

    mutable std::mutex cap_mu_;
    uint64_t next_cap_handle_ = 1;
    std::vector<CapabilityListenerEntry> cap_listeners_;

    mutable std::mutex task_mu_;
    std::deque<MainThreadTask> main_tasks_;

    sdk::TickRegistry tick_registry_;
    sdk::TickBudgetWatchdog watchdog_;
};

}  // namespace molo::xnvse

extern "C" {
__declspec(dllexport) void __cdecl MoLo_RegisterXnvseInterface(
    uint32_t nvse_version,
    uint32_t plugin_handle,
    molo::xnvse::XnvseQueryInterfaceFn query_fn);
__declspec(dllexport) void __cdecl MoLo_OnXnvseMessage(
    uint32_t msg_type,
    const void* data,
    uint32_t data_len);
}
