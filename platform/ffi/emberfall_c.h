/*
 * Emberfall C ABI facade (Phase 1).
 *
 * This header is plain C (C11) and can also be included from C++17. It must
 * never expose STL types, templates or exceptions. All returned buffers are
 * allocated by the facade with the C allocator (malloc-compatible) and must be
 * released through the matching ef_*_free / ef_bytes_free entry points.
 *
 * ABI rules:
 *  - ef_abi_version() returns EF_ABI_VERSION. Hosts check it before calling
 *    other entry points.
 *  - Every input struct starts with `uint32_t struct_size`, filled with
 *    sizeof(that struct). For options, helpers like ef_session_options_init()
 *    fill in the defaults matching the C++ SessionOptions.
 *  - Every extern "C" entry point wraps its body in try/catch(...) on the C++
 *    side and converts failures to ef_status. Details are available through
 *    the thread-local ef_last_error().
 *  - The Rust side must never unwind a panic across this boundary (use
 *    catch_unwind at JNI and callback edges).
 *
 * Threading contract:
 *  - ef_last_error() is thread-local; its pointer stays valid until the next
 *    facade call on the same thread. It is borrowed and must not be freed.
 *  - A session is owned by one game thread: every ef_session_* call (except
 *    ef_audio_*) must be serialized on that thread. VM and scheduler are
 *    single-threaded and non-reentrant.
 *  - ef_audio_pull() is called by the single audio consumer thread; all other
 *    ef_audio_* calls follow the game thread. GameAudio submits on the game
 *    thread and pulls on the audio thread.
 *  - RuntimeContext handles may be shared across sessions (ef_runtime_fork);
 *    the underlying context guards its state with an internal mutex.
 *  - Callbacks crossing this ABI must not re-enter the facade on the same
 *    session and must not unwind C++ exceptions. In particular callbacks may
 *    run under RuntimeContext locks (with_parameters) and must stay trivial.
 *
 * Borrowed vs copied data:
 *  - All DTOs returned through out-parameters own their buffers; release them
 *    with the documented free function.
 *  - Borrowed pixel access is only available via explicit borrow helpers whose
 *    pointer is valid until the next mutating session call on the game thread.
 *    Everything else returns copies.
 */
#ifndef EMBERFALL_C_H
#define EMBERFALL_C_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define EF_ABI_VERSION 2u

typedef enum ef_status {
    EF_STATUS_OK = 0,
    EF_STATUS_INVALID_ARGUMENT = 1,
    EF_STATUS_NOT_FOUND = 2,
    EF_STATUS_EXCEPTION = 3,
    EF_STATUS_UNKNOWN = 4
} ef_status;

/* Opaque handles. */
typedef struct ef_runtime ef_runtime;
typedef struct ef_session ef_session;
typedef struct ef_audio ef_audio;        /* borrowed from a session */
typedef struct ef_texture ef_texture;    /* owned */
typedef struct ef_chart ef_chart;        /* owned; wraps shared_ptr<const ChartView> */
typedef struct ef_plane ef_plane;        /* owned; wraps shared_ptr<const MessagePlane> */
typedef struct ef_screen_frame ef_screen_frame; /* owned; taken from the session */

/*
 * POD byte span. data may be NULL only when len == 0. Returned spans use the C
 * allocator and are released with ef_bytes_free() (or the matching *_free).
 */
typedef struct ef_bytes {
    const uint8_t* data;
    size_t len;
} ef_bytes;

/* Layout contract shared by the C header and Rust bindings. */
#if defined(__cplusplus)
#define EF_STATIC_ASSERT(condition, message) static_assert(condition, message)
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
#define EF_STATIC_ASSERT(condition, message) _Static_assert(condition, message)
#else
#define EF_STATIC_ASSERT_CAT_(a, b) a##b
#define EF_STATIC_ASSERT_EXPAND_(a, b) EF_STATIC_ASSERT_CAT_(a, b)
#define EF_STATIC_ASSERT(condition, message) \
    typedef char EF_STATIC_ASSERT_EXPAND_(ef_static_assert_line_, __LINE__)[(condition) ? 1 : -1]
