#include "molo/cabi_plugin_adapter.hpp"

#include <bcrypt.h>
#include <malloc.h>

#include <algorithm>
#include <cctype>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <nlohmann/json.hpp>

#include "molo/ipc_framing.hpp"
#include "molo/ipc_router.hpp"
#include "molo/phase1_shared.hpp"
#include "molo/tls_guard.hpp"
#include "molo/win32_raii.hpp"
#include "molo/xnvse_bridge.hpp"

namespace molo::sdk {

namespace {

uint64_t NowUnixMs() noexcept {
    const auto now = std::chrono::system_clock::now().time_since_epoch();
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::milliseconds>(now).count());
}

uint32_t EditionToCode(std::string_view edition) noexcept {
    if (edition == "SteamPCR") {
        return MOLO_EDITION_STEAM_PCR;
    }
    if (edition == "SteamWW") {
        return MOLO_EDITION_STEAM_WW;
    }
    if (edition == "GOG") {
        return MOLO_EDITION_GOG;
    }
    if (edition == "Epic") {
        return MOLO_EDITION_EPIC;
    }
    return MOLO_EDITION_UNKNOWN;
}

bool EqualsIgnoreCaseHex(std::string_view a, std::string_view b) noexcept {
    if (a.size() != b.size() || a.size() != 64) {
        return false;
    }
    unsigned char diff = 0;
    for (size_t i = 0; i < a.size(); ++i) {
        const unsigned char ca = static_cast<unsigned char>(std::tolower(static_cast<unsigned char>(a[i])));
        const unsigned char cb = static_cast<unsigned char>(std::tolower(static_cast<unsigned char>(b[i])));
        diff |= static_cast<unsigned char>(ca ^ cb);
    }
    return diff == 0;
}

std::string FormatSehCode(uint32_t code) {
    char buf[16]{};
    std::snprintf(buf, sizeof(buf), "0x%08X", code);
    return std::string(buf);
}

int AdapterSehFilterPod(
    EXCEPTION_POINTERS* ep,
    const char* module_id,
    uint32_t* out_code,
    uint64_t* out_seq,
    bool* out_claimed) noexcept {
    if (out_code != nullptr) {
        *out_code = (ep != nullptr && ep->ExceptionRecord != nullptr)
                        ? ep->ExceptionRecord->ExceptionCode
                        : 0U;
    }
    if (out_seq != nullptr) {
        *out_seq = 0;
    }
    if (out_claimed != nullptr) {
        *out_claimed = false;
    }
    if (ep == nullptr || ep->ExceptionRecord == nullptr || ep->ContextRecord == nullptr) {
        return EXCEPTION_EXECUTE_HANDLER;
    }
    const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
    if (binding == nullptr || binding->mailbox == nullptr) {
        return EXCEPTION_EXECUTE_HANDLER;
    }
    CrashMailbox* mb = binding->mailbox;
    if (!TryClaimCrashMailbox(mb)) {
        return EXCEPTION_EXECUTE_HANDLER;
    }

    mb->faulting_tid = ::GetCurrentThreadId();
    std::memset(mb->module_id, 0, sizeof(mb->module_id));
    if (module_id != nullptr) {
        const size_t n = std::min<size_t>(std::strlen(module_id), sizeof(mb->module_id) - 1);
        std::memcpy(mb->module_id, module_id, n);
    }
    const EXCEPTION_RECORD& er = *ep->ExceptionRecord;
    mb->exception_code = er.ExceptionCode;
    mb->er.ExceptionCode = er.ExceptionCode;
    mb->er.ExceptionFlags = er.ExceptionFlags;
    mb->er.ExceptionRecord = 0;
    mb->er.ExceptionAddress =
        static_cast<uint32_t>(reinterpret_cast<uintptr_t>(er.ExceptionAddress));
    const uint32_t np = std::min<uint32_t>(er.NumberParameters, 15U);
    mb->er.NumberParameters = np;
    for (uint32_t i = 0; i < np; ++i) {
        mb->er.ExceptionInformation[i] = static_cast<uint32_t>(er.ExceptionInformation[i]);
    }
    mb->ctx = *ep->ContextRecord;

    const uint64_t my_seq = mb->seq.fetch_add(1, std::memory_order_acq_rel) + 1;
    mb->state.store(static_cast<uint32_t>(CrashState::Pending), std::memory_order_release);
    if (out_seq != nullptr) {
        *out_seq = my_seq;
    }
    if (out_claimed != nullptr) {
        *out_claimed = true;
    }
    return EXCEPTION_EXECUTE_HANDLER;
}

bool SehCallQueryPod(
    MoLoPluginQueryFn fn,
    const MoLoHostInfoV1* host,
    MoLoPluginInfoV1* out_info,
    const char* module_id,
    MoLoBool* out_res,
    uint32_t* out_seh) noexcept {
    uint32_t code = 0;
    uint64_t seq = 0;
    bool claimed = false;
    __try {
        *out_res = fn(host, out_info);
        return true;
    } __except (AdapterSehFilterPod(GetExceptionInformation(), module_id, &code, &seq, &claimed)) {
        if (code == EXCEPTION_STACK_OVERFLOW && ::_resetstkoflw() == 0) {
            ::TerminateProcess(::GetCurrentProcess(), code);
        }
        if (claimed) {
            const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
            if (binding != nullptr && binding->req_event != nullptr) {
                ::SetEvent(binding->req_event);
                (void)WaitForCrashDumpCompletion(binding, seq, 3000);
            }
        }
        *out_seh = code;
        return false;
    }
}

bool SehCallInitPod(
    MoLoPluginInitFn fn,
    const MoLoHostApiV1* api,
    const MoLoHostInfoV1* host,
    const char* module_id,
    int32_t* out_rc,
    uint32_t* out_seh) noexcept {
    uint32_t code = 0;
    uint64_t seq = 0;
    bool claimed = false;
    __try {
        *out_rc = fn(api, host);
        return true;
    } __except (AdapterSehFilterPod(GetExceptionInformation(), module_id, &code, &seq, &claimed)) {
        if (code == EXCEPTION_STACK_OVERFLOW && ::_resetstkoflw() == 0) {
            ::TerminateProcess(::GetCurrentProcess(), code);
        }
        if (claimed) {
            const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
            if (binding != nullptr && binding->req_event != nullptr) {
                ::SetEvent(binding->req_event);
                (void)WaitForCrashDumpCompletion(binding, seq, 3000);
            }
        }
        *out_seh = code;
        return false;
    }
}

bool SehCallShutdownPod(
    MoLoPluginShutdownFn fn,
    const char* module_id,
    uint32_t* out_seh) noexcept {
    uint32_t code = 0;
    uint64_t seq = 0;
    bool claimed = false;
    __try {
        fn();
        return true;
    } __except (AdapterSehFilterPod(GetExceptionInformation(), module_id, &code, &seq, &claimed)) {
        if (code == EXCEPTION_STACK_OVERFLOW && ::_resetstkoflw() == 0) {
            ::TerminateProcess(::GetCurrentProcess(), code);
        }
        if (claimed) {
            const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
            if (binding != nullptr && binding->req_event != nullptr) {
                ::SetEvent(binding->req_event);
                (void)WaitForCrashDumpCompletion(binding, seq, 3000);
            }
        }
        *out_seh = code;
        return false;
    }
}

bool SehCallIpcMsgPod(
    MoLoIpcMsgFn fn,
    MoLoStrView sub_type,
    MoLoStrView json_payload,
    void* user_data,
    const char* module_id,
    uint32_t* out_seh) noexcept {
    uint32_t code = 0;
    uint64_t seq = 0;
    bool claimed = false;
    __try {
        fn(sub_type, json_payload, user_data);
        return true;
    } __except (AdapterSehFilterPod(GetExceptionInformation(), module_id, &code, &seq, &claimed)) {
        if (code == EXCEPTION_STACK_OVERFLOW && ::_resetstkoflw() == 0) {
            ::TerminateProcess(::GetCurrentProcess(), code);
        }
        if (claimed) {
            const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
            if (binding != nullptr && binding->req_event != nullptr) {
                ::SetEvent(binding->req_event);
                (void)WaitForCrashDumpCompletion(binding, seq, 3000);
            }
        }
        *out_seh = code;
        return false;
    }
}

}  // namespace

