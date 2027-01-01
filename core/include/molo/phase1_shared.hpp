#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <cstdint>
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
/// When `hs.expected_pid` or `phase1_shm->expected_pid` is non-zero, PID match takes priority
/// and stale inherited `env_session_id` is ignored.
[[nodiscard]] bool ValidateSessionForCurrentProcess(
    const SessionHandshake& hs,
    const Phase1State* phase1_shm,
    std::string_view env_session_id,
    uint32_t current_pid,
    std::string_view current_exe_utf8,
    uint64_t now_unix_ms);

}  // namespace molo
