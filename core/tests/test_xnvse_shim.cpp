#include <catch2/catch_test_macros.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <algorithm>
#include <cctype>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <vector>

#include "molo/xnvse_bridge.hpp"

namespace {

using NvseQueryFn = bool(__cdecl*)(const molo::xnvse::NvseInterface*, molo::xnvse::NvsePluginInfo*);
using NvseLoadFn = bool(__cdecl*)(const molo::xnvse::NvseInterface*);

struct MockNvseHost {
    uint32_t plugin_handle_val = 42;
    bool get_handle_called = false;
    bool register_listener_called = false;
    uint32_t registered_handle = 0;
    std::string registered_sender;
    molo::xnvse::NvseEventCallback callback = nullptr;
    bool return_null_messaging = false;
};

MockNvseHost* g_mock_nvse = nullptr;

bool __cdecl MockRegisterListener(
    uint32_t listener,
    const char* sender,
    molo::xnvse::NvseEventCallback handler) {
    if (g_mock_nvse == nullptr) {
        return false;
    }
    g_mock_nvse->register_listener_called = true;
    g_mock_nvse->registered_handle = listener;
    g_mock_nvse->registered_sender = sender != nullptr ? sender : "";
    g_mock_nvse->callback = handler;
    return true;
}

bool __cdecl MockDispatch(uint32_t, uint32_t, void*, uint32_t, const char*) {
    return true;
}

molo::xnvse::NvseMessagingInterface g_mock_messaging{
    4U,
    &MockRegisterListener,
    &MockDispatch,
};

void* __cdecl MockQueryInterface(uint32_t id) {
    if (g_mock_nvse == nullptr || g_mock_nvse->return_null_messaging) {
        return nullptr;
    }
    if (id == molo::xnvse::kNvseInterface_Messaging) {
        return &g_mock_messaging;
    }
    return nullptr;
}

uint32_t __cdecl MockGetPluginHandle() {
    if (g_mock_nvse != nullptr) {
        g_mock_nvse->get_handle_called = true;
        return g_mock_nvse->plugin_handle_val;
    }
    return 0;
}

uint32_t __cdecl MockGetReleaseIndex() {
    return 6U;
}

std::filesystem::path ExeDir() {
    wchar_t buf[MAX_PATH]{};
    ::GetModuleFileNameW(nullptr, buf, MAX_PATH);
    return std::filesystem::path(buf).parent_path();
}

}  // namespace

