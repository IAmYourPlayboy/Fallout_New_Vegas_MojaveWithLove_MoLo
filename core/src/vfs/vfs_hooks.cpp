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

using NtCloseFn = NTSTATUS(NTAPI*)(HANDLE Handle);

struct PreFoldedLayer {
    std::wstring source_nt_prefix;  // `\??\...` without trailing slash
    int32_t priority = 100;
    std::string plugin_id;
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
    ::AcquireSRWLockExclusive(&rt.srwlock);
    if (slot.is_overwrite && !slot.physical_nt.empty()) {
        wchar_t ow_folded[kMaxVfsPathChars]{};
        size_t ow_len = 0;
        if (NormalizeWin32ToFoldedNtPath(Win32FromNtPath(slot.physical_nt), ow_folded, ow_len)) {
            std::wstring key(ow_folded, ow_len);
            auto it = rt.ow_path_map.find(key);
            OverwritePathState* ps = nullptr;
            if (it != rt.ow_path_map.end()) {
                ps = it->second;
            } else {
                ps = rt.ow_pool.Acquire(key);
                if (ps != nullptr) {
                    rt.ow_path_map.emplace(std::move(key), ps);
                }
            }
            if (ps != nullptr) {
                ps->open_count += 1;
                slot.ow_state = ps;
            }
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
    return g_orig_NtQueryDirectoryFile.load(std::memory_order_acquire)(
        FileHandle, Event, ApcRoutine, ApcContext, IoStatusBlock, FileInformation, Length,
        FileInformationClass, ReturnSingleEntry, FileName, RestartScan);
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
    return g_orig_NtQueryDirectoryFileEx.load(std::memory_order_acquire)(
        FileHandle, Event, ApcRoutine, ApcContext, IoStatusBlock, FileInformation, Length,
        FileInformationClass, QueryFlags, FileName);
}

NTSTATUS NTAPI DetourNtSetInformationFile(
    HANDLE FileHandle,
    PIO_STATUS_BLOCK IoStatusBlock,
    PVOID FileInformation,
    ULONG Length,
    ULONG FileInformationClass) {
    return g_orig_NtSetInformationFile.load(std::memory_order_acquire)(
        FileHandle, IoStatusBlock, FileInformation, Length, FileInformationClass);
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

    if (slot.is_protected && (slot.opened_delete_on_close || slot.delete_on_close) &&
        !slot.whiteout_committed) {
        AddWhiteout(*rt, slot.virtual_zone, slot.folded_virtual_rel);
    }

    if (slot.is_overwrite && slot.ow_state != nullptr) {
        ::AcquireSRWLockExclusive(&rt->srwlock);
        if (slot.opened_delete_on_close) {
            slot.ow_state->delete_pending = true;
        }
        if (slot.ow_state->open_count > 0) {
            slot.ow_state->open_count -= 1;
        }
        const bool reached_zero = (slot.ow_state->open_count == 0);
        if (reached_zero) {
            const std::wstring key(slot.ow_state->folded_path, slot.ow_state->folded_len);
            const auto map_it = rt->ow_path_map.find(key);
            if (map_it != rt->ow_path_map.end() && map_it->second == slot.ow_state) {
                rt->ow_path_map.erase(map_it);
            }
            rt->ow_pool.Release(slot.ow_state);
        }
        ::ReleaseSRWLockExclusive(&rt->srwlock);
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
