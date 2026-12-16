#include "emberfall_internal.hpp"

#include <filesystem>

using namespace ef_detail;

namespace ef_detail {

namespace {

thread_local std::string g_last_error;

} // namespace

void clear_error() { g_last_error.clear(); }

ef_status fail(ef_status status, const std::string& message) {
    g_last_error = message;
    return status;
}

std::uint8_t* alloc_copy(const void* data, std::size_t len) {
    if (len == 0) return nullptr;
    auto* copy = static_cast<std::uint8_t*>(std::malloc(len));
    if (!copy) throw std::bad_alloc();
    if (data) std::memcpy(copy, data, len);
    return copy;
}

ef_bytes make_bytes(const void* data, std::size_t len) {
    return ef_bytes{alloc_copy(data, len), len};
}

ef_bytes make_bytes(const std::string& text) {
    return make_bytes(text.data(), text.size());
}

ef_bytes make_bytes(const std::vector<std::uint8_t>& bytes) {
    return make_bytes(bytes.data(), bytes.size());
}

void free_bytes(ef_bytes& span) noexcept {
    if (span.data) std::free(const_cast<std::uint8_t*>(span.data));
    span.data = nullptr;
    span.len = 0;
}

void fill_bytes_array(const std::vector<std::string>& source, ef_bytes*& items, std::uint32_t& count) {
    if (source.size() > static_cast<std::size_t>(std::numeric_limits<std::uint32_t>::max()))
        throw std::length_error("array exceeds 32-bit item count");
    count = static_cast<std::uint32_t>(source.size());
    items = nullptr;
    if (source.empty()) return;
    auto* result = static_cast<ef_bytes*>(std::calloc(source.size(), sizeof(ef_bytes)));
    if (!result) throw std::bad_alloc();
    items = result;
    for (std::size_t i = 0; i < source.size(); ++i) result[i] = make_bytes(source[i]);
}

void free_bytes_array(ef_bytes* items, std::uint32_t count) noexcept {
    if (!items) return;
    for (std::uint32_t i = 0; i < count; ++i)
        if (items[i].data) std::free(const_cast<std::uint8_t*>(items[i].data));
    std::free(items);
}

void fill_modal_rows(const std::vector<emberfall::scene::ScriptModalRow>& source,
                     ef_modal_row*& rows, std::uint32_t& count) {
    if (source.size() > static_cast<std::size_t>(std::numeric_limits<std::uint32_t>::max()))
        throw std::length_error("array exceeds 32-bit item count");
    count = static_cast<std::uint32_t>(source.size());
    rows = nullptr;
    if (source.empty()) return;
    auto* result = static_cast<ef_modal_row*>(std::calloc(source.size(), sizeof(ef_modal_row)));
    if (!result) throw std::bad_alloc();
    rows = result;
    for (std::size_t i = 0; i < source.size(); ++i) {
        const auto& row = source[i];
        result[i].id = row.id;
        result[i].flags = row.flags;
        result[i].label = make_bytes(row.label);
        result[i].asset = make_bytes(row.asset);
        result[i].detail = make_bytes(row.detail);
    }
}

void fill_surface(const emberfall::render::Surface& source, ef_surface& out) {
    out = ef_surface{};
    out.struct_size = sizeof(ef_surface);
    out.width = source.width;
    out.height = source.height;
    out.rgb = make_bytes(source.rgb.data(), source.rgb.size());
}

void fill_frame_state(const emberfall::scene::FrameState& source, ef_frame_state& out) {
    out = ef_frame_state{};
    out.struct_size = sizeof(ef_frame_state);
    out.wait = static_cast<std::int32_t>(source.wait);
    out.end_reason = static_cast<std::int32_t>(source.end_reason);
    out.script = make_bytes(source.script);
    out.error = make_bytes(source.error);
    out.word = source.word;

    auto& dialogue = out.dialogue;
    dialogue.struct_size = sizeof(ef_dialogue_state);
    dialogue.script = make_bytes(source.dialogue.script);
    dialogue.speaker = make_bytes(source.dialogue.speaker);
    dialogue.raw_bytes = make_bytes(source.dialogue.raw_bytes);
    dialogue.display_bytes = make_bytes(source.dialogue.display_bytes);
    dialogue.message_id = source.dialogue.message_id;
    dialogue.table_index = source.dialogue.table_index;
    dialogue.command = source.dialogue.command;
    dialogue.layout_command = source.dialogue.layout_command;
    dialogue.sequence = source.dialogue.sequence;
    dialogue.window_type = source.dialogue.window_type;
    dialogue.font_type = source.dialogue.font_type;
    dialogue.effect_type = source.dialogue.effect_type;
    dialogue.window_visible = source.dialogue.window_visible ? 1 : 0;

    out.remaining_frames = source.remaining_frames;
    out.choice_limit_ms = source.choice_limit_ms;
    out.choice_remaining_ms = source.choice_remaining_ms;
    out.choice_timed_out = source.choice_timed_out ? 1 : 0;
    out.config_mask = source.config_mask;
    out.demo_mode = source.demo_mode;
    out.script_cursor = source.script_cursor;
    out.script_mouse = source.script_mouse;
    out.film_name = make_bytes(source.film_name);
    out.story_name = make_bytes(source.story_name);
    out.movie = source.movie;

    out.has_selection = source.selection.has_value() ? 1 : 0;
    if (source.selection) {
        const auto& selection = *source.selection;
        auto& target = out.selection;
        target.struct_size = sizeof(ef_selection);
        fill_bytes_array(selection.options, target.options, target.option_count);
        fill_bytes_array(selection.messages, target.messages, target.message_count);
        target.time_limit = static_cast<std::int32_t>(selection.time_limit);
        target.auto_select = static_cast<std::int32_t>(selection.auto_select);
        target.special = static_cast<std::int32_t>(selection.special);
        target.serial = static_cast<std::int32_t>(selection.serial);
    }

    out.has_modal = source.modal.has_value() ? 1 : 0;
    if (source.modal) {
        const auto& modal = *source.modal;
        auto& target = out.modal;
        target.struct_size = sizeof(ef_modal);
        target.mode = static_cast<std::int32_t>(modal.mode);
        target.has_return_mode = modal.return_mode.has_value() ? 1 : 0;
        target.return_mode = modal.return_mode ? static_cast<std::int32_t>(*modal.return_mode) : 0;
        target.request = modal.request;
        fill_int32_array(modal.arguments, target.arguments, target.argument_count);
        fill_bytes_array(modal.text, target.text, target.text_count);
        fill_int32_array(modal.byte_limits, target.byte_limits, target.byte_limit_count);
        target.page = modal.page;
        target.pages = modal.pages;
        target.group = modal.group;
        target.selection = modal.selection;
        target.balance = modal.balance;
        fill_modal_rows(modal.rows, target.rows, target.row_count);
        if (modal.chart) target.chart = new ef_chart{modal.chart};
    }
}

std::function<bool(const emberfall::scene::FrameState&)> make_verify(ef_snapshot_verify_cb verify, void* user) {
    if (!verify) return {};
    return [verify, user](const emberfall::scene::FrameState& state) {
        ef_frame_state dto{};
        try {
            fill_frame_state(state, dto);
        } catch (...) {
            ef_frame_state_free(&dto);
            throw;
        }
        std::int32_t accepted = 0;
        try {
            accepted = verify(user, &dto);
        } catch (...) {
            ef_frame_state_free(&dto);
            throw;
        }
        ef_frame_state_free(&dto);
        return accepted != 0;
    };
}

emberfall::scene::SessionOptions build_options(const ef_session_options* options) {
    emberfall::scene::SessionOptions mapped;
    if (!options) return mapped;
    mapped.width = options->width;
    mapped.height = options->height;
    mapped.frame_ms = options->frame_ms;
    mapped.cache_bytes = options->cache_bytes == 0
        ? std::size_t{96U} * 1024U * 1024U
        : static_cast<std::size_t>(options->cache_bytes);
    mapped.entry = (options->entry && options->entry[0] != '\0') ? options->entry : "sys.spt";
    mapped.standalone_script = options->standalone_script != 0;

    const auto& audio = options->audio;
    mapped.audio.sample_rate = audio.sample_rate;
    mapped.audio.music_volume = audio.music_volume;
    mapped.audio.sound_volume = audio.sound_volume;
    mapped.audio.voice_volume = audio.voice_volume;
    mapped.audio.effect_voice_volume = audio.effect_voice_volume;
    mapped.audio.character_volume_step = audio.character_volume_step;
    mapped.audio.default_music_fade_in = audio.default_music_fade_in;
    mapped.audio.default_music_fade_out = audio.default_music_fade_out;
    mapped.audio.record_events = audio.record_events != 0;
    mapped.audio.cache_bytes = static_cast<std::size_t>(audio.cache_bytes);
    mapped.audio.master_volume = audio.master_volume;
    mapped.audio.system_sound_volume = audio.system_sound_volume;
    mapped.audio.enabled = audio.enabled != 0;
    mapped.audio.directsound_gain = audio.directsound_gain != 0;

    mapped.queue_audio_events = options->queue_audio_events != 0;
    if (options->runtime) mapped.runtime = options->runtime->context;
    if (options->replay_film_count > 0) {
        mapped.replay_films.reserve(options->replay_film_count);
        for (std::uint32_t i = 0; i < options->replay_film_count; ++i)
            mapped.replay_films.push_back(static_cast<nnn::Word>(options->replay_films[i]));
    }
    mapped.replay_hidden_layers = options->replay_hidden_layers;
    if (options->has_random_seed) mapped.random_seed = static_cast<std::uint32_t>(options->random_seed);
    mapped.analyze_executable = options->analyze_executable != 0;

    const auto& callbacks = options->callbacks;
    if (callbacks.filename_encoder) {
        const auto encode = callbacks.filename_encoder;
        void* const user = callbacks.user;
        mapped.filename_encoder = [encode, user](const std::string& utf8) -> std::optional<std::string> {
            if (utf8.size() > static_cast<std::size_t>(std::numeric_limits<std::int32_t>::max()))
                return std::nullopt;
            const std::int32_t required = encode(user, utf8.data(), utf8.size(), nullptr, 0);
            if (required < 0) return std::nullopt;
            std::string encoded(static_cast<std::size_t>(required), '\0');
            if (required == 0) return encoded;
            const std::int32_t written =
                encode(user, utf8.data(), utf8.size(), encoded.data(), encoded.size());
            if (written < 0) return std::nullopt;
            if (static_cast<std::size_t>(written) > encoded.size()) return std::nullopt;
            encoded.resize(static_cast<std::size_t>(written));
            return encoded;
        };
    }
    if (callbacks.local_clock) {
        const auto clock = callbacks.local_clock;
        void* const user = callbacks.user;
        mapped.local_clock = [clock, user]() {
            emberfall::scene::ScriptClockSample sample{};
            std::int32_t date = 0, milliseconds = 0;
            if (clock(user, &date, &milliseconds) == 1) {
                sample.date = date;
                sample.milliseconds = milliseconds;
            }
            return sample;
        };
    }
    if (callbacks.script_debug_output) {
        const auto output = callbacks.script_debug_output;
        void* const user = callbacks.user;
        mapped.script_debug_output = [output, user](std::string_view message) {
            static constexpr char empty_message[] = "";
            output(user, message.empty() ? empty_message : message.data(), message.size());
        };
    }
    return mapped;
}

} // namespace ef_detail

