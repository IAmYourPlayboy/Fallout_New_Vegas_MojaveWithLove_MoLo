#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <atomic>
#include <chrono>
#include <cstdint>
#include <functional>
#include <mutex>
#include <string>
#include <unordered_set>
#include <vector>

#include "molo/hook_slab.hpp"
#include "molo/module.hpp"
#include "molo/molo_plugin_v1.h"

namespace molo::sdk {

struct CAbiPluginConfig {
    std::string id;
    std::wstring dll_path;
    std::string expected_sha256;
    int32_t priority = 100;
    std::vector<std::string> capabilities;
    uint32_t tick_budget_us = 250;
    uint32_t ipc_rate_limit_per_sec = 20;
    std::string profile_id_utf8 = "default";
    std::string plugin_install_dir_utf8;
    std::string plugin_data_dir_utf8;
    std::string game_dir_utf8;
    std::string docs_dir_utf8;
};

/// Adapts a `tier = "native-x86"` C-ABI DLL plugin (`molo_plugin_v1.h`) into `ModuleHost`.
/// Enforces anti-TOCTOU SHA-256 pinning (holding FILE_SHARE_READ across hash + LoadLibraryExW),
/// per-plugin capability masking (`nullptr` for ungranted APIs), `ipc_rate_limit_per_sec <= 60`,
/// `query_bridge == NULL` in v0.4, and SEH quarantine with zero `FreeLibrary` on crash.
class CAbiPluginAdapter final : public IMoLoModule {
public:
    using XnvseQueryFn = std::function<const void*(uint32_t iface_id)>;

    CAbiPluginAdapter(
        CAbiPluginConfig cfg,
        HookSlab& hook_slab,
        XnvseQueryFn xnvse_query_fn = {});
    ~CAbiPluginAdapter() override;

    ModuleInfo GetInfo() const override;
    bool OnAttach(CoreContext& ctx) override;
    void OnDetach() override;

    [[nodiscard]] const MoLoHostApiV1& HostApiForTest() const noexcept { return host_api_; }
    [[nodiscard]] bool IsQuarantined() const noexcept {
        return hook_owner_.quarantined.load(std::memory_order_acquire);
    }
    [[nodiscard]] const std::string& LastError() const noexcept { return last_error_; }

    /// Computes lowercase hex SHA-256 directly from an open Win32 file handle (anti-TOCTOU helper).
    static bool ComputeHandleSha256Hex(HANDLE file_handle, std::string& out_hex);

private:
    bool HasCapability(std::string_view cap) const noexcept;
    void BuildHostApi();
    void EmitCoreFault(std::string_view status, uint32_t seh_code, std::string_view detail);
    bool ConsumeIpcRateToken();

    // C-ABI static trampolines receiving `void* host_ctx` == `CAbiPluginAdapter*`
    static void __cdecl ApiLog(void* ctx, MoLoStrView level, MoLoStrView msg);
    static int32_t __cdecl ApiPatternFindInText(
        void* ctx,
        MoLoStrView ida_pattern,
        uint32_t* out_va32);
    static int32_t __cdecl ApiIpcSendMsg(
        void* ctx,
        MoLoStrView sub_type,
        MoLoStrView json_payload);
    static int32_t __cdecl ApiIpcRegisterHandler(
        void* ctx,
        MoLoStrView sub_type,
        MoLoIpcMsgFn fn,
        void* user_data,
        uint64_t* out_handle);
    static int32_t __cdecl ApiIpcUnregisterHandler(void* ctx, uint64_t handle);
    static int32_t __cdecl ApiRegisterTick(
        void* ctx,
        MoLoTickFn fn,
        void* user_data,
        uint64_t* out_handle);
    static int32_t __cdecl ApiUnregisterTick(void* ctx, uint64_t handle);
    static int32_t __cdecl ApiRegisterCapabilityListener(
        void* ctx,
        MoLoCapabilityFn fn,
        void* user_data,
        uint64_t* out_handle);
    static int32_t __cdecl ApiScheduleMainThread(
        void* ctx,
        MoLoMainThreadTaskFn fn,
        void* user_data);
    static int32_t __cdecl ApiHookCreateMid(
        void* ctx,
        uint32_t target_va32,
        MoLoMidHookFn callback,
        void* user_data,
        uint64_t* out_handle);
    static int32_t __cdecl ApiHookCreateInlineUnsafe(
        void* ctx,
        uint32_t target_va32,
        void* detour,
        void** out_original,
        uint64_t* out_handle);
    static int32_t __cdecl ApiHookEnable(void* ctx, uint64_t handle, MoLoBool enable);
    static int32_t __cdecl ApiHookDestroy(void* ctx, uint64_t handle);
    static const void* __cdecl ApiQueryBridge(
        void* ctx,
        MoLoStrView bridge_id,
        uint32_t min_abi_ver,
        uint32_t* out_abi_ver);
    static const void* __cdecl ApiXnvseQueryInterface(void* ctx, uint32_t iface_id);

    CAbiPluginConfig cfg_;
    HookSlab& hook_slab_;
    XnvseQueryFn xnvse_query_fn_;
    std::unordered_set<std::string> caps_;

    CoreContext* ctx_ = nullptr;
    HMODULE dll_module_ = nullptr;
    MoLoPluginQueryFn fn_query_ = nullptr;
    MoLoPluginInitFn fn_init_ = nullptr;
    MoLoPluginShutdownFn fn_shutdown_ = nullptr;

    MoLoHostApiV1 host_api_{};
    HookOwnerState hook_owner_{};
    std::string plugin_version_ = "0.0.0";
    std::string last_error_;
    bool attached_ = false;
    bool faulted_ = false;

    std::mutex rate_mu_;
    std::chrono::steady_clock::time_point rate_window_start_{};
    uint32_t rate_window_count_ = 0;

    std::mutex handles_mu_;
    std::vector<uint64_t> owned_hook_handles_;
    std::vector<uint64_t> owned_ipc_handles_;
    std::vector<uint64_t> owned_tick_handles_;
};

}  // namespace molo::sdk
