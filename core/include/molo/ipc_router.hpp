#pragma once

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <deque>
#include <functional>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <unordered_map>

namespace molo {

inline constexpr int32_t kMoLoErrOk = 0;
inline constexpr int32_t kMoLoErrInvalidArg = -1;
inline constexpr int32_t kMoLoErrWouldDeadlock = -5;
inline constexpr int32_t kMoLoErrQueueFull = -6;

enum class IpcDispatchLane : uint8_t {
    Worker = 0,
    GameTick = 1,
};

/// Race-free IPC message router replacing the UAF-prone single `SetMessageHandler` callback.
/// Uses seq_cst Dekker (`active` + `in_flight`) and intrusive TLS frame guards so
/// `UnregisterHandler` either returns `kMoLoErrWouldDeadlock` immediately or guarantees
/// zero callbacks remain in-flight upon return.
class IpcRouter final {
public:
    static constexpr size_t kWorkerQueueCap = 256;
    static constexpr size_t kGameTickQueueCap = 64;

    using HandlerFn = std::function<void(std::string_view raw_json)>;

    IpcRouter() = default;
    ~IpcRouter() = default;

    IpcRouter(const IpcRouter&) = delete;
    IpcRouter& operator=(const IpcRouter&) = delete;

    /// Registers an IPC handler owned by `owner_id`. Returns non-zero handle on success, 0 on error.
    uint64_t RegisterHandler(
        std::string_view owner_id,
        std::string_view msg_type,
        std::string_view sub_type,
        IpcDispatchLane lane,
        HandlerFn fn);

    /// Synchronously unregisters `handle` after verifying ownership and TLS deadlock safety.
    int32_t UnregisterHandler(std::string_view owner_id, uint64_t handle);

    /// Unregisters all handlers belonging to `owner_id` (skipping any that would self-deadlock).
    void UnregisterAllForOwner(std::string_view owner_id);

    /// Routes an incoming JSON frame to matching Worker handlers (immediately) and GameTick queue.
    void DispatchIncoming(std::string_view raw_json);

    /// Enqueues a raw frame into the bounded worker queue (cap 256) for deferred worker dispatch.
    bool EnqueueWorker(std::string raw_json);

    /// Drains up to `max_items` from the bounded worker queue into `DispatchIncoming`.
    size_t DrainWorkerQueue(size_t max_items = kWorkerQueueCap);

    /// Drains queued GameTick handlers up to `budget_us` microseconds (QPC); remainder stays queued.
    size_t DrainGameTickQueue(uint32_t budget_us = 250);

    size_t GameTickQueueSize() const;
    size_t WorkerQueueSize() const;
    size_t ActiveHandlerCount() const;

private:
    struct HandlerSlot {
        uint64_t handle = 0;
        std::string owner_id;
        std::string msg_type;
        std::string sub_type;
        IpcDispatchLane lane = IpcDispatchLane::Worker;
        HandlerFn fn;
        std::atomic<bool> active{true};
        std::atomic<uint32_t> in_flight{0};
    };

    struct QueuedGameTickItem {
        std::shared_ptr<HandlerSlot> slot;
        std::string raw_json;
    };

    static void InvokeSlot(const std::shared_ptr<HandlerSlot>& slot, std::string_view raw_json);

    mutable std::mutex slots_mutex_;
    uint64_t next_handle_ = 1;
    std::unordered_map<uint64_t, std::shared_ptr<HandlerSlot>> slots_;

    mutable std::mutex queue_mutex_;
    std::deque<std::string> worker_queue_;
    std::deque<QueuedGameTickItem> game_tick_queue_;
};

}  // namespace molo