#endif

EF_STATIC_ASSERT(sizeof(ef_bytes) == sizeof(void*) + sizeof(size_t), "ef_bytes size mismatch");
EF_STATIC_ASSERT(offsetof(ef_bytes, data) == 0, "ef_bytes.data offset mismatch");
EF_STATIC_ASSERT(offsetof(ef_bytes, len) == sizeof(void*), "ef_bytes.len offset mismatch");

/* Status values for enums mirrored as int32_t fields. */
enum ef_wait_kind {
    EF_WAIT_RUNNING = 0, EF_WAIT_DRAW = 1, EF_WAIT_OVERLAP = 2, EF_WAIT_DIALOGUE = 3,
    EF_WAIT_CHOICE = 4, EF_WAIT_ENDED = 5, EF_WAIT_ERROR = 6, EF_WAIT_MOVIE = 7,
    EF_WAIT_PLACE = 8, EF_WAIT_MODAL = 9, EF_WAIT_NATIVE_PANEL = 10
};
enum ef_end_reason_kind {
    EF_END_NONE = 0, EF_END_END = 1, EF_END_NEXT = 2, EF_END_EXIT = 3, EF_END_REPLAY_COMPLETE = 4
};
enum ef_draw_message_kind {
    EF_DRAW_NONE = 0, EF_DRAW_WINDOW = 1, EF_DRAW_RETAINED_MESSAGE = 2, EF_DRAW_LONG_BACKGROUND = 3
};
enum ef_surface_kind { EF_SURFACE_MAIN = 0, EF_SURFACE_SCENE = 1, EF_SURFACE_PRESENTED = 2 };
enum ef_system_payload_kind {
    EF_PAYLOAD_NUMERIC = 0, EF_PAYLOAD_NAMED = 1, EF_PAYLOAD_DIALOGUE = 2,
    EF_PAYLOAD_SCALAR = 3, EF_PAYLOAD_SELECTION = 4, EF_PAYLOAD_DEBUG = 5
};

/* ------------------------------------------------------------------------- */
/* Common helpers                                                             */
/* ------------------------------------------------------------------------- */

uint32_t ef_abi_version(void);
const char* ef_version_string(void);
const char* ef_last_error(void);
void ef_bytes_free(ef_bytes bytes);

/* ------------------------------------------------------------------------- */
/* Runtime (RuntimeContext)                                                   */
/* ------------------------------------------------------------------------- */

/*
 * Creates a runtime rooted at a UTF-8 directory path. Missing defaults fall
 * back to built-in values, so an empty directory is a valid root.
 */
ef_status ef_runtime_create(const char* utf8_root, ef_runtime** out);
/* Deep-copies the shared RuntimeContext state into a new independent handle. */
ef_status ef_runtime_fork(const ef_runtime* runtime, ef_runtime** out);
/* Releases a handle. NULL is a safe no-op. */
void ef_runtime_free(ef_runtime* runtime);

typedef struct ef_param {
    uint32_t id;
    int32_t value;
} ef_param;

typedef struct ef_param_array {
    uint32_t struct_size;
    ef_param* items;
    uint32_t count;
} ef_param_array;
void ef_param_array_free(ef_param_array* array);

/* Reads NNNPARAM id; has_value is 0 for unknown ids (value left unchanged). */
ef_status ef_runtime_get_parameter(const ef_runtime* runtime, uint32_t id, int32_t* value, int32_t* has_value);
/* Unknown ids return accepted = 0. */
ef_status ef_runtime_set_parameter(ef_runtime* runtime, uint32_t id, int32_t value, int32_t* accepted);
/* Unknown ids reject the whole batch (accepted = 0). */
ef_status ef_runtime_update_parameters(ef_runtime* runtime, const ef_param* items, uint32_t count, int32_t* accepted);
/* Returns every known NNNPARAM as (id, value) in ascending id order. */
ef_status ef_runtime_snapshot_parameters(const ef_runtime* runtime, ef_param_array* out);

/* ------------------------------------------------------------------------- */
/* Session options and callbacks                                              */
/* ------------------------------------------------------------------------- */

