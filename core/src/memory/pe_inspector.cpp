#include "molo/pe_inspector.hpp"

#include <cstring>

namespace molo::memory {

namespace {

constexpr uint16_t kImageFileLargeAddressAware = 0x0020u;
constexpr uint16_t kPe32Magic = 0x010Bu;
constexpr uint16_t kPe32PlusMagic = 0x020Bu;
constexpr size_t kCoffHeaderSize = 20u;
constexpr size_t kSectionHeaderSize = 40u;

uint16_t ReadU16LE(std::span<const uint8_t> b, size_t off) noexcept {
    return static_cast<uint16_t>(static_cast<uint16_t>(b[off]) |
                                 (static_cast<uint16_t>(b[off + 1]) << 8u));
}

uint32_t ReadU32LE(std::span<const uint8_t> b, size_t off) noexcept {
    return static_cast<uint32_t>(b[off]) | (static_cast<uint32_t>(b[off + 1]) << 8u) |
           (static_cast<uint32_t>(b[off + 2]) << 16u) |
           (static_cast<uint32_t>(b[off + 3]) << 24u);
}

bool RangeFits(size_t total, uint64_t offset, uint64_t len) noexcept {
    return offset <= total && len <= (static_cast<uint64_t>(total) - offset);
}

}  // namespace

Result<PeSummary> InspectPeBuffer(std::span<const uint8_t> bytes) {
    if (bytes.size() < 0x40u) {
        return Result<PeSummary>::Failure("buffer too small for DOS header");
    }
    if (bytes[0] != 'M' || bytes[1] != 'Z') {
        return Result<PeSummary>::Failure("missing MZ signature");
    }

    const uint64_t pe_off = ReadU32LE(bytes, 0x3Cu);
    if (!RangeFits(bytes.size(), pe_off, 4u + kCoffHeaderSize)) {
        return Result<PeSummary>::Failure("PE header offset out of bounds");
    }

    const size_t pe = static_cast<size_t>(pe_off);
    if (bytes[pe] != 'P' || bytes[pe + 1] != 'E' || bytes[pe + 2] != 0 || bytes[pe + 3] != 0) {
        return Result<PeSummary>::Failure("missing PE signature");
    }

    const size_t coff = pe + 4u;
    const uint16_t num_sections = ReadU16LE(bytes, coff + 2u);
    const uint32_t timestamp = ReadU32LE(bytes, coff + 4u);
    const uint16_t opt_size = ReadU16LE(bytes, coff + 16u);
    const uint16_t characteristics = ReadU16LE(bytes, coff + 18u);

    const uint64_t opt_off = static_cast<uint64_t>(coff) + kCoffHeaderSize;
    if (opt_size < 60u || !RangeFits(bytes.size(), opt_off, opt_size)) {
        return Result<PeSummary>::Failure("optional header truncated");
    }

    const size_t opt = static_cast<size_t>(opt_off);
    const uint16_t magic = ReadU16LE(bytes, opt);
    if (magic != kPe32Magic && magic != kPe32PlusMagic) {
        return Result<PeSummary>::Failure("unsupported PE optional header magic");
    }

    PeSummary summary;
    summary.timestamp = timestamp;
    summary.size_of_image = ReadU32LE(bytes, opt + 56u);
    summary.is_laa_4gb = (characteristics & kImageFileLargeAddressAware) != 0u;

    const uint64_t sec_table_off = opt_off + opt_size;
    const uint64_t sec_table_bytes = static_cast<uint64_t>(num_sections) * kSectionHeaderSize;
    if (!RangeFits(bytes.size(), sec_table_off, sec_table_bytes)) {
        return Result<PeSummary>::Failure("section header table out of bounds");
    }

    for (uint16_t i = 0; i < num_sections; ++i) {
        const size_t sec = static_cast<size_t>(sec_table_off) + i * kSectionHeaderSize;
        if (std::memcmp(bytes.data() + sec, ".text", 5) == 0 &&
            (bytes[sec + 5] == '\0' || bytes[sec + 5] == ' ')) {
            const uint32_t virtual_size = ReadU32LE(bytes, sec + 8u);
            const uint32_t virtual_addr = ReadU32LE(bytes, sec + 12u);
            const uint32_t raw_size = ReadU32LE(bytes, sec + 16u);
            summary.text_offset = virtual_addr;
            summary.text_size = virtual_size != 0u ? virtual_size : raw_size;
            break;
        }
    }

    return Result<PeSummary>::Success(summary);
}

}  // namespace molo::memory
