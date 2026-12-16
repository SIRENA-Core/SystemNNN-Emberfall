#include "emberfall_c.h"

#include <stdint.h>
#include <stdio.h>
#include <string.h>

/*
 * Link coverage table: one entry per function declared in emberfall_c.h. If any
 * symbol is missing from the static library, linking this executable fails.
 * Casting between function pointer types is only used to force a reference; no
 * entry is ever called through the void(*)(void) type.
 */
static void (*const ef_symbol_table[])(void) = {
    (void (*)(void))ef_abi_version,
    (void (*)(void))ef_version_string,
    (void (*)(void))ef_last_error,
    (void (*)(void))ef_bytes_free,
    (void (*)(void))ef_runtime_create,
    (void (*)(void))ef_runtime_fork,
    (void (*)(void))ef_runtime_free,
    (void (*)(void))ef_param_array_free,
    (void (*)(void))ef_runtime_get_parameter,
    (void (*)(void))ef_runtime_set_parameter,
    (void (*)(void))ef_runtime_update_parameters,
    (void (*)(void))ef_runtime_snapshot_parameters,
    (void (*)(void))ef_session_options_init,
    (void (*)(void))ef_input_init,
    (void (*)(void))ef_frame_state_free,
    (void (*)(void))ef_chart_free,
    (void (*)(void))ef_session_create,
    (void (*)(void))ef_session_create_ui_preview,
    (void (*)(void))ef_session_destroy,
    (void (*)(void))ef_session_step,
    (void (*)(void))ef_session_step_timing,
    (void (*)(void))ef_session_state,
    (void (*)(void))ef_session_pace,
    (void (*)(void))ef_session_frame_ms,
    (void (*)(void))ef_session_mode,
    (void (*)(void))ef_session_needs_redraw,
    (void (*)(void))ef_session_overlap_type,
    (void (*)(void))ef_session_reset_frame_pacing,
    (void (*)(void))ef_session_film_skip_available,
    (void (*)(void))ef_session_request_film_skip,
    (void (*)(void))ef_session_complete_minigame,
    (void (*)(void))ef_session_begin_player_line,
    (void (*)(void))ef_session_text_characters,
    (void (*)(void))ef_session_text_delay_ms,
    (void (*)(void))ef_session_set_text_length,
    (void (*)(void))ef_session_visible_text,
    (void (*)(void))ef_session_text_fraction,
    (void (*)(void))ef_session_text_length,
    (void (*)(void))ef_session_text_complete,
    (void (*)(void))ef_session_request_advance,
    (void (*)(void))ef_session_auto_ready,
    (void (*)(void))ef_session_auto_remaining_ms,
    (void (*)(void))ef_session_continue_voice,
    (void (*)(void))ef_session_auto_continue,
    (void (*)(void))ef_session_auto_skip,
    (void (*)(void))ef_session_skip_read_only,
    (void (*)(void))ef_session_set_skip_active,
    (void (*)(void))ef_session_set_ctrl_skip,
    (void (*)(void))ef_session_skip_active,
    (void (*)(void))ef_session_skip_effective,
    (void (*)(void))ef_session_script_restrictions,
    (void (*)(void))ef_session_options_enabled,
    (void (*)(void))ef_session_draw_message,
    (void (*)(void))ef_session_settings_text_rate,
    (void (*)(void))ef_session_settings_auto_speed,
    (void (*)(void))ef_session_append_prefix,
    (void (*)(void))ef_surface_free,
    (void (*)(void))ef_rgba_image_free,
    (void (*)(void))ef_session_copy_surface,
    (void (*)(void))ef_session_borrow_surface,
    (void (*)(void))ef_message_plane_create,
    (void (*)(void))ef_plane_free,
    (void (*)(void))ef_session_set_message_plane,
    (void (*)(void))ef_session_clear_message_plane,
    (void (*)(void))ef_session_needs_message_plane,
    (void (*)(void))ef_session_expected_plane_key,
    (void (*)(void))ef_session_after_present,
    (void (*)(void))ef_session_screen_layer_active,
    (void (*)(void))ef_session_story_draws_screen_layer,
    (void (*)(void))ef_session_screen_layer_revision,
    (void (*)(void))ef_session_capture_screen_layer,
    (void (*)(void))ef_session_take_screen_frame,
    (void (*)(void))ef_screen_frame_free,
    (void (*)(void))ef_screen_frame_info,
    (void (*)(void))ef_screen_frame_copy_composed,
    (void (*)(void))ef_screen_frame_copy_without_ui,
    (void (*)(void))ef_screen_frame_composite,
    (void (*)(void))ef_session_commit_screen_capture,
    (void (*)(void))ef_layer_list_free,
    (void (*)(void))ef_session_layers,
    (void (*)(void))ef_session_get_stats,
    (void (*)(void))ef_int_array_free,
    (void (*)(void))ef_session_places,
    (void (*)(void))ef_session_place_characters,
    (void (*)(void))ef_session_place_mode,
    (void (*)(void))ef_bytes_array_free,
    (void (*)(void))ef_session_warnings,
    (void (*)(void))ef_session_variable,
    (void (*)(void))ef_session_named_variable,
    (void (*)(void))ef_session_set_story_variable,
    (void (*)(void))ef_session_script_random_state,
    (void (*)(void))ef_session_set_script_random_state,
    (void (*)(void))ef_session_take_system_save_request,
    (void (*)(void))ef_session_take_notice,
    (void (*)(void))ef_audio_event_array_free,
    (void (*)(void))ef_session_take_audio_events,
    (void (*)(void))ef_session_audio,
    (void (*)(void))ef_audio_release,
    (void (*)(void))ef_audio_pull,
    (void (*)(void))ef_audio_sample_rate,
    (void (*)(void))ef_audio_set_volumes,
    (void (*)(void))ef_audio_set_master_volume,
    (void (*)(void))ef_audio_set_character_volume,
    (void (*)(void))ef_audio_set_system_voice_selection,
    (void (*)(void))ef_audio_set_voice_off,
    (void (*)(void))ef_audio_apply_runtime_parameters,
    (void (*)(void))ef_audio_get_stats,
    (void (*)(void))ef_audio_save_snapshot,
    (void (*)(void))ef_audio_load_snapshot,
    (void (*)(void))ef_audio_inspect_snapshot,
    (void (*)(void))ef_session_load_texture,
    (void (*)(void))ef_texture_describe,
    (void (*)(void))ef_texture_copy_pixels,
    (void (*)(void))ef_texture_free,
    (void (*)(void))ef_session_snapshot,
    (void (*)(void))ef_session_inspect_snapshot,
    (void (*)(void))ef_session_restore_snapshot,
    (void (*)(void))ef_session_restore_pc_save,
    (void (*)(void))ef_session_load_pc_save_candidate,
    (void (*)(void))ef_session_export_pc_save,
    (void (*)(void))ef_session_export_presented_pc_save,
    (void (*)(void))ef_session_save_slot_art,
    (void (*)(void))ef_session_pc_save_layout,
    (void (*)(void))ef_pc_save_preview_free,
    (void (*)(void))ef_session_inspect_pc_save,
    (void (*)(void))ef_pc_save_versions,
    (void (*)(void))ef_pc_save_format
};