typedef struct ef_audio_settings {
    uint32_t sample_rate;
    int32_t music_volume, sound_volume, voice_volume, effect_voice_volume;
    int32_t character_volume_step, default_music_fade_in, default_music_fade_out;
    int32_t record_events;
    uint64_t cache_bytes;
    int32_t master_volume, system_sound_volume;
    int32_t enabled;
    int32_t directsound_gain;
} ef_audio_settings;

/*
 * Filename encoder: converts a UTF-8 filename component into original CP932
 * bytes. Returns the required byte length (or -1 when unrepresentable). When
 * out != NULL and out_cap >= required, the encoded bytes are written to out.
 * The returned bytes must not contain substitution characters.
 */
typedef int32_t (*ef_filename_encoder_cb)(void* user, const char* utf8, size_t utf8_len,
                                          char* out, size_t out_cap);
/* Local clock sample: returns 1 on success (date = YYYYMMDD, ms since midnight), 0 on failure. */
typedef int32_t (*ef_local_clock_cb)(void* user, int32_t* date, int32_t* milliseconds);
typedef void (*ef_script_debug_output_cb)(void* user, const char* message, size_t len);

typedef struct ef_session_callbacks {
    ef_filename_encoder_cb filename_encoder;         /* nullable -> default no-op encoder */
    ef_local_clock_cb local_clock;                   /* nullable -> no clock callback */
    ef_script_debug_output_cb script_debug_output;   /* nullable */
    void* user;
} ef_session_callbacks;

typedef struct ef_session_options {
    uint32_t struct_size;
    int32_t width, height;                 /* 0 = derive from game configuration */
    uint32_t frame_ms;                     /* 0 = game frameTime */
    uint64_t cache_bytes;                  /* 0 = default 96 MiB */
    const char* entry;                     /* UTF-8; NULL/empty = "sys.spt". Borrowed during create. */
    int32_t standalone_script;
    ef_audio_settings audio;
    int32_t queue_audio_events;            /* default 1; Android opens with 0 */
    ef_runtime* runtime;                   /* optional; borrowed, shared_ptr retained by the session */
    const int32_t* replay_films;           /* zero-based film labels; borrowed during create */
    uint32_t replay_film_count;
    uint32_t replay_hidden_layers;
    int64_t random_seed;
    int32_t has_random_seed;
    int32_t analyze_executable;            /* default 1 */
    ef_session_callbacks callbacks;
} ef_session_options;

/* Fills options with the defaults matching emberfall::scene::SessionOptions. */
void ef_session_options_init(ef_session_options* options);

typedef struct ef_input {
    uint32_t struct_size;
    int32_t mouse_x, mouse_y;
    int32_t advance;
    int32_t held;
    uint32_t choice;                       /* one-based; 0 leaves the selection pending */
    int32_t has_skip;
    int32_t skip;
    int32_t play_movies;
    int32_t expire_choices;
    int32_t legacy_calculations;
    int32_t recorded_clock;
    int32_t has_clock_sample;
    int32_t clock_date;
    int32_t clock_milliseconds;
} ef_input;

/* Fills input with the default InputState (zeroed; expire_choices = 1). */
void ef_input_init(ef_input* input);

/* Optional overlap capture callback: mutate the outgoing RGB frame in place and
 * return 1 when the host decorated it, or return 0 without changing it. */
typedef int32_t (*ef_overlap_capture_cb)(void* user, uint8_t* rgb, uint32_t width, uint32_t height);

/* ------------------------------------------------------------------------- */
/* FrameState DTO                                                             */
/* ------------------------------------------------------------------------- */

typedef struct ef_dialogue_state {
    uint32_t struct_size;
    ef_bytes script, speaker, raw_bytes, display_bytes; /* original game encoding */
    uint32_t message_id, table_index, command, layout_command;
    uint64_t sequence;
    int32_t window_type, font_type, effect_type;
    int32_t window_visible;
} ef_dialogue_state;

typedef struct ef_selection {
    uint32_t struct_size;
    ef_bytes* options;
    uint32_t option_count;
    ef_bytes* messages;
    uint32_t message_count;
    int32_t time_limit, auto_select, special, serial;
} ef_selection;

