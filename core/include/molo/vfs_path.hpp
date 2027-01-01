#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <winternl.h>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>
#include <vector>

#include "molo/vfs_manifest.hpp"

namespace molo::vfs {

inline constexpr size_t kMaxVfsPathChars = 1024;

enum class Zone : uint8_t {
    Passthrough = 0,
    GameData = 1,
    DocsIni = 2,
    PluginsTxt = 3,
    SavesPassive = 4,
    Overwrite = 5,
};

/// Returns true if ntdll!RtlDllShutdownInProgress reports process teardown.
bool IsDllShutdownInProgress() noexcept;

/// Returns the lazily allocated TlsAlloc() slot for VFS reentrancy protection.
DWORD GetVfsTlsSlot() noexcept;

/// Returns true if the current thread is already inside a VFS hook or internal I/O call.
bool IsVfsReentrant() noexcept;

/// Stack RAII reentrancy guard preserving Win32 GetLastError() across entry and exit.
class ReentrancyGuard final {
public:
    ReentrancyGuard() noexcept;
    ~ReentrancyGuard() noexcept;

    ReentrancyGuard(const ReentrancyGuard&) = delete;
    ReentrancyGuard& operator=(const ReentrancyGuard&) = delete;

    [[nodiscard]] bool Acquired() const noexcept { return acquired_; }

private:
    DWORD slot_ = TLS_OUT_OF_INDEXES;
    DWORD saved_err_ = 0;
    bool acquired_ = false;
};

/// Case-folds a UTF-16 buffer in-place using ntdll!RtlDowncaseUnicodeString (Cyrillic-safe, 0 alloc).
bool FoldUnicodeInPlace(wchar_t* buf, size_t len) noexcept;

/// Optional callback to resolve a RootDirectory HANDLE from the VFS handle table first.
using RootDirLookupFn =
    bool (*)(HANDLE root_dir, wchar_t (&out_buf)[kMaxVfsPathChars], size_t& out_len) noexcept;

/// Normalizes and case-folds an NT OBJECT_ATTRIBUTES path onto a fixed stack buffer (0 heap allocs).
/// Returns false on invalid input, non-disk root handles, or paths >= kMaxVfsPathChars (passthrough).
bool NormalizeAndFoldNtPath(
    HANDLE root_dir,
    const UNICODE_STRING* obj_name,
    wchar_t (&out_buf)[kMaxVfsPathChars],
    size_t& out_len,
    RootDirLookupFn handle_lookup = nullptr) noexcept;

/// Normalizes and folds a Win32 path (e.g. `D:\Документы\...`) into canonical `\??\...` NT form.
bool NormalizeWin32ToFoldedNtPath(
    std::wstring_view win32_path,
    wchar_t (&out_buf)[kMaxVfsPathChars],
    size_t& out_len) noexcept;

/// Pre-folded NT zone prefix table for O(1) allocation-free classification inside NT hooks.
class ZoneTable final {
public:
    bool Initialize(const VfsManifest& manifest) noexcept;

    [[nodiscard]] Zone Classify(
        std::wstring_view folded_nt_path,
        std::wstring_view& out_rel) const noexcept;

    [[nodiscard]] std::wstring_view GameDataPrefix() const noexcept {
        return {game_data_, game_data_len_};
    }
    [[nodiscard]] std::wstring_view DocsIniPrefix() const noexcept {
        return {docs_ini_, docs_ini_len_};
    }
    [[nodiscard]] std::wstring_view PluginsTxtPath() const noexcept {
        return {plugins_txt_, plugins_txt_len_};
    }
    [[nodiscard]] std::wstring_view SavesPrefix() const noexcept {
        return {saves_, saves_len_};
    }
    [[nodiscard]] std::wstring_view OverwritePrefix() const noexcept {
        return {overwrite_, overwrite_len_};
    }

private:
    wchar_t game_data_[kMaxVfsPathChars]{};
    size_t game_data_len_ = 0;
    wchar_t docs_ini_[kMaxVfsPathChars]{};
    size_t docs_ini_len_ = 0;
    wchar_t plugins_txt_[kMaxVfsPathChars]{};
    size_t plugins_txt_len_ = 0;
    wchar_t saves_[kMaxVfsPathChars]{};
    size_t saves_len_ = 0;
    wchar_t overwrite_[kMaxVfsPathChars]{};
    size_t overwrite_len_ = 0;
};

/// Shared refcounted overwrite path tracking node (zero heap allocations under g_vfs_srwlock).
struct OverwritePathState {
    wchar_t folded_path[kMaxVfsPathChars]{};
    size_t folded_len = 0;
    uint32_t open_count = 0;
    bool delete_pending = false;
    bool in_use = false;
};

/// Preallocated immortal pool of OverwritePathState nodes.
class OverwritePathStatePool final {
public:
    static constexpr size_t kPoolSize = 512;

    OverwritePathStatePool() noexcept = default;

    OverwritePathState* Acquire(std::wstring_view folded_path) noexcept;
    void Release(OverwritePathState* state) noexcept;
    void ResetAll() noexcept;
    [[nodiscard]] size_t ActiveCount() const noexcept;

private:
    OverwritePathState slots_[kPoolSize]{};
};

struct VfsTraceEvent {
    uint64_t ts_ms = 0;
    std::string op;
    std::string path;
    std::string target;
};

/// 32-slot POD telemetry ring + atomic VFS counters (safe for hot NT hook paths).
struct TelemetryRing final {
    static constexpr size_t kCapacity = 32;

    struct PodSlot {
        uint64_t ts_ms = 0;
        char op[16]{};
        char path[260]{};
        char target[260]{};
    };

    std::atomic<uint64_t> vfs_hits{0};
    std::atomic<uint64_t> vfs_cow_count{0};
    std::atomic<uint64_t> vfs_whiteouts{0};
    std::atomic<uint64_t> vfs_passthrough_count{0};

    void Record(
        std::string_view op,
        std::string_view path,
        std::string_view target,
        uint64_t ts_ms) noexcept;

    [[nodiscard]] std::vector<VfsTraceEvent> SnapshotRecent() const;
    void Reset() noexcept;

private:
    mutable SRWLOCK lock_ = SRWLOCK_INIT;
    PodSlot slots_[kCapacity]{};
    uint64_t write_seq_ = 0;
};

}  // namespace molo::vfs
