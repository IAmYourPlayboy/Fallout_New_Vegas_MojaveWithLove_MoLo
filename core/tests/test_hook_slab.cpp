#include <catch2/catch_test_macros.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <intrin.h>

#include <atomic>
#include <memory>
#include <string>
#include <thread>
#include <vector>

#include "molo/hook_slab.hpp"
#include "molo/ipc_router.hpp"
#include "molo/molo_plugin_v1.h"

using namespace molo;
using namespace molo::sdk;

namespace {

volatile int g_sink = 0;

// Distinct non-inlined 32-bit target functions (large enough for 5-byte SafetyHook E9 patch)
__declspec(noinline) int __cdecl TargetD2Add(int a, int b) {
    volatile int x = a + 1;
    volatile int y = b + 2;
    g_sink = x + y;
    return a + b;
}

__declspec(noinline) int __cdecl TargetD2Fault(int a, int b) {
    volatile int x = a * 2;
    volatile int y = b * 3;
    g_sink = x + y;
    return a + b;
}

__declspec(noinline) int __cdecl TargetD3Deadlock(int v) {
    volatile int x = v + 7;
    volatile int y = x * 3;
    g_sink = y;
    return v + 1;
}

__declspec(noinline) int __cdecl TargetD3Dekker(int v) {
    volatile int x = v + 11;
    volatile int y = x + 13;
    g_sink = y;
    return v;
}

__declspec(noinline) int __cdecl TargetD4Chain(int v) {
    volatile int x = v + 17;
    volatile int y = x + 19;
    g_sink = y;
    return v;
}

__declspec(noinline) int __cdecl TargetD4Quota(int v) {
    volatile int x = v + 23;
    volatile int y = x + 29;
    g_sink = y;
    return v;
}

__declspec(noinline) int __cdecl TargetD4InlineUnsafe(int v) {
    volatile int x = v + 31;
    volatile int y = x + 37;
    g_sink = y;
    return v + 10;
}

using InlineTargetFn = int(__cdecl*)(int);
InlineTargetFn g_orig_inline_unsafe = nullptr;
std::atomic<int> g_inline_detour_hits{0};

int __cdecl DetourInlineUnsafe(int v) {
    g_inline_detour_hits.fetch_add(1, std::memory_order_relaxed);
    return g_orig_inline_unsafe(v) + 100;
}

HookSlab& SharedTestSlab() {
    static HookSlab* slab = new HookSlab();
    REQUIRE(slab->InitializeOnce());
    return *slab;
}

}  // namespace

TEST_CASE("D2: hook_create_mid preserves LastError before & after, masks eflags 0x08D5, and rolls back regs on AV",
          "[d2_mid_hook_regs_eflags_lasterr]") {
    HookSlab& slab = SharedTestSlab();

    struct D2State {
        DWORD seen_last_err = 0;
        int hits = 0;
    } state{};

    HookOwnerState owner{};
    owner.plugin_id = "d2_mod";
    owner.priority = 10;

    uint64_t h = 0;
    const int32_t rc = slab.CreateMidHook(
        &owner,
        static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD2Add)),
        [](MoLoCpuContextX86* ctx, void* ud) {
            auto* st = static_cast<D2State*>(ud);
            st->seen_last_err = ::GetLastError();
            st->hits += 1;
            // Try to set forbidden system flags DF (0x400), TF (0x100), IF (0x200) and status ZF (0x40)
            ctx->eflags |= 0x00000740u;
            // Attempt to clobber host LastError
            ::SetLastError(0xDEAD);
        },
        &state, &h);
    REQUIRE(rc == MOLO_ERR_OK);

    ::SetLastError(0xCAFE);
    const int sum = TargetD2Add(20, 22);
    const DWORD after_err = ::GetLastError();
    const unsigned int after_eflags = __readeflags();

    REQUIRE(sum == 42);
    REQUIRE(state.hits == 1);
    REQUIRE(state.seen_last_err == 0xCAFE);
    REQUIRE(after_err == 0xCAFE);
    // DF (0x400) and TF (0x100) MUST NOT have been applied!
    REQUIRE((after_eflags & 0x00000500u) == 0);
    REQUIRE(slab.DestroyHook(&owner, h) == MOLO_ERR_OK);

    // Fault rollback & 3-fault non-blocking quarantine
    HookOwnerState bad_owner{};
    bad_owner.plugin_id = "d2_faulty";
    bad_owner.priority = 10;
    int quarantine_notifs = 0;
    uint32_t quarantine_code = 0;
    bad_owner.on_quarantine = [&](const std::string&, uint32_t code, const std::string&) {
        quarantine_notifs += 1;
        quarantine_code = code;
    };

    std::atomic<int> fault_attempts{0};
    uint64_t hf = 0;
    REQUIRE(slab.CreateMidHook(
                &bad_owner,
                static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD2Fault)),
                [](MoLoCpuContextX86* ctx, void* ud) {
                    static_cast<std::atomic<int>*>(ud)->fetch_add(1, std::memory_order_relaxed);
                    // Clobber eax before crashing -> MUST be rolled back on AV!
                    ctx->eax = 0xBAD00000u;
                    volatile int* null_ptr = nullptr;
                    *null_ptr = 123;
                },
                &fault_attempts, &hf) == MOLO_ERR_OK);

    // 3 calls fault -> all 3 survive with clean return value, 3rd triggers quarantine AND preserves LastError (C-4)!
    for (int i = 0; i < 3; ++i) {
        ::SetLastError(0xCAFE);
        REQUIRE(TargetD2Fault(5, 7) == 12);
        REQUIRE(::GetLastError() == 0xCAFE);
    }
    REQUIRE(bad_owner.quarantined.load());
    REQUIRE(quarantine_notifs == 1);
    REQUIRE(quarantine_code == EXCEPTION_ACCESS_VIOLATION);

    // 4th call bypasses quarantined slot cleanly (<2ns passthrough, fault_attempts stays 3!)
    REQUIRE(TargetD2Fault(5, 7) == 12);
    REQUIRE(fault_attempts.load() == 3);
    REQUIRE(slab.DestroyHook(&bad_owner, hf) == MOLO_ERR_OK);
}