typedef struct ef_modal_row {
    int32_t id;
    int32_t flags;
    ef_bytes label, asset, detail;
} ef_modal_row;

typedef struct ef_modal {
    uint32_t struct_size;
    int32_t mode;
    int32_t has_return_mode;
    int32_t return_mode;
    int32_t request;
    int32_t* arguments;
    uint32_t argument_count;
    ef_bytes* text;
    uint32_t text_count;
    int32_t* byte_limits;
    uint32_t byte_limit_count;
    int32_t page, pages, group, selection;
    int32_t balance;
    ef_modal_row* rows;
    uint32_t row_count;
    ef_chart* chart;                       /* nullable; owned (freed by ef_frame_state_free) */
} ef_modal;

typedef struct ef_frame_state {
    uint32_t struct_size;
    int32_t wait;                          /* ef_wait_kind */
    int32_t end_reason;                    /* ef_end_reason_kind */
    ef_bytes script, error;
    uint32_t word;
    ef_dialogue_state dialogue;
    uint32_t remaining_frames;
    uint32_t choice_limit_ms, choice_remaining_ms;
    int32_t choice_timed_out;
    int32_t config_mask, demo_mode;
    int32_t script_cursor, script_mouse;
    ef_bytes film_name, story_name;
    uint32_t movie;
    int32_t has_selection;
    ef_selection selection;
    int32_t has_modal;
    ef_modal modal;
} ef_frame_state;

/* Releases every owned buffer and the chart handle inside a frame state. */
void ef_frame_state_free(ef_frame_state* state);
/* Releases an opaque chart handle. NULL is a safe no-op. */
void ef_chart_free(ef_chart* chart);

/* Callback used by inspect/restore snapshot verification. state is borrowed
 * for the duration of the call and must not be freed by the callback. */
typedef int32_t (*ef_snapshot_verify_cb)(void* user, const ef_frame_state* state);

/* ------------------------------------------------------------------------- */
/* Session lifecycle, stepping and state                                      */
/* ------------------------------------------------------------------------- */

/*
 * Creates a story session for a UTF-8 game root. options may be NULL to use
 * the defaults. on success *out owns the session; free with ef_session_destroy.
 */
ef_status ef_session_create(const char* utf8_root, const ef_session_options* options, ef_session** out);
/*
 * Decorative UI preview session sharing the asset cache with asset_peer
 * (nullable). The caller must serialize asset-cache access with the peer.
 */
ef_status ef_session_create_ui_preview(const char* utf8_root, const ef_session_options* options,
                                       const ef_session* asset_peer, ef_session** out);
void ef_session_destroy(ef_session* session);

/* Equivalent to step_frame(elapsed_ms, input). input may be NULL for defaults. */
ef_status ef_session_step(ef_session* session, uint32_t elapsed_ms, const ef_input* input);
/*
 * Equivalent to step_frame(FrameTiming{elapsed_ms, animation_ms}, input, capture).
 * capture may be NULL.
 */
ef_status ef_session_step_timing(ef_session* session, uint32_t elapsed_ms, uint32_t animation_ms,
                                 const ef_input* input, ef_overlap_capture_cb capture, void* user);
/* Copies the current FrameState (same data as state()) into an owned DTO. */
ef_status ef_session_state(const ef_session* session, ef_frame_state* out);
/* Converts elapsed wall time to the animation budget for this update. */
ef_status ef_session_pace(ef_session* session, uint32_t elapsed_ms, uint32_t* animation_ms);
ef_status ef_session_frame_ms(const ef_session* session, uint32_t* out);
ef_status ef_session_mode(const ef_session* session, int32_t* out);
ef_status ef_session_needs_redraw(ef_session* session, int32_t* out);
ef_status ef_session_overlap_type(const ef_session* session, int32_t* out);
ef_status ef_session_reset_frame_pacing(ef_session* session);

/* ------------------------------------------------------------------------- */
/* Input gates and text pacing                                                */
/* ------------------------------------------------------------------------- */

