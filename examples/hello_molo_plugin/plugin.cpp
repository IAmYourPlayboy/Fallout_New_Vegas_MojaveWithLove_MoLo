// Reference MoLo v0.4 native-x86 C++20 plugin built on frozen C11 ABI (molo_plugin_v1.h)
// and header-only C++20 helpers (molo_sdk.hpp).
// Demonstrates:
//   - Writable per-profile `plugin_data_dir_utf8` (0 writes to <GameDir>!)
//   - Edition-agnostic `pattern_find_in_text` (0 hardcoded addresses!)
//   - Bidirectional `plugin.msg` IPC (`ping` -> `pong`)
//   - `register_capability_listener` & frozen M2-M5 `query_bridge` probe
//   - Safe `hook_create_mid` + controlled `trigger_test_fault` SEH quarantine check

#include <atomic>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>

#include "molo/molo_plugin_v1.h"
#include "molo/molo_sdk.hpp"

namespace {

volatile int g_probe_sink = 0;

// Local non-inlined target large enough for a 5-byte x86 SafetyHook MidHook patch.
__declspec(noinline) int __cdecl HelloMidHookTarget(int a, int b) {
    volatile int x = a + 3;
    volatile int y = b + 5;
    g_probe_sink = x + y;
    return a + b;
}

std::atomic<bool> g_arm_fault{false};

}  // namespace

class HelloMoLoPlugin {
public:
    static bool Query(const MoLoHostInfoV1&, MoLoPluginInfoV1& out) {
        out.id = molo::sdk::ToStrView("hello_molo_plugin");
        out.version = molo::sdk::ToStrView("0.4.0");
        return true;
    }

    int32_t Init(const MoLoHostApiV1& api, const MoLoHostInfoV1& host) {
        api_ = &api;
        molo::sdk::SafeLog(api_, "info", "hello_molo_plugin initializing");

        // 1. Write state strictly inside per-profile writable `plugin_data_dir_utf8` (NEVER <GameDir>!)
        const std::string_view data_dir = molo::sdk::FromStrView(host.plugin_data_dir_utf8);
        if (!data_dir.empty()) {
            std::error_code ec;
            const std::filesystem::path dir_path(std::u8string_view(
                reinterpret_cast<const char8_t*>(data_dir.data()), data_dir.size()));
            std::filesystem::create_directories(dir_path, ec);
            std::ofstream out(dir_path / "hello-state.json", std::ios::binary | std::ios::trunc);
            if (out) {
                out << "{\"plugin\":\"hello_molo_plugin\",\"edition\":" << host.edition
                    << ",\"pid\":" << host.pid << "}\n";
            }
        }

        // 2. Edition-agnostic pattern scan probe (no hardcoded VA!)
        if (api_->pattern_find_in_text != nullptr) {
            uint32_t found_va = 0;
            const int32_t scan_rc = api_->pattern_find_in_text(
                api_->host_ctx, molo::sdk::ToStrView("55 8B EC"), &found_va);
            molo::sdk::SafeLog(
                api_, "debug",
                scan_rc == MOLO_ERR_OK ? "pattern_find_in_text located prologue in .text"
                                       : "pattern_find_in_text returned no match");
        }

        // 3. Probe frozen M2-M5 query_bridge slot (always NULL in v0.4)
        if (api_->query_bridge != nullptr) {
            uint32_t abi_ver = 0;
            (void)api_->query_bridge(
                api_->host_ctx, molo::sdk::ToStrView("molo.render"), 1, &abi_ver);
        }

        // 4. Register capability listener for xNVSE / main_loop_tick transitions
        if (api_->register_capability_listener != nullptr) {
            uint64_t cap_h = 0;
            (void)api_->register_capability_listener(
                api_->host_ctx, &HelloMoLoPlugin::OnCapabilityChanged, this, &cap_h);
        }

        // 5. Install safe MidHook on our local test target (used by trigger_test_fault)
        if (api_->hook_create_mid != nullptr) {
            uint64_t hook_h = 0;
            const int32_t hrc = api_->hook_create_mid(
                api_->host_ctx,
                static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&HelloMidHookTarget)),
                &HelloMoLoPlugin::OnMidHook, this, &hook_h);
            if (hrc == MOLO_ERR_OK) {
                mid_hook_ = molo::sdk::MidHookGuard(api_, hook_h);
            }
        }

        // 6. Register bidirectional `plugin.msg` handlers (`ping` and `trigger_test_fault`)
        if (api_->ipc_register_handler != nullptr) {
            uint64_t ping_h = 0;
            if (api_->ipc_register_handler(
                    api_->host_ctx, molo::sdk::ToStrView("ping"), &HelloMoLoPlugin::OnPing, this,
                    &ping_h) == MOLO_ERR_OK) {
                ping_sub_ = molo::sdk::IpcSubGuard(api_, ping_h);
            }
            uint64_t fault_h = 0;
            if (api_->ipc_register_handler(
                    api_->host_ctx, molo::sdk::ToStrView("trigger_test_fault"),
                    &HelloMoLoPlugin::OnTriggerFault, this, &fault_h) == MOLO_ERR_OK) {
                fault_sub_ = molo::sdk::IpcSubGuard(api_, fault_h);
            }
        }

        if (api_->ipc_send_msg != nullptr) {
            (void)api_->ipc_send_msg(
                api_->host_ctx, molo::sdk::ToStrView("hello_ready"),
                molo::sdk::ToStrView("{\"ready\":true,\"version\":\"0.4.0\"}"));
        }

        return MOLO_ERR_OK;
    }

    void Shutdown() {
        g_arm_fault.store(false, std::memory_order_release);
        fault_sub_.Reset();
        ping_sub_.Reset();
        mid_hook_.Reset();
        molo::sdk::SafeLog(api_, "info", "hello_molo_plugin shut down cleanly");
    }

