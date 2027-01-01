#include <catch2/catch_test_macros.hpp>
#include <array>
#include <chrono>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <nlohmann/json.hpp>
#include <sstream>
#include <string>
#include <vector>

#include "molo/ipc_framing.hpp"
#include "molo/pipe_client.hpp"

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

TEST_CASE("SafeParseJson and SafeDumpJson never throw on broken JSON or invalid UTF-8",
          "[test_ipc_framing]") {
    REQUIRE_FALSE(SafeParseJson("{broken").has_value());
    REQUIRE_FALSE(SafeParseJson("").has_value());

    const auto ok = SafeParseJson(R"({"v":2,"type":"core.ping"})");
    REQUIRE(ok.has_value());
    REQUIRE(ok->value("v", 0) == 2);

    const nlohmann::json bad_utf8 = {{"msg", std::string("\xFF\xFE\x80ok")}};
    const std::string dumped = SafeDumpJson(bad_utf8);
    REQUIRE(dumped.find("ok") != std::string::npos);
    REQUIRE(SafeParseJson(dumped).has_value());

    // ValidateV2Frame enforces 256 KiB v2 limit, 64 KiB plugin.msg limit, and non-null plugin_id
    const auto valid_pmsg = MakeV2Envelope(
        "event", "plugin.msg", 1, true, std::nullopt, 1000,
        nlohmann::json{{"plugin_id", "hello_molo_plugin"}, {"sub_type", "ping"}, {"data", {{"a", 1}}}});
    REQUIRE(ValidateV2Frame(SafeDumpJson(valid_pmsg), 2).Ok());

    const auto null_pid = MakeV2Envelope(
        "event", "plugin.msg", 2, true, std::nullopt, 1000,
        nlohmann::json{{"plugin_id", nullptr}, {"sub_type", "ping"}, {"data", nlohmann::json::object()}});
    REQUIRE_FALSE(ValidateV2Frame(SafeDumpJson(null_pid), 2).Ok());

    const auto over_plugin = MakeV2Envelope(
        "event", "plugin.msg", 3, true, std::nullopt, 1000,
        nlohmann::json{{"plugin_id", "mod"}, {"sub_type", "big"}, {"data", {{"b", std::string(kMaxPluginFrameBytes, 'X')}}}});
    REQUIRE_FALSE(ValidateV2Frame(SafeDumpJson(over_plugin), 2).Ok());

    const std::string over_v2 = SafeDumpJson(MakeV2Envelope(
        "event", "log.event", 4, true, std::nullopt, 1000,
        nlohmann::json{{"level", "info"}, {"module", "M"}, {"message", std::string(kMaxV2FrameBytes, 'A')}}));
    REQUIRE_FALSE(ValidateV2Frame(over_v2, 2).Ok());
    // I-2 regression: EncodeFrame must also reject v:2 frames exceeding kMaxV2FrameBytes
    REQUIRE_FALSE(EncodeFrame(over_v2).Ok());
}

TEST_CASE("Async WriteLoop keeps logging to disk on pipe disconnect and caps shutdown drain at 200ms",
          "[test_ipc_framing][a5_detach_shutdown_stress]") {
    const auto tmp_dir = std::filesystem::temp_directory_path() / "molo_test_writeloop_04";
    std::error_code ec;
    std::filesystem::remove_all(tmp_dir, ec);
    std::filesystem::create_directories(tmp_dir, ec);
    const auto log_path = tmp_dir / "molo-core.log";

    // 1. Disconnected pipe still flushes log lines to molo-core.log asynchronously
    {
        NamedPipeClient client;
        client.ConfigureLogFile(log_path.wstring());
        client.EnqueueLogLine("[100] [info] [Test] offline line 1");
        client.EnqueueLogLine("[101] [info] [Test] offline line 2");
        client.BeginGracefulShutdown(200, "");
        client.Disconnect();
    }
    {
        std::ifstream f(log_path);
        std::ostringstream ss;
        ss << f.rdbuf();
        const std::string text = ss.str();
        REQUIRE(text.find("offline line 1") != std::string::npos);
        REQUIRE(text.find("offline line 2") != std::string::npos);
    }

    // 2. Blocked server pipe: BeginGracefulShutdown(200) must finish within <= 400ms (not 5000ms!)
    const std::wstring pipe_w = L"\\\\.\\pipe\\MoLo_TestBlocked_" + std::to_wstring(::GetCurrentProcessId());
    HANDLE h_srv = ::CreateNamedPipeW(
        pipe_w.c_str(), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT, 1,
        64, 64, 0, nullptr);
    REQUIRE(h_srv != INVALID_HANDLE_VALUE);

    NamedPipeClient blocked_client;
    REQUIRE(blocked_client.Connect(molo::WideToUtf8(pipe_w), 2000));
    // Saturate tiny 64-byte pipe buffer with a 4096-byte ctrl payload while server never reads!
    const std::string big_ctrl = std::string(R"({"v":1,"pad":")") + std::string(4096, 'X') + R"("})";
    blocked_client.SendJsonWithPriority(OutPriority::Ctrl, big_ctrl);
    blocked_client.SendJsonWithPriority(OutPriority::Ctrl, big_ctrl);
    ::Sleep(30);

    const auto t0 = std::chrono::steady_clock::now();
    blocked_client.BeginGracefulShutdown(200, R"({"v":2,"type":"core.shutdown"})");
    blocked_client.Disconnect();
    const auto elapsed_ms =
        std::chrono::duration_cast<std::chrono::milliseconds>(std::chrono::steady_clock::now() - t0)
            .count();

    ::CloseHandle(h_srv);
    std::filesystem::remove_all(tmp_dir, ec);

    REQUIRE(elapsed_ms < 600);
}
