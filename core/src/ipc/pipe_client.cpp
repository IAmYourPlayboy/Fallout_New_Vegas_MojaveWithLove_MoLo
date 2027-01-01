#include "molo/pipe_client.hpp"

#include <array>
#include <chrono>
#include <filesystem>
#include <fstream>
#include <vector>

#include "molo/ipc_framing.hpp"

namespace molo::ipc {

NamedPipeClient::NamedPipeClient()
    : stop_event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)),
      shutdown_event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)),
      read_event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)),
      write_event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)) {}

NamedPipeClient::~NamedPipeClient() {
    Disconnect();
}

void NamedPipeClient::EnsureWriterStartedLocked() {
    if (!writer_thread_.joinable() && !writer_stop_.load(std::memory_order_acquire)) {
        writer_thread_ = std::thread(&NamedPipeClient::WriteLoop, this);
    }
}

void NamedPipeClient::ConfigureLogFile(std::wstring log_file_path) {
    std::lock_guard<std::mutex> lock(queue_mutex_);
    log_file_path_ = std::move(log_file_path);
    log_file_dirty_ = true;
    EnsureWriterStartedLocked();
    queue_cv_.notify_one();
}

void NamedPipeClient::EnqueueLogLine(std::string line) {
    std::lock_guard<std::mutex> lock(queue_mutex_);
    if (disk_log_queue_.size() >= kDiskLogQueueCap) {
        disk_log_queue_.pop_front();
    }
    disk_log_queue_.push_back(std::move(line));
    EnsureWriterStartedLocked();
    queue_cv_.notify_one();
}

bool NamedPipeClient::Connect(std::string_view pipe_name_utf8, uint32_t timeout_ms) {
    if (pipe_name_utf8.empty()) {
        return false;
    }
    if (!stop_event_.Valid() || !read_event_.Valid() || !write_event_.Valid()) {
        return false;
    }
    if (reader_thread_.joinable() || IsConnected()) {
        return false;
    }
    const std::wstring wpipe = Utf8ToWide(pipe_name_utf8);
    if (wpipe.empty()) {
        return false;
    }
    const auto deadline =
        std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);

    while (std::chrono::steady_clock::now() < deadline) {
        HANDLE h = ::CreateFileW(
            wpipe.c_str(), GENERIC_READ | GENERIC_WRITE, 0, nullptr, OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED, nullptr);
        if (h != INVALID_HANDLE_VALUE) {
            pipe_.Reset(h);
            ::ResetEvent(stop_event_.Get());
            connected_.store(true, std::memory_order_release);
            {
                std::lock_guard<std::mutex> lock(queue_mutex_);
                EnsureWriterStartedLocked();
            }
            worker_stop_.store(false, std::memory_order_release);
            if (!worker_thread_.joinable()) {
                worker_thread_ = std::thread(&NamedPipeClient::WorkerLoop, this);
            }
            reader_thread_ = std::thread(&NamedPipeClient::ReadLoop, this);
            return true;
        }
        const DWORD err = ::GetLastError();
        if (err == ERROR_PIPE_BUSY) {
            ::WaitNamedPipeW(wpipe.c_str(), 150);
        } else {
            ::Sleep(100);
        }
    }
    return false;
}

void NamedPipeClient::BeginGracefulShutdown(
    uint32_t max_drain_ms,
    std::string_view shutdown_frame_json) {
    {
        std::lock_guard<std::mutex> lock(queue_mutex_);
        if (!shutdown_frame_json.empty()) {
            auto enc = EncodeFrame(shutdown_frame_json);
            if (enc.Ok()) {
                final_shutdown_frame_ = std::move(*enc.value);
            }
        }
        shutdown_deadline_ =
            std::chrono::steady_clock::now() + std::chrono::milliseconds(max_drain_ms);
        pending_shutdown_.store(true, std::memory_order_release);
        if (shutdown_event_.Valid()) {
            ::SetEvent(shutdown_event_.Get());
        }
        queue_cv_.notify_all();
    }
    if (writer_thread_.joinable()) {
        writer_thread_.join();
    }
}

