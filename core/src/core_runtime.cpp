#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <bcrypt.h>

#include <atomic>
#include <chrono>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <memory>
#include <mutex>
#include <nlohmann/json.hpp>
#include <sstream>
#include <vector>

#include "molo/core_config.hpp"
#include "molo/core_runtime.hpp"
#include "molo/heartbeat_module.hpp"
#include "molo/module.hpp"
#include "molo/pattern_scanner.hpp"
#include "molo/pe_inspector.hpp"
#include "molo/pipe_client.hpp"
#include "molo/session_handshake.hpp"
#include "molo/win32_raii.hpp"

namespace molo {

namespace {

std::atomic<bool> g_started{false};
std::atomic<bool> g_shutdown_requested{false};
std::atomic<HANDLE> g_shutdown_event{nullptr};

std::string GetEnvUtf8(const wchar_t* name) {
    const DWORD needed = ::GetEnvironmentVariableW(name, nullptr, 0);
    if (needed == 0) {
        return {};
    }
    std::wstring buf(needed, L'\0');
    const DWORD written = ::GetEnvironmentVariableW(name, buf.data(), needed);
    if (written == 0 || written >= needed) {
        return {};
    }
    buf.resize(written);
    return WideToUtf8(buf);
}

std::string GetCurrentExePathUtf8() {
    std::wstring buf(MAX_PATH, L'\0');
    for (;;) {
        const DWORD len = ::GetModuleFileNameW(nullptr, buf.data(), static_cast<DWORD>(buf.size()));
        if (len == 0) {
            return {};
        }
        if (len < buf.size() - 1) {
            buf.resize(len);
            return WideToUtf8(buf);
        }
        buf.resize(buf.size() * 2);
    }
}

uint64_t CurrentUnixMs() noexcept {
    const auto now = std::chrono::system_clock::now().time_since_epoch();
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::milliseconds>(now).count());
}

Result<std::string> ComputeFileSha256Hex(const std::wstring& path) {
    std::ifstream file(std::filesystem::path(path), std::ios::binary);
    if (!file) {
        return Result<std::string>::Failure("failed to open executable for hashing");
    }

    BCRYPT_ALG_HANDLE alg = nullptr;
    if (::BCryptOpenAlgorithmProvider(&alg, BCRYPT_SHA256_ALGORITHM, nullptr, 0) != 0) {
        return Result<std::string>::Failure("BCryptOpenAlgorithmProvider failed");
    }

    BCRYPT_HASH_HANDLE hash = nullptr;
    std::string hex(64, '0');
    bool ok = false;
    if (::BCryptCreateHash(alg, &hash, nullptr, 0, nullptr, 0, 0) == 0) {
        ok = true;
        std::vector<char> chunk(65536);
        while (file) {
            file.read(chunk.data(), static_cast<std::streamsize>(chunk.size()));
            const auto got = file.gcount();
            if (got > 0) {
                if (::BCryptHashData(
                        hash, reinterpret_cast<PUCHAR>(chunk.data()), static_cast<ULONG>(got), 0) !=
                    0) {
                    ok = false;
                    break;
                }
            }
        }
        unsigned char digest[32]{};
        if (ok && ::BCryptFinishHash(hash, digest, sizeof(digest), 0) == 0) {
            static constexpr char kHex[] = "0123456789abcdef";
            for (size_t i = 0; i < 32; ++i) {
                hex[i * 2] = kHex[(digest[i] >> 4) & 0xF];
                hex[i * 2 + 1] = kHex[digest[i] & 0xF];
            }
        } else {
            ok = false;
        }
        ::BCryptDestroyHash(hash);
    }
    ::BCryptCloseAlgorithmProvider(alg, 0);
    if (!ok) {
        return Result<std::string>::Failure("SHA-256 hash calculation failed");
    }
    return Result<std::string>::Success(std::move(hex));
}

class FileAndIpcLogger final : public ILogger {
public:
    FileAndIpcLogger(std::string data_dir_utf8, IIpcClient& ipc, LogLevel min_level)
        : ipc_(ipc), min_level_(min_level) {
        if (!data_dir_utf8.empty()) {
            std::error_code ec;
            const auto logs_dir = std::filesystem::path(Utf8ToWide(data_dir_utf8)) / L"logs";
            std::filesystem::create_directories(logs_dir, ec);
            if (!ec) {
                file_.open(logs_dir / L"molo-core.log", std::ios::out | std::ios::app);
            }
        }
    }

