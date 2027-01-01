#include "molo/ipc_framing.hpp"

#include <cstring>

namespace molo::ipc {

std::string SafeDumpJson(const nlohmann::json& j) noexcept {
    try {
        return j.dump(-1, ' ', false, nlohmann::json::error_handler_t::replace);
    } catch (...) {
        return "{}";
    }
}

std::optional<nlohmann::json> SafeParseJson(std::string_view raw) noexcept {
    if (raw.empty()) {
        return std::nullopt;
    }
    try {
        nlohmann::json doc = nlohmann::json::parse(raw.begin(), raw.end(), nullptr, false);
        if (doc.is_discarded()) {
            return std::nullopt;
        }
        return doc;
    } catch (...) {
        return std::nullopt;
    }
}

Result<nlohmann::json> ValidateV2Frame(std::string_view raw, uint32_t negotiated_version) {
    if (raw.empty()) {
        return Result<nlohmann::json>::Failure("empty IPC frame");
    }
    const size_t limit = (negotiated_version == 1) ? kMaxFrameBytes : kMaxV2FrameBytes;
    if (raw.size() > limit) {
        return Result<nlohmann::json>::Failure("IPC frame exceeds negotiated size cap");
    }
    auto parsed = SafeParseJson(raw);
    if (!parsed.has_value() || !parsed->is_object()) {
        return Result<nlohmann::json>::Failure("malformed JSON object");
    }
    const nlohmann::json& doc = *parsed;
    const uint32_t v = doc.value("v", 0u);
    if (v == 1) {
        return Result<nlohmann::json>::Success(std::move(*parsed));
    }
    if (v != 2) {
        return Result<nlohmann::json>::Failure("unsupported IPC version");
    }
    if (raw.size() > kMaxV2FrameBytes) {
        return Result<nlohmann::json>::Failure("IPC v2 frame exceeds 256 KiB cap");
    }
    const auto type_it = doc.find("type");
    const auto payload_it = doc.find("payload");
    if (type_it == doc.end() || !type_it->is_string() || payload_it == doc.end() ||
        !payload_it->is_object()) {
        return Result<nlohmann::json>::Failure("missing type or payload object");
    }
    const std::string& msg_type = type_it->get_ref<const std::string&>();
    if (msg_type == "plugin.msg") {
        if (raw.size() > kMaxPluginFrameBytes) {
            return Result<nlohmann::json>::Failure("plugin.msg exceeds 64 KiB cap");
        }
        const auto pid_it = payload_it->find("plugin_id");
        const auto sub_it = payload_it->find("sub_type");
        const auto data_it = payload_it->find("data");
        if (pid_it == payload_it->end() || !pid_it->is_string() ||
            pid_it->get_ref<const std::string&>().empty()) {
            return Result<nlohmann::json>::Failure("plugin.msg requires non-empty string plugin_id");
        }
        if (sub_it == payload_it->end() || !sub_it->is_string() ||
            sub_it->get_ref<const std::string&>().empty()) {
            return Result<nlohmann::json>::Failure("plugin.msg requires non-empty string sub_type");
        }
        if (data_it == payload_it->end() || !data_it->is_object()) {
            return Result<nlohmann::json>::Failure("plugin.msg requires JSON object data");
        }
    }
    return Result<nlohmann::json>::Success(std::move(*parsed));
}

nlohmann::json MakeV2Envelope(
    std::string_view kind,
    std::string_view type,
    uint64_t id,
    bool ok,
    std::optional<std::string_view> error,
    uint64_t ts_ms,
    nlohmann::json payload) {
    nlohmann::json env = {
        {"v", 2},
        {"kind", kind},
        {"type", type},
        {"id", id},
        {"ok", ok},
        {"error", nullptr},
        {"ts_ms", ts_ms},
        {"payload", std::move(payload)},
    };
    if (error.has_value()) {
        env["error"] = std::string(*error);
    }
    return env;
}

Result<std::vector<uint8_t>> EncodeFrame(std::string_view json_utf8) {
    if (json_utf8.empty()) {
        return Result<std::vector<uint8_t>>::Failure("cannot encode empty IPC frame");
    }
    if (json_utf8.size() > kMaxFrameBytes) {
        return Result<std::vector<uint8_t>>::Failure("IPC frame exceeds 1 MiB limit");
    }
    // Enforce canonical v2 256 KiB cap when encoding IPC v2 frames (v1 compat keeps 1 MiB)
    if (json_utf8.size() > kMaxV2FrameBytes) {
        const auto parsed = SafeParseJson(json_utf8);
        if (parsed.has_value() && parsed->is_object() && parsed->value("v", 1) == 2) {
            return Result<std::vector<uint8_t>>::Failure("IPC v2 frame exceeds 256 KiB limit");
        }
    }

    const uint32_t len = static_cast<uint32_t>(json_utf8.size());
    std::vector<uint8_t> out(4u + len);
    out[0] = static_cast<uint8_t>(len & 0xFFu);
    out[1] = static_cast<uint8_t>((len >> 8u) & 0xFFu);
    out[2] = static_cast<uint8_t>((len >> 16u) & 0xFFu);
    out[3] = static_cast<uint8_t>((len >> 24u) & 0xFFu);
    std::memcpy(out.data() + 4u, json_utf8.data(), len);
    return Result<std::vector<uint8_t>>::Success(std::move(out));
}

Result<uint32_t> DecodeFrameHeader(std::span<const uint8_t, 4> header) {
    const uint32_t len = static_cast<uint32_t>(header[0]) |
                         (static_cast<uint32_t>(header[1]) << 8u) |
                         (static_cast<uint32_t>(header[2]) << 16u) |
                         (static_cast<uint32_t>(header[3]) << 24u);
    if (len == 0u) {
        return Result<uint32_t>::Failure("IPC frame header declares zero length");
    }
    if (len > kMaxFrameBytes) {
        return Result<uint32_t>::Failure("IPC frame header exceeds 1 MiB limit");
    }
    return Result<uint32_t>::Success(len);
}

Result<std::string> ReadFrameFromBuffer(std::span<const uint8_t> buf, size_t& consumed) {
    consumed = 0;
    if (buf.size() < 4u) {
        return Result<std::string>::Failure("truncated IPC frame header");
    }

    const std::span<const uint8_t, 4> hdr(buf.data(), 4u);
    auto len_res = DecodeFrameHeader(hdr);
    if (!len_res.Ok()) {
        return Result<std::string>::Failure(len_res.error);
    }

    const uint32_t len = *len_res.value;
    if (buf.size() - 4u < len) {
        return Result<std::string>::Failure("truncated IPC frame payload");
    }

    std::string payload(reinterpret_cast<const char*>(buf.data() + 4u), len);
    consumed = 4u + len;
    return Result<std::string>::Success(std::move(payload));
}

}  // namespace molo::ipc