void NamedPipeClient::Disconnect() {
    connected_.store(false, std::memory_order_release);
    writer_stop_.store(true, std::memory_order_release);
    worker_stop_.store(true, std::memory_order_release);
    if (stop_event_.Valid()) {
        ::SetEvent(stop_event_.Get());
    }
    if (pipe_.Valid()) {
        ::CancelIoEx(pipe_.Get(), nullptr);
    }
    queue_cv_.notify_all();
    worker_cv_.notify_all();
    if (reader_thread_.joinable()) {
        reader_thread_.join();
    }
    if (worker_thread_.joinable()) {
        worker_thread_.join();
    }
    if (writer_thread_.joinable()) {
        writer_thread_.join();
    }
    pipe_.Reset();
}

bool NamedPipeClient::IsConnected() const noexcept {
    return connected_.load(std::memory_order_acquire) && pipe_.Valid();
}

IpcRouter& NamedPipeClient::Router() {
    return router_;
}

bool NamedPipeClient::SendJson(std::string_view json_utf8) {
    return SendJsonWithPriority(OutPriority::Ctrl, json_utf8);
}

bool NamedPipeClient::SendPluginJson(std::string_view json_utf8) {
    return SendJsonWithPriority(OutPriority::Plugin, json_utf8);
}

bool NamedPipeClient::SendJsonWithPriority(OutPriority priority, std::string_view json_utf8) {
    if (!IsConnected() || pending_shutdown_.load(std::memory_order_acquire)) {
        return false;
    }
    auto encoded = EncodeFrame(json_utf8);
    if (!encoded.Ok()) {
        return false;
    }
    std::lock_guard<std::mutex> lock(queue_mutex_);
    if (!IsConnected() || pending_shutdown_.load(std::memory_order_acquire)) {
        return false;
    }
    switch (priority) {
        case OutPriority::Ctrl:
            if (ctrl_queue_.size() >= kCtrlQueueCap) {
                return false;
            }
            ctrl_queue_.push_back(std::move(*encoded.value));
            break;
        case OutPriority::Plugin:
            if (plugin_queue_.size() >= kPluginQueueCap) {
                return false;
            }
            plugin_queue_.push_back(std::move(*encoded.value));
            break;
        case OutPriority::Log:
            if (log_queue_.size() >= kLogQueueCap) {
                return false;
            }
            log_queue_.push_back(std::move(*encoded.value));
            break;
    }
    EnsureWriterStartedLocked();
    queue_cv_.notify_one();
    return true;
}

bool NamedPipeClient::WriteExact(const uint8_t* data, size_t count, DWORD timeout_ms) {
    size_t written_total = 0;
    const auto start = std::chrono::steady_clock::now();
    while (written_total < count) {
        const auto elapsed = static_cast<DWORD>(
            std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::steady_clock::now() - start)
                .count());
        if (elapsed >= timeout_ms) {
            return false;
        }
        const DWORD rem = timeout_ms - elapsed;

        ::ResetEvent(write_event_.Get());
        OVERLAPPED ov{};
        ov.hEvent = write_event_.Get();

        const DWORD chunk = static_cast<DWORD>(count - written_total);
        DWORD bytes_written = 0;
        const BOOL ok = ::WriteFile(
            pipe_.Get(), data + written_total, chunk, &bytes_written, &ov);
        if (!ok) {
            const DWORD err = ::GetLastError();
            if (err != ERROR_IO_PENDING) {
                return false;
            }
            DWORD wait_rc = WAIT_FAILED;
            if (!pending_shutdown_.load(std::memory_order_acquire) && shutdown_event_.Valid()) {
                HANDLE waits[3] = {write_event_.Get(), stop_event_.Get(), shutdown_event_.Get()};
                wait_rc = ::WaitForMultipleObjects(3, waits, FALSE, rem);
                if (wait_rc == WAIT_OBJECT_0 + 2) {
                    // Graceful shutdown began while WriteFile was already pending: tighten timeout to remaining drain budget!
                    DWORD drain_rem = 0;
                    {
                        std::lock_guard<std::mutex> lock(queue_mutex_);
                        const auto now = std::chrono::steady_clock::now();
                        if (now < shutdown_deadline_) {
                            drain_rem = static_cast<DWORD>(
                                std::chrono::duration_cast<std::chrono::milliseconds>(
                                    shutdown_deadline_ - now)
                                    .count());
                        }
                    }
                    HANDLE waits2[2] = {write_event_.Get(), stop_event_.Get()};
                    wait_rc = (drain_rem > 0)
                                  ? ::WaitForMultipleObjects(2, waits2, FALSE, drain_rem)
                                  : WAIT_TIMEOUT;
                }
            } else {
                HANDLE waits[2] = {write_event_.Get(), stop_event_.Get()};
                wait_rc = ::WaitForMultipleObjects(2, waits, FALSE, rem);
            }
            if (wait_rc != WAIT_OBJECT_0) {
                ::CancelIoEx(pipe_.Get(), &ov);
                DWORD cancelled_bytes = 0;
                ::GetOverlappedResult(pipe_.Get(), &ov, &cancelled_bytes, TRUE);
                return false;
            }
            if (!::GetOverlappedResult(pipe_.Get(), &ov, &bytes_written, FALSE)) {
                return false;
            }
        }
        if (bytes_written == 0) {
            return false;
        }
        written_total += bytes_written;
    }
    return true;
}

