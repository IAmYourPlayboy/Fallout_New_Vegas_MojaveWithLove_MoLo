#pragma once

#include <atomic>
#include <chrono>
#include <thread>

#include "molo/module.hpp"
#include "molo/win32_raii.hpp"

namespace molo {

class CoreHeartbeatModule final : public IMoLoModule {
public:
    CoreHeartbeatModule();
    ~CoreHeartbeatModule() override;

    ModuleInfo GetInfo() const override;
    bool OnAttach(CoreContext& ctx) override;
    void OnDetach() override;

private:
    void HeartbeatLoop();
    void HandleIncomingMessage(std::string_view raw_json);
    uint64_t UptimeMs() const noexcept;
    static uint64_t NowUnixMs() noexcept;

    CoreContext* ctx_ = nullptr;
    uint64_t ping_v1_handle_ = 0;
    uint64_t ping_v2_handle_ = 0;
    std::chrono::steady_clock::time_point start_time_;
    UniqueHandle stop_event_;
    std::atomic<bool> running_{false};
    std::thread worker_;
};

}  // namespace molo
