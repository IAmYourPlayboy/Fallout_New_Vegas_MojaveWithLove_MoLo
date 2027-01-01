#pragma once

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

#include "molo/vfs_manifest.hpp"
#include "molo/vfs_path.hpp"

namespace molo::vfs {

enum class VfsMode : uint8_t {
    Disabled = 0,
    Active = 1,
    Unavailable = 2,
    LateAttachedNoEarlyVfs = 3,
};

struct VfsStatusSnapshot {
    VfsMode mode = VfsMode::Disabled;
    uint64_t vfs_hits = 0;
    uint64_t vfs_cow_count = 0;
    uint64_t vfs_whiteouts = 0;
    uint64_t vfs_passthrough_count = 0;
    uint32_t rules_count = 0;
    std::vector<VfsTraceEvent> recent_events;
};

struct VfsSaveEvent {
    std::string event_kind;  // "saved" | "renamed"
    std::string path_utf8;
    std::string source;  // "vfs_ntclose"
};

/// Installs the 8 32-bit ntdll.dll SafetyHookInline detours at most once per process,
/// configures the pre-folded VFS session tables under exclusive SRWLOCK, and arms g_vfs_armed.
bool InstallAndArmNtHooks(const VfsManifest& manifest);

/// Non-blocking atomic disarm safe to call from DllMain(DLL_PROCESS_DETACH).
void DisarmNtHooksFast() noexcept;

/// Test helper: disarms and clears all dynamic VFS session state without unhooking ntdll.dll.
void ResetVfsStateForTest();

/// Returns a thread-safe snapshot of VFS counters and the 32-slot recent trace ring.
VfsStatusSnapshot GetVfsStatusSnapshot();

/// Drains passive Saves\ write-close / rename events queued by NtClose / NtSetInformationFile.
std::vector<VfsSaveEvent> DrainPendingSaveEvents();

/// Diagnostic counters for tests & stress verification.
size_t ActiveVfsHandleCount() noexcept;
size_t ActiveOverwritePathStateCount() noexcept;

/// Injectable test knobs for cross-volume rename (`STATUS_NOT_SAME_DEVICE`) and rollback verification.
void SetSimulateCrossVolumeRenameForTest(bool enable) noexcept;
void SetSimulateCrossVolumeSrcDeleteFailForTest(bool enable) noexcept;

}  // namespace molo::vfs
