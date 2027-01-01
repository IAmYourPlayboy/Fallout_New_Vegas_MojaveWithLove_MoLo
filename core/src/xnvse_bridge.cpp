#include "molo/xnvse_bridge.hpp"

#include <algorithm>
#include <cstring>

namespace molo::xnvse {

namespace {

bool SehCallCapListenerPod(
    MoLoCapabilityFn fn,
    MoLoBool xnvse_active,
    MoLoBool main_loop_tick,
    void* ud) noexcept {
    __try {
        fn(xnvse_active, main_loop_tick, ud);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

bool SehCallMainTaskPod(MoLoMainThreadTaskFn fn, void* ud) noexcept {
    __try {
        fn(ud);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
}

std::string ExtractSavePathUtf8(const void* data, uint32_t data_len) {
    if (data == nullptr || data_len == 0) {
        return {};
    }
    const char* raw = static_cast<const char*>(data);
    const size_t max_len = std::min<size_t>(data_len, 512U);
    size_t len = 0;
    while (len < max_len && raw[len] != '\0') {
        ++len;
    }
    return std::string(raw, len);
}

}  // namespace

XnvseBridgeState& XnvseBridgeState::Global() {
    static XnvseBridgeState* instance = new XnvseBridgeState();
    return *instance;
}

void XnvseBridgeState::ResetForTest() {
    phase2_ready_.store(false, std::memory_order_release);
    xnvse_installed_.store(false, std::memory_order_release);
    xnvse_active_.store(false, std::memory_order_release);
    main_loop_tick_.store(false, std::memory_order_release);
    nvse_version_.store(0, std::memory_order_release);
    plugin_handle_.store(0, std::memory_order_release);
    query_fn_.store(nullptr, std::memory_order_release);
    last_tick_qpc_.store(0, std::memory_order_release);
    {
        std::lock_guard<std::mutex> lock(cb_mu_);
        callbacks_ = XnvseRuntimeCallbacks{};
    }
    {
        std::lock_guard<std::mutex> lock(cap_mu_);
        cap_listeners_.clear();
    }
    {
        std::lock_guard<std::mutex> lock(task_mu_);
        main_tasks_.clear();
    }
}

void XnvseBridgeState::BindCallbacks(XnvseRuntimeCallbacks cbs) {
    std::lock_guard<std::mutex> lock(cb_mu_);
    callbacks_ = std::move(cbs);
}

void XnvseBridgeState::SetPhase2Ready(bool ready) noexcept {
    phase2_ready_.store(ready, std::memory_order_release);
}

void XnvseBridgeState::SetXnvseInstalled(bool installed) noexcept {
    xnvse_installed_.store(installed, std::memory_order_release);
}

void XnvseBridgeState::OnShimRegistered(
    uint32_t nvse_version,
    uint32_t plugin_handle,
    XnvseQueryInterfaceFn query_fn) {
    nvse_version_.store(nvse_version, std::memory_order_release);
    plugin_handle_.store(plugin_handle, std::memory_order_release);
    query_fn_.store(query_fn, std::memory_order_release);
    xnvse_installed_.store(true, std::memory_order_release);
    // CRITICAL (Spec v10 §4 / F3): main_loop_tick MUST remain false until first kMessage_MainGameLoop!
    const bool first = !xnvse_active_.exchange(true, std::memory_order_acq_rel);
    if (first) {
        NotifyCapabilityListeners(true, main_loop_tick_.load(std::memory_order_acquire));
        std::function<void(std::string_view, bool, bool)> cb;
        {
            std::lock_guard<std::mutex> lock(cb_mu_);
            cb = callbacks_.on_capabilities_changed;
        }
        if (cb) {
            cb("xnvse_loaded", true, main_loop_tick_.load(std::memory_order_acquire));
        }
    }
}

void XnvseBridgeState::OnShimMessage(uint32_t msg_type, const void* data, uint32_t data_len) {
    if (msg_type == kMessage_ExitGame) {
        std::function<void()> cb;
        {
            std::lock_guard<std::mutex> lock(cb_mu_);
            cb = callbacks_.on_exit_game;
        }
        if (cb) {
            cb();
        }
        return;
    }

    if (msg_type == kMessage_SaveGame || msg_type == kMessage_PostLoadGame) {
        const std::string path_utf8 = ExtractSavePathUtf8(data, data_len);
        std::function<void(std::string_view, std::string_view)> cb;
        {
            std::lock_guard<std::mutex> lock(cb_mu_);
            cb = callbacks_.on_save_event;
        }
        if (cb) {
            cb(msg_type == kMessage_SaveGame ? "saved" : "loaded", path_utf8);
        }
        return;
    }

    if (msg_type == kMessage_MainGameLoop) {
        if (!phase2_ready_.load(std::memory_order_acquire)) {
            return;
        }
        const bool first_tick = !main_loop_tick_.exchange(true, std::memory_order_acq_rel);
        if (first_tick) {
            NotifyCapabilityListeners(xnvse_active_.load(std::memory_order_acquire), true);
            std::function<void(std::string_view, bool, bool)> cb;
            {
                std::lock_guard<std::mutex> lock(cb_mu_);
                cb = callbacks_.on_capabilities_changed;
            }
            if (cb) {
                cb("main_loop_observed", xnvse_active_.load(std::memory_order_acquire), true);
            }
        }

        LARGE_INTEGER now{}, freq{};
        ::QueryPerformanceCounter(&now);
        ::QueryPerformanceFrequency(&freq);
        const uint64_t prev_qpc =
            last_tick_qpc_.exchange(static_cast<uint64_t>(now.QuadPart), std::memory_order_acq_rel);
        double delta_sec = 0.0166667;
        if (prev_qpc != 0 && freq.QuadPart > 0 && static_cast<uint64_t>(now.QuadPart) >= prev_qpc) {
            delta_sec =
                static_cast<double>(static_cast<uint64_t>(now.QuadPart) - prev_qpc) /
                static_cast<double>(freq.QuadPart);
        }

        std::function<void()> drain_ipc;
        sdk::TickRegistry::BudgetEventFn budget_cb;
        {
            std::lock_guard<std::mutex> lock(cb_mu_);
            drain_ipc = callbacks_.on_drain_game_tick_ipc;
            budget_cb = callbacks_.on_budget_event;
        }
        if (drain_ipc) {
            drain_ipc();
        }
        DrainMainThreadTasks();
        tick_registry_.DispatchAll(delta_sec, watchdog_, budget_cb);
    }
}

const void* XnvseBridgeState::QueryXnvseInterface(uint32_t iface_id) const noexcept {
    auto fn = query_fn_.load(std::memory_order_acquire);
    if (fn == nullptr) {
        return nullptr;
    }
    return fn(iface_id);
}

int32_t XnvseBridgeState::RegisterCapabilityListener(
    sdk::HookOwnerState* owner,
    MoLoCapabilityFn fn,
    void* user_data,
    uint64_t* out_handle) {
    if (owner == nullptr || fn == nullptr || out_handle == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    std::lock_guard<std::mutex> lock(cap_mu_);
    const uint64_t h = next_cap_handle_++;
    cap_listeners_.push_back(CapabilityListenerEntry{h, owner, fn, user_data});
    *out_handle = h;
    return MOLO_ERR_OK;
}

int32_t XnvseBridgeState::ScheduleMainThreadTask(
    sdk::HookOwnerState* owner,
    MoLoMainThreadTaskFn fn,
    void* user_data) {
    if (owner == nullptr || fn == nullptr) {
        return MOLO_ERR_INVALID_ARG;
    }
    if (!main_loop_tick_.load(std::memory_order_acquire)) {
        return MOLO_ERR_UNSUPPORTED;
    }
    std::lock_guard<std::mutex> lock(task_mu_);
    if (main_tasks_.size() >= 256) {
        return MOLO_ERR_OUT_OF_SLOTS;
    }
    main_tasks_.push_back(MainThreadTask{owner, fn, user_data});
    return MOLO_ERR_OK;
}

void XnvseBridgeState::NotifyCapabilityListeners(bool xnvse_active, bool main_loop_tick) {
    std::vector<CapabilityListenerEntry> snap;
    {
        std::lock_guard<std::mutex> lock(cap_mu_);
        snap = cap_listeners_;
    }
    for (const auto& entry : snap) {
        if (entry.owner != nullptr && entry.owner->quarantined.load(std::memory_order_acquire)) {
            continue;
        }
        (void)SehCallCapListenerPod(
            entry.fn, xnvse_active ? MOLO_TRUE : MOLO_FALSE,
            main_loop_tick ? MOLO_TRUE : MOLO_FALSE, entry.user_data);
    }
}

void XnvseBridgeState::DrainMainThreadTasks() {
    std::deque<MainThreadTask> batch;
    {
        std::lock_guard<std::mutex> lock(task_mu_);
        batch.swap(main_tasks_);
    }
    for (const auto& task : batch) {
        if (task.owner != nullptr && task.owner->quarantined.load(std::memory_order_acquire)) {
            continue;
        }
        const bool ok = SehCallMainTaskPod(task.fn, task.user_data);
        if (!ok && task.owner != nullptr) {
            const uint32_t faults =
                task.owner->fault_count.fetch_add(1, std::memory_order_acq_rel) + 1;
            if (faults >= 3) {
                const bool first = !task.owner->quarantined.exchange(true, std::memory_order_acq_rel);
                if (first && task.owner->on_quarantine) {
                    task.owner->on_quarantine(
                        task.owner->plugin_id, EXCEPTION_ACCESS_VIOLATION,
                        "main_thread_task_3_faults_quarantined");
                }
            }
        }
    }
}

}  // namespace molo::xnvse

extern "C" {

__declspec(dllexport) void __cdecl MoLo_RegisterXnvseInterface(
    uint32_t nvse_version,
    uint32_t plugin_handle,
    molo::xnvse::XnvseQueryInterfaceFn query_fn) {
    molo::xnvse::XnvseBridgeState::Global().OnShimRegistered(
        nvse_version, plugin_handle, query_fn);
}

__declspec(dllexport) void __cdecl MoLo_OnXnvseMessage(
    uint32_t msg_type,
    const void* data,
    uint32_t data_len) {
    molo::xnvse::XnvseBridgeState::Global().OnShimMessage(msg_type, data, data_len);
}

}