ef_status ef_session_film_skip_available(const ef_session* session, int32_t* out);
ef_status ef_session_request_film_skip(ef_session* session, int32_t* out);
ef_status ef_session_complete_minigame(ef_session* session, uint32_t number, int32_t* out);
ef_status ef_session_begin_player_line(ef_session* session, int32_t has_voice, uint32_t full_voice_ms,
                                       int32_t script_speed);
ef_status ef_session_text_characters(ef_session* session, uint32_t elapsed_ms, uint32_t* out);
ef_status ef_session_text_delay_ms(const ef_session* session, int32_t* out);
ef_status ef_session_set_text_length(ef_session* session, uint32_t length, int32_t has_visible,
                                     uint32_t visible);
ef_status ef_session_visible_text(const ef_session* session, uint32_t* out);
ef_status ef_session_text_fraction(const ef_session* session, uint32_t* out);
ef_status ef_session_text_length(const ef_session* session, uint32_t* out);
ef_status ef_session_text_complete(const ef_session* session, int32_t* out);
ef_status ef_session_request_advance(ef_session* session, int32_t* out);
ef_status ef_session_auto_ready(ef_session* session, uint32_t elapsed_ms, int32_t text_complete,
                                int32_t* out);
ef_status ef_session_auto_remaining_ms(const ef_session* session, int64_t* out);
ef_status ef_session_continue_voice(const ef_session* session, int32_t* out);
ef_status ef_session_auto_continue(const ef_session* session, int32_t* out);
ef_status ef_session_auto_skip(const ef_session* session, int32_t* out);
ef_status ef_session_skip_read_only(const ef_session* session, int32_t* out);
ef_status ef_session_set_skip_active(ef_session* session, int32_t enabled);
ef_status ef_session_set_ctrl_skip(ef_session* session, int32_t enabled);
ef_status ef_session_skip_active(const ef_session* session, int32_t* out);
ef_status ef_session_skip_effective(const ef_session* session, int32_t* out);

typedef struct ef_script_restrictions {
    uint32_t struct_size;
    int32_t auto_message, cannot_click, cannot_skip, option_off;
} ef_script_restrictions;

ef_status ef_session_script_restrictions(const ef_session* session, ef_script_restrictions* out);
ef_status ef_session_options_enabled(const ef_session* session, int32_t* out);
ef_status ef_session_draw_message(const ef_session* session, int32_t* out);
ef_status ef_session_settings_text_rate(const ef_session* session, int32_t index, int32_t automatic,
                                        uint32_t* out);
ef_status ef_session_settings_auto_speed(const ef_session* session, int32_t* out);
/* Owned copy of std::string_view append_prefix(). */
ef_status ef_session_append_prefix(const ef_session* session, ef_bytes* out);

/* ------------------------------------------------------------------------- */
/* Surfaces, message planes, screen layer frames and layers                   */
/* ------------------------------------------------------------------------- */

typedef struct ef_surface {
    uint32_t struct_size;
    uint32_t width, height;
    ef_bytes rgb;                          /* opaque RGB8, top-left origin */
} ef_surface;
void ef_surface_free(ef_surface* surface);

typedef struct ef_rgba_image {
    uint32_t struct_size;
    uint32_t width, height;
    ef_bytes rgba;                         /* straight RGBA8 (textures) or premultiplied when documented */
} ef_rgba_image;
void ef_rgba_image_free(ef_rgba_image* image);

/* Copies the selected surface (ef_surface_kind) into an owned RGB8 DTO. */
ef_status ef_session_copy_surface(ef_session* session, int32_t kind, ef_surface* out);
/*
 * Borrowed view of the selected surface. The pointer and dimensions stay valid
 * until the next mutating session call on the game thread.
 */
ef_status ef_session_borrow_surface(ef_session* session, int32_t kind, const uint8_t** rgb,
                                    uint32_t* width, uint32_t* height);