    void Log(std::string_view level, std::string_view module, std::string_view message) override {
        if (static_cast<int>(ParseLogLevel(level)) < static_cast<int>(min_level_)) {
            return;
        }
        const uint64_t ts = CurrentUnixMs();
        {
            std::lock_guard<std::mutex> lock(mu_);
            if (file_.is_open()) {
                file_ << "[" << ts << "] [" << level << "] [" << module << "] " << message << "\n";
                file_.flush();
            }
        }
        if (ipc_.IsConnected()) {
            try {
                const nlohmann::json ev = {
                    {"v", 1},
                    {"type", "LogEvent"},
                    {"ts_ms", ts},
                    {"payload",
                     {
                         {"level", level},
                         {"module", module},
                         {"message", message},
                     }},
                };
                ipc_.SendJson(ev.dump(-1, ' ', false, nlohmann::json::error_handler_t::replace));
            } catch (...) {
                // Never allow logging serialization failures to crash the host game process
            }
        }
    }

private:
    IIpcClient& ipc_;
    LogLevel min_level_ = LogLevel::Info;
    std::mutex mu_;
    std::ofstream file_;
};

class HostPatternScanner final : public IPatternScanner {
public:
    HostPatternScanner(
        const uint8_t* base,
        size_t text_rva,
        size_t text_size,
        size_t image_size)
        : base_(base), text_rva_(text_rva), text_size_(text_size), image_size_(image_size) {}

    std::optional<size_t> FindInText(std::string_view ida_pattern) const override {
        if (base_ == nullptr || text_size_ == 0 || text_rva_ > image_size_ ||
            text_size_ > (image_size_ - text_rva_)) {
            return std::nullopt;
        }
        auto parsed = memory::ParsePattern(ida_pattern);
        if (!parsed.Ok()) {
            return std::nullopt;
        }
        const std::span<const uint8_t> text_span(base_ + text_rva_, text_size_);
        return memory::FindPattern(text_span, *parsed.value);
    }

private:
    const uint8_t* base_ = nullptr;
    size_t text_rva_ = 0;
    size_t text_size_ = 0;
    size_t image_size_ = 0;
};

class RuntimeContext final : public CoreContext {
public:
    RuntimeContext(
        HostInfo host,
        ipc::NamedPipeClient& ipc,
        FileAndIpcLogger& logger,
        HostPatternScanner& scanner)
        : host_(std::move(host)), ipc_(ipc), logger_(logger), scanner_(scanner) {}

    void BindHost(const ModuleHost* mh) noexcept { module_host_ = mh; }

    ILogger& Logger() override { return logger_; }
    IIpcClient& Ipc() override { return ipc_; }
    IPatternScanner& Memory() override { return scanner_; }
    const HostInfo& Host() const override { return host_; }
    std::vector<ModuleRecord> ModuleStatuses() const override {
        return module_host_ != nullptr ? module_host_->Statuses() : std::vector<ModuleRecord>{};
    }

private:
    HostInfo host_;
    ipc::NamedPipeClient& ipc_;
    FileAndIpcLogger& logger_;
    HostPatternScanner& scanner_;
    const ModuleHost* module_host_ = nullptr;
};

}  // namespace

CoreRuntime& CoreRuntime::Instance() {
    static CoreRuntime instance;
    return instance;
}

void CoreRuntime::StartOnce() {
    if (g_started.exchange(true, std::memory_order_acq_rel)) {
        return;
    }
    HANDLE ev = ::CreateEventW(nullptr, TRUE, FALSE, nullptr);
    g_shutdown_event.store(ev, std::memory_order_release);
    if (g_shutdown_requested.load(std::memory_order_acquire) && ev != nullptr) {
        ::SetEvent(ev);
    }
    Run();
}

void CoreRuntime::RequestShutdown() {
    g_shutdown_requested.store(true, std::memory_order_release);
    HANDLE ev = g_shutdown_event.load(std::memory_order_acquire);
    if (ev != nullptr) {
        ::SetEvent(ev);
    }
}

