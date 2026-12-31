#pragma once

#include <string>
#include <string_view>
#include <unordered_map>

#include "molo/result.hpp"

namespace molo {

enum class LogLevel {
    Debug = 0,
    Info = 1,
    Warn = 2,
    Error = 3,
};

[[nodiscard]] LogLevel ParseLogLevel(std::string_view level) noexcept;

struct CoreConfig {
    LogLevel min_log_level = LogLevel::Info;
    std::unordered_map<std::string, bool> module_enabled;

    [[nodiscard]] bool IsModuleEnabled(std::string_view id, bool default_enabled) const;
    [[nodiscard]] bool ShouldLog(std::string_view level) const noexcept;
};

[[nodiscard]] Result<CoreConfig> ParseCoreConfig(std::string_view json_utf8);

}  // namespace molo