CAbiPluginAdapter::CAbiPluginAdapter(
    CAbiPluginConfig cfg,
    HookSlab& hook_slab,
    XnvseQueryFn xnvse_query_fn)
    : cfg_(std::move(cfg)),
      hook_slab_(hook_slab),
      xnvse_query_fn_(std::move(xnvse_query_fn)) {
    cfg_.tick_budget_us = std::clamp<uint32_t>(cfg_.tick_budget_us, 1U, 1000U);
    cfg_.ipc_rate_limit_per_sec = std::clamp<uint32_t>(cfg_.ipc_rate_limit_per_sec, 1U, 60U);
    for (const auto& c : cfg_.capabilities) {
        caps_.insert(c);
    }
    hook_owner_.plugin_id = cfg_.id;
    hook_owner_.priority = cfg_.priority;
    hook_owner_.on_quarantine = [this](const std::string&, uint32_t seh_code, const std::string& detail) {
        faulted_ = true;
        hook_slab_.QuarantineOwnerNonBlocking(&hook_owner_);
        xnvse::XnvseBridgeState::Global().Ticks().QuarantineOwnerNonBlocking(&hook_owner_);
        EmitCoreFault("quarantined", seh_code, detail);
    };
    BuildHostApi();
}

CAbiPluginAdapter::~CAbiPluginAdapter() {
    OnDetach();
}

