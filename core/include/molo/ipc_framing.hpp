#pragma once

#include <cstddef>
#include <cstdint>
#include <nlohmann/json.hpp>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "molo/result.hpp"

namespace molo::ipc {

inline constexpr uint32_t kMaxFrameBytes = 1024u * 1024u;  // 1 MiB (v1 compat)
inline constexpr uint32_t kMaxV2FrameBytes = 262144u;      // 256 KiB (v2 canonical)
inline constexpr uint32_t kMaxPluginFrameBytes = 65536u;   // 64 KiB (plugin.msg cap)

enum class OutPriority : uint8_t {
    Ctrl = 0,
    Plugin = 1,
    Log = 2,
};

[[nodiscard]] std::string SafeDumpJson(const nlohmann::json& j) noexcept;
[[nodiscard]] std::optional<nlohmann::json> SafeParseJson(std::string_view raw) noexcept;

[[nodiscard]] Result<std::vector<uint8_t>> EncodeFrame(std::string_view json_utf8);

[[nodiscard]] Result<uint32_t> DecodeFrameHeader(std::span<const uint8_t, 4> header);

[[nodiscard]] Result<std::string> ReadFrameFromBuffer(
    std::span<const uint8_t> buf,
    size_t& consumed);

}  // namespace molo::ipc
