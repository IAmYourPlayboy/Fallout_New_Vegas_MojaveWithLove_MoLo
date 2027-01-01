#include <catch2/catch_test_macros.hpp>
#include <memory>
#include <string>
#include <vector>

#include "molo/core_config.hpp"
#include "molo/module.hpp"

using namespace molo;

namespace {

class RecordingLogger final : public ILogger {
public:
    void Log(std::string_view /*level*/, std::string_view /*module*/, std::string_view /*msg*/)
        override {}
};

class DummyIpc final : public IIpcClient {
public:
    IpcRouter router;
    bool SendJson(std::string_view /*json*/) override { return false; }
    bool IsConnected() const noexcept override { return false; }
    IpcRouter& Router() override { return router; }
};

class DummyScanner final : public IPatternScanner {
public:
    std::optional<size_t> FindInText(std::string_view /*pat*/) const override {
        return std::nullopt;
    }
};

class StubContext final : public CoreContext {
public:
    RecordingLogger logger;
    DummyIpc ipc;
    DummyScanner scanner;
    HostInfo host;

    ILogger& Logger() override { return logger; }
    IIpcClient& Ipc() override { return ipc; }
    IPatternScanner& Memory() override { return scanner; }
    const HostInfo& Host() const override { return host; }
    std::vector<ModuleRecord> ModuleStatuses() const override { return {}; }
};

class FlagModule final : public IMoLoModule {
public:
    FlagModule(std::string id, bool& attached_flag)
        : id_(std::move(id)), attached_flag_(attached_flag) {}

    ModuleInfo GetInfo() const override { return {id_, "0.1.0", true}; }
    bool OnAttach(CoreContext& /*ctx*/) override {
        attached_flag_ = true;
        return true;
    }
    void OnDetach() override {}

private:
    std::string id_;
    bool& attached_flag_;
};

}  // namespace

TEST_CASE("ParseCoreConfig parses log_level and per-module enabled flags", "[core][config]") {
    const std::string json = R"({
        "log_level": "warn",
        "modules": {
            "CoreHeartbeat": false,
            "CustomMod": true
        }
    })";
    auto res = ParseCoreConfig(json);
    REQUIRE(res.Ok());
    CHECK(res.value->min_log_level == LogLevel::Warn);
    CHECK_FALSE(res.value->ShouldLog("debug"));
    CHECK_FALSE(res.value->ShouldLog("info"));
    CHECK(res.value->ShouldLog("warn"));
    CHECK(res.value->ShouldLog("error"));
    CHECK_FALSE(res.value->IsModuleEnabled("CoreHeartbeat", true));
    CHECK(res.value->IsModuleEnabled("CustomMod", false));
    CHECK(res.value->IsModuleEnabled("Unknown", true));
}

TEST_CASE("ParseCoreConfig rejects malformed JSON safely", "[core][config]") {
    CHECK_FALSE(ParseCoreConfig("{bad json").Ok());
    CHECK_FALSE(ParseCoreConfig("[]").Ok());
    CoreConfig defaults;
    CHECK(defaults.min_log_level == LogLevel::Info);
}

TEST_CASE("ModuleHost::AttachAll respects disabled modules in CoreConfig", "[core][config]") {
    StubContext ctx;
    ModuleHost host(ctx);
    bool hb_attached = false;
    bool other_attached = false;

    host.Register(std::make_unique<FlagModule>("CoreHeartbeat", hb_attached));
    host.Register(std::make_unique<FlagModule>("OtherMod", other_attached));

    CoreConfig cfg;
    cfg.module_enabled["CoreHeartbeat"] = false;
    host.AttachAll(cfg);

    CHECK_FALSE(hb_attached);
    CHECK(other_attached);

    const auto statuses = host.Statuses();
    REQUIRE(statuses.size() == 2);
    CHECK(statuses[0].id == "CoreHeartbeat");
    CHECK(statuses[0].status == "disabled");
    CHECK(statuses[1].id == "OtherMod");
    CHECK(statuses[1].status == "active");
}