ModuleInfo CAbiPluginAdapter::GetInfo() const {
    return ModuleInfo{cfg_.id, plugin_version_};
}

bool CAbiPluginAdapter::HasCapability(std::string_view cap) const noexcept {
    return caps_.find(std::string(cap)) != caps_.end();
}

void CAbiPluginAdapter::BuildHostApi() {
    host_api_ = MoLoHostApiV1{};
    host_api_.struct_size = sizeof(MoLoHostApiV1);
    host_api_.api_version = MOLO_PLUGIN_API_VERSION_1;
    host_api_.host_ctx = this;

    if (HasCapability("log")) {
        host_api_.log = &ApiLog;
    }
    if (HasCapability("pattern_scan")) {
        host_api_.pattern_find_in_text = &ApiPatternFindInText;
    }
    if (HasCapability("ipc")) {
        host_api_.ipc_send_msg = &ApiIpcSendMsg;
        host_api_.ipc_register_handler = &ApiIpcRegisterHandler;
        host_api_.ipc_unregister_handler = &ApiIpcUnregisterHandler;
    }
    if (HasCapability("main_loop_tick")) {
        host_api_.register_tick = &ApiRegisterTick;
        host_api_.unregister_tick = &ApiUnregisterTick;
        host_api_.schedule_main_thread = &ApiScheduleMainThread;
    }
    host_api_.register_capability_listener = &ApiRegisterCapabilityListener;
    if (HasCapability("hooks_mid")) {
        host_api_.hook_create_mid = &ApiHookCreateMid;
        host_api_.hook_enable = &ApiHookEnable;
        host_api_.hook_destroy = &ApiHookDestroy;
    }
    if (HasCapability("hooks_inline_unsafe")) {
        host_api_.hook_create_inline_unsafe = &ApiHookCreateInlineUnsafe;
        host_api_.hook_enable = &ApiHookEnable;
        host_api_.hook_destroy = &ApiHookDestroy;
    }
    if (HasCapability("bridge_query")) {
        host_api_.query_bridge = &ApiQueryBridge;
    }
    if (HasCapability("xnvse_bridge")) {
        host_api_.xnvse_query_interface = &ApiXnvseQueryInterface;
    }
}

bool CAbiPluginAdapter::ComputeHandleSha256Hex(HANDLE file_handle, std::string& out_hex) {
    if (file_handle == nullptr || file_handle == INVALID_HANDLE_VALUE) {
        return false;
    }
    LARGE_INTEGER zero{};
    if (::SetFilePointerEx(file_handle, zero, nullptr, FILE_BEGIN) == FALSE) {
        return false;
    }

    BCRYPT_ALG_HANDLE alg = nullptr;
    if (::BCryptOpenAlgorithmProvider(&alg, BCRYPT_SHA256_ALGORITHM, nullptr, 0) != 0) {
        return false;
    }
    BCRYPT_HASH_HANDLE hash = nullptr;
    bool ok = false;
    if (::BCryptCreateHash(alg, &hash, nullptr, 0, nullptr, 0, 0) == 0) {
        ok = true;
        unsigned char chunk[65536]{};
        DWORD read_bytes = 0;
        while (::ReadFile(file_handle, chunk, sizeof(chunk), &read_bytes, nullptr) != FALSE &&
               read_bytes > 0) {
            if (::BCryptHashData(hash, chunk, read_bytes, 0) != 0) {
                ok = false;
                break;
            }
        }
        unsigned char digest[32]{};
        if (ok && ::BCryptFinishHash(hash, digest, sizeof(digest), 0) == 0) {
            static constexpr char kHex[] = "0123456789abcdef";
            out_hex.assign(64, '0');
            for (size_t i = 0; i < 32; ++i) {
                out_hex[i * 2] = kHex[(digest[i] >> 4) & 0xF];
                out_hex[i * 2 + 1] = kHex[digest[i] & 0xF];
            }
        } else {
            ok = false;
        }
        ::BCryptDestroyHash(hash);
    }
    ::BCryptCloseAlgorithmProvider(alg, 0);
    return ok;
}

