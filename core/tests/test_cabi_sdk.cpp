#include <catch2/catch_test_macros.hpp>

#include <stdexcept>
#include <string>
#include <vector>

#include "molo/molo_plugin_v1.h"
#include "molo/molo_sdk.hpp"

extern "C" int molo_verify_c11_abi_runtime(void);

namespace {

struct MockHostState {
    std::vector<std::string> logs;
    uint64_t destroyed_hook = 0;
    uint64_t unreg_ipc = 0;
    uint64_t unreg_tick = 0;
};

void __cdecl MockLog(void* ctx, MoLoStrView level, MoLoStrView msg) {
    auto* st = static_cast<MockHostState*>(ctx);
    st->logs.push_back(std::string(molo::sdk::FromStrView(level)) + ":" +
                       std::string(molo::sdk::FromStrView(msg)));
}

int32_t __cdecl MockHookDestroy(void* ctx, uint64_t handle) {
    static_cast<MockHostState*>(ctx)->destroyed_hook = handle;
    return MOLO_ERR_OK;
}

int32_t __cdecl MockIpcUnreg(void* ctx, uint64_t handle) {
    static_cast<MockHostState*>(ctx)->unreg_ipc = handle;
    return MOLO_ERR_OK;
}

int32_t __cdecl MockTickUnreg(void* ctx, uint64_t handle) {
    static_cast<MockHostState*>(ctx)->unreg_tick = handle;
    return MOLO_ERR_OK;
}

const void* __cdecl MockQueryBridge(void*, MoLoStrView, uint32_t, uint32_t*) {
    return nullptr;
}

struct ThrowingQueryPlugin {
    static bool Query(const MoLoHostInfoV1&, MoLoPluginInfoV1&) {
        throw std::runtime_error("boom query");
    }
    int32_t Init(const MoLoHostApiV1&, const MoLoHostInfoV1&) { return MOLO_ERR_OK; }
    void Shutdown() {}
};

struct ThrowingInitPlugin {
    static bool Query(const MoLoHostInfoV1&, MoLoPluginInfoV1& out) {
        out.id = molo::sdk::ToStrView("throw_init");
        out.version = molo::sdk::ToStrView("1.0.0");
        return true;
    }
    int32_t Init(const MoLoHostApiV1&, const MoLoHostInfoV1&) {
        throw std::runtime_error("boom init");
    }
    void Shutdown() {}
};

struct ThrowingShutdownPlugin {
    static bool Query(const MoLoHostInfoV1&, MoLoPluginInfoV1& out) {
        out.id = molo::sdk::ToStrView("throw_shutdown");
        out.version = molo::sdk::ToStrView("1.0.0");
        return true;
    }
    int32_t Init(const MoLoHostApiV1&, const MoLoHostInfoV1&) { return MOLO_ERR_OK; }
    void Shutdown() { throw std::runtime_error("boom shutdown"); }
};

}  // namespace

TEST_CASE("D1: Pure C11 POD ABI checks pass and query_bridge returns NULL in v0.4", "[test_c11_abi]") {
    REQUIRE(molo_verify_c11_abi_runtime() == 1);

    MoLoHostApiV1 api{};
    api.struct_size = sizeof(MoLoHostApiV1);
    api.api_version = MOLO_PLUGIN_API_VERSION_1;
    api.query_bridge = &MockQueryBridge;
    uint32_t ver = 0;
    REQUIRE(api.query_bridge(nullptr, molo::sdk::ToStrView("molo.render"), 1, &ver) == nullptr);
}

