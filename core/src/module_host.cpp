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
    entry.status = "disabled";
    entry.module = std::move(module);
    std::lock_guard<std::mutex> lock(mutex_);
    entries_.push_back(std::move(entry));
}

void ModuleHost::AttachAll() {
    AttachAll(CoreConfig{});
}

void ModuleHost::AttachAll(const CoreConfig& cfg) {
    size_t count = 0;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        count = entries_.size();
    }
    for (size_t i = 0; i < count; ++i) {
        IMoLoModule* mod_ptr = nullptr;
        ModuleInfo info;
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (i >= entries_.size()) {
                break;
            }
            if (!cfg.IsModuleEnabled(entries_[i].info.id, entries_[i].info.default_enabled)) {
                entries_[i].status = "disabled";
                continue;
            }
            mod_ptr = entries_[i].module.get();
            info = entries_[i].info;
        }
        const std::wstring dump_path = BuildDumpPath(ctx_, info.id);
        const wchar_t* dump_cstr = dump_path.empty() ? nullptr : dump_path.c_str();
        const SehResult r = SehInvokeAttach(mod_ptr, &ctx_, dump_cstr);
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (i < entries_.size()) {
                if (r.faulted) {
                    entries_[i].status = "failed";
                    entries_[i].attached = false;
                } else if (r.attached) {
                    entries_[i].status = "active";
                    entries_[i].attached = true;
                } else {
                    entries_[i].status = "failed";
                    entries_[i].attached = false;
                }
            }
        }
        if (r.faulted) {
            ctx_.Logger().Log(
                "error", info.id,
                "Module faulted during OnAttach with SEH code " + FormatHexCode(r.exception_code));
        } else if (r.attached) {
            ctx_.Logger().Log("info", info.id, "Module attached cleanly");
        } else {
            ctx_.Logger().Log("warn", info.id, "Module OnAttach returned false");
        }
    }
}

void ModuleHost::DetachAll() {
    size_t count = 0;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        count = entries_.size();
    }
    for (size_t rev = count; rev > 0; --rev) {
        const size_t i = rev - 1;
        IMoLoModule* mod_ptr = nullptr;
        ModuleInfo info;
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (i >= entries_.size() || !entries_[i].attached) {
                continue;
            }
            mod_ptr = entries_[i].module.get();
            info = entries_[i].info;
        }
        const std::wstring dump_path = BuildDumpPath(ctx_, info.id);
        const wchar_t* dump_cstr = dump_path.empty() ? nullptr : dump_path.c_str();
        const SehResult r = SehInvokeDetach(mod_ptr, dump_cstr);
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (i < entries_.size()) {
                entries_[i].attached = false;
                entries_[i].status = r.faulted ? "failed" : "disabled";
            }
        }
        if (r.faulted) {
            ctx_.Logger().Log(
                "error", info.id,
                "Module faulted during OnDetach with SEH code " + FormatHexCode(r.exception_code));
        }
    }
}

std::vector<ModuleRecord> ModuleHost::Statuses() const {
    std::lock_guard<std::mutex> lock(mutex_);
    std::vector<ModuleRecord> out;
    out.reserve(entries_.size());
    for (const auto& entry : entries_) {
        out.push_back(ModuleRecord{entry.info.id, entry.info.version, entry.status});
    }
    return out;
}

}  // namespace molo
