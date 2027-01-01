#include <string>

#include "molo/molo_plugin_v1.h"
#include "molo/molo_sdk.hpp"

class DummyTestPlugin {
public:
    static bool Query(const MoLoHostInfoV1&, MoLoPluginInfoV1& out) {
        out.id = molo::sdk::ToStrView("dummy_test_plugin");
        out.version = molo::sdk::ToStrView("1.2.3");
        return true;
    }

    int32_t Init(const MoLoHostApiV1& api, const MoLoHostInfoV1&) {
        // Verify ungranted capabilities are strictly NULL and query_bridge returns NULL in v0.4
        const bool hooks_mid_null = (api.hook_create_mid == nullptr);
        const bool hooks_inline_null = (api.hook_create_inline_unsafe == nullptr);
        uint32_t ver = 99;
        const bool bridge_null = (api.query_bridge == nullptr) ||
                                 (api.query_bridge(api.host_ctx, molo::sdk::ToStrView("molo.render"), 1, &ver) == nullptr && ver == 0);
        if (api.log != nullptr) {
            std::string msg = "dummy_init mid_null=" + std::string(hooks_mid_null ? "1" : "0") +
                              " inline_null=" + std::string(hooks_inline_null ? "1" : "0") +
                              " bridge_null=" + std::string(bridge_null ? "1" : "0");
            api.log(api.host_ctx, molo::sdk::ToStrView("info"), molo::sdk::ToStrView(msg));
        }
        if (api.ipc_send_msg != nullptr) {
            (void)api.ipc_send_msg(
                api.host_ctx, molo::sdk::ToStrView("ready"),
                molo::sdk::ToStrView("{\"ok\":true}"));
        }
        return MOLO_ERR_OK;
    }

    void Shutdown() {}
};

MOLO_DEFINE_PLUGIN(DummyTestPlugin)