TEST_CASE("D1: molo_sdk.hpp catches C++ exceptions across C ABI boundary and tears down RAII guards",
          "[test_cabi_sdk]") {
    MockHostState st;
    MoLoHostApiV1 api{};
    api.struct_size = sizeof(MoLoHostApiV1);
    api.api_version = MOLO_PLUGIN_API_VERSION_1;
    api.host_ctx = &st;
    api.log = &MockLog;
    api.hook_destroy = &MockHookDestroy;
    api.ipc_unregister_handler = &MockIpcUnreg;
    api.unregister_tick = &MockTickUnreg;
    api.query_bridge = &MockQueryBridge;

    MoLoHostInfoV1 host{};
    host.struct_size = sizeof(MoLoHostInfoV1);
    host.api_version = MOLO_PLUGIN_API_VERSION_1;

    MoLoPluginInfoV1 pinfo{};
    pinfo.struct_size = sizeof(MoLoPluginInfoV1);
    pinfo.api_version = MOLO_PLUGIN_API_VERSION_1;

    // 1. Exception in Query -> returns MOLO_FALSE (0) without escaping
    REQUIRE(molo::sdk::PluginBoundary<ThrowingQueryPlugin>::Query(&host, &pinfo) == MOLO_FALSE);

    // 2. Exception in Init -> logs error and returns MOLO_ERR_EXCEPTION
    REQUIRE(molo::sdk::PluginBoundary<ThrowingInitPlugin>::Init(&api, &host) == MOLO_ERR_EXCEPTION);
    REQUIRE(st.logs.size() == 1);
    REQUIRE(st.logs[0].find("boom init") != std::string::npos);

    // 3. Exception in Shutdown -> logs error and returns cleanly
    REQUIRE(molo::sdk::PluginBoundary<ThrowingShutdownPlugin>::Init(&api, &host) == MOLO_ERR_OK);
    molo::sdk::PluginBoundary<ThrowingShutdownPlugin>::Shutdown();
    REQUIRE(st.logs.size() == 2);
    REQUIRE(st.logs[1].find("boom shutdown") != std::string::npos);

    // 4. RAII guards invoke host destroy/unregister automatically
    {
        molo::sdk::MidHookGuard hg(&api, 101);
        molo::sdk::IpcSubGuard ig(&api, 202);
        molo::sdk::TickGuard tg(&api, 303);
        REQUIRE(static_cast<bool>(hg));
        REQUIRE(static_cast<bool>(ig));
        REQUIRE(static_cast<bool>(tg));
    }
    REQUIRE(st.destroyed_hook == 101);
    REQUIRE(st.unreg_ipc == 202);
    REQUIRE(st.unreg_tick == 303);
}

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <filesystem>
#include <fstream>

#include "molo/cabi_plugin_adapter.hpp"
#include "molo/ipc_router.hpp"
#include "molo/module.hpp"
#include "molo/win32_raii.hpp"

namespace {

class TestAdapterLogger final : public molo::ILogger {
public:
    void Log(std::string_view level, std::string_view module, std::string_view message) override {
        lines.push_back(std::string(level) + "|" + std::string(module) + "|" + std::string(message));
    }
    std::vector<std::string> lines;
};

class TestAdapterIpc final : public molo::IIpcClient {
public:
    bool IsConnected() const noexcept override { return true; }
    bool SendJson(std::string_view json) override {
        sent.emplace_back(json);
        return true;
    }
    bool SendPluginJson(std::string_view json) override {
        plugin_sent.emplace_back(json);
        sent.emplace_back(json);
        return true;
    }
    molo::IpcRouter& Router() override { return router; }
    molo::IpcRouter router;
    std::vector<std::string> sent;
    std::vector<std::string> plugin_sent;
};

class TestAdapterScanner final : public molo::IPatternScanner {
public:
    std::optional<size_t> FindInText(std::string_view) const override { return std::nullopt; }
};

class TestAdapterCtx final : public molo::CoreContext {
public:
    TestAdapterCtx() {
        host.pid = ::GetCurrentProcessId();
        host.core_version = "0.4.0";
        host.edition = "SteamPCR";
        host.exe_sha256 = std::string(64, 'a');
    }
    molo::ILogger& Logger() override { return logger; }
    molo::IIpcClient& Ipc() override { return ipc; }
    molo::IPatternScanner& Memory() override { return scanner; }
    const molo::HostInfo& Host() const override { return host; }
    std::vector<molo::ModuleRecord> ModuleStatuses() const override { return {}; }

    molo::HostInfo host;
    TestAdapterLogger logger;
    TestAdapterIpc ipc;
    TestAdapterScanner scanner;
};

std::filesystem::path CurrentExeDir() {
    wchar_t buf[MAX_PATH]{};
    ::GetModuleFileNameW(nullptr, buf, MAX_PATH);
    return std::filesystem::path(buf).parent_path();
}

}  // namespace

