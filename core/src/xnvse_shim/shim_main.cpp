// Virtual /MT xNVSE Shim (`Data\NVSE\Plugins\molo_xnvse_shim.dll`)
// Compiled strictly with /MT (static CRT -> ZERO dependency on VCRUNTIME140.dll / MSVCP140.dll).
// Resolves MoLo_RegisterXnvseInterface and MoLo_OnXnvseMessage dynamically from MoLo.Core.dll.

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <cstdint>

#include "molo/xnvse_bridge.hpp"

namespace {

using RegisterFn = void(__cdecl*)(
    uint32_t nvse_version,
    uint32_t plugin_handle,
    molo::xnvse::XnvseQueryInterfaceFn query_fn);
using OnMsgFn = void(__cdecl*)(uint32_t msg_type, const void* data, uint32_t data_len);

RegisterFn g_register_fn = nullptr;
OnMsgFn g_on_msg_fn = nullptr;

bool ResolveCoreExports() noexcept {
    HMODULE mod = ::GetModuleHandleW(L"MoLo.Core.dll");
    if (mod == nullptr) {
        // Fallback for in-process Catch2 test host statically linking molo_core_lib
        mod = ::GetModuleHandleW(nullptr);
    }
    if (mod == nullptr) {
        return false;
    }
    g_register_fn = reinterpret_cast<RegisterFn>(::GetProcAddress(mod, "MoLo_RegisterXnvseInterface"));
    g_on_msg_fn = reinterpret_cast<OnMsgFn>(::GetProcAddress(mod, "MoLo_OnXnvseMessage"));
    return g_register_fn != nullptr && g_on_msg_fn != nullptr;
}

void __cdecl ShimMessageCallback(molo::xnvse::NvseMessage* msg) {
    if (msg == nullptr || g_on_msg_fn == nullptr) {
        return;
    }
    switch (msg->type) {
        case molo::xnvse::kMessage_DeferredInit:
        case molo::xnvse::kMessage_MainGameLoop:
        case molo::xnvse::kMessage_SaveGame:
        case molo::xnvse::kMessage_PostLoadGame:
        case molo::xnvse::kMessage_ExitGame:
            g_on_msg_fn(msg->type, msg->data, msg->dataLen);
            break;
        default:
            break;
    }
}

}  // namespace

BOOL WINAPI DllMain(HINSTANCE hinst, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH) {
        ::DisableThreadLibraryCalls(hinst);
    }
    return TRUE;
}

extern "C" __declspec(dllexport) bool __cdecl NVSEPlugin_Query(
    const molo::xnvse::NvseInterface* nvse,
    molo::xnvse::NvsePluginInfo* info) {
    if (nvse == nullptr || info == nullptr) {
        return false;
    }
    if (nvse->isEditor != 0 || nvse->nvseVersion == 0) {
        return false;
    }
    info->infoVersion = 1U;
    info->name = "MoLo.xNVSE.Shim";
    info->version = 4U;
    return true;
}

extern "C" __declspec(dllexport) bool __cdecl NVSEPlugin_Load(
    const molo::xnvse::NvseInterface* nvse) {
    if (nvse == nullptr || nvse->isEditor != 0 || nvse->QueryInterface == nullptr ||
        nvse->GetPluginHandle == nullptr) {
        return false;
    }

    auto* messaging = static_cast<molo::xnvse::NvseMessagingInterface*>(
        nvse->QueryInterface(molo::xnvse::kNvseInterface_Messaging));
    if (messaging == nullptr || messaging->RegisterListener == nullptr) {
        return false;
    }

    const uint32_t handle = nvse->GetPluginHandle();
    (void)ResolveCoreExports();

    // Register listener synchronously inside NVSEPlugin_Load (Spec v10 §4)
    if (!messaging->RegisterListener(handle, "NVSE", &ShimMessageCallback)) {
        return false;
    }

    if (g_register_fn != nullptr) {
        g_register_fn(nvse->nvseVersion, handle, nvse->QueryInterface);
    }
    return true;
}
