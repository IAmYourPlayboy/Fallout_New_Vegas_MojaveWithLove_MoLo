#pragma once

#include <optional>
#include <string>
#include <utility>

namespace molo {

template <typename T>
struct Result {
    std::optional<T> value;
    std::string error;

    [[nodiscard]] bool Ok() const noexcept { return value.has_value(); }
    [[nodiscard]] explicit operator bool() const noexcept { return Ok(); }

    static Result Success(T val) {
        return Result{std::move(val), {}};
    }

    static Result Failure(std::string err) {
        return Result{std::nullopt, std::move(err)};
    }
};

}  // namespace molo
