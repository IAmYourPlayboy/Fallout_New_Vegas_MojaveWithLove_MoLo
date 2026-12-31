#pragma once

#include <cstddef>
#include <cstdint>
#include <span>
#include <string>
#include <string_view>
#include <vector>

#include "molo/result.hpp"

namespace molo::ipc {

inline constexpr uint32_t kMaxFrameBytes = 1024u * 1024u;  // 1 MiB

[[nodiscard]] Result<std::vector<uint8_t>> EncodeFrame(std::string_view json_utf8);

[[nodiscard]] Result<uint32_t> DecodeFrameHeader(std::span<const uint8_t, 4> header);

[[nodiscard]] Result<std::string> ReadFrameFromBuffer(
    std::span<const uint8_t> buf,
    size_t& consumed);

}  // namespace molo::ipc
