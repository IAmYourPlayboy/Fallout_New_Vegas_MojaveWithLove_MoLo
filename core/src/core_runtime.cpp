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

#include "molo/cabi_plugin_adapter.hpp"
#include "molo/core_config.hpp"
#include "molo/core_runtime.hpp"
#include "molo/heartbeat_module.hpp"
#include "molo/hook_slab.hpp"
#include "molo/module.hpp"
#include "molo/pattern_scanner.hpp"
#include "molo/pe_inspector.hpp"
#include "molo/phase1_shared.hpp"
#include "molo/pipe_client.hpp"
#include "molo/session_handshake.hpp"
#include "molo/vfs_hooks.hpp"
#include "molo/vfs_manifest.hpp"
#include "molo/win32_raii.hpp"
#include "molo/xnvse_bridge.hpp"

namespace molo {

namespace {

struct PodPeCopy {
    bool ok;
    uint8_t bytes[4096];
};

// POD-only SEH helper so PE header inspection never throws across C++ frames (prevents C2712).
PodPeCopy SehCopyPeHeaderPod(const uint8_t* base) noexcept {
    PodPeCopy out{};
    if (base == nullptr) {
        return out;
    }
    __try {
        std::memcpy(out.bytes, base, sizeof(out.bytes));
        out.ok = true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        out.ok = false;
    }
    return out;
}

bool SehProbeReadablePod(const uint8_t* addr) noexcept {
    if (addr == nullptr) {
        return false;
    }
    MEMORY_BASIC_INFORMATION mbi{};
    if (::VirtualQuery(addr, &mbi, sizeof(mbi)) == 0) {
        return false;
    }
    if (mbi.State != MEM_COMMIT) {
        return false;
    }
    if ((mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0) {
        return false;
    }
    const DWORD base_prot = mbi.Protect & 0xFFU;
    const bool readable =
        (base_prot == PAGE_READONLY || base_prot == PAGE_READWRITE || base_prot == PAGE_WRITECOPY ||
         base_prot == PAGE_EXECUTE_READ || base_prot == PAGE_EXECUTE_READWRITE ||
         base_prot == PAGE_EXECUTE_WRITECOPY);
    if (!readable) {
        return false;
    }
    __try {
        volatile uint8_t b = *addr;
        (void)b;
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

struct MoloUnicodeString {
    USHORT Length;
    USHORT MaximumLength;
    PWSTR Buffer;
};

struct LdrDllLoadedNotificationData {
    ULONG Flags;
    const MoloUnicodeString* FullDllName;
    const MoloUnicodeString* BaseDllName;
    PVOID DllBase;
    ULONG SizeOfImage;
};

union LdrDllNotificationData {
    LdrDllLoadedNotificationData Loaded;
    LdrDllLoadedNotificationData Unloaded;
};

using LdrDllNotificationCallback = VOID(CALLBACK*)(
    ULONG NotificationReason,
    const LdrDllNotificationData* NotificationData,
    PVOID Context);

using LdrRegisterDllNotificationFn = LONG(NTAPI*)(
    ULONG Flags,
    LdrDllNotificationCallback NotificationFunction,
    PVOID Context,
    PVOID* Cookie);

using LdrUnregisterDllNotificationFn = LONG(NTAPI*)(PVOID Cookie);

constexpr ULONG kLdrDllNotificationReasonLoaded = 1U;

std::atomic<bool> g_xnvse_dll_notified{false};
std::atomic<HANDLE> g_ldr_notify_event{nullptr};
std::atomic<PVOID> g_ldr_cookie{nullptr};

bool EqualsAsciiIgnoreCaseWide(const wchar_t* s, size_t len, const wchar_t* target) noexcept {
    size_t i = 0;
    while (target[i] != L'\0') {
        if (i >= len) {
            return false;
        }
        wchar_t c = s[i];
        if (c >= L'A' && c <= L'Z') {
            c = static_cast<wchar_t>(c - L'A' + L'a');
        }
        if (c != target[i]) {
            return false;
        }
        ++i;
    }
    return i == len;
}

// Strictly lock-free, allocation-free, I/O-free loader callback (Spec v10 §1.1 & §4)
VOID CALLBACK MoloLdrDllCallback(
    ULONG reason,
    const LdrDllNotificationData* data,
    PVOID) {
    if (reason != kLdrDllNotificationReasonLoaded || data == nullptr ||
        data->Loaded.BaseDllName == nullptr || data->Loaded.BaseDllName->Buffer == nullptr) {
        return;
    }
    const size_t wlen = data->Loaded.BaseDllName->Length / sizeof(wchar_t);
    if (EqualsAsciiIgnoreCaseWide(data->Loaded.BaseDllName->Buffer, wlen, L"nvse_1_4.dll")) {
        g_xnvse_dll_notified.store(true, std::memory_order_release);
        HANDLE ev = g_ldr_notify_event.load(std::memory_order_acquire);
        if (ev != nullptr) {
            ::SetEvent(ev);
        }
    }
}

void RegisterLdrNotificationPhase1() noexcept {
    HMODULE ntdll = ::GetModuleHandleW(L"ntdll.dll");
    if (ntdll == nullptr) {
        return;
    }
    auto reg_fn = reinterpret_cast<LdrRegisterDllNotificationFn>(
        ::GetProcAddress(ntdll, "LdrRegisterDllNotification"));
    if (reg_fn == nullptr) {
        return;
    }
    HANDLE ev = ::CreateEventW(nullptr, TRUE, FALSE, nullptr);
    g_ldr_notify_event.store(ev, std::memory_order_release);
    PVOID cookie = nullptr;
    if (reg_fn(0, &MoloLdrDllCallback, nullptr, &cookie) == 0 && cookie != nullptr) {
        g_ldr_cookie.store(cookie, std::memory_order_release);
    }
    if (::GetModuleHandleW(L"nvse_1_4.dll") != nullptr) {
        g_xnvse_dll_notified.store(true, std::memory_order_release);
        if (ev != nullptr) {
            ::SetEvent(ev);
        }
    }
}

void UnregisterLdrNotificationOutsideDllMain() noexcept {
    PVOID cookie = g_ldr_cookie.exchange(nullptr, std::memory_order_acq_rel);
    if (cookie == nullptr) {
        return;
    }
    HMODULE ntdll = ::GetModuleHandleW(L"ntdll.dll");
    if (ntdll == nullptr) {
        return;
    }
    auto unreg_fn = reinterpret_cast<LdrUnregisterDllNotificationFn>(
        ::GetProcAddress(ntdll, "LdrUnregisterDllNotification"));
    if (unreg_fn != nullptr) {
        (void)unreg_fn(cookie);
    }
}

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
    FileAndIpcLogger(std::string data_dir_utf8, ipc::NamedPipeClient& ipc, LogLevel min_level)
        : ipc_(ipc), min_level_(min_level) {
        if (!data_dir_utf8.empty()) {
            const auto log_path =
                std::filesystem::path(Utf8ToWide(data_dir_utf8)) / L"logs" / L"molo-core.log";
            ipc_.ConfigureLogFile(log_path.wstring());
        }
    }

    void Log(std::string_view level, std::string_view module, std::string_view message) override {
        if (static_cast<int>(ParseLogLevel(level)) < static_cast<int>(min_level_)) {
            return;
        }
        const uint64_t ts = CurrentUnixMs();
        std::string line;
        line.reserve(64 + level.size() + module.size() + message.size());
        line.push_back('[');
        line.append(std::to_string(ts));
        line.append("] [");
        line.append(level);
        line.append("] [");
        line.append(module);
        line.append("] ");
        line.append(message);
        ipc_.EnqueueLogLine(std::move(line));

        if (ipc_.IsConnected()) {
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
            ipc_.SendJsonWithPriority(ipc::OutPriority::Log, ipc::SafeDumpJson(ev));
        }
    }

private:
    ipc::NamedPipeClient& ipc_;
    LogLevel min_level_ = LogLevel::Info;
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
    const auto phase1_start = std::chrono::steady_clock::now();
    ULONG stack_guarantee = 16384;
    ::SetThreadStackGuarantee(&stack_guarantee);

    HostInfo host;
    host.pid = ::GetCurrentProcessId();
    host.core_version = "0.4.0";
    host.exe_path_utf8 = GetCurrentExePathUtf8();
    host.data_dir_utf8 = GetEnvUtf8(L"MOLO_DATA_DIR");
    if (host.data_dir_utf8.empty()) {
        const std::string local_app = GetEnvUtf8(L"LOCALAPPDATA");
        if (!local_app.empty()) {
            host.data_dir_utf8 = local_app + "\\MojaveWithLove";
        }
    }
    const std::string env_pipe_name = GetEnvUtf8(L"MOLO_PIPE_NAME");
    const std::string env_session_id = GetEnvUtf8(L"MOLO_SESSION_ID");
    const std::string env_edition = GetEnvUtf8(L"MOLO_EDITION");
    const std::string env_config_path = GetEnvUtf8(L"MOLO_CONFIG_PATH");
    const std::string env_init_handles = GetEnvUtf8(L"MOLO_INIT_HANDLES");

    host.pipe_name_utf8 = env_pipe_name;
    host.session_id = env_session_id;
    host.edition = env_edition.empty() ? "Unknown" : env_edition;
    std::string config_path_utf8 = env_config_path;

    // Phase 1: ALWAYS read active-session.json (before checking MOLO_SESSION_ID when crash_shm_name/expected_pid is present!)
    std::string handshake_warning;
    std::optional<SessionHandshake> active_hs;
    UniqueHandle named_shm_handle;
    Phase1State* named_shm_view = nullptr;

    if (!host.data_dir_utf8.empty()) {
        const auto hs_path = std::filesystem::path(Utf8ToWide(host.data_dir_utf8)) / L"runtime" /
                             L"active-session.json";
        std::ifstream hs_file(hs_path, std::ios::binary);
        if (hs_file) {
            std::ostringstream ss;
            ss << hs_file.rdbuf();
            auto parsed = ParseSessionHandshakeJson(ss.str());
            if (parsed.Ok()) {
                if (parsed.value->expected_pid == 0 && !parsed.value->crash_shm_name.empty()) {
                    const std::wstring wshm = Utf8ToWide(parsed.value->crash_shm_name);
                    named_shm_handle.Reset(
                        ::OpenFileMappingW(FILE_MAP_ALL_ACCESS, FALSE, wshm.c_str()));
                    if (named_shm_handle) {
                        named_shm_view = static_cast<Phase1State*>(::MapViewOfFile(
                            named_shm_handle.Get(), FILE_MAP_ALL_ACCESS, 0, 0, kSharedMemBytes));
                    }
                }
                if (ValidateSessionForCurrentProcess(
                        *parsed.value, named_shm_view, env_session_id, host.pid, host.exe_path_utf8,
                        CurrentUnixMs())) {
                    active_hs = std::move(*parsed.value);
                    host.session_id = active_hs->session_id;
                    host.pipe_name_utf8 = active_hs->pipe_name;
                    host.edition = active_hs->edition;
                    if (!active_hs->config_path.empty()) {
                        config_path_utf8 = active_hs->config_path;
                    }
                } else if (host.pipe_name_utf8.empty()) {
                    handshake_warning = "Rejected active-session.json for current process";
                }
            } else if (host.pipe_name_utf8.empty()) {
                handshake_warning = "Rejected active-session.json: " + parsed.error;
            }
        }
    }

    // Always ignore MOLO_INIT_HANDLES when crash_shm_name is specified (fallback modes)!
    InheritedInitHandles init_handles{};
    const bool use_direct_handles =
        !(active_hs.has_value() && !active_hs->crash_shm_name.empty()) &&
        ParseInitHandlesEnv(env_init_handles, init_handles);
    if (use_direct_handles) {
        ClearInheritFlagOnHandles(init_handles);
    }

    // Verify watcher_pid image when provided in fallback modes
    UniqueHandle verified_watcher_handle;
    uint32_t watcher_pid = 0;
    if (active_hs.has_value() && active_hs->watcher_pid != 0) {
        watcher_pid = active_hs->watcher_pid;
    } else if (named_shm_view != nullptr && named_shm_view->watcher_pid != 0) {
        watcher_pid = named_shm_view->watcher_pid;
    }
    if (watcher_pid != 0) {
        HANDLE wh = nullptr;
        if (IsExpectedWatcherProcess(watcher_pid, &wh)) {
            verified_watcher_handle.Reset(wh);
        }
    }

    // Phase 1 VFS Arming (STRICTLY ONLY in RunDirect before ResumeThread; NEVER in relaunch_attach/steam_attach!)
    std::string vfs_mode_str = "disabled";
    std::string vfs_warning;
    Phase1Status phase1_status = Phase1Status::Ok;
    uint32_t vfs_rules_count = 0;
    std::optional<vfs::VfsManifest> loaded_vfs_manifest;

    RegisterLdrNotificationPhase1();

    if (use_direct_handles) {
        if (active_hs.has_value() && !active_hs->vfs_manifest_path.empty()) {
            auto manifest_res = vfs::LoadVfsManifestFile(Utf8ToWide(active_hs->vfs_manifest_path));
            if (manifest_res.Ok()) {
                if (vfs::InstallAndArmNtHooks(*manifest_res.value)) {
                    vfs_mode_str = "active";
                    vfs_rules_count = vfs::GetVfsStatusSnapshot().rules_count;
                    phase1_status = Phase1Status::Ok;
                } else {
                    vfs_mode_str = "unavailable";
                    vfs_warning = "Failed to install/arm Phase 1 ntdll-VFS hooks";
                    phase1_status = Phase1Status::VfsUnavailable;
                }
                loaded_vfs_manifest = std::move(*manifest_res.value);
            } else {
                vfs_mode_str = "unavailable";
                vfs_warning = "Failed to load VFS manifest: " + manifest_res.error;
                phase1_status = Phase1Status::VfsUnavailable;
            }
        }
    } else if (active_hs.has_value() &&
               (active_hs->launch_mode == "relaunch_attach" ||
                active_hs->launch_mode == "steam_attach")) {
        vfs_mode_str = "late_attached_no_early_vfs";
        if (!active_hs->vfs_manifest_path.empty()) {
            auto manifest_res = vfs::LoadVfsManifestFile(Utf8ToWide(active_hs->vfs_manifest_path));
            if (manifest_res.Ok()) {
                loaded_vfs_manifest = std::move(*manifest_res.value);
            }
        }
    }

    // Signal Phase 1 completion BEFORE heavy Phase 2 work (SHA-256, PatternScanner, module attach)
    // Keep SharedMemoryLayout mapped for the lifetime of CoreRuntime so CrashMailbox stays live!
    const uint32_t phase1_duration_ms = static_cast<uint32_t>(
        std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - phase1_start)
            .count());
    const std::string launch_path_str =
        active_hs.has_value() && !active_hs->launch_mode.empty()
            ? active_hs->launch_mode
            : (use_direct_handles ? "direct" : "standalone");

    SharedMemoryLayout* active_shm_layout = nullptr;
    UniqueHandle named_crash_req;
    UniqueHandle named_crash_done;

    if (use_direct_handles && init_handles.shared_mem != nullptr) {
        active_shm_layout = static_cast<SharedMemoryLayout*>(
            ::MapViewOfFile(init_handles.shared_mem, FILE_MAP_ALL_ACCESS, 0, 0, kSharedMemBytes));
        if (active_shm_layout != nullptr) {
            active_shm_layout->phase1.struct_size = sizeof(Phase1State);
            active_shm_layout->phase1.phase1_duration_ms = phase1_duration_ms;
            active_shm_layout->phase1.vfs_rules_count = vfs_rules_count;
            active_shm_layout->phase1.status = static_cast<uint32_t>(phase1_status);

            CrashMailboxBinding binding{};
            binding.mailbox = &active_shm_layout->mailbox;
            binding.req_event = init_handles.crash_req;
            binding.done_event = init_handles.crash_done;
            binding.watcher_process = reinterpret_cast<HANDLE>(
                static_cast<uintptr_t>(active_shm_layout->phase1.watcher_process_handle));
            SetGlobalCrashMailbox(binding);
        }
        if (init_handles.phase1_done != nullptr) {
            ::SetEvent(init_handles.phase1_done);
        }
    } else if (active_hs.has_value() && !active_hs->crash_shm_name.empty()) {
        if (named_shm_view != nullptr) {
            active_shm_layout = reinterpret_cast<SharedMemoryLayout*>(named_shm_view);
            named_shm_view = nullptr;
        } else {
            const std::wstring wshm = Utf8ToWide(active_hs->crash_shm_name);
            named_shm_handle.Reset(
                ::OpenFileMappingW(FILE_MAP_ALL_ACCESS, FALSE, wshm.c_str()));
            if (named_shm_handle) {
                active_shm_layout = static_cast<SharedMemoryLayout*>(::MapViewOfFile(
                    named_shm_handle.Get(), FILE_MAP_ALL_ACCESS, 0, 0, kSharedMemBytes));
            }
        }
        if (active_shm_layout != nullptr && !active_hs->crash_req_event.empty() &&
            !active_hs->crash_done_event.empty()) {
            named_crash_req.Reset(::OpenEventW(
                EVENT_MODIFY_STATE | SYNCHRONIZE, FALSE,
                Utf8ToWide(active_hs->crash_req_event).c_str()));
            named_crash_done.Reset(::OpenEventW(
                EVENT_MODIFY_STATE | SYNCHRONIZE, FALSE,
                Utf8ToWide(active_hs->crash_done_event).c_str()));
            if (named_crash_req && named_crash_done) {
                CrashMailboxBinding binding{};
                binding.mailbox = &active_shm_layout->mailbox;
                binding.req_event = named_crash_req.Get();
                binding.done_event = named_crash_done.Get();
                binding.watcher_process = verified_watcher_handle.Get();
                SetGlobalCrashMailbox(binding);
            }
        }
    }
    if (named_shm_view != nullptr) {
        ::UnmapViewOfFile(named_shm_view);
        named_shm_view = nullptr;
    }

    // Phase 2: Config, SEH-protected PE inspection, SHA-256, PatternScanner, IPC & Modules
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

    // Phase 2 Barrier (Spec v10 §1.1 step 6):
    // - When VFS is active: wait for first VFS hit OR readable .text after SteamStub unpack (capped at 30s).
    // - When VFS is unavailable/late-attached: step-wise VirtualQuery(MEM_COMMIT | readable) + POD SEH every 50ms up to 30s.
    const auto* module_base = reinterpret_cast<const uint8_t*>(::GetModuleHandleW(nullptr));
    size_t text_rva = 0;
    size_t text_size = 0;
    size_t image_size = 0;
    if (module_base != nullptr) {
        const PodPeCopy pe_copy = SehCopyPeHeaderPod(module_base);
        if (pe_copy.ok) {
            auto pe_res =
                memory::InspectPeBuffer(std::span<const uint8_t>(pe_copy.bytes, sizeof(pe_copy.bytes)));
            if (pe_res.Ok()) {
                host.is_laa_4gb = pe_res.value->is_laa_4gb;
                text_rva = pe_res.value->text_rva;
                text_size = pe_res.value->text_size;
                image_size = pe_res.value->size_of_image;
            }
        }
    }

    if (module_base != nullptr && text_size > 0 && text_rva < image_size) {
        const auto barrier_deadline =
            std::chrono::steady_clock::now() + std::chrono::seconds(30);
        const uint8_t* text_probe_addr = module_base + text_rva;
        while (std::chrono::steady_clock::now() < barrier_deadline &&
               !g_shutdown_requested.load(std::memory_order_acquire)) {
            const bool text_ok = SehProbeReadablePod(text_probe_addr);
            if (vfs_mode_str == "active") {
                if (text_ok && vfs::GetVfsStatusSnapshot().vfs_hits > 0) {
                    break;
                }
            } else if (text_ok) {
                break;
            }
            ::Sleep(50);
        }
    }

    auto sha_res = ComputeFileSha256Hex(Utf8ToWide(host.exe_path_utf8));
    host.exe_sha256 = sha_res.Ok() ? *sha_res.value : std::string(64, '0');
    const bool xnvse_seen =
        g_xnvse_dll_notified.load(std::memory_order_acquire) ||
        (::GetModuleHandleW(L"nvse_1_4.dll") != nullptr);
    host.xnvse_active = xnvse_seen || xnvse::XnvseBridgeState::Global().IsXnvseActive();
    xnvse::XnvseBridgeState::Global().SetXnvseInstalled(xnvse_seen);

    ipc::NamedPipeClient ipc_client;
    FileAndIpcLogger logger(host.data_dir_utf8, ipc_client, runtime_cfg.min_log_level);
    HostPatternScanner scanner(module_base, text_rva, text_size, image_size);

    if (!handshake_warning.empty()) {
        logger.Log("warn", "MoLo.Core", handshake_warning);
    }
    if (!vfs_warning.empty()) {
        logger.Log("warn", "MoLo.Core", vfs_warning);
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

    static sdk::HookSlab* g_phase2_hook_slab = new sdk::HookSlab();
    (void)g_phase2_hook_slab->InitializeOnce();

    const auto runtime_start = std::chrono::steady_clock::now();
    module_host.Register(std::make_unique<CoreHeartbeatModule>());

    // Register compiled native-x86 SDK plugins in deterministic (priority, id) order
    if (loaded_vfs_manifest.has_value() && !loaded_vfs_manifest->native_plugins.empty()) {
        std::string profile_id = "default";
        if (!config_path_utf8.empty()) {
            const auto p = std::filesystem::path(Utf8ToWide(config_path_utf8)).parent_path().filename();
            if (!p.empty()) {
                profile_id = WideToUtf8(p.wstring());
            }
        }
        const std::string game_dir_utf8 =
            WideToUtf8(std::filesystem::path(Utf8ToWide(host.exe_path_utf8)).parent_path().wstring());
        const std::string docs_dir_utf8 =
            loaded_vfs_manifest->docs_ini_dir.empty()
                ? std::string{}
                : WideToUtf8(loaded_vfs_manifest->docs_ini_dir);

        for (const auto& np : loaded_vfs_manifest->native_plugins) {
            sdk::CAbiPluginConfig pcfg;
            pcfg.id = np.id;
            pcfg.dll_path = np.dll_path;
            pcfg.expected_sha256 = np.expected_sha256;
            pcfg.priority = np.priority;
            pcfg.capabilities = np.capabilities;
            pcfg.tick_budget_us = np.tick_budget_us;
            pcfg.ipc_rate_limit_per_sec = np.ipc_rate_limit_per_sec;
            pcfg.profile_id_utf8 = profile_id;
            pcfg.plugin_install_dir_utf8 =
                WideToUtf8(std::filesystem::path(np.dll_path).parent_path().wstring());
            pcfg.plugin_data_dir_utf8 = host.data_dir_utf8 + "\\profiles\\" + profile_id +
                                        "\\plugin-data\\" + np.id;
            pcfg.game_dir_utf8 = game_dir_utf8;
            pcfg.docs_dir_utf8 = docs_dir_utf8;

            std::error_code ec;
            std::filesystem::create_directories(Utf8ToWide(pcfg.plugin_data_dir_utf8), ec);
            module_host.Register(
                std::make_unique<sdk::CAbiPluginAdapter>(std::move(pcfg), *g_phase2_hook_slab));
        }
    }

    module_host.AttachAll(runtime_cfg);

    auto& xnvse_bridge = xnvse::XnvseBridgeState::Global();
    xnvse::XnvseRuntimeCallbacks xnvse_cbs;
    xnvse_cbs.on_capabilities_changed = [&](std::string_view reason, bool xa, bool mlt) {
        if (!ipc_client.IsConnected()) {
            return;
        }
        const nlohmann::json ev = {
            {"v", 2},
            {"kind", "event"},
            {"type", "core.capabilities_changed"},
            {"id", 0},
            {"ok", true},
            {"error", nullptr},
            {"ts_ms", CurrentUnixMs()},
            {"payload",
             {
                 {"capabilities",
                  {
                      {"vfs_active", vfs_mode_str == "active"},
                      {"phase2_ready", true},
                      {"xnvse_installed", xnvse_bridge.IsXnvseInstalled()},
                      {"xnvse_active", xa},
                      {"main_loop_tick", mlt},
                      {"d3d9_hooked", false},
                      {"save_watcher_active", vfs_mode_str == "active"},
                  }},
                 {"reason", std::string(reason)},
             }},
        };
        ipc_client.SendJsonWithPriority(ipc::OutPriority::Ctrl, ipc::SafeDumpJson(ev));
    };
    xnvse_cbs.on_save_event = [&](std::string_view kind, std::string_view path_utf8) {
        if (!ipc_client.IsConnected()) {
            return;
        }
        const nlohmann::json ev = {
            {"v", 2},
            {"kind", "event"},
            {"type", "save.event"},
            {"id", 0},
            {"ok", true},
            {"error", nullptr},
            {"ts_ms", CurrentUnixMs()},
            {"payload",
             {
                 {"event_kind", std::string(kind)},
                 {"path_utf8", std::string(path_utf8)},
                 {"source", "xnvse"},
             }},
        };
        ipc_client.SendJsonWithPriority(ipc::OutPriority::Ctrl, ipc::SafeDumpJson(ev));
    };
    xnvse_cbs.on_drain_game_tick_ipc = [&]() {
        ipc_client.Router().DrainGameTickQueue(250);
    };
    xnvse_cbs.on_budget_event =
        [&](const std::string& plugin_id, std::string_view status, std::string_view detail) {
            if (!ipc_client.IsConnected()) {
                return;
            }
            const nlohmann::json ev = {
                {"v", 2},
                {"kind", "event"},
                {"type", "module.status_changed"},
                {"id", 0},
                {"ok", false},
                {"error", std::string(detail)},
                {"ts_ms", CurrentUnixMs()},
                {"payload",
                 {
                     {"module_id", plugin_id},
                     {"status", std::string(status)},
                     {"seh_code", nullptr},
                     {"dump_path", nullptr},
                     {"detail", std::string(detail)},
                 }},
            };
            ipc_client.SendJsonWithPriority(ipc::OutPriority::Ctrl, ipc::SafeDumpJson(ev));
        };
    xnvse_cbs.on_exit_game = [&]() {
        UnregisterLdrNotificationOutsideDllMain();
        const nlohmann::json bye_v2 = {
            {"v", 2},
            {"kind", "event"},
            {"type", "core.shutdown"},
            {"id", 0},
            {"ok", true},
            {"error", nullptr},
            {"ts_ms", CurrentUnixMs()},
            {"payload", {{"reason", "xnvse_exit_game"}}},
        };
        ipc_client.BeginGracefulShutdown(200, ipc::SafeDumpJson(bye_v2));
        RequestShutdown();
    };
    xnvse_bridge.BindCallbacks(std::move(xnvse_cbs));
    xnvse_bridge.SetPhase2Ready(true);

    const bool heartbeat_enabled = runtime_cfg.IsModuleEnabled("CoreHeartbeat", true);
    uint64_t fallback_ping_handle = 0;
    if (!heartbeat_enabled) {
        fallback_ping_handle = ipc_client.Router().RegisterHandler(
            "MoLo.Core", "Ping", "", IpcDispatchLane::Worker,
            [&ipc_client, runtime_start](std::string_view raw) {
                const auto parsed = ipc::SafeParseJson(raw);
                if (!parsed.has_value() || !parsed->is_object()) {
                    return;
                }
                const nlohmann::json& doc = *parsed;
                if (doc.value("v", 0) != 1 || doc.value("type", "") != "Ping") {
                    return;
                }
                const auto p_it = doc.find("payload");
                if (p_it == doc.end() || !p_it->is_object()) {
                    return;
                }
                const auto nonce_it = p_it->find("nonce");
                const auto sent_it = p_it->find("sent_ts_ms");
                if (nonce_it == p_it->end() || !nonce_it->is_string() || sent_it == p_it->end() ||
                    !sent_it->is_number_unsigned()) {
                    return;
                }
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
                         {"nonce", nonce_it->get<std::string>()},
                         {"sent_ts_ms", sent_it->get<uint64_t>()},
                         {"core_uptime_ms", elapsed_ms},
                     }},
                };
                ipc_client.SendJson(ipc::SafeDumpJson(pong));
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
        ipc_client.SendJson(ipc::SafeDumpJson(hello));

        const nlohmann::json caps_json = {
            {"vfs_active", vfs_mode_str == "active"},
            {"phase2_ready", true},
            {"xnvse_installed", host.xnvse_active},
            {"xnvse_active", host.xnvse_active},
            {"main_loop_tick", false},
            {"d3d9_hooked", false},
            {"save_watcher_active", vfs_mode_str == "active"},
        };
        const nlohmann::json hello_v2 = {
            {"v", 2},
            {"kind", "event"},
            {"type", "core.hello"},
            {"id", 1},
            {"ok", true},
            {"error", nullptr},
            {"ts_ms", CurrentUnixMs()},
            {"payload",
             {
                 {"pid", host.pid},
                 {"core_version", host.core_version},
                 {"edition", host.edition},
                 {"exe_sha256", host.exe_sha256},
                 {"is_laa_4gb", host.is_laa_4gb},
                 {"vfs_mode", vfs_mode_str},
                 {"launch_path", launch_path_str},
                 {"phase1_duration_ms", phase1_duration_ms},
                 {"vfs_rules_count", vfs_rules_count},
                 {"capabilities", caps_json},
                 {"modules", mods},
             }},
        };
        ipc_client.SendJsonWithPriority(ipc::OutPriority::Ctrl, ipc::SafeDumpJson(hello_v2));

        const nlohmann::json caps_changed = {
            {"v", 2},
            {"kind", "event"},
            {"type", "core.capabilities_changed"},
            {"id", 2},
            {"ok", true},
            {"error", nullptr},
            {"ts_ms", CurrentUnixMs()},
            {"payload",
             {
                 {"capabilities", caps_json},
                 {"reason", "phase2_ready"},
             }},
        };
        ipc_client.SendJsonWithPriority(ipc::OutPriority::Ctrl, ipc::SafeDumpJson(caps_changed));
        logger.Log("info", "MoLo.Core", "Sent CoreHello (v1+v2) and phase2_ready over IPC bridge");
    }

    auto emit_vfs_and_saves = [&](uint64_t seq_id) {
        if (!ipc_client.IsConnected()) {
            return;
        }
        const auto vfs_snap = vfs::GetVfsStatusSnapshot();
        nlohmann::json recent = nlohmann::json::array();
        for (const auto& ev : vfs_snap.recent_events) {
            recent.push_back({
                {"ts_ms", ev.ts_ms},
                {"op", ev.op},
                {"path", ev.path},
                {"target", ev.target},
            });
        }
        const nlohmann::json vfs_ev = {
            {"v", 2},
            {"kind", "event"},
            {"type", "vfs.status"},
            {"id", seq_id},
            {"ok", true},
            {"error", nullptr},
            {"ts_ms", CurrentUnixMs()},
            {"payload",
             {
                 {"vfs_mode", vfs_mode_str},
                 {"vfs_hits", vfs_snap.vfs_hits},
                 {"vfs_cow_count", vfs_snap.vfs_cow_count},
                 {"vfs_whiteouts", vfs_snap.vfs_whiteouts},
                 {"vfs_passthrough_count", vfs_snap.vfs_passthrough_count},
                 {"recent_events", recent},
             }},
        };
        ipc_client.SendJsonWithPriority(ipc::OutPriority::Log, ipc::SafeDumpJson(vfs_ev));

        for (const auto& sev : vfs::DrainPendingSaveEvents()) {
            const nlohmann::json save_msg = {
                {"v", 2},
                {"kind", "event"},
                {"type", "save.event"},
                {"id", seq_id},
                {"ok", true},
                {"error", nullptr},
                {"ts_ms", CurrentUnixMs()},
                {"payload",
                 {
                     {"event_kind", sev.event_kind},
                     {"path_utf8", sev.path_utf8},
                     {"source", sev.source},
                 }},
            };
            ipc_client.SendJsonWithPriority(ipc::OutPriority::Ctrl, ipc::SafeDumpJson(save_msg));
        }
    };

    uint64_t vfs_tick_seq = 1;
    emit_vfs_and_saves(vfs_tick_seq++);

    HANDLE shutdown_ev = g_shutdown_event.load(std::memory_order_acquire);
    while (shutdown_ev != nullptr && !g_shutdown_requested.load(std::memory_order_acquire)) {
        const DWORD wait_rc = ::WaitForSingleObject(shutdown_ev, 1000);
        if (wait_rc == WAIT_OBJECT_0 || g_shutdown_requested.load(std::memory_order_acquire)) {
            break;
        }
        emit_vfs_and_saves(vfs_tick_seq++);
    }

    module_host.DetachAll();
    UnregisterLdrNotificationOutsideDllMain();
    if (fallback_ping_handle != 0) {
        (void)ipc_client.Router().UnregisterHandler("MoLo.Core", fallback_ping_handle);
        fallback_ping_handle = 0;
    }
    std::string bye_json;
    if (ipc_client.IsConnected()) {
        const nlohmann::json bye = {
            {"v", 1},
            {"type", "CoreShutdown"},
            {"ts_ms", CurrentUnixMs()},
            {"payload", {{"reason", "process_detach"}}},
        };
        bye_json = ipc::SafeDumpJson(bye);
    }
    ipc_client.BeginGracefulShutdown(200, bye_json);
    ipc_client.Disconnect();
    // CRITICAL #2 fix: clear global CrashMailbox binding BEFORE local UniqueHandles go out of scope!
    SetGlobalCrashMailbox(CrashMailboxBinding{});
}

}  // namespace molo
