#include "molo/vfs_hooks.hpp"

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <winternl.h>

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstring>
#include <deque>
#include <mutex>
#include <new>
#include <safetyhook.hpp>
#include <string>
#include <string_view>
#include <unordered_map>
#include <unordered_set>
#include <vector>

#include "molo/win32_raii.hpp"

namespace molo::vfs {

namespace {

constexpr NTSTATUS kStatusSuccess = static_cast<NTSTATUS>(0x00000000L);
constexpr NTSTATUS kStatusBufferOverflow = static_cast<NTSTATUS>(0x80000005L);
constexpr NTSTATUS kStatusNoMoreFiles = static_cast<NTSTATUS>(0x80000006L);
constexpr NTSTATUS kStatusInfoLengthMismatch = static_cast<NTSTATUS>(0xC0000004L);
constexpr NTSTATUS kStatusAccessViolation = static_cast<NTSTATUS>(0xC0000005L);
constexpr NTSTATUS kStatusNoSuchFile = static_cast<NTSTATUS>(0xC000000FL);
constexpr NTSTATUS kStatusAccessDenied = static_cast<NTSTATUS>(0xC0000022L);
constexpr NTSTATUS kStatusObjectNameNotFound = static_cast<NTSTATUS>(0xC0000034L);
constexpr NTSTATUS kStatusObjectNameCollision = static_cast<NTSTATUS>(0xC0000035L);
constexpr NTSTATUS kStatusNotSameDevice = static_cast<NTSTATUS>(0xC00000D4L);

struct FILE_BASIC_INFORMATION_NT {
    LARGE_INTEGER CreationTime;
    LARGE_INTEGER LastAccessTime;
    LARGE_INTEGER LastWriteTime;
    LARGE_INTEGER ChangeTime;
    ULONG FileAttributes;
    ULONG Reserved;
};

struct FILE_NETWORK_OPEN_INFORMATION_NT {
    LARGE_INTEGER CreationTime;
    LARGE_INTEGER LastAccessTime;
    LARGE_INTEGER LastWriteTime;
    LARGE_INTEGER ChangeTime;
    LARGE_INTEGER AllocationSize;
    LARGE_INTEGER EndOfFile;
    ULONG FileAttributes;
    ULONG Reserved;
};

using NtCreateFileFn = NTSTATUS(NTAPI*)(
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    PLARGE_INTEGER AllocationSize,
    ULONG FileAttributes,
    ULONG ShareAccess,
    ULONG CreateDisposition,
    ULONG CreateOptions,
    PVOID EaBuffer,
    ULONG EaLength);

using NtOpenFileFn = NTSTATUS(NTAPI*)(
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    ULONG ShareAccess,
    ULONG OpenOptions);

using NtQueryAttributesFileFn = NTSTATUS(NTAPI*)(
    POBJECT_ATTRIBUTES ObjectAttributes,
    FILE_BASIC_INFORMATION_NT* FileInformation);

using NtQueryFullAttributesFileFn = NTSTATUS(NTAPI*)(
    POBJECT_ATTRIBUTES ObjectAttributes,
    FILE_NETWORK_OPEN_INFORMATION_NT* FileInformation);

using NtQueryDirectoryFileFn = NTSTATUS(NTAPI*)(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_APC_ROUTINE ApcRoutine,
    PVOID ApcContext,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass,
    BOOLEAN ReturnSingleEntry,
    PUNICODE_STRING FileName,
    BOOLEAN RestartScan);

using NtQueryDirectoryFileExFn = NTSTATUS(NTAPI*)(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_APC_ROUTINE ApcRoutine,
    PVOID ApcContext,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass,
    ULONG QueryFlags,
    PUNICODE_STRING FileName);

using NtSetInformationFileFn = NTSTATUS(NTAPI*)(
    HANDLE FileHandle,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass);

using NtReadFileFn = NTSTATUS(NTAPI*)(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_APC_ROUTINE ApcRoutine,
    PVOID ApcContext,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID Buffer,
    ULONG Length,
    PLARGE_INTEGER ByteOffset,
    PULONG Key);

using NtCloseFn = NTSTATUS(NTAPI*)(HANDLE Handle);

struct PreFoldedLayer {
    std::wstring source_nt_prefix;  // `\??\...` without trailing slash
    int32_t priority = 100;
    std::string plugin_id;
};

struct DirEntry {
    std::wstring name;
    std::wstring folded_name;
    LARGE_INTEGER creation_time{};
    LARGE_INTEGER last_access_time{};
    LARGE_INTEGER last_write_time{};
    LARGE_INTEGER change_time{};
    LARGE_INTEGER end_of_file{};
    LARGE_INTEGER allocation_size{};
    ULONG attributes = 0;
    uint64_t file_id_lo = 0;
    uint64_t file_id_hi = 0;
};

struct DirHandleState {
    std::atomic<uint32_t> refcount{1};
    SRWLOCK lock = SRWLOCK_INIT;
    Zone virtual_zone = Zone::Passthrough;
    std::wstring folded_virtual_rel;
    bool initialized = false;
    bool has_returned_any = false;
    std::wstring sticky_pattern;
    std::vector<DirEntry> entries;
    size_t cursor = 0;

    void AddRef() noexcept { refcount.fetch_add(1, std::memory_order_relaxed); }
    void Release() noexcept {
        if (refcount.fetch_sub(1, std::memory_order_acq_rel) == 1) {
            delete this;
        }
    }
};

struct VfsHandleSlot {
    Zone zone = Zone::Passthrough;
    Zone virtual_zone = Zone::Passthrough;
    std::wstring folded_virtual_rel;
    std::wstring folded_virtual_nt;
    std::wstring physical_nt;
    bool is_protected = false;
    bool is_overwrite = false;
    bool is_directory = false;
    bool is_saves_write = false;
    bool requested_delete = false;
    bool opened_delete_on_close = false;
    bool delete_on_close = false;
    bool whiteout_committed = false;
    bool has_read_data = false;
    OverwritePathState* ow_state = nullptr;
    DirHandleState* dir_state = nullptr;
};

struct ImmortalVfsRuntime {
    SRWLOCK srwlock = SRWLOCK_INIT;
    std::mutex install_mu;

    safetyhook::InlineHook h_create;
    safetyhook::InlineHook h_open;
    safetyhook::InlineHook h_query_attr;
    safetyhook::InlineHook h_query_full;
    safetyhook::InlineHook h_query_dir;
    safetyhook::InlineHook h_query_dir_ex;
    safetyhook::InlineHook h_set_info;
    safetyhook::InlineHook h_close;

    VfsManifest manifest;
    ZoneTable zones;
    VfsMode mode = VfsMode::Disabled;
    uint32_t rules_count = 0;

    std::wstring game_data_nt;
    std::wstring docs_ini_nt;
    std::wstring plugins_txt_nt;
    std::wstring overwrite_nt;
    std::wstring vfs_dirs_nt;
    std::wstring xnvse_shim_nt;

    std::vector<PreFoldedLayer> data_layers;
    std::vector<PreFoldedLayer> docs_ini_layers;
    std::vector<PreFoldedLayer> plugins_txt_layers;

    std::unordered_set<std::wstring> whiteouts;
    OverwritePathStatePool ow_pool;
    std::unordered_map<std::wstring, OverwritePathState*> ow_path_map;
    std::unordered_map<HANDLE, VfsHandleSlot> handle_table;

    TelemetryRing telemetry;

    SRWLOCK save_ring_lock = SRWLOCK_INIT;
    std::deque<VfsSaveEvent> save_events;
};

std::atomic<bool> g_vfs_armed{false};
std::atomic<bool> g_hooks_installed{false};
std::atomic<size_t> g_active_vfs_handles{0};
std::atomic<uint64_t> g_cow_seq{1};
std::atomic<bool> g_sim_cross_volume{false};
std::atomic<bool> g_sim_cross_vol_src_del_fail{false};

std::atomic<NtCreateFileFn> g_orig_NtCreateFile{nullptr};
std::atomic<NtOpenFileFn> g_orig_NtOpenFile{nullptr};
std::atomic<NtQueryAttributesFileFn> g_orig_NtQueryAttributesFile{nullptr};
std::atomic<NtQueryFullAttributesFileFn> g_orig_NtQueryFullAttributesFile{nullptr};
std::atomic<NtQueryDirectoryFileFn> g_orig_NtQueryDirectoryFile{nullptr};
std::atomic<NtQueryDirectoryFileExFn> g_orig_NtQueryDirectoryFileEx{nullptr};
std::atomic<NtSetInformationFileFn> g_orig_NtSetInformationFile{nullptr};
std::atomic<NtReadFileFn> g_orig_NtReadFile{nullptr};
std::atomic<NtCloseFn> g_orig_NtClose{nullptr};

std::atomic<ImmortalVfsRuntime*> g_runtime{nullptr};

ImmortalVfsRuntime* GetOrCreateRuntime() noexcept {
    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt != nullptr) {
        return rt;
    }
    auto* created = new (std::nothrow) ImmortalVfsRuntime();
    if (created == nullptr) {
        return nullptr;
    }
    ImmortalVfsRuntime* expected = nullptr;
    if (!g_runtime.compare_exchange_strong(
            expected, created, std::memory_order_acq_rel, std::memory_order_acquire)) {
        delete created;
        return expected;
    }
    return created;
}

uint64_t NowUnixMs() noexcept {
    const auto now = std::chrono::system_clock::now().time_since_epoch();
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::milliseconds>(now).count());
}

std::wstring Win32FromNtPath(std::wstring_view nt_path) {
    if (nt_path.size() >= 4 && nt_path[0] == L'\\' && nt_path[1] == L'?' && nt_path[2] == L'?' &&
        nt_path[3] == L'\\') {
        return std::wstring(nt_path.substr(4));
    }
    return std::wstring(nt_path);
}

std::wstring MakeWhiteoutKey(Zone zone, std::wstring_view folded_rel) {
    std::wstring key;
    switch (zone) {
        case Zone::GameData:
            key.assign(L"data:");
            break;
        case Zone::DocsIni:
            key.assign(L"docs_ini:");
            break;
        case Zone::PluginsTxt:
            key.assign(L"plugins_txt:");
            break;
        default:
            key.assign(L"other:");
            break;
    }
    key.append(folded_rel);
    return key;
}

std::wstring BuildOverwriteNtPath(
    const ImmortalVfsRuntime& rt,
    Zone zone,
    std::wstring_view rel) {
    std::wstring out = rt.overwrite_nt;
    switch (zone) {
        case Zone::GameData:
            out.append(L"\\Data");
            if (!rel.empty()) {
                out.push_back(L'\\');
                out.append(rel);
            }
            break;
        case Zone::DocsIni:
            out.append(L"\\docs_ini");
            if (!rel.empty()) {
                out.push_back(L'\\');
                out.append(rel);
            }
            break;
        case Zone::PluginsTxt:
            out.append(L"\\plugins_txt\\plugins.txt");
            break;
        default:
            if (!rel.empty()) {
                out.push_back(L'\\');
                out.append(rel);
            }
            break;
    }
    return out;
}

std::wstring BuildBaseLowerNtPath(
    const ImmortalVfsRuntime& rt,
    Zone zone,
    std::wstring_view rel) {
    std::wstring out;
    switch (zone) {
        case Zone::GameData:
            out = rt.game_data_nt;
            if (!rel.empty()) {
                out.push_back(L'\\');
                out.append(rel);
            }
            break;
        case Zone::DocsIni:
            out = rt.docs_ini_nt;
            if (!rel.empty()) {
                out.push_back(L'\\');
                out.append(rel);
            }
            break;
        case Zone::PluginsTxt:
            out = rt.plugins_txt_nt;
            break;
        default:
            break;
    }
    return out;
}

bool ParseOverwriteRel(
    std::wstring_view ow_rel,
    Zone& out_shadow_zone,
    std::wstring_view& out_shadow_rel) noexcept {
    if (ow_rel.size() > 5 && ow_rel.substr(0, 5) == L"data\\") {
        out_shadow_zone = Zone::GameData;
        out_shadow_rel = ow_rel.substr(5);
        return true;
    }
    if (ow_rel.size() > 9 && ow_rel.substr(0, 9) == L"docs_ini\\") {
        out_shadow_zone = Zone::DocsIni;
        out_shadow_rel = ow_rel.substr(9);
        return true;
    }
    if (ow_rel == L"plugins_txt\\plugins.txt") {
        out_shadow_zone = Zone::PluginsTxt;
        out_shadow_rel = L"plugins.txt";
        return true;
    }
    return false;
}

bool IsVirtualNvseDir(Zone zone, std::wstring_view folded_rel) noexcept {
    return zone == Zone::GameData &&
           (folded_rel == L"nvse" || folded_rel == L"nvse\\plugins");
}

bool IsVirtualXnvseShim(Zone zone, std::wstring_view folded_rel) noexcept {
    return zone == Zone::GameData && folded_rel == L"nvse\\plugins\\molo_xnvse_shim.dll";
}

// Queries physical NTFS attributes using unhooked g_orig_NtQueryAttributesFile strictly OUTSIDE g_vfs_srwlock.
bool QueryPhysicalAttrsRaw(std::wstring_view nt_path, ULONG* out_attrs = nullptr) noexcept {
    const auto fn = g_orig_NtQueryAttributesFile.load(std::memory_order_acquire);
    if (fn == nullptr || nt_path.empty() || nt_path.size() >= kMaxVfsPathChars) {
        return false;
    }
    wchar_t buf[kMaxVfsPathChars]{};
    std::wmemcpy(buf, nt_path.data(), nt_path.size());
    buf[nt_path.size()] = L'\0';

    UNICODE_STRING u{};
    u.Buffer = buf;
    u.Length = static_cast<USHORT>(nt_path.size() * sizeof(wchar_t));
    u.MaximumLength = static_cast<USHORT>((nt_path.size() + 1) * sizeof(wchar_t));
    OBJECT_ATTRIBUTES oa{};
    InitializeObjectAttributes(&oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);

    FILE_BASIC_INFORMATION_NT info{};
    const NTSTATUS st = fn(&oa, &info);
    if (!NT_SUCCESS(st)) {
        return false;
    }
    if (out_attrs != nullptr) {
        *out_attrs = info.FileAttributes;
    }
    return true;
}

void EnsureDirRecursiveWin32(const std::wstring& win32_dir) noexcept {
    if (win32_dir.size() < 3) {
        return;
    }
    ReentrancyGuard guard;
    if (::GetFileAttributesW(win32_dir.c_str()) != INVALID_FILE_ATTRIBUTES) {
        return;
    }
    std::wstring cur;
    cur.reserve(win32_dir.size());
    for (size_t i = 0; i < win32_dir.size(); ++i) {
        cur.push_back(win32_dir[i]);
        if (win32_dir[i] == L'\\' && cur.size() > 3) {
            ::CreateDirectoryW(cur.c_str(), nullptr);
        }
    }
    ::CreateDirectoryW(cur.c_str(), nullptr);
}