void NamedPipeClient::WriteLoop() {
    ULONG stack_guarantee = 16384;
    ::SetThreadStackGuarantee(&stack_guarantee);

    std::ofstream log_stream;
    for (;;) {
        std::vector<std::string> disk_batch;
        std::vector<uint8_t> pipe_frame;
        bool is_shutting_down = false;
        bool is_final_frame = false;
        DWORD write_timeout_ms = 5000;

        {
            std::unique_lock<std::mutex> lock(queue_mutex_);
            queue_cv_.wait(lock, [&]() {
                if (writer_stop_.load(std::memory_order_acquire) ||
                    pending_shutdown_.load(std::memory_order_acquire) || log_file_dirty_ ||
                    !disk_log_queue_.empty()) {
                    return true;
                }
                return connected_.load(std::memory_order_acquire) &&
                       (!ctrl_queue_.empty() || !plugin_queue_.empty() || !log_queue_.empty());
            });

            if (log_file_dirty_) {
                log_file_dirty_ = false;
                if (log_stream.is_open()) {
                    log_stream.close();
                }
                if (!log_file_path_.empty()) {
                    std::error_code ec;
                    const std::filesystem::path p(log_file_path_);
                    if (p.has_parent_path()) {
                        std::filesystem::create_directories(p.parent_path(), ec);
                    }
                    log_stream.open(p, std::ios::out | std::ios::app);
                }
            }

            while (!disk_log_queue_.empty() && disk_batch.size() < 64) {
                disk_batch.push_back(std::move(disk_log_queue_.front()));
                disk_log_queue_.pop_front();
            }

            is_shutting_down = pending_shutdown_.load(std::memory_order_acquire);
            if (is_shutting_down) {
                // During graceful shutdown: ignore plugin/log queues, drain ctrl within remaining 200ms budget!
                const auto now = std::chrono::steady_clock::now();
                if (now >= shutdown_deadline_) {
                    write_timeout_ms = 0;
                } else {
                    write_timeout_ms = static_cast<DWORD>(
                        std::chrono::duration_cast<std::chrono::milliseconds>(
                            shutdown_deadline_ - now)
                            .count());
                }
                if (connected_.load(std::memory_order_acquire) && write_timeout_ms > 0) {
                    if (!ctrl_queue_.empty()) {
                        pipe_frame = std::move(ctrl_queue_.front());
                        ctrl_queue_.pop_front();
                    } else if (!final_shutdown_frame_.empty()) {
                        pipe_frame = std::move(final_shutdown_frame_);
                        final_shutdown_frame_.clear();
                        is_final_frame = true;
                    }
                }
            } else if (connected_.load(std::memory_order_acquire)) {
                // Strict priority order: Ctrl > Plugin > Log
                if (!ctrl_queue_.empty()) {
                    pipe_frame = std::move(ctrl_queue_.front());
                    ctrl_queue_.pop_front();
                } else if (!plugin_queue_.empty()) {
                    pipe_frame = std::move(plugin_queue_.front());
                    plugin_queue_.pop_front();
                } else if (!log_queue_.empty()) {
                    pipe_frame = std::move(log_queue_.front());
                    log_queue_.pop_front();
                }
            }
        }

        if (!disk_batch.empty() && log_stream.is_open()) {
            for (const auto& line : disk_batch) {
                log_stream << line << "\n";
            }
            log_stream.flush();
        }

        if (!pipe_frame.empty() && pipe_.Valid() && connected_.load(std::memory_order_acquire)) {
            if (!WriteExact(pipe_frame.data(), pipe_frame.size(), write_timeout_ms)) {
                connected_.store(false, std::memory_order_release);
            }
        }

        if (writer_stop_.load(std::memory_order_acquire)) {
            break;
        }
        if (is_shutting_down) {
            std::lock_guard<std::mutex> lock(queue_mutex_);
            const bool more_disk = !disk_log_queue_.empty();
            const bool more_pipe = connected_.load(std::memory_order_acquire) &&
                                   std::chrono::steady_clock::now() < shutdown_deadline_ &&
                                   (!ctrl_queue_.empty() || !final_shutdown_frame_.empty());
            if (!more_disk && (!more_pipe || is_final_frame)) {
                break;
            }
        }
    }
}