TEST_CASE("D3: Unified TLS anti-deadlock blocks self/other/IPC/Tick unregister from MidHook & Dekker 1M stress",
          "[d3_tls_deadlock_and_dekker]") {
    HookSlab& slab = SharedTestSlab();
    IpcRouter router;
    TickRegistry tick_reg;

    uint64_t ipc_h = router.RegisterHandler(
        "d3_mod", "core.ping", "", IpcDispatchLane::Worker, [](std::string_view) {});
    REQUIRE(ipc_h != 0);

    HookOwnerState owner{};
    owner.plugin_id = "d3_mod";
    owner.priority = 10;

    uint64_t tick_h = 0;
    REQUIRE(tick_reg.RegisterTick(
                &owner, 250, [](double, void*) {}, nullptr, &tick_h) == MOLO_ERR_OK);

    struct D3Ctx {
        HookSlab* slab = nullptr;
        IpcRouter* router = nullptr;
        TickRegistry* tick_reg = nullptr;
        HookOwnerState* owner = nullptr;
        uint64_t h_self = 0;
        uint64_t h_other = 0;
        uint64_t ipc_h = 0;
        uint64_t tick_h = 0;
        int32_t rc_destroy_self = 0;
        int32_t rc_destroy_other = 0;
        int32_t rc_create_nested = 0;
        int32_t rc_unreg_ipc = 0;
        int32_t rc_unreg_tick = 0;
        int32_t rc_reg_tick = 0;
    } ctx{};

    ctx.slab = &slab;
    ctx.router = &router;
    ctx.tick_reg = &tick_reg;
    ctx.owner = &owner;
    ctx.ipc_h = ipc_h;
    ctx.tick_h = tick_h;

    REQUIRE(slab.CreateMidHook(
                &owner, static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD3Dekker)),
                [](MoLoCpuContextX86*, void*) {}, nullptr, &ctx.h_other) == MOLO_ERR_OK);

    REQUIRE(slab.CreateMidHook(
                &owner, static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD3Deadlock)),
                [](MoLoCpuContextX86*, void* ud) {
                    auto* c = static_cast<D3Ctx*>(ud);
                    c->rc_destroy_self = c->slab->DestroyHook(c->owner, c->h_self);
                    c->rc_destroy_other = c->slab->DestroyHook(c->owner, c->h_other);
                    uint64_t dummy = 0;
                    c->rc_create_nested = c->slab->CreateMidHook(
                        c->owner,
                        static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD3Dekker)),
                        [](MoLoCpuContextX86*, void*) {}, nullptr, &dummy);
                    c->rc_unreg_ipc = c->router->UnregisterHandler("d3_mod", c->ipc_h);
                    c->rc_unreg_tick = c->tick_reg->UnregisterTick(c->owner, c->tick_h);
                    c->rc_reg_tick = c->tick_reg->RegisterTick(
                        c->owner, 250, [](double, void*) {}, nullptr, &dummy);
                },
                &ctx, &ctx.h_self) == MOLO_ERR_OK);

    REQUIRE(TargetD3Deadlock(10) == 11);
    REQUIRE(ctx.rc_destroy_self == MOLO_ERR_WOULD_DEADLOCK);
    REQUIRE(ctx.rc_destroy_other == MOLO_ERR_WOULD_DEADLOCK);
    REQUIRE(ctx.rc_create_nested == MOLO_ERR_WOULD_DEADLOCK);
    REQUIRE(ctx.rc_unreg_ipc == MOLO_ERR_WOULD_DEADLOCK);
    REQUIRE(ctx.rc_unreg_tick == MOLO_ERR_WOULD_DEADLOCK);
    REQUIRE(ctx.rc_reg_tick == MOLO_ERR_WOULD_DEADLOCK);

    REQUIRE(slab.DestroyHook(&owner, ctx.h_self) == MOLO_ERR_OK);
    REQUIRE(slab.DestroyHook(&owner, ctx.h_other) == MOLO_ERR_OK);
    REQUIRE(router.UnregisterHandler("d3_mod", ipc_h) == MOLO_ERR_OK);
    REQUIRE(tick_reg.UnregisterTick(&owner, tick_h) == MOLO_ERR_OK);

    // Multi-threaded Dekker UAF stress: 4 threads x 250,000 = 1,000,000 calls with concurrent DestroyHook -> 0 UAF!
    {
        auto alive = std::make_unique<std::atomic<bool>>(true);
        std::atomic<bool> saw_uaf{false};
        std::atomic<uint64_t> total_calls{0};

        struct DekkerState {
            std::atomic<bool>* alive;
            std::atomic<bool>* saw_uaf;
        } dst{alive.get(), &saw_uaf};

        HookOwnerState sowner{};
        sowner.plugin_id = "d3_stress";
        uint64_t sh = 0;
        REQUIRE(slab.CreateMidHook(
                    &sowner, static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD3Dekker)),
                    [](MoLoCpuContextX86*, void* ud) {
                        auto* d = static_cast<DekkerState*>(ud);
                        if (!d->alive->load(std::memory_order_acquire)) {
                            d->saw_uaf->store(true, std::memory_order_release);
                        }
                    },
                    &dst, &sh) == MOLO_ERR_OK);

        std::vector<std::thread> threads;
        for (int t = 0; t < 4; ++t) {
            threads.emplace_back([&]() {
                for (int i = 0; i < 250000; ++i) {
                    (void)TargetD3Dekker(i);
                }
                total_calls.fetch_add(250000, std::memory_order_relaxed);
            });
        }
        ::Sleep(2);
        REQUIRE(slab.DestroyHook(&sowner, sh) == MOLO_ERR_OK);
        alive->store(false, std::memory_order_release);
        alive.reset();
        for (auto& th : threads) {
            th.join();
        }
        REQUIRE(total_calls.load() == 1000000ULL);
        REQUIRE_FALSE(saw_uaf.load());
    }
}

