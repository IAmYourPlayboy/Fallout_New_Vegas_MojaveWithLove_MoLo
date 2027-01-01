#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <string_view>

namespace molo {

struct SessionHandshake;

inline constexpr size_t kSharedMemBytes = 2048;

enum class Phase1Status : uint32_t {
    Pending = 0,
    Ok = 1,
    VfsUnavailable = 2,
    FatalError = 3,
};

struct alignas(8) Phase1State {
    uint32_t struct_size = sizeof(Phase1State);
    uint32_t status = static_cast<uint32_t>(Phase1Status::Pending);
    uint32_t expected_pid = 0;
    uint32_t watcher_pid = 0;
    uint64_t watcher_process_handle = 0;  // Distinct from watcher_pid (RunDirect duplicated HANDLE)
    uint32_t phase1_duration_ms = 0;
    uint32_t vfs_rules_count = 0;
    char error_utf8[96]{};
};

static_assert(sizeof(Phase1State) == 128, "Phase1State must remain exactly 128 bytes");

enum class CrashState : uint32_t {
    Idle = 0,
    Writing = 1,
    Pending = 2,
    Dumping = 3,
};

struct alignas(8) CrashMailbox {
    std::atomic<uint32_t> state{static_cast<uint32_t>(CrashState::Idle)};
    std::atomic<uint32_t> dropped_crash_dumps{0};
    alignas(8) std::atomic<uint64_t> seq{0};
    alignas(8) std::atomic<uint64_t> done_seq{0};
    uint32_t faulting_tid = 0;
    uint32_t exception_code = 0;
    EXCEPTION_RECORD32 er{};
    CONTEXT ctx{};
    char module_id[33]{};
    char dump_path_utf8[260]{};
};

struct alignas(8) SharedMemoryLayout {
    Phase1State phase1;
    CrashMailbox mailbox;
};

static_assert(offsetof(SharedMemoryLayout, mailbox) == sizeof(Phase1State),
              "CrashMailbox must follow Phase1State with zero overlap");
static_assert(sizeof(SharedMemoryLayout) <= kSharedMemBytes,
              "Phase1State + CrashMailbox must fit inside 2048 B hSharedMem");
static_assert(alignof(decltype(CrashMailbox::seq)) == 8, "seq must be 8-byte aligned on x86");
static_assert(alignof(decltype(CrashMailbox::done_seq)) == 8,
              "done_seq must be 8-byte aligned on x86");

struct CrashMailboxBinding {
    CrashMailbox* mailbox = nullptr;
    HANDLE req_event = nullptr;
    HANDLE done_event = nullptr;
    HANDLE watcher_process = nullptr;
};

struct InheritedInitHandles {
    HANDLE phase1_done = nullptr;
    HANDLE shared_mem = nullptr;
    HANDLE crash_req = nullptr;
    HANDLE crash_done = nullptr;
};

[[nodiscard]] bool ParseInitHandlesEnv(std::string_view env_val, InheritedInitHandles& out);
void ClearInheritFlagOnHandles(const InheritedInitHandles& handles) noexcept;

/// Opens `watcher_pid` with `PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE` and verifies
/// its full image path ends with `\molo-bootstrap-x86.exe`. Closes the handle immediately on mismatch.
[[nodiscard]] bool IsExpectedWatcherProcess(
    uint32_t watcher_pid,
    HANDLE* out_sync_handle = nullptr) noexcept;

/// Validates `active-session.json` against the current process.
[[nodiscard]] bool ValidateSessionForCurrentProcess(
    const SessionHandshake& hs,
    const Phase1State* phase1_shm,
    std::string_view env_session_id,
    uint32_t current_pid,
    std::string_view current_exe_utf8,
    uint64_t now_unix_ms);

void SetGlobalCrashMailbox(const CrashMailboxBinding& binding) noexcept;
[[nodiscard]] const CrashMailboxBinding* GetGlobalCrashMailbox() noexcept;

/// Atomically transitions `CrashMailbox::state` from `Idle` to `Writing`.
/// Increments `dropped_crash_dumps` when another thread already owns the mailbox.
[[nodiscard]] bool TryClaimCrashMailbox(CrashMailbox* mailbox) noexcept;

/// Waits up to `max_wait_ms` for `mailbox->done_seq >= expected_seq`, breaking immediately
/// whenever `WaitForMultipleObjects` returns anything other than `WAIT_OBJECT_0`
/// (timeout or terminated dump-watcher).
[[nodiscard]] bool WaitForCrashDumpCompletion(
    const CrashMailboxBinding* binding,
    uint64_t expected_seq,
    uint32_t max_wait_ms = 3000) noexcept;

/// Validates `module_id` against `^[a-zA-Z0-9_-]{1,32}$`.
[[nodiscard]] bool SanitizeDumpModuleId(std::string_view raw) noexcept;

/// Rotates `.dmp` files inside `dump_dir` so `module_id` retains at most `max_per_module` files
/// and the directory retains at most `max_total` `.dmp` files overall.
void RotateModuleDumps(
    const std::filesystem::path& dump_dir,
    std::string_view module_id,
    size_t max_per_module = 2,
    size_t max_total = 8);

}  // namespace molo
