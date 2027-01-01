#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <mutex>
#include <string>
#include <unordered_map>
#include <vector>

#include "molo/molo_plugin_v1.h"

namespace molo::sdk {

static_assert(
    sizeof(std::atomic<uint8_t>) == 1 && std::atomic<uint8_t>::is_always_lock_free,
    "std::atomic<uint8_t> must be 1 byte and lock-free for pre-emitted x86 W^X stubs");

struct HookOwnerState {
    std::string plugin_id;
    int32_t priority = 100;
    uint32_t slots_used = 0;
    std::atomic<uint32_t> fault_count{0};
    std::atomic<bool> quarantined{false};
    std::function<void(const std::string& plugin_id, uint32_t seh_code, const std::string& detail)>
        on_quarantine;
};

struct HookSlotMeta {
    std::atomic<uint8_t> active{0};
    std::atomic<uint32_t> in_flight{0};
    void* orig = nullptr;
    void* detour = nullptr;
    MoLoMidHookFn mid_cb = nullptr;
    void* user_data = nullptr;
    HookOwnerState* owner = nullptr;
    uint32_t target_va32 = 0;
    uint64_t handle = 0;
    bool is_inline_unsafe = false;
    bool leased = false;
};

/// Permanent W^X 64 KiB SafetyHook slab (2048 slots x 32 B, <= 64 slots/plugin).
/// Executable stubs are emitted once and locked to PAGE_EXECUTE_READ permanently;
/// slot metadata lives in separate PAGE_READWRITE memory (0 runtime VirtualProtect).
class HookSlab final {
public:
    static constexpr size_t kTotalSlots = 2048;
    static constexpr size_t kStubBytes = 32;
    static constexpr size_t kSlabBytes = kTotalSlots * kStubBytes;
    static constexpr size_t kMaxSlotsPerPlugin = 64;

    HookSlab() = default;
    ~HookSlab() = default;  // Immortal slab: hooks stay live for process lifetime

    HookSlab(const HookSlab&) = delete;
    HookSlab& operator=(const HookSlab&) = delete;

    bool InitializeOnce();
    [[nodiscard]] bool IsInitialized() const noexcept;
    [[nodiscard]] const void* StubAddress(size_t slot_index) const noexcept;

    int32_t CreateMidHook(
        HookOwnerState* owner,
        uint32_t target_va32,
        MoLoMidHookFn callback,
        void* user_data,
        uint64_t* out_handle);

    int32_t CreateInlineHookUnsafe(
        HookOwnerState* owner,
        uint32_t target_va32,
        void* detour,
        void** out_original,
        uint64_t* out_handle);

    int32_t EnableHook(HookOwnerState* owner, uint64_t handle, bool enable);
    int32_t DestroyHook(HookOwnerState* owner, uint64_t handle);

    /// Non-blocking quarantine safe from inside __except (sets active=0 on all owner slots).
    void QuarantineOwnerNonBlocking(HookOwnerState* owner) noexcept;

    struct QuarantineEvent {
        std::string plugin_id;
        uint32_t seh_code = 0;
        std::string detail;
    };

    /// Drains lock-free POD quarantine events recorded from faulting mid-hook threads.
    std::vector<QuarantineEvent> DrainPendingQuarantineEvents();

    struct MidChain;
    static void DispatchMidChain(MidChain* chain, void* safetyhook_ctx) noexcept;

private:
    struct PodQuarantineSlot {
        std::atomic<uint32_t> ready{0};
        uint32_t seh_code = 0;
        char plugin_id[33]{};
        char detail[64]{};
    };
    static constexpr size_t kQuarantineRingSize = 32;
    static void PushQuarantineEventLockFree(
        const char* plugin_id,
        uint32_t seh_code,
        const char* detail) noexcept;

    int32_t LeaseSlotLocked(HookOwnerState* owner, size_t& out_index);

    mutable std::mutex mutex_;
    std::atomic<bool> initialized_{false};
    uint8_t* exec_slab_ = nullptr;
    HookSlotMeta* slots_ = nullptr;  // Immortal PAGE_READWRITE array[kTotalSlots]
    size_t next_slot_ = 0;
    uint64_t next_handle_ = 1;
    std::unordered_map<uint64_t, size_t> handle_to_slot_;
    std::unordered_map<uint32_t, MidChain*> mid_chains_;
    std::vector<void*> inline_hooks_;  // Immortal safetyhook::InlineHook*
};

struct TickOutcome {
    bool over_budget = false;
    bool became_throttled = false;
    bool hang_detected = false;
};

/// QPC-based tick budget watchdog (> tick_budget_us warn, > 2000us x 60 frames -> 10 Hz throttle, > 500ms hang).
class TickBudgetWatchdog final {
public:
    static constexpr uint64_t kThrottleThresholdUs = 2000;
    static constexpr uint32_t kThrottleStreakFrames = 60;
    static constexpr uint64_t kHangThresholdUs = 500000;

    [[nodiscard]] bool ShouldRunTick(
        const std::string& plugin_id,
        uint64_t now_qpc,
        uint64_t qpc_freq) const;

    TickOutcome RecordTickDurationUs(
        const std::string& plugin_id,
        uint32_t budget_us,
        uint64_t duration_us,
        uint64_t now_qpc);

    [[nodiscard]] bool IsThrottled(const std::string& plugin_id) const;
    [[nodiscard]] uint64_t WarnCount(const std::string& plugin_id) const;
    [[nodiscard]] uint64_t HangCount(const std::string& plugin_id) const;

private:
    struct PluginTickStats {
        uint32_t over_2ms_streak = 0;
        bool throttled_10hz = false;
        uint64_t last_run_qpc = 0;
        uint64_t warn_count = 0;
        uint64_t hang_count = 0;
    };

    mutable std::mutex mutex_;
    std::unordered_map<std::string, PluginTickStats> stats_;
};

/// Dekker seq_cst + unified TLS anti-deadlock registry for main-loop plugin tick callbacks.
class TickRegistry final {
public:
    using BudgetEventFn =
        std::function<void(const std::string& plugin_id, std::string_view status, std::string_view detail)>;

    int32_t RegisterTick(
        HookOwnerState* owner,
        uint32_t budget_us,
        MoLoTickFn callback,
        void* user_data,
        uint64_t* out_handle);

    int32_t UnregisterTick(HookOwnerState* owner, uint64_t handle);

    void DispatchAll(
        double delta_sec,
        TickBudgetWatchdog& watchdog,
        const BudgetEventFn& on_budget_event = {});

    void QuarantineOwnerNonBlocking(HookOwnerState* owner) noexcept;

private:
    struct TickSlot {
        std::atomic<bool> active{false};
        std::atomic<uint32_t> in_flight{0};
        HookOwnerState* owner = nullptr;
        uint32_t budget_us = 250;
        MoLoTickFn callback = nullptr;
        void* user_data = nullptr;
        uint64_t handle = 0;
    };

    static constexpr size_t kMaxTickSlots = 256;
    mutable std::mutex mutex_;
    uint64_t next_handle_ = 1;
    std::atomic<size_t> slot_count_{0};
    TickSlot* slot_table_[kMaxTickSlots]{};  // Immortal lock-free table for __except quarantine
    std::unordered_map<uint64_t, TickSlot*> handle_to_slot_;
};

}  // namespace molo::sdk
