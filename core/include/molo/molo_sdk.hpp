#pragma once

#include <cstdint>
#include <exception>
#include <memory>
#include <string_view>
#include <utility>

#include "molo/molo_plugin_v1.h"

namespace molo::sdk {

[[nodiscard]] constexpr MoLoStrView ToStrView(std::string_view sv) noexcept {
    return MoLoStrView{sv.data(), static_cast<uint32_t>(sv.size())};
}

[[nodiscard]] constexpr std::string_view FromStrView(MoLoStrView sv) noexcept {
    return sv.data != nullptr ? std::string_view(sv.data, sv.len) : std::string_view{};
}

class MidHookGuard final {
public:
    MidHookGuard() noexcept = default;
    MidHookGuard(const MoLoHostApiV1* api, uint64_t handle) noexcept
        : api_(api), handle_(handle) {}

    ~MidHookGuard() noexcept { Reset(); }

    MidHookGuard(const MidHookGuard&) = delete;
    MidHookGuard& operator=(const MidHookGuard&) = delete;

    MidHookGuard(MidHookGuard&& other) noexcept
        : api_(std::exchange(other.api_, nullptr)),
          handle_(std::exchange(other.handle_, 0)) {}

    MidHookGuard& operator=(MidHookGuard&& other) noexcept {
        if (this != &other) {
            Reset();
            api_ = std::exchange(other.api_, nullptr);
            handle_ = std::exchange(other.handle_, 0);
        }
        return *this;
    }

    void Reset() noexcept {
        if (api_ != nullptr && handle_ != 0 && api_->hook_destroy != nullptr) {
            (void)api_->hook_destroy(api_->host_ctx, handle_);
        }
        api_ = nullptr;
        handle_ = 0;
    }

    [[nodiscard]] uint64_t Handle() const noexcept { return handle_; }
    [[nodiscard]] explicit operator bool() const noexcept { return handle_ != 0; }

private:
    const MoLoHostApiV1* api_ = nullptr;
    uint64_t handle_ = 0;
};

class IpcSubGuard final {
public:
    IpcSubGuard() noexcept = default;
    IpcSubGuard(const MoLoHostApiV1* api, uint64_t handle) noexcept
        : api_(api), handle_(handle) {}

    ~IpcSubGuard() noexcept { Reset(); }

    IpcSubGuard(const IpcSubGuard&) = delete;
    IpcSubGuard& operator=(const IpcSubGuard&) = delete;

    IpcSubGuard(IpcSubGuard&& other) noexcept
        : api_(std::exchange(other.api_, nullptr)),
          handle_(std::exchange(other.handle_, 0)) {}

    IpcSubGuard& operator=(IpcSubGuard&& other) noexcept {
        if (this != &other) {
            Reset();
            api_ = std::exchange(other.api_, nullptr);
            handle_ = std::exchange(other.handle_, 0);
        }
        return *this;
    }

    void Reset() noexcept {
        if (api_ != nullptr && handle_ != 0 && api_->ipc_unregister_handler != nullptr) {
            (void)api_->ipc_unregister_handler(api_->host_ctx, handle_);
        }
        api_ = nullptr;
        handle_ = 0;
    }

    [[nodiscard]] uint64_t Handle() const noexcept { return handle_; }
    [[nodiscard]] explicit operator bool() const noexcept { return handle_ != 0; }

private:
    const MoLoHostApiV1* api_ = nullptr;
    uint64_t handle_ = 0;
};

class TickGuard final {
public:
    TickGuard() noexcept = default;
    TickGuard(const MoLoHostApiV1* api, uint64_t handle) noexcept
        : api_(api), handle_(handle) {}

    ~TickGuard() noexcept { Reset(); }

    TickGuard(const TickGuard&) = delete;
    TickGuard& operator=(const TickGuard&) = delete;

    TickGuard(TickGuard&& other) noexcept
        : api_(std::exchange(other.api_, nullptr)),
          handle_(std::exchange(other.handle_, 0)) {}

    TickGuard& operator=(TickGuard&& other) noexcept {
        if (this != &other) {
            Reset();
            api_ = std::exchange(other.api_, nullptr);
            handle_ = std::exchange(other.handle_, 0);
        }
        return *this;
    }

