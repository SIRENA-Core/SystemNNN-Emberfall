/*
 * Emberfall RenderBackend wire protocol (ABI 2).
 *
 * Plain C header (C11 / C++17). It describes the command list that the C++
 * `Layers` emitter hands to the Rust `emberfall-gpu` layer compositor
 * (`ef_android_wgpu_present_story_ops_v2`). The Rust side mirrors these structs
 * with `#[repr(C)]` and asserts the same size/offsets.
 *
 * Semantics: each op is one full-canvas pass applied in order to an opaque
 * `Rgba8Unorm` scene texture that starts cleared to opaque black. The integer
 * math matches `platform/render/src/layers.cpp` byte for byte:
 *
 *  - TINT (`tint<255,127>`): `alpha <= 0` leaves the scene unchanged;
 *    `a = min(alpha, 255)`; per channel
 *    `out = (dst * (255 - a) + clamp(color, 0, 255) * a + 127) / 255`
 *    (unsigned integer division; the uniform-color and `a == 255` cases are
 *    covered by the same formula).
 *
 *  - PICTURE (Standard blend, `picture()` `paint_pixel`):
 *      * `opacity <= 0`, empty source or destination extents are no-ops and
 *        must not be emitted.
 *      * Clip the destination to the canvas, then map each output pixel
 *        `(x, y)` to canvas source coordinates
 *        `sx = source.x + ((x - destination.x) * source.width) / destination.width`
 *        and the equivalent `sy` (non-negative truncating integer division).
 *        Pixels with `sx`/`sy` outside `content` are skipped. The texture
 *        texel is `(sy - content.y, sx - content.x)`.
 *      * `color_key` is honoured only when `has_mask == 0`; texels whose RGB
 *        equals the texture's `(0, 0)` pixel RGB are skipped.
 *      * `add[c]` is clamped to `[-255, 255]`.
 *      * `mask = use_alpha ? texel.a : 255`;
 *        `a = (mask * opacity + 50) / 100`; `a == 0` skips the pixel.
 *      * `value[c] = clamp(texel[c] + add[c], 0, 255)`;
 *        `a == 255 -> value`; otherwise
 *        `((value * a) >> 8) + ((dst * (256 - a)) >> 8)`.
 *      * `additive`: `dst = min(255, dst + (clamp(texel + add, 0, 255) * opacity) / 100)`.
 *      * Output alpha is always 255 (opaque).
 *
 *  Textures are straight RGBA8 crop pixels (`Texture::pixels.rgba`,
 *  `texture_width * texture_height * 4` bytes). `texture_width`/`height`
 *  equal `content.width`/`height`. `texture_token` is a process-unique,
 *  monotonic identity for a live `render::Texture` object; the GPU texture
 *  cache is keyed by `(texture_token, texture_width, texture_height)`.
 */
#ifndef EMBERFALL_RENDER_BACKEND_H
#define EMBERFALL_RENDER_BACKEND_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define EF_RENDER_BACKEND_ABI 2u

typedef struct ef_render_rect {
    int32_t x, y, width, height;
} ef_render_rect;

enum ef_render_op_kind {
    EF_RENDER_OP_PICTURE = 1, /* picture() Standard blend pixels */
    EF_RENDER_OP_TINT = 2,    /* full-canvas tint<255,127> */
    /*
     * BLUR (effect 77, blur_screen_picture) and BLUR_MASK (effects 125/126,
     * blur_character) reuse the picture texture fields plus:
     *   opacity = kernel_x, color[0] = kernel_y,
     *   alpha = flags (bit0: background/126, bit1: repeat_bottom/125).
     * `content`, `destination`, `texture_rgba`, `texture_token`,
     * `texture_width`, `texture_height` and `has_mask` keep their picture
     * meaning; `source`, `add`, `use_alpha`, `color_key`, `additive` and
     * `color[1..2]` are zero. See layer_compose.rs for the exact integer
     * formulas mirrored from effects.cpp.
     */
    EF_RENDER_OP_BLUR = 3,
    EF_RENDER_OP_BLUR_MASK = 4,
    /* Wipe blends the prior pass with texture_rgba using color=(type,step,total)
     * and, for scanline effects, a bounded table of signed integers. */
    EF_RENDER_OP_WIPE = 5,
    /* Effect-specific, signed parameters. additive carries the effect selector. */
    EF_RENDER_OP_EFFECT = 6,
    /* Premultiplied message, before the last screen effect, never the cursor. */
    EF_RENDER_OP_MESSAGE = 7,
    /* Clipped LPRINT background filter. */
    EF_RENDER_OP_BACKDROP = 8
};

