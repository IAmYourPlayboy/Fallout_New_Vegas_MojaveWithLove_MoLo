#include "molo/session_handshake.hpp"

#include <algorithm>
#include <nlohmann/json.hpp>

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

Result<SessionHandshake> ParseAndValidateSessionHandshake(
    std::string_view json_utf8,
    std::string_view current_exe_path_utf8,
    uint64_t now_unix_ms) {
    nlohmann::json doc;
    try {
        doc = nlohmann::json::parse(json_utf8);
    } catch (const std::exception& ex) {
        return Result<SessionHandshake>::Failure(std::string("malformed handshake json: ") +
                                                 ex.what());
    }

    if (!doc.is_object()) {
        return Result<SessionHandshake>::Failure("handshake json root is not an object");
    }

    const auto require_string = [&](const char* key) -> Result<std::string> {
        if (!doc.contains(key) || !doc[key].is_string()) {
            return Result<std::string>::Failure(std::string("missing string field: ") + key);
        }
        auto s = doc[key].get<std::string>();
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

    if (!doc.contains("expires_at_unix_ms") || !doc["expires_at_unix_ms"].is_number_unsigned()) {
        return Result<SessionHandshake>::Failure("missing unsigned field: expires_at_unix_ms");
    }
    const uint64_t expires_at = doc["expires_at_unix_ms"].get<uint64_t>();
    if (now_unix_ms > expires_at) {
        return Result<SessionHandshake>::Failure("session handshake expired");
    }

    if (!PathsEqualCaseInsensitiveUtf8(*expected_exe.value, current_exe_path_utf8)) {
        return Result<SessionHandshake>::Failure("session handshake exe path mismatch");
    }

    SessionHandshake hs;
    hs.session_id = std::move(*session_id.value);
    hs.pipe_name = std::move(*pipe_name.value);
    hs.edition = std::move(*edition.value);
    hs.expected_exe_path = std::move(*expected_exe.value);
    hs.expires_at_unix_ms = expires_at;
    if (doc.contains("config_path") && doc["config_path"].is_string()) {
        hs.config_path = doc["config_path"].get<std::string>();
    }
    return Result<SessionHandshake>::Success(std::move(hs));
}

}  // namespace molo