typedef struct ef_message_plane_desc {
    uint32_t struct_size;
    uint32_t width, height;
    size_t stride;                         /* bytes per row; >= width * 4 */
    const uint8_t* rgba;                   /* premultiplied RGBA8, stride * height bytes */
    size_t rgba_len;
    const uint8_t* floating_rgba;          /* optional premultiplied CTaihi decoration; may be NULL */
    size_t floating_len;
    int32_t show_backdrop;
} ef_message_plane_desc;

/* Creates an owned message plane handle; the session keeps its shared_ptr
 * identity across ef_session_set_message_plane calls using the same handle. */
ef_status ef_message_plane_create(const ef_message_plane_desc* desc, ef_plane** out);
void ef_plane_free(ef_plane* plane);
ef_status ef_session_set_message_plane(ef_session* session, const ef_plane* plane);
void ef_session_clear_message_plane(ef_session* session);
ef_status ef_session_needs_message_plane(const ef_session* session, int32_t* out);
/* Writes the 6 int32 elements of expected_plane_key. */
ef_status ef_session_expected_plane_key(const ef_session* session, int32_t key[6]);
ef_status ef_session_after_present(ef_session* session);
ef_status ef_session_screen_layer_active(ef_session* session, int32_t* out);
ef_status ef_session_story_draws_screen_layer(ef_session* session, int32_t* out);
ef_status ef_session_screen_layer_revision(ef_session* session, uint64_t* out);
ef_status ef_session_capture_screen_layer(ef_session* session, int32_t enable);

/*
 * Takes the pending ScreenLayerFrame (nullable: out is set to NULL when the
 * session has none). The returned frame is owned; free with ef_screen_frame_free.
 */
ef_status ef_session_take_screen_frame(ef_session* session, ef_screen_frame** out);
void ef_screen_frame_free(ef_screen_frame* frame);
ef_status ef_screen_frame_info(const ef_screen_frame* frame, uint32_t* width, uint32_t* height,
                               int32_t* captures_screen);
ef_status ef_screen_frame_copy_composed(const ef_screen_frame* frame, ef_surface* out);
ef_status ef_screen_frame_copy_without_ui(const ef_screen_frame* frame, ef_surface* out);
/*
 * In-place equivalent of ScreenLayerFrame::composite: rgba holds the
 * premultiplied RGBA message plane on input (stride >= width * 4 and
 * len >= stride * height) and receives the opaque straight RGBA8 result.
 */
ef_status ef_screen_frame_composite(const ef_screen_frame* frame, uint8_t* rgba, size_t stride,
                                    size_t len, int32_t show_backdrop);
/* Equivalent to commit_screen_capture: adopts an RGB8 frame (width*height*3 bytes). */
ef_status ef_session_commit_screen_capture(ef_session* session, uint32_t width, uint32_t height,
                                           const uint8_t* rgb, size_t len);

typedef struct ef_layer_texture_info {
    int32_t has_texture;
    ef_bytes name, source;
    uint32_t canvas_width, canvas_height;
    int32_t content_x, content_y, content_width, content_height;
} ef_layer_texture_info;

typedef struct ef_layer_info {
    uint32_t slot;
    int32_t effect;
    uint32_t tick;
    int32_t enabled;
    int32_t from_x, from_y, from_width, from_height;
    ef_layer_texture_info texture;
} ef_layer_info;

typedef struct ef_layer_list {
    uint32_t struct_size;
    ef_layer_info* items;
    uint32_t count;                        /* 32 slots in slot order */
} ef_layer_list;
void ef_layer_list_free(ef_layer_list* list);
/* Snapshot of all 32 layer slots (enabled flag included). */
ef_status ef_session_layers(ef_session* session, ef_layer_list* out);

typedef struct ef_session_stats {
    uint32_t struct_size;
    uint64_t cache_hits, decodes, evictions, cached_bytes, packed_reads, loose_reads;
    uint64_t draws, overlaps, choices, file_transfers, audio_events, cg_unlocks;
} ef_session_stats;
ef_status ef_session_get_stats(ef_session* session, ef_session_stats* out);

/* ------------------------------------------------------------------------- */
/* Places, warnings, variables, audio events                                  */
/* ------------------------------------------------------------------------- */

