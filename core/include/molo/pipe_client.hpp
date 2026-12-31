#pragma once

#include <atomic>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>

#include "molo/module.hpp"
#include "molo/win32_raii.hpp"

namespace molo::ipc {

class NamedPipeClient final : public IIpcClient {
public:
    NamedPipeClient();
    ~NamedPipeClient() override;

    bool Connect(std::string_view pipe_name_utf8, uint32_t timeout_ms = 5000);
    void Disconnect();

    bool SendJson(std::string_view json_utf8) override;
    bool IsConnected() const noexcept override;
    void SetMessageHandler(MessageHandler handler) override;

private:
    void ReadLoop();
    bool ReadExact(uint8_t* dest, size_t count);
    bool WriteExact(const uint8_t* data, size_t count);

    UniqueHandle pipe_;
    UniqueHandle stop_event_;
    UniqueHandle read_event_;
    UniqueHandle write_event_;

    std::atomic<bool> connected_{false};
    std::mutex write_mutex_;
    std::mutex handler_mutex_;
    MessageHandler handler_;
    std::thread reader_thread_;
};

}  // namespace molo::ipc
