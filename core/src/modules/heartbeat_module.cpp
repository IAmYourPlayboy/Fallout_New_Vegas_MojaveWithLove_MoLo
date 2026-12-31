#include "molo/heartbeat_module.hpp"

#include <nlohmann/json.hpp>

namespace molo {

CoreHeartbeatModule::CoreHeartbeatModule()
    : start_time_(std::chrono::steady_clock::now()),
      stop_event_(::CreateEventW(nullptr, TRUE, FALSE, nullptr)) {}

CoreHeartbeatModule::~CoreHeartbeatModule() {
    OnDetach();
}

ModuleInfo CoreHeartbeatModule::GetInfo() const {
    return ModuleInfo{"CoreHeartbeat", "0.1.0", true};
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

    ctx_->Ipc().SetMessageHandler([this](std::string_view raw) { HandleIncomingMessage(raw); });

    // Send CoreHello immediately with host fingerprint and registered modules
    nlohmann::json mods = nlohmann::json::array();
    auto statuses = ctx_->ModuleStatuses();
    if (statuses.empty()) {
        mods.push_back({{"id", "CoreHeartbeat"}, {"version", "0.1.0"}, {"status", "active"}});
    } else {
        for (const auto& m : statuses) {
            const std::string st = (m.id == "CoreHeartbeat") ? "active" : m.status;
            mods.push_back({{"id", m.id}, {"version", m.version}, {"status", st}});
        }
    }

    const auto& h = ctx_->Host();
    const nlohmann::json hello = {
        {"v", 1},
        {"type", "CoreHello"},
        {"ts_ms", NowUnixMs()},
        {"payload",
         {
             {"pid", h.pid},
             {"core_version", h.core_version},
             {"edition", h.edition},
             {"exe_sha256", h.exe_sha256},
             {"is_laa_4gb", h.is_laa_4gb},
             {"xnvse_active", h.xnvse_active},
             {"modules", mods},
         }},
    };
    ctx_->Ipc().SendJson(hello.dump());
    ctx_->Logger().Log("info", "CoreHeartbeat", "Sent CoreHello over IPC bridge");

    running_.store(true, std::memory_order_release);
    worker_ = std::thread(&CoreHeartbeatModule::HeartbeatLoop, this);
    return true;
}

void CoreHeartbeatModule::OnDetach() {
    if (!running_.exchange(false, std::memory_order_acq_rel)) {
        return;
    }
    if (ctx_ != nullptr) {
        ctx_->Ipc().SetMessageHandler(nullptr);
    }
    if (stop_event_.Valid()) {
        ::SetEvent(stop_event_.Get());
    }
    if (worker_.joinable()) {
        worker_.join();
    }
    if (ctx_ != nullptr && ctx_->Ipc().IsConnected()) {
        const nlohmann::json bye = {
            {"v", 1},
            {"type", "CoreShutdown"},
            {"ts_ms", NowUnixMs()},
            {"payload", {{"reason", "process_detach"}}},
        };
        ctx_->Ipc().SendJson(bye.dump());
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
        ctx_->Ipc().SendJson(hb.dump());
    }
}

void CoreHeartbeatModule::HandleIncomingMessage(std::string_view raw_json) {
    if (ctx_ == nullptr) {
        return;
    }
    try {
        const auto doc = nlohmann::json::parse(raw_json);
        if (!doc.is_object() || doc.value("v", 0) != 1 || doc.value("type", "") != "Ping") {
            return;
        }
        const auto& p = doc.at("payload");
        const std::string nonce = p.at("nonce").get<std::string>();
        const uint64_t sent_ts_ms = p.at("sent_ts_ms").get<uint64_t>();
        const nlohmann::json pong = {
            {"v", 1},
            {"type", "Pong"},
            {"ts_ms", NowUnixMs()},
            {"payload",
             {
                 {"nonce", nonce},
                 {"sent_ts_ms", sent_ts_ms},
                 {"core_uptime_ms", UptimeMs()},
             }},
        };
        ctx_->Ipc().SendJson(pong.dump());
    } catch (const std::exception& ex) {
        ctx_->Logger().Log(
            "warn", "CoreHeartbeat", std::string("Ignored invalid IPC message: ") + ex.what());
    }
}

}  // namespace molo