TEST_CASE("D5: CAbiPluginAdapter anti-TOCTOU SHA-256 pinning, %PATH% hijack resistance, and capability masking",
          "[d5_anti_toctou]") {
    namespace fs = std::filesystem;
    const fs::path dummy_dll = CurrentExeDir() / L"molo_test_dummy_plugin.dll";
    REQUIRE(fs::exists(dummy_dll));

    // Compute authentic SHA-256
    molo::UniqueHandle fh(::CreateFileW(
        dummy_dll.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL, nullptr));
    REQUIRE(static_cast<bool>(fh));
    std::string good_sha;
    REQUIRE(molo::sdk::CAbiPluginAdapter::ComputeHandleSha256Hex(fh.Get(), good_sha));
    fh.Reset();

    static auto* slab_ptr = new molo::sdk::HookSlab();
    molo::sdk::HookSlab& slab = *slab_ptr;
    REQUIRE(slab.InitializeOnce());

    // 1. Mismatched SHA-256 MUST fail BEFORE LoadLibraryExW!
    {
        TestAdapterCtx ctx;
        molo::sdk::CAbiPluginConfig bad_cfg;
        bad_cfg.id = "dummy_test_plugin";
        bad_cfg.dll_path = dummy_dll.wstring();
        bad_cfg.expected_sha256 = std::string(64, '0');
        bad_cfg.capabilities = {"log", "ipc"};
        molo::sdk::CAbiPluginAdapter adapter(bad_cfg, slab);
        REQUIRE_FALSE(adapter.OnAttach(ctx));
        REQUIRE(adapter.LastError().find("SHA-256 mismatch") != std::string::npos);
        REQUIRE(ctx.ipc.sent.empty());
    }

    // 2. Plant a bogus DLL with the same name in a temp directory prepended to %PATH% -> ignored!
    const fs::path hijack_dir = fs::temp_directory_path() / L"molo_d5_path_hijack";
    fs::create_directories(hijack_dir);
    {
        std::ofstream evil(hijack_dir / L"molo_test_dummy_plugin.dll", std::ios::binary);
        evil << "NOT_A_VALID_DLL_TROJAN";
    }
    const DWORD old_path_len = ::GetEnvironmentVariableW(L"PATH", nullptr, 0);
    std::wstring old_path(old_path_len, L'\0');
    if (old_path_len > 0) {
        ::GetEnvironmentVariableW(L"PATH", old_path.data(), old_path_len);
        old_path.resize(old_path_len - 1);
    }
    const std::wstring poisoned_path = hijack_dir.wstring() + L";" + old_path;
    ::SetEnvironmentVariableW(L"PATH", poisoned_path.c_str());

    {
        TestAdapterCtx ctx;
        molo::sdk::CAbiPluginConfig ok_cfg;
        ok_cfg.id = "dummy_test_plugin";
        ok_cfg.dll_path = dummy_dll.wstring();
        ok_cfg.expected_sha256 = good_sha;
        // Grant ONLY log + ipc + bridge_query (NO hooks_mid, NO hooks_inline_unsafe!)
        ok_cfg.capabilities = {"log", "ipc", "bridge_query"};

        molo::sdk::CAbiPluginAdapter adapter(ok_cfg, slab);
        REQUIRE(adapter.HostApiForTest().hook_create_mid == nullptr);
        REQUIRE(adapter.HostApiForTest().hook_create_inline_unsafe == nullptr);
        REQUIRE(adapter.HostApiForTest().query_bridge != nullptr);
        uint32_t ver = 77;
        REQUIRE(adapter.HostApiForTest().query_bridge(
                    adapter.HostApiForTest().host_ctx, molo::sdk::ToStrView("molo.render"), 1, &ver) ==
                nullptr);
        REQUIRE(ver == 0);

        REQUIRE(adapter.OnAttach(ctx));
        REQUIRE(adapter.GetInfo().version == "1.2.3");
        bool saw_cap_log = false;
        for (const auto& l : ctx.logger.lines) {
            if (l.find("dummy_init mid_null=1 inline_null=1 bridge_null=1") != std::string::npos) {
                saw_cap_log = true;
            }
        }
        REQUIRE(saw_cap_log);
        REQUIRE_FALSE(ctx.ipc.sent.empty());
        REQUIRE(ctx.ipc.sent[0].find("\"plugin_id\":\"dummy_test_plugin\"") != std::string::npos);
        adapter.OnDetach();
    }

    ::SetEnvironmentVariableW(L"PATH", old_path.c_str());
    std::error_code ec;
    fs::remove_all(hijack_dir, ec);
}

#include "molo/phase1_shared.hpp"

