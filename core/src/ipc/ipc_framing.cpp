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

Result<std::vector<uint8_t>> EncodeFrame(std::string_view json_utf8) {
    if (json_utf8.empty()) {
        return Result<std::vector<uint8_t>>::Failure("cannot encode empty IPC frame");
    }
    if (json_utf8.size() > kMaxFrameBytes) {
        return Result<std::vector<uint8_t>>::Failure("IPC frame exceeds 1 MiB limit");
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
