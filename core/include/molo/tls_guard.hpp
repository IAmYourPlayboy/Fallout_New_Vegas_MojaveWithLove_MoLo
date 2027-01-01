#pragma once

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <atomic>
#include <cstdint>

namespace molo {

enum class FrameKind : uint8_t {
    MidHook = 1,
    Ipc = 2,
    Tick = 3,
};

struct TlsFrameNode {
    TlsFrameNode* prev = nullptr;
    FrameKind kind = FrameKind::Ipc;
    const void* slot_ptr = nullptr;
};

inline std::atomic<DWORD> g_hook_frame_tls_slot{TLS_OUT_OF_INDEXES};

inline DWORD InitHookFrameTlsSlot() noexcept {
    DWORD slot = g_hook_frame_tls_slot.load(std::memory_order_acquire);
    if (slot != TLS_OUT_OF_INDEXES) {
        return slot;
    }
    const DWORD saved_err = ::GetLastError();
    const DWORD allocated = ::TlsAlloc();
    if (allocated == TLS_OUT_OF_INDEXES) {
        ::SetLastError(saved_err);
        return TLS_OUT_OF_INDEXES;
    }
    DWORD expected = TLS_OUT_OF_INDEXES;
    if (!g_hook_frame_tls_slot.compare_exchange_strong(
            expected, allocated, std::memory_order_acq_rel, std::memory_order_acquire)) {
        ::TlsFree(allocated);
        ::SetLastError(saved_err);
        return expected;
    }
    ::SetLastError(saved_err);
    return allocated;
}

inline DWORD GetHookFrameTlsSlot() noexcept {
    return InitHookFrameTlsSlot();
}

/// Stack-allocated intrusive TLS frame guard for deadlock detection across MidHook / IPC / Tick.
/// Preserves Win32 LastError across both constructor and destructor.
class ScopedTlsFrame final {
public:
    ScopedTlsFrame(FrameKind kind, const void* slot_ptr) noexcept
        : slot_(GetHookFrameTlsSlot()) {
        node_.kind = kind;
        node_.slot_ptr = slot_ptr;
        if (slot_ == TLS_OUT_OF_INDEXES) {
            return;
        }
        const DWORD saved_err = ::GetLastError();
        node_.prev = static_cast<TlsFrameNode*>(::TlsGetValue(slot_));
        ::TlsSetValue(slot_, &node_);
        ::SetLastError(saved_err);
        active_ = true;
    }

    ~ScopedTlsFrame() noexcept {
        if (!active_ || slot_ == TLS_OUT_OF_INDEXES) {
            return;
        }
        const DWORD saved_err = ::GetLastError();
        ::TlsSetValue(slot_, node_.prev);
        ::SetLastError(saved_err);
    }

    ScopedTlsFrame(const ScopedTlsFrame&) = delete;
    ScopedTlsFrame& operator=(const ScopedTlsFrame&) = delete;

private:
    DWORD slot_ = TLS_OUT_OF_INDEXES;
    TlsFrameNode node_{};
    bool active_ = false;
};

/// Returns true if the current thread is inside ANY MidHook frame, OR inside a matching
/// (op_kind, slot_ptr) frame. Calling a blocking unregister/remove from such a frame would deadlock.
inline bool WouldDeadlock(FrameKind op_kind, const void* slot_ptr) noexcept {
    const DWORD slot = g_hook_frame_tls_slot.load(std::memory_order_acquire);
    if (slot == TLS_OUT_OF_INDEXES) {
        return false;
    }
    const DWORD saved_err = ::GetLastError();
    const auto* cur = static_cast<const TlsFrameNode*>(::TlsGetValue(slot));
    ::SetLastError(saved_err);

    while (cur != nullptr) {
        if (cur->kind == FrameKind::MidHook) {
            return true;
        }
        if (cur->kind == op_kind && cur->slot_ptr == slot_ptr) {
            return true;
        }
        cur = cur->prev;
    }
    return false;
}

}  // namespace molo
