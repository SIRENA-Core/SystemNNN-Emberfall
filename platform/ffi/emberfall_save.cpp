#include "emberfall_internal.hpp"

#include <filesystem>

using namespace ef_detail;

extern "C" {

/* ------------------------------------------------------------------------- */
/* Session snapshots                                                          */
/* ------------------------------------------------------------------------- */

ef_status ef_session_snapshot(ef_session* session, ef_bytes* out) {
    return guard("ef_session_snapshot", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_snapshot", "null argument");
        *out = ef_bytes{};
        const nnn::snapshot::Bytes bytes = session->game->snapshot();
        *out = make_bytes(bytes.data(), bytes.size());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_inspect_snapshot(const uint8_t* data, size_t len,
                                      ef_snapshot_verify_cb verify, void* user) {
    return guard("ef_session_inspect_snapshot", [&]() -> ef_status {
        if (data == nullptr)
            return invalid_argument("ef_session_inspect_snapshot", "null data");
        nnn::snapshot::Reader reader(data, len);
        if (verify) {
            emberfall::scene::GameSession::inspect_snapshot(reader, make_verify(verify, user));
        } else {
            emberfall::scene::GameSession::inspect_snapshot(reader);
        }
        return EF_STATUS_OK;
    });
}

ef_status ef_session_restore_snapshot(ef_session* session, const uint8_t* data, size_t len,
                                      ef_snapshot_verify_cb verify, void* user,
                                      int32_t keep_music_position,
                                      int32_t migrate_legacy_system_variables, int32_t restart_music) {
    return guard("ef_session_restore_snapshot", [&]() -> ef_status {
        if (session == nullptr || !session->game || data == nullptr)
            return invalid_argument("ef_session_restore_snapshot", "null argument");
        const nnn::snapshot::Bytes bytes(data, data + len);
        if (verify) {
            session->game->restore_snapshot(bytes, make_verify(verify, user),
                                            keep_music_position != 0,
                                            migrate_legacy_system_variables != 0,
                                            restart_music != 0);
        } else {
            session->game->restore_snapshot(bytes, {}, keep_music_position != 0,
                                            migrate_legacy_system_variables != 0,
                                            restart_music != 0);
        }
        return EF_STATUS_OK;
    });
}

/* ------------------------------------------------------------------------- */
/* PC saves                                                                   */
/* ------------------------------------------------------------------------- */

ef_status ef_session_restore_pc_save(ef_session* session, const uint8_t* data, size_t len) {
    return guard("ef_session_restore_pc_save", [&]() -> ef_status {
        if (session == nullptr || !session->game || data == nullptr)
            return invalid_argument("ef_session_restore_pc_save", "null argument");
        const std::vector<nnn::Byte> bytes(data, data + len);
        session->game->restore_pc_save(bytes);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_load_pc_save_candidate(ef_session* session, const uint8_t* data, size_t len,
                                            const ef_session* previous) {
    return guard("ef_session_load_pc_save_candidate", [&]() -> ef_status {
        if (session == nullptr || !session->game || data == nullptr)
            return invalid_argument("ef_session_load_pc_save_candidate", "null argument");
        if (previous && !previous->game)
            return invalid_argument("ef_session_load_pc_save_candidate", "invalid previous session");
        const std::vector<nnn::Byte> bytes(data, data + len);
        session->game->load_pc_save_candidate(bytes, previous ? previous->game.get() : nullptr);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_export_pc_save(ef_session* session, const uint32_t* pixels, uint32_t pixel_count,
                                    int32_t width, int32_t height, ef_bytes* out) {
    return guard("ef_session_export_pc_save", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_export_pc_save", "null argument");
        if (pixels == nullptr && pixel_count != 0)
            return invalid_argument("ef_session_export_pc_save", "null pixels");
        *out = ef_bytes{};
        std::vector<std::uint32_t> picture;
        if (pixel_count != 0) picture.assign(pixels, pixels + pixel_count);
        const std::vector<nnn::Byte> bytes =
            session->game->export_pc_save(picture, static_cast<int>(width), static_cast<int>(height));
        *out = make_bytes(bytes.data(), bytes.size());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_export_presented_pc_save(ef_session* session, ef_bytes* out) {
    return guard("ef_session_export_presented_pc_save", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_export_presented_pc_save", "null argument");
        *out = ef_bytes{};
        const std::vector<nnn::Byte> bytes = session->game->export_presented_pc_save();
        *out = make_bytes(bytes.data(), bytes.size());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_save_slot_art(const ef_session* session, int32_t* out) {
    return guard("ef_session_save_slot_art", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_save_slot_art", "null argument");
        *out = static_cast<std::int32_t>(session->game->save_slot_art());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_pc_save_layout(const ef_session* session, ef_pc_save_layout* out) {
    return guard("ef_session_pc_save_layout", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_pc_save_layout", "null argument");
        const auto layout = session->game->pc_save_layout();
        ef_pc_save_layout result{};
        result.struct_size = sizeof(ef_pc_save_layout);
        result.render_layers = static_cast<uint32_t>(layout.render_layers);
        result.layer_limit = static_cast<uint32_t>(layout.layer_limit);
        result.layer_records = static_cast<uint32_t>(layout.layer_records);
        result.message_width = static_cast<uint64_t>(layout.message_width);
        result.loaded_message_width = static_cast<uint64_t>(layout.loaded_message_width);
        result.source = static_cast<std::int32_t>(layout.source);
        *out = result;
        return EF_STATUS_OK;
    });
}

void ef_pc_save_preview_free(ef_pc_save_preview* preview) {
    if (!preview) return;
    free_bytes(preview->summary);
    std::free(preview->pixels);
    std::free(preview->vars);
    *preview = ef_pc_save_preview{};
}

ef_status ef_session_inspect_pc_save(const uint8_t* data, size_t len, size_t picture_budget,
                                     ef_pc_save_preview* out) {
    return guard("ef_session_inspect_pc_save", [&]() -> ef_status {
        if (data == nullptr || out == nullptr)
            return invalid_argument("ef_session_inspect_pc_save", "null argument");
        *out = ef_pc_save_preview{};
        const std::vector<nnn::Byte> bytes(data, data + len);
        const auto preview = emberfall::scene::GameSession::inspect_pc_save(bytes, picture_budget);
        ef_pc_save_preview result{};
        result.struct_size = sizeof(ef_pc_save_preview);
        try {
            for (std::size_t i = 0; i < 7; ++i)
                result.time[i] = static_cast<std::int32_t>(preview.time[i]);
            result.artwork = static_cast<std::int32_t>(preview.artwork);
            result.width = static_cast<std::int32_t>(preview.width);
            result.height = static_cast<std::int32_t>(preview.height);
            result.summary = make_bytes(preview.summary);
            if (!preview.pixels.empty()) {
                if (preview.pixels.size() > static_cast<std::size_t>(
                        std::numeric_limits<std::uint32_t>::max()) ||
                    preview.pixels.size() > std::numeric_limits<std::size_t>::max() / sizeof(uint32_t))
                    throw std::length_error("thumbnail exceeds 32-bit pixel count");
                auto* pixels = static_cast<std::uint32_t*>(
                    std::malloc(preview.pixels.size() * sizeof(std::uint32_t)));
                if (!pixels) throw std::bad_alloc();
                result.pixels = pixels;
                result.pixel_count = static_cast<std::uint32_t>(preview.pixels.size());
                std::memcpy(pixels, preview.pixels.data(),
                            preview.pixels.size() * sizeof(std::uint32_t));
            }
            fill_int32_array(preview.vars, result.vars, result.var_count);
        } catch (...) {
            ef_pc_save_preview_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_pc_save_versions(const char* utf8_root, int32_t analyze_executable, int32_t out[2]) {
    return guard("ef_pc_save_versions", [&]() -> ef_status {
        if (utf8_root == nullptr || out == nullptr)
            return invalid_argument("ef_pc_save_versions", "null argument");
        const auto versions = emberfall::scene::GameSession::pc_system_save_versions(
            std::filesystem::u8path(utf8_root), analyze_executable != 0);
        out[0] = static_cast<std::int32_t>(versions[0]);
        out[1] = static_cast<std::int32_t>(versions[1]);
        return EF_STATUS_OK;
    });
}

ef_status ef_pc_save_format(const char* utf8_root, int32_t analyze_executable, int32_t out[2]) {
    return guard("ef_pc_save_format", [&]() -> ef_status {
        if (utf8_root == nullptr || out == nullptr)
            return invalid_argument("ef_pc_save_format", "null argument");
        const auto format = emberfall::scene::GameSession::pc_system_save_format(
            std::filesystem::u8path(utf8_root), analyze_executable != 0);
        out[0] = static_cast<std::int32_t>(format[0]);
        out[1] = static_cast<std::int32_t>(format[1]);
        return EF_STATUS_OK;
    });
}

} // extern "C"
