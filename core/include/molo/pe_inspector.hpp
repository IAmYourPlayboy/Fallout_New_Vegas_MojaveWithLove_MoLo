#pragma once

#include <cstddef>
#include <cstdint>
#include <span>

#include "molo/result.hpp"

namespace molo::memory {

struct PeSummary {
    uint32_t timestamp = 0;
    uint32_t size_of_image = 0;
    bool is_laa_4gb = false;
    size_t text_offset = 0;
    size_t text_size = 0;
};

[[nodiscard]] Result<PeSummary> InspectPeBuffer(std::span<const uint8_t> bytes);

}  // namespace molo::memory
