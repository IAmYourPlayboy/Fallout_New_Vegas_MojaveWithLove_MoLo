#include <catch2/catch_test_macros.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <atomic>
#include <memory>
#include <string>
#include <thread>

#include "molo/ipc_router.hpp"
#include "molo/tls_guard.hpp"

using namespace molo;

TEST_CASE("IpcRouter prevents UAF on concurrent UnregisterHandler and blocks self-deadlock",
          "[test_ipc_router]") {
    IpcRouter router;

    // 1. Self-deadlock guard: calling UnregisterHandler on self from inside callback returns WOULD_DEADLOCK
    uint64_t self_handle = 0;
    int32_t self_unreg_rc = 0;
    self_handle = router.RegisterHandler(
        "mod_self", "plugin.msg", "echo", IpcDispatchLane::Worker,
        [&](std::string_view) {
            self_unreg_rc = router.UnregisterHandler("mod_self", self_handle);
        });
    REQUIRE(self_handle != 0);
    router.DispatchIncoming(
        R"({"v":2,"kind":"event","type":"plugin.msg","id":1,"ok":true,"error":null,"ts_ms":1,"payload":{"plugin_id":"mod_self","sub_type":"echo","data":{}}})");
    REQUIRE(self_unreg_rc == kMoLoErrWouldDeadlock);

    // 2. Ownership check: wrong owner_id returns INVALID_ARG
    REQUIRE(router.UnregisterHandler("other_mod", self_handle) == kMoLoErrInvalidArg);
    REQUIRE(router.UnregisterHandler("mod_self", self_handle) == kMoLoErrOk);

    // 3. Multi-threaded Dekker UAF stress: destroy target state IMMEDIATELY after UnregisterHandler returns!
    for (int round = 0; round < 32; ++round) {
        auto alive = std::make_unique<std::atomic<bool>>(true);
        std::atomic<bool> saw_uaf{false};
        std::atomic<bool> stop_dispatch{false};

        const uint64_t h = router.RegisterHandler(
            "stress_mod", "core.ping", "", IpcDispatchLane::Worker,
            [ptr = alive.get(), &saw_uaf](std::string_view) {
                if (!ptr->load(std::memory_order_acquire)) {
                    saw_uaf.store(true, std::memory_order_release);
                }
            });
        REQUIRE(h != 0);

        std::thread dispatcher([&]() {
            const std::string msg =
                R"({"v":2,"kind":"query","type":"core.ping","id":1,"ok":true,"error":null,"ts_ms":1,"payload":{"nonce":"n","sent_ts_ms":1}})";
            while (!stop_dispatch.load(std::memory_order_acquire)) {
                router.DispatchIncoming(msg);
            }
        });

        ::Sleep(2);
        REQUIRE(router.UnregisterHandler("stress_mod", h) == kMoLoErrOk);
        // Immediately poison & free state after UnregisterHandler returns: MUST see 0 UAF!
        alive->store(false, std::memory_order_release);
        alive.reset();

        stop_dispatch.store(true, std::memory_order_release);
        dispatcher.join();
        REQUIRE_FALSE(saw_uaf.load());
    }
}

TEST_CASE("IpcRouter GameTick queue enforces cap 64 and 250us drain budget", "[test_ipc_router]") {
    IpcRouter router;
    std::atomic<int> processed{0};
    const uint64_t h = router.RegisterHandler(
        "tick_mod", "plugin.msg", "tick_sub", IpcDispatchLane::GameTick,
        [&](std::string_view) {
            processed.fetch_add(1, std::memory_order_relaxed);
            ::Sleep(1);  // ~1000us > 250us budget -> forces remaining items to defer to next frame
        });
    REQUIRE(h != 0);

    const std::string msg =
        R"({"v":2,"kind":"event","type":"plugin.msg","id":1,"ok":true,"error":null,"ts_ms":1,"payload":{"plugin_id":"tick_mod","sub_type":"tick_sub","data":{}}})";
    for (int i = 0; i < 80; ++i) {
        router.DispatchIncoming(msg);
    }
    REQUIRE(router.GameTickQueueSize() == IpcRouter::kGameTickQueueCap);

    const size_t first_frame = router.DrainGameTickQueue(250);
    REQUIRE(first_frame >= 1);
    REQUIRE(first_frame < IpcRouter::kGameTickQueueCap);
    REQUIRE(router.GameTickQueueSize() == IpcRouter::kGameTickQueueCap - first_frame);

    REQUIRE(router.UnregisterHandler("tick_mod", h) == kMoLoErrOk);
}

TEST_CASE("IpcRouter WorkerQueue enforces cap 256 and MidHook TLS guard preserves LastError",
          "[test_ipc_router]") {
    IpcRouter router;
    int delivered = 0;
    const uint64_t h = router.RegisterHandler(
        "wq_mod", "core.ping", "", IpcDispatchLane::Worker,
        [&](std::string_view) { ++delivered; });
    REQUIRE(h != 0);

    // MidHook TLS frame MUST block UnregisterHandler with WOULD_DEADLOCK and preserve LastError
    ::SetLastError(0x4242);
    {
        ScopedTlsFrame mid_guard(FrameKind::MidHook, reinterpret_cast<const void*>(0x1234));
        REQUIRE(::GetLastError() == 0x4242);
        REQUIRE(router.UnregisterHandler("wq_mod", h) == kMoLoErrWouldDeadlock);
        ::SetLastError(0x5555);
    }
    REQUIRE(::GetLastError() == 0x5555);

    const std::string msg =
        R"({"v":2,"kind":"query","type":"core.ping","id":1,"ok":true,"error":null,"ts_ms":1,"payload":{"nonce":"n","sent_ts_ms":1}})";
    size_t accepted = 0;
    for (size_t i = 0; i < IpcRouter::kWorkerQueueCap + 32; ++i) {
        if (router.EnqueueWorker(msg)) {
            ++accepted;
        }
    }
    REQUIRE(accepted == IpcRouter::kWorkerQueueCap);
    REQUIRE(router.WorkerQueueSize() == IpcRouter::kWorkerQueueCap);
    REQUIRE(router.DrainWorkerQueue() == IpcRouter::kWorkerQueueCap);
    REQUIRE(delivered == static_cast<int>(IpcRouter::kWorkerQueueCap));
    REQUIRE(router.UnregisterHandler("wq_mod", h) == kMoLoErrOk);
}
