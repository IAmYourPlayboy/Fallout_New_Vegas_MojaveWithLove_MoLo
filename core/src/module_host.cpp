#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <malloc.h>

#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <vector>

#include "molo/module.hpp"
#include "molo/phase1_shared.hpp"
#include "molo/win32_raii.hpp"

namespace molo {

namespace {

CrashMailboxBinding g_crash_binding{};
std::atomic<bool> g_crash_binding_ready{false};

// POD-only SEH helpers: zero C++ objects with destructors in stack frame (prevents MSVC C2712).
struct SehResult {
    bool faulted;
    bool attached;
    DWORD exception_code;
    bool claimed_mailbox;
    uint64_t crash_seq;
};

int CaptureMailboxFilterPod(
    EXCEPTION_POINTERS* exc_ptrs,
    const char* module_id,
    SehResult* out) noexcept {
    if (out != nullptr) {
        out->faulted = true;
        out->attached = false;
        out->claimed_mailbox = false;
        out->crash_seq = 0;
    }
    if (exc_ptrs == nullptr || exc_ptrs->ExceptionRecord == nullptr ||
        exc_ptrs->ContextRecord == nullptr) {
        return EXCEPTION_EXECUTE_HANDLER;
    }
    const DWORD code = exc_ptrs->ExceptionRecord->ExceptionCode;
    if (out != nullptr) {
        out->exception_code = code;
    }

    const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
    if (binding == nullptr || binding->mailbox == nullptr) {
        return EXCEPTION_EXECUTE_HANDLER;
    }

    CrashMailbox* mb = binding->mailbox;
    if (!TryClaimCrashMailbox(mb)) {
        if (code == EXCEPTION_STACK_OVERFLOW && ::_resetstkoflw() == 0) {
            ::TerminateProcess(::GetCurrentProcess(), EXCEPTION_STACK_OVERFLOW);
        }
        return EXCEPTION_EXECUTE_HANDLER;
    }

    // Copy EXCEPTION_RECORD32 and CONTEXT directly into shared CrashMailbox (zero stack copies!)
    const EXCEPTION_RECORD* src_er = exc_ptrs->ExceptionRecord;
    mb->faulting_tid = ::GetCurrentThreadId();
    mb->exception_code = code;
    mb->er.ExceptionCode = src_er->ExceptionCode;
    mb->er.ExceptionFlags = src_er->ExceptionFlags;
    mb->er.ExceptionRecord = 0;
    mb->er.ExceptionAddress =
        static_cast<DWORD>(reinterpret_cast<uintptr_t>(src_er->ExceptionAddress));
    const DWORD nparams = (src_er->NumberParameters <= EXCEPTION_MAXIMUM_PARAMETERS)
                              ? src_er->NumberParameters
                              : EXCEPTION_MAXIMUM_PARAMETERS;
    mb->er.NumberParameters = nparams;
    for (DWORD i = 0; i < nparams; ++i) {
        mb->er.ExceptionInformation[i] = static_cast<DWORD>(src_er->ExceptionInformation[i]);
    }
    std::memcpy(&mb->ctx, exc_ptrs->ContextRecord, sizeof(CONTEXT));

    mb->module_id[0] = '\0';
    if (module_id != nullptr) {
        size_t idx = 0;
        while (idx < sizeof(mb->module_id) - 1 && module_id[idx] != '\0') {
            mb->module_id[idx] = module_id[idx];
            ++idx;
        }
        mb->module_id[idx] = '\0';
    }

    const uint64_t my_seq = mb->seq.fetch_add(1, std::memory_order_acq_rel) + 1;
    mb->state.store(static_cast<uint32_t>(CrashState::Pending), std::memory_order_release);
    if (out != nullptr) {
        out->claimed_mailbox = true;
        out->crash_seq = my_seq;
    }
    return EXCEPTION_EXECUTE_HANDLER;
}

void NotifyAndWaitCrashWatcherPod(const SehResult& res) noexcept {
    if (res.exception_code == EXCEPTION_STACK_OVERFLOW && ::_resetstkoflw() == 0) {
        ::TerminateProcess(::GetCurrentProcess(), EXCEPTION_STACK_OVERFLOW);
    }
    if (!res.claimed_mailbox) {
        return;
    }
    const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
    if (binding == nullptr || binding->req_event == nullptr) {
        return;
    }
    ::SetEvent(binding->req_event);
    (void)WaitForCrashDumpCompletion(binding, res.crash_seq, 3000);
}

SehResult SehInvokeAttach(
    IMoLoModule* mod,
    CoreContext* ctx,
    const char* module_id) noexcept {
    SehResult res{false, false, 0, false, 0};
    __try {
        res.attached = mod->OnAttach(*ctx);
    } __except (CaptureMailboxFilterPod(GetExceptionInformation(), module_id, &res)) {
        NotifyAndWaitCrashWatcherPod(res);
    }
    return res;
}

SehResult SehInvokeDetach(IMoLoModule* mod, const char* module_id) noexcept {
    SehResult res{false, false, 0, false, 0};
    __try {
        mod->OnDetach();
    } __except (CaptureMailboxFilterPod(GetExceptionInformation(), module_id, &res)) {
        NotifyAndWaitCrashWatcherPod(res);
    }
    return res;
}

std::string FormatHexCode(DWORD code) {
    char buf[32]{};
    std::snprintf(buf, sizeof(buf), "0x%08lX", static_cast<unsigned long>(code));
    return std::string(buf);
}

}  // namespace

void SetGlobalCrashMailbox(const CrashMailboxBinding& binding) noexcept {
    g_crash_binding = binding;
    g_crash_binding_ready.store(binding.mailbox != nullptr, std::memory_order_release);
}

const CrashMailboxBinding* GetGlobalCrashMailbox() noexcept {
    return g_crash_binding_ready.load(std::memory_order_acquire) ? &g_crash_binding : nullptr;
}

bool TryClaimCrashMailbox(CrashMailbox* mailbox) noexcept {
    if (mailbox == nullptr) {
        return false;
    }
    uint32_t expected = static_cast<uint32_t>(CrashState::Idle);
    if (mailbox->state.compare_exchange_strong(
            expected, static_cast<uint32_t>(CrashState::Writing),
            std::memory_order_acq_rel, std::memory_order_acquire)) {
        return true;
    }
    mailbox->dropped_crash_dumps.fetch_add(1, std::memory_order_relaxed);
    return false;
}

bool WaitForCrashDumpCompletion(
    const CrashMailboxBinding* binding,
    uint64_t expected_seq,
    uint32_t max_wait_ms) noexcept {
    if (binding == nullptr || binding->mailbox == nullptr || binding->done_event == nullptr) {
        return false;
    }
    const ULONGLONG start_tick = ::GetTickCount64();
    uint32_t remaining_ms = (max_wait_ms <= 3000) ? max_wait_ms : 3000;

    while (binding->mailbox->done_seq.load(std::memory_order_acquire) < expected_seq &&
           remaining_ms > 0) {
        HANDLE waits[2] = {binding->done_event, binding->watcher_process};
        const DWORD count = (binding->watcher_process != nullptr) ? 2u : 1u;
        const DWORD rc = ::WaitForMultipleObjects(count, waits, FALSE, remaining_ms);
        if (rc != WAIT_OBJECT_0) {
            // Immediate break on timeout or dead dump-watcher!
            break;
        }
        const ULONGLONG elapsed = ::GetTickCount64() - start_tick;
        if (elapsed >= max_wait_ms) {
            remaining_ms = 0;
        } else {
            remaining_ms = static_cast<uint32_t>(max_wait_ms - elapsed);
        }
    }
    const bool done = binding->mailbox->done_seq.load(std::memory_order_acquire) >= expected_seq;
    if (!done) {
        // CRITICAL #2 fix: unwedge CrashMailbox on dead watcher or 3s timeout so future crashes can still claim it
        if (binding->mailbox->seq.load(std::memory_order_acquire) == expected_seq) {
            uint32_t expected_pending = static_cast<uint32_t>(CrashState::Pending);
            if (!binding->mailbox->state.compare_exchange_strong(
                    expected_pending, static_cast<uint32_t>(CrashState::Idle),
                    std::memory_order_acq_rel, std::memory_order_acquire)) {
                uint32_t expected_dumping = static_cast<uint32_t>(CrashState::Dumping);
                (void)binding->mailbox->state.compare_exchange_strong(
                    expected_dumping, static_cast<uint32_t>(CrashState::Idle),
                    std::memory_order_acq_rel, std::memory_order_acquire);
            }
        }
    }
    return done;
}

bool SanitizeDumpModuleId(std::string_view raw) noexcept {
    if (raw.empty() || raw.size() > 32) {
        return false;
    }
    for (char c : raw) {
        const bool ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                        (c >= '0' && c <= '9') || c == '_' || c == '-';
        if (!ok) {
            return false;
        }
    }
    return true;
}

void RotateModuleDumps(
    const std::filesystem::path& dump_dir,
    std::string_view module_id,
    size_t max_per_module,
    size_t max_total) {
    std::error_code ec;
    if (!std::filesystem::is_directory(dump_dir, ec)) {
        return;
    }

    struct DumpEntry {
        std::filesystem::path path;
        std::filesystem::file_time_type mtime;
    };

    const std::string mod_prefix = "molo-fault-" + std::string(module_id) + "-";
    std::vector<DumpEntry> mod_dumps;
    std::vector<DumpEntry> all_dumps;

    for (const auto& entry : std::filesystem::directory_iterator(dump_dir, ec)) {
        if (!entry.is_regular_file(ec)) {
            continue;
        }
        if (entry.path().extension() != ".dmp") {
            continue;
        }
        const auto mt = entry.last_write_time(ec);
        if (ec) {
            ec.clear();
            continue;
        }
        DumpEntry de{entry.path(), mt};
        const std::string fname = entry.path().filename().string();
        if (fname.starts_with(mod_prefix)) {
            mod_dumps.push_back(de);
        }
        all_dumps.push_back(std::move(de));
    }

    const auto by_newest = [](const DumpEntry& a, const DumpEntry& b) {
        return a.mtime > b.mtime;
    };

    std::sort(mod_dumps.begin(), mod_dumps.end(), by_newest);
    for (size_t i = max_per_module; i < mod_dumps.size(); ++i) {
        std::filesystem::remove(mod_dumps[i].path, ec);
        ec.clear();
    }

    // Re-filter remaining dumps and enforce global cap `max_total`
    all_dumps.erase(
        std::remove_if(all_dumps.begin(), all_dumps.end(),
                       [&](const DumpEntry& d) { return !std::filesystem::exists(d.path, ec); }),
        all_dumps.end());
    std::sort(all_dumps.begin(), all_dumps.end(), by_newest);
    for (size_t i = max_total; i < all_dumps.size(); ++i) {
        std::filesystem::remove(all_dumps[i].path, ec);
        ec.clear();
    }
}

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
        const SehResult r = SehInvokeAttach(mod_ptr, &ctx_, info.id.c_str());
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (i < entries_.size()) {
                if (r.faulted) {
                    entries_[i].status = "failed";
                    entries_[i].attached = false;
                } else if (r.attached) {
                    entries_[i].info = mod_ptr->GetInfo();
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
        const SehResult r = SehInvokeDetach(mod_ptr, info.id.c_str());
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
