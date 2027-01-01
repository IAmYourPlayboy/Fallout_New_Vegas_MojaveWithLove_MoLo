#include "molo/session_handshake.hpp"

#include <algorithm>
#include <charconv>
#include <nlohmann/json.hpp>

#include "molo/phase1_shared.hpp"
#include "molo/win32_raii.hpp"

namespace molo {

namespace {

std::wstring NormalizeWinPath(std::string_view utf8) {
    std::wstring w = Utf8ToWide(utf8);
    std::replace(w.begin(), w.end(), L'/', L'\\');
    while (w.size() > 3 && w.back() == L'\\') {
        w.pop_back();
    }
    return w;
}

bool EndsWithCaseInsensitive(std::wstring_view haystack, std::wstring_view suffix) noexcept {
    if (haystack.size() < suffix.size()) {
        return false;
    }
    const auto tail = haystack.substr(haystack.size() - suffix.size());
    return ::CompareStringOrdinal(
               tail.data(), static_cast<int>(tail.size()), suffix.data(),
               static_cast<int>(suffix.size()), TRUE) == CSTR_EQUAL;
}

}  // namespace

bool PathsEqualCaseInsensitiveUtf8(std::string_view a, std::string_view b) {
    const std::wstring wa = NormalizeWinPath(a);
    const std::wstring wb = NormalizeWinPath(b);
    if (wa.empty() || wb.empty()) {
        return false;
    }
    return ::CompareStringOrdinal(
               wa.c_str(), static_cast<int>(wa.size()), wb.c_str(), static_cast<int>(wb.size()),
               TRUE) == CSTR_EQUAL;
}

Result<SessionHandshake> ParseSessionHandshakeJson(std::string_view json_utf8) {
    const nlohmann::json doc =
        nlohmann::json::parse(json_utf8.begin(), json_utf8.end(), nullptr, false);
    if (doc.is_discarded() || !doc.is_object()) {
        return Result<SessionHandshake>::Failure("malformed handshake json");
    }

    const auto require_string = [&](const char* key) -> Result<std::string> {
        const auto it = doc.find(key);
        if (it == doc.end() || !it->is_string()) {
            return Result<std::string>::Failure(std::string("missing string field: ") + key);
        }
        auto s = it->get<std::string>();
        if (s.empty()) {
            return Result<std::string>::Failure(std::string("empty string field: ") + key);
        }
        return Result<std::string>::Success(std::move(s));
    };

    auto session_id = require_string("session_id");
    if (!session_id.Ok()) {
        return Result<SessionHandshake>::Failure(session_id.error);
    }
    auto pipe_name = require_string("pipe_name");
    if (!pipe_name.Ok()) {
        return Result<SessionHandshake>::Failure(pipe_name.error);
    }
    auto edition = require_string("edition");
    if (!edition.Ok()) {
        return Result<SessionHandshake>::Failure(edition.error);
    }
    auto expected_exe = require_string("expected_exe_path");
    if (!expected_exe.Ok()) {
        return Result<SessionHandshake>::Failure(expected_exe.error);
    }

    const auto exp_it = doc.find("expires_at_unix_ms");
    if (exp_it == doc.end() || !exp_it->is_number_unsigned()) {
        return Result<SessionHandshake>::Failure("missing unsigned field: expires_at_unix_ms");
    }

    SessionHandshake hs;
    hs.session_id = std::move(*session_id.value);
    hs.pipe_name = std::move(*pipe_name.value);
    hs.edition = std::move(*edition.value);
    hs.expected_exe_path = std::move(*expected_exe.value);
    hs.expires_at_unix_ms = exp_it->get<uint64_t>();

    const auto opt_str = [&](const char* key, std::string& dst) {
        const auto it = doc.find(key);
        if (it != doc.end() && it->is_string()) {
            dst = it->get<std::string>();
        }
    };
    const auto opt_u32 = [&](const char* key, uint32_t& dst) {
        const auto it = doc.find(key);
        if (it != doc.end() && it->is_number_unsigned()) {
            const uint64_t v = it->get<uint64_t>();
            if (v <= 0xFFFFFFFFULL) {
                dst = static_cast<uint32_t>(v);
            }
        }
    };

    opt_str("config_path", hs.config_path);
    opt_u32("min_ipc_version", hs.min_ipc_version);
    opt_u32("max_ipc_version", hs.max_ipc_version);
    opt_str("vfs_manifest_path", hs.vfs_manifest_path);
    opt_str("launch_mode", hs.launch_mode);
    opt_u32("expected_pid", hs.expected_pid);
    opt_str("crash_shm_name", hs.crash_shm_name);
    opt_str("crash_req_event", hs.crash_req_event);
    opt_str("crash_done_event", hs.crash_done_event);
    opt_u32("watcher_pid", hs.watcher_pid);

    return Result<SessionHandshake>::Success(std::move(hs));
}

Result<SessionHandshake> ParseAndValidateSessionHandshake(
    std::string_view json_utf8,
    std::string_view current_exe_path_utf8,
    uint64_t now_unix_ms) {
    auto parsed = ParseSessionHandshakeJson(json_utf8);
    if (!parsed.Ok()) {
        return parsed;
    }
    if (now_unix_ms > parsed.value->expires_at_unix_ms) {
        return Result<SessionHandshake>::Failure("session handshake expired");
    }
    if (!PathsEqualCaseInsensitiveUtf8(parsed.value->expected_exe_path, current_exe_path_utf8)) {
        return Result<SessionHandshake>::Failure("session handshake exe path mismatch");
    }
    return parsed;
}

bool ParseInitHandlesEnv(std::string_view env_val, InheritedInitHandles& out) {
    out = InheritedInitHandles{};
    uint64_t vals[4]{};
    size_t pos = 0;
    for (int i = 0; i < 4; ++i) {
        const size_t comma = env_val.find(',', pos);
        const std::string_view tok =
            (comma == std::string_view::npos) ? env_val.substr(pos) : env_val.substr(pos, comma - pos);
        if (tok.empty()) {
            return false;
        }
        uint64_t v = 0;
        const auto res = std::from_chars(tok.data(), tok.data() + tok.size(), v, 10);
        if (res.ec != std::errc{} || res.ptr != tok.data() + tok.size() || v == 0) {
            return false;
        }
        vals[i] = v;
        if (i < 3) {
            if (comma == std::string_view::npos) {
                return false;
            }
            pos = comma + 1;
        } else if (comma != std::string_view::npos) {
            return false;
        }
    }
    out.phase1_done = reinterpret_cast<HANDLE>(static_cast<uintptr_t>(vals[0]));
    out.shared_mem = reinterpret_cast<HANDLE>(static_cast<uintptr_t>(vals[1]));
    out.crash_req = reinterpret_cast<HANDLE>(static_cast<uintptr_t>(vals[2]));
    out.crash_done = reinterpret_cast<HANDLE>(static_cast<uintptr_t>(vals[3]));
    return true;
}

void ClearInheritFlagOnHandles(const InheritedInitHandles& handles) noexcept {
    const HANDLE list[4] = {
        handles.phase1_done,
        handles.shared_mem,
        handles.crash_req,
        handles.crash_done,
    };
    for (HANDLE h : list) {
        if (h != nullptr && h != INVALID_HANDLE_VALUE) {
            ::SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

bool IsExpectedWatcherProcess(uint32_t watcher_pid, HANDLE* out_sync_handle) noexcept {
    if (out_sync_handle != nullptr) {
        *out_sync_handle = nullptr;
    }
    if (watcher_pid == 0) {
        return false;
    }
    HANDLE h =
        ::OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, FALSE, watcher_pid);
    if (h == nullptr) {
        return false;
    }
    wchar_t buf[1024]{};
    DWORD len = static_cast<DWORD>(std::size(buf));
    const BOOL ok = ::QueryFullProcessImageNameW(h, 0, buf, &len);
    if (!ok || len == 0 ||
        !EndsWithCaseInsensitive(std::wstring_view(buf, len), L"\\molo-bootstrap-x86.exe")) {
        ::CloseHandle(h);
        return false;
    }
    if (out_sync_handle != nullptr) {
        *out_sync_handle = h;
    } else {
        ::CloseHandle(h);
    }
    return true;
}

bool ValidateSessionForCurrentProcess(
    const SessionHandshake& hs,
    const Phase1State* phase1_shm,
    std::string_view env_session_id,
    uint32_t current_pid,
    std::string_view current_exe_utf8,
    uint64_t now_unix_ms) {
    if (now_unix_ms > hs.expires_at_unix_ms) {
        return false;
    }
    if (!PathsEqualCaseInsensitiveUtf8(hs.expected_exe_path, current_exe_utf8)) {
        return false;
    }
    const uint32_t shm_pid =
        (phase1_shm != nullptr && phase1_shm->struct_size == sizeof(Phase1State))
            ? phase1_shm->expected_pid
            : 0;
    const uint32_t effective_expected_pid = (hs.expected_pid != 0) ? hs.expected_pid : shm_pid;
    if (effective_expected_pid != 0) {
        // Explicit expected_pid (from active-session.json or Phase1State) takes priority over stale env
        return effective_expected_pid == current_pid;
    }
    if (!env_session_id.empty()) {
        return hs.session_id == env_session_id;
    }
    return true;
}

}  // namespace molo
