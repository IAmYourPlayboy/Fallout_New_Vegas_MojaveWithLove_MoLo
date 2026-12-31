#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <atomic>
#include <cstdint>

#include "molo/core_runtime.hpp"

namespace {

std::atomic<bool> g_worker_spawned{false};

DWORD WINAPI CoreWorkerThread(LPVOID /*param*/) {
    molo::CoreRuntime::Instance().StartOnce();
    return 0;
}

void SpawnWorkerOnce() noexcept {
    if (g_worker_spawned.exchange(true, std::memory_order_acq_rel)) {
        return;
    }
    HANDLE h = ::CreateThread(nullptr, 0, CoreWorkerThread, nullptr, 0, nullptr);
    if (h != nullptr) {
        ::CloseHandle(h);
    }
}

// Minimal xNVSE ABI structs for optional interop without coupling to full NVSE SDK headers in v0.1
struct NvsePluginInfo {
    uint32_t infoVersion;
    const char* name;
    uint32_t version;
};

}  // namespace

extern "C" {

__declspec(dllexport) bool __cdecl NVSEPlugin_Query(
    const void* /*nvse*/,
    NvsePluginInfo* info) {
    if (info == nullptr) {
        return false;
    }
    info->infoVersion = 1;
    info->name = "MoLo.Core";
    info->version = 1;
    return true;
}

__declspec(dllexport) bool __cdecl NVSEPlugin_Load(const void* /*nvse*/) {
    SpawnWorkerOnce();
    return true;
}

}  // extern "C"

BOOL WINAPI DllMain(HINSTANCE hinst, DWORD reason, LPVOID /*reserved*/) {
    if (reason == DLL_PROCESS_ATTACH) {
        ::DisableThreadLibraryCalls(hinst);
        SpawnWorkerOnce();
    } else if (reason == DLL_PROCESS_DETACH) {
        molo::CoreRuntime::Instance().RequestShutdown();
    }
    return TRUE;
}