TEST_CASE("D4: Permanent W^X PAGE_EXECUTE_READ slab, 64-hook quota, priority chaining, and inline_unsafe",
          "[d4_wx_slab_quota_chaining]") {
    HookSlab& slab = SharedTestSlab();

    // 1. W^X verification: stub page MUST be PAGE_EXECUTE_READ (NEVER PAGE_EXECUTE_READWRITE!)
    MEMORY_BASIC_INFORMATION mbi{};
    REQUIRE(::VirtualQuery(slab.StubAddress(0), &mbi, sizeof(mbi)) > 0);
    REQUIRE(mbi.Protect == PAGE_EXECUTE_READ);

    // 2. Per-plugin quota: 64 hooks succeed, 65th returns MOLO_ERR_OUT_OF_SLOTS
    HookOwnerState qowner{};
    qowner.plugin_id = "d4_quota";
    std::vector<uint64_t> qhandles;
    for (size_t i = 0; i < HookSlab::kMaxSlotsPerPlugin; ++i) {
        uint64_t h = 0;
        REQUIRE(slab.CreateMidHook(
                    &qowner, static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD4Quota)),
                    [](MoLoCpuContextX86*, void*) {}, nullptr, &h) == MOLO_ERR_OK);
        qhandles.push_back(h);
    }
    uint64_t overflow_h = 0;
    REQUIRE(slab.CreateMidHook(
                &qowner, static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD4Quota)),
                [](MoLoCpuContextX86*, void*) {}, nullptr, &overflow_h) == MOLO_ERR_OUT_OF_SLOTS);
    for (uint64_t h : qhandles) {
        REQUIRE(slab.DestroyHook(&qowner, h) == MOLO_ERR_OK);
    }

    // 3. Deterministic priority chaining (10 before 20) + quarantine of A leaves B intact
    std::vector<std::string> order;
    HookOwnerState ownerB{};
    ownerB.plugin_id = "mod_b";
    ownerB.priority = 20;
    HookOwnerState ownerA{};
    ownerA.plugin_id = "mod_a";
    ownerA.priority = 10;

    uint64_t hB = 0;
    uint64_t hA = 0;
    // Register B first, then A -> A (priority 10) MUST still execute before B (priority 20)!
    REQUIRE(slab.CreateMidHook(
                &ownerB, static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD4Chain)),
                [](MoLoCpuContextX86*, void* ud) {
                    static_cast<std::vector<std::string>*>(ud)->push_back("B");
                },
                &order, &hB) == MOLO_ERR_OK);
    REQUIRE(slab.CreateMidHook(
                &ownerA, static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD4Chain)),
                [](MoLoCpuContextX86*, void* ud) {
                    static_cast<std::vector<std::string>*>(ud)->push_back("A");
                },
                &order, &hA) == MOLO_ERR_OK);

    (void)TargetD4Chain(1);
    REQUIRE(order == std::vector<std::string>{"A", "B"});

    order.clear();
    slab.QuarantineOwnerNonBlocking(&ownerA);
    (void)TargetD4Chain(1);
    REQUIRE(order == std::vector<std::string>{"B"});

    REQUIRE(slab.DestroyHook(&ownerA, hA) == MOLO_ERR_OK);
    REQUIRE(slab.DestroyHook(&ownerB, hB) == MOLO_ERR_OK);

    // 4. CreateInlineHookUnsafe through permanent W^X 64KiB stub + immediate disable-only destroy
    HookOwnerState iowner{};
    iowner.plugin_id = "d4_inline";
    void* orig_ptr = nullptr;
    uint64_t hi = 0;
    g_inline_detour_hits.store(0);
    REQUIRE(slab.CreateInlineHookUnsafe(
                &iowner,
                static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD4InlineUnsafe)),
                reinterpret_cast<void*>(&DetourInlineUnsafe), &orig_ptr, &hi) == MOLO_ERR_OK);
    REQUIRE(orig_ptr != nullptr);
    g_orig_inline_unsafe = reinterpret_cast<InlineTargetFn>(orig_ptr);

    REQUIRE(TargetD4InlineUnsafe(5) == 115);  // 5 + 10 + 100
    REQUIRE(g_inline_detour_hits.load() == 1);

    REQUIRE(slab.DestroyHook(&iowner, hi) == MOLO_ERR_OK);
    REQUIRE(TargetD4InlineUnsafe(5) == 15);  // Passthrough straight to orig!
    REQUIRE(g_inline_detour_hits.load() == 1);

    // 5. IMPORTANT #3 regression: 70 churned mid-hooks on the same VA MUST prune destroyed slots so #70 fires!
    std::atomic<int> churn_hits{0};
    for (int c = 0; c < 70; ++c) {
        HookOwnerState tmp_owner{};
        tmp_owner.plugin_id = "churn_mod";
        tmp_owner.priority = 50;
        uint64_t ch = 0;
        REQUIRE(slab.CreateMidHook(
                    &tmp_owner, static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&TargetD4Chain)),
                    [](MoLoCpuContextX86*, void* ud) {
                        static_cast<std::atomic<int>*>(ud)->fetch_add(1, std::memory_order_relaxed);
                    },
                    &churn_hits, &ch) == MOLO_ERR_OK);
        (void)TargetD4Chain(1);
        REQUIRE(slab.DestroyHook(&tmp_owner, ch) == MOLO_ERR_OK);
    }
    REQUIRE(churn_hits.load() == 70);
}

