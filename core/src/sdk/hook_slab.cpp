#include "molo/hook_slab.hpp"

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#include <malloc.h>

#include <algorithm>
#include <array>
#include <cstring>
#include <new>
#include <safetyhook.hpp>
#include <utility>

#include "molo/phase1_shared.hpp"
#include "molo/tls_guard.hpp"

namespace molo::sdk {

struct HookSlab::MidChain {
    SRWLOCK lock = SRWLOCK_INIT;
    safetyhook::MidHook hook;
    uint32_t target_va32 = 0;
    std::vector<HookSlotMeta*> ordered_slots;
};

namespace {

constexpr size_t kMaxMidTargets = 256;
std::atomic<HookSlab::MidChain*> g_mid_chain_slots[kMaxMidTargets]{};
std::atomic<size_t> g_mid_chain_next{0};

struct GlobalQuarantineRing {
    struct Slot {
        std::atomic<uint32_t> ready{0};
        uint32_t seh_code = 0;
        char plugin_id[33]{};
        char detail[64]{};
    };
    static constexpr size_t kCap = 32;
    std::atomic<uint32_t> write_idx{0};
    Slot slots[kCap]{};
};

GlobalQuarantineRing g_quarantine_ring{};

template <size_t Idx>
void MidHookEntryTrampoline(safetyhook::Context& ctx) {
    auto* chain = g_mid_chain_slots[Idx].load(std::memory_order_acquire);
    if (chain != nullptr) {
        HookSlab::DispatchMidChain(chain, &ctx);
    }
}

template <size_t... Is>
constexpr std::array<safetyhook::MidHookFn, sizeof...(Is)> MakeMidTrampolineTable(
    std::index_sequence<Is...>) {
    return {&MidHookEntryTrampoline<Is>...};
}

constexpr auto kMidTrampolines = MakeMidTrampolineTable(std::make_index_sequence<kMaxMidTargets>{});

int MidHookSehFilterPod(
    EXCEPTION_POINTERS* ep,
    const char* module_id,
    uint32_t* out_code,
    uint64_t* out_seq,
    bool* out_claimed) noexcept {
    if (out_code != nullptr) {
        *out_code = (ep != nullptr && ep->ExceptionRecord != nullptr)
                        ? ep->ExceptionRecord->ExceptionCode
                        : 0U;
    }
    if (out_seq != nullptr) {
        *out_seq = 0;
    }
    if (out_claimed != nullptr) {
        *out_claimed = false;
    }
    if (ep == nullptr || ep->ExceptionRecord == nullptr || ep->ContextRecord == nullptr) {
        return EXCEPTION_EXECUTE_HANDLER;
    }
    const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
    if (binding == nullptr || binding->mailbox == nullptr) {
        return EXCEPTION_EXECUTE_HANDLER;
    }
    CrashMailbox* mb = binding->mailbox;
    if (!TryClaimCrashMailbox(mb)) {
        return EXCEPTION_EXECUTE_HANDLER;
    }

    mb->faulting_tid = ::GetCurrentThreadId();
    std::memset(mb->module_id, 0, sizeof(mb->module_id));
    if (module_id != nullptr) {
        const size_t n = std::min<size_t>(std::strlen(module_id), sizeof(mb->module_id) - 1);
        std::memcpy(mb->module_id, module_id, n);
    }

    const EXCEPTION_RECORD& er = *ep->ExceptionRecord;
    mb->exception_code = er.ExceptionCode;
    mb->er.ExceptionCode = er.ExceptionCode;
    mb->er.ExceptionFlags = er.ExceptionFlags;
    mb->er.ExceptionRecord = 0;
    mb->er.ExceptionAddress =
        static_cast<uint32_t>(reinterpret_cast<uintptr_t>(er.ExceptionAddress));
    const uint32_t num_params = std::min<uint32_t>(er.NumberParameters, 15U);
    mb->er.NumberParameters = num_params;
    for (uint32_t i = 0; i < num_params; ++i) {
        mb->er.ExceptionInformation[i] = static_cast<uint32_t>(er.ExceptionInformation[i]);
    }
    mb->ctx = *ep->ContextRecord;

    const uint64_t my_seq = mb->seq.fetch_add(1, std::memory_order_acq_rel) + 1;
    mb->state.store(static_cast<uint32_t>(CrashState::Pending), std::memory_order_release);
    if (out_seq != nullptr) {
        *out_seq = my_seq;
    }
    if (out_claimed != nullptr) {
        *out_claimed = true;
    }
    return EXCEPTION_EXECUTE_HANDLER;
}

// POD-only SEH wrapper (no C++ objects with destructors -> zero MSVC C2712).
bool SehInvokeMidCallbackPod(
    MoLoMidHookFn cb,
    MoLoCpuContextX86* cpu,
    void* user_data,
    const char* module_id,
    uint32_t* out_seh_code) noexcept {
    uint32_t code = 0;
    uint64_t seq = 0;
    bool claimed = false;
    __try {
        cb(cpu, user_data);
        return true;
    } __except (MidHookSehFilterPod(GetExceptionInformation(), module_id, &code, &seq, &claimed)) {
        if (code == EXCEPTION_STACK_OVERFLOW) {
            if (_resetstkoflw() == 0) {
                ::TerminateProcess(::GetCurrentProcess(), code);
            }
        }
        if (claimed) {
            const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
            if (binding != nullptr && binding->req_event != nullptr) {
                ::SetEvent(binding->req_event);
                (void)WaitForCrashDumpCompletion(binding, seq, 3000);
            }
        }
        if (out_seh_code != nullptr) {
            *out_seh_code = code;
        }
        return false;
    }
}

void EmitWxStub32(uint8_t* stub, const HookSlotMeta* meta) noexcept {
    std::memset(stub, 0xCC, HookSlab::kStubBytes);
    const uint32_t active_addr =
        static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&meta->active));
    const uint32_t orig_ptr_addr =
        static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&meta->orig));
    const uint32_t detour_ptr_addr =
        static_cast<uint32_t>(reinterpret_cast<uintptr_t>(&meta->detour));

    // 80 3D [active_addr] 00  -> cmp byte ptr [active_addr], 0
    stub[0] = 0x80;
    stub[1] = 0x3D;
    std::memcpy(stub + 2, &active_addr, 4);
    stub[6] = 0x00;

    // 75 06                   -> jne +6 (jump to detour at offset 15)
    stub[7] = 0x75;
    stub[8] = 0x06;

    // FF 25 [orig_ptr_addr]   -> jmp dword ptr [orig_ptr_addr]
    stub[9] = 0xFF;
    stub[10] = 0x25;
    std::memcpy(stub + 11, &orig_ptr_addr, 4);

    // FF 25 [detour_ptr_addr] -> jmp dword ptr [detour_ptr_addr]
    stub[15] = 0xFF;
    stub[16] = 0x25;
    std::memcpy(stub + 17, &detour_ptr_addr, 4);
}

}  // namespace

