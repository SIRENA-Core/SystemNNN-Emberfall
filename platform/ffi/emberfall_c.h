/*
 * Emberfall C ABI facade (Phase 0 skeleton).
 *
 * This header is plain C (C11) and can also be included from C++17. It must
 * never expose STL types, templates or exceptions.
 *
 * Phase 0 scope: runtime creation/fork/free, version/ABI queries, the
 * thread-local error string and the ef_bytes allocation convention. Session,
 * audio, texture, chart and render-backend entry points arrive in Phase 1;
 * every later function adds `ef_abi_version()` verification and DTO
 * `struct_size` fields on top of this skeleton.
 */
#ifndef EMBERFALL_C_H
#define EMBERFALL_C_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define EF_ABI_VERSION 1u

typedef enum ef_status {
    EF_STATUS_OK = 0,
    EF_STATUS_INVALID_ARGUMENT = 1,
    EF_STATUS_NOT_FOUND = 2,
    EF_STATUS_EXCEPTION = 3,
    EF_STATUS_UNKNOWN = 4
} ef_status;

/* Opaque handles. Only ef_runtime is implemented in Phase 0. */
typedef struct ef_runtime ef_runtime;
typedef struct ef_session ef_session;
typedef struct ef_audio ef_audio;
typedef struct ef_texture ef_texture;
typedef struct ef_chart ef_chart;

/*
 * POD byte span.
 *
 * Ownership: data returned to the caller is allocated by this facade with the
 * C allocator (malloc-compatible) and must be released with ef_bytes_free()
 * or the matching ef_free_* function. An empty span (data == NULL) is a safe
 * no-op for ef_bytes_free(). Borrowed spans (e.g. the pointer returned by
 * ef_last_error()) must never be passed to ef_bytes_free().
 */
typedef struct ef_bytes {
    const uint8_t* data;
    size_t len;
} ef_bytes;

/*
 * Threading contract:
 *  - ef_last_error() returns a thread-local message; the returned pointer is
 *    owned by the facade and stays valid until the next facade call on the
 *    same thread.
 *  - Each runtime handle is owned by the thread that created it unless the
 *    host serializes access itself. RuntimeContext handles may be shared
 *    across sessions (created via ef_runtime_create or ef_runtime_fork); the
 *    underlying RuntimeContext guards its state with an internal mutex, and
 *    callbacks invoked under that lock must not re-enter the same context.
 *  - Callbacks crossing this ABI must not re-enter the facade on the same
 *    context and must not unwind C++ exceptions.
 *
 * Error model:
 *  - Every extern "C" entry point wraps its body in try/catch(...) on the C++
 *    side and converts failures to ef_status (EXCEPTION for std::exception,
 *    UNKNOWN for anything else); the detail is available via ef_last_error().
 *  - The Rust side must never unwind a panic across this FFI boundary
 *    (catch_unwind / abort at the JNI or callback edge).
 *  - ef_abi_version() stays the compatibility gate; Phase 1 adds it to all
 *    DTO entry points together with per-struct struct_size fields.
 */

/* ABI layout contract used by the C header and Rust bindings: 32/64-bit safe. */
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

uint32_t ef_abi_version(void);
const char* ef_version_string(void);

/*
 * Creates a runtime rooted at a UTF-8 directory path (may be an empty
 * directory or one without game files; missing defaults fall back to built-in
 * values). On success writes a new handle to *out and returns EF_STATUS_OK.
 * On failure *out is set to NULL when it is non-NULL.
 */
ef_status ef_runtime_create(const char* utf8_root, ef_runtime** out);

/*
 * Deep-copies the shared RuntimeContext (reference-counted state, not the
 * live session) into a new independent handle. The source handle is not
 * modified and remains valid.
 */
ef_status ef_runtime_fork(const ef_runtime* runtime, ef_runtime** out);

/* Releases a handle. Passing NULL is a safe no-op. */
void ef_runtime_free(ef_runtime* runtime);

/*
 * Returns the last error message on the calling thread ("" when the last call
 * succeeded). The pointer is owned by the facade; do not free it.
 */
const char* ef_last_error(void);

/*
 * Frees a span previously returned by this facade. Passing {NULL, 0} is a
 * safe no-op. Never pass borrowed pointers or pointers from other allocators.
 */
void ef_bytes_free(ef_bytes bytes);

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* EMBERFALL_C_H */