void EnsureParentDirsForNtFile(std::wstring_view nt_path) noexcept {
    const std::wstring win32 = Win32FromNtPath(nt_path);
    const size_t slash = win32.find_last_of(L'\\');
    if (slash != std::wstring::npos && slash >= 3) {
        EnsureDirRecursiveWin32(win32.substr(0, slash));
    }
}

bool CopyOnWriteToOverwrite(
    ImmortalVfsRuntime& rt,
    std::wstring_view src_nt,
    std::wstring_view dst_overwrite_nt) noexcept {
    ReentrancyGuard guard;
    EnsureParentDirsForNtFile(dst_overwrite_nt);
    const std::wstring src_w = Win32FromNtPath(src_nt);
    const std::wstring dst_w = Win32FromNtPath(dst_overwrite_nt);
    const uint64_t seq = g_cow_seq.fetch_add(1, std::memory_order_relaxed);
    const std::wstring tmp_w = dst_w + L".molo_cow_" + std::to_wstring(::GetCurrentThreadId()) +
                               L"_" + std::to_wstring(seq) + L".tmp";

    if (!::CopyFileW(src_w.c_str(), tmp_w.c_str(), FALSE)) {
        return false;
    }
    const DWORD attrs = ::GetFileAttributesW(tmp_w.c_str());
    if (attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_READONLY) != 0) {
        ::SetFileAttributesW(tmp_w.c_str(), attrs & ~FILE_ATTRIBUTE_READONLY);
    }

    // Publish atomically WITHOUT MOVEFILE_REPLACE_EXISTING so concurrent CoW never clobbers a live file
    if (!::MoveFileExW(tmp_w.c_str(), dst_w.c_str(), MOVEFILE_WRITE_THROUGH)) {
        const DWORD err = ::GetLastError();
        ::DeleteFileW(tmp_w.c_str());
        if (err != ERROR_ALREADY_EXISTS && err != ERROR_FILE_EXISTS) {
            return false;
        }
    }
    rt.telemetry.vfs_cow_count.fetch_add(1, std::memory_order_relaxed);
    return true;
}

bool LookupHandleRootDir(
    HANDLE root_dir,
    wchar_t (&out_buf)[kMaxVfsPathChars],
    size_t& out_len) noexcept {
    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr || root_dir == nullptr) {
        return false;
    }
    ::AcquireSRWLockShared(&rt->srwlock);
    const auto it = rt->handle_table.find(root_dir);
    bool found = false;
    if (it != rt->handle_table.end() && !it->second.folded_virtual_nt.empty() &&
        it->second.folded_virtual_nt.size() < kMaxVfsPathChars) {
        out_len = it->second.folded_virtual_nt.size();
        std::wmemcpy(out_buf, it->second.folded_virtual_nt.data(), out_len);
        out_buf[out_len] = L'\0';
        found = true;
    }
    ::ReleaseSRWLockShared(&rt->srwlock);
    return found;
}

enum class ResolvedKind : uint8_t {
    NotFound = 0,
    Overwrite = 1,
    ProtectedLower = 2,
    VirtualBackingDir = 3,
    VirtualShim = 4,
};

struct ResolvedTarget {
    ResolvedKind kind = ResolvedKind::NotFound;
    std::wstring physical_nt;
    ULONG attrs = 0;
};

bool IsWhitedOut(ImmortalVfsRuntime& rt, Zone zone, std::wstring_view folded_rel) {
    const std::wstring key = MakeWhiteoutKey(zone, folded_rel);
    ::AcquireSRWLockShared(&rt.srwlock);
    const bool hit = (rt.whiteouts.find(key) != rt.whiteouts.end());
    ::ReleaseSRWLockShared(&rt.srwlock);
    return hit;
}

void AddWhiteout(ImmortalVfsRuntime& rt, Zone zone, std::wstring_view folded_rel) {
    const std::wstring key = MakeWhiteoutKey(zone, folded_rel);
    ::AcquireSRWLockExclusive(&rt.srwlock);
    const auto [_, inserted] = rt.whiteouts.insert(key);
    ::ReleaseSRWLockExclusive(&rt.srwlock);
    if (inserted) {
        rt.telemetry.vfs_whiteouts.fetch_add(1, std::memory_order_relaxed);
    }
}

void ClearWhiteout(ImmortalVfsRuntime& rt, Zone zone, std::wstring_view folded_rel) {
    const std::wstring key = MakeWhiteoutKey(zone, folded_rel);
    ::AcquireSRWLockExclusive(&rt.srwlock);
    rt.whiteouts.erase(key);
    ::ReleaseSRWLockExclusive(&rt.srwlock);
}

// Resolves a virtual protected-zone path strictly OUTSIDE g_vfs_srwlock (taking brief shared snapshots).
ResolvedTarget ResolveVirtualProtectedPath(
    ImmortalVfsRuntime& rt,
    Zone zone,
    std::wstring_view folded_rel,
    bool allow_virtual_backing_dir) {
    ResolvedTarget res{};

    // 1. Virtual molo_xnvse_shim.dll ALWAYS wins over any file on disk (even over overwrite or lower!)
    if (IsVirtualXnvseShim(zone, folded_rel)) {
        std::wstring shim_nt;
        ::AcquireSRWLockShared(&rt.srwlock);
        shim_nt = rt.xnvse_shim_nt;
        ::ReleaseSRWLockShared(&rt.srwlock);
        if (!shim_nt.empty() && QueryPhysicalAttrsRaw(shim_nt, &res.attrs)) {
            res.kind = ResolvedKind::VirtualShim;
            res.physical_nt = std::move(shim_nt);
            return res;
        }
    }

    // 2. Overwrite layer
    const std::wstring ow_nt = BuildOverwriteNtPath(rt, zone, folded_rel);
    if (QueryPhysicalAttrsRaw(ow_nt, &res.attrs)) {
        res.kind = ResolvedKind::Overwrite;
        res.physical_nt = ow_nt;
        return res;
    }

    // 3. Mod layers (highest priority first)
    std::vector<std::wstring> candidate_layers;
    ::AcquireSRWLockShared(&rt.srwlock);
    const auto* layer_vec = (zone == Zone::GameData)     ? &rt.data_layers
                            : (zone == Zone::DocsIni)    ? &rt.docs_ini_layers
                            : (zone == Zone::PluginsTxt) ? &rt.plugins_txt_layers
                                                         : nullptr;
    if (layer_vec != nullptr) {
        candidate_layers.reserve(layer_vec->size());
        for (auto it = layer_vec->rbegin(); it != layer_vec->rend(); ++it) {
            std::wstring p = it->source_nt_prefix;
            if (!folded_rel.empty()) {
                p.push_back(L'\\');
                p.append(folded_rel);
            }
            candidate_layers.push_back(std::move(p));
        }
    }
    ::ReleaseSRWLockShared(&rt.srwlock);

    for (const auto& cand : candidate_layers) {
        if (QueryPhysicalAttrsRaw(cand, &res.attrs)) {
            res.kind = ResolvedKind::ProtectedLower;
            res.physical_nt = cand;
            return res;
        }
    }

    // 4. Base lower installation / docs / plugins.txt
    const std::wstring base_nt = BuildBaseLowerNtPath(rt, zone, folded_rel);
    if (!base_nt.empty() && QueryPhysicalAttrsRaw(base_nt, &res.attrs)) {
        res.kind = ResolvedKind::ProtectedLower;
        res.physical_nt = base_nt;
        return res;
    }

    // 5. Virtual missing directories Data\NVSE and Data\NVSE\Plugins (read-only backing dirs in runtime\vfs-dirs)
    if (allow_virtual_backing_dir && IsVirtualNvseDir(zone, folded_rel) && !rt.vfs_dirs_nt.empty()) {
        std::wstring vdir = rt.vfs_dirs_nt + L"\\Data\\" + std::wstring(folded_rel);
        EnsureDirRecursiveWin32(Win32FromNtPath(vdir));
        if (QueryPhysicalAttrsRaw(vdir, &res.attrs)) {
            res.kind = ResolvedKind::VirtualBackingDir;
            res.physical_nt = std::move(vdir);
            return res;
        }
    }

    return res;
}

bool IsProtectedZone(Zone z) noexcept {
    return z == Zone::GameData || z == Zone::DocsIni || z == Zone::PluginsTxt;
}

bool IsCreatingDisposition(ULONG disp) noexcept {
    return disp == FILE_CREATE || disp == FILE_OPEN_IF || disp == FILE_OVERWRITE_IF ||
           disp == FILE_SUPERSEDE;
}

bool HasExplicitCowWriteAccess(Zone zone, ACCESS_MASK access) noexcept {
    constexpr ACCESS_MASK kFileWriteBits =
        GENERIC_WRITE | GENERIC_ALL | FILE_WRITE_DATA | FILE_APPEND_DATA;
    if ((access & kFileWriteBits) != 0) {
        return true;
    }
    if (zone == Zone::DocsIni && (access & FILE_WRITE_ATTRIBUTES) != 0) {
        return true;
    }
    return false;
}

ACCESS_MASK StripProtectedWriteAndDeleteAccess(ACCESS_MASK access, bool is_directory) noexcept {
    ACCESS_MASK out = access;
    if ((out & MAXIMUM_ALLOWED) != 0) {
        out &= ~MAXIMUM_ALLOWED;
        out |= (FILE_GENERIC_READ | FILE_EXECUTE | READ_CONTROL | SYNCHRONIZE);
    }
    out &= ~(DELETE | FILE_WRITE_ATTRIBUTES | FILE_WRITE_EA | WRITE_DAC | WRITE_OWNER |
             GENERIC_ALL | GENERIC_WRITE | FILE_WRITE_DATA | FILE_APPEND_DATA);
    if (is_directory) {
        out &= ~FILE_DELETE_CHILD;
    }
    if ((out & ~SYNCHRONIZE) == 0) {
        out |= FILE_READ_ATTRIBUTES;
    }
    return out;
}

NTSTATUS ForwardCreateOrOpenOnNtPath(
    bool is_create_file,
    std::wstring_view target_nt,
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES OrigOa,
    PIO_STATUS_BLOCK IoStatusBlock,
    PLARGE_INTEGER AllocationSize,
    ULONG FileAttributes,
    ULONG ShareAccess,
    ULONG CreateDisposition,
    ULONG CreateOptions,
    PVOID EaBuffer,
    ULONG EaLength) noexcept {
    if (target_nt.empty() || target_nt.size() >= kMaxVfsPathChars) {
        return kStatusObjectNameNotFound;
    }
    wchar_t path_buf[kMaxVfsPathChars]{};
    std::wmemcpy(path_buf, target_nt.data(), target_nt.size());
    path_buf[target_nt.size()] = L'\0';

    UNICODE_STRING u{};
    u.Buffer = path_buf;
    u.Length = static_cast<USHORT>(target_nt.size() * sizeof(wchar_t));
    u.MaximumLength = static_cast<USHORT>((target_nt.size() + 1) * sizeof(wchar_t));

    OBJECT_ATTRIBUTES local_oa{};
    local_oa.Length = sizeof(OBJECT_ATTRIBUTES);
    local_oa.RootDirectory = nullptr;
    local_oa.ObjectName = &u;
    local_oa.Attributes = (OrigOa != nullptr ? OrigOa->Attributes : OBJ_CASE_INSENSITIVE) | OBJ_CASE_INSENSITIVE;
    local_oa.SecurityDescriptor = (OrigOa != nullptr) ? OrigOa->SecurityDescriptor : nullptr;
    local_oa.SecurityQualityOfService = (OrigOa != nullptr) ? OrigOa->SecurityQualityOfService : nullptr;

    if (is_create_file) {
        const auto fn = g_orig_NtCreateFile.load(std::memory_order_acquire);
        return fn(
            FileHandle, DesiredAccess, &local_oa, IoStatusBlock, AllocationSize, FileAttributes,
            ShareAccess, CreateDisposition, CreateOptions, EaBuffer, EaLength);
    }
    const auto fn = g_orig_NtOpenFile.load(std::memory_order_acquire);
    return fn(FileHandle, DesiredAccess, &local_oa, IoStatusBlock, ShareAccess, CreateOptions);
}

void RegisterHandleSlot(ImmortalVfsRuntime& rt, HANDLE h, VfsHandleSlot slot) {
    if (h == nullptr || h == INVALID_HANDLE_VALUE) {
        return;
    }
    // CRITICAL #5 fix: perform all path normalization & 8.3 expansion STRICTLY OUTSIDE g_vfs_srwlock!
    std::wstring ow_key;
    if (slot.is_overwrite && !slot.physical_nt.empty()) {
        wchar_t ow_folded[kMaxVfsPathChars]{};
        size_t ow_len = 0;
        if (NormalizeWin32ToFoldedNtPath(Win32FromNtPath(slot.physical_nt), ow_folded, ow_len)) {
            ow_key.assign(ow_folded, ow_len);
        }
    }

    ::AcquireSRWLockExclusive(&rt.srwlock);
    if (!ow_key.empty()) {
        auto it = rt.ow_path_map.find(ow_key);
        OverwritePathState* ps = nullptr;
        if (it != rt.ow_path_map.end()) {
            ps = it->second;
        } else {
            ps = rt.ow_pool.Acquire(ow_key);
            if (ps != nullptr) {
                rt.ow_path_map.emplace(std::move(ow_key), ps);
            }
        }
        if (ps != nullptr) {
            ps->open_count += 1;
            slot.ow_state = ps;
        }
    }
    rt.handle_table[h] = std::move(slot);
    g_active_vfs_handles.store(rt.handle_table.size(), std::memory_order_release);
    ::ReleaseSRWLockExclusive(&rt.srwlock);
}

