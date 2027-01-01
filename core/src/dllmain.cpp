#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <atomic>

#include "molo/core_runtime.hpp"
#include "molo/vfs_hooks.hpp"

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

}  // namespace

// Strictly non-blocking DllMain (v0.4 Spec §0.3 Bug #7 & #9):
// - Deprecated NVSEPlugin_* exports removed (replaced by virtual /MT molo_xnvse_shim.dll in Phase 3).
// - On DLL_PROCESS_DETACH for ANY lpReserved: ONLY atomic disarm + SetEvent (0 waits, 0 join, 0 I/O).
BOOL WINAPI DllMain(HINSTANCE hinst, DWORD reason, LPVOID /*reserved*/) {
    if (reason == DLL_PROCESS_ATTACH) {
        ::DisableThreadLibraryCalls(hinst);
        SpawnWorkerOnce();
    } else if (reason == DLL_PROCESS_DETACH) {
        molo::vfs::DisarmNtHooksFast();
        molo::CoreRuntime::Instance().RequestShutdown();
    }
    return TRUE;
}