extern "C" {

uint32_t ef_abi_version(void) {
    return EF_ABI_VERSION;
}

const char* ef_version_string(void) {
    return "emberfall-c/2 phase1";
}

const char* ef_last_error(void) {
    return g_last_error.c_str();
}

void ef_bytes_free(ef_bytes bytes) {
    if (bytes.data == nullptr) return;
    std::free(const_cast<uint8_t*>(bytes.data));
}

/* ------------------------------------------------------------------------- */
/* Runtime                                                                    */
/* ------------------------------------------------------------------------- */

ef_status ef_runtime_create(const char* utf8_root, ef_runtime** out) {
    return guard("ef_runtime_create", [&]() -> ef_status {
        if (utf8_root == nullptr || out == nullptr)
            return invalid_argument("ef_runtime_create", "null argument");
        *out = nullptr;
        auto context = std::make_shared<nnn::RuntimeContext>(std::filesystem::u8path(utf8_root));
        auto handle = std::make_unique<ef_runtime>();
        handle->context = std::move(context);
        *out = handle.release();
        return EF_STATUS_OK;
    });
}

ef_status ef_runtime_fork(const ef_runtime* runtime, ef_runtime** out) {
    return guard("ef_runtime_fork", [&]() -> ef_status {
        if (runtime == nullptr || runtime->context == nullptr || out == nullptr)
            return invalid_argument("ef_runtime_fork", "null argument");
        *out = nullptr;
        auto context = runtime->context->fork();
        auto handle = std::make_unique<ef_runtime>();
        handle->context = std::move(context);
        *out = handle.release();
        return EF_STATUS_OK;
    });
}

void ef_runtime_free(ef_runtime* runtime) {
    try {
        delete runtime; // deleting nullptr is well-defined
    } catch (...) {
    }
}

void ef_param_array_free(ef_param_array* array) {
    if (!array) return;
    std::free(array->items);
    array->items = nullptr;
    array->count = 0;
}

ef_status ef_runtime_get_parameter(const ef_runtime* runtime, uint32_t id, int32_t* value, int32_t* has_value) {
    return guard("ef_runtime_get_parameter", [&]() -> ef_status {
        if (runtime == nullptr || runtime->context == nullptr || value == nullptr || has_value == nullptr)
            return invalid_argument("ef_runtime_get_parameter", "null argument");
        nnn::Value read = 0;
        const bool found = runtime->context->get_system_parameter(static_cast<nnn::Word>(id), read);
        *has_value = found ? 1 : 0;
        if (found) *value = static_cast<std::int32_t>(read);
        return EF_STATUS_OK;
    });
}

ef_status ef_runtime_set_parameter(ef_runtime* runtime, uint32_t id, int32_t value, int32_t* accepted) {
    return guard("ef_runtime_set_parameter", [&]() -> ef_status {
        if (runtime == nullptr || runtime->context == nullptr || accepted == nullptr)
            return invalid_argument("ef_runtime_set_parameter", "null argument");
        const bool ok = runtime->context->set_system_parameter(
            static_cast<nnn::Word>(id), static_cast<nnn::Value>(value));
        *accepted = ok ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_runtime_update_parameters(ef_runtime* runtime, const ef_param* items, uint32_t count,
                                       int32_t* accepted) {
    return guard("ef_runtime_update_parameters", [&]() -> ef_status {
        if (runtime == nullptr || runtime->context == nullptr || accepted == nullptr)
            return invalid_argument("ef_runtime_update_parameters", "null argument");
        if (items == nullptr && count != 0)
            return invalid_argument("ef_runtime_update_parameters", "null items");
        std::vector<std::pair<nnn::Word, nnn::Value>> values;
        values.reserve(count);
        for (std::uint32_t i = 0; i < count; ++i)
            values.emplace_back(static_cast<nnn::Word>(items[i].id),
                                static_cast<nnn::Value>(items[i].value));
        const bool ok = runtime->context->update_system_parameters(values);
        *accepted = ok ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_runtime_snapshot_parameters(const ef_runtime* runtime, ef_param_array* out) {
    return guard("ef_runtime_snapshot_parameters", [&]() -> ef_status {
        if (runtime == nullptr || runtime->context == nullptr || out == nullptr)
            return invalid_argument("ef_runtime_snapshot_parameters", "null argument");
        *out = ef_param_array{};
        const auto parameters = runtime->context->snapshot_parameters();
        std::vector<ef_param> collected;
        const nnn::Word limit = nnn::NNNPARAM_CHARAVOICEVOLUME + nnn::runtime_character_volume_count;
        for (nnn::Word id = 0; id < limit; ++id) {
            if (!nnn::RuntimeParameters::contains(id)) continue;
            nnn::Value value = 0;
            if (!parameters.get(id, value)) continue;
            collected.push_back(ef_param{static_cast<uint32_t>(id), static_cast<int32_t>(value)});
        }
        ef_param_array result{};
        result.struct_size = sizeof(ef_param_array);
        if (collected.size() > static_cast<std::size_t>(std::numeric_limits<std::uint32_t>::max()))
            throw std::length_error("parameter snapshot too large");
        result.count = static_cast<std::uint32_t>(collected.size());
        if (!collected.empty()) {
            auto* items = static_cast<ef_param*>(std::malloc(collected.size() * sizeof(ef_param)));
            if (!items) throw std::bad_alloc();
            result.items = items;
            std::memcpy(items, collected.data(), collected.size() * sizeof(ef_param));
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

/* ------------------------------------------------------------------------- */
/* Options and input initialization                                           */
/* ------------------------------------------------------------------------- */

void ef_session_options_init(ef_session_options* options) {
    if (!options) return;
    *options = ef_session_options{};
    options->struct_size = sizeof(ef_session_options);
    options->width = 0;
    options->height = 0;
    options->frame_ms = 0;
    options->cache_bytes = 96ULL * 1024ULL * 1024ULL;
    options->entry = "sys.spt";
    options->standalone_script = 0;
    options->audio.sample_rate = 44100;
    options->audio.music_volume = 80;
    options->audio.sound_volume = 80;
    options->audio.voice_volume = 80;
    options->audio.effect_voice_volume = 80;
    options->audio.character_volume_step = 2;
    options->audio.default_music_fade_in = -1;
    options->audio.default_music_fade_out = -1;
    options->audio.record_events = 0;
    options->audio.cache_bytes = 64ULL * 1024ULL * 1024ULL;
    options->audio.master_volume = 100;
    options->audio.system_sound_volume = -1;
    options->audio.enabled = 1;
    options->audio.directsound_gain = 0;
    options->queue_audio_events = 1;
    options->runtime = nullptr;
    options->replay_films = nullptr;
    options->replay_film_count = 0;
    options->replay_hidden_layers = 0;
    options->random_seed = 0;
    options->has_random_seed = 0;
    options->analyze_executable = 1;
    options->callbacks.filename_encoder = nullptr;
    options->callbacks.local_clock = nullptr;
    options->callbacks.script_debug_output = nullptr;
    options->callbacks.user = nullptr;
}

void ef_input_init(ef_input* input) {
    if (!input) return;
    *input = ef_input{};
    input->struct_size = sizeof(ef_input);
    input->expire_choices = 1;
}

/* ------------------------------------------------------------------------- */
/* FrameState DTO lifecycle                                                   */
/* ------------------------------------------------------------------------- */

void ef_frame_state_free(ef_frame_state* state) {
    if (!state) return;
    try {
        free_bytes(state->script);
        free_bytes(state->error);
        free_bytes(state->dialogue.script);
        free_bytes(state->dialogue.speaker);
        free_bytes(state->dialogue.raw_bytes);
        free_bytes(state->dialogue.display_bytes);
        free_bytes(state->film_name);
        free_bytes(state->story_name);

        free_bytes_array(state->selection.options, state->selection.option_count);
        free_bytes_array(state->selection.messages, state->selection.message_count);

        std::free(state->modal.arguments);
        free_bytes_array(state->modal.text, state->modal.text_count);
        std::free(state->modal.byte_limits);
        if (state->modal.rows) {
            for (std::uint32_t i = 0; i < state->modal.row_count; ++i) {
                free_bytes(state->modal.rows[i].label);
                free_bytes(state->modal.rows[i].asset);
                free_bytes(state->modal.rows[i].detail);
            }
            std::free(state->modal.rows);
        }
        ef_chart_free(state->modal.chart);
        *state = ef_frame_state{};
    } catch (...) {
    }
}

void ef_chart_free(ef_chart* chart) {
    try {
        delete chart;
    } catch (...) {
    }
}

/* ------------------------------------------------------------------------- */
/* Session lifecycle, stepping and state                                      */
/* ------------------------------------------------------------------------- */

namespace {

ef_status validate_options(const char* name, const ef_session_options* options) {
    if (!options) return EF_STATUS_OK;
    if (options->struct_size < sizeof(ef_session_options))
        return invalid_argument(name, "options struct_size is too small");
    if (options->runtime && !options->runtime->context)
        return invalid_argument(name, "options runtime handle is invalid");
    if (options->replay_film_count > 0) {
        if (!options->replay_films)
            return invalid_argument(name, "options replay_films is null");
        for (std::uint32_t i = 0; i < options->replay_film_count; ++i)
            if (options->replay_films[i] < 0)
                return invalid_argument(name, "negative replay film label");
    }
    return EF_STATUS_OK;
}

ef_status map_input(const char* name, const ef_input* input, emberfall::scene::InputState& state) {
    state = emberfall::scene::InputState{};
    if (!input) return EF_STATUS_OK;
    if (input->struct_size < sizeof(ef_input))
        return invalid_argument(name, "input struct_size is too small");
    state.mouse_x = input->mouse_x;
    state.mouse_y = input->mouse_y;
    state.advance = input->advance != 0;
    state.held = input->held != 0;
    state.choice = static_cast<unsigned>(input->choice);
    if (input->has_skip) state.skip = input->skip != 0;
    state.play_movies = input->play_movies != 0;
    state.expire_choices = input->expire_choices != 0;
    state.legacy_calculations = input->legacy_calculations != 0;
    state.recorded_clock = input->recorded_clock != 0;
    if (input->has_clock_sample)
        state.clock_sample = emberfall::scene::ScriptClockSample{input->clock_date, input->clock_milliseconds};
    return EF_STATUS_OK;
}

} // namespace

ef_status ef_session_create(const char* utf8_root, const ef_session_options* options, ef_session** out) {
    return guard("ef_session_create", [&]() -> ef_status {
        if (utf8_root == nullptr || utf8_root[0] == '\0' || out == nullptr)
            return invalid_argument("ef_session_create", "null or empty argument");
        *out = nullptr;
        if (auto status = validate_options("ef_session_create", options); status != EF_STATUS_OK)
            return status;
        auto mapped = build_options(options);
        auto game = std::make_unique<emberfall::scene::GameSession>(
            std::filesystem::u8path(utf8_root), std::move(mapped));
        auto handle = std::make_unique<ef_session>();
        handle->game = std::move(game);
        *out = handle.release();
        return EF_STATUS_OK;
    });
}

ef_status ef_session_create_ui_preview(const char* utf8_root, const ef_session_options* options,
                                       const ef_session* asset_peer, ef_session** out) {
    return guard("ef_session_create_ui_preview", [&]() -> ef_status {
        if (utf8_root == nullptr || utf8_root[0] == '\0' || out == nullptr)
            return invalid_argument("ef_session_create_ui_preview", "null or empty argument");
        if (asset_peer && !asset_peer->game)
            return invalid_argument("ef_session_create_ui_preview", "invalid asset peer");
        *out = nullptr;
        if (auto status = validate_options("ef_session_create_ui_preview", options); status != EF_STATUS_OK)
            return status;
        auto mapped = build_options(options);
        auto game = emberfall::scene::GameSession::create_ui_preview(
            std::filesystem::u8path(utf8_root), std::move(mapped),
            asset_peer ? asset_peer->game.get() : nullptr);
        if (!game) return fail(EF_STATUS_UNKNOWN, "ef_session_create_ui_preview: session was not created");
        auto handle = std::make_unique<ef_session>();
        handle->game = std::move(game);
        *out = handle.release();
        return EF_STATUS_OK;
    });
}

void ef_session_destroy(ef_session* session) {
    guard_void("ef_session_destroy", [session] { delete session; });
}

ef_status ef_session_step(ef_session* session, uint32_t elapsed_ms, const ef_input* input) {
    return guard("ef_session_step", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_step", "null session");
        emberfall::scene::InputState state;
        if (auto status = map_input("ef_session_step", input, state); status != EF_STATUS_OK)
            return status;
        session->game->step_frame(elapsed_ms, state);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_step_timing(ef_session* session, uint32_t elapsed_ms, uint32_t animation_ms,
                                 const ef_input* input, ef_overlap_capture_cb capture, void* user) {
    return guard("ef_session_step_timing", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_step_timing", "null session");
        emberfall::scene::InputState state;
        if (auto status = map_input("ef_session_step_timing", input, state); status != EF_STATUS_OK)
            return status;
        const emberfall::scene::FrameTiming timing{elapsed_ms, animation_ms};
        if (capture) {
            const emberfall::render::Layers::OverlapCapture overlap =
                [capture, user](emberfall::render::Surface& surface) {
                    return capture(user, surface.rgb.data(), surface.width, surface.height) != 0;
                };
            session->game->step_frame(timing, state, overlap);
        } else {
            session->game->step_frame(timing, state);
        }
        return EF_STATUS_OK;
    });
}

ef_status ef_session_state(const ef_session* session, ef_frame_state* out) {
    return guard("ef_session_state", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_state", "null argument");
        *out = ef_frame_state{};
        ef_frame_state result{};
        try {
            fill_frame_state(session->game->state(), result);
        } catch (...) {
            ef_frame_state_free(&result);
            throw;
        }
        *out = result;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_pace(ef_session* session, uint32_t elapsed_ms, uint32_t* animation_ms) {
    return guard("ef_session_pace", [&]() -> ef_status {
        if (session == nullptr || !session->game || animation_ms == nullptr)
            return invalid_argument("ef_session_pace", "null argument");
        *animation_ms = session->game->pace(elapsed_ms);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_frame_ms(const ef_session* session, uint32_t* out) {
    return guard("ef_session_frame_ms", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_frame_ms", "null argument");
        *out = static_cast<uint32_t>(session->game->frame_ms());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_mode(const ef_session* session, int32_t* out) {
    return guard("ef_session_mode", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_mode", "null argument");
        *out = static_cast<std::int32_t>(session->game->mode());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_needs_redraw(ef_session* session, int32_t* out) {
    return guard("ef_session_needs_redraw", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_needs_redraw", "null argument");
        *out = session->game->needs_redraw() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_overlap_type(const ef_session* session, int32_t* out) {
    return guard("ef_session_overlap_type", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_overlap_type", "null argument");
        *out = static_cast<std::int32_t>(session->game->overlap_type());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_reset_frame_pacing(ef_session* session) {
    return guard("ef_session_reset_frame_pacing", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_reset_frame_pacing", "null session");
        session->game->reset_frame_pacing();
        return EF_STATUS_OK;
    });
}

/* ------------------------------------------------------------------------- */
/* Input gates and text pacing                                                */
/* ------------------------------------------------------------------------- */

ef_status ef_session_film_skip_available(const ef_session* session, int32_t* out) {
    return guard("ef_session_film_skip_available", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_film_skip_available", "null argument");
        *out = session->game->film_skip_available() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_request_film_skip(ef_session* session, int32_t* out) {
    return guard("ef_session_request_film_skip", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_request_film_skip", "null argument");
        *out = session->game->request_film_skip() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_complete_minigame(ef_session* session, uint32_t number, int32_t* out) {
    return guard("ef_session_complete_minigame", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_complete_minigame", "null argument");
        *out = session->game->complete_minigame(static_cast<unsigned>(number)) ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_begin_player_line(ef_session* session, int32_t has_voice, uint32_t full_voice_ms,
                                       int32_t script_speed) {
    return guard("ef_session_begin_player_line", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_begin_player_line", "null session");
        session->game->begin_player_line(has_voice != 0, full_voice_ms, script_speed);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_text_characters(ef_session* session, uint32_t elapsed_ms, uint32_t* out) {
    return guard("ef_session_text_characters", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_text_characters", "null argument");
        *out = session->game->text_characters(elapsed_ms);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_text_delay_ms(const ef_session* session, int32_t* out) {
    return guard("ef_session_text_delay_ms", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_text_delay_ms", "null argument");
        *out = static_cast<std::int32_t>(session->game->text_delay_ms());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_set_text_length(ef_session* session, uint32_t length, int32_t has_visible,
                                     uint32_t visible) {
    return guard("ef_session_set_text_length", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_set_text_length", "null session");
        std::optional<std::uint32_t> visible_text;
        if (has_visible) visible_text = visible;
        session->game->set_text_length(length, visible_text);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_visible_text(const ef_session* session, uint32_t* out) {
    return guard("ef_session_visible_text", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_visible_text", "null argument");
        *out = session->game->visible_text();
        return EF_STATUS_OK;
    });
}

ef_status ef_session_text_fraction(const ef_session* session, uint32_t* out) {
    return guard("ef_session_text_fraction", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_text_fraction", "null argument");
        *out = static_cast<uint32_t>(session->game->text_fraction());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_text_length(const ef_session* session, uint32_t* out) {
    return guard("ef_session_text_length", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_text_length", "null argument");
        *out = session->game->text_length();
        return EF_STATUS_OK;
    });
}

ef_status ef_session_text_complete(const ef_session* session, int32_t* out) {
    return guard("ef_session_text_complete", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_text_complete", "null argument");
        *out = session->game->text_complete() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_request_advance(ef_session* session, int32_t* out) {
    return guard("ef_session_request_advance", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_request_advance", "null argument");
        *out = session->game->request_advance() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_auto_ready(ef_session* session, uint32_t elapsed_ms, int32_t text_complete, int32_t* out) {
    return guard("ef_session_auto_ready", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_auto_ready", "null argument");
        *out = session->game->auto_ready(elapsed_ms, text_complete != 0) ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_auto_remaining_ms(const ef_session* session, int64_t* out) {
    return guard("ef_session_auto_remaining_ms", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_auto_remaining_ms", "null argument");
        *out = static_cast<std::int64_t>(session->game->auto_remaining_ms());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_continue_voice(const ef_session* session, int32_t* out) {
    return guard("ef_session_continue_voice", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_continue_voice", "null argument");
        *out = session->game->continue_voice() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_auto_continue(const ef_session* session, int32_t* out) {
    return guard("ef_session_auto_continue", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_auto_continue", "null argument");
        *out = session->game->auto_continue() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_auto_skip(const ef_session* session, int32_t* out) {
    return guard("ef_session_auto_skip", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_auto_skip", "null argument");
        *out = session->game->auto_skip() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_skip_read_only(const ef_session* session, int32_t* out) {
    return guard("ef_session_skip_read_only", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_skip_read_only", "null argument");
        *out = session->game->skip_read_only() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_set_skip_active(ef_session* session, int32_t enabled) {
    return guard("ef_session_set_skip_active", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_set_skip_active", "null session");
        session->game->set_skip_active(enabled != 0);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_set_ctrl_skip(ef_session* session, int32_t enabled) {
    return guard("ef_session_set_ctrl_skip", [&]() -> ef_status {
        if (session == nullptr || !session->game)
            return invalid_argument("ef_session_set_ctrl_skip", "null session");
        session->game->set_ctrl_skip(enabled != 0);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_skip_active(const ef_session* session, int32_t* out) {
    return guard("ef_session_skip_active", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_skip_active", "null argument");
        *out = session->game->skip_active() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_skip_effective(const ef_session* session, int32_t* out) {
    return guard("ef_session_skip_effective", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_skip_effective", "null argument");
        *out = session->game->skip_effective() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_script_restrictions(const ef_session* session, ef_script_restrictions* out) {
    return guard("ef_session_script_restrictions", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_script_restrictions", "null argument");
        const auto restrictions = session->game->script_restrictions();
        *out = ef_script_restrictions{};
        out->struct_size = sizeof(ef_script_restrictions);
        out->auto_message = restrictions.auto_message;
        out->cannot_click = restrictions.cannot_click;
        out->cannot_skip = restrictions.cannot_skip;
        out->option_off = restrictions.option_off;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_options_enabled(const ef_session* session, int32_t* out) {
    return guard("ef_session_options_enabled", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_options_enabled", "null argument");
        *out = session->game->options_enabled() ? 1 : 0;
        return EF_STATUS_OK;
    });
}

ef_status ef_session_draw_message(const ef_session* session, int32_t* out) {
    return guard("ef_session_draw_message", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_draw_message", "null argument");
        *out = static_cast<std::int32_t>(session->game->draw_message());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_settings_text_rate(const ef_session* session, int32_t index, int32_t automatic,
                                        uint32_t* out) {
    return guard("ef_session_settings_text_rate", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_settings_text_rate", "null argument");
        *out = session->game->settings_text_rate(index, automatic != 0);
        return EF_STATUS_OK;
    });
}

ef_status ef_session_settings_auto_speed(const ef_session* session, int32_t* out) {
    return guard("ef_session_settings_auto_speed", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_settings_auto_speed", "null argument");
        *out = static_cast<std::int32_t>(session->game->settings_auto_speed());
        return EF_STATUS_OK;
    });
}

ef_status ef_session_append_prefix(const ef_session* session, ef_bytes* out) {
    return guard("ef_session_append_prefix", [&]() -> ef_status {
        if (session == nullptr || !session->game || out == nullptr)
            return invalid_argument("ef_session_append_prefix", "null argument");
        *out = ef_bytes{};
        const std::string_view prefix = session->game->append_prefix();
        *out = make_bytes(prefix.data(), prefix.size());
        return EF_STATUS_OK;
    });
}

} // extern "C"