NTSTATUS HandleCreateOrOpen(
    bool is_create_file,
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    PLARGE_INTEGER AllocationSize,
    ULONG FileAttributes,
    ULONG ShareAccess,
    ULONG CreateDisposition,
    ULONG CreateOptions,
    PVOID EaBuffer,
    ULONG EaLength) noexcept {
    auto call_orig = [&]() -> NTSTATUS {
        if (is_create_file) {
            return g_orig_NtCreateFile.load(std::memory_order_acquire)(
                FileHandle, DesiredAccess, ObjectAttributes, IoStatusBlock, AllocationSize,
                FileAttributes, ShareAccess, CreateDisposition, CreateOptions, EaBuffer, EaLength);
        }
        return g_orig_NtOpenFile.load(std::memory_order_acquire)(
            FileHandle, DesiredAccess, ObjectAttributes, IoStatusBlock, ShareAccess, CreateOptions);
    };

    if (!g_vfs_armed.load(std::memory_order_acquire) || IsDllShutdownInProgress() ||
        IsVfsReentrant() || ObjectAttributes == nullptr ||
        (CreateOptions & FILE_OPEN_BY_FILE_ID) != 0) {
        return call_orig();
    }

    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return call_orig();
    }

    wchar_t folded_buf[kMaxVfsPathChars]{};
    size_t folded_len = 0;
    if (!NormalizeAndFoldNtPath(
            ObjectAttributes->RootDirectory, ObjectAttributes->ObjectName, folded_buf, folded_len,
            &LookupHandleRootDir)) {
        rt->telemetry.vfs_passthrough_count.fetch_add(1, std::memory_order_relaxed);
        return call_orig();
    }

    const std::wstring_view folded_nt(folded_buf, folded_len);
    std::wstring_view rel;
    const Zone zone = rt->zones.Classify(folded_nt, rel);

    if (zone == Zone::Passthrough) {
        rt->telemetry.vfs_passthrough_count.fetch_add(1, std::memory_order_relaxed);
        return call_orig();
    }

    // Passive Saves\ observation: NEVER redirect to overwrite\!
    if (zone == Zone::SavesPassive) {
        const NTSTATUS st = call_orig();
        if (NT_SUCCESS(st) && FileHandle != nullptr && *FileHandle != nullptr) {
            const bool is_write =
                (DesiredAccess & (GENERIC_WRITE | GENERIC_ALL | FILE_WRITE_DATA | FILE_APPEND_DATA)) !=
                    0 ||
                IsCreatingDisposition(CreateDisposition) || CreateDisposition == FILE_OVERWRITE;
            const bool is_rename_delete = (DesiredAccess & DELETE) != 0;
            if (is_write || is_rename_delete) {
                VfsHandleSlot slot{};
                slot.zone = Zone::SavesPassive;
                slot.virtual_zone = Zone::SavesPassive;
                slot.folded_virtual_rel.assign(rel);
                slot.folded_virtual_nt.assign(folded_nt);
                slot.physical_nt.assign(folded_nt);
                slot.is_saves_write = is_write;
                RegisterHandleSlot(*rt, *FileHandle, std::move(slot));
            }
        }
        return st;
    }

    // Direct open inside overwrite\: track OverwritePathState & shadow mapping
    if (zone == Zone::Overwrite) {
        const NTSTATUS st = call_orig();
        if (NT_SUCCESS(st) && FileHandle != nullptr && *FileHandle != nullptr) {
            VfsHandleSlot slot{};
            slot.zone = Zone::Overwrite;
            slot.physical_nt.assign(folded_nt);
            slot.folded_virtual_nt.assign(folded_nt);
            slot.is_overwrite = true;
            slot.requested_delete =
                (DesiredAccess & (DELETE | GENERIC_ALL)) != 0 ||
                (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
            slot.opened_delete_on_close = (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
            slot.has_read_data =
                (DesiredAccess & (GENERIC_READ | GENERIC_ALL | FILE_READ_DATA)) != 0;
            Zone shadow_z = Zone::Passthrough;
            std::wstring_view shadow_r;
            if (ParseOverwriteRel(rel, shadow_z, shadow_r)) {
                slot.virtual_zone = shadow_z;
                slot.folded_virtual_rel.assign(shadow_r);
            }
            RegisterHandleSlot(*rt, *FileHandle, std::move(slot));
        }
        return st;
    }

    // Protected read-only zones: GameData, DocsIni, PluginsTxt
    rt->telemetry.vfs_hits.fetch_add(1, std::memory_order_relaxed);
    const bool whited_out = IsWhitedOut(*rt, zone, rel);
    const bool wants_dir_only = (CreateOptions & FILE_DIRECTORY_FILE) != 0;

    // Whiteout check MUST happen BEFORE stripping DELETE or opening lower layers!
    if (whited_out) {
        if (CreateDisposition == FILE_OPEN || CreateDisposition == FILE_OVERWRITE) {
            return kStatusObjectNameNotFound;
        }
        // FILE_CREATE, FILE_OPEN_IF, FILE_OVERWRITE_IF, FILE_SUPERSEDE -> create fresh in overwrite\ and clear whiteout!
        const std::wstring ow_nt = BuildOverwriteNtPath(*rt, zone, rel);
        EnsureParentDirsForNtFile(ow_nt);
        const NTSTATUS st = ForwardCreateOrOpenOnNtPath(
            is_create_file, ow_nt, FileHandle, DesiredAccess, ObjectAttributes, IoStatusBlock,
            AllocationSize, FileAttributes & ~FILE_ATTRIBUTE_READONLY, ShareAccess,
            CreateDisposition, CreateOptions, EaBuffer, EaLength);
        if (NT_SUCCESS(st)) {
            ClearWhiteout(*rt, zone, rel);
            if (FileHandle != nullptr && *FileHandle != nullptr) {
                VfsHandleSlot slot{};
                slot.zone = Zone::Overwrite;
                slot.virtual_zone = zone;
                slot.folded_virtual_rel.assign(rel);
                slot.folded_virtual_nt.assign(folded_nt);
                slot.physical_nt = ow_nt;
                slot.is_overwrite = true;
                slot.is_directory = wants_dir_only;
                slot.requested_delete =
                    (DesiredAccess & (DELETE | GENERIC_ALL)) != 0 ||
                    (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
                slot.opened_delete_on_close = (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
                slot.has_read_data =
                    (DesiredAccess & (GENERIC_READ | GENERIC_ALL | FILE_READ_DATA)) != 0;
                RegisterHandleSlot(*rt, *FileHandle, std::move(slot));
            }
        }
        return st;
    }

    const ResolvedTarget resolved =
        ResolveVirtualProtectedPath(*rt, zone, rel, /*allow_virtual_backing_dir=*/!IsCreatingDisposition(CreateDisposition) || wants_dir_only);

    // Non-existent path in protected zone
    if (resolved.kind == ResolvedKind::NotFound) {
        if (IsCreatingDisposition(CreateDisposition)) {
            // B1: ANY creating disposition on non-existent protected path -> UNCONDITIONALLY redirect to overwrite\ regardless of DesiredAccess!
            const std::wstring ow_nt = BuildOverwriteNtPath(*rt, zone, rel);
            EnsureParentDirsForNtFile(ow_nt);
            const NTSTATUS st = ForwardCreateOrOpenOnNtPath(
                is_create_file, ow_nt, FileHandle, DesiredAccess, ObjectAttributes, IoStatusBlock,
                AllocationSize, FileAttributes & ~FILE_ATTRIBUTE_READONLY, ShareAccess,
                CreateDisposition, CreateOptions, EaBuffer, EaLength);
            if (NT_SUCCESS(st) && FileHandle != nullptr && *FileHandle != nullptr) {
                rt->telemetry.Record(
                    "create", WideToUtf8(std::wstring(rel)), WideToUtf8(ow_nt), NowUnixMs());
                VfsHandleSlot slot{};
                slot.zone = Zone::Overwrite;
                slot.virtual_zone = zone;
                slot.folded_virtual_rel.assign(rel);
                slot.folded_virtual_nt.assign(folded_nt);
                slot.physical_nt = ow_nt;
                slot.is_overwrite = true;
                slot.is_directory = wants_dir_only;
                slot.requested_delete =
                    (DesiredAccess & (DELETE | GENERIC_ALL)) != 0 ||
                    (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
                slot.opened_delete_on_close = (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
                slot.has_read_data =
                    (DesiredAccess & (GENERIC_READ | GENERIC_ALL | FILE_READ_DATA)) != 0;
                RegisterHandleSlot(*rt, *FileHandle, std::move(slot));
            }
            return st;
        }
        return kStatusObjectNameNotFound;
    }

    // Existing path: check FILE_CREATE collision
    if (CreateDisposition == FILE_CREATE) {
        return kStatusObjectNameCollision;
    }

    const bool is_dir = (resolved.attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;

    // Already in overwrite\ layer -> forward directly to overwrite\ and track
    if (resolved.kind == ResolvedKind::Overwrite) {
        const NTSTATUS st = ForwardCreateOrOpenOnNtPath(
            is_create_file, resolved.physical_nt, FileHandle, DesiredAccess, ObjectAttributes,
            IoStatusBlock, AllocationSize, FileAttributes & ~FILE_ATTRIBUTE_READONLY, ShareAccess,
            CreateDisposition, CreateOptions, EaBuffer, EaLength);
        if (NT_SUCCESS(st) && FileHandle != nullptr && *FileHandle != nullptr) {
            VfsHandleSlot slot{};
            slot.zone = Zone::Overwrite;
            slot.virtual_zone = zone;
            slot.folded_virtual_rel.assign(rel);
            slot.folded_virtual_nt.assign(folded_nt);
            slot.physical_nt = resolved.physical_nt;
            slot.is_overwrite = true;
            slot.is_directory = is_dir;
            slot.requested_delete =
                (DesiredAccess & (DELETE | GENERIC_ALL)) != 0 ||
                (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
            slot.opened_delete_on_close = (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
            slot.has_read_data =
                (DesiredAccess & (GENERIC_READ | GENERIC_ALL | FILE_READ_DATA)) != 0;
            RegisterHandleSlot(*rt, *FileHandle, std::move(slot));
        }
        return st;
    }

    // Existing ProtectedLower / VirtualShim / VirtualBackingDir:
    // 1. FILE_OVERWRITE / FILE_OVERWRITE_IF / FILE_SUPERSEDE on non-directory -> redirect to overwrite\ WITHOUT CoW!
    if (!is_dir && resolved.kind != ResolvedKind::VirtualShim &&
        (CreateDisposition == FILE_OVERWRITE || CreateDisposition == FILE_OVERWRITE_IF ||
         CreateDisposition == FILE_SUPERSEDE)) {
        const std::wstring ow_nt = BuildOverwriteNtPath(*rt, zone, rel);
        EnsureParentDirsForNtFile(ow_nt);
        const ULONG rewritten_disp =
            (CreateDisposition == FILE_OVERWRITE) ? FILE_OVERWRITE_IF : CreateDisposition;
        const NTSTATUS st = ForwardCreateOrOpenOnNtPath(
            is_create_file, ow_nt, FileHandle, DesiredAccess, ObjectAttributes, IoStatusBlock,
            AllocationSize, FileAttributes & ~FILE_ATTRIBUTE_READONLY, ShareAccess, rewritten_disp,
            CreateOptions, EaBuffer, EaLength);
        if (NT_SUCCESS(st) && FileHandle != nullptr && *FileHandle != nullptr) {
            VfsHandleSlot slot{};
            slot.zone = Zone::Overwrite;
            slot.virtual_zone = zone;
            slot.folded_virtual_rel.assign(rel);
            slot.folded_virtual_nt.assign(folded_nt);
            slot.physical_nt = ow_nt;
            slot.is_overwrite = true;
            slot.requested_delete =
                (DesiredAccess & (DELETE | GENERIC_ALL)) != 0 ||
                (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
            slot.opened_delete_on_close = (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
            slot.has_read_data =
                (DesiredAccess & (GENERIC_READ | GENERIC_ALL | FILE_READ_DATA)) != 0;
            RegisterHandleSlot(*rt, *FileHandle, std::move(slot));
        }
        return st;
    }

    // 2. Eager CoW on FILE_OPEN / FILE_OPEN_IF with EXPLICIT write access (NEVER MAXIMUM_ALLOWED!)
    if (!is_dir && resolved.kind != ResolvedKind::VirtualShim &&
        (CreateDisposition == FILE_OPEN || CreateDisposition == FILE_OPEN_IF) &&
        HasExplicitCowWriteAccess(zone, DesiredAccess)) {
        const std::wstring ow_nt = BuildOverwriteNtPath(*rt, zone, rel);
        if (!CopyOnWriteToOverwrite(*rt, resolved.physical_nt, ow_nt)) {
            return kStatusAccessDenied;
        }
        const NTSTATUS st = ForwardCreateOrOpenOnNtPath(
            is_create_file, ow_nt, FileHandle, DesiredAccess, ObjectAttributes, IoStatusBlock,
            AllocationSize, FileAttributes & ~FILE_ATTRIBUTE_READONLY, ShareAccess,
            CreateDisposition, CreateOptions, EaBuffer, EaLength);
        if (NT_SUCCESS(st) && FileHandle != nullptr && *FileHandle != nullptr) {
            rt->telemetry.Record(
                "cow", WideToUtf8(std::wstring(rel)), WideToUtf8(ow_nt), NowUnixMs());
            VfsHandleSlot slot{};
            slot.zone = Zone::Overwrite;
            slot.virtual_zone = zone;
            slot.folded_virtual_rel.assign(rel);
            slot.folded_virtual_nt.assign(folded_nt);
            slot.physical_nt = ow_nt;
            slot.is_overwrite = true;
            slot.requested_delete =
                (DesiredAccess & (DELETE | GENERIC_ALL)) != 0 ||
                (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
            slot.opened_delete_on_close = (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
            slot.has_read_data =
                (DesiredAccess & (GENERIC_READ | GENERIC_ALL | FILE_READ_DATA)) != 0;
            RegisterHandleSlot(*rt, *FileHandle, std::move(slot));
        }
        return st;
    }

    // 3. Non-CoW read-only open of ProtectedLower / VirtualShim / VirtualBackingDir:
    // Strip MAXIMUM_ALLOWED -> read-only, strip DELETE/write/attr flags & FILE_DELETE_ON_CLOSE!
    const bool req_delete = (DesiredAccess & (DELETE | GENERIC_ALL)) != 0 ||
                            (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
    const bool del_on_close = (CreateOptions & FILE_DELETE_ON_CLOSE) != 0;
    const ACCESS_MASK safe_access = StripProtectedWriteAndDeleteAccess(DesiredAccess, is_dir);
    const ULONG safe_options = CreateOptions & ~FILE_DELETE_ON_CLOSE;
    const ULONG safe_disp =
        (CreateDisposition == FILE_OPEN_IF && is_dir) ? FILE_OPEN : CreateDisposition;

    const NTSTATUS st = ForwardCreateOrOpenOnNtPath(
        is_create_file, resolved.physical_nt, FileHandle, safe_access, ObjectAttributes,
        IoStatusBlock, AllocationSize, FileAttributes,
        ShareAccess | FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, safe_disp,
        safe_options, EaBuffer, EaLength);
    if (NT_SUCCESS(st) && FileHandle != nullptr && *FileHandle != nullptr) {
        VfsHandleSlot slot{};
        slot.zone = zone;
        slot.virtual_zone = zone;
        slot.folded_virtual_rel.assign(rel);
        slot.folded_virtual_nt.assign(folded_nt);
        slot.physical_nt = resolved.physical_nt;
        slot.is_protected = true;
        slot.is_directory = is_dir;
        slot.requested_delete = req_delete;
        slot.opened_delete_on_close = del_on_close;
        slot.has_read_data = (safe_access & (GENERIC_READ | FILE_READ_DATA)) != 0;
        RegisterHandleSlot(*rt, *FileHandle, std::move(slot));
    }
    return st;
}

NTSTATUS NTAPI DetourNtCreateFile(
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    PLARGE_INTEGER AllocationSize,
    ULONG FileAttributes,
    ULONG ShareAccess,
    ULONG CreateDisposition,
    ULONG CreateOptions,
    PVOID EaBuffer,
    ULONG EaLength) {
    return HandleCreateOrOpen(
        true, FileHandle, DesiredAccess, ObjectAttributes, IoStatusBlock, AllocationSize,
        FileAttributes, ShareAccess, CreateDisposition, CreateOptions, EaBuffer, EaLength);
}

NTSTATUS NTAPI DetourNtOpenFile(
    PHANDLE FileHandle,
    ACCESS_MASK DesiredAccess,
    POBJECT_ATTRIBUTES ObjectAttributes,
    PIO_STATUS_BLOCK IoStatusBlock,
    ULONG ShareAccess,
    ULONG OpenOptions) {
    return HandleCreateOrOpen(
        false, FileHandle, DesiredAccess, ObjectAttributes, IoStatusBlock, nullptr, 0, ShareAccess,
        FILE_OPEN, OpenOptions, nullptr, 0);
}

NTSTATUS NTAPI DetourNtQueryAttributesFile(
    POBJECT_ATTRIBUTES ObjectAttributes,
    FILE_BASIC_INFORMATION_NT* FileInformation) {
    const auto orig = g_orig_NtQueryAttributesFile.load(std::memory_order_acquire);
    if (!g_vfs_armed.load(std::memory_order_acquire) || IsDllShutdownInProgress() ||
        IsVfsReentrant() || ObjectAttributes == nullptr || FileInformation == nullptr) {
        return orig(ObjectAttributes, FileInformation);
    }

    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return orig(ObjectAttributes, FileInformation);
    }

    wchar_t folded_buf[kMaxVfsPathChars]{};
    size_t folded_len = 0;
    if (!NormalizeAndFoldNtPath(
            ObjectAttributes->RootDirectory, ObjectAttributes->ObjectName, folded_buf, folded_len,
            &LookupHandleRootDir)) {
        return orig(ObjectAttributes, FileInformation);
    }

    std::wstring_view rel;
    const Zone zone = rt->zones.Classify({folded_buf, folded_len}, rel);
    if (!IsProtectedZone(zone)) {
        return orig(ObjectAttributes, FileInformation);
    }

    rt->telemetry.vfs_hits.fetch_add(1, std::memory_order_relaxed);
    if (IsWhitedOut(*rt, zone, rel)) {
        return kStatusObjectNameNotFound;
    }

    const ResolvedTarget resolved =
        ResolveVirtualProtectedPath(*rt, zone, rel, /*allow_virtual_backing_dir=*/true);
    if (resolved.kind == ResolvedKind::NotFound) {
        return kStatusObjectNameNotFound;
    }

    wchar_t target_buf[kMaxVfsPathChars]{};
    if (resolved.physical_nt.size() >= kMaxVfsPathChars) {
        return kStatusObjectNameNotFound;
    }
    std::wmemcpy(target_buf, resolved.physical_nt.data(), resolved.physical_nt.size());
    target_buf[resolved.physical_nt.size()] = L'\0';
    UNICODE_STRING u{};
    u.Buffer = target_buf;
    u.Length = static_cast<USHORT>(resolved.physical_nt.size() * sizeof(wchar_t));
    u.MaximumLength = static_cast<USHORT>((resolved.physical_nt.size() + 1) * sizeof(wchar_t));
    OBJECT_ATTRIBUTES local_oa{};
    InitializeObjectAttributes(&local_oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);

    const NTSTATUS st = orig(&local_oa, FileInformation);
    if (NT_SUCCESS(st) && zone == Zone::DocsIni) {
        FileInformation->FileAttributes &= ~FILE_ATTRIBUTE_READONLY;
    }
    return st;
}

NTSTATUS NTAPI DetourNtQueryFullAttributesFile(
    POBJECT_ATTRIBUTES ObjectAttributes,
    FILE_NETWORK_OPEN_INFORMATION_NT* FileInformation) {
    const auto orig = g_orig_NtQueryFullAttributesFile.load(std::memory_order_acquire);
    if (!g_vfs_armed.load(std::memory_order_acquire) || IsDllShutdownInProgress() ||
        IsVfsReentrant() || ObjectAttributes == nullptr || FileInformation == nullptr) {
        return orig(ObjectAttributes, FileInformation);
    }

    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return orig(ObjectAttributes, FileInformation);
    }

    wchar_t folded_buf[kMaxVfsPathChars]{};
    size_t folded_len = 0;
    if (!NormalizeAndFoldNtPath(
            ObjectAttributes->RootDirectory, ObjectAttributes->ObjectName, folded_buf, folded_len,
            &LookupHandleRootDir)) {
        return orig(ObjectAttributes, FileInformation);
    }

    std::wstring_view rel;
    const Zone zone = rt->zones.Classify({folded_buf, folded_len}, rel);
    if (!IsProtectedZone(zone)) {
        return orig(ObjectAttributes, FileInformation);
    }

    rt->telemetry.vfs_hits.fetch_add(1, std::memory_order_relaxed);
    if (IsWhitedOut(*rt, zone, rel)) {
        return kStatusObjectNameNotFound;
    }

    const ResolvedTarget resolved =
        ResolveVirtualProtectedPath(*rt, zone, rel, /*allow_virtual_backing_dir=*/true);
    if (resolved.kind == ResolvedKind::NotFound) {
        return kStatusObjectNameNotFound;
    }

    wchar_t target_buf[kMaxVfsPathChars]{};
    if (resolved.physical_nt.size() >= kMaxVfsPathChars) {
        return kStatusObjectNameNotFound;
    }
    std::wmemcpy(target_buf, resolved.physical_nt.data(), resolved.physical_nt.size());
    target_buf[resolved.physical_nt.size()] = L'\0';
    UNICODE_STRING u{};
    u.Buffer = target_buf;
    u.Length = static_cast<USHORT>(resolved.physical_nt.size() * sizeof(wchar_t));
    u.MaximumLength = static_cast<USHORT>((resolved.physical_nt.size() + 1) * sizeof(wchar_t));
    OBJECT_ATTRIBUTES local_oa{};
    InitializeObjectAttributes(&local_oa, &u, OBJ_CASE_INSENSITIVE, nullptr, nullptr);

    const NTSTATUS st = orig(&local_oa, FileInformation);
    if (NT_SUCCESS(st) && zone == Zone::DocsIni) {
        FileInformation->FileAttributes &= ~FILE_ATTRIBUTE_READONLY;
    }
    return st;
}

// POD-only SEH helper for writing merged directory results into untrusted user buffers (no C2712).
bool SehWriteDirBufferPod(
    void* dst_buf,
    const void* src_buf,
    size_t bytes_to_copy,
    PIO_STATUS_BLOCK iosb,
    NTSTATUS status_val) noexcept {
    __try {
        if (bytes_to_copy > 0) {
            std::memcpy(dst_buf, src_buf, bytes_to_copy);
        }
        if (iosb != nullptr) {
            iosb->Status = status_val;
            iosb->Information = static_cast<ULONG_PTR>(bytes_to_copy);
        }
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

uint64_t Fnv1a64Wide(std::wstring_view s, uint64_t seed) noexcept {
    uint64_t h = seed;
    for (wchar_t ch : s) {
        h ^= static_cast<uint64_t>(ch);
        h *= 1099511628211ULL;
    }
    return h == 0 ? 1ULL : h;
}

bool MatchDosWildcard(std::wstring_view pattern, std::wstring_view name) noexcept {
    if (pattern.empty() || pattern == L"*" || pattern == L"*.*") {
        return true;
    }
    size_t pi = 0;
    size_t ni = 0;
    size_t star_p = std::wstring_view::npos;
    size_t star_n = 0;

    while (ni < name.size()) {
        if (pi < pattern.size() &&
            (pattern[pi] == L'?' || pattern[pi] == L'>' || pattern[pi] == name[ni])) {
            ++pi;
            ++ni;
        } else if (pi < pattern.size() && (pattern[pi] == L'*' || pattern[pi] == L'<')) {
            star_p = pi++;
            star_n = ni;
        } else if (pi < pattern.size() && pattern[pi] == L'"') {
            // DOS_DOT matches '.' or end-of-name
            if (name[ni] == L'.') {
                ++pi;
                ++ni;
            } else if (star_p != std::wstring_view::npos) {
                pi = star_p + 1;
                ni = ++star_n;
            } else {
                return false;
            }
        } else if (star_p != std::wstring_view::npos) {
            pi = star_p + 1;
            ni = ++star_n;
        } else {
            return false;
        }
    }
    while (pi < pattern.size() &&
           (pattern[pi] == L'*' || pattern[pi] == L'<' || pattern[pi] == L'"' ||
            pattern[pi] == L'>')) {
        ++pi;
    }
    return pi == pattern.size();
}

void EnumeratePhysicalDirInto(
    const std::wstring& dir_nt,
    Zone virtual_zone,
    std::wstring_view dir_folded_rel,
    const std::unordered_set<std::wstring>& whiteouts,
    std::unordered_set<std::wstring>& seen,
    std::vector<DirEntry>& out) {
    if (dir_nt.empty()) {
        return;
    }
    ReentrancyGuard guard;
    const std::wstring search = Win32FromNtPath(dir_nt) + L"\\*";
    WIN32_FIND_DATAW fd{};
    HANDLE fh = ::FindFirstFileExW(
        search.c_str(), FindExInfoBasic, &fd, FindExSearchNameMatch, nullptr, 0);
    if (fh == INVALID_HANDLE_VALUE) {
        return;
    }
    do {
        const std::wstring_view fname(fd.cFileName);
        if (fname == L"." || fname == L"..") {
            continue;
        }
        std::wstring folded(fname);
        FoldUnicodeInPlace(folded.data(), folded.size());
        if (seen.find(folded) != seen.end()) {
            continue;
        }

        std::wstring child_rel;
        if (!dir_folded_rel.empty()) {
            child_rel.assign(dir_folded_rel);
            child_rel.push_back(L'\\');
        }
        child_rel.append(folded);

        if (whiteouts.find(MakeWhiteoutKey(virtual_zone, child_rel)) != whiteouts.end()) {
            seen.insert(folded);
            continue;
        }

        seen.insert(folded);
        DirEntry e{};
        e.name.assign(fname);
        e.folded_name = std::move(folded);
        e.creation_time.LowPart = fd.ftCreationTime.dwLowDateTime;
        e.creation_time.HighPart = static_cast<LONG>(fd.ftCreationTime.dwHighDateTime);
        e.last_access_time.LowPart = fd.ftLastAccessTime.dwLowDateTime;
        e.last_access_time.HighPart = static_cast<LONG>(fd.ftLastAccessTime.dwHighDateTime);
        e.last_write_time.LowPart = fd.ftLastWriteTime.dwLowDateTime;
        e.last_write_time.HighPart = static_cast<LONG>(fd.ftLastWriteTime.dwHighDateTime);
        e.change_time = e.last_write_time;
        e.end_of_file.LowPart = fd.nFileSizeLow;
        e.end_of_file.HighPart = static_cast<LONG>(fd.nFileSizeHigh);
        e.allocation_size.QuadPart = (e.end_of_file.QuadPart + 4095LL) & ~4095LL;
        e.attributes = fd.dwFileAttributes;
        if (virtual_zone == Zone::DocsIni && (e.attributes & FILE_ATTRIBUTE_DIRECTORY) == 0) {
            e.attributes &= ~FILE_ATTRIBUTE_READONLY;
        }
        e.file_id_lo = Fnv1a64Wide(child_rel, 14695981039346656037ULL);
        e.file_id_hi = Fnv1a64Wide(e.folded_name, 0x9E3779B97F4A7C15ULL);
        out.push_back(std::move(e));
    } while (::FindNextFileW(fh, &fd) != FALSE);
    ::FindClose(fh);
}

void BuildMergedDirSnapshot(ImmortalVfsRuntime& rt, DirHandleState& st) {
    st.entries.clear();
    st.cursor = 0;

    // Brief shared snapshot of layers, shim path, and whiteouts — zero syscalls under srwlock!
    std::vector<std::wstring> search_dirs;
    std::wstring shim_nt;
    std::unordered_set<std::wstring> whiteouts_copy;
    {
        ::AcquireSRWLockShared(&rt.srwlock);
        whiteouts_copy = rt.whiteouts;
        shim_nt = rt.xnvse_shim_nt;

        // 1. Overwrite layer first (highest priority)
        search_dirs.push_back(BuildOverwriteNtPath(rt, st.virtual_zone, st.folded_virtual_rel));

        // 2. Mod layers (highest priority first)
        const auto* layer_vec = (st.virtual_zone == Zone::GameData)     ? &rt.data_layers
                                : (st.virtual_zone == Zone::DocsIni)    ? &rt.docs_ini_layers
                                : (st.virtual_zone == Zone::PluginsTxt) ? &rt.plugins_txt_layers
                                                                        : nullptr;
        if (layer_vec != nullptr) {
            for (auto it = layer_vec->rbegin(); it != layer_vec->rend(); ++it) {
                std::wstring p = it->source_nt_prefix;
                if (!st.folded_virtual_rel.empty()) {
                    p.push_back(L'\\');
                    p.append(st.folded_virtual_rel);
                }
                search_dirs.push_back(std::move(p));
            }
        }

        // 3. Base lower directory
        search_dirs.push_back(BuildBaseLowerNtPath(rt, st.virtual_zone, st.folded_virtual_rel));
        ::ReleaseSRWLockShared(&rt.srwlock);
    }

    std::unordered_set<std::wstring> seen;

    // Virtual molo_xnvse_shim.dll wins unconditionally inside Data\NVSE\Plugins!
    if (st.virtual_zone == Zone::GameData && st.folded_virtual_rel == L"nvse\\plugins" &&
        !shim_nt.empty()) {
        ReentrancyGuard guard;
        WIN32_FILE_ATTRIBUTE_DATA fad{};
        if (::GetFileAttributesExW(Win32FromNtPath(shim_nt).c_str(), GetFileExInfoStandard, &fad) !=
            FALSE) {
            seen.insert(L"molo_xnvse_shim.dll");
            DirEntry e{};
            e.name = L"molo_xnvse_shim.dll";
            e.folded_name = L"molo_xnvse_shim.dll";
            e.creation_time.LowPart = fad.ftCreationTime.dwLowDateTime;
            e.creation_time.HighPart = static_cast<LONG>(fad.ftCreationTime.dwHighDateTime);
            e.last_access_time.LowPart = fad.ftLastAccessTime.dwLowDateTime;
            e.last_access_time.HighPart = static_cast<LONG>(fad.ftLastAccessTime.dwHighDateTime);
            e.last_write_time.LowPart = fad.ftLastWriteTime.dwLowDateTime;
            e.last_write_time.HighPart = static_cast<LONG>(fad.ftLastWriteTime.dwHighDateTime);
            e.change_time = e.last_write_time;
            e.end_of_file.LowPart = fad.nFileSizeLow;
            e.end_of_file.HighPart = static_cast<LONG>(fad.nFileSizeHigh);
            e.allocation_size.QuadPart = (e.end_of_file.QuadPart + 4095LL) & ~4095LL;
            e.attributes = fad.dwFileAttributes & ~FILE_ATTRIBUTE_READONLY;
            e.file_id_lo = Fnv1a64Wide(L"nvse\\plugins\\molo_xnvse_shim.dll", 14695981039346656037ULL);
            e.file_id_hi = 0x514D0104ULL;
            st.entries.push_back(std::move(e));
        }
    }

    for (const auto& dir_nt : search_dirs) {
        EnumeratePhysicalDirInto(
            dir_nt, st.virtual_zone, st.folded_virtual_rel, whiteouts_copy, seen, st.entries);
    }

    // Ensure virtual NVSE / Plugins subdirectories appear when xnvse_shim_nt is configured
    if (st.virtual_zone == Zone::GameData && !shim_nt.empty()) {
        auto add_vdir = [&](const wchar_t* display, const wchar_t* folded) {
            if (seen.insert(folded).second) {
                DirEntry e{};
                e.name = display;
                e.folded_name = folded;
                e.attributes = FILE_ATTRIBUTE_DIRECTORY;
                e.file_id_lo = Fnv1a64Wide(folded, 14695981039346656037ULL);
                e.file_id_hi = 0x44495201ULL;
                st.entries.push_back(std::move(e));
            }
        };
        if (st.folded_virtual_rel.empty()) {
            add_vdir(L"NVSE", L"nvse");
        } else if (st.folded_virtual_rel == L"nvse") {
            add_vdir(L"Plugins", L"plugins");
        }
    }

    std::sort(st.entries.begin(), st.entries.end(), [](const DirEntry& a, const DirEntry& b) {
        return a.folded_name < b.folded_name;
    });
}

size_t FixedHeaderSizeForDirClass(ULONG info_class) noexcept {
    switch (info_class) {
        case 1:  return 64;   // FileDirectoryInformation
        case 2:  return 68;   // FileFullDirectoryInformation
        case 3:  return 94;   // FileBothDirectoryInformation
        case 12: return 12;   // FileNamesInformation
        case 37: return 104;  // FileIdBothDirectoryInformation
        case 38: return 80;   // FileIdFullDirectoryInformation
        case 60: return 88;   // FileIdExtdDirectoryInformation
        case 63: return 114;  // FileIdExtdBothDirectoryInformation
        default: return 0;
    }
}

void WriteDirEntryInto(
    uint8_t* dst,
    ULONG info_class,
    const DirEntry& e,
    ULONG file_index,
    uint32_t next_entry_offset,
    size_t name_bytes_to_write) noexcept {
    const size_t hdr_size = FixedHeaderSizeForDirClass(info_class);
    std::memset(dst, 0, hdr_size);

    auto put32 = [&](size_t off, uint32_t v) { std::memcpy(dst + off, &v, 4); };
    auto put64 = [&](size_t off, int64_t v) { std::memcpy(dst + off, &v, 8); };

    put32(0, next_entry_offset);
    put32(4, file_index);

    if (info_class == 12) {
        put32(8, static_cast<uint32_t>(e.name.size() * sizeof(wchar_t)));
        if (name_bytes_to_write > 0) {
            std::memcpy(dst + 12, e.name.data(), name_bytes_to_write);
        }
        return;
    }

    put64(8, e.creation_time.QuadPart);
    put64(16, e.last_access_time.QuadPart);
    put64(24, e.last_write_time.QuadPart);
    put64(32, e.change_time.QuadPart);
    put64(40, e.end_of_file.QuadPart);
    put64(48, e.allocation_size.QuadPart);
    put32(56, e.attributes);
    put32(60, static_cast<uint32_t>(e.name.size() * sizeof(wchar_t)));

    switch (info_class) {
        case 37:  // FileIdBothDirectoryInformation
            std::memcpy(dst + 96, &e.file_id_lo, 8);
            break;
        case 38:  // FileIdFullDirectoryInformation
            std::memcpy(dst + 72, &e.file_id_lo, 8);
            break;
        case 60:  // FileIdExtdDirectoryInformation
        case 63:  // FileIdExtdBothDirectoryInformation
            std::memcpy(dst + 72, &e.file_id_lo, 8);
            std::memcpy(dst + 80, &e.file_id_hi, 8);
            break;
        default:
            break;
    }

    if (name_bytes_to_write > 0) {
        std::memcpy(dst + hdr_size, e.name.data(), name_bytes_to_write);
    }
}

NTSTATUS HandleQueryDirectoryCommon(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass,
    bool return_single_entry,
    bool restart_scan,
    PUNICODE_STRING FileName) noexcept {
    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return kStatusNoSuchFile;
    }

    // Look up tracked directory handle and acquire refcounted DirHandleState*
    DirHandleState* dir_state = nullptr;
    {
        ::AcquireSRWLockShared(&rt->srwlock);
        const auto it = rt->handle_table.find(FileHandle);
        if (it != rt->handle_table.end() && it->second.is_directory &&
            IsProtectedZone(it->second.virtual_zone)) {
            if (it->second.dir_state != nullptr) {
                dir_state = it->second.dir_state;
                dir_state->AddRef();
            }
        }
        ::ReleaseSRWLockShared(&rt->srwlock);
    }

    if (dir_state == nullptr) {
        // Check under exclusive lock to lazily attach DirHandleState if handle is a protected dir
        ::AcquireSRWLockExclusive(&rt->srwlock);
        const auto it = rt->handle_table.find(FileHandle);
        if (it != rt->handle_table.end() && it->second.is_directory &&
            IsProtectedZone(it->second.virtual_zone)) {
            if (it->second.dir_state == nullptr) {
                auto* created = new (std::nothrow) DirHandleState();
                if (created != nullptr) {
                    created->virtual_zone = it->second.virtual_zone;
                    created->folded_virtual_rel = it->second.folded_virtual_rel;
                    it->second.dir_state = created;
                }
            }
            if (it->second.dir_state != nullptr) {
                dir_state = it->second.dir_state;
                dir_state->AddRef();
            }
        }
        ::ReleaseSRWLockExclusive(&rt->srwlock);
    }

    if (dir_state == nullptr) {
        return static_cast<NTSTATUS>(0x7FFFFFFFL);  // Sentinel: caller should forward to orig
    }

    const size_t hdr_size = FixedHeaderSizeForDirClass(FileInformationClass);
    if (hdr_size == 0) {
        dir_state->Release();
        return static_cast<NTSTATUS>(0x7FFFFFFFL);  // Unsupported class -> passthrough
    }

    if (Length < hdr_size + sizeof(wchar_t)) {
        dir_state->Release();
        return kStatusInfoLengthMismatch;
    }

    ::AcquireSRWLockExclusive(&dir_state->lock);

    if (!dir_state->initialized || restart_scan) {
        BuildMergedDirSnapshot(*rt, *dir_state);
        dir_state->has_returned_any = false;
        if (FileName != nullptr && FileName->Buffer != nullptr && FileName->Length > 0 &&
            (FileName->Length & 1U) == 0) {
            std::wstring pat(FileName->Buffer, FileName->Length / sizeof(wchar_t));
            FoldUnicodeInPlace(pat.data(), pat.size());
            dir_state->sticky_pattern = std::move(pat);
        } else if (!dir_state->initialized || restart_scan) {
            dir_state->sticky_pattern.clear();
        }
        dir_state->initialized = true;
    }

    std::vector<uint8_t> staging;
    staging.reserve(std::min<size_t>(Length, 65536));
    size_t last_entry_offset = 0;
    size_t entries_written = 0;
    bool overflow = false;

    while (dir_state->cursor < dir_state->entries.size()) {
        const DirEntry& e = dir_state->entries[dir_state->cursor];
        if (!MatchDosWildcard(dir_state->sticky_pattern, e.folded_name)) {
            ++dir_state->cursor;
            continue;
        }

        const size_t name_bytes = e.name.size() * sizeof(wchar_t);
        const size_t raw_size = hdr_size + name_bytes;
        const size_t aligned_offset = (staging.size() + 7U) & ~size_t(7U);

        if (aligned_offset + raw_size > Length) {
            if (entries_written == 0) {
                // Partial 1st entry with truncated filename -> STATUS_BUFFER_OVERFLOW
                const size_t avail_name = (Length > hdr_size) ? ((Length - hdr_size) & ~size_t(1U)) : 0;
                staging.resize(hdr_size + avail_name, 0);
                WriteDirEntryInto(
                    staging.data(), FileInformationClass, e,
                    static_cast<ULONG>(dir_state->cursor), 0, avail_name);
                ++dir_state->cursor;
                entries_written = 1;
                overflow = true;
            }
            break;
        }

        if (entries_written > 0) {
            const uint32_t delta = static_cast<uint32_t>(aligned_offset - last_entry_offset);
            std::memcpy(staging.data() + last_entry_offset, &delta, sizeof(delta));
        }

        staging.resize(aligned_offset + raw_size, 0);
        WriteDirEntryInto(
            staging.data() + aligned_offset, FileInformationClass, e,
            static_cast<ULONG>(dir_state->cursor), 0, name_bytes);
        last_entry_offset = aligned_offset;
        ++entries_written;
        ++dir_state->cursor;

        if (return_single_entry) {
            break;
        }
    }

    NTSTATUS status = kStatusSuccess;
    if (entries_written == 0) {
        status = dir_state->has_returned_any ? kStatusNoMoreFiles : kStatusNoSuchFile;
    } else {
        dir_state->has_returned_any = true;
        status = overflow ? kStatusBufferOverflow : kStatusSuccess;
    }

    ::ReleaseSRWLockExclusive(&dir_state->lock);
    dir_state->Release();

    if (entries_written == 0) {
        if (IoStatusBlock != nullptr) {
            (void)SehWriteDirBufferPod(FileInformation, nullptr, 0, IoStatusBlock, status);
        }
        return status;
    }

    if (!SehWriteDirBufferPod(FileInformation, staging.data(), staging.size(), IoStatusBlock, status)) {
        return kStatusAccessViolation;
    }

    if (Event != nullptr) {
        ::SetEvent(Event);
    }
    return status;
}

NTSTATUS NTAPI DetourNtQueryDirectoryFile(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_APC_ROUTINE ApcRoutine,
    PVOID ApcContext,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass,
    BOOLEAN ReturnSingleEntry,
    PUNICODE_STRING FileName,
    BOOLEAN RestartScan) {
    const auto orig = g_orig_NtQueryDirectoryFile.load(std::memory_order_acquire);
    if (!g_vfs_armed.load(std::memory_order_acquire) || IsDllShutdownInProgress() ||
        IsVfsReentrant() || FileHandle == nullptr) {
        return orig(
            FileHandle, Event, ApcRoutine, ApcContext, IoStatusBlock, FileInformation, Length,
            FileInformationClass, ReturnSingleEntry, FileName, RestartScan);
    }

    const NTSTATUS st = HandleQueryDirectoryCommon(
        FileHandle, Event, IoStatusBlock, FileInformation, Length, FileInformationClass,
        ReturnSingleEntry != FALSE, RestartScan != FALSE, FileName);
    if (st == static_cast<NTSTATUS>(0x7FFFFFFFL)) {
        return orig(
            FileHandle, Event, ApcRoutine, ApcContext, IoStatusBlock, FileInformation, Length,
            FileInformationClass, ReturnSingleEntry, FileName, RestartScan);
    }
    return st;
}

NTSTATUS NTAPI DetourNtQueryDirectoryFileEx(
    HANDLE FileHandle,
    HANDLE Event,
    PIO_APC_ROUTINE ApcRoutine,
    PVOID ApcContext,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass,
    ULONG QueryFlags,
    PUNICODE_STRING FileName) {
    const auto orig = g_orig_NtQueryDirectoryFileEx.load(std::memory_order_acquire);
    if (!g_vfs_armed.load(std::memory_order_acquire) || IsDllShutdownInProgress() ||
        IsVfsReentrant() || FileHandle == nullptr) {
        return orig(
            FileHandle, Event, ApcRoutine, ApcContext, IoStatusBlock, FileInformation, Length,
            FileInformationClass, QueryFlags, FileName);
    }

    constexpr ULONG kSlRestartScan = 0x01;
    constexpr ULONG kSlReturnSingleEntry = 0x02;
    const bool restart = (QueryFlags & kSlRestartScan) != 0;
    const bool single = (QueryFlags & kSlReturnSingleEntry) != 0;

    const NTSTATUS st = HandleQueryDirectoryCommon(
        FileHandle, Event, IoStatusBlock, FileInformation, Length, FileInformationClass, single,
        restart, FileName);
    if (st == static_cast<NTSTATUS>(0x7FFFFFFFL)) {
        return orig(
            FileHandle, Event, ApcRoutine, ApcContext, IoStatusBlock, FileInformation, Length,
            FileInformationClass, QueryFlags, FileName);
    }
    return st;
}

bool DoesLowerLayerExist(
    ImmortalVfsRuntime& rt,
    Zone zone,
    std::wstring_view folded_rel) {
    if (!IsProtectedZone(zone)) {
        return false;
    }
    std::vector<std::wstring> cands;
    {
        ::AcquireSRWLockShared(&rt.srwlock);
        const auto* layer_vec = (zone == Zone::GameData)     ? &rt.data_layers
                                : (zone == Zone::DocsIni)    ? &rt.docs_ini_layers
                                : (zone == Zone::PluginsTxt) ? &rt.plugins_txt_layers
                                                             : nullptr;
        if (layer_vec != nullptr) {
            cands.reserve(layer_vec->size() + 1);
            for (auto it = layer_vec->rbegin(); it != layer_vec->rend(); ++it) {
                std::wstring p = it->source_nt_prefix;
                if (!folded_rel.empty()) {
                    p.push_back(L'\\');
                    p.append(folded_rel);
                }
                cands.push_back(std::move(p));
            }
        }
        const std::wstring base = BuildBaseLowerNtPath(rt, zone, folded_rel);
        if (!base.empty()) {
            cands.push_back(base);
        }
        ::ReleaseSRWLockShared(&rt.srwlock);
    }
    for (const auto& c : cands) {
        if (QueryPhysicalAttrsRaw(c)) {
            return true;
        }
    }
    return false;
}

bool IsIgnoredSaveSuffix(std::wstring_view folded_rel) noexcept {
    auto ends_with = [](std::wstring_view s, std::wstring_view suf) noexcept {
        return s.size() >= suf.size() && s.substr(s.size() - suf.size()) == suf;
    };
    return ends_with(folded_rel, L".tmp") || ends_with(folded_rel, L".bak");
}

void PushSaveEvent(ImmortalVfsRuntime& rt, std::string kind, std::wstring_view nt_path) {
    VfsSaveEvent ev{};
    ev.event_kind = std::move(kind);
    ev.path_utf8 = WideToUtf8(Win32FromNtPath(nt_path));
    ev.source = "vfs_ntclose";
    ::AcquireSRWLockExclusive(&rt.save_ring_lock);
    if (rt.save_events.size() >= 64) {
        rt.save_events.pop_front();
    }
    rt.save_events.push_back(std::move(ev));
    ::ReleaseSRWLockExclusive(&rt.save_ring_lock);
}

// POD-only SEH helper to parse FileDispositionInformation (13) / FileDispositionInformationEx (64).
NTSTATUS SehReadDispositionPod(
    const void* buf,
    ULONG len,
    ULONG info_class,
    bool* out_want_delete,
    bool* out_posix) noexcept {
    if (buf == nullptr) {
        return kStatusAccessViolation;
    }
    __try {
        if (info_class == 13) {
            if (len < 1) {
                return kStatusInfoLengthMismatch;
            }
            *out_want_delete = (*static_cast<const uint8_t*>(buf) != 0);
            *out_posix = false;
            return kStatusSuccess;
        }
        if (info_class == 64) {
            if (len < sizeof(uint32_t)) {
                return kStatusInfoLengthMismatch;
            }
            uint32_t flags = 0;
            std::memcpy(&flags, buf, sizeof(flags));
            *out_want_delete = (flags & 0x1U) != 0;
            *out_posix = (flags & 0x2U) != 0;
            return kStatusSuccess;
        }
        return kStatusInfoLengthMismatch;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return kStatusAccessViolation;
    }
}

// POD-only SEH helper to parse FileRenameInformation (10) / FileRenameInformationEx (65) header.
NTSTATUS SehReadRenameHeaderPod(
    const void* buf,
    ULONG len,
    ULONG info_class,
    bool* out_replace_if_exists,
    ULONG* out_raw_flags,
    HANDLE* out_root_dir,
    const wchar_t** out_name_ptr,
    ULONG* out_name_bytes) noexcept {
    if (buf == nullptr) {
        return kStatusAccessViolation;
    }
    __try {
        // 32-bit x86 FILE_RENAME_INFORMATION layout: 4B flags/replace + 4B RootDirectory + 4B FileNameLength + WCHAR[]
        constexpr ULONG kHdrSize = 12;
        if (len < kHdrSize) {
            return kStatusInfoLengthMismatch;
        }
        const auto* raw = static_cast<const uint8_t*>(buf);
        ULONG flags = 0;
        std::memcpy(&flags, raw, 4);
        HANDLE root = nullptr;
        std::memcpy(&root, raw + 4, sizeof(HANDLE));
        ULONG fname_len = 0;
        std::memcpy(&fname_len, raw + 8, 4);

        if (fname_len == 0 || (fname_len & 1U) != 0 || fname_len > len - kHdrSize) {
            return kStatusInfoLengthMismatch;
        }

        *out_raw_flags = flags;
        *out_replace_if_exists = (info_class == 65) ? ((flags & 0x1U) != 0) : ((flags & 0xFFU) != 0);
        *out_root_dir = root;
        *out_name_ptr = reinterpret_cast<const wchar_t*>(raw + kHdrSize);
        *out_name_bytes = fname_len;
        return kStatusSuccess;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return kStatusAccessViolation;
    }
}

NTSTATUS ReadAllFromHandleAtZero(HANDLE file_h, std::vector<uint8_t>& out_bytes) {
    out_bytes.clear();
    const auto nt_read = g_orig_NtReadFile.load(std::memory_order_acquire);
    if (nt_read == nullptr) {
        return kStatusAccessDenied;
    }
    uint8_t chunk[65536];
    LARGE_INTEGER offset{};
    offset.QuadPart = 0;
    for (;;) {
        IO_STATUS_BLOCK iosb{};
        const NTSTATUS st = nt_read(
            file_h, nullptr, nullptr, nullptr, &iosb, chunk, sizeof(chunk), &offset, nullptr);
        if (st == static_cast<NTSTATUS>(0xC0000011L)) {  // STATUS_END_OF_FILE
            break;
        }
        if (!NT_SUCCESS(st)) {
            return st;
        }
        const size_t got = static_cast<size_t>(iosb.Information);
        if (got == 0) {
            break;
        }
        out_bytes.insert(out_bytes.end(), chunk, chunk + got);
        offset.QuadPart += static_cast<LONGLONG>(got);
    }
    return kStatusSuccess;
}

NTSTATUS CopySourceToDestinationFile(
    HANDLE file_h,
    bool has_read_data,
    std::wstring_view src_physical_nt,
    std::wstring_view dst_physical_nt,
    bool replace_if_exists,
    bool* out_created_new_dst) {
    ReentrancyGuard guard;
    const bool dst_existed = QueryPhysicalAttrsRaw(dst_physical_nt);
    if (out_created_new_dst != nullptr) {
        *out_created_new_dst = !dst_existed;
    }
    if (!replace_if_exists && dst_existed) {
        return kStatusObjectNameCollision;
    }

    std::vector<uint8_t> data;
    NTSTATUS read_st = kStatusAccessDenied;
    if (has_read_data && file_h != nullptr) {
        read_st = ReadAllFromHandleAtZero(file_h, data);
    }
    if (!NT_SUCCESS(read_st) && !src_physical_nt.empty()) {
        const std::wstring src_w = Win32FromNtPath(src_physical_nt);
        HANDLE reopen = ::CreateFileW(
            src_w.c_str(), FILE_READ_DATA | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr, OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL, nullptr);
        if (reopen != INVALID_HANDLE_VALUE) {
            read_st = ReadAllFromHandleAtZero(reopen, data);
            ::CloseHandle(reopen);
        }
    }
    if (!NT_SUCCESS(read_st)) {
        return read_st;
    }

    EnsureParentDirsForNtFile(dst_physical_nt);
    const std::wstring dst_w = Win32FromNtPath(dst_physical_nt);
    const uint64_t seq = g_cow_seq.fetch_add(1, std::memory_order_relaxed);
    const std::wstring tmp_w = dst_w + L".molo_ren_" + std::to_wstring(::GetCurrentThreadId()) +
                               L"_" + std::to_wstring(seq) + L".tmp";

    HANDLE out_h = ::CreateFileW(
        tmp_w.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (out_h == INVALID_HANDLE_VALUE) {
        return kStatusAccessDenied;
    }
    size_t written_total = 0;
    bool write_ok = true;
    while (written_total < data.size()) {
        DWORD chunk_w = 0;
        const DWORD to_write =
            static_cast<DWORD>(std::min<size_t>(data.size() - written_total, 65536));
        if (::WriteFile(out_h, data.data() + written_total, to_write, &chunk_w, nullptr) == FALSE ||
            chunk_w == 0) {
            write_ok = false;
            break;
        }
        written_total += chunk_w;
    }
    ::CloseHandle(out_h);
    if (!write_ok) {
        ::DeleteFileW(tmp_w.c_str());
        return kStatusAccessDenied;
    }

    const DWORD move_flags =
        MOVEFILE_WRITE_THROUGH | (replace_if_exists ? MOVEFILE_REPLACE_EXISTING : 0U);
    if (::MoveFileExW(tmp_w.c_str(), dst_w.c_str(), move_flags) == FALSE) {
        const DWORD err = ::GetLastError();
        ::DeleteFileW(tmp_w.c_str());
        return (err == ERROR_ALREADY_EXISTS || err == ERROR_FILE_EXISTS)
                   ? kStatusObjectNameCollision
                   : kStatusAccessDenied;
    }
    return kStatusSuccess;
}

NTSTATUS ForwardFreshRenameWithNullRoot(
    HANDLE file_h,
    PIO_STATUS_BLOCK iosb,
    ULONG info_class,
    ULONG raw_flags,
    std::wstring_view target_nt) {
    if (g_sim_cross_volume.load(std::memory_order_acquire)) {
        return kStatusNotSameDevice;
    }
    const auto orig = g_orig_NtSetInformationFile.load(std::memory_order_acquire);
    const uint32_t fname_bytes = static_cast<uint32_t>(target_nt.size() * sizeof(wchar_t));
    std::vector<uint8_t> fresh(12 + fname_bytes, 0);
    std::memcpy(fresh.data(), &raw_flags, 4);
    // RootDirectory (bytes 4..7) stays nullptr (0)!
    std::memcpy(fresh.data() + 8, &fname_bytes, 4);
    std::memcpy(fresh.data() + 12, target_nt.data(), fname_bytes);
    return orig(file_h, iosb, fresh.data(), static_cast<ULONG>(fresh.size()), info_class);
}

NTSTATUS DeleteSourceViaFileDisposition(HANDLE file_h) {
    if (g_sim_cross_vol_src_del_fail.load(std::memory_order_acquire)) {
        return kStatusAccessDenied;
    }
    const auto orig = g_orig_NtSetInformationFile.load(std::memory_order_acquire);
    IO_STATUS_BLOCK iosb{};
    uint8_t del_true = 1;
    return orig(file_h, &iosb, &del_true, sizeof(del_true), 13);
}

NTSTATUS HandleFileRename(
    ImmortalVfsRuntime& rt,
    HANDLE FileHandle,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass) {
    const auto orig = g_orig_NtSetInformationFile.load(std::memory_order_acquire);

    bool replace_if_exists = false;
    ULONG raw_flags = 0;
    HANDLE target_root_dir = nullptr;
    const wchar_t* target_name_ptr = nullptr;
    ULONG target_name_bytes = 0;
    const NTSTATUS hdr_st = SehReadRenameHeaderPod(
        FileInformation, Length, FileInformationClass, &replace_if_exists, &raw_flags,
        &target_root_dir, &target_name_ptr, &target_name_bytes);
    if (!NT_SUCCESS(hdr_st)) {
        return hdr_st;
    }

    // Copy target filename out of user buffer under POD SEH into local UNICODE_STRING
    if (target_name_bytes / sizeof(wchar_t) >= kMaxVfsPathChars) {
        return orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
    }
    wchar_t target_name_copy[kMaxVfsPathChars]{};
    if (!SehWriteDirBufferPod(target_name_copy, target_name_ptr, target_name_bytes, nullptr, 0)) {
        return kStatusAccessViolation;
    }
    UNICODE_STRING dst_u{};
    dst_u.Buffer = target_name_copy;
    dst_u.Length = static_cast<USHORT>(target_name_bytes);
    dst_u.MaximumLength = static_cast<USHORT>(target_name_bytes + sizeof(wchar_t));

    wchar_t dst_folded_buf[kMaxVfsPathChars]{};
    size_t dst_folded_len = 0;
    if (!NormalizeAndFoldNtPath(
            target_root_dir, &dst_u, dst_folded_buf, dst_folded_len, &LookupHandleRootDir)) {
        return orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
    }
    const std::wstring_view dst_folded(dst_folded_buf, dst_folded_len);
    std::wstring_view dst_rel;
    const Zone dst_zone = rt.zones.Classify(dst_folded, dst_rel);

    // Snapshot source handle state under shared srwlock
    bool src_tracked = false;
    bool src_is_protected = false;
    bool src_is_overwrite = false;
    bool src_is_dir = false;
    bool src_req_delete = false;
    bool src_has_read_data = false;
    Zone src_zone = Zone::Passthrough;
    Zone src_vzone = Zone::Passthrough;
    std::wstring src_vrel;
    std::wstring src_physical_nt;
    OverwritePathState* src_ow_state = nullptr;

    {
        ::AcquireSRWLockShared(&rt.srwlock);
        const auto it = rt.handle_table.find(FileHandle);
        if (it != rt.handle_table.end()) {
            src_tracked = true;
            src_is_protected = it->second.is_protected;
            src_is_overwrite = it->second.is_overwrite;
            src_is_dir = it->second.is_directory;
            src_req_delete = it->second.requested_delete;
            src_has_read_data = it->second.has_read_data;
            src_zone = it->second.zone;
            src_vzone = it->second.virtual_zone;
            src_vrel = it->second.folded_virtual_rel;
            src_physical_nt = it->second.physical_nt;
            src_ow_state = it->second.ow_state;
        }
        ::ReleaseSRWLockShared(&rt.srwlock);
    }

    // If neither src nor dst touches any VFS zone -> passthrough!
    if (!src_tracked && dst_zone == Zone::Passthrough) {
        return orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
    }

    // Passive Saves\ rename (e.g. Save9.fos.tmp -> Save9.fos): pass directly & emit save.event("renamed")
    if (dst_zone == Zone::SavesPassive && (!src_tracked || src_zone == Zone::SavesPassive)) {
        const NTSTATUS st =
            orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
        if (NT_SUCCESS(st) && !dst_rel.empty() && !IsIgnoredSaveSuffix(dst_rel)) {
            PushSaveEvent(rt, "renamed", dst_folded);
        }
        return st;
    }

    // Resolve src physical path if src was an untracked passthrough handle (Case 1: %TEMP% -> Data\)
    if (!src_tracked) {
        ReentrancyGuard guard;
        if (::GetFileType(FileHandle) == FILE_TYPE_DISK) {
            wchar_t final_buf[kMaxVfsPathChars]{};
            const DWORD flen = ::GetFinalPathNameByHandleW(
                FileHandle, final_buf, static_cast<DWORD>(kMaxVfsPathChars), VOLUME_NAME_DOS);
            if (flen > 0 && flen < kMaxVfsPathChars) {
                wchar_t norm_src[kMaxVfsPathChars]{};
                size_t norm_len = 0;
                if (NormalizeWin32ToFoldedNtPath({final_buf, flen}, norm_src, norm_len)) {
                    src_physical_nt.assign(norm_src, norm_len);
                }
            }
        }
        ULONG src_attrs = 0;
        if (!src_physical_nt.empty() && QueryPhysicalAttrsRaw(src_physical_nt, &src_attrs)) {
            src_is_dir = (src_attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
        }
        src_has_read_data = true;
    }

    const bool same_virtual_path =
        (IsProtectedZone(src_vzone) && src_vzone == dst_zone && src_vrel == dst_rel);

    // Merged VFS ReplaceIfExists collision check for protected destination zones
    if (IsProtectedZone(dst_zone) && !replace_if_exists && !same_virtual_path &&
        !IsWhitedOut(rt, dst_zone, dst_rel)) {
        const ResolvedTarget existing_dst =
            ResolveVirtualProtectedPath(rt, dst_zone, dst_rel, /*allow_virtual_backing_dir=*/false);
        if (existing_dst.kind != ResolvedKind::NotFound) {
            return kStatusObjectNameCollision;
        }
    }

    // Case 2 & Case 3: src is in protected read-only lower layer
    if (src_is_protected) {
        if (src_is_dir) {
            return kStatusAccessDenied;
        }
        if (!src_req_delete) {
            return kStatusAccessDenied;
        }
        if (same_virtual_path) {
            if (IoStatusBlock != nullptr) {
                (void)SehWriteDirBufferPod(nullptr, nullptr, 0, IoStatusBlock, kStatusSuccess);
            }
            return kStatusSuccess;
        }

        const std::wstring target_nt =
            IsProtectedZone(dst_zone) ? BuildOverwriteNtPath(rt, dst_zone, dst_rel)
                                      : std::wstring(dst_folded);
        const NTSTATUS cp_st = CopySourceToDestinationFile(
            FileHandle, src_has_read_data, src_physical_nt, target_nt, replace_if_exists, nullptr);
        if (!NT_SUCCESS(cp_st)) {
            return cp_st;
        }
        if (IsProtectedZone(dst_zone)) {
            ClearWhiteout(rt, dst_zone, dst_rel);
        }
        AddWhiteout(rt, src_vzone, src_vrel);
        if (IoStatusBlock != nullptr) {
            (void)SehWriteDirBufferPod(nullptr, nullptr, 0, IoStatusBlock, kStatusSuccess);
        }
        return kStatusSuccess;
    }

    // Case 1: src is outside protected zones (%TEMP%) -> dst is inside protected zone
    if (!src_is_overwrite && IsProtectedZone(dst_zone)) {
        const std::wstring target_nt = BuildOverwriteNtPath(rt, dst_zone, dst_rel);
        EnsureParentDirsForNtFile(target_nt);

        NTSTATUS st = ForwardFreshRenameWithNullRoot(
            FileHandle, IoStatusBlock, FileInformationClass, raw_flags, target_nt);
        if (st == kStatusNotSameDevice) {
            if (src_is_dir) {
                return kStatusNotSameDevice;
            }
            bool created_new_dst = false;
            st = CopySourceToDestinationFile(
                FileHandle, src_has_read_data, src_physical_nt, target_nt, replace_if_exists,
                &created_new_dst);
            if (!NT_SUCCESS(st)) {
                return st;
            }
            const NTSTATUS del_st = DeleteSourceViaFileDisposition(FileHandle);
            if (!NT_SUCCESS(del_st)) {
                if (created_new_dst) {
                    ReentrancyGuard guard;
                    ::DeleteFileW(Win32FromNtPath(target_nt).c_str());
                }
                return del_st;
            }
            if (IoStatusBlock != nullptr) {
                (void)SehWriteDirBufferPod(nullptr, nullptr, 0, IoStatusBlock, kStatusSuccess);
            }
            st = kStatusSuccess;
        }
        if (NT_SUCCESS(st)) {
            ClearWhiteout(rt, dst_zone, dst_rel);
        }
        return st;
    }

    // Case 4: src is ALREADY in overwrite\ -> dst anywhere (3 OverwritePathState branches!)
    if (src_is_overwrite) {
        if (same_virtual_path) {
            if (IoStatusBlock != nullptr) {
                (void)SehWriteDirBufferPod(nullptr, nullptr, 0, IoStatusBlock, kStatusSuccess);
            }
            return kStatusSuccess;
        }

        const bool dst_in_ow = IsProtectedZone(dst_zone) || dst_zone == Zone::Overwrite;
        const std::wstring target_nt =
            IsProtectedZone(dst_zone) ? BuildOverwriteNtPath(rt, dst_zone, dst_rel)
                                      : std::wstring(dst_folded);
        if (dst_in_ow) {
            EnsureParentDirsForNtFile(target_nt);
        }

        NTSTATUS st = ForwardFreshRenameWithNullRoot(
            FileHandle, IoStatusBlock, FileInformationClass, raw_flags, target_nt);

        if (NT_SUCCESS(st)) {
            if (IsProtectedZone(dst_zone)) {
                ClearWhiteout(rt, dst_zone, dst_rel);
            }
            if (IsProtectedZone(src_vzone) && !same_virtual_path &&
                DoesLowerLayerExist(rt, src_vzone, src_vrel)) {
                AddWhiteout(rt, src_vzone, src_vrel);
            }

            // Update OverwritePathState under exclusive srwlock (Branches 1 & 2)
            wchar_t new_ow_folded[kMaxVfsPathChars]{};
            size_t new_ow_len = 0;
            const bool have_new_key =
                dst_in_ow &&
                NormalizeWin32ToFoldedNtPath(Win32FromNtPath(target_nt), new_ow_folded, new_ow_len);

            ::AcquireSRWLockExclusive(&rt.srwlock);
            const auto h_it = rt.handle_table.find(FileHandle);
            if (dst_in_ow && have_new_key) {
                // Branch 1: same-volume inside overwrite\ -> migrate path-table key & folded_path preserving open_count
                if (src_ow_state != nullptr) {
                    const std::wstring old_key(
                        src_ow_state->folded_path, src_ow_state->folded_len);
                    const auto old_it = rt.ow_path_map.find(old_key);
                    if (old_it != rt.ow_path_map.end() && old_it->second == src_ow_state) {
                        rt.ow_path_map.erase(old_it);
                    }
                    std::wmemcpy(src_ow_state->folded_path, new_ow_folded, new_ow_len);
                    src_ow_state->folded_path[new_ow_len] = L'\0';
                    src_ow_state->folded_len = new_ow_len;
                    rt.ow_path_map[std::wstring(new_ow_folded, new_ow_len)] = src_ow_state;
                }
                if (h_it != rt.handle_table.end()) {
                    h_it->second.physical_nt = target_nt;
                    h_it->second.folded_virtual_nt.assign(dst_folded);
                    if (IsProtectedZone(dst_zone)) {
                        h_it->second.virtual_zone = dst_zone;
                        h_it->second.folded_virtual_rel.assign(dst_rel);
                    } else {
                        Zone sh_z = Zone::Passthrough;
                        std::wstring_view sh_r;
                        if (ParseOverwriteRel(dst_rel, sh_z, sh_r)) {
                            h_it->second.virtual_zone = sh_z;
                            h_it->second.folded_virtual_rel.assign(sh_r);
                        }
                    }
                }
            } else {
                // Branch 2: same-volume outside overwrite\ (%TEMP%\...) -> remove key from overwrite map & detach slot!
                if (src_ow_state != nullptr) {
                    const std::wstring old_key(
                        src_ow_state->folded_path, src_ow_state->folded_len);
                    const auto old_it = rt.ow_path_map.find(old_key);
                    if (old_it != rt.ow_path_map.end() && old_it->second == src_ow_state) {
                        rt.ow_path_map.erase(old_it);
                    }
                    if (src_ow_state->open_count > 0) {
                        src_ow_state->open_count -= 1;
                    }
                    if (src_ow_state->open_count == 0) {
                        rt.ow_pool.Release(src_ow_state);
                    }
                }
                if (h_it != rt.handle_table.end()) {
                    h_it->second.is_overwrite = false;
                    h_it->second.ow_state = nullptr;
                    h_it->second.physical_nt = target_nt;
                    h_it->second.folded_virtual_nt.assign(dst_folded);
                    h_it->second.zone = dst_zone;
                    h_it->second.virtual_zone = Zone::Passthrough;
                    h_it->second.folded_virtual_rel.clear();
                }
            }
            ::ReleaseSRWLockExclusive(&rt.srwlock);
            return st;
        }

        // Branch 3: cross-volume STATUS_NOT_SAME_DEVICE (copy from ByteOffset=0 + delete src + safe rollback!)
        if (st == kStatusNotSameDevice) {
            if (src_is_dir) {
                return kStatusNotSameDevice;
            }
            bool created_new_dst = false;
            const NTSTATUS cp_st = CopySourceToDestinationFile(
                FileHandle, src_has_read_data, src_physical_nt, target_nt, replace_if_exists,
                &created_new_dst);
            if (!NT_SUCCESS(cp_st)) {
                return cp_st;
            }
            const NTSTATUS del_st = DeleteSourceViaFileDisposition(FileHandle);
            if (!NT_SUCCESS(del_st)) {
                // Safe rollback: delete dst ONLY if created by this call (NEVER erase pre-existing dst!)
                if (created_new_dst) {
                    ReentrancyGuard guard;
                    ::DeleteFileW(Win32FromNtPath(target_nt).c_str());
                }
                return del_st;
            }
            if (IsProtectedZone(dst_zone)) {
                ClearWhiteout(rt, dst_zone, dst_rel);
            }
            if (IsProtectedZone(src_vzone) && !same_virtual_path &&
                DoesLowerLayerExist(rt, src_vzone, src_vrel)) {
                AddWhiteout(rt, src_vzone, src_vrel);
            }
            // Do NOT migrate tracking to dst; keep FileHandle bound to src with whiteout_committed = true!
            ::AcquireSRWLockExclusive(&rt.srwlock);
            const auto h_it = rt.handle_table.find(FileHandle);
            if (h_it != rt.handle_table.end()) {
                h_it->second.whiteout_committed = true;
                if (h_it->second.ow_state != nullptr) {
                    h_it->second.ow_state->delete_pending = true;
                }
            }
            ::ReleaseSRWLockExclusive(&rt.srwlock);
            if (IoStatusBlock != nullptr) {
                (void)SehWriteDirBufferPod(nullptr, nullptr, 0, IoStatusBlock, kStatusSuccess);
            }
            return kStatusSuccess;
        }
        return st;
    }

    return orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
}

NTSTATUS NTAPI DetourNtSetInformationFile(
    HANDLE FileHandle,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass) {
    const auto orig = g_orig_NtSetInformationFile.load(std::memory_order_acquire);
    if (!g_vfs_armed.load(std::memory_order_acquire) || IsDllShutdownInProgress() ||
        IsVfsReentrant() || FileHandle == nullptr) {
        return orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
    }

    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
    }

    // Hook #7b: FileRenameInformation (10) & FileRenameInformationEx (65)
    if (FileInformationClass == 10 || FileInformationClass == 65) {
        return HandleFileRename(
            *rt, FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
    }

    // Hook #7a: FileDispositionInformation (13) & FileDispositionInformationEx (64)
    if (FileInformationClass == 13 || FileInformationClass == 64) {
        bool is_tracked = false;
        bool is_protected = false;
        bool is_overwrite = false;
        bool req_delete = false;
        bool opened_del_on_close = false;
        bool prev_whiteout_committed = false;
        Zone vzone = Zone::Passthrough;
        std::wstring vrel;

        {
            ::AcquireSRWLockShared(&rt->srwlock);
            const auto it = rt->handle_table.find(FileHandle);
            if (it != rt->handle_table.end() &&
                (it->second.is_protected || it->second.is_overwrite)) {
                is_tracked = true;
                is_protected = it->second.is_protected;
                is_overwrite = it->second.is_overwrite;
                req_delete = it->second.requested_delete;
                opened_del_on_close = it->second.opened_delete_on_close;
                prev_whiteout_committed = it->second.whiteout_committed;
                vzone = it->second.virtual_zone;
                vrel = it->second.folded_virtual_rel;
            }
            ::ReleaseSRWLockShared(&rt->srwlock);
        }

        if (!is_tracked) {
            return orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
        }

        bool want_delete = false;
        bool posix = false;
        const NTSTATUS parse_st =
            SehReadDispositionPod(FileInformation, Length, FileInformationClass, &want_delete, &posix);
        if (!NT_SUCCESS(parse_st)) {
            return parse_st;
        }

        if (is_protected) {
            if (!req_delete) {
                return kStatusAccessDenied;
            }
            bool new_whiteout_committed = prev_whiteout_committed;
            if (want_delete && posix) {
                AddWhiteout(*rt, vzone, vrel);
                new_whiteout_committed = true;
            } else if (!want_delete && prev_whiteout_committed && !opened_del_on_close) {
                ClearWhiteout(*rt, vzone, vrel);
                new_whiteout_committed = false;
            }
            ::AcquireSRWLockExclusive(&rt->srwlock);
            const auto it = rt->handle_table.find(FileHandle);
            if (it != rt->handle_table.end()) {
                it->second.delete_on_close = want_delete;
                it->second.whiteout_committed = new_whiteout_committed;
            }
            ::ReleaseSRWLockExclusive(&rt->srwlock);

            if (IoStatusBlock != nullptr) {
                (void)SehWriteDirBufferPod(nullptr, nullptr, 0, IoStatusBlock, kStatusSuccess);
            }
            return kStatusSuccess;
        }

        if (is_overwrite) {
            const NTSTATUS st =
                orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
            if (NT_SUCCESS(st)) {
                bool commit_now = false;
                bool rollback_now = false;
                if (want_delete && posix && IsProtectedZone(vzone) &&
                    DoesLowerLayerExist(*rt, vzone, vrel)) {
                    AddWhiteout(*rt, vzone, vrel);
                    commit_now = true;
                } else if (!want_delete && prev_whiteout_committed && !opened_del_on_close &&
                           IsProtectedZone(vzone)) {
                    ClearWhiteout(*rt, vzone, vrel);
                    rollback_now = true;
                }
                ::AcquireSRWLockExclusive(&rt->srwlock);
                const auto it = rt->handle_table.find(FileHandle);
                if (it != rt->handle_table.end()) {
                    if (it->second.ow_state != nullptr) {
                        it->second.ow_state->delete_pending = want_delete;
                    }
                    if (commit_now) {
                        it->second.whiteout_committed = true;
                    } else if (rollback_now) {
                        it->second.whiteout_committed = false;
                    }
                }
                ::ReleaseSRWLockExclusive(&rt->srwlock);
            }
            return st;
        }
    }

    return orig(FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
}

NTSTATUS NTAPI DetourNtClose(HANDLE Handle) {
    const auto orig = g_orig_NtClose.load(std::memory_order_acquire);
    if (!g_vfs_armed.load(std::memory_order_acquire) || IsDllShutdownInProgress() ||
        g_active_vfs_handles.load(std::memory_order_acquire) == 0 || Handle == nullptr) {
        return orig(Handle);
    }

    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return orig(Handle);
    }

    // Shared-first probe before acquiring exclusive lock
    ::AcquireSRWLockShared(&rt->srwlock);
    const bool maybe_tracked = (rt->handle_table.find(Handle) != rt->handle_table.end());
    ::ReleaseSRWLockShared(&rt->srwlock);
    if (!maybe_tracked) {
        return orig(Handle);
    }

    // Erase handle STRICTLY BEFORE calling orig(Handle) to eliminate handle-value reuse races!
    VfsHandleSlot slot{};
    bool had_slot = false;
    ::AcquireSRWLockExclusive(&rt->srwlock);
    const auto it = rt->handle_table.find(Handle);
    if (it != rt->handle_table.end()) {
        slot = std::move(it->second);
        rt->handle_table.erase(it);
        g_active_vfs_handles.store(rt->handle_table.size(), std::memory_order_release);
        had_slot = true;
    }
    ::ReleaseSRWLockExclusive(&rt->srwlock);

    const NTSTATUS st = orig(Handle);
    if (!had_slot) {
        return st;
    }

    if (slot.dir_state != nullptr) {
        slot.dir_state->Release();
        slot.dir_state = nullptr;
    }

    if (slot.is_protected && (slot.opened_delete_on_close || slot.delete_on_close) &&
        !slot.whiteout_committed) {
        AddWhiteout(*rt, slot.virtual_zone, slot.folded_virtual_rel);
    }

    if (slot.is_overwrite && slot.ow_state != nullptr) {
        bool reached_zero = false;
        bool was_delete_pending = false;
        std::wstring current_ow_folded;

        ::AcquireSRWLockExclusive(&rt->srwlock);
        if (slot.opened_delete_on_close) {
            slot.ow_state->delete_pending = true;
        }
        if (slot.ow_state->open_count > 0) {
            slot.ow_state->open_count -= 1;
        }
        reached_zero = (slot.ow_state->open_count == 0);
        if (reached_zero) {
            was_delete_pending = slot.ow_state->delete_pending;
            current_ow_folded.assign(slot.ow_state->folded_path, slot.ow_state->folded_len);
            const auto map_it = rt->ow_path_map.find(current_ow_folded);
            if (map_it != rt->ow_path_map.end() && map_it->second == slot.ow_state) {
                rt->ow_path_map.erase(map_it);
            }
            rt->ow_pool.Release(slot.ow_state);
        }
        ::ReleaseSRWLockExclusive(&rt->srwlock);

        // Strictly OUTSIDE g_vfs_srwlock: probe current post-rename overwrite path from OverwritePathState
        // (IMPORTANT #1 fix: avoids stale slot.physical_nt / slot.folded_virtual_rel after Case 4 Branch 1 rename!)
        if (reached_zero && was_delete_pending && !slot.whiteout_committed) {
            std::wstring probe_nt = current_ow_folded.empty() ? slot.physical_nt : current_ow_folded;
            Zone target_zone = slot.virtual_zone;
            std::wstring target_rel = slot.folded_virtual_rel;
            if (!current_ow_folded.empty()) {
                std::wstring_view ow_rel;
                if (rt->zones.Classify(current_ow_folded, ow_rel) == Zone::Overwrite) {
                    Zone parsed_zone = Zone::Passthrough;
                    std::wstring_view parsed_rel;
                    if (ParseOverwriteRel(ow_rel, parsed_zone, parsed_rel)) {
                        target_zone = parsed_zone;
                        target_rel.assign(parsed_rel);
                    }
                }
            }
            if (IsProtectedZone(target_zone) && !QueryPhysicalAttrsRaw(probe_nt) &&
                DoesLowerLayerExist(*rt, target_zone, target_rel)) {
                AddWhiteout(*rt, target_zone, target_rel);
            }
        }
    }

    if (slot.is_saves_write && !slot.folded_virtual_rel.empty() &&
        !IsIgnoredSaveSuffix(slot.folded_virtual_rel)) {
        PushSaveEvent(*rt, "saved", slot.physical_nt);
    }

    return st;
}

template <typename FnPtr>
bool InstallSingleHook(
    HMODULE ntdll,
    const char* name,
    void* detour,
    std::atomic<FnPtr>& orig_out,
    safetyhook::InlineHook& hook_out) {
    void* target = reinterpret_cast<void*>(::GetProcAddress(ntdll, name));
    if (target == nullptr) {
        return false;
    }
    auto created = safetyhook::InlineHook::create(
        target, detour, safetyhook::InlineHook::StartDisabled);
    if (!created.has_value()) {
        return false;
    }
    // Store original trampoline STRICTLY BEFORE enabling the hook!
    orig_out.store(created->template original<FnPtr>(), std::memory_order_release);
    hook_out = std::move(*created);
    auto en = hook_out.enable();
    return en.has_value();
}

bool InstallNtHooksOnce(ImmortalVfsRuntime& rt) {
    if (g_hooks_installed.load(std::memory_order_acquire)) {
        return true;
    }
    std::lock_guard<std::mutex> lock(rt.install_mu);
    if (g_hooks_installed.load(std::memory_order_acquire)) {
        return true;
    }

    HMODULE ntdll = ::GetModuleHandleW(L"ntdll.dll");
    if (ntdll == nullptr) {
        return false;
    }

    // Ensure TLS slot & RtlDllShutdownInProgress are initialized before any hook goes live
    (void)GetVfsTlsSlot();
    (void)IsDllShutdownInProgress();

    // Resolve unhooked NtReadFile for ByteOffset=0 cross-volume rename reads (we NEVER hook NtReadFile!)
    g_orig_NtReadFile.store(
        reinterpret_cast<NtReadFileFn>(::GetProcAddress(ntdll, "NtReadFile")),
        std::memory_order_release);

    const bool ok1 = InstallSingleHook(
        ntdll, "NtCreateFile", reinterpret_cast<void*>(&DetourNtCreateFile), g_orig_NtCreateFile,
        rt.h_create);
    const bool ok2 = InstallSingleHook(
        ntdll, "NtOpenFile", reinterpret_cast<void*>(&DetourNtOpenFile), g_orig_NtOpenFile,
        rt.h_open);
    const bool ok3 = InstallSingleHook(
        ntdll, "NtQueryAttributesFile", reinterpret_cast<void*>(&DetourNtQueryAttributesFile),
        g_orig_NtQueryAttributesFile, rt.h_query_attr);
    const bool ok4 = InstallSingleHook(
        ntdll, "NtQueryFullAttributesFile",
        reinterpret_cast<void*>(&DetourNtQueryFullAttributesFile),
        g_orig_NtQueryFullAttributesFile, rt.h_query_full);
    const bool ok5 = InstallSingleHook(
        ntdll, "NtQueryDirectoryFile", reinterpret_cast<void*>(&DetourNtQueryDirectoryFile),
        g_orig_NtQueryDirectoryFile, rt.h_query_dir);
    const bool ok7 = InstallSingleHook(
        ntdll, "NtSetInformationFile", reinterpret_cast<void*>(&DetourNtSetInformationFile),
        g_orig_NtSetInformationFile, rt.h_set_info);
    const bool ok8 = InstallSingleHook(
        ntdll, "NtClose", reinterpret_cast<void*>(&DetourNtClose), g_orig_NtClose, rt.h_close);

    // NtQueryDirectoryFileEx is present on Win10 1709+ / Win11; tolerate missing on older builds
    if (::GetProcAddress(ntdll, "NtQueryDirectoryFileEx") != nullptr) {
        (void)InstallSingleHook(
            ntdll, "NtQueryDirectoryFileEx",
            reinterpret_cast<void*>(&DetourNtQueryDirectoryFileEx),
            g_orig_NtQueryDirectoryFileEx, rt.h_query_dir_ex);
    }

    if (!(ok1 && ok2 && ok3 && ok4 && ok5 && ok7 && ok8)) {
        return false;
    }
    g_hooks_installed.store(true, std::memory_order_release);
    return true;
}

}  // namespace

bool InstallAndArmNtHooks(const VfsManifest& manifest) {
    auto* rt = GetOrCreateRuntime();
    if (rt == nullptr) {
        return false;
    }
    if (!InstallNtHooksOnce(*rt)) {
        rt->mode = VfsMode::Unavailable;
        return false;
    }

    // Disarm while swapping session state
    g_vfs_armed.store(false, std::memory_order_release);

    ZoneTable new_zones;
    if (!new_zones.Initialize(manifest)) {
        rt->mode = VfsMode::Unavailable;
        return false;
    }

    auto to_nt = [](const std::wstring& win32) -> std::wstring {
        if (win32.empty()) {
            return {};
        }
        wchar_t buf[kMaxVfsPathChars]{};
        size_t len = 0;
        if (!NormalizeWin32ToFoldedNtPath(win32, buf, len)) {
            return {};
        }
        return std::wstring(buf, len);
    };

    std::vector<PreFoldedLayer> data_l;
    std::vector<PreFoldedLayer> docs_l;
    std::vector<PreFoldedLayer> ptxt_l;
    for (const auto& layer : manifest.layers) {
        const std::wstring nt = to_nt(layer.source_dir);
        if (nt.empty()) {
            continue;
        }
        PreFoldedLayer pf{nt, layer.priority, layer.plugin_id};
        if (layer.mount == "data") {
            data_l.push_back(std::move(pf));
        } else if (layer.mount == "docs_ini") {
            docs_l.push_back(std::move(pf));
        } else if (layer.mount == "plugins_txt") {
            ptxt_l.push_back(std::move(pf));
        }
    }

    ::AcquireSRWLockExclusive(&rt->srwlock);
    rt->manifest = manifest;
    rt->zones = new_zones;
    rt->game_data_nt = to_nt(manifest.game_data_dir);
    rt->docs_ini_nt = to_nt(manifest.docs_ini_dir);
    rt->plugins_txt_nt = to_nt(manifest.plugins_txt_path);
    rt->overwrite_nt = to_nt(manifest.overwrite_dir);
    rt->vfs_dirs_nt = to_nt(manifest.vfs_dirs_root);
    rt->xnvse_shim_nt = to_nt(manifest.xnvse_shim_path);
    rt->data_layers = std::move(data_l);
    rt->docs_ini_layers = std::move(docs_l);
    rt->plugins_txt_layers = std::move(ptxt_l);
    rt->whiteouts.clear();
    rt->whiteouts.reserve(512);
    rt->handle_table.clear();
    rt->handle_table.reserve(4096);
    rt->ow_path_map.clear();
    rt->ow_path_map.reserve(1024);
    rt->ow_pool.ResetAll();
    rt->telemetry.Reset();
    rt->rules_count = static_cast<uint32_t>(
        rt->data_layers.size() + rt->docs_ini_layers.size() + rt->plugins_txt_layers.size() +
        (rt->xnvse_shim_nt.empty() ? 0U : 1U));
    rt->mode = VfsMode::Active;
    g_active_vfs_handles.store(0, std::memory_order_release);
    ::ReleaseSRWLockExclusive(&rt->srwlock);

    ::AcquireSRWLockExclusive(&rt->save_ring_lock);
    rt->save_events.clear();
    ::ReleaseSRWLockExclusive(&rt->save_ring_lock);

    g_vfs_armed.store(true, std::memory_order_release);
    return true;
}

void DisarmNtHooksFast() noexcept {
    g_vfs_armed.store(false, std::memory_order_release);
}

void ResetVfsStateForTest() {
    g_vfs_armed.store(false, std::memory_order_release);
    g_sim_cross_volume.store(false, std::memory_order_release);
    g_sim_cross_vol_src_del_fail.store(false, std::memory_order_release);
    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return;
    }
    ::AcquireSRWLockExclusive(&rt->srwlock);
    for (auto& [_, slot] : rt->handle_table) {
        if (slot.dir_state != nullptr) {
            slot.dir_state->Release();
            slot.dir_state = nullptr;
        }
    }
    rt->whiteouts.clear();
    rt->handle_table.clear();
    rt->ow_path_map.clear();
    rt->ow_pool.ResetAll();
    rt->telemetry.Reset();
    rt->mode = VfsMode::Disabled;
    g_active_vfs_handles.store(0, std::memory_order_release);
    ::ReleaseSRWLockExclusive(&rt->srwlock);

    ::AcquireSRWLockExclusive(&rt->save_ring_lock);
    rt->save_events.clear();
    ::ReleaseSRWLockExclusive(&rt->save_ring_lock);
}

VfsStatusSnapshot GetVfsStatusSnapshot() {
    VfsStatusSnapshot snap{};
    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return snap;
    }
    snap.mode = rt->mode;
    snap.rules_count = rt->rules_count;
    snap.vfs_hits = rt->telemetry.vfs_hits.load(std::memory_order_relaxed);
    snap.vfs_cow_count = rt->telemetry.vfs_cow_count.load(std::memory_order_relaxed);
    snap.vfs_whiteouts = rt->telemetry.vfs_whiteouts.load(std::memory_order_relaxed);
    snap.vfs_passthrough_count = rt->telemetry.vfs_passthrough_count.load(std::memory_order_relaxed);
    snap.recent_events = rt->telemetry.SnapshotRecent();
    return snap;
}

std::vector<VfsSaveEvent> DrainPendingSaveEvents() {
    std::vector<VfsSaveEvent> out;
    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return out;
    }
    ::AcquireSRWLockExclusive(&rt->save_ring_lock);
    out.reserve(rt->save_events.size());
    while (!rt->save_events.empty()) {
        out.push_back(std::move(rt->save_events.front()));
        rt->save_events.pop_front();
    }
    ::ReleaseSRWLockExclusive(&rt->save_ring_lock);
    return out;
}

size_t ActiveVfsHandleCount() noexcept {
    return g_active_vfs_handles.load(std::memory_order_acquire);
}

size_t ActiveOverwritePathStateCount() noexcept {
    auto* rt = g_runtime.load(std::memory_order_acquire);
    if (rt == nullptr) {
        return 0;
    }
    ::AcquireSRWLockShared(&rt->srwlock);
    const size_t n = rt->ow_pool.ActiveCount();
    ::ReleaseSRWLockShared(&rt->srwlock);
    return n;
}

void SetSimulateCrossVolumeRenameForTest(bool enable) noexcept {
    g_sim_cross_volume.store(enable, std::memory_order_release);
}

void SetSimulateCrossVolumeSrcDeleteFailForTest(bool enable) noexcept {
    g_sim_cross_vol_src_del_fail.store(enable, std::memory_order_release);
}

}  // namespace molo::vfs
