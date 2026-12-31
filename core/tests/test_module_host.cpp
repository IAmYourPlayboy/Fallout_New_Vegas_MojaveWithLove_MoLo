#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <catch2/catch_test_macros.hpp>
#include <memory>
#include <string>
#include <vector>

#include "molo/heartbeat_module.hpp"
#include "molo/module.hpp"

using namespace molo;

namespace {

class NullLogger final : public ILogger {
public:
    std::vector<std::string> lines;
    void Log(std::string_view level, std::string_view module, std::string_view message) override {
        lines.push_back(std::string(level) + ":" + std::string(module) + ":" +
                        std::string(message));
    }
};

class NullIpc final : public IIpcClient {
public:
    bool has_handler = false;
    bool SendJson(std::string_view /*json_utf8*/) override { return false; }
    bool IsConnected() const noexcept override { return false; }
    void SetMessageHandler(MessageHandler handler) override {
        has_handler = static_cast<bool>(handler);
    }
};

class NullScanner final : public IPatternScanner {
public:
    std::optional<size_t> FindInText(std::string_view /*ida_pattern*/) const override {
        return std::nullopt;
    }
};

class MockContext final : public CoreContext {
public:
    NullLogger logger;
    NullIpc ipc;
    NullScanner scanner;
    HostInfo host;

    ILogger& Logger() override { return logger; }
    IIpcClient& Ipc() override { return ipc; }
    IPatternScanner& Memory() override { return scanner; }
    const HostInfo& Host() const override { return host; }
    std::vector<ModuleRecord> ModuleStatuses() const override { return {}; }
};

class TrackingModule final : public IMoLoModule {
public:
    TrackingModule(std::string id, std::vector<std::string>& log, bool should_succeed = true)
        : id_(std::move(id)), log_(log), should_succeed_(should_succeed) {}

    ModuleInfo GetInfo() const override { return {id_, "0.1.0", true}; }

    bool OnAttach(CoreContext& ctx) override {
        log_.push_back("attach:" + id_);
        saw_null_bridges = (ctx.RenderBridge() == nullptr &&
                            ctx.AudioDialogueBridge() == nullptr &&
                            ctx.AnimFaceBridge() == nullptr &&
                            ctx.VehicleBridge() == nullptr &&
                            ctx.SaveGraphBridge() == nullptr);
        return should_succeed_;
    }

    void OnDetach() override { log_.push_back("detach:" + id_); }

    bool saw_null_bridges = false;

private:
    std::string id_;
    std::vector<std::string>& log_;
    bool should_succeed_;
};

class FaultingModule final : public IMoLoModule {
public:
    ModuleInfo GetInfo() const override { return {"Faulty", "0.1.0", true}; }

    bool OnAttach(CoreContext& /*ctx*/) override {
        ::RaiseException(EXCEPTION_ACCESS_VIOLATION, 0, 0, nullptr);
        return true;
    }

    void OnDetach() override {}
};

}  // namespace

TEST_CASE("ModuleHost attaches in order, exposes null M2-M5 stub bridges, detaches in reverse",
          "[core][module]") {
    MockContext ctx;
    ModuleHost host(ctx);
    std::vector<std::string> events;

    auto m1 = std::make_unique<TrackingModule>("Alpha", events);
    auto* m1_ptr = m1.get();
    auto m2 = std::make_unique<TrackingModule>("Beta", events);

    host.Register(std::move(m1));
    host.Register(std::move(m2));
    host.AttachAll();

    CHECK(m1_ptr->saw_null_bridges);
    REQUIRE(events == std::vector<std::string>{"attach:Alpha", "attach:Beta"});

    const auto statuses = host.Statuses();
    REQUIRE(statuses.size() == 2);
    CHECK(statuses[0].id == "Alpha");
    CHECK(statuses[0].status == "active");
    CHECK(statuses[1].id == "Beta");
    CHECK(statuses[1].status == "active");

    host.DetachAll();
    CHECK(events == std::vector<std::string>{
                        "attach:Alpha", "attach:Beta", "detach:Beta", "detach:Alpha"});
}

TEST_CASE("ModuleHost isolates Win32 SEH faults and marks faulting module failed",
          "[core][module][seh]") {
    MockContext ctx;
    ModuleHost host(ctx);
    std::vector<std::string> events;

    host.Register(std::make_unique<FaultingModule>());
    host.Register(std::make_unique<TrackingModule>("Survivor", events));
    host.AttachAll();

    const auto statuses = host.Statuses();
    REQUIRE(statuses.size() == 2);
    CHECK(statuses[0].id == "Faulty");
    CHECK(statuses[0].status == "failed");
    CHECK(statuses[1].id == "Survivor");
    CHECK(statuses[1].status == "active");
    CHECK(events == std::vector<std::string>{"attach:Survivor"});

    host.DetachAll();
    CHECK(events == std::vector<std::string>{"attach:Survivor", "detach:Survivor"});
}

TEST_CASE("CoreHeartbeatModule clears IPC message handler on OnDetach", "[core][heartbeat]") {
    MockContext ctx;
    CoreHeartbeatModule mod;
    REQUIRE(mod.OnAttach(ctx));
    CHECK(ctx.ipc.has_handler);
    mod.OnDetach();
    CHECK_FALSE(ctx.ipc.has_handler);
}