typedef struct ef_int_array {
    uint32_t struct_size;
    int32_t* items;
    uint32_t count;
} ef_int_array;
void ef_int_array_free(ef_int_array* array);

/* 0 hidden, 1 disabled, 2 selectable. */
ef_status ef_session_places(const ef_session* session, ef_int_array* out);
ef_status ef_session_place_characters(const ef_session* session, ef_int_array* out);
ef_status ef_session_place_mode(const ef_session* session, int32_t* out);

typedef struct ef_bytes_array {
    uint32_t struct_size;
    ef_bytes* items;
    uint32_t count;
} ef_bytes_array;
void ef_bytes_array_free(ef_bytes_array* array);
ef_status ef_session_warnings(const ef_session* session, ef_bytes_array* out);

ef_status ef_session_variable(const ef_session* session, uint32_t index, int32_t* out);
ef_status ef_session_named_variable(const ef_session* session, const char* name, size_t name_len,
                                    int32_t prefer_story, int32_t fallback, int32_t* out);
ef_status ef_session_set_story_variable(ef_session* session, const char* name, size_t name_len,
                                        int32_t value, int32_t* out);
ef_status ef_session_script_random_state(const ef_session* session, uint32_t* out);
ef_status ef_session_set_script_random_state(ef_session* session, uint32_t state);
ef_status ef_session_take_system_save_request(ef_session* session, int32_t* out);
ef_status ef_session_take_notice(ef_session* session, uint32_t* out);

/* Audio events mirrored from nnn::SystemEvent (takes ownership out of the session). */
typedef struct ef_audio_event {
    ef_bytes script;
    uint32_t word;
    uint32_t identify, opcode;
    int32_t payload;                       /* ef_system_payload_kind */
    int32_t primary;
    int32_t has_trailing;
    int32_t trailing;
    int32_t has_text;
    ef_bytes text;
    int32_t* parameters;
    uint32_t parameter_count;
} ef_audio_event;

typedef struct ef_audio_event_array {
    uint32_t struct_size;
    ef_audio_event* items;
    uint32_t count;
} ef_audio_event_array;
void ef_audio_event_array_free(ef_audio_event_array* array);
ef_status ef_session_take_audio_events(ef_session* session, ef_audio_event_array* out);

/* ------------------------------------------------------------------------- */
/* Audio handle (borrowed from a session)                                     */
/* ------------------------------------------------------------------------- */

/* Returns a borrowed audio handle owned by the caller (release with
 * ef_audio_release); the session must outlive it. */
ef_status ef_session_audio(const ef_session* session, ef_audio** out);
void ef_audio_release(ef_audio* audio);
/* Pull interleaved stereo PCM16 on the audio consumer thread. */
ef_status ef_audio_pull(ef_audio* audio, int16_t* stereo, size_t frames);
ef_status ef_audio_sample_rate(const ef_audio* audio, uint32_t* out);
/* Live category settings, clamped 0..100. */
ef_status ef_audio_set_volumes(ef_audio* audio, int32_t music, int32_t sound, int32_t voice,
                               int32_t effect_voice);
ef_status ef_audio_set_master_volume(ef_audio* audio, int32_t volume);
ef_status ef_audio_set_character_volume(ef_audio* audio, uint32_t index, int32_t steps,
                                        int32_t enabled);
ef_status ef_audio_set_system_voice_selection(ef_audio* audio, uint32_t index);
ef_status ef_audio_set_voice_off(ef_audio* audio, const uint32_t flags[32]);
/* Re-applies RuntimeContext parameters (volumes, switches) to the mixer. */
ef_status ef_audio_apply_runtime_parameters(ef_audio* audio);

typedef struct ef_audio_stats {
    uint32_t struct_size;
    uint64_t events, plays, controls, decoded, cache_hits, missing, errors;
    uint64_t output_frames, nonzero_frames, clipped_frames;
    uint64_t music_frames, voice_frames, sound_frames, overlapping_frames;
    uint64_t music_segment_changes, music_loops;
    int32_t peak;
} ef_audio_stats;
ef_status ef_audio_get_stats(const ef_audio* audio, ef_audio_stats* out);