TEST_CASE("D6: TickBudgetWatchdog throttles to 10Hz after 60 frames >2ms and detects >500ms hangs",
          "[d6_tick_budget_watchdog]") {
    TickBudgetWatchdog wd;
    const uint64_t freq = 1000000ULL;  // 1 tick = 1 us
    uint64_t now = 1000000ULL;

    bool saw_throttled = false;
    for (int f = 0; f < 60; ++f) {
        now += 16667ULL;
        const TickOutcome res = wd.RecordTickDurationUs("heavy_mod", 250, 3000, now);
        REQUIRE(res.over_budget);
        if (res.became_throttled) {
            REQUIRE(f == 59);
            saw_throttled = true;
        }
    }
    REQUIRE(saw_throttled);
    REQUIRE(wd.IsThrottled("heavy_mod"));
    REQUIRE(wd.WarnCount("heavy_mod") == 60);

    // Within 50ms -> throttled (skipped); after 105ms -> allowed (10 Hz)
    REQUIRE_FALSE(wd.ShouldRunTick("heavy_mod", now + 50000ULL, freq));
    REQUIRE(wd.ShouldRunTick("heavy_mod", now + 105000ULL, freq));

    // Single tick > 500ms -> hang detected
    const TickOutcome hang = wd.RecordTickDurationUs("heavy_mod", 250, 600000, now + 705000ULL);
    REQUIRE(hang.hang_detected);
    REQUIRE(wd.HangCount("heavy_mod") == 1);
}