private:
    static void __cdecl OnCapabilityChanged(
        MoLoBool xnvse_active,
        MoLoBool main_loop_tick,
        void* ud) {
        auto* self = static_cast<HelloMoLoPlugin*>(ud);
        if (self != nullptr && self->api_ != nullptr) {
            std::string msg = "capabilities updated: xnvse=" +
                              std::string(xnvse_active ? "1" : "0") +
                              " main_loop=" + std::string(main_loop_tick ? "1" : "0");
            molo::sdk::SafeLog(self->api_, "info", msg);
        }
    }

    static void __cdecl OnMidHook(MoLoCpuContextX86*, void*) {
        if (g_arm_fault.load(std::memory_order_acquire)) {
            // Intentional controlled Access Violation (0xC0000005) to test SEH quarantine + dump-watcher
            volatile int* bad = nullptr;
            *bad = 0xDEADBEEF;
        }
    }

    static void __cdecl OnPing(MoLoStrView, MoLoStrView, void* ud) {
        auto* self = static_cast<HelloMoLoPlugin*>(ud);
        if (self != nullptr && self->api_ != nullptr && self->api_->ipc_send_msg != nullptr) {
            (void)self->api_->ipc_send_msg(
                self->api_->host_ctx, molo::sdk::ToStrView("pong"),
                molo::sdk::ToStrView("{\"reply\":\"hello_from_mojave\"}"));
        }
    }

    static void __cdecl OnTriggerFault(MoLoStrView, MoLoStrView, void*) {
        g_arm_fault.store(true, std::memory_order_release);
        (void)HelloMidHookTarget(10, 20);
        g_arm_fault.store(false, std::memory_order_release);
    }

    const MoLoHostApiV1* api_ = nullptr;
    molo::sdk::MidHookGuard mid_hook_;
    molo::sdk::IpcSubGuard ping_sub_;
    molo::sdk::IpcSubGuard fault_sub_;
};

MOLO_DEFINE_PLUGIN(HelloMoLoPlugin)
