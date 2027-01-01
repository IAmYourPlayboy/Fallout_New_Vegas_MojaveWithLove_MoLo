#pragma once

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <deque>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "molo/ipc_framing.hpp"
#include "molo/module.hpp"
#include "molo/win32_raii.hpp"

namespace molo::ipc {

/// Non-blocking Named Pipe client with a unified background `WriteLoop` owning BOTH:
/// - 3 bounded priority IPC outbound queues (`Ctrl(128)`, `Plugin(128)`, `Log(256)`), and
/// - asynchronous `molo-core.log` disk writes (survives pipe disconnects without stalling callers).
class NamedPipeClient final : public IIpcClient {
public:
    static constexpr size_t kCtrlQueueCap = 128;
    static constexpr size_t kPluginQueueCap = 128;
    static constexpr size_t kLogQueueCap = 256;
    static constexpr size_t kDiskLogQueueCap = 512;

    NamedPipeClient();
    ~NamedPipeClient() override;

    /// Configures the local `molo-core.log` path owned by `WriteLoop` and ensures `WriteLoop` runs.
    void ConfigureLogFile(std::wstring log_file_path);

    /// Non-blocking enqueue of a preformatted log line to `molo-core.log`.
    void EnqueueLogLine(std::string line);

    bool Connect(std::string_view pipe_name_utf8, uint32_t timeout_ms = 5000);
    void Disconnect();

    /// Initiates bounded graceful drain (`max_drain_ms`, default 200 ms) strictly OUTSIDE `DllMain`:
    /// ignores `Plugin` and `Log` queues, caps `WriteExact` timeout by remaining drain budget,
    /// and emits `shutdown_frame_json` once as the final frame before stopping `WriteLoop`.
    void BeginGracefulShutdown(
        uint32_t max_drain_ms = 200,
        std::string_view shutdown_frame_json = {});

    bool SendJson(std::string_view json_utf8) override;
    bool SendPluginJson(std::string_view json_utf8) override;
    bool SendJsonWithPriority(OutPriority priority, std::string_view json_utf8);
    bool IsConnected() const noexcept override;
    IpcRouter& Router() override;

private:
    void EnsureWriterStartedLocked();
    void ReadLoop();
    void WorkerLoop();
    void WriteLoop();
    bool ReadExact(uint8_t* dest, size_t count);
    bool WriteExact(const uint8_t* data, size_t count, DWORD timeout_ms);

    UniqueHandle pipe_;
    UniqueHandle stop_event_;
    UniqueHandle shutdown_event_;
    UniqueHandle read_event_;
    UniqueHandle write_event_;

    std::atomic<bool> connected_{false};
    std::atomic<bool> writer_stop_{false};
    std::atomic<bool> pending_shutdown_{false};

    std::mutex queue_mutex_;
    std::condition_variable queue_cv_;
    std::deque<std::vector<uint8_t>> ctrl_queue_;
    std::deque<std::vector<uint8_t>> plugin_queue_;
    std::deque<std::vector<uint8_t>> log_queue_;
    std::deque<std::string> disk_log_queue_;
    std::wstring log_file_path_;
    bool log_file_dirty_ = false;
    std::vector<uint8_t> final_shutdown_frame_;
    std::chrono::steady_clock::time_point shutdown_deadline_{};

    IpcRouter router_;
    std::mutex worker_mu_;
    std::condition_variable worker_cv_;
    std::atomic<bool> worker_stop_{false};
    std::thread reader_thread_;
    std::thread worker_thread_;
    std::thread writer_thread_;
};

}  // namespace molo::ipc
