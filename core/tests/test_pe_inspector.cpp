#include <catch2/catch_test_macros.hpp>
#include <cstdint>
#include <cstring>
#include <vector>

#include "molo/pe_inspector.hpp"

using namespace molo::memory;

namespace {

void WriteU16(std::vector<uint8_t>& buf, size_t off, uint16_t v) {
    buf[off] = static_cast<uint8_t>(v & 0xFFu);
    buf[off + 1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
}

void WriteU32(std::vector<uint8_t>& buf, size_t off, uint32_t v) {
    buf[off] = static_cast<uint8_t>(v & 0xFFu);
    buf[off + 1] = static_cast<uint8_t>((v >> 8) & 0xFFu);
    buf[off + 2] = static_cast<uint8_t>((v >> 16) & 0xFFu);
    buf[off + 3] = static_cast<uint8_t>((v >> 24) & 0xFFu);
}

std::vector<uint8_t> BuildSyntheticPe32(bool laa_enabled) {
    // Minimal PE32 image with 1 section (.text)
    std::vector<uint8_t> buf(0x400, 0);
    buf[0] = 'M';
    buf[1] = 'Z';
    const uint32_t pe_off = 0x80;
    WriteU32(buf, 0x3C, pe_off);

    // PE\0\0 signature
    buf[pe_off] = 'P';
    buf[pe_off + 1] = 'E';

    // IMAGE_FILE_HEADER starts at pe_off + 4 (20 bytes)
    const size_t file_hdr = pe_off + 4;
    WriteU16(buf, file_hdr + 0, 0x014Cu);             // Machine = IMAGE_FILE_MACHINE_I386
    WriteU16(buf, file_hdr + 2, 1);                  // NumberOfSections = 1
    WriteU32(buf, file_hdr + 4, 0x4E1B2C3Du);        // TimeDateStamp
    const uint16_t opt_size = 0xE0;                  // Standard PE32 OptionalHeader size
    WriteU16(buf, file_hdr + 16, opt_size);          // SizeOfOptionalHeader
    uint16_t chars = 0x0102u;                        // EXECUTABLE_IMAGE | 32BIT_MACHINE
    if (laa_enabled) {
        chars |= 0x0020u;                            // IMAGE_FILE_LARGE_ADDRESS_AWARE
    }
    WriteU16(buf, file_hdr + 18, chars);

    // IMAGE_OPTIONAL_HEADER32 starts at file_hdr + 20
    const size_t opt_hdr = file_hdr + 20;
    WriteU16(buf, opt_hdr + 0, 0x010Bu);             // Magic = PE32
    WriteU32(buf, opt_hdr + 56, 0x00020000u);        // SizeOfImage

    // Section table starts at opt_hdr + opt_size (40 bytes per section)
    const size_t sec_hdr = opt_hdr + opt_size;
    std::memcpy(buf.data() + sec_hdr, ".text", 5);
    WriteU32(buf, sec_hdr + 8, 0x00004000u);         // VirtualSize
    WriteU32(buf, sec_hdr + 12, 0x00001000u);        // VirtualAddress
    WriteU32(buf, sec_hdr + 16, 0x00004000u);        // SizeOfRawData
    WriteU32(buf, sec_hdr + 20, 0x00000400u);        // PointerToRawData

    return buf;
}

}  // namespace

TEST_CASE("InspectPeBuffer extracts LAA flag, timestamp, image size, and .text", "[memory][pe]") {
    const auto pe_no_laa = BuildSyntheticPe32(false);
    auto r1 = InspectPeBuffer(pe_no_laa);
    REQUIRE(r1.Ok());
    CHECK(r1.value->timestamp == 0x4E1B2C3Du);
    CHECK(r1.value->size_of_image == 0x00020000u);
    CHECK_FALSE(r1.value->is_laa_4gb);
    CHECK(r1.value->text_offset == 0x00001000u);
    CHECK(r1.value->text_size == 0x00004000u);

    const auto pe_laa = BuildSyntheticPe32(true);
    auto r2 = InspectPeBuffer(pe_laa);
    REQUIRE(r2.Ok());
    CHECK(r2.value->is_laa_4gb);
}

TEST_CASE("InspectPeBuffer rejects truncated and non-PE buffers safely", "[memory][pe]") {
    const std::vector<uint8_t> empty;
    CHECK_FALSE(InspectPeBuffer(empty).Ok());

    const std::vector<uint8_t> tiny = {'M', 'Z', 0x00};
    CHECK_FALSE(InspectPeBuffer(tiny).Ok());

    auto bad_sig = BuildSyntheticPe32(false);
    bad_sig[0] = 'X';
    CHECK_FALSE(InspectPeBuffer(bad_sig).Ok());

    auto bad_pe = BuildSyntheticPe32(false);
    bad_pe[0x80] = 'X';
    CHECK_FALSE(InspectPeBuffer(bad_pe).Ok());

    auto bad_lfanew = BuildSyntheticPe32(false);
    WriteU32(bad_lfanew, 0x3C, 0x7FFFFFFFu);
    CHECK_FALSE(InspectPeBuffer(bad_lfanew).Ok());
}
