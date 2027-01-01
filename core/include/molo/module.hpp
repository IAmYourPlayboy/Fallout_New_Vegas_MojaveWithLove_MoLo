#pragma once

#include <cstdint>
#include <functional>
#include <memory>
#include <mutex>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "molo/bridges.hpp"
#include "molo/core_config.hpp"
#include "molo/ipc_router.hpp"
#include "molo/pattern_scanner.hpp"

namespace molo {

struct ModuleInfo {
    std::string id;
    std::string version;
    bool default_enabled = true;
};

struct ModuleRecord {
    std::string id;
    std::string version;
    std::string status;  // "active" | "disabled" | "failed"
};

struct HostInfo {
    uint32_t pid = 0;
    std::string core_version = "0.4.0";
    std::string edition = "Unknown";
    std::string exe_sha256;
    std::string exe_path_utf8;
    std::string data_dir_utf8;
    std::string pipe_name_utf8;
    std::string session_id;
    bool is_laa_4gb = false;
    bool xnvse_active = false;
};

class ILogger {
public:
    virtual ~ILogger() = default;
    virtual void Log(std::string_view level, std::string_view module, std::string_view message) = 0;
};

class IIpcClient {
public:
    virtual ~IIpcClient() = default;
    virtual bool SendJson(std::string_view json_utf8) = 0;
    virtual bool SendPluginJson(std::string_view json_utf8) { return SendJson(json_utf8); }
    virtual bool IsConnected() const noexcept = 0;
    virtual IpcRouter& Router() = 0;
};

class IPatternScanner {
public:
    virtual ~IPatternScanner() = default;
    virtual std::optional<size_t> FindInText(std::string_view ida_pattern) const = 0;
};

class CoreContext {
public:
    virtual ~CoreContext() = default;
    virtual ILogger& Logger() = 0;
    virtual IIpcClient& Ipc() = 0;
    virtual IPatternScanner& Memory() = 0;
    virtual const HostInfo& Host() const = 0;
    virtual std::vector<ModuleRecord> ModuleStatuses() const = 0;

    // Reserved Milestone 2-5 optional subsystem bridges (nullptr until registered)
    virtual IRenderBridge* RenderBridge() noexcept { return nullptr; }
    virtual IAudioDialogueBridge* AudioDialogueBridge() noexcept { return nullptr; }
    virtual IAnimFaceBridge* AnimFaceBridge() noexcept { return nullptr; }
    virtual IVehicleBridge* VehicleBridge() noexcept { return nullptr; }
    virtual ISaveGraphBridge* SaveGraphBridge() noexcept { return nullptr; }
};

class IMoLoModule {
public:
    virtual ~IMoLoModule() = default;
    virtual ModuleInfo GetInfo() const = 0;
    virtual bool OnAttach(CoreContext& ctx) = 0;
    virtual void OnDetach() = 0;
};

class ModuleHost {
public:
    explicit ModuleHost(CoreContext& ctx);
    ~ModuleHost();

    void Register(std::unique_ptr<IMoLoModule> module);
    void AttachAll();
    void AttachAll(const CoreConfig& cfg);
    void DetachAll();

    [[nodiscard]] std::vector<ModuleRecord> Statuses() const;

private:
    struct Entry {
        std::unique_ptr<IMoLoModule> module;
        ModuleInfo info;
        std::string status = "disabled";
        bool attached = false;
    };

    CoreContext& ctx_;
    mutable std::mutex mutex_;
    std::vector<Entry> entries_;
};

}  // namespace molo