typedef struct ef_render_layer_op {
    int32_t kind;
    /* picture fields (kind == EF_RENDER_OP_PICTURE) */
    const uint8_t* texture_rgba;   /* straight RGBA8 crop pixels, width*height*4 bytes */
    uint64_t texture_token;        /* stable identity for texture caching */
    uint32_t texture_width, texture_height; /* pixel dimensions of the crop */
    int32_t has_mask;
    ef_render_rect content;        /* Texture::content in canvas coordinates */
    ef_render_rect source, destination; /* canvas coordinates */
    int32_t opacity;               /* percent 0..100 (clamped by the emitter) */
    int32_t add[3];                /* clamped -255..255 */
    int32_t use_alpha, color_key, additive; /* booleans as 0/1 */
    /* tint fields (kind == EF_RENDER_OP_TINT) */
    int32_t color[3];              /* clamped 0..255 */
    int32_t alpha;                 /* 0..255 (scale 255, rounding 127) */
    /* blur fields: kind 3/4 reuse opacity (kernel_x), color[0] (kernel_y)
     * and alpha (flags); the remaining padding keeps the 128-byte layout. */
    /* ABI 2 extension. The first 128 bytes are the original LP64 record.
     * Optional buffers have the same lifetime as texture_rgba. */
    const int32_t* wipe_data;
    uint32_t wipe_len;             /* elements, not bytes */
    const uint8_t* detail_rgba;
    uint64_t detail_token;
    ef_render_rect detail_content; /* width and height are the stored dimensions */
} ef_render_layer_op;

#if defined(__cplusplus)
#define EF_RB_STATIC_ASSERT(condition, message) static_assert(condition, message)
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
#define EF_RB_STATIC_ASSERT(condition, message) _Static_assert(condition, message)
#else
#define EF_RB_STATIC_ASSERT_CAT_(a, b) a##b
#define EF_RB_STATIC_ASSERT_EXPAND_(a, b) EF_RB_STATIC_ASSERT_CAT_(a, b)
#define EF_RB_STATIC_ASSERT(condition, message) \
    typedef char EF_RB_STATIC_ASSERT_EXPAND_(ef_rb_static_assert_line_, __LINE__)[(condition) ? 1 : -1]
#endif

EF_RB_STATIC_ASSERT(sizeof(ef_render_rect) == 16, "ef_render_rect size mismatch");
EF_RB_STATIC_ASSERT(offsetof(ef_render_rect, x) == 0, "ef_render_rect.x offset mismatch");
EF_RB_STATIC_ASSERT(offsetof(ef_render_rect, y) == 4, "ef_render_rect.y offset mismatch");
EF_RB_STATIC_ASSERT(offsetof(ef_render_rect, width) == 8, "ef_render_rect.width offset mismatch");
EF_RB_STATIC_ASSERT(offsetof(ef_render_rect, height) == 12, "ef_render_rect.height offset mismatch");

#if UINTPTR_MAX == 0xFFFFFFFFFFFFFFFFULL
/* LP64 layout shared by Android arm64, macOS arm64 and desktop x86-64. */
EF_RB_STATIC_ASSERT(sizeof(ef_render_layer_op) == 176, "ef_render_layer_op size mismatch");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, kind) == 0, "kind offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, texture_rgba) == 8, "texture_rgba offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, texture_token) == 16, "texture_token offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, texture_width) == 24, "texture_width offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, texture_height) == 28, "texture_height offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, has_mask) == 32, "has_mask offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, content) == 36, "content offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, source) == 52, "source offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, destination) == 68, "destination offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, opacity) == 84, "opacity offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, add) == 88, "add offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, use_alpha) == 100, "use_alpha offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, color_key) == 104, "color_key offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, additive) == 108, "additive offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, color) == 112, "color offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, alpha) == 124, "alpha offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, wipe_data) == 128, "wipe data offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, wipe_len) == 136, "wipe length offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, detail_rgba) == 144, "detail pixels offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, detail_token) == 152, "detail token offset");
EF_RB_STATIC_ASSERT(offsetof(ef_render_layer_op, detail_content) == 160, "detail rectangle offset");
#endif

#ifdef __cplusplus
} /* extern "C" */
#endif

#endif /* EMBERFALL_RENDER_BACKEND_H */
