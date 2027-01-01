#include "molo/vfs_path.hpp"

#include <algorithm>
#include <cstring>

namespace molo::vfs {

namespace {

using RtlDllShutdownInProgressFn = BOOLEAN(NTAPI*)();
using RtlDowncaseUnicodeStringFn =
    NTSTATUS(NTAPI*)(PUNICODE_STRING DestinationString, PCUNICODE_STRING SourceString, BOOLEAN AllocateDestinationString);

std::atomic<DWORD> g_vfs_tls_slot{TLS_OUT_OF_INDEXES};
std::atomic<RtlDllShutdownInProgressFn> g_rtl_shutdown_fn{nullptr};
std::atomic<bool> g_rtl_shutdown_resolved{false};
std::atomic<RtlDowncaseUnicodeStringFn> g_rtl_downcase_fn{nullptr};
std::atomic<bool> g_rtl_downcase_resolved{false};

RtlDowncaseUnicodeStringFn ResolveRtlDowncase() noexcept {
    if (!g_rtl_downcase_resolved.load(std::memory_order_acquire)) {
        HMODULE ntdll = ::GetModuleHandleW(L"ntdll.dll");
        if (ntdll != nullptr) {
            auto fn = reinterpret_cast<RtlDowncaseUnicodeStringFn>(
                ::GetProcAddress(ntdll, "RtlDowncaseUnicodeString"));
            g_rtl_downcase_fn.store(fn, std::memory_order_release);
        }
        g_rtl_downcase_resolved.store(true, std::memory_order_release);
    }
    return g_rtl_downcase_fn.load(std::memory_order_acquire);
}

bool HasTildeSegment(const wchar_t* buf, size_t len) noexcept {
    for (size_t i = 0; i < len; ++i) {
        if (buf[i] == L'~') {
            return true;
        }
    }
    return false;
}

bool IsDriveNtPath(const wchar_t* buf, size_t len) noexcept {
    return len >= 6 && buf[0] == L'\\' && buf[1] == L'?' && buf[2] == L'?' && buf[3] == L'\\' &&
           ((buf[4] >= L'A' && buf[4] <= L'Z') || (buf[4] >= L'a' && buf[4] <= L'z')) &&
           buf[5] == L':';
}

bool StripTrailingSlashes(wchar_t* buf, size_t& len) noexcept {
    while (len > 7 && buf[len - 1] == L'\\') {
        --len;
    }
    buf[len] = L'\0';
    return len > 0;
}

// Cached drive-letter -> NT device prefix table (e.g. `\Device\HarddiskVolume3` -> `D:`),
// populated once via QueryDosDeviceW so CanonicalizeNtDrivePath executes 0 syscalls on hot paths (IMPORTANT #8).
struct DeviceVolumeMap {
    struct Entry {
        wchar_t drive_letter = L'\0';
        wchar_t device_prefix[128]{};
        size_t prefix_len = 0;
    };
    Entry entries[26]{};
    size_t count = 0;
};

const DeviceVolumeMap& GetDeviceVolumeMap() noexcept {
    static const DeviceVolumeMap map = []() {
        DeviceVolumeMap m{};
        wchar_t drive[3] = {L'A', L':', L'\0'};
        for (wchar_t ch = L'A'; ch <= L'Z'; ++ch) {
            drive[0] = ch;
            wchar_t target[128]{};
            const DWORD len = ::QueryDosDeviceW(drive, target, 128);
            if (len > 0 && target[0] == L'\\') {
                const size_t tlen = std::wcslen(target);
                if (tlen > 0 && tlen < 128 && m.count < 26) {
                    m.entries[m.count].drive_letter = ch;
                    std::memcpy(m.entries[m.count].device_prefix, target, (tlen + 1) * sizeof(wchar_t));
                    m.entries[m.count].prefix_len = tlen;
                    m.count += 1;
                }
            }
        }
        return m;
    }();
    return map;
}

bool EqualsAsciiNoCasePrefix(const wchar_t* s, size_t s_len, const wchar_t* prefix, size_t p_len) noexcept {
    if (s_len < p_len) {
        return false;
    }
    for (size_t i = 0; i < p_len; ++i) {
        wchar_t a = s[i];
        wchar_t b = prefix[i];
        if (a >= L'A' && a <= L'Z') a = static_cast<wchar_t>(a - L'A' + L'a');
        if (b >= L'A' && b <= L'Z') b = static_cast<wchar_t>(b - L'A' + L'a');
        if (a != b) {
            return false;
        }
    }
    return s_len == p_len || s[p_len] == L'\\';
}

// Canonicalizes `/` -> `\`, collapses duplicate `\`, resolves `.` and `..`, translates
// `\Device\HarddiskVolumeN\...`, and ensures `\??\X:\...` prefix.
bool CanonicalizeNtDrivePath(
    const wchar_t* in_buf,
    size_t in_len,
    wchar_t (&out_buf)[kMaxVfsPathChars],
    size_t& out_len) noexcept {
    if (in_len == 0 || in_len >= kMaxVfsPathChars) {
        return false;
    }

    // Normalize slashes into a stack scratch buffer
    wchar_t norm[kMaxVfsPathChars]{};
    for (size_t i = 0; i < in_len; ++i) {
        norm[i] = (in_buf[i] == L'/') ? L'\\' : in_buf[i];
    }

    wchar_t drive_letter = L'\0';
    size_t tail_start = 0;

    if (in_len >= 8 && EqualsAsciiNoCasePrefix(norm, in_len, L"\\Device", 7)) {
        const auto& vmap = GetDeviceVolumeMap();
        for (size_t k = 0; k < vmap.count; ++k) {
            const auto& e = vmap.entries[k];
            if (EqualsAsciiNoCasePrefix(norm, in_len, e.device_prefix, e.prefix_len)) {
                drive_letter = e.drive_letter;
                tail_start = e.prefix_len;
                break;
            }
        }
        if (drive_letter == L'\0') {
            return false;
        }
    } else {
        size_t start = 0;
        if (in_len >= 4 && norm[0] == L'\\' && norm[1] == L'\\' && norm[2] == L'?' && norm[3] == L'\\') {
            start = 4;
        } else if (in_len >= 4 && norm[0] == L'\\' && norm[1] == L'?' && norm[2] == L'?' && norm[3] == L'\\') {
            start = 4;
        }

        // Require drive letter `X:` after prefix
        const size_t rem = in_len - start;
        if (rem < 2 || !((norm[start] >= L'A' && norm[start] <= L'Z') ||
                         (norm[start] >= L'a' && norm[start] <= L'z')) ||
            norm[start + 1] != L':') {
            return false;
        }
        drive_letter = norm[start];
        tail_start = start + 2;
    }

    // Build `\??\X:` prefix
    out_buf[0] = L'\\';
    out_buf[1] = L'?';
    out_buf[2] = L'?';
    out_buf[3] = L'\\';
    out_buf[4] = drive_letter;
    out_buf[5] = L':';
    size_t pos = 6;

    // Parse remaining path segments, resolving `.` and `..`
    size_t seg_starts[128]{};
    size_t seg_count = 0;

    size_t i = tail_start;
    while (i < in_len) {
        while (i < in_len && norm[i] == L'\\') {
            ++i;
        }
        if (i >= in_len) {
            break;
        }
        const size_t seg_begin = i;
        while (i < in_len && norm[i] != L'\\') {
            ++i;
        }
        const size_t seg_len = i - seg_begin;
        if (seg_len == 1 && norm[seg_begin] == L'.') {
            continue;
        }
        if (seg_len == 2 && norm[seg_begin] == L'.' && norm[seg_begin + 1] == L'.') {
            if (seg_count == 0) {
                return false;  // Escapes volume root
            }
            pos = seg_starts[--seg_count];
            continue;
        }
        if (seg_count >= 128) {
            return false;
        }
        if (pos + 1 + seg_len >= kMaxVfsPathChars) {
            return false;
        }
        seg_starts[seg_count++] = pos;
        out_buf[pos++] = L'\\';
        std::wmemcpy(out_buf + pos, norm + seg_begin, seg_len);
        pos += seg_len;
    }

    if (pos == 6) {
        if (pos + 1 >= kMaxVfsPathChars) {
            return false;
        }
        out_buf[pos++] = L'\\';
    }
    out_buf[pos] = L'\0';
    out_len = pos;
    return true;
}

// Expands 8.3 short names on the longest existing parent prefix in Win32 form, keeping any non-existent tail.
void ExpandShortParentPrefix(wchar_t (&nt_buf)[kMaxVfsPathChars], size_t& nt_len) noexcept {
    if (!IsDriveNtPath(nt_buf, nt_len) || !HasTildeSegment(nt_buf + 4, nt_len - 4)) {
        return;
    }

    ReentrancyGuard guard;
    // Strip `\??\` to form Win32 path `X:\...`
    wchar_t win32[kMaxVfsPathChars]{};
    const size_t win32_len = nt_len - 4;
    std::wmemcpy(win32, nt_buf + 4, win32_len);
    win32[win32_len] = L'\0';

    // Find longest existing prefix (whole path or parent directory)
    size_t probe_len = win32_len;
    while (probe_len >= 3) {
        const wchar_t saved = win32[probe_len];
        win32[probe_len] = L'\0';
        const DWORD attrs = ::GetFileAttributesW(win32);
        win32[probe_len] = saved;
        if (attrs != INVALID_FILE_ATTRIBUTES) {
            break;
        }
        // Step back to previous backslash
        size_t slash = probe_len;
        while (slash > 0 && win32[slash - 1] != L'\\') {
            --slash;
        }
        if (slash <= 3) {
            probe_len = 0;
            break;
        }
        probe_len = slash - 1;
    }

    if (probe_len < 3) {
        return;
    }

    wchar_t prefix_in[kMaxVfsPathChars]{};
    std::wmemcpy(prefix_in, win32, probe_len);
    prefix_in[probe_len] = L'\0';

    wchar_t long_prefix[kMaxVfsPathChars]{};
    const DWORD long_len =
        ::GetLongPathNameW(prefix_in, long_prefix, static_cast<DWORD>(kMaxVfsPathChars));
    if (long_len == 0 || long_len >= kMaxVfsPathChars) {
        return;
    }

    const size_t tail_len = win32_len - probe_len;
    const size_t total_len = 4 + static_cast<size_t>(long_len) + tail_len;
    if (total_len >= kMaxVfsPathChars) {
        return;
    }

    nt_buf[0] = L'\\';
    nt_buf[1] = L'?';
    nt_buf[2] = L'?';
    nt_buf[3] = L'\\';
    std::wmemcpy(nt_buf + 4, long_prefix, long_len);
    if (tail_len > 0) {
        std::wmemcpy(nt_buf + 4 + long_len, win32 + probe_len, tail_len);
    }
    nt_buf[total_len] = L'\0';
    nt_len = total_len;
}

bool MatchesPrefix(
    std::wstring_view path,
    std::wstring_view prefix,
    std::wstring_view& out_rel) noexcept {
    if (prefix.empty() || path.size() < prefix.size()) {
        return false;
    }
    if (std::wmemcmp(path.data(), prefix.data(), prefix.size()) != 0) {
        return false;
    }
    if (path.size() == prefix.size()) {
        out_rel = {};
        return true;
    }
    if (path[prefix.size()] == L'\\') {
        out_rel = path.substr(prefix.size() + 1);
        return true;
    }
    return false;
}

void CopyAsciiTruncated(char* dst, size_t dst_cap, std::string_view src) noexcept {
    if (dst_cap == 0) {
        return;
    }
    const size_t n = std::min(src.size(), dst_cap - 1);
    if (n > 0) {
        std::memcpy(dst, src.data(), n);
    }
    dst[n] = '\0';
}

}  // namespace

bool IsDllShutdownInProgress() noexcept {
    if (!g_rtl_shutdown_resolved.load(std::memory_order_acquire)) {
        HMODULE ntdll = ::GetModuleHandleW(L"ntdll.dll");
        if (ntdll != nullptr) {
            auto fn = reinterpret_cast<RtlDllShutdownInProgressFn>(
                ::GetProcAddress(ntdll, "RtlDllShutdownInProgress"));
            g_rtl_shutdown_fn.store(fn, std::memory_order_release);
        }
        g_rtl_shutdown_resolved.store(true, std::memory_order_release);
    }
    const auto fn = g_rtl_shutdown_fn.load(std::memory_order_acquire);
    return fn != nullptr && fn() != FALSE;
}

DWORD GetVfsTlsSlot() noexcept {
    DWORD slot = g_vfs_tls_slot.load(std::memory_order_acquire);
    if (slot != TLS_OUT_OF_INDEXES) {
        return slot;
    }
    const DWORD saved_err = ::GetLastError();
    const DWORD allocated = ::TlsAlloc();
    if (allocated == TLS_OUT_OF_INDEXES) {
        ::SetLastError(saved_err);
        return TLS_OUT_OF_INDEXES;
    }
    DWORD expected = TLS_OUT_OF_INDEXES;
    if (!g_vfs_tls_slot.compare_exchange_strong(
            expected, allocated, std::memory_order_acq_rel, std::memory_order_acquire)) {
        ::TlsFree(allocated);
        ::SetLastError(saved_err);
        return expected;
    }
    ::SetLastError(saved_err);
    return allocated;
}

bool IsVfsReentrant() noexcept {
    const DWORD slot = g_vfs_tls_slot.load(std::memory_order_acquire);
    if (slot == TLS_OUT_OF_INDEXES) {
        return false;
    }
    const DWORD saved_err = ::GetLastError();
    const bool active = (::TlsGetValue(slot) != nullptr);
    ::SetLastError(saved_err);
    return active;
}

ReentrancyGuard::ReentrancyGuard() noexcept
    : slot_(GetVfsTlsSlot()), saved_err_(::GetLastError()) {
    if (slot_ == TLS_OUT_OF_INDEXES) {
        return;
    }
    if (::TlsGetValue(slot_) == nullptr) {
        ::TlsSetValue(slot_, reinterpret_cast<void*>(static_cast<uintptr_t>(1)));
        acquired_ = true;
    }
    ::SetLastError(saved_err_);
}

ReentrancyGuard::~ReentrancyGuard() noexcept {
    if (acquired_ && slot_ != TLS_OUT_OF_INDEXES) {
        ::TlsSetValue(slot_, nullptr);
    }
    ::SetLastError(saved_err_);
}

bool FoldUnicodeInPlace(wchar_t* buf, size_t len) noexcept {
    if (buf == nullptr || len == 0 || len >= kMaxVfsPathChars) {
        return false;
    }
    const auto fn = ResolveRtlDowncase();
    if (fn != nullptr) {
        UNICODE_STRING u{};
        u.Buffer = buf;
        u.Length = static_cast<USHORT>(len * sizeof(wchar_t));
        u.MaximumLength = static_cast<USHORT>((len + 1) * sizeof(wchar_t));
        if (NT_SUCCESS(fn(&u, &u, FALSE))) {
            buf[len] = L'\0';
            return true;
        }
    }
    // Fallback ASCII lowering only if RtlDowncaseUnicodeString unavailable
    for (size_t i = 0; i < len; ++i) {
        if (buf[i] >= L'A' && buf[i] <= L'Z') {
            buf[i] = static_cast<wchar_t>(buf[i] - L'A' + L'a');
        }
    }
    buf[len] = L'\0';
    return true;
}

bool NormalizeWin32ToFoldedNtPath(
    std::wstring_view win32_path,
    wchar_t (&out_buf)[kMaxVfsPathChars],
    size_t& out_len) noexcept {
    if (win32_path.empty() || win32_path.size() >= kMaxVfsPathChars) {
        return false;
    }
    if (!CanonicalizeNtDrivePath(win32_path.data(), win32_path.size(), out_buf, out_len)) {
        return false;
    }
    ExpandShortParentPrefix(out_buf, out_len);
    StripTrailingSlashes(out_buf, out_len);
    return FoldUnicodeInPlace(out_buf, out_len);
}

bool NormalizeAndFoldNtPath(
    HANDLE root_dir,
    const UNICODE_STRING* obj_name,
    wchar_t (&out_buf)[kMaxVfsPathChars],
    size_t& out_len,
    RootDirLookupFn handle_lookup) noexcept {
    out_len = 0;
    if (obj_name == nullptr || obj_name->Buffer == nullptr || obj_name->Length == 0 ||
        (obj_name->Length & 1U) != 0) {
        return false;
    }
    const size_t name_chars = static_cast<size_t>(obj_name->Length) / sizeof(wchar_t);
    if (name_chars == 0 || name_chars >= kMaxVfsPathChars) {
        return false;
    }

    wchar_t combined[kMaxVfsPathChars]{};
    size_t combined_len = 0;

    if (root_dir != nullptr) {
        wchar_t base[kMaxVfsPathChars]{};
        size_t base_len = 0;
        bool resolved_base = false;

        if (handle_lookup != nullptr) {
            resolved_base = handle_lookup(root_dir, base, base_len);
        }
        if (!resolved_base) {
            ReentrancyGuard guard;
            if (::GetFileType(root_dir) != FILE_TYPE_DISK) {
                return false;
            }
            wchar_t final_buf[kMaxVfsPathChars]{};
            const DWORD flen = ::GetFinalPathNameByHandleW(
                root_dir, final_buf, static_cast<DWORD>(kMaxVfsPathChars), VOLUME_NAME_DOS);
            if (flen == 0 || flen >= kMaxVfsPathChars) {
                return false;
            }
            if (!CanonicalizeNtDrivePath(final_buf, flen, base, base_len)) {
                return false;
            }
            resolved_base = true;
        }
        if (!resolved_base || base_len == 0) {
            return false;
        }
        StripTrailingSlashes(base, base_len);

        const bool name_starts_slash =
            (obj_name->Buffer[0] == L'\\' || obj_name->Buffer[0] == L'/');
        const size_t sep = name_starts_slash ? 0 : 1;
        if (base_len + sep + name_chars >= kMaxVfsPathChars) {
            return false;
        }
        std::wmemcpy(combined, base, base_len);
        if (sep == 1) {
            combined[base_len] = L'\\';
        }
        std::wmemcpy(combined + base_len + sep, obj_name->Buffer, name_chars);
        combined_len = base_len + sep + name_chars;
    } else {
        std::wmemcpy(combined, obj_name->Buffer, name_chars);
        combined_len = name_chars;
    }

    if (!CanonicalizeNtDrivePath(combined, combined_len, out_buf, out_len)) {
        return false;
    }
    ExpandShortParentPrefix(out_buf, out_len);
    StripTrailingSlashes(out_buf, out_len);
    return FoldUnicodeInPlace(out_buf, out_len);
}

bool ZoneTable::Initialize(const VfsManifest& manifest) noexcept {
    game_data_len_ = 0;
    docs_ini_len_ = 0;
    plugins_txt_len_ = 0;
    saves_len_ = 0;
    overwrite_len_ = 0;

    if (!NormalizeWin32ToFoldedNtPath(manifest.game_data_dir, game_data_, game_data_len_)) {
        return false;
    }
    if (!NormalizeWin32ToFoldedNtPath(manifest.overwrite_dir, overwrite_, overwrite_len_)) {
        return false;
    }
    if (!manifest.docs_ini_dir.empty()) {
        (void)NormalizeWin32ToFoldedNtPath(manifest.docs_ini_dir, docs_ini_, docs_ini_len_);
    }
    if (!manifest.plugins_txt_path.empty()) {
        (void)NormalizeWin32ToFoldedNtPath(
            manifest.plugins_txt_path, plugins_txt_, plugins_txt_len_);
    }
    if (!manifest.saves_dir.empty()) {
        (void)NormalizeWin32ToFoldedNtPath(manifest.saves_dir, saves_, saves_len_);
    }
    return true;
}

Zone ZoneTable::Classify(
    std::wstring_view folded_nt_path,
    std::wstring_view& out_rel) const noexcept {
    out_rel = {};
    if (folded_nt_path.empty()) {
        return Zone::Passthrough;
    }
    // Order matters: SavesPassive MUST precede DocsIni because Saves\ lives inside DocsIni!
    if (saves_len_ > 0 && MatchesPrefix(folded_nt_path, {saves_, saves_len_}, out_rel)) {
        return Zone::SavesPassive;
    }
    if (overwrite_len_ > 0 &&
        MatchesPrefix(folded_nt_path, {overwrite_, overwrite_len_}, out_rel)) {
        return Zone::Overwrite;
    }
    if (plugins_txt_len_ > 0 &&
        folded_nt_path == std::wstring_view(plugins_txt_, plugins_txt_len_)) {
        out_rel = L"plugins.txt";
        return Zone::PluginsTxt;
    }
    if (game_data_len_ > 0 &&
        MatchesPrefix(folded_nt_path, {game_data_, game_data_len_}, out_rel)) {
        return Zone::GameData;
    }
    if (docs_ini_len_ > 0 && MatchesPrefix(folded_nt_path, {docs_ini_, docs_ini_len_}, out_rel)) {
        return Zone::DocsIni;
    }
    return Zone::Passthrough;
}

OverwritePathState* OverwritePathStatePool::Acquire(std::wstring_view folded_path) noexcept {
    if (folded_path.empty() || folded_path.size() >= kMaxVfsPathChars) {
        return nullptr;
    }
    for (auto& slot : slots_) {
        if (!slot.in_use) {
            std::wmemcpy(slot.folded_path, folded_path.data(), folded_path.size());
            slot.folded_path[folded_path.size()] = L'\0';
            slot.folded_len = folded_path.size();
            slot.open_count = 0;
            slot.delete_pending = false;
            slot.in_use = true;
            return &slot;
        }
    }
    return nullptr;
}

void OverwritePathStatePool::Release(OverwritePathState* state) noexcept {
    if (state == nullptr) {
        return;
    }
    state->folded_path[0] = L'\0';
    state->folded_len = 0;
    state->open_count = 0;
    state->delete_pending = false;
    state->in_use = false;
}

void OverwritePathStatePool::ResetAll() noexcept {
    for (auto& slot : slots_) {
        slot.folded_path[0] = L'\0';
        slot.folded_len = 0;
        slot.open_count = 0;
        slot.delete_pending = false;
        slot.in_use = false;
    }
}

size_t OverwritePathStatePool::ActiveCount() const noexcept {
    size_t count = 0;
    for (const auto& slot : slots_) {
        if (slot.in_use) {
            ++count;
        }
    }
    return count;
}

void TelemetryRing::Record(
    std::string_view op,
    std::string_view path,
    std::string_view target,
    uint64_t ts_ms) noexcept {
    ::AcquireSRWLockExclusive(&lock_);
    PodSlot& slot = slots_[write_seq_ % kCapacity];
    slot.ts_ms = ts_ms;
    CopyAsciiTruncated(slot.op, sizeof(slot.op), op);
    CopyAsciiTruncated(slot.path, sizeof(slot.path), path);
    CopyAsciiTruncated(slot.target, sizeof(slot.target), target);
    ++write_seq_;
    ::ReleaseSRWLockExclusive(&lock_);
}

std::vector<VfsTraceEvent> TelemetryRing::SnapshotRecent() const {
    PodSlot copy[kCapacity]{};
    uint64_t seq = 0;
    ::AcquireSRWLockShared(&lock_);
    seq = write_seq_;
    std::memcpy(copy, slots_, sizeof(copy));
    ::ReleaseSRWLockShared(&lock_);

    const size_t count = static_cast<size_t>(std::min<uint64_t>(seq, kCapacity));
    const uint64_t start = (seq > kCapacity) ? (seq - kCapacity) : 0;
    std::vector<VfsTraceEvent> out;
    out.reserve(count);
    for (size_t i = 0; i < count; ++i) {
        const PodSlot& s = copy[(start + i) % kCapacity];
        out.push_back(VfsTraceEvent{s.ts_ms, s.op, s.path, s.target});
    }
    return out;
}

void TelemetryRing::Reset() noexcept {
    ::AcquireSRWLockExclusive(&lock_);
    write_seq_ = 0;
    std::memset(slots_, 0, sizeof(slots_));
    ::ReleaseSRWLockExclusive(&lock_);
    vfs_hits.store(0, std::memory_order_relaxed);
    vfs_cow_count.store(0, std::memory_order_relaxed);
    vfs_whiteouts.store(0, std::memory_order_relaxed);
    vfs_passthrough_count.store(0, std::memory_order_relaxed);
}

}  // namespace molo::vfs
