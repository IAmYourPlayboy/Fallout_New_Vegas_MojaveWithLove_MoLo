#include "molo/ipc_router.hpp"

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>

#include <vector>

#include "molo/ipc_framing.hpp"
#include "molo/tls_guard.hpp"

namespace molo {

uint64_t IpcRouter::RegisterHandler(
    std::string_view owner_id,
    std::string_view msg_type,
    std::string_view sub_type,
    IpcDispatchLane lane,
    HandlerFn fn) {
    if (owner_id.empty() || !fn) {
        return 0;
    }
    auto slot = std::make_shared<HandlerSlot>();
    slot->owner_id.assign(owner_id);
    slot->msg_type.assign(msg_type);
    slot->sub_type.assign(sub_type);
    slot->lane = lane;
    slot->fn = std::move(fn);

    std::lock_guard<std::mutex> lock(slots_mutex_);
    const uint64_t h = next_handle_++;
    slot->handle = h;
    slots_.emplace(h, std::move(slot));
    return h;
}

int32_t IpcRouter::UnregisterHandler(std::string_view owner_id, uint64_t handle) {
    if (owner_id.empty() || handle == 0) {
        return kMoLoErrInvalidArg;
    }

    std::shared_ptr<HandlerSlot> slot;
    {
        std::lock_guard<std::mutex> lock(slots_mutex_);
        const auto it = slots_.find(handle);
        if (it == slots_.end() || it->second->owner_id != owner_id) {
            return kMoLoErrInvalidArg;
        }
        if (WouldDeadlock(FrameKind::Ipc, it->second.get())) {
            return kMoLoErrWouldDeadlock;
        }
        slot = it->second;
        slot->active.store(false, std::memory_order_seq_cst);
        slots_.erase(it);
    }

    // Outside lock: wait for all in-flight invocations of this slot to finish (Dekker seq_cst).
    while (slot->in_flight.load(std::memory_order_seq_cst) != 0) {
        ::SwitchToThread();
    }
    return kMoLoErrOk;
}

void IpcRouter::UnregisterAllForOwner(std::string_view owner_id) {
    std::vector<uint64_t> handles;
    {
        std::lock_guard<std::mutex> lock(slots_mutex_);
        for (const auto& [h, slot] : slots_) {
            if (slot->owner_id == owner_id) {
                handles.push_back(h);
            }
        }
    }
    for (const uint64_t h : handles) {
        (void)UnregisterHandler(owner_id, h);
    }
}

void IpcRouter::InvokeSlot(const std::shared_ptr<HandlerSlot>& slot, std::string_view raw_json) {
    if (!slot) {
        return;
    }
    // Dekker protocol: announce in_flight BEFORE observing active (both seq_cst).
    slot->in_flight.fetch_add(1, std::memory_order_seq_cst);
    if (slot->active.load(std::memory_order_seq_cst)) {
        ScopedTlsFrame frame(FrameKind::Ipc, slot.get());
        slot->fn(raw_json);
    }
    slot->in_flight.fetch_sub(1, std::memory_order_seq_cst);
}

void IpcRouter::DispatchIncoming(std::string_view raw_json) {
    const auto parsed = ipc::SafeParseJson(raw_json);
    if (!parsed.has_value() || !parsed->is_object()) {
        return;
    }
    const nlohmann::json& doc = *parsed;
    const auto type_it = doc.find("type");
    if (type_it == doc.end() || !type_it->is_string()) {
        return;
    }
    const std::string msg_type = type_it->get<std::string>();

    std::string plugin_id;
    std::string sub_type;
    const auto payload_it = doc.find("payload");
    if (payload_it != doc.end() && payload_it->is_object()) {
        const auto pid_it = payload_it->find("plugin_id");
        if (pid_it != payload_it->end() && pid_it->is_string()) {
            plugin_id = pid_it->get<std::string>();
        }
        const auto sub_it = payload_it->find("sub_type");
        if (sub_it != payload_it->end() && sub_it->is_string()) {
            sub_type = sub_it->get<std::string>();
        }
    }

    std::vector<std::shared_ptr<HandlerSlot>> worker_targets;
    std::vector<std::shared_ptr<HandlerSlot>> tick_targets;
    {
        std::lock_guard<std::mutex> lock(slots_mutex_);
        for (const auto& [_, slot] : slots_) {
            if (!slot->active.load(std::memory_order_acquire)) {
                continue;
            }
            if (!slot->msg_type.empty() && slot->msg_type != msg_type) {
                continue;
            }
            if (slot->msg_type == "plugin.msg" && plugin_id != slot->owner_id) {
                continue;
            }
            if (!slot->sub_type.empty() && sub_type != slot->sub_type) {
                continue;
            }
            if (slot->lane == IpcDispatchLane::Worker) {
                worker_targets.push_back(slot);
            } else {
                tick_targets.push_back(slot);
            }
        }
    }

    if (!tick_targets.empty()) {
        std::lock_guard<std::mutex> qlock(queue_mutex_);
        for (auto& slot : tick_targets) {
            if (game_tick_queue_.size() >= kGameTickQueueCap) {
                break;
            }
            game_tick_queue_.push_back(QueuedGameTickItem{std::move(slot), std::string(raw_json)});
        }
    }

    for (const auto& slot : worker_targets) {
        InvokeSlot(slot, raw_json);
    }
}

bool IpcRouter::EnqueueWorker(std::string raw_json) {
    std::lock_guard<std::mutex> qlock(queue_mutex_);
    if (worker_queue_.size() >= kWorkerQueueCap) {
        return false;
    }
    worker_queue_.push_back(std::move(raw_json));
    return true;
}

size_t IpcRouter::DrainWorkerQueue(size_t max_items) {
    size_t processed = 0;
    while (processed < max_items) {
        std::string next;
        {
            std::lock_guard<std::mutex> qlock(queue_mutex_);
            if (worker_queue_.empty()) {
                break;
            }
            next = std::move(worker_queue_.front());
            worker_queue_.pop_front();
        }
        DispatchIncoming(next);
        ++processed;
    }
    return processed;
}

size_t IpcRouter::DrainGameTickQueue(uint32_t budget_us) {
    LARGE_INTEGER freq{};
    LARGE_INTEGER start{};
    ::QueryPerformanceFrequency(&freq);
    ::QueryPerformanceCounter(&start);

    size_t processed = 0;
    for (;;) {
        QueuedGameTickItem item;
        {
            std::lock_guard<std::mutex> qlock(queue_mutex_);
            if (game_tick_queue_.empty()) {
                break;
            }
            item = std::move(game_tick_queue_.front());
            game_tick_queue_.pop_front();
        }
        InvokeSlot(item.slot, item.raw_json);
        ++processed;

        if (freq.QuadPart > 0) {
            LARGE_INTEGER now{};
            ::QueryPerformanceCounter(&now);
            const uint64_t elapsed_us =
                static_cast<uint64_t>(now.QuadPart - start.QuadPart) * 1000000ULL /
                static_cast<uint64_t>(freq.QuadPart);
            if (elapsed_us >= budget_us) {
                break;
            }
        }
    }
    return processed;
}

size_t IpcRouter::GameTickQueueSize() const {
    std::lock_guard<std::mutex> qlock(queue_mutex_);
    return game_tick_queue_.size();
}

size_t IpcRouter::WorkerQueueSize() const {
    std::lock_guard<std::mutex> qlock(queue_mutex_);
    return worker_queue_.size();
}

size_t IpcRouter::ActiveHandlerCount() const {
    std::lock_guard<std::mutex> lock(slots_mutex_);
    return slots_.size();
}

}  // namespace molo