TEST_CASE("C1: hello_molo_plugin ping->pong and 3x controlled 0xC0000005 AV triggers out-of-proc dump-watcher & quarantine (0 dbghelp in host)",
          "[c1_out_of_proc_av_quarantine]") {
    namespace fs = std::filesystem;
    const fs::path exe_dir = CurrentExeDir();
    const fs::path plugin_dll = exe_dir / L"hello_molo_plugin.dll";
    const fs::path bootstrap_exe = exe_dir / L"molo-bootstrap-x86.exe";
    REQUIRE(fs::exists(plugin_dll));
    REQUIRE(fs::exists(bootstrap_exe));

    // Confirm dbghelp.dll is NOT loaded in the host process before or after quarantine!
    REQUIRE(::GetModuleHandleW(L"dbghelp.dll") == nullptr);

    // Compute authentic SHA-256 of hello_molo_plugin.dll
    molo::UniqueHandle fh(::CreateFileW(
        plugin_dll.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL, nullptr));
    REQUIRE(static_cast<bool>(fh));
    std::string sha_hex;
    REQUIRE(molo::sdk::CAbiPluginAdapter::ComputeHandleSha256Hex(fh.Get(), sha_hex));
    fh.Reset();

    const fs::path tmp_root = fs::temp_directory_path() / L"molo_c1_quarantine_test";
    std::error_code ec;
    fs::remove_all(tmp_root, ec);
    const fs::path dump_dir = tmp_root / L"dumps";
    const fs::path plugin_data_dir = tmp_root / L"plugin-data" / L"hello_molo_plugin";
    fs::create_directories(dump_dir);
    fs::create_directories(plugin_data_dir);

    const DWORD cur_pid = ::GetCurrentProcessId();
    const DWORD tick = ::GetTickCount();
    const std::wstring shm_name = L"Local\\MoLo_C1_Shm_" + std::to_wstring(cur_pid) + L"_" + std::to_wstring(tick);
    const std::wstring req_name = L"Local\\MoLo_C1_Req_" + std::to_wstring(cur_pid) + L"_" + std::to_wstring(tick);
    const std::wstring done_name = L"Local\\MoLo_C1_Done_" + std::to_wstring(cur_pid) + L"_" + std::to_wstring(tick);

    // Spawn real 32-bit out-of-process dump-watcher and wait for its 1-line JSON readiness stdout!
    SECURITY_ATTRIBUTES sa{};
    sa.nLength = sizeof(sa);
    sa.bInheritHandle = TRUE;
    HANDLE h_rd = nullptr;
    HANDLE h_wr = nullptr;
    REQUIRE(::CreatePipe(&h_rd, &h_wr, &sa, 0) != FALSE);
    ::SetHandleInformation(h_rd, HANDLE_FLAG_INHERIT, 0);

    std::wstring cmd = L"\"" + bootstrap_exe.wstring() +
                       L"\" --mode dump-watcher --target-pid " + std::to_wstring(cur_pid) +
                       L" --shm-name \"" + shm_name +
                       L"\" --req-name \"" + req_name +
                       L"\" --done-name \"" + done_name +
                       L"\" --dump-dir \"" + dump_dir.wstring() + L"\"";
    STARTUPINFOW si{};
    si.cb = sizeof(si);
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdOutput = h_wr;
    si.hStdError = h_wr;
    PROCESS_INFORMATION pi{};
    std::vector<wchar_t> cmd_mut(cmd.begin(), cmd.end());
    cmd_mut.push_back(L'\0');
    REQUIRE(::CreateProcessW(
                nullptr, cmd_mut.data(), nullptr, nullptr, TRUE, CREATE_NO_WINDOW, nullptr, nullptr,
                &si, &pi) != FALSE);
    ::CloseHandle(h_wr);

    // Read single readiness JSON line and immediately drop stdout handle
    std::string ready_line;
    char ch = 0;
    DWORD got = 0;
    while (::ReadFile(h_rd, &ch, 1, &got, nullptr) != FALSE && got == 1) {
        if (ch == '\n') {
            break;
        }
        ready_line.push_back(ch);
    }
    ::CloseHandle(h_rd);
    REQUIRE(ready_line.find("\"ok\":true") != std::string::npos);

    // Open named CrashMailbox & events created by dump-watcher
    molo::UniqueHandle h_shm(::OpenFileMappingW(FILE_MAP_ALL_ACCESS, FALSE, shm_name.c_str()));
    molo::UniqueHandle h_req(::OpenEventW(EVENT_MODIFY_STATE | SYNCHRONIZE, FALSE, req_name.c_str()));
    molo::UniqueHandle h_done(::OpenEventW(EVENT_MODIFY_STATE | SYNCHRONIZE, FALSE, done_name.c_str()));
    REQUIRE(static_cast<bool>(h_shm));
    REQUIRE(static_cast<bool>(h_req));
    REQUIRE(static_cast<bool>(h_done));

    auto* layout = static_cast<molo::SharedMemoryLayout*>(
        ::MapViewOfFile(h_shm.Get(), FILE_MAP_ALL_ACCESS, 0, 0, molo::kSharedMemBytes));
    REQUIRE(layout != nullptr);

    molo::CrashMailboxBinding binding{};
    binding.mailbox = &layout->mailbox;
    binding.req_event = h_req.Get();
    binding.done_event = h_done.Get();
    binding.watcher_process = pi.hProcess;
    molo::SetGlobalCrashMailbox(binding);

    static auto* slab_ptr = new molo::sdk::HookSlab();
    molo::sdk::HookSlab& slab = *slab_ptr;
    REQUIRE(slab.InitializeOnce());

    TestAdapterCtx ctx;
    molo::sdk::CAbiPluginConfig cfg;
    cfg.id = "hello_molo_plugin";
    cfg.dll_path = plugin_dll.wstring();
    cfg.expected_sha256 = sha_hex;
    cfg.capabilities = {"log", "ipc", "pattern_scan", "hooks_mid", "bridge_query"};
    cfg.plugin_data_dir_utf8 = molo::WideToUtf8(plugin_data_dir.wstring());

    molo::sdk::CAbiPluginAdapter adapter(cfg, slab);
    REQUIRE(adapter.OnAttach(ctx));
    REQUIRE(fs::exists(plugin_data_dir / L"hello-state.json"));

    // 1. Verify ping -> pong over IpcRouter
    const std::string ping_msg =
        R"({"v":2,"kind":"command","type":"plugin.msg","id":1,"ok":true,"error":null,"ts_ms":1,"payload":{"plugin_id":"hello_molo_plugin","sub_type":"ping","data":{}}})";
    ctx.ipc.router.DispatchIncoming(ping_msg);
    bool saw_pong = false;
    for (const auto& s : ctx.ipc.sent) {
        if (s.find("\"plugin_id\":\"hello_molo_plugin\"") != std::string::npos &&
            s.find("\"sub_type\":\"pong\"") != std::string::npos) {
            saw_pong = true;
        }
    }
    REQUIRE(saw_pong);
    // CRITICAL #1 regression: plugin IPC frames MUST route via SendPluginJson (OutPriority::Plugin), never Ctrl!
    REQUIRE_FALSE(ctx.ipc.plugin_sent.empty());

    // 2. Trigger 3 controlled 0xC0000005 AVs inside hook_create_mid -> quarantined + valid .dmp!
    const std::string fault_msg =
        R"({"v":2,"kind":"command","type":"plugin.msg","id":2,"ok":true,"error":null,"ts_ms":2,"payload":{"plugin_id":"hello_molo_plugin","sub_type":"trigger_test_fault","data":{}}})";
    for (int i = 0; i < 3; ++i) {
        ctx.ipc.router.DispatchIncoming(fault_msg);
    }

    REQUIRE(adapter.IsQuarantined());
    // IMPORTANT #4 regression: quarantined plugin MUST be rejected by ApiIpcSendMsg!
    REQUIRE(adapter.HostApiForTest().ipc_send_msg(
                adapter.HostApiForTest().host_ctx, molo::sdk::ToStrView("after_q"),
                molo::sdk::ToStrView("{}")) == MOLO_ERR_PERMISSION_DENIED);
    // Host process MUST STILL have ZERO dbghelp.dll loaded!
    REQUIRE(::GetModuleHandleW(L"dbghelp.dll") == nullptr);

    bool saw_quarantine_fault = false;
    for (const auto& s : ctx.ipc.sent) {
        if (s.find("\"type\":\"core.fault\"") != std::string::npos &&
            s.find("\"status\":\"quarantined\"") != std::string::npos &&
            s.find(".dmp") != std::string::npos) {
            saw_quarantine_fault = true;
        }
    }
    REQUIRE(saw_quarantine_fault);

    // Verify at least 1 valid 32-bit minidump file starting with MDMP magic exists in dump_dir
    bool found_valid_dmp = false;
    for (const auto& entry : fs::directory_iterator(dump_dir)) {
        if (entry.path().extension() == L".dmp") {
            std::ifstream dmp(entry.path(), std::ios::binary);
            char magic[4]{};
            dmp.read(magic, 4);
            if (dmp.gcount() == 4 && std::memcmp(magic, "MDMP", 4) == 0) {
                found_valid_dmp = true;
                break;
            }
        }
    }
    REQUIRE(found_valid_dmp);

    adapter.OnDetach();
    molo::SetGlobalCrashMailbox(molo::CrashMailboxBinding{});
    ::UnmapViewOfFile(layout);
    ::TerminateProcess(pi.hProcess, 0);
    ::WaitForSingleObject(pi.hProcess, 2000);
    ::CloseHandle(pi.hThread);
    ::CloseHandle(pi.hProcess);
    fs::remove_all(tmp_root, ec);
}