void CAbiPluginAdapter::EmitCoreFault(
    std::string_view status,
    uint32_t seh_code,
    std::string_view detail) {
    if (ctx_ == nullptr) {
        return;
    }
    std::string dump_path;
    const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
    if (binding != nullptr && binding->mailbox != nullptr &&
        binding->mailbox->dump_path_utf8[0] != '\0') {
        dump_path.assign(binding->mailbox->dump_path_utf8);
    }

    const nlohmann::json ev = {
        {"v", 2},
        {"kind", "event"},
        {"type", "core.fault"},
        {"id", 0},
        {"ok", false},
        {"error", std::string(detail)},
        {"ts_ms", NowUnixMs()},
        {"payload",
         {
             {"module_id", cfg_.id},
             {"status", std::string(status)},
             {"seh_code", seh_code != 0 ? nlohmann::json(FormatSehCode(seh_code)) : nlohmann::json(nullptr)},
             {"dump_path", dump_path.empty() ? nlohmann::json(nullptr) : nlohmann::json(dump_path)},
             {"detail", std::string(detail)},
         }},
    };
    ctx_->Ipc().SendJson(ipc::SafeDumpJson(ev));
    ctx_->Logger().Log(
        "error", cfg_.id,
        "Plugin fault (" + std::string(status) + "): " + std::string(detail));
}

bool CAbiPluginAdapter::ConsumeIpcRateToken() {
    std::lock_guard<std::mutex> lock(rate_mu_);
    const auto now = std::chrono::steady_clock::now();
    if (rate_window_count_ == 0 ||
        std::chrono::duration_cast<std::chrono::milliseconds>(now - rate_window_start_).count() >=
            1000) {
        rate_window_start_ = now;
        rate_window_count_ = 1;
        return true;
    }
    if (rate_window_count_ >= cfg_.ipc_rate_limit_per_sec) {
        return false;
    }
    rate_window_count_ += 1;
    return true;
}

