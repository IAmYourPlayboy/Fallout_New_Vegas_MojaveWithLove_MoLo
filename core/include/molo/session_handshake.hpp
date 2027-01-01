#pragma once

#include <cstdint>
#include <string>
#include <string_view>

#include "molo/result.hpp"

namespace molo {

struct SessionHandshake {
    std::string session_id;
    std::string pipe_name;
    std::string edition;
    std::string expected_exe_path;
    uint64_t expires_at_unix_ms = 0;
    std::string config_path;
    uint32_t min_ipc_version = 1;
    uint32_t max_ipc_version = 2;
    std::string vfs_manifest_path;
    std::string launch_mode = "direct";
    uint32_t expected_pid = 0;
    std::string crash_shm_name;
    std::string crash_req_event;
    std::string crash_done_event;
    uint32_t watcher_pid = 0;
};

[[nodiscard]] Result<SessionHandshake> ParseSessionHandshakeJson(std::string_view json_utf8);

[[nodiscard]] Result<SessionHandshake> ParseAndValidateSessionHandshake(
    std::string_view json_utf8,
    std::string_view current_exe_path_utf8,
    uint64_t now_unix_ms);

[[nodiscard]] bool PathsEqualCaseInsensitiveUtf8(std::string_view a, std::string_view b);

}  // namespace molo
