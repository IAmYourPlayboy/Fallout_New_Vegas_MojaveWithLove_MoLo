#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <DbgHelp.h>

#include <cstdio>
#include <filesystem>
#include <sstream>

#include "molo/module.hpp"
#include "molo/win32_raii.hpp"

namespace molo {

namespace {

// POD-only SEH helpers: zero C++ objects with destructors in stack frame (prevents MSVC C2712).
struct SehResult {
    bool faulted;
    bool attached;
    DWORD exception_code;
};

void WriteMiniDumpPod(const wchar_t* dump_path, EXCEPTION_POINTERS* exc_ptrs) noexcept {
    if (dump_path == nullptr || dump_path[0] == L'\0') {
        return;
    }
    HANDLE hfile = ::CreateFileW(
        dump_path, GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (hfile == INVALID_HANDLE_VALUE) {
        return;
    }
    MINIDUMP_EXCEPTION_INFORMATION mei{};
    mei.ThreadId = ::GetCurrentThreadId();
    mei.ExceptionPointers = exc_ptrs;
    mei.ClientPointers = FALSE;
    ::MiniDumpWriteDump(
        ::GetCurrentProcess(), ::GetCurrentProcessId(), hfile, MiniDumpNormal,
        exc_ptrs != nullptr ? &mei : nullptr, nullptr, nullptr);
    ::CloseHandle(hfile);
}

int CaptureFilter(EXCEPTION_POINTERS* exc_ptrs, DWORD* out_code, const wchar_t* dump_path) noexcept {
    if (out_code != nullptr && exc_ptrs != nullptr && exc_ptrs->ExceptionRecord != nullptr) {
        *out_code = exc_ptrs->ExceptionRecord->ExceptionCode;
    }
    WriteMiniDumpPod(dump_path, exc_ptrs);
    return EXCEPTION_EXECUTE_HANDLER;
}

SehResult SehInvokeAttach(
    IMoLoModule* mod,
    CoreContext* ctx,
    const wchar_t* dump_path) noexcept {
    SehResult res{false, false, 0};
    __try {
        res.attached = mod->OnAttach(*ctx);
    } __except (CaptureFilter(GetExceptionInformation(), &res.exception_code, dump_path)) {
        res.faulted = true;
        res.attached = false;
    }
    return res;
}

SehResult SehInvokeDetach(IMoLoModule* mod, const wchar_t* dump_path) noexcept {
    SehResult res{false, false, 0};
    __try {
        mod->OnDetach();
    } __except (CaptureFilter(GetExceptionInformation(), &res.exception_code, dump_path)) {
        res.faulted = true;
    }
    return res;
}

std::wstring BuildDumpPath(const CoreContext& ctx, std::string_view module_id) {
    if (ctx.Host().data_dir_utf8.empty()) {
        return {};
    }
    std::error_code ec;
    const auto dumps_dir =
        std::filesystem::path(Utf8ToWide(ctx.Host().data_dir_utf8)) / L"dumps";
    std::filesystem::create_directories(dumps_dir, ec);
    if (ec) {
        return {};
    }
    std::string fname = "molo-fault-";
    fname.append(module_id);
    fname.append(".dmp");
    return (dumps_dir / Utf8ToWide(fname)).wstring();
}

std::string FormatHexCode(DWORD code) {
    char buf[32]{};
    std::snprintf(buf, sizeof(buf), "0x%08lX", static_cast<unsigned long>(code));
    return std::string(buf);
}

}  // namespace

ModuleHost::ModuleHost(CoreContext& ctx) : ctx_(ctx) {}

ModuleHost::~ModuleHost() {
    DetachAll();
}

void ModuleHost::Register(std::unique_ptr<IMoLoModule> module) {
    if (!module) {
        return;
    }
    Entry entry;
    entry.info = module->GetInfo();
    entry.status = entry.info.default_enabled ? "disabled" : "disabled";
    entry.module = std::move(module);
    entries_.push_back(std::move(entry));
}

void ModuleHost::AttachAll() {
    for (auto& entry : entries_) {
        if (!entry.info.default_enabled) {
            entry.status = "disabled";
            continue;
        }
        const std::wstring dump_path = BuildDumpPath(ctx_, entry.info.id);
        const wchar_t* dump_cstr = dump_path.empty() ? nullptr : dump_path.c_str();
        const SehResult r = SehInvokeAttach(entry.module.get(), &ctx_, dump_cstr);
        if (r.faulted) {
            entry.status = "failed";
            entry.attached = false;
            ctx_.Logger().Log(
                "error", entry.info.id,
                "Module faulted during OnAttach with SEH code " + FormatHexCode(r.exception_code));
        } else if (r.attached) {
            entry.status = "active";
            entry.attached = true;
            ctx_.Logger().Log("info", entry.info.id, "Module attached cleanly");
        } else {
            entry.status = "failed";
            entry.attached = false;
            ctx_.Logger().Log("warn", entry.info.id, "Module OnAttach returned false");
        }
    }
}

void ModuleHost::DetachAll() {
    for (auto it = entries_.rbegin(); it != entries_.rend(); ++it) {
        if (!it->attached) {
            continue;
        }
        const std::wstring dump_path = BuildDumpPath(ctx_, it->info.id);
        const wchar_t* dump_cstr = dump_path.empty() ? nullptr : dump_path.c_str();
        const SehResult r = SehInvokeDetach(it->module.get(), dump_cstr);
        it->attached = false;
        if (r.faulted) {
            it->status = "failed";
            ctx_.Logger().Log(
                "error", it->info.id,
                "Module faulted during OnDetach with SEH code " + FormatHexCode(r.exception_code));
        } else {
            it->status = "disabled";
        }
    }
}

std::vector<ModuleRecord> ModuleHost::Statuses() const {
    std::vector<ModuleRecord> out;
    out.reserve(entries_.size());
    for (const auto& entry : entries_) {
        out.push_back(ModuleRecord{entry.info.id, entry.info.version, entry.status});
    }
    return out;
}

}  // namespace molo