bool CAbiPluginAdapter::OnAttach(CoreContext& ctx) {
    ctx_ = &ctx;
    last_error_.clear();

    // Anti-TOCTOU: open DLL with FILE_SHARE_READ ONLY (prevents concurrent write tamper until LoadLibraryExW finishes!)
    UniqueHandle dll_file(::CreateFileW(
        cfg_.dll_path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING,
        FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!dll_file) {
        last_error_ = "Failed to open plugin DLL with FILE_SHARE_READ";
        return false;
    }

    // Resolve canonical final path from the open handle (blocks symlink swap!)
    wchar_t final_buf[1024]{};
    const DWORD final_len =
        ::GetFinalPathNameByHandleW(dll_file.Get(), final_buf, 1024, FILE_NAME_NORMALIZED);
    if (final_len == 0 || final_len >= 1024) {
        last_error_ = "GetFinalPathNameByHandleW failed for plugin DLL";
        return false;
    }
    std::wstring final_path(final_buf, final_len);

    // Compute SHA-256 directly from the held handle and verify against manifest pin BEFORE LoadLibraryExW!
    std::string actual_sha;
    if (!ComputeHandleSha256Hex(dll_file.Get(), actual_sha)) {
        last_error_ = "Failed to compute SHA-256 of plugin DLL";
        return false;
    }
    if (!EqualsIgnoreCaseHex(actual_sha, cfg_.expected_sha256)) {
        last_error_ = "SHA-256 mismatch (anti-TOCTOU rejected before LoadLibraryExW)";
        ctx.Logger().Log("error", cfg_.id, last_error_);
        return false;
    }

    // Load strictly from the verified final path with safe search flags (ignores %PATH% hijacking!)
    HMODULE mod = ::LoadLibraryExW(
        final_path.c_str(), nullptr,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
    dll_file.Reset();  // Safe to release FILE_SHARE_READ now that Windows image section is mapped
    if (mod == nullptr) {
        last_error_ = "LoadLibraryExW failed with error " + std::to_string(::GetLastError());
        return false;
    }
    dll_module_ = mod;

    fn_query_ = reinterpret_cast<MoLoPluginQueryFn>(::GetProcAddress(mod, "MoLoPlugin_Query"));
    fn_init_ = reinterpret_cast<MoLoPluginInitFn>(::GetProcAddress(mod, "MoLoPlugin_Init"));
    fn_shutdown_ =
        reinterpret_cast<MoLoPluginShutdownFn>(::GetProcAddress(mod, "MoLoPlugin_Shutdown"));
    if (fn_query_ == nullptr || fn_init_ == nullptr || fn_shutdown_ == nullptr) {
        last_error_ = "Plugin DLL missing required MoLoPlugin_{Query,Init,Shutdown} exports";
        return false;
    }

    const HostInfo& hi = ctx.Host();
    MoLoHostInfoV1 host_info{};
    host_info.struct_size = sizeof(MoLoHostInfoV1);
    host_info.api_version = MOLO_PLUGIN_API_VERSION_1;
    host_info.core_version = MoLoStrView{hi.core_version.data(), static_cast<uint32_t>(hi.core_version.size())};
    host_info.profile_id_utf8 =
        MoLoStrView{cfg_.profile_id_utf8.data(), static_cast<uint32_t>(cfg_.profile_id_utf8.size())};
    host_info.plugin_install_dir_utf8 = MoLoStrView{
        cfg_.plugin_install_dir_utf8.data(),
        static_cast<uint32_t>(cfg_.plugin_install_dir_utf8.size())};
    host_info.plugin_data_dir_utf8 = MoLoStrView{
        cfg_.plugin_data_dir_utf8.data(), static_cast<uint32_t>(cfg_.plugin_data_dir_utf8.size())};
    host_info.game_dir_utf8 =
        MoLoStrView{cfg_.game_dir_utf8.data(), static_cast<uint32_t>(cfg_.game_dir_utf8.size())};
    host_info.docs_dir_utf8 =
        MoLoStrView{cfg_.docs_dir_utf8.data(), static_cast<uint32_t>(cfg_.docs_dir_utf8.size())};
    host_info.edition = EditionToCode(hi.edition);
    host_info.exe_sha256 =
        MoLoStrView{hi.exe_sha256.data(), static_cast<uint32_t>(hi.exe_sha256.size())};
    host_info.pid = hi.pid;
    host_info.is_laa_4gb = hi.is_laa_4gb ? MOLO_TRUE : MOLO_FALSE;
    host_info.xnvse_active =
        (hi.xnvse_active || xnvse::XnvseBridgeState::Global().IsXnvseActive()) ? MOLO_TRUE : MOLO_FALSE;
    host_info.main_loop_tick =
        xnvse::XnvseBridgeState::Global().IsMainLoopTickActive() ? MOLO_TRUE : MOLO_FALSE;
    host_info.reserved0 = 0;

    MoLoPluginInfoV1 pinfo{};
    pinfo.struct_size = sizeof(MoLoPluginInfoV1);
    pinfo.api_version = MOLO_PLUGIN_API_VERSION_1;

    MoLoBool query_ok = MOLO_FALSE;
    uint32_t seh_code = 0;
    if (!SehCallQueryPod(fn_query_, &host_info, &pinfo, cfg_.id.c_str(), &query_ok, &seh_code)) {
        faulted_ = true;
        last_error_ = "SEH fault in MoLoPlugin_Query: " + FormatSehCode(seh_code);
        EmitCoreFault("failed", seh_code, last_error_);
        return false;  // ZERO FreeLibrary on fault!
    }
    if (query_ok == MOLO_FALSE) {
        last_error_ = "MoLoPlugin_Query returned false";
        return false;
    }
    if (pinfo.version.data != nullptr && pinfo.version.len > 0) {
        plugin_version_.assign(pinfo.version.data, pinfo.version.len);
    }

    int32_t init_rc = MOLO_ERR_OK;
    if (!SehCallInitPod(fn_init_, &host_api_, &host_info, cfg_.id.c_str(), &init_rc, &seh_code)) {
        faulted_ = true;
        last_error_ = "SEH fault in MoLoPlugin_Init: " + FormatSehCode(seh_code);
        EmitCoreFault("failed", seh_code, last_error_);
        return false;  // ZERO FreeLibrary on fault!
    }
    if (init_rc != MOLO_ERR_OK) {
        last_error_ = "MoLoPlugin_Init returned error code " + std::to_string(init_rc);
        return false;
    }

    attached_ = true;
    ctx.Logger().Log("info", cfg_.id, "C-ABI plugin attached (version=" + plugin_version_ + ")");
    return true;
}

void CAbiPluginAdapter::OnDetach() {
    if (!attached_) {
        return;
    }
    attached_ = false;

    if (fn_shutdown_ != nullptr && !faulted_) {
        uint32_t seh_code = 0;
        if (!SehCallShutdownPod(fn_shutdown_, cfg_.id.c_str(), &seh_code)) {
            faulted_ = true;
            EmitCoreFault("failed", seh_code, "SEH fault in MoLoPlugin_Shutdown");
        }
    }

    std::vector<uint64_t> hooks;
    std::vector<uint64_t> ipcs;
    std::vector<uint64_t> ticks;
    {
        std::lock_guard<std::mutex> lock(handles_mu_);
        hooks.swap(owned_hook_handles_);
        ipcs.swap(owned_ipc_handles_);
        ticks.swap(owned_tick_handles_);
    }
    for (uint64_t h : hooks) {
        (void)hook_slab_.DestroyHook(&hook_owner_, h);
    }
    for (uint64_t h : ticks) {
        (void)xnvse::XnvseBridgeState::Global().Ticks().UnregisterTick(&hook_owner_, h);
    }
    if (ctx_ != nullptr) {
        for (uint64_t h : ipcs) {
            (void)ctx_->Ipc().Router().UnregisterHandler(cfg_.id, h);
        }
    }
    // Policy (Spec v10 §0.2 / §3.4): NEVER call FreeLibrary on third-party native-x86 DLLs!
}

void __cdecl CAbiPluginAdapter::ApiLog(void* ctx, MoLoStrView level, MoLoStrView msg) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr || self->ctx_ == nullptr || level.data == nullptr || msg.data == nullptr) {
        return;
    }
    self->ctx_->Logger().Log(
        std::string_view(level.data, level.len), self->cfg_.id,
        std::string_view(msg.data, msg.len));
}

