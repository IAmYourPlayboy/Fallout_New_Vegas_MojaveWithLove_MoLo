#include <catch2/catch_test_macros.hpp>
#include <array>
#include <cstdint>
#include <string>
#include <vector>

#include "molo/ipc_framing.hpp"

using namespace molo::ipc;

TEST_CASE("EncodeFrame and ReadFrameFromBuffer round-trip valid JSON", "[ipc][framing]") {
    const std::string payload = R"({"v":1,"type":"Ping","ts_ms":100,"payload":{"nonce":"abc","sent_ts_ms":100}})";
    auto encoded = EncodeFrame(payload);
    REQUIRE(encoded.Ok());
    REQUIRE(encoded.value->size() == 4 + payload.size());

    size_t consumed = 0;
    auto decoded = ReadFrameFromBuffer(*encoded.value, consumed);
    REQUIRE(decoded.Ok());
    CHECK(*decoded.value == payload);
    CHECK(consumed == encoded.value->size());
}

TEST_CASE("IPC framing rejects zero-length and oversized frames", "[ipc][framing]") {
    CHECK_FALSE(EncodeFrame("").Ok());

    std::string huge(kMaxFrameBytes + 1, 'a');
    CHECK_FALSE(EncodeFrame(huge).Ok());

    const std::array<uint8_t, 4> zero_hdr = {0, 0, 0, 0};
    CHECK_FALSE(DecodeFrameHeader(zero_hdr).Ok());

    const uint32_t over = kMaxFrameBytes + 1;
    const std::array<uint8_t, 4> over_hdr = {
        static_cast<uint8_t>(over & 0xFFu),
        static_cast<uint8_t>((over >> 8) & 0xFFu),
        static_cast<uint8_t>((over >> 16) & 0xFFu),
        static_cast<uint8_t>((over >> 24) & 0xFFu),
    };
    CHECK_FALSE(DecodeFrameHeader(over_hdr).Ok());
}

TEST_CASE("ReadFrameFromBuffer rejects truncated frames safely", "[ipc][framing]") {
    // Header claims 100 bytes, but only 5 bytes of payload exist
    std::vector<uint8_t> truncated = {100, 0, 0, 0, '{', '"', 'v', '"', ':'};
    size_t consumed = 99;
    auto res = ReadFrameFromBuffer(truncated, consumed);
    CHECK_FALSE(res.Ok());
    CHECK(consumed == 0u);

    // Fewer than 4 header bytes
    std::vector<uint8_t> short_hdr = {1, 0};
    CHECK_FALSE(ReadFrameFromBuffer(short_hdr, consumed).Ok());
}
