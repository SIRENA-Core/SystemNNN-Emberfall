#pragma once

#include "emberfall_c.h"

#include "emberfall/game_session.hpp"
#include "emberfall/layers.hpp"
#include "emberfall/render.hpp"
#include "nnn/game_audio.hpp"
#include "nnn/resource_path.hpp"
#include "nnn/runtime_context.hpp"
#include "nnn/runtime_parameters.hpp"
#include "nnn/snapshot.hpp"

#include <array>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <exception>
#include <functional>
#include <limits>
#include <memory>
#include <new>
#include <optional>
#include <stdexcept>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

// Opaque handle definitions shared by the facade translation units. The C
// header only forward-declares these names.
struct ef_runtime {
    std::shared_ptr<nnn::RuntimeContext> context;
};

struct ef_session {
    std::unique_ptr<emberfall::scene::GameSession> game;
};

struct ef_chart {
    std::shared_ptr<const emberfall::scene::ChartView> view;
};

struct ef_plane {
    std::shared_ptr<const emberfall::render::MessagePlane> plane;
};

struct ef_screen_frame {
    std::unique_ptr<emberfall::render::ScreenLayerFrame> frame;
};

struct ef_texture {
    std::shared_ptr<const emberfall::render::Texture> texture;
};

struct ef_audio {
    emberfall::scene::GameSession* game = nullptr;
};

namespace ef_detail {

void clear_error();
ef_status fail(ef_status status, const std::string& message);

inline ef_status invalid_argument(const char* function, const char* message) {
    return fail(EF_STATUS_INVALID_ARGUMENT, std::string(function) + ": " + message);
}

template <class Function>
ef_status guard(const char* name, Function&& function) noexcept {
    clear_error();
    try {
        return function();
    } catch (const std::exception& error) {
        try {
            return fail(EF_STATUS_EXCEPTION, std::string(name) + ": " + error.what());
        } catch (...) {
            return EF_STATUS_EXCEPTION;
        }
    } catch (...) {
        try {
            return fail(EF_STATUS_UNKNOWN, std::string(name) + ": unknown exception");
        } catch (...) {
            return EF_STATUS_UNKNOWN;
        }
    }
}

template <class Function>
void guard_void(const char* name, Function&& function) noexcept {
    clear_error();
    try {
        function();
    } catch (const std::exception& error) {
        try {
            (void)fail(EF_STATUS_EXCEPTION, std::string(name) + ": " + error.what());
        } catch (...) {
        }
    } catch (...) {
        try {
            (void)fail(EF_STATUS_UNKNOWN, std::string(name) + ": unknown exception");
        } catch (...) {
        }
    }
}

// Returns a malloc-allocated copy (nullptr for len == 0). Throws bad_alloc.
std::uint8_t* alloc_copy(const void* data, std::size_t len);
ef_bytes make_bytes(const void* data, std::size_t len);
ef_bytes make_bytes(const std::string& text);
ef_bytes make_bytes(const std::vector<std::uint8_t>& bytes);
void free_bytes(ef_bytes& span) noexcept;

// Deep-copy helpers. On allocation failure they throw after leaving the target
// pointer/count in a state that the matching ef_*_free helper can release.
void fill_bytes_array(const std::vector<std::string>& source, ef_bytes*& items, std::uint32_t& count);
template <class T>
void fill_int32_array(const std::vector<T>& source, std::int32_t*& items, std::uint32_t& count) {
    if (source.size() > static_cast<std::size_t>(std::numeric_limits<std::uint32_t>::max()))
        throw std::length_error("array exceeds 32-bit item count");
    count = static_cast<std::uint32_t>(source.size());
    items = nullptr;
    if (source.empty()) return;
    auto* result = static_cast<std::int32_t*>(std::malloc(source.size() * sizeof(std::int32_t)));
    if (!result) throw std::bad_alloc();
    items = result;
    for (std::size_t i = 0; i < source.size(); ++i)
        result[i] = static_cast<std::int32_t>(source[i]);
}
void free_bytes_array(ef_bytes* items, std::uint32_t count) noexcept;
void fill_modal_rows(const std::vector<emberfall::scene::ScriptModalRow>& source,
                     ef_modal_row*& rows, std::uint32_t& count);
void fill_surface(const emberfall::render::Surface& source, ef_surface& out);

void fill_frame_state(const emberfall::scene::FrameState& source, ef_frame_state& out);
std::function<bool(const emberfall::scene::FrameState&)> make_verify(ef_snapshot_verify_cb verify, void* user);

// options must already be null-checked against struct_size; options may be null.
emberfall::scene::SessionOptions build_options(const ef_session_options* options);

} // namespace ef_detail