static int check(int condition, const char* message) {
    if (!condition) fprintf(stderr, "FAIL: %s\n", message);
    return condition ? 0 : 1;
}

int main(int argc, char** argv) {
    int failures = 0;

    /* Touch every table entry so the linker must resolve all facade symbols. */
    {
        const size_t count = sizeof(ef_symbol_table) / sizeof(ef_symbol_table[0]);
        void (*volatile sink)(void) = NULL;
        for (size_t i = 0; i < count; ++i) sink = ef_symbol_table[i];
        (void)sink;
        printf("referenced_symbols=%zu\n", (unsigned long)count);
    }

    printf("ef_abi_version=%u\n", (unsigned)ef_abi_version());
    printf("ef_version_string=%s\n", ef_version_string());
    failures += check(EF_ABI_VERSION == 2u, "EF_ABI_VERSION is not 2");
    failures += check(ef_abi_version() == 2u, "ef_abi_version() is not 2");

    /* Error paths: null arguments are rejected without throwing. */
    ef_status status = ef_runtime_create(NULL, NULL);
    printf("null-arg create status=%d error=%s\n", (int)status, ef_last_error());
    failures += check(status == EF_STATUS_INVALID_ARGUMENT,
                      "null-argument create did not return EF_STATUS_INVALID_ARGUMENT");

    /* An empty ef_bytes span must be a safe no-op for ef_bytes_free. */
    {
        ef_bytes empty = { NULL, 0 };
        ef_bytes_free(empty);
    }

    /* Defaults helpers. */
    {
        ef_session_options options;
        memset(&options, 0xa5, sizeof(options));
        ef_session_options_init(&options);
        printf("options struct_size=%u cache_bytes=%llu queue=%d entry=%s\n",
               (unsigned)options.struct_size,
               (unsigned long long)options.cache_bytes,
               (int)options.queue_audio_events,
               options.entry ? options.entry : "(null)");
        failures += check(options.struct_size == sizeof(ef_session_options),
                          "ef_session_options_init struct_size mismatch");
        failures += check(options.cache_bytes == 96ULL * 1024ULL * 1024ULL,
                          "ef_session_options_init cache_bytes default");
        failures += check(options.queue_audio_events == 1,
                          "ef_session_options_init queue_audio_events default");
        failures += check(options.entry != NULL && strcmp(options.entry, "sys.spt") == 0,
                          "ef_session_options_init entry default");
        failures += check(options.audio.sample_rate == 44100u &&
                              options.audio.music_volume == 80 &&
                              options.audio.cache_bytes == 64ULL * 1024ULL * 1024ULL &&
                              options.audio.enabled == 1 && options.analyze_executable == 1,
                          "ef_session_options_init audio/analyze defaults");
    }
    {
        ef_input input;
        memset(&input, 0xa5, sizeof(input));
        ef_input_init(&input);
        failures += check(input.struct_size == sizeof(ef_input),
                          "ef_input_init struct_size mismatch");
        failures += check(input.expire_choices == 1, "ef_input_init expire_choices default");
        failures += check(input.mouse_x == 0 && input.advance == 0 && input.choice == 0,
                          "ef_input_init zero defaults");
    }
    ef_frame_state_free(NULL);
    ef_chart_free(NULL);

    const char* root = argc > 1 ? argv[1] : ".";
    ef_runtime* runtime = NULL;
    status = ef_runtime_create(root, &runtime);
    printf("ef_runtime_create status=%d runtime=%p error=%s\n",
           (int)status, (void*)runtime, ef_last_error());
    if (check(status == EF_STATUS_OK && runtime != NULL, "ef_runtime_create failed")) {
        return 1;
    }

    {
        ef_param_array params;
        memset(&params, 0xa5, sizeof(params));
        status = ef_runtime_snapshot_parameters(runtime, &params);
        printf("ef_runtime_snapshot_parameters status=%d count=%u struct_size=%u\n",
               (int)status, (unsigned)params.count, (unsigned)params.struct_size);
        failures += check(status == EF_STATUS_OK, "parameter snapshot status");
        failures += check(params.struct_size == sizeof(ef_param_array),
                          "parameter snapshot struct_size");
        failures += check(params.count > 0 && params.items != NULL, "parameter snapshot content");
        if (params.count > 1 && params.items != NULL) {
            int ascending = 1;
            for (uint32_t i = 1; i < params.count; ++i)
                if (params.items[i - 1].id >= params.items[i].id) ascending = 0;
            failures += check(ascending, "parameter snapshot ids are not ascending");
        }
        ef_param_array_free(&params);
        failures += check(params.items == NULL && params.count == 0,
                          "ef_param_array_free did not reset");
        ef_param_array_free(&params); /* idempotent */
        ef_param_array_free(NULL);
    }

    {
        int32_t value = 123;
        int32_t has_value = -1;
        status = ef_runtime_get_parameter(runtime, 0xffffffffu, &value, &has_value);
        failures += check(status == EF_STATUS_OK && has_value == 0 && value == 123,
                          "unknown parameter lookup must leave value unchanged");
        int32_t accepted = -1;
        status = ef_runtime_set_parameter(runtime, 0xffffffffu, 7, &accepted);
        failures += check(status == EF_STATUS_OK && accepted == 0,
                          "unknown parameter set must report accepted=0");
    }

    ef_runtime* fork = NULL;
    status = ef_runtime_fork(runtime, &fork);
    printf("ef_runtime_fork status=%d runtime=%p error=%s\n",
           (int)status, (void*)fork, ef_last_error());
    if (check(status == EF_STATUS_OK && fork != NULL, "ef_runtime_fork failed")) {
        ef_runtime_free(runtime);
        return 1;
    }

    ef_runtime_free(fork);
    ef_runtime_free(runtime);
    ef_runtime_free(NULL); /* NULL must be a safe no-op. */

    if (failures != 0) {
        fprintf(stderr, "header smoke failed (%d checks)\n", failures);
        return 1;
    }
    printf("header smoke OK\n");
    return 0;
}
