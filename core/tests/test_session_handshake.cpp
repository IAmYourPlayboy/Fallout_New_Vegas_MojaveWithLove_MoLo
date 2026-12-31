#include <catch2/catch_test_macros.hpp>
#include <string>

#include "molo/session_handshake.hpp"

using namespace molo;

TEST_CASE("ParseAndValidateSessionHandshake accepts valid Cyrillic path case-insensitively",
          "[core][handshake]") {
    const std::string json = R"({
        "session_id": "11111111-2222-3333-4444-555555555555",
        "pipe_name": "\\\\.\\pipe\\MoLo_IPC_11111111",
        "edition": "SteamPCR",
        "expected_exe_path": "D:\\Игры\\Fallout New Vegas enplczru\\FalloutNV.exe",
        "expires_at_unix_ms": 2000000000000
    })";

    const std::string current_exe = "d:/игры/fallout new vegas enplczru/falloutnv.exe";
    auto res = ParseAndValidateSessionHandshake(json, current_exe, 1900000000000ULL);
    REQUIRE(res.Ok());
    CHECK(res.value->session_id == "11111111-2222-3333-4444-555555555555");
    CHECK(res.value->pipe_name == R"(\\.\pipe\MoLo_IPC_11111111)");
    CHECK(res.value->edition == "SteamPCR");
}

TEST_CASE("ParseAndValidateSessionHandshake rejects expired handshake", "[core][handshake]") {
    const std::string json = R"({
        "session_id": "abc",
        "pipe_name": "\\\\.\\pipe\\MoLo_IPC_abc",
        "edition": "SteamPCR",
        "expected_exe_path": "D:\\Games\\FNV\\FalloutNV.exe",
        "expires_at_unix_ms": 1000
    })";

    auto res = ParseAndValidateSessionHandshake(json, "D:\\Games\\FNV\\FalloutNV.exe", 1001ULL);
    CHECK_FALSE(res.Ok());
}

TEST_CASE("ParseAndValidateSessionHandshake rejects mismatched exe path", "[core][handshake]") {
    const std::string json = R"({
        "session_id": "abc",
        "pipe_name": "\\\\.\\pipe\\MoLo_IPC_abc",
        "edition": "SteamWW",
        "expected_exe_path": "D:\\Games\\FNV_A\\FalloutNV.exe",
        "expires_at_unix_ms": 9999999999999
    })";

    auto res = ParseAndValidateSessionHandshake(json, "D:\\Games\\FNV_B\\FalloutNV.exe", 1000ULL);
    CHECK_FALSE(res.Ok());
}

TEST_CASE("ParseAndValidateSessionHandshake rejects malformed JSON", "[core][handshake]") {
    CHECK_FALSE(
        ParseAndValidateSessionHandshake("{not valid json", "D:\\FalloutNV.exe", 1000ULL).Ok());
    CHECK_FALSE(ParseAndValidateSessionHandshake("{}", "D:\\FalloutNV.exe", 1000ULL).Ok());
}