void CoreRuntime::Run() {
    HostInfo host;
    host.pid = ::GetCurrentProcessId();
    host.core_version = "0.2.0";
    host.exe_path_utf8 = GetCurrentExePathUtf8();
    host.data_dir_utf8 = GetEnvUtf8(L"MOLO_DATA_DIR");
    if (host.data_dir_utf8.empty()) {
        const std::string local_app = GetEnvUtf8(L"LOCALAPPDATA");
        if (!local_app.empty()) {
            host.data_dir_utf8 = local_app + "\\MojaveWithLove";
        }
    }
    host.pipe_name_utf8 = GetEnvUtf8(L"MOLO_PIPE_NAME");
    host.session_id = GetEnvUtf8(L"MOLO_SESSION_ID");
    host.edition = GetEnvUtf8(L"MOLO_EDITION");
    if (host.edition.empty()) {
        host.edition = "Unknown";
    }

    // Fallback to active-session.json when env vars were stripped (e.g. SteamStub relaunch)
    std::string handshake_warning;
    std::string config_path_utf8 = GetEnvUtf8(L"MOLO_CONFIG_PATH");
    if ((host.pipe_name_utf8.empty() || config_path_utf8.empty()) && !host.data_dir_utf8.empty()) {
        const auto hs_path = std::filesystem::path(Utf8ToWide(host.data_dir_utf8)) / L"runtime" /
                             L"active-session.json";
        std::ifstream hs_file(hs_path, std::ios::binary);
        if (hs_file) {
            std::ostringstream ss;
            ss << hs_file.rdbuf();
            auto parsed =
                ParseAndValidateSessionHandshake(ss.str(), host.exe_path_utf8, CurrentUnixMs());
            if (parsed.Ok()) {
                if (host.pipe_name_utf8.empty()) {
                    host.session_id = parsed.value->session_id;
                    host.pipe_name_utf8 = parsed.value->pipe_name;
                    host.edition = parsed.value->edition;
                }
                if (config_path_utf8.empty() && !parsed.value->config_path.empty()) {
                    config_path_utf8 = parsed.value->config_path;
                }
            } else if (host.pipe_name_utf8.empty()) {
                handshake_warning = "Rejected active-session.json: " + parsed.error;
            }
        }
    }

    CoreConfig runtime_cfg;
    std::string config_warning;
    if (!config_path_utf8.empty()) {
        std::ifstream cfg_file(std::filesystem::path(Utf8ToWide(config_path_utf8)),
                               std::ios::binary);
        if (cfg_file) {
            std::ostringstream ss;
            ss << cfg_file.rdbuf();
            auto parsed_cfg = ParseCoreConfig(ss.str());
            if (parsed_cfg.Ok()) {
                runtime_cfg = std::move(*parsed_cfg.value);
            } else {
                config_warning = "Invalid molo.config.json (using defaults): " + parsed_cfg.error;
            }
        } else {
            config_warning = "Configured molo.config.json not found (using defaults)";
        }
    }

    const auto* module_base = reinterpret_cast<const uint8_t*>(::GetModuleHandleW(nullptr));
    size_t text_rva = 0;
    size_t text_size = 0;
    size_t image_size = 0;
    if (module_base != nullptr) {
        // Inspect first 4 KiB header window safely
        auto pe_res = memory::InspectPeBuffer(std::span<const uint8_t>(module_base, 4096u));
        if (pe_res.Ok()) {
            host.is_laa_4gb = pe_res.value->is_laa_4gb;
            text_rva = pe_res.value->text_rva;
            text_size = pe_res.value->text_size;
            image_size = pe_res.value->size_of_image;
        }
    }

    auto sha_res = ComputeFileSha256Hex(Utf8ToWide(host.exe_path_utf8));
    host.exe_sha256 = sha_res.Ok() ? *sha_res.value : std::string(64, '0');
    host.xnvse_active = (::GetModuleHandleW(L"nvse_1_4.dll") != nullptr);

    ipc::NamedPipeClient ipc_client;
    FileAndIpcLogger logger(host.data_dir_utf8, ipc_client, runtime_cfg.min_log_level);
    HostPatternScanner scanner(module_base, text_rva, text_size, image_size);

    if (!handshake_warning.empty()) {
        logger.Log("warn", "MoLo.Core", handshake_warning);
    }
    if (!config_warning.empty()) {
        logger.Log("warn", "MoLo.Core", config_warning);
    }
    if (!sha_res.Ok()) {
        logger.Log("warn", "MoLo.Core", "Executable SHA-256 fallback used: " + sha_res.error);
    }

    logger.Log("info", "MoLo.Core",
               "Initialized inside PID " + std::to_string(host.pid) + " (" + host.edition + ")");

    if (!host.pipe_name_utf8.empty()) {
        if (ipc_client.Connect(host.pipe_name_utf8, 8000)) {
            logger.Log("info", "MoLo.Core", "Connected to Launcher IPC pipe");
        } else {
            logger.Log("warn", "MoLo.Core", "Could not connect to Launcher IPC pipe");
        }
    } else {
        logger.Log("warn", "MoLo.Core", "No IPC pipe configured; running standalone");
    }

    RuntimeContext ctx(host, ipc_client, logger, scanner);
    ModuleHost module_host(ctx);
    ctx.BindHost(&module_host);

    const auto runtime_start = std::chrono::steady_clock::now();
    module_host.Register(std::make_unique<CoreHeartbeatModule>());
    module_host.AttachAll(runtime_cfg);

    const bool heartbeat_enabled = runtime_cfg.IsModuleEnabled("CoreHeartbeat", true);
    if (!heartbeat_enabled) {
        ipc_client.SetMessageHandler([&ipc_client, runtime_start](std::string_view raw) {
            try {
                const auto doc = nlohmann::json::parse(raw);
                if (!doc.is_object() || doc.value("v", 0) != 1 || doc.value("type", "") != "Ping") {
                    return;
                }
                const auto& p = doc.at("payload");
                const auto elapsed_ms = static_cast<uint64_t>(
                    std::chrono::duration_cast<std::chrono::milliseconds>(
                        std::chrono::steady_clock::now() - runtime_start)
                        .count());
                const nlohmann::json pong = {
                    {"v", 1},
                    {"type", "Pong"},
                    {"ts_ms", CurrentUnixMs()},
                    {"payload",
                     {
                         {"nonce", p.at("nonce").get<std::string>()},
                         {"sent_ts_ms", p.at("sent_ts_ms").get<uint64_t>()},
                         {"core_uptime_ms", elapsed_ms},
                     }},
                };
                ipc_client.SendJson(pong.dump());
            } catch (...) {
            }
        });
    }

    if (ipc_client.IsConnected()) {
        nlohmann::json mods = nlohmann::json::array();
        for (const auto& m : module_host.Statuses()) {
            mods.push_back({{"id", m.id}, {"version", m.version}, {"status", m.status}});
        }
        const nlohmann::json hello = {
            {"v", 1},
            {"type", "CoreHello"},
            {"ts_ms", CurrentUnixMs()},
            {"payload",
             {
                 {"pid", host.pid},
                 {"core_version", host.core_version},
                 {"edition", host.edition},
                 {"exe_sha256", host.exe_sha256},
                 {"is_laa_4gb", host.is_laa_4gb},
                 {"xnvse_active", host.xnvse_active},
                 {"modules", mods},
             }},
        };
        ipc_client.SendJson(hello.dump());
        logger.Log("info", "MoLo.Core", "Sent CoreHello over IPC bridge");
    }

    HANDLE shutdown_ev = g_shutdown_event.load(std::memory_order_acquire);
    if (shutdown_ev != nullptr && !g_shutdown_requested.load(std::memory_order_acquire)) {
        ::WaitForSingleObject(shutdown_ev, INFINITE);
    }

    module_host.DetachAll();
    ipc_client.SetMessageHandler(nullptr);
    if (ipc_client.IsConnected()) {
        const nlohmann::json bye = {
            {"v", 1},
            {"type", "CoreShutdown"},
            {"ts_ms", CurrentUnixMs()},
            {"payload", {{"reason", "process_detach"}}},
        };
        ipc_client.SendJson(bye.dump());
    }
    ipc_client.Disconnect();
}

}  // namespace molo