int32_t __cdecl CAbiPluginAdapter::ApiPatternFindInText(
    void* ctx,
    MoLoStrView ida_pattern,
    uint32_t* out_va32) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr || self->ctx_ == nullptr || ida_pattern.data == nullptr ||
        out_va32 == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    const auto found = self->ctx_->Memory().FindInText(
        std::string_view(ida_pattern.data, ida_pattern.len));
    if (!found.has_value()) {
        return MOLO_ERR_INVALID_ARG;
    }
    *out_va32 = static_cast<uint32_t>(*found);
    return MOLO_ERR_OK;
}

int32_t __cdecl CAbiPluginAdapter::ApiIpcSendMsg(
    void* ctx,
    MoLoStrView sub_type,
    MoLoStrView json_payload) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr || self->ctx_ == nullptr || sub_type.data == nullptr || sub_type.len == 0) {
        return MOLO_ERR_INVALID_ARG;
    }
    if (self->hook_owner_.quarantined.load(std::memory_order_acquire)) {
        return MOLO_ERR_PERMISSION_DENIED;
    }
    if (json_payload.len > ipc::kMaxPluginFrameBytes) {
        return MOLO_ERR_BUFFER_TOO_SMALL;
    }
    if (!self->ConsumeIpcRateToken()) {
        return MOLO_ERR_OUT_OF_SLOTS;
    }

    nlohmann::json data_obj = nlohmann::json::object();
    if (json_payload.data != nullptr && json_payload.len > 0) {
        const auto parsed = ipc::SafeParseJson(std::string_view(json_payload.data, json_payload.len));
        if (!parsed.has_value() || !parsed->is_object()) {
            return MOLO_ERR_INVALID_ARG;
        }
        data_obj = *parsed;
    }

    // Host ALWAYS injects non-null `plugin_id` (plugins cannot spoof another plugin_id!)
    const nlohmann::json msg = {
        {"v", 2},
        {"kind", "event"},
        {"type", "plugin.msg"},
        {"id", 0},
        {"ok", true},
        {"error", nullptr},
        {"ts_ms", NowUnixMs()},
        {"payload",
         {
             {"plugin_id", self->cfg_.id},
             {"sub_type", std::string(sub_type.data, sub_type.len)},
             {"data", std::move(data_obj)},
         }},
    };
    const std::string dumped = ipc::SafeDumpJson(msg);
    if (dumped.size() > ipc::kMaxPluginFrameBytes) {
        return MOLO_ERR_BUFFER_TOO_SMALL;
    }
    // CRITICAL #1 fix: route plugin traffic strictly to OutPriority::Plugin (never Ctrl!)
    self->ctx_->Ipc().SendPluginJson(dumped);
    return MOLO_ERR_OK;
}

