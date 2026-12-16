#include "emberfall_internal.hpp"

using namespace ef_detail;

extern "C" {

/* ------------------------------------------------------------------------- */
/* Audio events                                                               */
/* ------------------------------------------------------------------------- */

void ef_audio_event_array_free(ef_audio_event_array* array) {
    if (!array) return;
    if (array->items) {
        for (std::uint32_t i = 0; i < array->count; ++i) {
            auto& item = array->items[i];
            free_bytes(item.script);
            free_bytes(item.text);
            std::free(item.parameters);
        }
        std::free(array->items);
    }
    array->items = nullptr;
    array->count = 0;
}

ef_status ef_session_take_audio_events(ef_session* session, ef_audio_event_array* out) {
    return guard("ef_session_take_audio_events", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_take_audio_events", "null argument");
        *out = ef_audio_event_array{};
        const auto events = session->game->take_audio_events();
        ef_audio_event_array result{};
        result.struct_size = sizeof(ef_audio_event_array);
        try {
            if (events.size() > static_cast<std::size_t>(
                    std::numeric_limits<std::uint32_t>::max()))
                throw std::length_error("audio event count exceeds 32-bit");
            result.count = static_cast<std::uint32_t>(events.size());
            if (!events.empty()) {
                auto* items = static_cast<ef_audio_event*>(
                    std::calloc(events.size(), sizeof(ef_audio_event)));
                if (!items) throw std::bad_alloc();
                result.items = items;
                for (std::size_t i = 0; i < events.size(); ++i) {
                    const auto& event = events[i];
                    auto& item = items[i];
                    item.script = make_bytes(event.script);
                    item.word = event.word;
                    item.identify = event.command.identify;
                    item.opcode = event.command.opcode;
                    item.payload = static_cast<std::int32_t>(event.command.payload);
                    item.primary = static_cast<std::int32_t>(event.command.primary);
                    item.has_trailing = event.command.trailing.has_value() ? 1 : 0;
                    item.trailing = event.command.trailing
                        ? static_cast<std::int32_t>(*event.command.trailing)
                        : 0;
                    item.has_text = event.command.text.has_value() ? 1 : 0;
                    if (event.command.text) item.text = make_bytes(*event.command.text);
                    fill_int32_array(event.command.parameters, item.parameters, item.parameter_count);
                }
            }
        } catch (...) {
            ef_audio_event_array_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

/* ------------------------------------------------------------------------- */
/* Audio handle                                                               */
/* ------------------------------------------------------------------------- */

ef_status ef_session_audio(const ef_session* session, ef_audio** out) {
    return guard("ef_session_audio", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_audio", "null argument");
        *out = nullptr;
        auto handle = std::make_unique<ef_audio>();
        handle->game = session->game.get();
        *out = handle.release();
        return EF_STATUS_OK;
    });
}

void ef_audio_release(ef_audio* audio) {
    try {
        delete audio; // only the wrapper; the session stays owned by ef_session
    } catch (...) {
    }
}

ef_status ef_audio_pull(ef_audio* audio, int16_t* stereo, size_t frames) {
    return guard("ef_audio_pull", [&]() -> ef_status {
        if (audio == nullptr || !audio->game)
            return invalid_argument("ef_audio_pull", "null audio handle");
        if (stereo == nullptr && frames != 0)
            return invalid_argument("ef_audio_pull", "null stereo buffer");
        audio->game->audio().pull(stereo, frames);
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_sample_rate(const ef_audio* audio, uint32_t* out) {
    return guard("ef_audio_sample_rate", [&]() -> ef_status {
        if (audio == nullptr || !audio->game || out == nullptr)
            return invalid_argument("ef_audio_sample_rate", "null argument");
        *out = static_cast<std::uint32_t>(audio->game->audio().sample_rate());
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_set_volumes(ef_audio* audio, int32_t music, int32_t sound, int32_t voice,
                               int32_t effect_voice) {
    return guard("ef_audio_set_volumes", [&]() -> ef_status {
        if (audio == nullptr || !audio->game)
            return invalid_argument("ef_audio_set_volumes", "null audio handle");
        audio->game->audio().set_volumes(music, sound, voice, effect_voice);
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_set_master_volume(ef_audio* audio, int32_t volume) {
    return guard("ef_audio_set_master_volume", [&]() -> ef_status {
        if (audio == nullptr || !audio->game)
            return invalid_argument("ef_audio_set_master_volume", "null audio handle");
        audio->game->audio().set_master_volume(volume);
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_set_character_volume(ef_audio* audio, uint32_t index, int32_t steps,
                                        int32_t enabled) {
    return guard("ef_audio_set_character_volume", [&]() -> ef_status {
        if (audio == nullptr || !audio->game)
            return invalid_argument("ef_audio_set_character_volume", "null audio handle");
        audio->game->audio().set_character_volume(index, steps, enabled != 0);
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_set_system_voice_selection(ef_audio* audio, uint32_t index) {
    return guard("ef_audio_set_system_voice_selection", [&]() -> ef_status {
        if (audio == nullptr || !audio->game)
            return invalid_argument("ef_audio_set_system_voice_selection", "null audio handle");
        audio->game->audio().set_system_voice_selection(index);
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_set_voice_off(ef_audio* audio, const uint32_t flags[32]) {
    return guard("ef_audio_set_voice_off", [&]() -> ef_status {
        if (audio == nullptr || !audio->game || flags == nullptr)
            return invalid_argument("ef_audio_set_voice_off", "null argument");
        std::array<nnn::Word, 32> values{};
        for (std::size_t i = 0; i < values.size(); ++i)
            values[i] = static_cast<nnn::Word>(flags[i]);
        audio->game->audio().set_voice_off(values);
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_apply_runtime_parameters(ef_audio* audio) {
    return guard("ef_audio_apply_runtime_parameters", [&]() -> ef_status {
        if (audio == nullptr || !audio->game)
            return invalid_argument("ef_audio_apply_runtime_parameters", "null audio handle");
        audio->game->apply_runtime_parameters();
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_get_stats(const ef_audio* audio, ef_audio_stats* out) {
    return guard("ef_audio_get_stats", [&]() -> ef_status {
        if (audio == nullptr || !audio->game || out == nullptr)
            return invalid_argument("ef_audio_get_stats", "null argument");
        const nnn::audio::Statistics stats = audio->game->audio().stats();
        ef_audio_stats result{};
        result.struct_size = sizeof(ef_audio_stats);
        result.events = stats.events;
        result.plays = stats.plays;
        result.controls = stats.controls;
        result.decoded = stats.decoded;
        result.cache_hits = stats.cache_hits;
        result.missing = stats.missing;
        result.errors = stats.errors;
        result.output_frames = stats.output_frames;
        result.nonzero_frames = stats.nonzero_frames;
        result.clipped_frames = stats.clipped_frames;
        result.music_frames = stats.music_frames;
        result.voice_frames = stats.voice_frames;
        result.sound_frames = stats.sound_frames;
        result.overlapping_frames = stats.overlapping_frames;
        result.music_segment_changes = stats.music_segment_changes;
        result.music_loops = stats.music_loops;
        result.peak = static_cast<std::int32_t>(stats.peak);
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_save_snapshot(const ef_audio* audio, ef_bytes* out) {
    return guard("ef_audio_save_snapshot", [&]() -> ef_status {
        if (audio == nullptr || !audio->game || out == nullptr)
            return invalid_argument("ef_audio_save_snapshot", "null argument");
        *out = ef_bytes{};
        nnn::snapshot::Writer writer;
        audio->game->audio().save_snapshot(writer);
        *out = make_bytes(writer.bytes.data(), writer.bytes.size());
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_load_snapshot(ef_audio* audio, const uint8_t* data, size_t len,
                                 int32_t keep_music_position, int32_t has_jump_voice_mask,
                                 uint32_t jump_voice_mask, int32_t finish_script_fades,
                                 int32_t restart_music) {
    return guard("ef_audio_load_snapshot", [&]() -> ef_status {
        if (audio == nullptr || !audio->game || data == nullptr)
            return invalid_argument("ef_audio_load_snapshot", "null argument");
        nnn::snapshot::Reader reader(data, len);
        const std::optional<unsigned> jump = has_jump_voice_mask
            ? std::optional<unsigned>(static_cast<unsigned>(jump_voice_mask))
            : std::nullopt;
        audio->game->audio().load_snapshot(reader, keep_music_position != 0, jump,
                                           finish_script_fades != 0, restart_music != 0);
        return EF_STATUS_OK;
    });
}

ef_status ef_audio_inspect_snapshot(const uint8_t* data, size_t len) {
    return guard("ef_audio_inspect_snapshot", [&]() -> ef_status {
        if (data == nullptr)
            return invalid_argument("ef_audio_inspect_snapshot", "null data");
        nnn::snapshot::Reader reader(data, len);
        nnn::audio::GameAudio::inspect_snapshot(reader);
        return EF_STATUS_OK;
    });
}

} // extern "C"
