#pragma once

#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string_view>
#include <vector>

#include "molo/result.hpp"

namespace molo::memory {

struct BytePattern {
    std::vector<uint8_t> bytes;
    std::vector<uint8_t> mask;  // 1 = match exact byte, 0 = wildcard
};

[[nodiscard]] Result<BytePattern> ParsePattern(std::string_view ida_pattern);

[[nodiscard]] std::optional<size_t> FindPattern(
    std::span<const uint8_t> haystack,
    const BytePattern& pattern);

}  // namespace molo::memory