TEST_CASE("F3: Virtual /MT molo_xnvse_shim.dll enforces isEditor, sync RegisterListener, main_loop_tick order, SaveGame/ExitGame, and 0 VCRUNTIME140.dll",
          "[test_xnvse_shim]") {
    namespace fs = std::filesystem;
    const fs::path shim_path = ExeDir() / L"molo_xnvse_shim.dll";
    REQUIRE(fs::exists(shim_path));

    // 1. PE import table audit: /MT static CRT MUST have ZERO VCRUNTIME140.dll / MSVCP140.dll imports!
    {
        std::ifstream f(shim_path, std::ios::binary);
        REQUIRE(static_cast<bool>(f));
        std::string raw((std::istreambuf_iterator<char>(f)), std::istreambuf_iterator<char>());
        std::string lower = raw;
        std::transform(lower.begin(), lower.end(), lower.begin(), [](unsigned char c) {
            return static_cast<char>(std::tolower(c));
        });
        REQUIRE(lower.find("vcruntime140.dll") == std::string::npos);
        REQUIRE(lower.find("msvcp140.dll") == std::string::npos);
    }

    HMODULE shim = ::LoadLibraryW(shim_path.c_str());
    REQUIRE(shim != nullptr);
    auto fn_query = reinterpret_cast<NvseQueryFn>(::GetProcAddress(shim, "NVSEPlugin_Query"));
    auto fn_load = reinterpret_cast<NvseLoadFn>(::GetProcAddress(shim, "NVSEPlugin_Load"));
    REQUIRE(fn_query != nullptr);
    REQUIRE(fn_load != nullptr);

    auto& bridge = molo::xnvse::XnvseBridgeState::Global();
    bridge.ResetForTest();

    std::vector<std::string> cap_reasons;
    std::vector<std::pair<std::string, std::string>> save_events;
    bool exit_game_called = false;
    bool drain_called = false;

    molo::xnvse::XnvseRuntimeCallbacks cbs;
    cbs.on_capabilities_changed = [&](std::string_view reason, bool, bool) {
        cap_reasons.emplace_back(reason);
    };
    cbs.on_save_event = [&](std::string_view kind, std::string_view path) {
        save_events.emplace_back(std::string(kind), std::string(path));
    };
    cbs.on_exit_game = [&]() { exit_game_called = true; };
    cbs.on_drain_game_tick_ipc = [&]() { drain_called = true; };
    bridge.BindCallbacks(std::move(cbs));

    // 2. isEditor == 1 -> NVSEPlugin_Query MUST return false
    molo::xnvse::NvseInterface editor_nvse{0x06030000U, 0x0104020DU, 0x0104020DU, 1U,
                                           &MockQueryInterface, &MockGetPluginHandle,
                                           &MockGetReleaseIndex};
    molo::xnvse::NvsePluginInfo pinfo{};
    REQUIRE_FALSE(fn_query(&editor_nvse, &pinfo));

    // 3. QueryInterface == nullptr -> NVSEPlugin_Load MUST return false
    MockNvseHost mock_host;
    mock_host.return_null_messaging = true;
    g_mock_nvse = &mock_host;
    molo::xnvse::NvseInterface game_nvse{0x06030000U, 0x0104020DU, 0U, 0U,
                                         &MockQueryInterface, &MockGetPluginHandle,
                                         &MockGetReleaseIndex};
    REQUIRE(fn_query(&game_nvse, &pinfo));
    REQUIRE(std::string(pinfo.name) == "MoLo.xNVSE.Shim");
    REQUIRE_FALSE(fn_load(&game_nvse));

    // 4. Valid NVSEInterface -> GetPluginHandle + synchronous RegisterListener inside NVSEPlugin_Load
    mock_host.return_null_messaging = false;
    REQUIRE(fn_load(&game_nvse));
    REQUIRE(mock_host.get_handle_called);
    REQUIRE(mock_host.register_listener_called);
    REQUIRE(mock_host.registered_handle == 42U);
    REQUIRE(mock_host.registered_sender == "NVSE");
    REQUIRE(mock_host.callback != nullptr);
    REQUIRE(bridge.IsXnvseActive());

    // CRITICAL (F3): immediately after NVSEPlugin_Load, main_loop_tick MUST still be false!
    REQUIRE_FALSE(bridge.IsMainLoopTickActive());

    // Before Phase 2 ready, MainGameLoop MUST NOT flip main_loop_tick!
    molo::xnvse::NvseMessage loop_msg{"NVSE", molo::xnvse::kMessage_MainGameLoop, 0, nullptr};
    mock_host.callback(&loop_msg);
    REQUIRE_FALSE(bridge.IsMainLoopTickActive());

    // Once Phase 2 ready, first kMessage_MainGameLoop flips main_loop_tick == true & emits main_loop_observed!
    bridge.SetPhase2Ready(true);
    mock_host.callback(&loop_msg);
    REQUIRE(bridge.IsMainLoopTickActive());
    REQUIRE(drain_called);
    REQUIRE(std::find(cap_reasons.begin(), cap_reasons.end(), "main_loop_observed") !=
            cap_reasons.end());

    // 5. kMessage_SaveGame emits save.event(source="xnvse")
    const char save_name[] = "Save_Mojave_01.fos";
    molo::xnvse::NvseMessage save_msg{
        "NVSE", molo::xnvse::kMessage_SaveGame, static_cast<uint32_t>(sizeof(save_name)),
        const_cast<char*>(save_name)};
    mock_host.callback(&save_msg);
    REQUIRE(save_events.size() == 1);
    REQUIRE(save_events[0].first == "saved");
    REQUIRE(save_events[0].second == "Save_Mojave_01.fos");

    // 6. kMessage_ExitGame invokes graceful shutdown outside DllMain
    molo::xnvse::NvseMessage exit_msg{"NVSE", molo::xnvse::kMessage_ExitGame, 0, nullptr};
    mock_host.callback(&exit_msg);
    REQUIRE(exit_game_called);

    g_mock_nvse = nullptr;
    ::FreeLibrary(shim);
}