bool HookSlab::InitializeOnce() {
    if (initialized_.load(std::memory_order_acquire)) {
        return true;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    if (initialized_.load(std::memory_order_acquire)) {
        return true;
    }

    auto* slots = new (std::nothrow) HookSlotMeta[kTotalSlots]();
    if (slots == nullptr) {
        return false;
    }

    auto* slab = static_cast<uint8_t*>(
        ::VirtualAlloc(nullptr, kSlabBytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (slab == nullptr) {
        delete[] slots;
        return false;
    }

    for (size_t i = 0; i < kTotalSlots; ++i) {
        EmitWxStub32(slab + i * kStubBytes, &slots[i]);
    }

    ::FlushInstructionCache(::GetCurrentProcess(), slab, kSlabBytes);

    DWORD old_prot = 0;
    if (::VirtualProtect(slab, kSlabBytes, PAGE_EXECUTE_READ, &old_prot) == FALSE) {
        ::VirtualFree(slab, 0, MEM_RELEASE);
        delete[] slots;
        return false;
    }

    slots_ = slots;
    exec_slab_ = slab;
    initialized_.store(true, std::memory_order_release);
    return true;
}

bool HookSlab::IsInitialized() const noexcept {
    return initialized_.load(std::memory_order_acquire);
}

const void* HookSlab::StubAddress(size_t slot_index) const noexcept {
    if (!initialized_.load(std::memory_order_acquire) || slot_index >= kTotalSlots) {
        return nullptr;
    }
    return exec_slab_ + slot_index * kStubBytes;
}

int32_t HookSlab::LeaseSlotLocked(HookOwnerState* owner, size_t& out_index) {
    if (owner == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    if (owner->slots_used >= kMaxSlotsPerPlugin || next_slot_ >= kTotalSlots) {
        return MOLO_ERR_OUT_OF_SLOTS;
    }
    out_index = next_slot_++;
    owner->slots_used += 1;
    slots_[out_index].leased = true;
    slots_[out_index].owner = owner;
    return MOLO_ERR_OK;
}

void HookSlab::DispatchMidChain(MidChain* chain, void* safetyhook_ctx_void) noexcept {
    auto& sctx = *static_cast<safetyhook::Context*>(safetyhook_ctx_void);

    // Copy slot pointers onto stack under brief shared lock (0 heap allocs on hot path!)
    HookSlotMeta* local_slots[64]{};
    size_t count = 0;
    ::AcquireSRWLockShared(&chain->lock);
    count = std::min<size_t>(chain->ordered_slots.size(), 64);
    for (size_t i = 0; i < count; ++i) {
        local_slots[i] = chain->ordered_slots[i];
    }
    ::ReleaseSRWLockShared(&chain->lock);

    for (size_t i = 0; i < count; ++i) {
        HookSlotMeta* slot = local_slots[i];
        const DWORD saved_err = ::GetLastError();

        // Fast <2ns passthrough when disabled or quarantined
        if (slot->active.load(std::memory_order_acquire) == 0) {
            ::SetLastError(saved_err);
            continue;
        }

        // Full ISO C++20 Dekker seq_cst protocol
        slot->in_flight.fetch_add(1, std::memory_order_seq_cst);
        if (slot->active.load(std::memory_order_seq_cst) == 0) {
            slot->in_flight.fetch_sub(1, std::memory_order_seq_cst);
            ::SetLastError(saved_err);
            continue;
        }

        bool ok = true;
        uint32_t seh_code = 0;
        {
            ScopedTlsFrame tls_frame(FrameKind::MidHook, slot);
            // CRITICAL (Spec v10 §3.4 / D2): restore saved_err STRICTLY BEFORE invoking plugin callback!
            ::SetLastError(saved_err);

            MoLoCpuContextX86 cpu{};
            cpu.struct_size = sizeof(MoLoCpuContextX86);
            cpu.eax = static_cast<uint32_t>(sctx.eax);
            cpu.ebx = static_cast<uint32_t>(sctx.ebx);
            cpu.ecx = static_cast<uint32_t>(sctx.ecx);
            cpu.edx = static_cast<uint32_t>(sctx.edx);
            cpu.esi = static_cast<uint32_t>(sctx.esi);
            cpu.edi = static_cast<uint32_t>(sctx.edi);
            cpu.ebp = static_cast<uint32_t>(sctx.ebp);
            cpu.esp = static_cast<uint32_t>(sctx.esp);
            cpu.eflags = static_cast<uint32_t>(sctx.eflags);
            cpu.eip = static_cast<uint32_t>(sctx.eip);
            const uintptr_t orig_eflags = sctx.eflags;

            const char* mod_id = (slot->owner != nullptr) ? slot->owner->plugin_id.c_str() : "plugin";
            ok = SehInvokeMidCallbackPod(slot->mid_cb, &cpu, slot->user_data, mod_id, &seh_code);
            if (ok) {
                sctx.eax = cpu.eax;
                sctx.ebx = cpu.ebx;
                sctx.ecx = cpu.ecx;
                sctx.edx = cpu.edx;
                sctx.esi = cpu.esi;
                sctx.edi = cpu.edi;
                sctx.ebp = cpu.ebp;
                // Mask writable eflags strictly to CF,PF,AF,ZF,SF,OF (0x08D5) - protect TF/DF/IF!
                sctx.eflags = (orig_eflags & ~static_cast<uintptr_t>(MOLO_WRITABLE_EFLAGS_MASK)) |
                              (static_cast<uintptr_t>(cpu.eflags) &
                               static_cast<uintptr_t>(MOLO_WRITABLE_EFLAGS_MASK));
            }
            // If !ok: sctx is completely untouched (register snapshot rollback!)
        }

        slot->in_flight.fetch_sub(1, std::memory_order_seq_cst);

        if (!ok && slot->owner != nullptr) {
            const uint32_t faults = slot->owner->fault_count.fetch_add(1, std::memory_order_acq_rel) + 1;
            if (faults >= 3) {
                const bool first_quarantine =
                    !slot->owner->quarantined.exchange(true, std::memory_order_acq_rel);
                slot->active.store(0, std::memory_order_seq_cst);
                if (first_quarantine) {
                    PushQuarantineEventLockFree(
                        slot->owner->plugin_id.c_str(), seh_code, "mid_hook_3_faults_quarantined");
                    if (slot->owner->on_quarantine) {
                        slot->owner->on_quarantine(
                            slot->owner->plugin_id, seh_code, "mid_hook_3_faults_quarantined");
                    }
                }
            }
        }
        // CRITICAL #4 fix: restore saved_err as the VERY LAST step on BOTH normal and __except/quarantine paths!
        ::SetLastError(saved_err);
    }
}

void HookSlab::PushQuarantineEventLockFree(
    const char* plugin_id,
    uint32_t seh_code,
    const char* detail) noexcept {
    const uint32_t idx = g_quarantine_ring.write_idx.fetch_add(1, std::memory_order_acq_rel) %
                         GlobalQuarantineRing::kCap;
    auto& s = g_quarantine_ring.slots[idx];
    s.ready.store(0, std::memory_order_release);
    s.seh_code = seh_code;
    std::memset(s.plugin_id, 0, sizeof(s.plugin_id));
    if (plugin_id != nullptr) {
        const size_t n = std::min<size_t>(std::strlen(plugin_id), sizeof(s.plugin_id) - 1);
        std::memcpy(s.plugin_id, plugin_id, n);
    }
    std::memset(s.detail, 0, sizeof(s.detail));
    if (detail != nullptr) {
        const size_t n = std::min<size_t>(std::strlen(detail), sizeof(s.detail) - 1);
        std::memcpy(s.detail, detail, n);
    }
    s.ready.store(1, std::memory_order_release);
}

std::vector<HookSlab::QuarantineEvent> HookSlab::DrainPendingQuarantineEvents() {
    std::vector<QuarantineEvent> out;
    for (size_t i = 0; i < GlobalQuarantineRing::kCap; ++i) {
        auto& s = g_quarantine_ring.slots[i];
        uint32_t expected = 1;
        if (s.ready.compare_exchange_strong(
                expected, 0, std::memory_order_acq_rel, std::memory_order_acquire)) {
            out.push_back(QuarantineEvent{std::string(s.plugin_id), s.seh_code, std::string(s.detail)});
        }
    }
    return out;
}

int32_t HookSlab::CreateMidHook(
    HookOwnerState* owner,
    uint32_t target_va32,
    MoLoMidHookFn callback,
    void* user_data,
    uint64_t* out_handle) {
    if (owner == nullptr || target_va32 == 0 || callback == nullptr || out_handle == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    // Calling hook_create_mid from inside ANY MidHook frame is forbidden (WOULD_DEADLOCK)
    if (WouldDeadlock(FrameKind::MidHook, nullptr)) {
        return MOLO_ERR_WOULD_DEADLOCK;
    }
    if (!InitializeOnce()) {
        return MOLO_ERR_UNSUPPORTED;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    size_t idx = 0;
    const int32_t lease_rc = LeaseSlotLocked(owner, idx);
    if (lease_rc != MOLO_ERR_OK) {
        return lease_rc;
    }

    auto rollback_lease = [&]() {
        slots_[idx].leased = false;
        slots_[idx].owner = nullptr;
        if (owner->slots_used > 0) {
            owner->slots_used -= 1;
        }
        if (next_slot_ == idx + 1) {
            next_slot_ = idx;
        }
    };

    MidChain* chain = nullptr;
    const auto it = mid_chains_.find(target_va32);
    if (it != mid_chains_.end()) {
        chain = it->second;
    } else {
        const size_t tramp_idx = g_mid_chain_next.fetch_add(1, std::memory_order_acq_rel);
        if (tramp_idx >= kMaxMidTargets) {
            rollback_lease();
            return MOLO_ERR_OUT_OF_SLOTS;
        }
        auto* created = new (std::nothrow) MidChain();
        if (created == nullptr) {
            rollback_lease();
            return MOLO_ERR_OUT_OF_SLOTS;
        }
        created->target_va32 = target_va32;
        g_mid_chain_slots[tramp_idx].store(created, std::memory_order_release);

        auto mh = safetyhook::MidHook::create(
            reinterpret_cast<void*>(static_cast<uintptr_t>(target_va32)),
            kMidTrampolines[tramp_idx]);
        if (!mh.has_value()) {
            g_mid_chain_slots[tramp_idx].store(nullptr, std::memory_order_release);
            delete created;
            rollback_lease();
            return MOLO_ERR_INVALID_ARG;
        }
        created->hook = std::move(*mh);
        mid_chains_.emplace(target_va32, created);
        chain = created;
    }

    const uint64_t h = next_handle_++;
    HookSlotMeta& meta = slots_[idx];
    meta.handle = h;
    meta.target_va32 = target_va32;
    meta.mid_cb = callback;
    meta.user_data = user_data;
    meta.is_inline_unsafe = false;
    meta.active.store(1, std::memory_order_release);
    handle_to_slot_.emplace(h, idx);

    ::AcquireSRWLockExclusive(&chain->lock);
    chain->ordered_slots.push_back(&meta);
    std::stable_sort(
        chain->ordered_slots.begin(), chain->ordered_slots.end(),
        [](const HookSlotMeta* a, const HookSlotMeta* b) {
            const int32_t pa = (a->owner != nullptr) ? a->owner->priority : 0;
            const int32_t pb = (b->owner != nullptr) ? b->owner->priority : 0;
            if (pa != pb) {
                return pa < pb;
            }
            const std::string& ia = (a->owner != nullptr) ? a->owner->plugin_id : std::string{};
            const std::string& ib = (b->owner != nullptr) ? b->owner->plugin_id : std::string{};
            return ia < ib;
        });
    ::ReleaseSRWLockExclusive(&chain->lock);

    *out_handle = h;
    return MOLO_ERR_OK;
}

int32_t HookSlab::CreateInlineHookUnsafe(
    HookOwnerState* owner,
    uint32_t target_va32,
    void* detour,
    void** out_original,
    uint64_t* out_handle) {
    if (owner == nullptr || target_va32 == 0 || detour == nullptr || out_original == nullptr ||
        out_handle == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    if (WouldDeadlock(FrameKind::MidHook, nullptr)) {
        return MOLO_ERR_WOULD_DEADLOCK;
    }
    if (!InitializeOnce()) {
        return MOLO_ERR_UNSUPPORTED;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    size_t idx = 0;
    const int32_t lease_rc = LeaseSlotLocked(owner, idx);
    if (lease_rc != MOLO_ERR_OK) {
        return lease_rc;
    }

    auto rollback_lease = [&]() {
        slots_[idx].leased = false;
        slots_[idx].owner = nullptr;
        if (owner->slots_used > 0) {
            owner->slots_used -= 1;
        }
        if (next_slot_ == idx + 1) {
            next_slot_ = idx;
        }
    };

    void* stub = exec_slab_ + idx * kStubBytes;
    auto created = safetyhook::InlineHook::create(
        reinterpret_cast<void*>(static_cast<uintptr_t>(target_va32)), stub,
        safetyhook::InlineHook::StartDisabled);
    if (!created.has_value()) {
        rollback_lease();
        return MOLO_ERR_INVALID_ARG;
    }

    HookSlotMeta& meta = slots_[idx];
    const uint64_t h = next_handle_++;
    meta.handle = h;
    meta.target_va32 = target_va32;
    meta.is_inline_unsafe = true;
    meta.orig = created->original<void*>();
    meta.detour = detour;
    *out_original = meta.orig;
    meta.active.store(1, std::memory_order_release);

    auto* heap_hook = new (std::nothrow) safetyhook::InlineHook(std::move(*created));
    if (heap_hook == nullptr || !heap_hook->enable().has_value()) {
        meta.active.store(0, std::memory_order_release);
        delete heap_hook;
        rollback_lease();
        return MOLO_ERR_INVALID_ARG;
    }

    inline_hooks_.push_back(heap_hook);
    handle_to_slot_.emplace(h, idx);
    *out_handle = h;
    return MOLO_ERR_OK;
}

int32_t HookSlab::EnableHook(HookOwnerState* owner, uint64_t handle, bool enable) {
    if (owner == nullptr || handle == 0) {
        return MOLO_ERR_INVALID_ARG;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    const auto it = handle_to_slot_.find(handle);
    if (it == handle_to_slot_.end()) {
        return MOLO_ERR_INVALID_ARG;
    }
    HookSlotMeta& meta = slots_[it->second];
    if (meta.owner != owner) {
        return MOLO_ERR_INVALID_ARG;
    }
    meta.active.store(enable ? 1U : 0U, std::memory_order_seq_cst);
    return MOLO_ERR_OK;
}

int32_t HookSlab::DestroyHook(HookOwnerState* owner, uint64_t handle) {
    if (owner == nullptr || handle == 0) {
        return MOLO_ERR_INVALID_ARG;
    }

    HookSlotMeta* slot_ptr = nullptr;
    bool is_inline_unsafe = false;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        const auto it = handle_to_slot_.find(handle);
        if (it == handle_to_slot_.end()) {
            return MOLO_ERR_INVALID_ARG;
        }
        HookSlotMeta& meta = slots_[it->second];
        if (meta.owner != owner) {
            return MOLO_ERR_INVALID_ARG;
        }
        // Any MidHook frame on the current thread MUST fail immediately with WOULD_DEADLOCK (prevents self & AB-BA deadlock!)
        if (WouldDeadlock(FrameKind::MidHook, &meta)) {
            return MOLO_ERR_WOULD_DEADLOCK;
        }
        slot_ptr = &meta;
        is_inline_unsafe = meta.is_inline_unsafe;
        meta.active.store(0, std::memory_order_seq_cst);
        handle_to_slot_.erase(it);

        // IMPORTANT #3 fix: prune destroyed mid-hook slot from chain->ordered_slots so 64+ churn never drops hooks!
        if (!is_inline_unsafe) {
            const auto cit = mid_chains_.find(meta.target_va32);
            if (cit != mid_chains_.end() && cit->second != nullptr) {
                MidChain* chain = cit->second;
                ::AcquireSRWLockExclusive(&chain->lock);
                chain->ordered_slots.erase(
                    std::remove(chain->ordered_slots.begin(), chain->ordered_slots.end(), &meta),
                    chain->ordered_slots.end());
                ::ReleaseSRWLockExclusive(&chain->lock);
            }
        }
    }

    // inline_unsafe is strictly disable-only (returns immediately); mid waits Dekker seq_cst in_flight == 0 outside lock!
    if (!is_inline_unsafe && slot_ptr != nullptr) {
        while (slot_ptr->in_flight.load(std::memory_order_seq_cst) != 0) {
            ::SwitchToThread();
        }
    }
    return MOLO_ERR_OK;
}

void HookSlab::QuarantineOwnerNonBlocking(HookOwnerState* owner) noexcept {
    if (owner == nullptr || slots_ == nullptr) {
        return;
    }
    owner->quarantined.store(true, std::memory_order_release);
    // Lock-free scan of immortal slots_ array -> strictly non-blocking (safe from __except!)
    for (size_t i = 0; i < kTotalSlots; ++i) {
        if (slots_[i].leased && slots_[i].owner == owner) {
            slots_[i].active.store(0, std::memory_order_seq_cst);
        }
    }
}

bool TickBudgetWatchdog::ShouldRunTick(
    const std::string& plugin_id,
    uint64_t now_qpc,
    uint64_t qpc_freq) const {
    std::lock_guard<std::mutex> lock(mutex_);
    const auto it = stats_.find(plugin_id);
    if (it == stats_.end() || !it->second.throttled_10hz || qpc_freq == 0) {
        return true;
    }
    // 10 Hz throttle = at least 100 ms between ticks
    const uint64_t elapsed_ms =
        (now_qpc >= it->second.last_run_qpc)
            ? ((now_qpc - it->second.last_run_qpc) * 1000ULL / qpc_freq)
            : 100ULL;
    return elapsed_ms >= 100ULL;
}

TickOutcome TickBudgetWatchdog::RecordTickDurationUs(
    const std::string& plugin_id,
    uint32_t budget_us,
    uint64_t duration_us,
    uint64_t now_qpc) {
    std::lock_guard<std::mutex> lock(mutex_);
    auto& st = stats_[plugin_id];
    st.last_run_qpc = now_qpc;

    TickOutcome out{};
    if (duration_us > budget_us) {
        out.over_budget = true;
        st.warn_count += 1;
    }
    if (duration_us > kThrottleThresholdUs) {
        st.over_2ms_streak += 1;
        if (!st.throttled_10hz && st.over_2ms_streak >= kThrottleStreakFrames) {
            st.throttled_10hz = true;
            out.became_throttled = true;
        }
    } else {
        st.over_2ms_streak = 0;
    }
    if (duration_us > kHangThresholdUs) {
        st.hang_count += 1;
        out.hang_detected = true;
    }
    return out;
}

bool TickBudgetWatchdog::IsThrottled(const std::string& plugin_id) const {
    std::lock_guard<std::mutex> lock(mutex_);
    const auto it = stats_.find(plugin_id);
    return it != stats_.end() && it->second.throttled_10hz;
}

uint64_t TickBudgetWatchdog::WarnCount(const std::string& plugin_id) const {
    std::lock_guard<std::mutex> lock(mutex_);
    const auto it = stats_.find(plugin_id);
    return it != stats_.end() ? it->second.warn_count : 0;
}

uint64_t TickBudgetWatchdog::HangCount(const std::string& plugin_id) const {
    std::lock_guard<std::mutex> lock(mutex_);
    const auto it = stats_.find(plugin_id);
    return it != stats_.end() ? it->second.hang_count : 0;
}

namespace {

bool SehInvokeTickCallbackPod(
    MoLoTickFn cb,
    double delta_sec,
    void* user_data,
    const char* module_id,
    uint32_t* out_seh_code) noexcept {
    uint32_t code = 0;
    uint64_t seq = 0;
    bool claimed = false;
    __try {
        cb(delta_sec, user_data);
        return true;
    } __except (MidHookSehFilterPod(GetExceptionInformation(), module_id, &code, &seq, &claimed)) {
        if (code == EXCEPTION_STACK_OVERFLOW) {
            if (_resetstkoflw() == 0) {
                ::TerminateProcess(::GetCurrentProcess(), code);
            }
        }
        if (claimed) {
            const CrashMailboxBinding* binding = GetGlobalCrashMailbox();
            if (binding != nullptr && binding->req_event != nullptr) {
                ::SetEvent(binding->req_event);
                (void)WaitForCrashDumpCompletion(binding, seq, 3000);
            }
        }
        if (out_seh_code != nullptr) {
            *out_seh_code = code;
        }
        return false;
    }
}

}  // namespace

int32_t TickRegistry::RegisterTick(
    HookOwnerState* owner,
    uint32_t budget_us,
    MoLoTickFn callback,
    void* user_data,
    uint64_t* out_handle) {
    if (owner == nullptr || callback == nullptr || out_handle == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    if (WouldDeadlock(FrameKind::Tick, nullptr)) {
        return MOLO_ERR_WOULD_DEADLOCK;
    }
    std::lock_guard<std::mutex> lock(mutex_);
    const size_t idx = slot_count_.load(std::memory_order_relaxed);
    if (idx >= kMaxTickSlots) {
        return MOLO_ERR_OUT_OF_SLOTS;
    }
    auto* slot = new (std::nothrow) TickSlot();
    if (slot == nullptr) {
        return MOLO_ERR_OUT_OF_SLOTS;
    }
    const uint64_t h = next_handle_++;
    slot->owner = owner;
    slot->budget_us = std::min<uint32_t>(budget_us, 1000U);
    slot->callback = callback;
    slot->user_data = user_data;
    slot->handle = h;
    slot->active.store(true, std::memory_order_release);
    slot_table_[idx] = slot;
    slot_count_.store(idx + 1, std::memory_order_release);
    handle_to_slot_.emplace(h, slot);
    *out_handle = h;
    return MOLO_ERR_OK;
}

int32_t TickRegistry::UnregisterTick(HookOwnerState* owner, uint64_t handle) {
    if (owner == nullptr || handle == 0) {
        return MOLO_ERR_INVALID_ARG;
    }
    TickSlot* target = nullptr;
    {
        std::lock_guard<std::mutex> lock(mutex_);
        const auto it = handle_to_slot_.find(handle);
        if (it == handle_to_slot_.end() || it->second->owner != owner) {
            return MOLO_ERR_INVALID_ARG;
        }
        if (WouldDeadlock(FrameKind::Tick, it->second)) {
            return MOLO_ERR_WOULD_DEADLOCK;
        }
        target = it->second;
        target->active.store(false, std::memory_order_seq_cst);
        handle_to_slot_.erase(it);
    }
    while (target->in_flight.load(std::memory_order_seq_cst) != 0) {
        ::SwitchToThread();
    }
    return MOLO_ERR_OK;
}

void TickRegistry::DispatchAll(
    double delta_sec,
    TickBudgetWatchdog& watchdog,
    const BudgetEventFn& on_budget_event) {
    const size_t count = slot_count_.load(std::memory_order_acquire);
    LARGE_INTEGER freq{};
    ::QueryPerformanceFrequency(&freq);
    const uint64_t qpc_freq = static_cast<uint64_t>(freq.QuadPart);

    for (size_t i = 0; i < count; ++i) {
        TickSlot* slot = slot_table_[i];
        if (slot == nullptr || !slot->active.load(std::memory_order_acquire)) {
            continue;
        }
        slot->in_flight.fetch_add(1, std::memory_order_seq_cst);
        if (!slot->active.load(std::memory_order_seq_cst)) {
            slot->in_flight.fetch_sub(1, std::memory_order_seq_cst);
            continue;
        }

        LARGE_INTEGER t0{};
        ::QueryPerformanceCounter(&t0);
        const std::string& pid = slot->owner->plugin_id;
        if (!watchdog.ShouldRunTick(pid, static_cast<uint64_t>(t0.QuadPart), qpc_freq)) {
            slot->in_flight.fetch_sub(1, std::memory_order_seq_cst);
            continue;
        }

        uint32_t seh_code = 0;
        bool ok = true;
        {
            ScopedTlsFrame tls_frame(FrameKind::Tick, slot);
            ok = SehInvokeTickCallbackPod(slot->callback, delta_sec, slot->user_data, pid.c_str(), &seh_code);
        }

        LARGE_INTEGER t1{};
        ::QueryPerformanceCounter(&t1);
        const uint64_t dur_us =
            (qpc_freq > 0 && t1.QuadPart >= t0.QuadPart)
                ? static_cast<uint64_t>(t1.QuadPart - t0.QuadPart) * 1000000ULL / qpc_freq
                : 0ULL;

        slot->in_flight.fetch_sub(1, std::memory_order_seq_cst);

        if (!ok) {
            const uint32_t faults = slot->owner->fault_count.fetch_add(1, std::memory_order_acq_rel) + 1;
            if (faults >= 3) {
                const bool first = !slot->owner->quarantined.exchange(true, std::memory_order_acq_rel);
                slot->active.store(false, std::memory_order_seq_cst);
                if (first && slot->owner->on_quarantine) {
                    slot->owner->on_quarantine(pid, seh_code, "tick_3_faults_quarantined");
                }
            }
            continue;
        }

        const TickOutcome out = watchdog.RecordTickDurationUs(
            pid, slot->budget_us, dur_us, static_cast<uint64_t>(t1.QuadPart));
        if (out.became_throttled && on_budget_event) {
            on_budget_event(pid, "budget_exceeded", "tick exceeded 2000us for 60 consecutive frames");
        }
        if (out.hang_detected && on_budget_event) {
            on_budget_event(pid, "budget_exceeded", "tick hang > 500ms detected");
        }
    }
}

void TickRegistry::QuarantineOwnerNonBlocking(HookOwnerState* owner) noexcept {
    if (owner == nullptr) {
        return;
    }
    owner->quarantined.store(true, std::memory_order_release);
    const size_t count = slot_count_.load(std::memory_order_acquire);
    for (size_t i = 0; i < count; ++i) {
        TickSlot* slot = slot_table_[i];
        if (slot != nullptr && slot->owner == owner) {
            slot->active.store(false, std::memory_order_seq_cst);
        }
    }
}

}  // namespace molo::sdk
