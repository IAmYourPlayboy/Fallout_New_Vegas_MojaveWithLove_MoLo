#include "molo/pattern_scanner.hpp"

#include <cctype>
#include <string>

namespace molo::memory {

namespace {

int HexValue(char c) noexcept {
    if (c >= '0' && c <= '9') {
        return c - '0';
    }
    if (c >= 'a' && c <= 'f') {
        return 10 + (c - 'a');
    }
    if (c >= 'A' && c <= 'F') {
        return 10 + (c - 'A');
    }
    return -1;
}

}  // namespace

Result<BytePattern> ParsePattern(std::string_view ida_pattern) {
    BytePattern out;
    size_t i = 0;
    const size_t n = ida_pattern.size();

    while (i < n) {
        while (i < n && std::isspace(static_cast<unsigned char>(ida_pattern[i]))) {
            ++i;
        }
        if (i >= n) {
            break;
        }

        const size_t start = i;
        while (i < n && !std::isspace(static_cast<unsigned char>(ida_pattern[i]))) {
            ++i;
        }

        const std::string_view tok = ida_pattern.substr(start, i - start);
        if (tok == "?" || tok == "??") {
            out.bytes.push_back(0);
            out.mask.push_back(0);
            continue;
        }

        if (tok.size() != 2) {
            return Result<BytePattern>::Failure("invalid token length in pattern: " +
                                                std::string(tok));
        }

        const int hi = HexValue(tok[0]);
        const int lo = HexValue(tok[1]);
        if (hi < 0 || lo < 0) {
            return Result<BytePattern>::Failure("invalid hex byte in pattern: " +
                                                std::string(tok));
        }

        out.bytes.push_back(static_cast<uint8_t>((hi << 4) | lo));
        out.mask.push_back(1);
    }

    if (out.bytes.empty()) {
        return Result<BytePattern>::Failure("pattern is empty");
    }

    return Result<BytePattern>::Success(std::move(out));
}

std::optional<size_t> FindPattern(
    std::span<const uint8_t> haystack,
    const BytePattern& pattern) {
    const size_t pat_len = pattern.bytes.size();
    if (pat_len == 0 || pattern.mask.size() != pat_len || pat_len > haystack.size()) {
        return std::nullopt;
    }

    const size_t last_start = haystack.size() - pat_len;
    for (size_t offset = 0; offset <= last_start; ++offset) {
        bool matched = true;
        for (size_t j = 0; j < pat_len; ++j) {
            if (pattern.mask[j] != 0 && haystack[offset + j] != pattern.bytes[j]) {
                matched = false;
                break;
            }
        }
        if (matched) {
            return offset;
        }
    }

    return std::nullopt;
}

}  // namespace molo::memory