bool NamedPipeClient::ReadExact(uint8_t* dest, size_t count) {
    size_t read_total = 0;
    while (read_total < count) {
        ::ResetEvent(read_event_.Get());
        OVERLAPPED ov{};
        ov.hEvent = read_event_.Get();

        const DWORD chunk = static_cast<DWORD>(count - read_total);
        DWORD bytes_read = 0;
        const BOOL ok = ::ReadFile(pipe_.Get(), dest + read_total, chunk, &bytes_read, &ov);
        if (!ok) {
            const DWORD err = ::GetLastError();
            if (err != ERROR_IO_PENDING) {
                return false;
            }
            HANDLE waits[2] = {read_event_.Get(), stop_event_.Get()};
            const DWORD wait_rc = ::WaitForMultipleObjects(2, waits, FALSE, INFINITE);
            if (wait_rc != WAIT_OBJECT_0) {
                ::CancelIoEx(pipe_.Get(), &ov);
                DWORD cancelled_bytes = 0;
                ::GetOverlappedResult(pipe_.Get(), &ov, &cancelled_bytes, TRUE);
                return false;
            }
            if (!::GetOverlappedResult(pipe_.Get(), &ov, &bytes_read, FALSE)) {
                return false;
            }
        }
        if (bytes_read == 0) {
            return false;
        }
        read_total += bytes_read;
    }
    return true;
}

void NamedPipeClient::WorkerLoop() {
    ULONG stack_guarantee = 16384;
    ::SetThreadStackGuarantee(&stack_guarantee);

    for (;;) {
        {
            std::unique_lock<std::mutex> lock(worker_mu_);
            worker_cv_.wait(lock, [this]() {
                return worker_stop_.load(std::memory_order_acquire) ||
                       router_.WorkerQueueSize() > 0;
            });
        }
        (void)router_.DrainWorkerQueue();
        if (worker_stop_.load(std::memory_order_acquire) && router_.WorkerQueueSize() == 0) {
            break;
        }
    }
}

void NamedPipeClient::ReadLoop() {
    ULONG stack_guarantee = 16384;
    ::SetThreadStackGuarantee(&stack_guarantee);

    while (connected_.load(std::memory_order_acquire)) {
        std::array<uint8_t, 4> hdr{};
        if (!ReadExact(hdr.data(), hdr.size())) {
            break;
        }
        auto len_res = DecodeFrameHeader(hdr);
        if (!len_res.Ok()) {
            break;
        }
        std::string body(*len_res.value, '\0');
        if (!ReadExact(reinterpret_cast<uint8_t*>(body.data()), body.size())) {
            break;
        }

        // IMPORTANT #2 fix: enforce strict v2 frame validation (256 KiB / 64 KiB plugin.msg / non-null plugin_id)
        const auto parsed = SafeParseJson(body);
        if (!parsed.has_value() || !parsed->is_object()) {
            continue;
        }
        const int ver = parsed->value("v", 1);
        if (ver == 2) {
            auto v2_ok = ValidateV2Frame(body);
            if (!v2_ok.Ok()) {
                continue;
            }
        }
        // Offload plugin.msg onto dedicated WorkerLoop so slow plugin handlers NEVER stall ReadLoop/Ping!
        if (parsed->value("type", "") == "plugin.msg") {
            if (router_.EnqueueWorker(std::move(body))) {
                worker_cv_.notify_one();
            }
        } else {
            router_.DispatchIncoming(body);
        }
    }
    connected_.store(false, std::memory_order_release);
}

}  // namespace molo::ipc