ef_status ef_audio_save_snapshot(const ef_audio* audio, ef_bytes* out);
/*
 * jump_voice_mask: has_jump_voice_mask=0 passes std::nullopt; otherwise the
 * unsigned value is used.
 */
ef_status ef_audio_load_snapshot(ef_audio* audio, const uint8_t* data, size_t len,
                                 int32_t keep_music_position, int32_t has_jump_voice_mask,
                                 uint32_t jump_voice_mask, int32_t finish_script_fades,
                                 int32_t restart_music);
ef_status ef_audio_inspect_snapshot(const uint8_t* data, size_t len);

/* ------------------------------------------------------------------------- */
/* Textures                                                                   */
/* ------------------------------------------------------------------------- */

typedef struct ef_texture_desc {
    uint32_t struct_size;
    ef_bytes name, source;
    uint32_t canvas_width, canvas_height;
    int32_t content_x, content_y, content_width, content_height;
    int32_t has_mask;
    uint32_t width, height;                /* pixel dimensions of the visible crop */
} ef_texture_desc;

/* Loads a UI texture by original name bytes via GameSession::ui_texture. */
ef_status ef_session_load_texture(ef_session* session, const char* name, size_t name_len,
                                  ef_texture** out);
ef_status ef_texture_describe(const ef_texture* texture, ef_texture_desc* out);
/* Straight RGBA8 copy of the texture pixels. */
ef_status ef_texture_copy_pixels(const ef_texture* texture, ef_rgba_image* out);
void ef_texture_free(ef_texture* texture);

/* ------------------------------------------------------------------------- */
/* Snapshots and PC saves                                                     */
/* ------------------------------------------------------------------------- */

ef_status ef_session_snapshot(ef_session* session, ef_bytes* out);
ef_status ef_session_inspect_snapshot(const uint8_t* data, size_t len, ef_snapshot_verify_cb verify,
                                      void* user);
ef_status ef_session_restore_snapshot(ef_session* session, const uint8_t* data, size_t len,
                                      ef_snapshot_verify_cb verify, void* user,
                                      int32_t keep_music_position,
                                      int32_t migrate_legacy_system_variables, int32_t restart_music);
ef_status ef_session_restore_pc_save(ef_session* session, const uint8_t* data, size_t len);
ef_status ef_session_load_pc_save_candidate(ef_session* session, const uint8_t* data, size_t len,
                                            const ef_session* previous);
ef_status ef_session_export_pc_save(ef_session* session, const uint32_t* pixels, uint32_t pixel_count,
                                    int32_t width, int32_t height, ef_bytes* out);
ef_status ef_session_export_presented_pc_save(ef_session* session, ef_bytes* out);
ef_status ef_session_save_slot_art(const ef_session* session, int32_t* out);

typedef struct ef_pc_save_layout {
    uint32_t struct_size;
    uint32_t render_layers, layer_limit, layer_records;
    uint64_t message_width, loaded_message_width;
    int32_t source;                        /* 0 = GameFiles, 2 = Executable */
} ef_pc_save_layout;
ef_status ef_session_pc_save_layout(const ef_session* session, ef_pc_save_layout* out);

typedef struct ef_pc_save_preview {
    uint32_t struct_size;
    int32_t time[7];
    int32_t artwork, width, height;
    ef_bytes summary;
    uint32_t* pixels;
    uint32_t pixel_count;
    int32_t* vars;
    uint32_t var_count;
} ef_pc_save_preview;
void ef_pc_save_preview_free(ef_pc_save_preview* preview);
ef_status ef_session_inspect_pc_save(const uint8_t* data, size_t len, size_t picture_budget,
                                     ef_pc_save_preview* out);
/* Wraps GameSession::pc_system_save_versions(root, analyze_executable). */
ef_status ef_pc_save_versions(const char* utf8_root, int32_t analyze_executable, int32_t out[2]);
/* Wraps GameSession::pc_system_save_format(root, analyze_executable): {version, trial}. */
ef_status ef_pc_save_format(const char* utf8_root, int32_t analyze_executable, int32_t out[2]);

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* EMBERFALL_C_H */
