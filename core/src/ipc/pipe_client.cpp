#include "molo/pipe_client.hpp"

#include <array>
#include <chrono>
#include <vector>

#include "molo/ipc_framing.hpp"

namespace molo::ipc {

NamedPipeClient::NamedPipeClient()
    : stop_event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)),
      read_event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)),
      write_event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)) {}

NamedPipeClient::~NamedPipeClient() {
    Disconnect();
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

void NamedPipeClient::Disconnect() {
    connected_.store(false, std::memory_order_release);
    if (stop_event_.Valid()) {
        ::SetEvent(stop_event_.Get());
    }
    if (pipe_.Valid()) {
        ::CancelIoEx(pipe_.Get(), nullptr);
    }
    if (reader_thread_.joinable()) {
        reader_thread_.join();
    }
    // Synchronize handle reset with any concurrent SendJson() call
    std::lock_guard<std::mutex> lock(write_mutex_);
    pipe_.Reset();
}

bool NamedPipeClient::IsConnected() const noexcept {
    return connected_.load(std::memory_order_acquire) && pipe_.Valid();
}

void NamedPipeClient::SetMessageHandler(MessageHandler handler) {
    std::lock_guard<std::mutex> lock(handler_mutex_);
    handler_ = std::move(handler);
}

bool NamedPipeClient::WriteExact(const uint8_t* data, size_t count) {
    size_t written_total = 0;
    while (written_total < count) {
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
            HANDLE waits[2] = {write_event_.Get(), stop_event_.Get()};
            const DWORD wait_rc = ::WaitForMultipleObjects(2, waits, FALSE, 5000);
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

bool NamedPipeClient::SendJson(std::string_view json_utf8) {
    if (!IsConnected()) {
        return false;
    }
    auto encoded = EncodeFrame(json_utf8);
    if (!encoded.Ok()) {
        return false;
    }
    std::lock_guard<std::mutex> lock(write_mutex_);
    if (!IsConnected()) {
        return false;
    }
    if (!WriteExact(encoded.value->data(), encoded.value->size())) {
        connected_.store(false, std::memory_order_release);
        return false;
    }
    return true;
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

void NamedPipeClient::ReadLoop() {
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
        MessageHandler cb;
        {
            std::lock_guard<std::mutex> lock(handler_mutex_);
            cb = handler_;
        }
        if (cb) {
            cb(body);
        }
    }
    connected_.store(false, std::memory_order_release);
}

}  // namespace molo::ipc