    void Reset() noexcept {
        if (api_ != nullptr && handle_ != 0 && api_->unregister_tick != nullptr) {
            (void)api_->unregister_tick(api_->host_ctx, handle_);
        }
        api_ = nullptr;
        handle_ = 0;
    }

    [[nodiscard]] uint64_t Handle() const noexcept { return handle_; }
    [[nodiscard]] explicit operator bool() const noexcept { return handle_ != 0; }

private:
    const MoLoHostApiV1* api_ = nullptr;
    uint64_t handle_ = 0;
};

inline void SafeLog(const MoLoHostApiV1* api, std::string_view level, std::string_view msg) noexcept {
    if (api != nullptr && api->log != nullptr) {
        api->log(api->host_ctx, ToStrView(level), ToStrView(msg));
    }
}

/// Exception-safe C-ABI adapter binding a C++20 plugin class to the 3 frozen C entrypoints.
/// Prevents C++ exceptions from crossing the DLL boundary as raw SEH 0xE06D7363.
template <typename PluginClass>
class PluginBoundary final {
public:
    static MoLoBool Query(const MoLoHostInfoV1* host, MoLoPluginInfoV1* out_info) noexcept {
        if (host == nullptr || out_info == nullptr) {
            return MOLO_FALSE;
        }
        try {
            return PluginClass::Query(*host, *out_info) ? MOLO_TRUE : MOLO_FALSE;
        } catch (...) {
            return MOLO_FALSE;
        }
    }

    static int32_t Init(const MoLoHostApiV1* api, const MoLoHostInfoV1* host) noexcept {
        if (api == nullptr || host == nullptr) {
            return MOLO_ERR_INVALID_ARG;
        }
        g_api_ = api;
        try {
            if (g_instance_ != nullptr) {
                delete g_instance_;
                g_instance_ = nullptr;
            }
            g_instance_ = new PluginClass();
            return g_instance_->Init(*api, *host);
        } catch (const std::exception& e) {
            SafeLog(api, "error", e.what());
            delete g_instance_;
            g_instance_ = nullptr;
            return MOLO_ERR_EXCEPTION;
        } catch (...) {
            SafeLog(api, "error", "Unhandled non-standard C++ exception in MoLoPlugin_Init");
            delete g_instance_;
            g_instance_ = nullptr;
            return MOLO_ERR_EXCEPTION;
        }
    }

    static void Shutdown() noexcept {
        try {
            if (g_instance_ != nullptr) {
                g_instance_->Shutdown();
                delete g_instance_;
                g_instance_ = nullptr;
            }
        } catch (const std::exception& e) {
            SafeLog(g_api_, "error", e.what());
            delete g_instance_;
            g_instance_ = nullptr;
        } catch (...) {
            SafeLog(g_api_, "error", "Unhandled non-standard C++ exception in MoLoPlugin_Shutdown");
            delete g_instance_;
            g_instance_ = nullptr;
        }
        g_api_ = nullptr;
    }

private:
    static inline const MoLoHostApiV1* g_api_ = nullptr;
    // Immortal raw pointer: intentionally NEVER destroyed during DLL_PROCESS_DETACH atexit
    // (prevents loader-lock deadlocks or callbacks into torn-down host after quarantine).
    static inline PluginClass* g_instance_ = nullptr;
};

}  // namespace molo::sdk

#define MOLO_DEFINE_PLUGIN(PluginClass)                                                       \
    extern "C" __declspec(dllexport) MoLoBool __cdecl MoLoPlugin_Query(                       \
        const MoLoHostInfoV1* host, MoLoPluginInfoV1* out_info) {                             \
        return ::molo::sdk::PluginBoundary<PluginClass>::Query(host, out_info);               \
    }                                                                                         \
    extern "C" __declspec(dllexport) int32_t __cdecl MoLoPlugin_Init(                         \
        const MoLoHostApiV1* api, const MoLoHostInfoV1* host) {                               \
        return ::molo::sdk::PluginBoundary<PluginClass>::Init(api, host);                     \
    }                                                                                         \
    extern "C" __declspec(dllexport) void __cdecl MoLoPlugin_Shutdown(void) {                 \
        ::molo::sdk::PluginBoundary<PluginClass>::Shutdown();                                 \
    }
