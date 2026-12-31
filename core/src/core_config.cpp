#include "molo/core_config.hpp"

#include <algorithm>
#include <cctype>
#include <nlohmann/json.hpp>

namespace molo {

namespace {

std::string ToLowerAscii(std::string_view input) {
    std::string out(input.size(), '\0');
    std::transform(input.begin(), input.end(), out.begin(), [](unsigned char c) {
        return static_cast<char>(std::tolower(c));
    });
    return out;
}

}  // namespace

LogLevel ParseLogLevel(std::string_view level) noexcept {
    const std::string lower = ToLowerAscii(level);
    if (lower == "debug") {
        return LogLevel::Debug;
    }
    if (lower == "warn" || lower == "warning") {
        return LogLevel::Warn;
    }
    if (lower == "error") {
        return LogLevel::Error;
    }
    return LogLevel::Info;
}

bool CoreConfig::IsModuleEnabled(std::string_view id, bool default_enabled) const {
    const auto it = module_enabled.find(std::string(id));
    if (it != module_enabled.end()) {
        return it->second;
    }
    return default_enabled;
}

bool CoreConfig::ShouldLog(std::string_view level) const noexcept {
    return static_cast<int>(ParseLogLevel(level)) >= static_cast<int>(min_log_level);
}

Result<CoreConfig> ParseCoreConfig(std::string_view json_utf8) {
    nlohmann::json doc;
    try {
        doc = nlohmann::json::parse(json_utf8);
    } catch (const std::exception& ex) {
        return Result<CoreConfig>::Failure(std::string("malformed core config json: ") +
                                           ex.what());
    }

    if (!doc.is_object()) {
        return Result<CoreConfig>::Failure("core config root must be a JSON object");
    }

    CoreConfig cfg;
    if (doc.contains("log_level")) {
        if (!doc["log_level"].is_string()) {
            return Result<CoreConfig>::Failure("log_level must be a string");
        }
        cfg.min_log_level = ParseLogLevel(doc["log_level"].get<std::string>());
    }

    if (doc.contains("modules")) {
        if (!doc["modules"].is_object()) {
            return Result<CoreConfig>::Failure("modules must be an object");
        }
        for (const auto& [k, v] : doc["modules"].items()) {
            if (!v.is_boolean()) {
                return Result<CoreConfig>::Failure("module toggle must be boolean: " + k);
            }
            cfg.module_enabled[k] = v.get<bool>();
        }
    }

    return Result<CoreConfig>::Success(std::move(cfg));
}

}  // namespace molo
