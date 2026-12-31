#include <catch2/catch_test_macros.hpp>
#include <cstdint>
#include <vector>

#include "molo/pattern_scanner.hpp"

using namespace molo::memory;

TEST_CASE("ParsePattern parses exact hex and wildcards", "[memory][pattern]") {
    auto parsed = ParsePattern("55 8B EC ?? 83 ? 10");
    REQUIRE(parsed.Ok());
    REQUIRE(parsed.value->bytes.size() == 7);
    CHECK(parsed.value->bytes[0] == 0x55);
    CHECK(parsed.value->mask[0] == 1);
    CHECK(parsed.value->mask[3] == 0);
    CHECK(parsed.value->mask[5] == 0);
    CHECK(parsed.value->bytes[6] == 0x10);
}

TEST_CASE("ParsePattern rejects empty or invalid tokens", "[memory][pattern]") {
    CHECK_FALSE(ParsePattern("").Ok());
    CHECK_FALSE(ParsePattern("   ").Ok());
    CHECK_FALSE(ParsePattern("55 ZZ EC").Ok());
    CHECK_FALSE(ParsePattern("55 8B1 EC").Ok());
}

TEST_CASE("FindPattern locates exact and wildcard sequences", "[memory][pattern]") {
    const std::vector<uint8_t> haystack = {
        0x90, 0x90, 0x55, 0x8B, 0xEC, 0xAA, 0x83, 0xFF, 0x10, 0xC3};

    auto exact = ParsePattern("55 8B EC");
    REQUIRE(exact.Ok());
    CHECK(FindPattern(haystack, *exact.value) == 2u);

    auto wild = ParsePattern("55 8B EC ?? 83 ? 10");
    REQUIRE(wild.Ok());
    CHECK(FindPattern(haystack, *wild.value) == 2u);

    auto missing = ParsePattern("55 8B EC 00 00");
    REQUIRE(missing.Ok());
    CHECK_FALSE(FindPattern(haystack, *missing.value).has_value());
}

TEST_CASE("FindPattern returns nullopt when pattern longer than haystack", "[memory][pattern]") {
    const std::vector<uint8_t> haystack = {0x55, 0x8B};
    auto pat = ParsePattern("55 8B EC");
    REQUIRE(pat.Ok());
    CHECK_FALSE(FindPattern(haystack, *pat.value).has_value());
}
