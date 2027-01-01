#include "molo/heartbeat_module.hpp"

#include <nlohmann/json.hpp>

#include "molo/ipc_framing.hpp"

namespace molo {

CoreHeartbeatModule::CoreHeartbeatModule()
    : start_time_(std::chrono::steady_clock::now()),
      stop_event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)) {}

CoreHeartbeatModule::~CoreHeartbeatModule() {
    OnDetach();
}

ModuleInfo CoreHeartbeatModule::GetInfo() const {
    return ModuleInfo{"CoreHeartbeat", "0.4.0", true};
}

uint64_t CoreHeartbeatModule::UptimeMs() const noexcept {
    const auto elapsed = std::chrono::steady_clock::now() - start_time_;
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::milliseconds>(elapsed).count());
}

uint64_t CoreHeartbeatModule::NowUnixMs() noexcept {
    const auto now = std::chrono::system_clock::now().time_since_epoch();
    return static_cast<uint64_t>(
        std::chrono::duration_cast<std::chrono::milliseconds>(now).count());
}

bool CoreHeartbeatModule::OnAttach(CoreContext& ctx) {
    ctx_ = &ctx;
    start_time_ = std::chrono::steady_clock::now();
    ::ResetEvent(stop_event_.Get());

    auto handler = [this](std::string_view raw) { HandleIncomingMessage(raw); };
    ping_v1_handle_ =
        ctx_->Ipc().Router().RegisterHandler("CoreHeartbeat", "Ping", "", IpcDispatchLane::Worker, handler);
    ping_v2_handle_ = ctx_->Ipc().Router().RegisterHandler(
        "CoreHeartbeat", "core.ping", "", IpcDispatchLane::Worker, std::move(handler));

    running_.store(true, std::memory_order_release);
    worker_ = std::thread(&CoreHeartbeatModule::HeartbeatLoop, this);
    return true;
}

void CoreHeartbeatModule::OnDetach() {
    if (!running_.exchange(false, std::memory_order_acq_rel)) {
        return;
    }
    if (ctx_ != nullptr) {
        if (ping_v1_handle_ != 0) {
            (void)ctx_->Ipc().Router().UnregisterHandler("CoreHeartbeat", ping_v1_handle_);
            ping_v1_handle_ = 0;
        }
        if (ping_v2_handle_ != 0) {
            (void)ctx_->Ipc().Router().UnregisterHandler("CoreHeartbeat", ping_v2_handle_);
            ping_v2_handle_ = 0;
        }
    }
    if (stop_event_.Valid()) {
        ::SetEvent(stop_event_.Get());
    }
    if (worker_.joinable()) {
        worker_.join();
    }
}

void CoreHeartbeatModule::HeartbeatLoop() {
    while (running_.load(std::memory_order_acquire)) {
        const DWORD rc = ::WaitForSingleObject(stop_event_.Get(), 2000);
        if (rc == WAIT_OBJECT_0 || !running_.load(std::memory_order_acquire)) {
            break;
        }
        if (ctx_ == nullptr || !ctx_->Ipc().IsConnected()) {
            continue;
        }
        nlohmann::json active = nlohmann::json::array();
        for (const auto& m : ctx_->ModuleStatuses()) {
            if (m.status == "active") {
                active.push_back(m.id);
            }
        }
        if (active.empty()) {
            active.push_back("CoreHeartbeat");
        }
        const nlohmann::json hb = {
            {"v", 1},
            {"type", "Heartbeat"},
            {"ts_ms", NowUnixMs()},
            {"payload",
             {
                 {"uptime_ms", UptimeMs()},
                 {"active_modules", active},
             }},
        };
        ctx_->Ipc().SendJson(ipc::SafeDumpJson(hb));
    }
}

void CoreHeartbeatModule::HandleIncomingMessage(std::string_view raw_json) {
    if (ctx_ == nullptr) {
        return;
    }
    const auto parsed = ipc::SafeParseJson(raw_json);
    if (!parsed.has_value() || !parsed->is_object()) {
        return;
    }
    const nlohmann::json& doc = *parsed;
    const int ver = doc.value("v", 0);
    const std::string msg_type = doc.value("type", "");
    const bool is_v1_ping = (ver == 1 && msg_type == "Ping");
    const bool is_v2_ping = (ver == 2 && msg_type == "core.ping");
    if (!is_v1_ping && !is_v2_ping) {
        return;
    }
    const auto payload_it = doc.find("payload");
    if (payload_it == doc.end() || !payload_it->is_object()) {
        return;
    }
    const auto nonce_it = payload_it->find("nonce");
    const auto sent_it = payload_it->find("sent_ts_ms");
    if (nonce_it == payload_it->end() || !nonce_it->is_string() || sent_it == payload_it->end() ||
        !sent_it->is_number_unsigned()) {
        return;
    }
    if (is_v2_ping) {
        const nlohmann::json pong = {
            {"v", 2},
            {"kind", "reply"},
            {"type", "core.pong"},
            {"id", doc.value("id", static_cast<uint64_t>(0))},
            {"ok", true},
            {"error", nullptr},
            {"ts_ms", NowUnixMs()},
            {"payload",
             {
                 {"nonce", nonce_it->get<std::string>()},
                 {"sent_ts_ms", sent_it->get<uint64_t>()},
                 {"core_uptime_ms", UptimeMs()},
             }},
        };
        ctx_->Ipc().SendJson(ipc::SafeDumpJson(pong));
        return;
    }
    const nlohmann::json pong = {
        {"v", 1},
        {"type", "Pong"},
        {"ts_ms", NowUnixMs()},
        {"payload",
         {
             {"nonce", nonce_it->get<std::string>()},
             {"sent_ts_ms", sent_it->get<uint64_t>()},
             {"core_uptime_ms", UptimeMs()},
         }},
    };
    ctx_->Ipc().SendJson(ipc::SafeDumpJson(pong));
}

}  // namespace molo