int32_t __cdecl CAbiPluginAdapter::ApiIpcRegisterHandler(
    void* ctx,
    MoLoStrView sub_type,
    MoLoIpcMsgFn fn,
    void* user_data,
    uint64_t* out_handle) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr || self->ctx_ == nullptr || sub_type.data == nullptr || fn == nullptr ||
        out_handle == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    if (WouldDeadlock(FrameKind::Ipc, nullptr)) {
        return MOLO_ERR_WOULD_DEADLOCK;
    }

    const std::string expected_sub(sub_type.data, sub_type.len);
    const std::string expected_plugin = self->cfg_.id;
    const uint64_t h = self->ctx_->Ipc().Router().RegisterHandler(
        self->cfg_.id, "plugin.msg", expected_sub, IpcDispatchLane::Worker,
        [self, expected_plugin, expected_sub, fn, user_data](std::string_view raw) {
            if (self->hook_owner_.quarantined.load(std::memory_order_acquire)) {
                return;
            }
            const auto parsed = ipc::SafeParseJson(raw);
            if (!parsed.has_value() || !parsed->is_object()) {
                return;
            }
            const auto p_it = parsed->find("payload");
            if (p_it == parsed->end() || !p_it->is_object()) {
                return;
            }
            if (p_it->value("plugin_id", "") != expected_plugin) {
                return;
            }
            const std::string sub = p_it->value("sub_type", "");
            if (!expected_sub.empty() && sub != expected_sub) {
                return;
            }
            const std::string data_str =
                p_it->contains("data") ? ipc::SafeDumpJson((*p_it)["data"]) : "{}";
            uint32_t seh_code = 0;
            const bool ok = SehCallIpcMsgPod(
                fn, MoLoStrView{sub.data(), static_cast<uint32_t>(sub.size())},
                MoLoStrView{data_str.data(), static_cast<uint32_t>(data_str.size())},
                user_data, self->cfg_.id.c_str(), &seh_code);
            if (!ok) {
                const uint32_t faults =
                    self->hook_owner_.fault_count.fetch_add(1, std::memory_order_acq_rel) + 1;
                if (faults >= 3) {
                    const bool first = !self->hook_owner_.quarantined.exchange(
                        true, std::memory_order_acq_rel);
                    self->hook_slab_.QuarantineOwnerNonBlocking(&self->hook_owner_);
                    xnvse::XnvseBridgeState::Global().Ticks().QuarantineOwnerNonBlocking(
                        &self->hook_owner_);
                    if (first) {
                        self->faulted_ = true;
                        self->EmitCoreFault("quarantined", seh_code, "ipc_handler_3_faults_quarantined");
                    }
                }
            }
        });
    if (h == 0) {
        return MOLO_ERR_WOULD_DEADLOCK;
    }
    {
        std::lock_guard<std::mutex> lock(self->handles_mu_);
        self->owned_ipc_handles_.push_back(h);
    }
    *out_handle = h;
    return MOLO_ERR_OK;
}

int32_t __cdecl CAbiPluginAdapter::ApiIpcUnregisterHandler(void* ctx, uint64_t handle) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr || self->ctx_ == nullptr || handle == 0) {
        return MOLO_ERR_INVALID_ARG;
    }
    const int32_t rc = self->ctx_->Ipc().Router().UnregisterHandler(self->cfg_.id, handle);
    if (rc == MOLO_ERR_OK) {
        std::lock_guard<std::mutex> lock(self->handles_mu_);
        self->owned_ipc_handles_.erase(
            std::remove(self->owned_ipc_handles_.begin(), self->owned_ipc_handles_.end(), handle),
            self->owned_ipc_handles_.end());
    }
    return rc;
}

int32_t __cdecl CAbiPluginAdapter::ApiRegisterTick(
    void* ctx,
    MoLoTickFn fn,
    void* user_data,
    uint64_t* out_handle) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr || fn == nullptr || out_handle == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    if (WouldDeadlock(FrameKind::Tick, nullptr)) {
        return MOLO_ERR_WOULD_DEADLOCK;
    }
    auto& bridge = xnvse::XnvseBridgeState::Global();
    if (!bridge.IsMainLoopTickActive()) {
        return MOLO_ERR_UNSUPPORTED;
    }
    const int32_t rc = bridge.Ticks().RegisterTick(
        &self->hook_owner_, self->cfg_.tick_budget_us, fn, user_data, out_handle);
    if (rc == MOLO_ERR_OK) {
        std::lock_guard<std::mutex> lock(self->handles_mu_);
        self->owned_tick_handles_.push_back(*out_handle);
    }
    return rc;
}

