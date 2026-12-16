#include "emberfall_internal.hpp"

using namespace ef_detail;

extern "C" {

/* ------------------------------------------------------------------------- */
/* Surfaces                                                                   */
/* ------------------------------------------------------------------------- */

void ef_surface_free(ef_surface* surface) {
    if (!surface) return;
    free_bytes(surface->rgb);
    surface->width = 0;
    surface->height = 0;
}

void ef_rgba_image_free(ef_rgba_image* image) {
    if (!image) return;
    free_bytes(image->rgba);
    image->width = 0;
    image->height = 0;
}

ef_status ef_session_copy_surface(ef_session* session, int32_t kind, ef_surface* out) {
    return guard("ef_session_copy_surface", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_copy_surface", "null argument");
        *out = ef_surface{};
        const emberfall::render::Surface* source = nullptr;
        switch (kind) {
        case EF_SURFACE_MAIN:
            source = &session->game->surface();
            break;
        case EF_SURFACE_SCENE:
            source = &session->game->scene_surface();
            break;
        case EF_SURFACE_PRESENTED:
            source = &session->game->presented_surface();
            break;
        default:
            return invalid_argument("ef_session_copy_surface", "invalid surface kind");
        }
        ef_surface result{};
        try {
            fill_surface(*source, result);
        } catch (...) {
            ef_surface_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_borrow_surface(ef_session* session, int32_t kind, const uint8_t** rgb,
                                    uint32_t* width, uint32_t* height) {
    return guard("ef_session_borrow_surface", [&]() -> ef_status {
        if (session == nullptr || !session->game || rgb == nullptr || width == nullptr || height == nullptr)
            return invalid_argument("ef_session_borrow_surface", "null argument");
        const emberfall::render::Surface* source = nullptr;
        switch (kind) {
        case EF_SURFACE_MAIN:
            source = &session->game->surface();
            break;
        case EF_SURFACE_SCENE:
            source = &session->game->scene_surface();
            break;
        case EF_SURFACE_PRESENTED:
            source = &session->game->presented_surface();
            break;
        default:
            return invalid_argument("ef_session_borrow_surface", "invalid surface kind");
        }
        if (source->rgb.empty() || source->width == 0 || source->height == 0) {
            *rgb = nullptr;
            *width = 0;
            *height = 0;
        } else {
            *rgb = source->rgb.data();
            *width = source->width;
            *height = source->height;
        }
        return EF_STATUS_OK;
    });
}

/* ------------------------------------------------------------------------- */
/* Message planes                                                             */
/* ------------------------------------------------------------------------- */

ef_status ef_message_plane_create(const ef_message_plane_desc* desc, ef_plane** out) {
    return guard("ef_message_plane_create", [&]() -> ef_status {
        if (desc == nullptr || out == nullptr)
            return invalid_argument("ef_message_plane_create", "null argument");
        *out = nullptr;
        if (desc->struct_size < sizeof(ef_message_plane_desc))
            return invalid_argument("ef_message_plane_create", "desc struct_size is too small");
        if (desc->width == 0 || desc->height == 0)
            return invalid_argument("ef_message_plane_create", "invalid dimensions");
        const std::size_t width = static_cast<std::size_t>(desc->width);
        const std::size_t height = static_cast<std::size_t>(desc->height);
        if (width > std::numeric_limits<std::size_t>::max() / 4)
            return invalid_argument("ef_message_plane_create", "dimensions overflow");
        const std::size_t row_bytes = width * 4;
        if (desc->stride < row_bytes)
            return invalid_argument("ef_message_plane_create", "stride is smaller than width * 4");
        if (height > std::numeric_limits<std::size_t>::max() / desc->stride)
            return invalid_argument("ef_message_plane_create", "plane size overflow");
        const std::size_t rgba_bytes = desc->stride * height;
        if (desc->rgba == nullptr || desc->rgba_len < rgba_bytes)
            return invalid_argument("ef_message_plane_create", "rgba buffer is too small");
        if (desc->floating_rgba) {
            if (height > std::numeric_limits<std::size_t>::max() / row_bytes)
                return invalid_argument("ef_message_plane_create", "floating plane size overflow");
            const std::size_t floating_bytes = row_bytes * height;
            if (desc->floating_len != floating_bytes)
                return invalid_argument("ef_message_plane_create", "floating buffer length mismatch");
        } else if (desc->floating_len != 0) {
            return invalid_argument("ef_message_plane_create", "floating buffer length without pointer");
        }

        auto plane = std::make_shared<emberfall::render::MessagePlane>();
        plane->width = desc->width;
        plane->height = desc->height;
        plane->stride = desc->stride;
        plane->show_backdrop = desc->show_backdrop != 0;
        plane->rgba.resize(rgba_bytes);
        std::memcpy(plane->rgba.data(), desc->rgba, rgba_bytes);
        if (desc->floating_rgba) {
            plane->floating_rgba.assign(desc->floating_rgba, desc->floating_rgba + desc->floating_len);
        }
        auto handle = std::make_unique<ef_plane>();
        handle->plane = std::move(plane);
        *out = handle.release();
        return EF_STATUS_OK;
    });
}

void ef_plane_free(ef_plane* plane) {
    try {
        delete plane;
    } catch (...) {
    }
}

ef_status ef_session_set_message_plane(ef_session* session, const ef_plane* plane) {
    return guard("ef_session_set_message_plane", [&]() -> ef_status {
        if (session == nullptr || !session->game || plane == nullptr || !plane->plane)
            return invalid_argument("ef_session_set_message_plane", "null argument");
        // Pass the shared_ptr through unchanged so repeated calls with the same
        // handle keep pointer identity and do not recompose the story output.
        session->game->set_message_plane(plane->plane);
        return EF_STATUS_OK;
    });
}

void ef_session_clear_message_plane(ef_session* session) {
    guard_void("ef_session_clear_message_plane", [session] {
        if (session && session->game) session->game->clear_message_plane();
    });
}

ef_status ef_session_needs_message_plane(const ef_session* session, int32_t* out) {
    return guard("ef_session_needs_message_plane", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_needs_message_plane", "null argument");
        *out = session->game->needs_message_plane() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_expected_plane_key(const ef_session* session, int32_t key[6]) {
    return guard("ef_session_expected_plane_key", [&]() -> ef_status {
        if (session == nullptr || !session->game || key == nullptr)
            return invalid_argument("ef_session_expected_plane_key", "null argument");
        const auto expected = session->game->expected_plane_key();
        for (std::size_t i = 0; i < expected.size(); ++i) key[i] = expected[i];
        return EF_STATUS_OK;
    });
}

ef_status ef_session_after_present(ef_session* session) {
    return guard("ef_session_after_present", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_after_present", "null session");
        session->game->after_present();
        return EF_STATUS_OK;
    });
}

ef_status ef_session_screen_layer_active(ef_session* session, int32_t* out) {
    return guard("ef_session_screen_layer_active", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_screen_layer_active", "null argument");
        *out = session->game->screen_layer_active() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_story_draws_screen_layer(ef_session* session, int32_t* out) {
    return guard("ef_session_story_draws_screen_layer", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_story_draws_screen_layer", "null argument");
        *out = session->game->story_draws_screen_layer() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_screen_layer_revision(ef_session* session, uint64_t* out) {
    return guard("ef_session_screen_layer_revision", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_screen_layer_revision", "null argument");
        *out = session->game->screen_layer_revision();
        return EF_STATUS_OK;
    });
}

ef_status ef_session_capture_screen_layer(ef_session* session, int32_t enable) {
    return guard("ef_session_capture_screen_layer", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_capture_screen_layer", "null session");
        session->game->capture_screen_layer(enable != 0);
        return EF_STATUS_OK;
    });
}

/* ------------------------------------------------------------------------- */
/* Screen layer frames                                                        */
/* ------------------------------------------------------------------------- */

ef_status ef_session_take_screen_frame(ef_session* session, ef_screen_frame** out) {
    return guard("ef_session_take_screen_frame", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_take_screen_frame", "null argument");
        *out = nullptr;
        auto frame = session->game->take_screen_layer();
        if (!frame) return EF_STATUS_OK;
        auto handle = std::make_unique<ef_screen_frame>();
        handle->frame = std::move(frame);
        *out = handle.release();
        return EF_STATUS_OK;
    });
}

void ef_screen_frame_free(ef_screen_frame* frame) {
    try {
        delete frame;
    } catch (...) {
    }
}

ef_status ef_screen_frame_info(const ef_screen_frame* frame, uint32_t* width, uint32_t* height,
                               int32_t* captures_screen) {
    return guard("ef_screen_frame_info", [&]() -> ef_status {
        if (frame == nullptr || !frame->frame || width == nullptr || height == nullptr ||
            captures_screen == nullptr)
            return invalid_argument("ef_screen_frame_info", "null argument");
        *width = frame->frame->width();
        *height = frame->frame->height();
        *captures_screen = frame->frame->captures_screen() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_screen_frame_copy_composed(const ef_screen_frame* frame, ef_surface* out) {
    return guard("ef_screen_frame_copy_composed", [&]() -> ef_status {
        if (frame == nullptr || !frame->frame || out == nullptr)
            return invalid_argument("ef_screen_frame_copy_composed", "null argument");
        *out = ef_surface{};
        ef_surface result{};
        try {
            fill_surface(frame->frame->composed(), result);
        } catch (...) {
            ef_surface_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_screen_frame_copy_without_ui(const ef_screen_frame* frame, ef_surface* out) {
    return guard("ef_screen_frame_copy_without_ui", [&]() -> ef_status {
        if (frame == nullptr || !frame->frame || out == nullptr)
            return invalid_argument("ef_screen_frame_copy_without_ui", "null argument");
        *out = ef_surface{};
        ef_surface result{};
        try {
            const emberfall::render::Surface surface = frame->frame->capture_without_ui();
            fill_surface(surface, result);
        } catch (...) {
            ef_surface_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_screen_frame_composite(const ef_screen_frame* frame, uint8_t* rgba, size_t stride,
                                    size_t len, int32_t show_backdrop) {
    return guard("ef_screen_frame_composite", [&]() -> ef_status {
        if (frame == nullptr || !frame->frame || rgba == nullptr)
            return invalid_argument("ef_screen_frame_composite", "null argument");
        auto& screen = *frame->frame;
        const uint32_t width = screen.width();
        const uint32_t height = screen.height();
        const std::uint64_t minimum_stride = static_cast<std::uint64_t>(width) * 4;
        if (stride < minimum_stride)
            return invalid_argument("ef_screen_frame_composite", "stride too small");
        const std::uint64_t needed = static_cast<std::uint64_t>(stride) * height;
        if (needed > len)
            return invalid_argument("ef_screen_frame_composite", "buffer too small");
        if (width != 0 && height != 0)
            screen.composite(rgba, stride, show_backdrop != 0);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_commit_screen_capture(ef_session* session, uint32_t width, uint32_t height,
                                           const uint8_t* rgb, size_t len) {
    return guard("ef_session_commit_screen_capture", [&]() -> ef_status {
        if (session == nullptr || !session->game || rgb == nullptr)
            return invalid_argument("ef_session_commit_screen_capture", "null argument");
        const std::uint64_t pixels = static_cast<std::uint64_t>(width) * height;
        if (pixels > std::numeric_limits<std::size_t>::max() / 3)
            return invalid_argument("ef_session_commit_screen_capture", "frame dimensions overflow");
        const std::size_t expected = static_cast<std::size_t>(pixels) * 3;
        if (expected != len)
            return invalid_argument("ef_session_commit_screen_capture", "pixel length mismatch");
        emberfall::render::Surface surface;
        surface.width = width;
        surface.height = height;
        surface.rgb.assign(rgb, rgb + len);
        session->game->commit_screen_capture(std::move(surface));
        return EF_STATUS_OK;
    });
}

/* ------------------------------------------------------------------------- */
/* Layers and statistics                                                      */
/* ------------------------------------------------------------------------- */

void ef_layer_list_free(ef_layer_list* list) {
    if (!list) return;
    if (list->items) {
        for (std::uint32_t i = 0; i < list->count; ++i) {
            free_bytes(list->items[i].texture.name);
            free_bytes(list->items[i].texture.source);
        }
        std::free(list->items);
    }
    list->items = nullptr;
    list->count = 0;
}

ef_status ef_session_layers(ef_session* session, ef_layer_list* out) {
    return guard("ef_session_layers", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_layers", "null argument");
        *out = ef_layer_list{};
        ef_layer_list result{};
        result.struct_size = sizeof(ef_layer_list);
        result.count = 32;
        try {
            auto* items = static_cast<ef_layer_info*>(std::calloc(32, sizeof(ef_layer_info)));
            if (!items) throw std::bad_alloc();
            result.items = items;
            const auto& slots = session->game->layers();
            for (std::uint32_t slot = 0; slot < 32; ++slot) {
                const auto& layer = slots[slot];
                auto& info = items[slot];
                info.slot = slot;
                info.effect = static_cast<std::int32_t>(layer.effect);
                info.tick = layer.count;
                info.enabled = layer.enabled ? 1 : 0;
                info.from_x = layer.from.x;
                info.from_y = layer.from.y;
                info.from_width = layer.from.width;
                info.from_height = layer.from.height;
                if (layer.texture) {
                    const auto& texture = *layer.texture;
                    auto& info_texture = info.texture;
                    info_texture.has_texture = 1;
                    info_texture.name = make_bytes(texture.name);
                    info_texture.source = make_bytes(texture.source);
                    info_texture.canvas_width = static_cast<uint32_t>(texture.canvas_width);
                    info_texture.canvas_height = static_cast<uint32_t>(texture.canvas_height);
                    info_texture.content_x = texture.content.x;
                    info_texture.content_y = texture.content.y;
                    info_texture.content_width = texture.content.width;
                    info_texture.content_height = texture.content.height;
                }
            }
        } catch (...) {
            ef_layer_list_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_get_stats(ef_session* session, ef_session_stats* out) {
    return guard("ef_session_get_stats", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_get_stats", "null argument");
        const auto stats = session->game->stats();
        ef_session_stats result{};
        result.struct_size = sizeof(ef_session_stats);
        result.cache_hits = static_cast<uint64_t>(stats.cache_hits);
        result.decodes = static_cast<uint64_t>(stats.decodes);
        result.evictions = static_cast<uint64_t>(stats.evictions);
        result.cached_bytes = static_cast<uint64_t>(stats.cached_bytes);
        result.packed_reads = static_cast<uint64_t>(stats.packed_reads);
        result.loose_reads = static_cast<uint64_t>(stats.loose_reads);
        result.draws = static_cast<uint64_t>(stats.draws);
        result.overlaps = static_cast<uint64_t>(stats.overlaps);
        result.choices = static_cast<uint64_t>(stats.choices);
        result.file_transfers = static_cast<uint64_t>(stats.file_transfers);
        result.audio_events = static_cast<uint64_t>(stats.audio_events);
        result.cg_unlocks = static_cast<uint64_t>(stats.cg_unlocks);
        *out = result;
        return EF_STATUS_OK;
    });
}

/* ------------------------------------------------------------------------- */
/* Places, warnings, variables and notices                                    */
/* ------------------------------------------------------------------------- */

void ef_int_array_free(ef_int_array* array) {
    if (!array) return;
    std::free(array->items);
    array->items = nullptr;
    array->count = 0;
}

ef_status ef_session_places(const ef_session* session, ef_int_array* out) {
    return guard("ef_session_places", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_places", "null argument");
        *out = ef_int_array{};
        ef_int_array result{};
        result.struct_size = sizeof(ef_int_array);
        try {
            fill_int32_array(session->game->places(), result.items, result.count);
        } catch (...) {
            ef_int_array_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_place_characters(const ef_session* session, ef_int_array* out) {
    return guard("ef_session_place_characters", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_place_characters", "null argument");
        *out = ef_int_array{};
        ef_int_array result{};
        result.struct_size = sizeof(ef_int_array);
        try {
            fill_int32_array(session->game->place_characters(), result.items, result.count);
        } catch (...) {
            ef_int_array_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_place_mode(const ef_session* session, int32_t* out) {
    return guard("ef_session_place_mode", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_place_mode", "null argument");
        *out = static_cast<std::int32_t>(session->game->place_mode());
        return EF_STATUS_OK;
    });
}

void ef_bytes_array_free(ef_bytes_array* array) {
    if (!array) return;
    if (array->items) {
        for (std::uint32_t i = 0; i < array->count; ++i) free_bytes(array->items[i]);
        std::free(array->items);
    }
    array->items = nullptr;
    array->count = 0;
}

ef_status ef_session_warnings(const ef_session* session, ef_bytes_array* out) {
    return guard("ef_session_warnings", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_warnings", "null argument");
        *out = ef_bytes_array{};
        ef_bytes_array result{};
        result.struct_size = sizeof(ef_bytes_array);
        try {
            fill_bytes_array(session->game->warnings(), result.items, result.count);
        } catch (...) {
            ef_bytes_array_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_variable(const ef_session* session, uint32_t index, int32_t* out) {
    return guard("ef_session_variable", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_variable", "null argument");
        *out = static_cast<std::int32_t>(session->game->variable(index));
        return EF_STATUS_OK;
    });
}

ef_status ef_session_named_variable(const ef_session* session, const char* name, size_t name_len,
                                    int32_t prefer_story, int32_t fallback, int32_t* out) {
    return guard("ef_session_named_variable", [&]() -> ef_status {
        if (session == nullptr || !session->game || name == nullptr || out == nullptr)
            return invalid_argument("ef_session_named_variable", "null argument");
        const std::string variable_name(name, name_len);
        *out = static_cast<std::int32_t>(
            session->game->named_variable(variable_name, prefer_story != 0,
                                          static_cast<nnn::Value>(fallback)));
        return EF_STATUS_OK;
    });
}

ef_status ef_session_set_story_variable(ef_session* session, const char* name, size_t name_len,
                                        int32_t value, int32_t* out) {
    return guard("ef_session_set_story_variable", [&]() -> ef_status {
        if (session == nullptr || !session->game || name == nullptr || out == nullptr)
            return invalid_argument("ef_session_set_story_variable", "null argument");
        const std::string variable_name(name, name_len);
        *out = session->game->set_story_variable(variable_name, static_cast<nnn::Value>(value)) ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_script_random_state(const ef_session* session, uint32_t* out) {
    return guard("ef_session_script_random_state", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_script_random_state", "null argument");
        *out = session->game->script_random_state();
        return EF_STATUS_OK;
    });
}

ef_status ef_session_set_script_random_state(ef_session* session, uint32_t state) {
    return guard("ef_session_set_script_random_state", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_set_script_random_state", "null session");
        session->game->set_script_random_state(state);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_take_system_save_request(ef_session* session, int32_t* out) {
    return guard("ef_session_take_system_save_request", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_take_system_save_request", "null argument");
        *out = session->game->take_system_save_request() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_take_notice(ef_session* session, uint32_t* out) {
    return guard("ef_session_take_notice", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_take_notice", "null argument");
        *out = session->game->take_notice();
        return EF_STATUS_OK;
    });
}

/* ------------------------------------------------------------------------- */
/* Textures                                                                   */
/* ------------------------------------------------------------------------- */

ef_status ef_session_load_texture(ef_session* session, const char* name, size_t name_len,
                                  ef_texture** out) {
    return guard("ef_session_load_texture", [&]() -> ef_status {
        if (session == nullptr || !session->game || name == nullptr || out == nullptr)
            return invalid_argument("ef_session_load_texture", "null argument");
        *out = nullptr;
        const std::string texture_name(name, name_len);
        std::shared_ptr<const emberfall::render::Texture> texture;
        try {
            texture = session->game->ui_texture(texture_name);
        } catch (const std::runtime_error& error) {
            const std::string_view message(error.what());
            if (message.rfind("Graphic absent", 0) == 0)
                return fail(EF_STATUS_NOT_FOUND, "ef_session_load_texture: " + std::string(message));
            throw;
        }
        if (!texture)
            return fail(EF_STATUS_NOT_FOUND, "ef_session_load_texture: texture not found");
        auto handle = std::make_unique<ef_texture>();
        handle->texture = std::move(texture);
        *out = handle.release();
        return EF_STATUS_OK;
    });
}

ef_status ef_texture_describe(const ef_texture* texture, ef_texture_desc* out) {
    return guard("ef_texture_describe", [&]() -> ef_status {
        if (texture == nullptr || !texture->texture || out == nullptr)
            return invalid_argument("ef_texture_describe", "null argument");
        *out = ef_texture_desc{};
        const auto& source = *texture->texture;
        ef_texture_desc result{};
        result.struct_size = sizeof(ef_texture_desc);
        try {
            result.name = make_bytes(source.name);
            result.source = make_bytes(source.source);
            result.canvas_width = static_cast<uint32_t>(source.canvas_width);
            result.canvas_height = static_cast<uint32_t>(source.canvas_height);
            result.content_x = source.content.x;
            result.content_y = source.content.y;
            result.content_width = source.content.width;
            result.content_height = source.content.height;
            result.has_mask = source.has_mask ? 1 : 0;
            result.width = source.pixels.width;
            result.height = source.pixels.height;
        } catch (...) {
            free_bytes(result.name);
            free_bytes(result.source);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_texture_copy_pixels(const ef_texture* texture, ef_rgba_image* out) {
    return guard("ef_texture_copy_pixels", [&]() -> ef_status {
        if (texture == nullptr || !texture->texture || out == nullptr)
            return invalid_argument("ef_texture_copy_pixels", "null argument");
        *out = ef_rgba_image{};
        const auto& pixels = texture->texture->pixels;
        ef_rgba_image result{};
        result.struct_size = sizeof(ef_rgba_image);
        result.width = pixels.width;
        result.height = pixels.height;
        try {
            result.rgba = make_bytes(pixels.rgba.data(), pixels.rgba.size());
        } catch (...) {
            ef_rgba_image_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

void ef_texture_free(ef_texture* texture) {
    try {
        delete texture;
    } catch (...) {
    }
}

} // extern "C"
