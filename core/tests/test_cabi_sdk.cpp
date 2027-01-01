#include <catch2/catch_test_macros.hpp>

#include <stdexcept>
#include <string>
#include <vector>

#include "molo/molo_plugin_v1.h"
#include "molo/molo_sdk.hpp"

extern "C" int molo_verify_c11_abi_runtime(void);

namespace {

struct MockHostState {
    std::vector<std::string> logs;
    uint64_t destroyed_hook = 0;
    uint64_t unreg_ipc = 0;
    uint64_t unreg_tick = 0;
};

void __cdecl MockLog(void* ctx, MoLoStrView level, MoLoStrView msg) {
    auto* st = static_cast<MockHostState*>(ctx);
    st->logs.push_back(std::string(molo::sdk::FromStrView(level)) + ":" +
                       std::string(molo::sdk::FromStrView(msg)));
}

int32_t __cdecl MockHookDestroy(void* ctx, uint64_t handle) {
    static_cast<MockHostState*>(ctx)->destroyed_hook = handle;
    return MOLO_ERR_OK;
}

int32_t __cdecl MockIpcUnreg(void* ctx, uint64_t handle) {
    static_cast<MockHostState*>(ctx)->unreg_ipc = handle;
    return MOLO_ERR_OK;
}

int32_t __cdecl MockTickUnreg(void* ctx, uint64_t handle) {
    static_cast<MockHostState*>(ctx)->unreg_tick = handle;
    return MOLO_ERR_OK;
}

const void* __cdecl MockQueryBridge(void*, MoLoStrView, uint32_t, uint32_t*) {
    return nullptr;
}

struct ThrowingQueryPlugin {
    static bool Query(const MoLoHostInfoV1&, MoLoPluginInfoV1&) {
        throw std::runtime_error("boom query");
    }
    int32_t Init(const MoLoHostApiV1&, const MoLoHostInfoV1&) { return MOLO_ERR_OK; }
    void Shutdown() {}
};

struct ThrowingInitPlugin {
    static bool Query(const MoLoHostInfoV1&, MoLoPluginInfoV1& out) {
        out.id = molo::sdk::ToStrView("throw_init");
        out.version = molo::sdk::ToStrView("1.0.0");
        return true;
    }
    int32_t Init(const MoLoHostApiV1&, const MoLoHostInfoV1&) {
        throw std::runtime_error("boom init");
    }
    void Shutdown() {}
};

struct ThrowingShutdownPlugin {
    static bool Query(const MoLoHostInfoV1&, MoLoPluginInfoV1& out) {
        out.id = molo::sdk::ToStrView("throw_shutdown");
        out.version = molo::sdk::ToStrView("1.0.0");
        return true;
    }
    int32_t Init(const MoLoHostApiV1&, const MoLoHostInfoV1&) { return MOLO_ERR_OK; }
    void Shutdown() { throw std::runtime_error("boom shutdown"); }
};

}  // namespace

TEST_CASE("D1: Pure C11 POD ABI checks pass and query_bridge returns NULL in v0.4", "[test_c11_abi]") {
    REQUIRE(molo_verify_c11_abi_runtime() == 1);

    MoLoHostApiV1 api{};
    api.struct_size = sizeof(MoLoHostApiV1);
    api.api_version = MOLO_PLUGIN_API_VERSION_1;
    api.query_bridge = &MockQueryBridge;
    uint32_t ver = 0;
    REQUIRE(api.query_bridge(nullptr, molo::sdk::ToStrView("molo.render"), 1, &ver) == nullptr);
}

TEST_CASE("D1: molo_sdk.hpp catches C++ exceptions across C ABI boundary and tears down RAII guards",
          "[test_cabi_sdk]") {
    MockHostState st;
    MoLoHostApiV1 api{};
    api.struct_size = sizeof(MoLoHostApiV1);
    api.api_version = MOLO_PLUGIN_API_VERSION_1;
    api.host_ctx = &st;
    api.log = &MockLog;
    api.hook_destroy = &MockHookDestroy;
    api.ipc_unregister_handler = &MockIpcUnreg;
    api.unregister_tick = &MockTickUnreg;
    api.query_bridge = &MockQueryBridge;

    MoLoHostInfoV1 host{};
    host.struct_size = sizeof(MoLoHostInfoV1);
    host.api_version = MOLO_PLUGIN_API_VERSION_1;

    MoLoPluginInfoV1 pinfo{};
    pinfo.struct_size = sizeof(MoLoPluginInfoV1);
    pinfo.api_version = MOLO_PLUGIN_API_VERSION_1;

    // 1. Exception in Query -> returns MOLO_FALSE (0) without escaping
    REQUIRE(molo::sdk::PluginBoundary<ThrowingQueryPlugin>::Query(&host, &pinfo) == MOLO_FALSE);

    // 2. Exception in Init -> logs error and returns MOLO_ERR_EXCEPTION
    REQUIRE(molo::sdk::PluginBoundary<ThrowingInitPlugin>::Init(&api, &host) == MOLO_ERR_EXCEPTION);
    REQUIRE(st.logs.size() == 1);
    REQUIRE(st.logs[0].find("boom init") != std::string::npos);

    // 3. Exception in Shutdown -> logs error and returns cleanly
    REQUIRE(molo::sdk::PluginBoundary<ThrowingShutdownPlugin>::Init(&api, &host) == MOLO_ERR_OK);
    molo::sdk::PluginBoundary<ThrowingShutdownPlugin>::Shutdown();
    REQUIRE(st.logs.size() == 2);
    REQUIRE(st.logs[1].find("boom shutdown") != std::string::npos);

    // 4. RAII guards invoke host destroy/unregister automatically
    {
        molo::sdk::MidHookGuard hg(&api, 101);
        molo::sdk::IpcSubGuard ig(&api, 202);
        molo::sdk::TickGuard tg(&api, 303);
        REQUIRE(static_cast<bool>(hg));
        REQUIRE(static_cast<bool>(ig));
        REQUIRE(static_cast<bool>(tg));
    }
    REQUIRE(st.destroyed_hook == 101);
    REQUIRE(st.unreg_ipc == 202);
    REQUIRE(st.unreg_tick == 303);
}