int32_t __cdecl CAbiPluginAdapter::ApiUnregisterTick(void* ctx, uint64_t handle) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr || handle == 0) {
        return MOLO_ERR_INVALID_ARG;
    }
    if (WouldDeadlock(FrameKind::Tick, nullptr)) {
        return MOLO_ERR_WOULD_DEADLOCK;
    }
    const int32_t rc =
        xnvse::XnvseBridgeState::Global().Ticks().UnregisterTick(&self->hook_owner_, handle);
    if (rc == MOLO_ERR_OK) {
        std::lock_guard<std::mutex> lock(self->handles_mu_);
        self->owned_tick_handles_.erase(
            std::remove(self->owned_tick_handles_.begin(), self->owned_tick_handles_.end(), handle),
            self->owned_tick_handles_.end());
    }
    return rc;
}

int32_t __cdecl CAbiPluginAdapter::ApiRegisterCapabilityListener(
    void* ctx,
    MoLoCapabilityFn fn,
    void* user_data,
    uint64_t* out_handle) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr || fn == nullptr || out_handle == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    return xnvse::XnvseBridgeState::Global().RegisterCapabilityListener(
        &self->hook_owner_, fn, user_data, out_handle);
}

int32_t __cdecl CAbiPluginAdapter::ApiScheduleMainThread(
    void* ctx,
    MoLoMainThreadTaskFn fn,
    void* user_data) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr || fn == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    return xnvse::XnvseBridgeState::Global().ScheduleMainThreadTask(
        &self->hook_owner_, fn, user_data);
}

int32_t __cdecl CAbiPluginAdapter::ApiHookCreateMid(
    void* ctx,
    uint32_t target_va32,
    MoLoMidHookFn callback,
    void* user_data,
    uint64_t* out_handle) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    const int32_t rc =
        self->hook_slab_.CreateMidHook(&self->hook_owner_, target_va32, callback, user_data, out_handle);
    if (rc == MOLO_ERR_OK && out_handle != nullptr) {
        std::lock_guard<std::mutex> lock(self->handles_mu_);
        self->owned_hook_handles_.push_back(*out_handle);
    }
    return rc;
}

int32_t __cdecl CAbiPluginAdapter::ApiHookCreateInlineUnsafe(
    void* ctx,
    uint32_t target_va32,
    void* detour,
    void** out_original,
    uint64_t* out_handle) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    const int32_t rc = self->hook_slab_.CreateInlineHookUnsafe(
        &self->hook_owner_, target_va32, detour, out_original, out_handle);
    if (rc == MOLO_ERR_OK && out_handle != nullptr) {
        std::lock_guard<std::mutex> lock(self->handles_mu_);
        self->owned_hook_handles_.push_back(*out_handle);
    }
    return rc;
}

int32_t __cdecl CAbiPluginAdapter::ApiHookEnable(void* ctx, uint64_t handle, MoLoBool enable) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    return self->hook_slab_.EnableHook(&self->hook_owner_, handle, enable != MOLO_FALSE);
}

int32_t __cdecl CAbiPluginAdapter::ApiHookDestroy(void* ctx, uint64_t handle) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    const int32_t rc = self->hook_slab_.DestroyHook(&self->hook_owner_, handle);
    if (rc == MOLO_ERR_OK) {
        std::lock_guard<std::mutex> lock(self->handles_mu_);
        self->owned_hook_handles_.erase(
            std::remove(self->owned_hook_handles_.begin(), self->owned_hook_handles_.end(), handle),
            self->owned_hook_handles_.end());
    }
    return rc;
}

const void* __cdecl CAbiPluginAdapter::ApiQueryBridge(
    void*,
    MoLoStrView,
    uint32_t,
    uint32_t* out_abi_ver) {
    if (out_abi_ver != nullptr) {
        *out_abi_ver = 0;
    }
    // Spec v10 §3.3: frozen M2-M5 bridge slot ALWAYS returns NULL in v0.4!
    return nullptr;
}

const void* __cdecl CAbiPluginAdapter::ApiXnvseQueryInterface(void* ctx, uint32_t iface_id) {
    auto* self = static_cast<CAbiPluginAdapter*>(ctx);
    if (self == nullptr) {
        return nullptr;
    }
    if (self->xnvse_query_fn_) {
        return self->xnvse_query_fn_(iface_id);
    }
    return xnvse::XnvseBridgeState::Global().QueryXnvseInterface(iface_id);
}

}  // namespace molo::sdk
