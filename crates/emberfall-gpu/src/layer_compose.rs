//! Phase 4 GPU layer composition (RenderBackend op list, ABI 2).
//!
//! Mirrors `platform/ffi/emberfall_render_backend.h` and the integer formulas
//! of `platform/render/src/layers.cpp` (`tint<255,127>` and the Standard blend
//! `picture()` painter) byte for byte. The C++ emitter turns a frame's enabled
//! scene layers into an ordered list of full-canvas ops:
//!
//!  - `EF_RENDER_OP_TINT` tints every pixel of the current scene;
//!  - `EF_RENDER_OP_PICTURE` samples a straight RGBA8 crop texture with the
//!    CPU's truncating source-coordinate mapping, clips to the canvas and
//!    blends with `((value * a) >> 8) + ((dst * (256 - a)) >> 8)`;
//!  - `EF_RENDER_OP_BLUR` (effect 77) replaces the whole canvas with the
//!    box-blurred canvas image and `EF_RENDER_OP_BLUR_MASK` (effects 125/126)
//!    blends/replaces a clipped blur or the `(1, 1)` `normal_picture()` view.
//!    Both mirror `effects.cpp`'s rolling integer sums byte for byte.
//!  - `WIPE` and `EFFECT` consume the script's geometry and lookup tables.
//!  - `BACKDROP` and `MESSAGE` precede a visible final screen slot. The
//!    pre-multiplied message is blended exactly once, before or after ops.
//!
//! Ping-pong `Rgba8Unorm` scene textures start cleared to opaque black, one
//! full-screen pass per op, and the result feeds the Phase 3 clean/display
//! composition (`scene ⊕ plane -> clean`, `clean ⊕ floating -> swap chain`).
//! Picture textures are cached per window keyed by
//! `(texture_token, texture_width, texture_height)`.

use crate::MAX_FRAME_DIMENSION;

pub const EF_RENDER_BACKEND_ABI: u32 = 2;
pub const EF_RENDER_OP_PICTURE: i32 = 1;
pub const EF_RENDER_OP_TINT: i32 = 2;
pub const EF_RENDER_OP_BLUR: i32 = 3;
pub const EF_RENDER_OP_BLUR_MASK: i32 = 4;
pub const EF_RENDER_OP_WIPE: i32 = 5;
pub const EF_RENDER_OP_EFFECT: i32 = 6;
pub const EF_RENDER_OP_MESSAGE: i32 = 7;
pub const EF_RENDER_OP_BACKDROP: i32 = 8;

/// Mirrors `ef_render_rect` in `platform/ffi/emberfall_render_backend.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EfRenderRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Mirrors `ef_render_layer_op` in `platform/ffi/emberfall_render_backend.h`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct EfRenderLayerOp {
    pub kind: i32,
    /* picture fields (kind == EF_RENDER_OP_PICTURE) */
    pub texture_rgba: *const u8,
    pub texture_token: u64,
    pub texture_width: u32,
    pub texture_height: u32,
    pub has_mask: i32,
    pub content: EfRenderRect,
    pub source: EfRenderRect,
    pub destination: EfRenderRect,
    pub opacity: i32,
    pub add: [i32; 3],
    pub use_alpha: i32,
    pub color_key: i32,
    pub additive: i32,
    /* tint fields (kind == EF_RENDER_OP_TINT) */
    pub color: [i32; 3],
    pub alpha: i32,
    pub wipe_data: *const i32,
    pub wipe_len: u32,
    pub detail_rgba: *const u8,
    pub detail_token: u64,
    pub detail_content: EfRenderRect,
}

impl Default for EfRenderLayerOp {
    fn default() -> Self {
        Self {
            kind: 0,
            texture_rgba: std::ptr::null(),
            texture_token: 0,
            texture_width: 0,
            texture_height: 0,
            has_mask: 0,
            content: EfRenderRect::default(),
            source: EfRenderRect::default(),
            destination: EfRenderRect::default(),
            opacity: 0,
            add: [0; 3],
            use_alpha: 0,
            color_key: 0,
            additive: 0,
            color: [0; 3],
            alpha: 0,
            wipe_data: std::ptr::null(),
            wipe_len: 0,
            detail_rgba: std::ptr::null(),
            detail_token: 0,
            detail_content: EfRenderRect::default(),
        }
    }
}

// ---------------------------------------------------------------------------
// CPU reference implementation (mirrors layers.cpp).
// ---------------------------------------------------------------------------

/// Mirrors `tint<255, 127>` in `layers.cpp` (opaque RGB pixels).
pub fn cpu_apply_tint(rgb: &mut [u8], width: u32, height: u32, color: [i32; 3], alpha: i32) {
    let pixels = width as usize * height as usize;
    assert!(rgb.len() >= pixels * 3, "tint canvas too small");
    if alpha <= 0 {
        return;
    }
    let c = [
        color[0].clamp(0, 255) as u32,
        color[1].clamp(0, 255) as u32,
        color[2].clamp(0, 255) as u32,
    ];
    let a = alpha.min(255) as u32;
    let inverse = 255u32 - a;
    for pixel in rgb[..pixels * 3].chunks_exact_mut(3) {
        for j in 0..3 {
            let value = pixel[j] as u32;
            pixel[j] = ((value * inverse + c[j] * a + 127) / 255) as u8;
        }
    }
}

/// Parameters for one Standard-blend picture op (see `picture()` in layers.cpp).
pub struct PictureRef<'a> {
    pub texture_rgba: &'a [u8],
    pub texture_width: u32,
    pub texture_height: u32,
    pub has_mask: bool,
    pub content: [i32; 4],
    pub source: [i32; 4],
    pub destination: [i32; 4],
    pub opacity: i32,
    pub add: [i32; 3],
    pub use_alpha: bool,
    pub color_key: bool,
    pub additive: bool,
}

struct PaintContext {
    color_key: bool,
    has_key_pixel: bool,
    key: [u8; 3],
    opacity: u32,
    add: [i32; 3],
    use_alpha: bool,
    additive: bool,
}

#[inline]
fn paint_pixel(dst: &mut [u8], src: &[u8; 4], ctx: &PaintContext) {
    if ctx.color_key
        && ctx.has_key_pixel
        && src[0] == ctx.key[0]
        && src[1] == ctx.key[1]
        && src[2] == ctx.key[2]
    {
        return;
    }
    if ctx.additive {
        for c in 0..3 {
            let value = (i32::from(src[c]) + ctx.add[c]).clamp(0, 255) as u32;
            dst[c] = (u32::from(dst[c]) + value * ctx.opacity / 100).min(255) as u8;
        }
        return;
    }
    let mask = if ctx.use_alpha { u32::from(src[3]) } else { 255 };
    let a = (mask * ctx.opacity + 50) / 100;
    if a == 0 {
        return;
    }
    if a == 255 {
        for c in 0..3 {
            dst[c] = (i32::from(src[c]) + ctx.add[c]).clamp(0, 255) as u8;
        }
        return;
    }
    let inverse = 256 - a;
    for c in 0..3 {
        let value = (i32::from(src[c]) + ctx.add[c]).clamp(0, 255) as u32;
        dst[c] = (((value * a) >> 8) + ((u32::from(dst[c]) * inverse) >> 8)) as u8;
    }
}

/// Mirrors the Standard-blend path of `picture()` (opaque RGB destination).
pub fn cpu_apply_picture(canvas_rgb: &mut [u8], canvas_w: u32, canvas_h: u32, pic: &PictureRef<'_>) {
    let pixels = canvas_w as usize * canvas_h as usize;
    assert!(canvas_rgb.len() >= pixels * 3, "picture canvas too small");
    let percent = pic.opacity;
    let [sx0, sy0, sw, sh] = pic.source;
    let [dx, dy, dw, dh] = pic.destination;
    let [cx, cy, cw, ch] = pic.content;
    if percent <= 0 || sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 {
        return;
    }
    let x0 = 0.max(dx);
    let y0 = 0.max(dy);
    let x1 = (i64::from(canvas_w)).min(i64::from(dx) + i64::from(dw)) as i32;
    let y1 = (i64::from(canvas_h)).min(i64::from(dy) + i64::from(dh)) as i32;
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let color_key = pic.color_key && !pic.has_mask;
    let opacity = percent.min(100) as u32;
    let mut add = pic.add;
    for delta in &mut add {
        *delta = (*delta).clamp(-255, 255);
    }
    let tex = pic.texture_rgba;
    let tex_w = pic.texture_width as i64;
    let tex_h = pic.texture_height as i64;
    let ctx = PaintContext {
        color_key,
        has_key_pixel: tex.len() >= 4,
        key: if tex.len() >= 4 {
            [tex[0], tex[1], tex[2]]
        } else {
            [0, 0, 0]
        },
        opacity,
        add,
        use_alpha: pic.use_alpha,
        additive: pic.additive,
    };
    let read_texel = |tx: i64, ty: i64| -> Option<[u8; 4]> {
        if tx < 0 || tx >= tex_w || ty < 0 || ty >= tex_h {
            return None;
        }
        let index = ((ty * tex_w + tx) * 4) as usize;
        if index + 4 > tex.len() {
            return None;
        }
        Some([tex[index], tex[index + 1], tex[index + 2], tex[index + 3]])
    };
    if sw == dw && sh == dh {
        let source_x = i64::from(sx0) - i64::from(dx);
        let source_y = i64::from(sy0) - i64::from(dy);
        let left = (source_x + i64::from(x0)).max(i64::from(cx));
        let top = (source_y + i64::from(y0)).max(i64::from(cy));
        let right = (source_x + i64::from(x1)).min(i64::from(cx) + i64::from(cw));
        let bottom = (source_y + i64::from(y1)).min(i64::from(cy) + i64::from(ch));
        if left >= right || top >= bottom {
            return;
        }
        let dest_x = left - source_x;
        let texture_x = left - i64::from(cx);
        for y in top..bottom {
            let ty = y - i64::from(cy);
            let dest_y = y - source_y;
            if ty < 0 || ty >= i64::from(ch) || dest_y < 0 || dest_y >= i64::from(canvas_h) {
                continue;
            }
            for x in 0..(right - left) {
                let texture_col = texture_x + x;
                if texture_col < 0 || texture_col >= i64::from(cw) {
                    continue;
                }
                let Some(texel) = read_texel(texture_col, ty) else {
                    continue;
                };
                let dest_col = dest_x + x;
                if dest_col < 0 || dest_col >= i64::from(canvas_w) {
                    continue;
                }
                let di = (dest_y as usize * canvas_w as usize + dest_col as usize) * 3;
                paint_pixel(&mut canvas_rgb[di..di + 3], &texel, &ctx);
            }
        }
        return;
    }
    for y in y0..y1 {
        let sy = i64::from(sy0)
            + (i64::from(y - dy) * i64::from(sh)) / i64::from(dh)
            - i64::from(cy);
        if sy < 0 || sy >= i64::from(ch) {
            continue;
        }
        for x in x0..x1 {
            let sx = i64::from(sx0)
                + (i64::from(x - dx) * i64::from(sw)) / i64::from(dw)
                - i64::from(cx);
            if sx < 0 || sx >= i64::from(cw) {
                continue;
            }
            let Some(texel) = read_texel(sx, sy) else {
                continue;
            };
            let di = (y as usize * canvas_w as usize + x as usize) * 3;
            paint_pixel(&mut canvas_rgb[di..di + 3], &texel, &ctx);
        }
    }
}

/// Parameters for one `EF_RENDER_OP_BLUR` op (effect 77 `blur_screen_picture`).
pub struct BlurRef<'a> {
    pub texture_rgba: &'a [u8],
    pub texture_width: u32,
    pub texture_height: u32,
    pub content: [i32; 4],
    pub destination: [i32; 4],
    pub kernel_x: i32,
    pub kernel_y: i32,
}

/// Parameters for one `EF_RENDER_OP_BLUR_MASK` op (effects 125/126).
pub struct BlurMaskRef<'a> {
    pub texture_rgba: &'a [u8],
    pub texture_width: u32,
    pub texture_height: u32,
    pub has_mask: bool,
    pub content: [i32; 4],
    pub destination: [i32; 4],
    pub kernel_x: i32,
    pub kernel_y: i32,
    pub background: bool,
    pub repeat_bottom: bool,
}

#[inline]
fn texel_canvas(tex: &[u8], tex_w: i64, tex_h: i64, cx: i64, cy: i64, x: i64, y: i64) -> [u8; 4] {
    let tx = x - cx;
    let ty = y - cy;
    if tx < 0 || ty < 0 || tx >= tex_w || ty >= tex_h {
        return [0; 4];
    }
    let index = ((ty * tex_w + tx) * 4) as usize;
    if index + 4 > tex.len() {
        return [0; 4];
    }
    [tex[index], tex[index + 1], tex[index + 2], tex[index + 3]]
}

#[inline]
fn clamp_i32_i64(value: i64) -> i32 {
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

fn picture_ref<'a>(pic: &BlurRef<'a>, use_alpha: bool) -> PictureRef<'a> {
    let [_, _, dw, dh] = pic.destination;
    PictureRef {
        texture_rgba: pic.texture_rgba,
        texture_width: pic.texture_width,
        texture_height: pic.texture_height,
        has_mask: true,
        content: pic.content,
        source: [0, 0, dw, dh],
        destination: pic.destination,
        opacity: 100,
        add: [0; 3],
        use_alpha,
        color_key: false,
        additive: false,
    }
}

/// Mirrors `blur_screen_picture()` (effect 77) in `effects.cpp`.
pub fn cpu_apply_blur(canvas_rgb: &mut [u8], canvas_w: u32, canvas_h: u32, blur: &BlurRef<'_>) {
    let pixels = canvas_w as usize * canvas_h as usize;
    assert!(canvas_rgb.len() >= pixels * 3, "blur canvas too small");
    let [dx, dy, dw, dh] = blur.destination;
    let [cx, cy, _, _] = blur.content;
    let kx = blur.kernel_x;
    let ky = blur.kernel_y;
    if kx < 1 || ky < 1 || kx > 256 || ky > 256 || i64::from(kx) * i64::from(ky) > 256 {
        return;
    }
    if kx == 1 && ky == 1 {
        cpu_apply_picture(canvas_rgb, canvas_w, canvas_h, &picture_ref(blur, false));
        return;
    }
    let w = i64::from(canvas_w);
    let h = i64::from(canvas_h);
    let src_x = -i64::from(dx);
    let src_y = -i64::from(dy);
    if src_x < 0
        || src_y < 0
        || src_x + w > i64::from(dw)
        || src_y + h > i64::from(dh)
        || kx > canvas_w as i32
        || ky > canvas_h as i32
    {
        return;
    }
    let tex_w = i64::from(blur.texture_width);
    let tex_h = i64::from(blur.texture_height);
    let tex = blur.texture_rgba;
    let width = canvas_w as usize;
    let height = canvas_h as usize;
    let mut cols = vec![[0i32; 3]; width];
    #[allow(clippy::too_many_arguments)]
    fn update_cols(
        cols: &mut [[i32; 3]],
        tex: &[u8],
        tex_w: i64,
        tex_h: i64,
        cx: i64,
        cy: i64,
        src_x: i64,
        src_y: i64,
        row: i64,
        direction: i32,
    ) {
        for (x, col) in cols.iter_mut().enumerate() {
            let pixel = texel_canvas(tex, tex_w, tex_h, cx, cy, src_x + x as i64, src_y + row);
            for c in 0..3 {
                col[c] += i32::from(pixel[c]) * direction;
            }
        }
    }
    for y in 0..ky {
        update_cols(
            &mut cols,
            tex,
            tex_w,
            tex_h,
            i64::from(cx),
            i64::from(cy),
            src_x,
            src_y,
            i64::from(y),
            1,
        );
    }
    let end_x = w - i64::from(kx - 1);
    let end_y = h - i64::from(ky - 1);
    let div = 32767i32.min(65536 / (kx * ky));
    let mut previous_y = 0i32;
    for y in 0..height {
        let source_y = (y as i64 * end_y / h) as i32;
        if source_y != previous_y {
            update_cols(
                &mut cols,
                tex,
                tex_w,
                tex_h,
                i64::from(cx),
                i64::from(cy),
                src_x,
                src_y,
                i64::from(previous_y),
                -1,
            );
            update_cols(
                &mut cols,
                tex,
                tex_w,
                tex_h,
                i64::from(cx),
                i64::from(cy),
                src_x,
                src_y,
                i64::from(previous_y + ky),
                1,
            );
            previous_y = source_y;
        }
        let mut sums = [0i32; 3];
        for x in 0..kx as usize {
            for c in 0..3 {
                sums[c] += cols[x][c];
            }
        }
        let mut previous_x = 0i32;
        for x in 0..width {
            let source_x = (x as i64 * end_x / w) as i32;
            if source_x != previous_x {
                let enter = (previous_x + kx) as usize;
                let leave = previous_x as usize;
                for c in 0..3 {
                    sums[c] += cols[enter][c] - cols[leave][c];
                }
                previous_x = source_x;
            }
            let di = (y * width + x) * 3;
            for c in 0..3 {
                let value = ((((sums[c] >> 1) * div) >> 16) << 1) as u8;
                canvas_rgb[di + c] = value;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blur_update_column(
    columns: &mut [[i32; 4]],
    tex: &[u8],
    tex_w: i64,
    tex_h: i64,
    cx: i64,
    cy: i64,
    clip_left: i32,
    clip_top: i32,
    clip_right: i32,
    clip_bottom: i32,
    padding: i32,
    background: bool,
    row: i32,
    direction: i32,
    repeat: bool,
) {
    if row < clip_top {
        return;
    }
    let mut row = row;
    if row >= clip_bottom {
        if !repeat {
            return;
        }
        row = clip_bottom - 1;
    }
    for x in clip_left..clip_right {
        let pixel = texel_canvas(
            tex,
            tex_w,
            tex_h,
            cx,
            cy,
            i64::from(x),
            i64::from(row),
        );
        let index = (x - clip_left + padding) as usize;
        let col = &mut columns[index];
        let alpha = if background { 1 } else { i32::from(pixel[3]) };
        for c in 0..3 {
            col[c] += i32::from(pixel[c]) * alpha * direction;
        }
        col[3] += alpha * direction;
    }
}

#[inline]
fn blur_column(columns: &[[i32; 4]], clip_left: i32, padding: i32, x: i32) -> [i32; 4] {
    let index = (x - clip_left + padding) as usize;
    columns[index]
}

/// Mirrors `blur_character()` (effects 125/126) in `effects.cpp`, including
/// the `(1, 1)` `normal_picture()` branch and `repeat_bottom` row folding.
pub fn cpu_apply_blur_mask(
    canvas_rgb: &mut [u8],
    canvas_w: u32,
    canvas_h: u32,
    blur: &BlurMaskRef<'_>,
) {
    let pixels = canvas_w as usize * canvas_h as usize;
    assert!(canvas_rgb.len() >= pixels * 3, "blur mask canvas too small");
    let [dx, dy, dw, dh] = blur.destination;
    let [cx, cy, cw, ch] = blur.content;
    let kx = blur.kernel_x;
    let ky = blur.kernel_y;
    if kx < 1 || ky < 1 || kx > 256 || ky > 256 || i64::from(kx) * i64::from(ky) > 256 {
        return;
    }
    let tex_w = i64::from(blur.texture_width);
    let tex_h = i64::from(blur.texture_height);
    let tex = blur.texture_rgba;
    if kx == 1 && ky == 1 {
        if blur.background || blur.has_mask {
            let pic = PictureRef {
                texture_rgba: tex,
                texture_width: blur.texture_width,
                texture_height: blur.texture_height,
                has_mask: blur.has_mask,
                content: blur.content,
                source: [0, 0, dw, dh],
                destination: blur.destination,
                opacity: 100,
                add: [0; 3],
                use_alpha: !blur.background,
                color_key: false,
                additive: false,
            };
            cpu_apply_picture(canvas_rgb, canvas_w, canvas_h, &pic);
            return;
        }
        // normal_picture() alpha=true, has_mask=false: opaque colour-keyed copy
        // keyed on canvas texel (0, 0). Emitted ops require the crop to cover
        // the whole texture canvas, so texture_width/height are its extent.
        let w = i64::from(canvas_w);
        let h = i64::from(canvas_h);
        if i64::from(dx) >= w || i64::from(dy) >= h {
            return;
        }
        let key = texel_canvas(tex, tex_w, tex_h, i64::from(cx), i64::from(cy), 0, 0);
        let right = w.min(i64::from(dx) + i64::from(dw));
        let bottom = h.min(i64::from(dy) + i64::from(dh));
        let mut y = i64::from(dy).max(0);
        while y < bottom {
            let sy = y - i64::from(dy);
            let mut x = i64::from(dx).max(0);
            while x < right {
                let sx = x - i64::from(dx);
                if sx < 0 || sy < 0 || sx >= tex_w || sy >= tex_h {
                    x += 1;
                    continue;
                }
                let color = texel_canvas(tex, tex_w, tex_h, i64::from(cx), i64::from(cy), sx, sy);
                if color[0] == key[0] && color[1] == key[1] && color[2] == key[2] {
                    x += 1;
                    continue;
                }
                let di = ((y as usize) * canvas_w as usize + x as usize) * 3;
                canvas_rgb[di] = color[0];
                canvas_rgb[di + 1] = color[1];
                canvas_rgb[di + 2] = color[2];
                x += 1;
            }
            y += 1;
        }
        return;
    }
    if !blur.background && !blur.has_mask {
        return;
    }
    let clip_left = 0i32.max(cx);
    let clip_top = 0i32.max(cy);
    let clip_right = i64::from(dw).min(i64::from(cx) + i64::from(cw)) as i32;
    let clip_bottom = i64::from(dh).min(i64::from(cy) + i64::from(ch)) as i32;
    if clip_left >= clip_right || clip_top >= clip_bottom {
        return;
    }
    let xl = kx / 2;
    let xr = kx - xl;
    let yt = ky / 2;
    let yb = ky - yt;
    let w = i64::from(canvas_w);
    let h = i64::from(canvas_h);
    let left = (i64::from(dx) + i64::from(clip_left) - i64::from(xl))
        .clamp(0, w) as i32;
    let right = (i64::from(dx) + i64::from(clip_right) + i64::from(xr))
        .clamp(0, w) as i32;
    let top = (i64::from(dy) + i64::from(clip_top) - i64::from(yt))
        .clamp(0, h) as i32;
    let bottom = (i64::from(dy) + i64::from(clip_bottom) + i64::from(yb))
        .clamp(0, h) as i32;
    if left >= right || top >= bottom {
        return;
    }
    let repeat_bottom = !blur.background && blur.repeat_bottom && clip_bottom > 1;
    let padding = kx + 1;
    let column_count = (clip_right - clip_left + 2 * padding) as usize;
    let mut columns = vec![[0i32; 4]; column_count];
    let source_top = clamp_i32_i64(i64::from(top) - i64::from(dy));
    for row in (source_top - yt)..(source_top + yb) {
        blur_update_column(
            &mut columns,
            tex,
            tex_w,
            tex_h,
            i64::from(cx),
            i64::from(cy),
            clip_left,
            clip_top,
            clip_right,
            clip_bottom,
            padding,
            blur.background,
            row,
            1,
            false,
        );
    }
    let div = 32767i32.min(65536 / (kx * ky));
    for y in top..bottom {
        let sy = clamp_i32_i64(i64::from(y) - i64::from(dy));
        let initial_x = clamp_i32_i64(i64::from(left) - i64::from(dx));
        let mut sum = [0i32; 4];
        for x in (initial_x - xl)..(initial_x + xr) {
            let col = blur_column(&columns, clip_left, padding, x);
            for c in 0..4 {
                sum[c] += col[c];
            }
        }
        for x in left..right {
            if sum[3] > 0 {
                let di = ((y as usize) * canvas_w as usize + x as usize) * 3;
                let reciprocal = if blur.background {
                    32767i32.min(32768 / sum[3])
                } else {
                    0
                };
                for c in 0..3 {
                    let pixel = if blur.background {
                        ((sum[c] >> 1) * reciprocal) >> 14
                    } else {
                        let scaled =
                            (sum[c] >> 16) * div + (((((sum[c] & 65535) >> 1) * div) >> 16) << 1);
                        let alpha = ((((sum[3] >> 1) * div) >> 16) << 1) + 1;
                        let base = i32::from(canvas_rgb[di + c]);
                        ((scaled + base * (255 - alpha)) >> 8).clamp(0, 255)
                    };
                    canvas_rgb[di + c] = pixel as u8;
                }
            }
            let sx = clamp_i32_i64(i64::from(x) - i64::from(dx));
            let leaving = blur_column(&columns, clip_left, padding, sx - xl);
            let entering = blur_column(&columns, clip_left, padding, sx + xr);
            for c in 0..4 {
                sum[c] += entering[c] - leaving[c];
            }
        }
        blur_update_column(
            &mut columns,
            tex,
            tex_w,
            tex_h,
            i64::from(cx),
            i64::from(cy),
            clip_left,
            clip_top,
            clip_right,
            clip_bottom,
            padding,
            blur.background,
            sy - yt,
            -1,
            repeat_bottom,
        );
        blur_update_column(
            &mut columns,
            tex,
            tex_w,
            tex_h,
            i64::from(cx),
            i64::from(cy),
            clip_left,
            clip_top,
            clip_right,
            clip_bottom,
            padding,
            blur.background,
            sy + yb,
            1,
            repeat_bottom,
        );
    }
}

// ---------------------------------------------------------------------------
// Validation and uniform layout.
// ---------------------------------------------------------------------------

/// 8 x vec4<i32> (128 bytes): layout matches the WGSL `LayerParams` struct.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct LayerParams {
    op_meta: [i32; 4],
    dst_rect: [i32; 4],
    src_rect: [i32; 4],
    content_rect: [i32; 4],
    color_alpha: [i32; 4],
    add_flags: [i32; 4],
    tex_size: [i32; 4],
    reserved: [i32; 4],
}

impl LayerParams {
    fn as_bytes(&self) -> &[u8] {
        // SAFETY: LayerParams is #[repr(C)] and contains only i32 arrays (no
        // padding or uninitialised bytes), and self is a valid reference.
        unsafe {
            std::slice::from_raw_parts(
                (self as *const LayerParams).cast::<u8>(),
                std::mem::size_of::<LayerParams>(),
            )
        }
    }
}

struct ValidatedPicture {
    content: [i32; 4],
    source: [i32; 4],
    destination: [i32; 4],
    opacity: i32,
    add: [i32; 3],
    use_alpha: bool,
    color_key: bool,
    additive: bool,
    token: u64,
    tex_w: u32,
    tex_h: u32,
}

struct ValidatedBlur {
    content: [i32; 4],
    destination: [i32; 4],
    kx: i32,
    ky: i32,
    token: u64,
    tex_w: u32,
    tex_h: u32,
}

struct ValidatedBlurMask {
    content: [i32; 4],
    destination: [i32; 4],
    kx: i32,
    ky: i32,
    background: bool,
    repeat_bottom: bool,
    has_mask: bool,
    token: u64,
    tex_w: u32,
    tex_h: u32,
}

include!("wipe.rs");
include!("effects.rs");

type Upload = (u64, u32, u32, *const u8);

fn rect_values(r: EfRenderRect) -> [i32; 4] {
    [r.x, r.y, r.width, r.height]
}

fn texture_ref(token: u64, w: u32, h: u32, ptr: *const u8) -> Result<Option<Upload>, String> {
    if token == 0 && w == 0 && h == 0 && ptr.is_null() {
        return Ok(None);
    }
    if token == 0 || ptr.is_null() || !(1..=MAX_FRAME_DIMENSION).contains(&w)
        || !(1..=MAX_FRAME_DIMENSION).contains(&h)
    {
        return Err("invalid effect texture".into());
    }
    Ok(Some((token, w, h, ptr)))
}

fn extended_op(
    index: usize, op: &EfRenderLayerOp, width: u32, height: u32,
) -> Result<ValidatedOp, String> {
    let primary = texture_ref(op.texture_token, op.texture_width, op.texture_height, op.texture_rgba)?;
    let detail = texture_ref(op.detail_token, op.detail_content.width as u32,
        op.detail_content.height as u32, op.detail_rgba)?;
    let full = primary.is_some() && op.texture_width == width && op.texture_height == height;
    let ok = match op.kind {
        EF_RENDER_OP_WIPE => {
            let [kind, frame, count] = op.color;
            full && (0..96).contains(&kind) && (1..=65535).contains(&count)
                && (0..=count).contains(&frame)
                && op.wipe_len <= 161 * height
        }
        EF_RENDER_OP_EFFECT => valid_effect(op.additive, primary.is_some(), detail.is_some()),
        EF_RENDER_OP_MESSAGE => full,
        EF_RENDER_OP_BACKDROP => (0..4).contains(&op.additive),
        _ => false,
    };
    let radial_table = op.kind == EF_RENDER_OP_EFFECT && op.additive == 69;
    if !ok || (op.kind != EF_RENDER_OP_EFFECT && detail.is_some())
        || (op.wipe_len != 0 && (op.wipe_data.is_null() || !op.wipe_data.is_aligned()))
        || (radial_table && !(1..=11_586).contains(&op.wipe_len))
        || (op.kind != EF_RENDER_OP_WIPE && !radial_table && op.wipe_len != 0)
    {
        return Err(format!("op {index}: invalid extended operation {}", op.kind));
    }
    Ok(ValidatedOp::Extended { index, primary, detail })
}

enum ValidatedOp {
    Extended { index: usize, primary: Option<Upload>, detail: Option<Upload> },
    Tint {
        color: [i32; 3],
        alpha: i32,
    },
    Picture(ValidatedPicture, *const u8),
    Blur(ValidatedBlur, *const u8),
    BlurMask(ValidatedBlurMask, *const u8),
}

fn op_texture_upload(op: &ValidatedOp) -> Option<Upload> {
    match op {
        ValidatedOp::Picture(spec, ptr) => Some((spec.token, spec.tex_w, spec.tex_h, *ptr)),
        ValidatedOp::Blur(spec, ptr) => Some((spec.token, spec.tex_w, spec.tex_h, *ptr)),
        ValidatedOp::BlurMask(spec, ptr) => Some((spec.token, spec.tex_w, spec.tex_h, *ptr)),
        ValidatedOp::Extended { primary, .. } => *primary,
        ValidatedOp::Tint { .. } => None,
    }
}

/// Mirrors `gpu_blur_safe()` in layers.cpp so the emitter never emits a blur
/// op whose 32-bit WGSL coordinate arithmetic could overflow.
fn blur_math_safe(
    dst: &[i32; 4],
    content: &[i32; 4],
    canvas_w: i32,
    canvas_h: i32,
    kx: i32,
    ky: i32,
) -> bool {
    let fits = |value: i64| value >= i64::from(i32::MIN) && value <= i64::from(i32::MAX);
    let dx = i64::from(dst[0]);
    let dy = i64::from(dst[1]);
    let dw = i64::from(dst[2]);
    let dh = i64::from(dst[3]);
    let cx = i64::from(content[0]);
    let cy = i64::from(content[1]);
    let cw = i64::from(content[2]);
    let ch = i64::from(content[3]);
    let w = i64::from(canvas_w);
    let h = i64::from(canvas_h);
    let kx = i64::from(kx);
    let ky = i64::from(ky);
    if !fits(dx + dw) || !fits(dy + dh) || !fits(cx + cw) || !fits(cy + ch) {
        return false;
    }
    if !fits(-cx) || !fits(-cy) || !fits(-dx) || !fits(-dy) {
        return false;
    }
    if !fits(w - dx) || !fits(h - dy) {
        return false;
    }
    if !fits(dx + cx - kx) || !fits(dx + cx + kx) {
        return false;
    }
    if !fits(dy + cy - ky) || !fits(dy + cy + ky) {
        return false;
    }
    if !fits(dx + dw - kx) || !fits(dx + dw + kx) {
        return false;
    }
    if !fits(dy + dh - ky) || !fits(dy + dh + ky) {
        return false;
    }
    if !fits(cx + cw + kx) || !fits(cy + ch + ky) {
        return false;
    }
    if !fits(dx + cx + cw + kx) || !fits(dx + cx + cw - kx) {
        return false;
    }
    if !fits(dy + cy + ch + ky) || !fits(dy + cy + ch - ky) {
        return false;
    }
    if !fits(-dx - kx) || !fits(w - dx + kx) {
        return false;
    }
    if !fits(-dy - ky) || !fits(h - dy + ky) {
        return false;
    }
    if !fits(-dx - cx) || !fits(w - dx - cx) {
        return false;
    }
    if !fits(-dy - cy) || !fits(h - dy - cy) {
        return false;
    }
    true
}

fn validate_blur_texture(
    op: &EfRenderLayerOp,
    index: usize,
    content: &[i32; 4],
) -> Result<(u32, u32), String> {
    if op.texture_rgba.is_null() {
        return Err(format!("op {index}: null texture pointer"));
    }
    let tex_w = op.texture_width;
    let tex_h = op.texture_height;
    if tex_w == 0 || tex_h == 0 || tex_w > MAX_FRAME_DIMENSION || tex_h > MAX_FRAME_DIMENSION {
        return Err(format!("op {index}: invalid texture size {tex_w}x{tex_h}"));
    }
    if i64::from(tex_w) != i64::from(content[2]) || i64::from(tex_h) != i64::from(content[3]) {
        return Err(format!("op {index}: texture/content extent mismatch"));
    }
    if op.texture_token == 0 {
        return Err(format!("op {index}: zero texture token"));
    }
    (tex_w as usize)
        .checked_mul(tex_h as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| format!("op {index}: texture byte size overflow"))?;
    Ok((tex_w, tex_h))
}

fn rect_math_safe(
    src: &[i32; 4],
    dst: &[i32; 4],
    content: &[i32; 4],
    canvas_w: i32,
    canvas_h: i32,
) -> bool {
    let fits = |value: i64| value >= i64::from(i32::MIN) && value <= i64::from(i32::MAX);
    if !fits(i64::from(dst[0]) + i64::from(dst[2]))
        || !fits(i64::from(dst[1]) + i64::from(dst[3]))
        || !fits(i64::from(content[0]) + i64::from(content[2]))
        || !fits(i64::from(content[1]) + i64::from(content[3]))
    {
        return false;
    }
    let x0 = 0i64.max(i64::from(dst[0]));
    let y0 = 0i64.max(i64::from(dst[1]));
    let x1 = i64::from(canvas_w).min(i64::from(dst[0]) + i64::from(dst[2]));
    let y1 = i64::from(canvas_h).min(i64::from(dst[1]) + i64::from(dst[3]));
    if x1 <= x0 || y1 <= y0 {
        return true;
    }
    let max_dx = x1 - 1 - i64::from(dst[0]);
    let max_dy = y1 - 1 - i64::from(dst[1]);
    if max_dx > i64::from(i32::MAX) || max_dy > i64::from(i32::MAX) {
        return false;
    }
    let axis = |span: i64, dest_extent: i64, source_extent: i64, source_origin: i64| -> bool {
        if span < 0 || dest_extent <= 0 || source_extent <= 0 {
            return false;
        }
        let numerator = span * source_extent;
        if numerator > i64::from(i32::MAX) {
            return false;
        }
        fits(source_origin + numerator / dest_extent)
    };
    axis(
        max_dx,
        i64::from(dst[2]),
        i64::from(src[2]),
        i64::from(src[0]),
    ) && axis(
        max_dy,
        i64::from(dst[3]),
        i64::from(src[3]),
        i64::from(src[1]),
    )
}

fn validate_ops(
    ops: &[EfRenderLayerOp],
    canvas_w: u32,
    canvas_h: u32,
) -> Result<Vec<ValidatedOp>, String> {
    let mut out = Vec::with_capacity(ops.len());
    for (index, op) in ops.iter().enumerate() {
        match op.kind {
            EF_RENDER_OP_TINT => {
                let alpha = op.alpha.clamp(0, 255);
                if alpha <= 0 {
                    continue;
                }
                out.push(ValidatedOp::Tint {
                    color: [
                        op.color[0].clamp(0, 255),
                        op.color[1].clamp(0, 255),
                        op.color[2].clamp(0, 255),
                    ],
                    alpha,
                });
            }
            EF_RENDER_OP_PICTURE => {
                let src = [
                    op.source.x,
                    op.source.y,
                    op.source.width,
                    op.source.height,
                ];
                let dst = [
                    op.destination.x,
                    op.destination.y,
                    op.destination.width,
                    op.destination.height,
                ];
                let content = [
                    op.content.x,
                    op.content.y,
                    op.content.width,
                    op.content.height,
                ];
                // picture() no-ops: nothing to emit/apply.
                if op.opacity <= 0
                    || src[2] <= 0
                    || src[3] <= 0
                    || dst[2] <= 0
                    || dst[3] <= 0
                    || content[2] <= 0
                    || content[3] <= 0
                {
                    continue;
                }
                if op.texture_rgba.is_null() {
                    return Err(format!("op {index}: null texture pointer"));
                }
                let tex_w = op.texture_width;
                let tex_h = op.texture_height;
                if tex_w == 0
                    || tex_h == 0
                    || tex_w > MAX_FRAME_DIMENSION
                    || tex_h > MAX_FRAME_DIMENSION
                {
                    return Err(format!("op {index}: invalid texture size {tex_w}x{tex_h}"));
                }
                if i64::from(tex_w) != i64::from(content[2])
                    || i64::from(tex_h) != i64::from(content[3])
                {
                    return Err(format!("op {index}: texture/content extent mismatch"));
                }
                if op.texture_token == 0 {
                    return Err(format!("op {index}: zero texture token"));
                }
                if !rect_math_safe(
                    &src,
                    &dst,
                    &content,
                    canvas_w as i32,
                    canvas_h as i32,
                ) {
                    return Err(format!("op {index}: rectangle arithmetic out of range"));
                }
                (tex_w as usize)
                    .checked_mul(tex_h as usize)
                    .and_then(|pixels| pixels.checked_mul(4))
                    .ok_or_else(|| format!("op {index}: texture byte size overflow"))?;
                let mut add = [0i32; 3];
                for c in 0..3 {
                    add[c] = op.add[c].clamp(-255, 255);
                }
                let has_mask = op.has_mask != 0;
                let color_key = op.color_key != 0 && !has_mask;
                out.push(ValidatedOp::Picture(
                    ValidatedPicture {
                        content,
                        source: src,
                        destination: dst,
                        opacity: op.opacity.min(100),
                        add,
                        use_alpha: op.use_alpha != 0,
                        color_key,
                        additive: op.additive != 0,
                        token: op.texture_token,
                        tex_w,
                        tex_h,
                    },
                    op.texture_rgba,
                ));
            }
            EF_RENDER_OP_BLUR => {
                let dst = [
                    op.destination.x,
                    op.destination.y,
                    op.destination.width,
                    op.destination.height,
                ];
                let content = [
                    op.content.x,
                    op.content.y,
                    op.content.width,
                    op.content.height,
                ];
                let kx = op.opacity;
                let ky = op.color[0];
                if !(1..=256).contains(&kx)
                    || !(1..=256).contains(&ky)
                    || i64::from(kx) * i64::from(ky) > 256
                {
                    return Err(format!("op {index}: invalid blur kernel {kx}x{ky}"));
                }
                let (tex_w, tex_h) = validate_blur_texture(op, index, &content)?;
                if op.alpha != 0 {
                    return Err(format!("op {index}: blur flags must be zero"));
                }
                // blur_screen_picture() only draws when the destination covers
                // the canvas starting at a non-negative source origin.
                if dst[0] > 0
                    || dst[1] > 0
                    || -i64::from(dst[0]) + i64::from(canvas_w) > i64::from(dst[2])
                    || -i64::from(dst[1]) + i64::from(canvas_h) > i64::from(dst[3])
                {
                    return Err(format!("op {index}: blur destination does not cover canvas"));
                }
                if !blur_math_safe(&dst, &content, canvas_w as i32, canvas_h as i32, kx, ky) {
                    return Err(format!("op {index}: blur rectangle arithmetic out of range"));
                }
                out.push(ValidatedOp::Blur(
                    ValidatedBlur {
                        content,
                        destination: dst,
                        kx,
                        ky,
                        token: op.texture_token,
                        tex_w,
                        tex_h,
                    },
                    op.texture_rgba,
                ));
            }
            EF_RENDER_OP_BLUR_MASK => {
                let dst = [
                    op.destination.x,
                    op.destination.y,
                    op.destination.width,
                    op.destination.height,
                ];
                let content = [
                    op.content.x,
                    op.content.y,
                    op.content.width,
                    op.content.height,
                ];
                let kx = op.opacity;
                let ky = op.color[0];
                if !(1..=256).contains(&kx)
                    || !(1..=256).contains(&ky)
                    || i64::from(kx) * i64::from(ky) > 256
                {
                    return Err(format!("op {index}: invalid blur kernel {kx}x{ky}"));
                }
                let (tex_w, tex_h) = validate_blur_texture(op, index, &content)?;
                let flags = op.alpha;
                if flags < 0 || (flags & !3) != 0 {
                    return Err(format!("op {index}: invalid blur flags {flags}"));
                }
                let background = (flags & 1) != 0;
                let repeat_bottom = (flags & 2) != 0;
                if repeat_bottom && background {
                    return Err(format!(
                        "op {index}: background blur cannot set repeat_bottom"
                    ));
                }
                if !blur_math_safe(&dst, &content, canvas_w as i32, canvas_h as i32, kx, ky) {
                    return Err(format!("op {index}: blur mask rectangle arithmetic out of range"));
                }
                let has_mask = op.has_mask != 0;
                let area = i64::from(kx) * i64::from(ky);
                if area > 1 {
                    if content[0] < 0 || content[1] < 0 {
                        return Err(format!(
                            "op {index}: blur mask requires a non-negative content origin"
                        ));
                    }
                    if !background && !has_mask {
                        return Err(format!(
                            "op {index}: unmasked blur mask requires has_mask"
                        ));
                    }
                    if repeat_bottom {
                        let clip_bottom =
                            i64::from(dst[3]).min(i64::from(content[1]) + i64::from(content[3]));
                        if clip_bottom <= 1 {
                            return Err(format!(
                                "op {index}: repeat_bottom requires clip_bottom > 1"
                            ));
                        }
                    }
                } else {
                    if repeat_bottom {
                        return Err(format!(
                            "op {index}: repeat_bottom requires a blur kernel"
                        ));
                    }
                    if !background && !has_mask && (content[0] != 0 || content[1] != 0) {
                        return Err(format!(
                            "op {index}: unmasked (1,1) blur requires a full-canvas crop origin"
                        ));
                    }
                }
                out.push(ValidatedOp::BlurMask(
                    ValidatedBlurMask {
                        content,
                        destination: dst,
                        kx,
                        ky,
                        background,
                        repeat_bottom,
                        has_mask,
                        token: op.texture_token,
                        tex_w,
                        tex_h,
                    },
                    op.texture_rgba,
                ));
            }
            EF_RENDER_OP_WIPE | EF_RENDER_OP_EFFECT | EF_RENDER_OP_MESSAGE | EF_RENDER_OP_BACKDROP => {
                out.push(extended_op(index, op, canvas_w, canvas_h)?);
            }
            other => return Err(format!("op {index}: unsupported kind {other}")),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// GPU resources.
// ---------------------------------------------------------------------------

const LAYER_SHADER: &str = concat!(r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VertexOutput;
    out.position = vec4<f32>(positions[index], 0.0, 1.0);
    return out;
}

struct LayerParams {
    op_meta: vec4<i32>,      // kind, canvas_w, canvas_h, opacity
    dst_rect: vec4<i32>,     // x, y, width, height
    src_rect: vec4<i32>,     // x, y, width, height
    content_rect: vec4<i32>, // x, y, width, height
    color_alpha: vec4<i32>,  // color.rgb, alpha (tint)
    add_flags: vec4<i32>,    // add.rgb, flags (1=use_alpha, 2=color_key, 4=additive)
    tex_size: vec4<i32>,     // texture_w, texture_h, 0, 0
    reserved: vec4<i32>,
};

@group(0) @binding(0) var src_texture: texture_2d<f32>;
@group(0) @binding(1) var picture_texture: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: LayerParams;
@group(0) @binding(4) var detail_texture: texture_2d<f32>;

fn to_u8(value: f32) -> u32 {
    return u32(round(clamp(value, 0.0, 1.0) * 255.0));
}

fn channel(value: i32) -> u32 {
    return u32(clamp(value, 0, 255));
}

fn pack_rgb(rgb: vec3<u32>) -> vec4<f32> {
    return vec4<f32>(f32(rgb.x), f32(rgb.y), f32(rgb.z), 255.0) / 255.0;
}

@fragment
fn fs_tint(input: VertexOutput) -> @location(0) vec4<f32> {
    let coords = vec2<i32>(input.position.xy);
    let base = textureLoad(src_texture, coords, 0);
    let base_rgb = vec3<u32>(to_u8(base.r), to_u8(base.g), to_u8(base.b));
    let alpha = clamp(params.color_alpha.w, 0, 255);
    if (alpha <= 0) {
        return pack_rgb(base_rgb);
    }
    let a = u32(alpha);
    let c = vec3<u32>(
        channel(params.color_alpha.x),
        channel(params.color_alpha.y),
        channel(params.color_alpha.z),
    );
    let inverse = 255u - a;
    let out_rgb = vec3<u32>(
        (base_rgb.x * inverse + c.x * a + 127u) / 255u,
        (base_rgb.y * inverse + c.y * a + 127u) / 255u,
        (base_rgb.z * inverse + c.z * a + 127u) / 255u,
    );
    return pack_rgb(out_rgb);
}

@fragment
fn fs_picture(input: VertexOutput) -> @location(0) vec4<f32> {
    let coords = vec2<i32>(input.position.xy);
    let base = textureLoad(src_texture, coords, 0);
    let base_rgb = vec3<u32>(to_u8(base.r), to_u8(base.g), to_u8(base.b));
    let dst_x = params.dst_rect.x;
    let dst_y = params.dst_rect.y;
    let dst_w = params.dst_rect.z;
    let dst_h = params.dst_rect.w;
    let src_x = params.src_rect.x;
    let src_y = params.src_rect.y;
    let src_w = params.src_rect.z;
    let src_h = params.src_rect.w;
    let cut_x = params.content_rect.x;
    let cut_y = params.content_rect.y;
    let cut_w = params.content_rect.z;
    let cut_h = params.content_rect.w;
    let opacity_i = params.op_meta.w;
    let canvas_w = params.op_meta.y;
    let canvas_h = params.op_meta.z;
    if (opacity_i <= 0 || src_w <= 0 || src_h <= 0 || dst_w <= 0 || dst_h <= 0) {
        return pack_rgb(base_rgb);
    }
    let x = coords.x;
    let y = coords.y;
    let x0 = max(0, dst_x);
    let y0 = max(0, dst_y);
    let x1 = min(canvas_w, dst_x + dst_w);
    let y1 = min(canvas_h, dst_y + dst_h);
    if (x < x0 || x >= x1 || y < y0 || y >= y1) {
        return pack_rgb(base_rgb);
    }
    let ux = ((x - dst_x) * src_w) / dst_w;
    let uy = ((y - dst_y) * src_h) / dst_h;
    let sx_canvas = src_x + ux;
    let sy_canvas = src_y + uy;
    if (sx_canvas < cut_x || sx_canvas >= cut_x + cut_w ||
        sy_canvas < cut_y || sy_canvas >= cut_y + cut_h) {
        return pack_rgb(base_rgb);
    }
    let texel = textureLoad(
        picture_texture,
        vec2<i32>(sx_canvas - cut_x, sy_canvas - cut_y),
        0,
    );
    let tex_rgb = vec3<u32>(to_u8(texel.r), to_u8(texel.g), to_u8(texel.b));
    let tex_a = to_u8(texel.a);
    let flags = params.add_flags.w;
    let use_alpha = (flags & 1) != 0;
    let color_key = (flags & 2) != 0;
    let additive = (flags & 4) != 0;
    if (color_key) {
        let corner = textureLoad(picture_texture, vec2<i32>(0, 0), 0);
        let key = vec3<u32>(to_u8(corner.r), to_u8(corner.g), to_u8(corner.b));
        if (tex_rgb.x == key.x && tex_rgb.y == key.y && tex_rgb.z == key.z) {
            return pack_rgb(base_rgb);
        }
    }
    let add = vec3<i32>(params.add_flags.x, params.add_flags.y, params.add_flags.z);
    let tex_i = vec3<i32>(i32(tex_rgb.x), i32(tex_rgb.y), i32(tex_rgb.z));
    let values = vec3<u32>(
        channel(tex_i.x + add.x),
        channel(tex_i.y + add.y),
        channel(tex_i.z + add.z),
    );
    if (additive) {
        let op = u32(opacity_i);
        let out_add = vec3<u32>(
            min(255u, base_rgb.x + (values.x * op) / 100u),
            min(255u, base_rgb.y + (values.y * op) / 100u),
            min(255u, base_rgb.z + (values.z * op) / 100u),
        );
        return pack_rgb(out_add);
    }
    let opacity = u32(min(100, opacity_i));
    let mask = select(255u, tex_a, use_alpha);
    let a = (mask * opacity + 50u) / 100u;
    if (a == 0u) {
        return pack_rgb(base_rgb);
    }
    if (a == 255u) {
        return pack_rgb(values);
    }
    let inverse = 256u - a;
    let out_rgb = vec3<u32>(
        ((values.x * a) >> 8u) + ((base_rgb.x * inverse) >> 8u),
        ((values.y * a) >> 8u) + ((base_rgb.y * inverse) >> 8u),
        ((values.z * a) >> 8u) + ((base_rgb.z * inverse) >> 8u),
    );
    return pack_rgb(out_rgb);
}

@fragment
fn fs_blur(input: VertexOutput) -> @location(0) vec4<f32> {
    let coords = vec2<i32>(input.position.xy);
    let base = textureLoad(src_texture, coords, 0);
    let base_rgb = vec3<u32>(to_u8(base.r), to_u8(base.g), to_u8(base.b));
    let canvas_w = params.op_meta.y;
    let canvas_h = params.op_meta.z;
    let kx = params.op_meta.w;
    let ky = params.color_alpha.x;
    let dst = params.dst_rect;
    let cut = params.content_rect;
    let x = coords.x;
    let y = coords.y;
    if (kx == 1 && ky == 1) {
        // blur_screen_picture() (1,1): paint(..., use_alpha=false).
        if (dst.z <= 0 || dst.w <= 0) {
            return pack_rgb(base_rgb);
        }
        let x0 = max(0, dst.x);
        let y0 = max(0, dst.y);
        let x1 = min(canvas_w, dst.x + dst.z);
        let y1 = min(canvas_h, dst.y + dst.w);
        if (x < x0 || x >= x1 || y < y0 || y >= y1) {
            return pack_rgb(base_rgb);
        }
        let sx = x - dst.x;
        let sy = y - dst.y;
        if (sx < cut.x || sx >= cut.x + cut.z || sy < cut.y || sy >= cut.y + cut.w) {
            return pack_rgb(base_rgb);
        }
        let texel = textureLoad(picture_texture, vec2<i32>(sx - cut.x, sy - cut.y), 0);
        let tex_rgb = vec3<u32>(to_u8(texel.r), to_u8(texel.g), to_u8(texel.b));
        return pack_rgb(tex_rgb);
    }
    if (kx <= 0 || ky <= 0 || kx > canvas_w || ky > canvas_h) {
        return pack_rgb(base_rgb);
    }
    let end_x = canvas_w - (kx - 1);
    let end_y = canvas_h - (ky - 1);
    if (end_x <= 0 || end_y <= 0) {
        return pack_rgb(base_rgb);
    }
    let src_x0 = -dst.x;
    let src_y0 = -dst.y;
    let source_x = (x * end_x) / canvas_w;
    let source_y = (y * end_y) / canvas_h;
    let div = u32(min(32767, 65536 / (kx * ky)));
    var sum = vec3<u32>(0u);
    for (var j: i32 = 0; j < ky; j = j + 1) {
        let cy_canvas = src_y0 + source_y + j;
        for (var i: i32 = 0; i < kx; i = i + 1) {
            let cx_canvas = src_x0 + source_x + i;
            let lx = cx_canvas - cut.x;
            let ly = cy_canvas - cut.y;
            if (lx >= 0 && ly >= 0 && lx < cut.z && ly < cut.w) {
                let texel = textureLoad(picture_texture, vec2<i32>(lx, ly), 0);
                sum = sum + vec3<u32>(to_u8(texel.r), to_u8(texel.g), to_u8(texel.b));
            }
        }
    }
    let out_rgb = vec3<u32>(
        (((sum.x >> 1u) * div) >> 16u) << 1u,
        (((sum.y >> 1u) * div) >> 16u) << 1u,
        (((sum.z >> 1u) * div) >> 16u) << 1u,
    );
    return pack_rgb(out_rgb);
}

@fragment
fn fs_blur_mask(input: VertexOutput) -> @location(0) vec4<f32> {
    let coords = vec2<i32>(input.position.xy);
    let base = textureLoad(src_texture, coords, 0);
    let base_rgb = vec3<u32>(to_u8(base.r), to_u8(base.g), to_u8(base.b));
    let canvas_w = params.op_meta.y;
    let canvas_h = params.op_meta.z;
    let kx = params.op_meta.w;
    let ky = params.color_alpha.x;
    let flags = params.color_alpha.y;
    let background = (flags & 1) != 0;
    let repeat_bottom = (flags & 2) != 0;
    let dst = params.dst_rect;
    let cut = params.content_rect;
    let tex_size = params.tex_size;
    let has_mask = tex_size.z != 0;
    let x = coords.x;
    let y = coords.y;
    if (kx == 1 && ky == 1) {
        // normal_picture(out, t, {0,0,dst.w,dst.h}, dst, alpha=!background).
        if (background || has_mask) {
            if (dst.z <= 0 || dst.w <= 0) {
                return pack_rgb(base_rgb);
            }
            let x0 = max(0, dst.x);
            let y0 = max(0, dst.y);
            let x1 = min(canvas_w, dst.x + dst.z);
            let y1 = min(canvas_h, dst.y + dst.w);
            if (x < x0 || x >= x1 || y < y0 || y >= y1) {
                return pack_rgb(base_rgb);
            }
            let sx = x - dst.x;
            let sy = y - dst.y;
            if (sx < cut.x || sx >= cut.x + cut.z || sy < cut.y || sy >= cut.y + cut.w) {
                return pack_rgb(base_rgb);
            }
            let texel = textureLoad(picture_texture, vec2<i32>(sx - cut.x, sy - cut.y), 0);
            let tex_rgb = vec3<u32>(to_u8(texel.r), to_u8(texel.g), to_u8(texel.b));
            if (background) {
                return pack_rgb(tex_rgb);
            }
            let tex_a = to_u8(texel.a);
            if (tex_a == 0u) {
                return pack_rgb(base_rgb);
            }
            if (tex_a == 255u) {
                return pack_rgb(tex_rgb);
            }
            let inverse = 256u - tex_a;
            let out_rgb = vec3<u32>(
                (((tex_rgb.x * tex_a) >> 8u) + ((base_rgb.x * inverse) >> 8u)),
                (((tex_rgb.y * tex_a) >> 8u) + ((base_rgb.y * inverse) >> 8u)),
                (((tex_rgb.z * tex_a) >> 8u) + ((base_rgb.z * inverse) >> 8u)),
            );
            return pack_rgb(out_rgb);
        }
        // normal_picture() colour-keyed copy for unmasked textures whose crop
        // covers the whole texture canvas (content origin zero is validated).
        if (dst.x >= canvas_w || dst.y >= canvas_h) {
            return pack_rgb(base_rgb);
        }
        let key_t = textureLoad(picture_texture, vec2<i32>(0, 0), 0);
        let key_rgb = vec3<u32>(to_u8(key_t.r), to_u8(key_t.g), to_u8(key_t.b));
        let right = min(canvas_w, dst.x + dst.z);
        let bottom = min(canvas_h, dst.y + dst.w);
        let x0 = max(0, dst.x);
        let y0 = max(0, dst.y);
        if (x < x0 || x >= right || y < y0 || y >= bottom) {
            return pack_rgb(base_rgb);
        }
        let sx = x - dst.x;
        let sy = y - dst.y;
        if (sx < 0 || sy < 0 || sx >= tex_size.x || sy >= tex_size.y) {
            return pack_rgb(base_rgb);
        }
        let texel = textureLoad(picture_texture, vec2<i32>(sx, sy), 0);
        let color_rgb = vec3<u32>(to_u8(texel.r), to_u8(texel.g), to_u8(texel.b));
        if (color_rgb.x == key_rgb.x && color_rgb.y == key_rgb.y && color_rgb.z == key_rgb.z) {
            return pack_rgb(base_rgb);
        }
        return pack_rgb(color_rgb);
    }
    let clip_left = cut.x;
    let clip_top = cut.y;
    let clip_right = min(dst.z, cut.x + cut.z);
    let clip_bottom = min(dst.w, cut.y + cut.w);
    if (clip_left >= clip_right || clip_top >= clip_bottom) {
        return pack_rgb(base_rgb);
    }
    let xl = kx / 2;
    let xr = kx - xl;
    let yt = ky / 2;
    let yb = ky - yt;
    let left = clamp(dst.x + clip_left - xl, 0, canvas_w);
    let right = clamp(dst.x + clip_right + xr, 0, canvas_w);
    let top = clamp(dst.y + clip_top - yt, 0, canvas_h);
    let bottom = clamp(dst.y + clip_bottom + yb, 0, canvas_h);
    if (x < left || x >= right || y < top || y >= bottom) {
        return pack_rgb(base_rgb);
    }
    let sx = x - dst.x;
    let sy = y - dst.y;
    let h_start = max(clip_left, sx - xl);
    let h_end = min(clip_right, sx + xr);
    if (h_start >= h_end) {
        return pack_rgb(base_rgb);
    }
    let raw_start = sy - yt;
    let raw_end = sy + yb;
    let iv_start = max(raw_start, clip_top);
    let iv_end = min(raw_end, clip_bottom);
    let bottom_row = clip_bottom - 1;
    var bottom_in = 0;
    if (bottom_row >= iv_start && bottom_row < iv_end) {
        bottom_in = 1;
    }
    var bottom_weight = bottom_in;
    if (repeat_bottom) {
        var ge_bottom = 0;
        if (raw_end > max(raw_start, clip_bottom)) {
            ge_bottom = raw_end - max(raw_start, clip_bottom);
        }
        let s0 = top - dst.y;
        let init_start = s0 - yt;
        let init_end = s0 + yb;
        var extra = 0;
        if (init_end > max(init_start, clip_bottom)) {
            extra = init_end - max(init_start, clip_bottom);
        }
        bottom_weight = bottom_weight + ge_bottom - extra;
    }
    bottom_weight = max(bottom_weight, 0);
    let bw = u32(bottom_weight);
    let div_i = min(32767, 65536 / (kx * ky));
    let div = u32(div_i);
    var sum_rgb = vec3<u32>(0u);
    var sum_a = 0u;
    for (var col: i32 = h_start; col < h_end; col = col + 1) {
        let tx = col - cut.x;
        for (var row: i32 = iv_start; row < iv_end; row = row + 1) {
            if (row == bottom_row) {
                continue;
            }
            let ty = row - cut.y;
            let texel = textureLoad(picture_texture, vec2<i32>(tx, ty), 0);
            let rgb = vec3<u32>(to_u8(texel.r), to_u8(texel.g), to_u8(texel.b));
            let a = select(to_u8(texel.a), 1u, background);
            sum_rgb = sum_rgb + rgb * a;
            sum_a = sum_a + a;
        }
        if (bw > 0u) {
            let ty = bottom_row - cut.y;
            let texel = textureLoad(picture_texture, vec2<i32>(tx, ty), 0);
            let rgb = vec3<u32>(to_u8(texel.r), to_u8(texel.g), to_u8(texel.b));
            let a = select(to_u8(texel.a), 1u, background);
            sum_rgb = sum_rgb + rgb * a * bw;
            sum_a = sum_a + a * bw;
        }
    }
    if (sum_a == 0u) {
        return pack_rgb(base_rgb);
    }
    if (background) {
        let reciprocal = min(32767u, 32768u / sum_a);
        let out_rgb = vec3<u32>(
            (((sum_rgb.x >> 1u) * reciprocal) >> 14u),
            (((sum_rgb.y >> 1u) * reciprocal) >> 14u),
            (((sum_rgb.z >> 1u) * reciprocal) >> 14u),
        );
        return pack_rgb(out_rgb);
    }
    let scaled = vec3<u32>(
        (sum_rgb.x >> 16u) * div + (((((sum_rgb.x & 65535u) >> 1u) * div) >> 16u) << 1u),
        (sum_rgb.y >> 16u) * div + (((((sum_rgb.y & 65535u) >> 1u) * div) >> 16u) << 1u),
        (sum_rgb.z >> 16u) * div + (((((sum_rgb.z & 65535u) >> 1u) * div) >> 16u) << 1u),
    );
    let alpha = (((((sum_a >> 1u) * div) >> 16u) << 1u) + 1u);
    let inverse = 255u - alpha;
    let out_rgb = vec3<u32>(
        min(255u, (scaled.x + base_rgb.x * inverse) >> 8u),
        min(255u, (scaled.y + base_rgb.y * inverse) >> 8u),
        min(255u, (scaled.z + base_rgb.z * inverse) >> 8u),
    );
    return pack_rgb(out_rgb);
}

@fragment
fn fs_message(input: VertexOutput) -> @location(0) vec4<f32> {
    let pos = vec2<i32>(input.position.xy);
    let background = vec3<u32>(round(textureLoad(src_texture, pos, 0).rgb * 255.0));
    let plane = vec4<u32>(round(textureLoad(picture_texture, pos, 0) * 255.0));
    return pack_rgb(min(vec3<u32>(255u), plane.rgb + (background * (255u - plane.a) + 127u) / 255u));
}

@fragment
fn fs_backdrop(input: VertexOutput) -> @location(0) vec4<f32> {
    let pos = vec2<i32>(input.position.xy);
    var rgb = vec3<i32>(round(textureLoad(src_texture, pos, 0).rgb * 255.0));
    let r = params.dst_rect;
    if (all(pos >= r.xy) && all(pos < r.zw)) {
        switch params.add_flags.w {
            case 0: { rgb = vec3<i32>(255) - rgb; }
            case 1: { rgb = vec3<i32>((76 * rgb.x + 150 * rgb.y + 29 * rgb.z) / 256); }
            case 2: { rgb = (rgb * (clamp(params.color_alpha.rgb, vec3<i32>(0), vec3<i32>(100)) * 256 / 100)) / 256; }
            default: { rgb = clamp(rgb + clamp(params.color_alpha.rgb, vec3<i32>(-255), vec3<i32>(255)), vec3<i32>(0), vec3<i32>(255)); }
        }
    }
    return pack_rgb(vec3<u32>(rgb));
}
"#, include_str!("wipe.wgsl"), "\n", include_str!("effects.wgsl"));

fn create_layer_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("emberfall-layer-bind-group-layout"),
        entries: &[
            texture_entry(0),
            texture_entry(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            texture_entry(4),
        ],
    })
}

fn create_layer_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    shader: &wgpu::ShaderModule,
    entry_point: &'static str,
    label: &'static str,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("emberfall-layer-pipeline-layout"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry_point),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: wgpu::TextureFormat::Rgba8Unorm,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

const MAX_CACHED_TEXTURES: usize = 64;
const MAX_CACHE_BYTES: u64 = 64 * 1024 * 1024;

struct CachedTexture {
    token: u64,
    width: u32,
    height: u32,
    bytes: u64,
    last_used: u64,
    #[allow(dead_code)]
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

struct SceneTargets {
    width: u32,
    height: u32,
    textures: [wgpu::Texture; 2],
    views: [wgpu::TextureView; 2],
}

/// Outcome of one `render_ops` call (target index 0 or 1 holds the result).
#[derive(Clone, Copy, Default)]
pub struct RenderOutcome {
    pub target_index: usize,
    pub texture_uploads: u32,
    pub texture_reused: u32,
}

/// Per-window GPU state for the Phase 4 layer op pass chain.
pub struct LayerComposeState {
    layout: wgpu::BindGroupLayout,
    tint_pipeline: wgpu::RenderPipeline,
    picture_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    blur_mask_pipeline: wgpu::RenderPipeline,
    wipe_pipeline: wgpu::RenderPipeline,
    effect_pipeline: wgpu::RenderPipeline,
    message_pipeline: wgpu::RenderPipeline,
    backdrop_pipeline: wgpu::RenderPipeline,
    empty_table: wgpu::Buffer,
    #[allow(dead_code)]
    dummy_texture: wgpu::Texture,
    dummy_view: wgpu::TextureView,
    cache: Vec<CachedTexture>,
    cache_bytes: u64,
    frame_counter: u64,
    scene: Option<SceneTargets>,
}

impl LayerComposeState {
    pub fn new(device: &wgpu::Device) -> Self {
        let layout = create_layer_bind_group_layout(device);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("emberfall-layer-shader"),
            source: wgpu::ShaderSource::Wgsl(LAYER_SHADER.into()),
        });
        let tint_pipeline = create_layer_pipeline(
            device,
            &layout,
            &shader,
            "fs_tint",
            "emberfall-layer-tint-pipeline",
        );
        let picture_pipeline = create_layer_pipeline(
            device,
            &layout,
            &shader,
            "fs_picture",
            "emberfall-layer-picture-pipeline",
        );
        let blur_pipeline = create_layer_pipeline(
            device,
            &layout,
            &shader,
            "fs_blur",
            "emberfall-layer-blur-pipeline",
        );
        let blur_mask_pipeline = create_layer_pipeline(
            device,
            &layout,
            &shader,
            "fs_blur_mask",
            "emberfall-layer-blur-mask-pipeline",
        );
        let build = |entry| create_layer_pipeline(device, &layout, &shader, entry, entry);
        let wipe_pipeline = build("fs_wipe");
        let effect_pipeline = build("fs_effect");
        let message_pipeline = build("fs_message");
        let backdrop_pipeline = build("fs_backdrop");
        let empty_table = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("emberfall-empty-table"), size: 4,
            usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false,
        });
        let dummy_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("emberfall-layer-dummy-texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let dummy_view = dummy_texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            layout,
            tint_pipeline,
            picture_pipeline,
            blur_pipeline,
            blur_mask_pipeline,
            wipe_pipeline,
            effect_pipeline,
            message_pipeline,
            backdrop_pipeline,
            empty_table,
            dummy_texture,
            dummy_view,
            cache: Vec::new(),
            cache_bytes: 0,
            frame_counter: 0,
            scene: None,
        }
    }

    /// Drops cached picture textures (e.g. on window/surface teardown).
    pub fn clear_caches(&mut self) {
        self.cache.clear();
        self.cache_bytes = 0;
    }

    fn ensure_scene(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let needs_rebuild = match self.scene.as_ref() {
            Some(scene) => scene.width != width || scene.height != height,
            None => true,
        };
        if !needs_rebuild {
            return;
        }
        if self.scene.is_some() {
            // Canvas size changed: cached picture textures are dropped.
            self.clear_caches();
        }
        let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC;
        let create = |label: &str| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
        };
        let texture_a = create("emberfall-layer-scene-a");
        let texture_b = create("emberfall-layer-scene-b");
        let view_a = texture_a.create_view(&wgpu::TextureViewDescriptor::default());
        let view_b = texture_b.create_view(&wgpu::TextureViewDescriptor::default());
        self.scene = Some(SceneTargets {
            width,
            height,
            textures: [texture_a, texture_b],
            views: [view_a, view_b],
        });
    }

    fn ensure_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        token: u64,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> (usize, bool) {
        let frame = self.frame_counter;
        if let Some(index) = self
            .cache
            .iter()
            .position(|entry| entry.token == token && entry.width == width && entry.height == height)
        {
            self.cache[index].last_used = frame;
            return (index, false);
        }
        let bytes = u64::from(width) * u64::from(height) * 4;
        while !self.cache.is_empty()
            && (self.cache.len() >= MAX_CACHED_TEXTURES
                || self.cache_bytes.saturating_add(bytes) > MAX_CACHE_BYTES)
        {
            let Some((oldest, _)) = self
                .cache
                .iter()
                .enumerate()
                .min_by_key(|(_, entry)| entry.last_used)
            else {
                break;
            };
            let removed = self.cache.remove(oldest);
            self.cache_bytes = self.cache_bytes.saturating_sub(removed.bytes);
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("emberfall-layer-picture-texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let index = self.cache.len();
        self.cache.push(CachedTexture {
            token,
            width,
            height,
            bytes,
            last_used: frame,
            texture,
            view,
        });
        self.cache_bytes = self.cache_bytes.saturating_add(bytes);
        (index, true)
    }

    pub fn scene_texture(&self, index: usize) -> &wgpu::Texture {
        &self.scene.as_ref().expect("scene targets exist").textures[index]
    }

    pub fn scene_view(&self, index: usize) -> &wgpu::TextureView {
        &self.scene.as_ref().expect("scene targets exist").views[index]
    }

    /// Encodes the op chain into `encoder`. The result lives in
    /// `scene_texture(outcome.target_index)` after the encoder is submitted.
    ///
    /// # Safety
    /// The caller owns every referenced texture, detail texture and lookup
    /// table. Their aligned, immutable buffers must span the advertised pixel
    /// or element counts and stay readable until this call returns.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn render_ops(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        width: u32,
        height: u32,
        ops: &[EfRenderLayerOp],
    ) -> Result<RenderOutcome, String> {
        if width == 0 || height == 0 || width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION {
            return Err(format!("invalid canvas size {width}x{height}"));
        }
        let validated = validate_ops(ops, width, height)?;
        self.frame_counter = self.frame_counter.wrapping_add(1);
        self.ensure_scene(device, width, height);

        // Hold the views themselves. Uploading a later op can evict an earlier
        // cache entry and shift every index, especially with two wipe endpoints.
        let mut texture_uploads = 0u32;
        let mut texture_reused = 0u32;
        let mut views = Vec::with_capacity(validated.len());
        for op in &validated {
            let detail = match op {
                ValidatedOp::Extended { detail, .. } => *detail,
                _ => None,
            };
            let mut pair = [None, None];
            for (dst, upload) in pair.iter_mut().zip([op_texture_upload(op), detail]) {
                let Some((token, w, h, ptr)) = upload else { continue };
                // SAFETY: bounded RGBA extents were validated above. The renderer
                // borrows both immutable buffers for this synchronous submission.
                let data = unsafe { std::slice::from_raw_parts(ptr, w as usize * h as usize * 4) };
                let (slot, uploaded) = self.ensure_texture(device, queue, token, w, h, data);
                if uploaded { texture_uploads += 1; } else { texture_reused += 1; }
                *dst = Some(self.cache[slot].view.clone());
            }
            views.push(pair);
        }

        let scene = self.scene.as_ref().expect("scene targets exist");
        // Clear the starting scene texture to opaque black.
        {
            let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("emberfall-layer-clear-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &scene.views[0],
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        let mut current = 0usize;
        for (index, op) in validated.iter().enumerate() {
            let mut params = LayerParams::default();
            let mut table = None;
            let pipeline = match op {
                ValidatedOp::Extended { index: raw_index, .. } => {
                    let raw = &ops[*raw_index];
                    params.op_meta = [raw.kind, width as i32, height as i32, raw.opacity];
                    params.dst_rect = rect_values(raw.destination);
                    params.src_rect = rect_values(raw.source);
                    params.content_rect = rect_values(raw.content);
                    params.color_alpha = [raw.color[0], raw.color[1], raw.color[2], raw.alpha];
                    params.add_flags = [raw.add[0], raw.add[1], raw.add[2], raw.additive];
                    params.tex_size = [raw.texture_width as i32, raw.texture_height as i32, raw.has_mask, 0];
                    params.reserved = rect_values(raw.detail_content);
                    let data = if raw.wipe_len == 0 {
                        &[][..]
                    } else {
                        // SAFETY: extended_op verified alignment and bounded
                        // length. The caller owns this table for this submission.
                        unsafe { std::slice::from_raw_parts(raw.wipe_data, raw.wipe_len as usize) }
                    };
                    if raw.kind == EF_RENDER_OP_WIPE {
                        let [kind, frame, total] = raw.color;
                        let valid = if frame == 0 || frame == total {
                            data.is_empty()
                        } else {
                            valid_wipe(kind, width, height, data)
                        };
                        if !valid { return Err(format!("invalid wipe table for type {kind}")); }
                    }
                    if !data.is_empty() {
                        use wgpu::util::DeviceExt;
                        table = Some(device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("emberfall-sampling-table"),
                            // SAFETY: i32 is plain data with no padding.
                            contents: unsafe { std::slice::from_raw_parts(data.as_ptr().cast(), std::mem::size_of_val(data)) },
                            usage: wgpu::BufferUsages::STORAGE,
                        }));
                    }
                    match raw.kind {
                        EF_RENDER_OP_WIPE => &self.wipe_pipeline,
                        EF_RENDER_OP_MESSAGE => &self.message_pipeline,
                        EF_RENDER_OP_BACKDROP => &self.backdrop_pipeline,
                        _ => &self.effect_pipeline,
                    }
                }
                ValidatedOp::Tint { color, alpha } => {
                    params.op_meta = [EF_RENDER_OP_TINT, width as i32, height as i32, 0];
                    params.color_alpha = [color[0], color[1], color[2], *alpha];
                    &self.tint_pipeline
                }
                ValidatedOp::Picture(spec, _) => {
                    let flags = i32::from(spec.use_alpha)
                        | (i32::from(spec.color_key) << 1)
                        | (i32::from(spec.additive) << 2);
                    params.op_meta = [EF_RENDER_OP_PICTURE, width as i32, height as i32, spec.opacity];
                    params.dst_rect = spec.destination;
                    params.src_rect = spec.source;
                    params.content_rect = spec.content;
                    params.add_flags = [spec.add[0], spec.add[1], spec.add[2], flags];
                    params.tex_size = [spec.tex_w as i32, spec.tex_h as i32, 0, 0];
                    &self.picture_pipeline
                }
                ValidatedOp::Blur(spec, _) => {
                    params.op_meta = [EF_RENDER_OP_BLUR, width as i32, height as i32, spec.kx];
                    params.dst_rect = spec.destination;
                    params.content_rect = spec.content;
                    params.color_alpha = [spec.ky, 0, 0, 0];
                    params.tex_size = [spec.tex_w as i32, spec.tex_h as i32, 0, 0];
                    &self.blur_pipeline
                }
                ValidatedOp::BlurMask(spec, _) => {
                    let flags = i32::from(spec.background)
                        | (i32::from(spec.repeat_bottom) << 1);
                    params.op_meta =
                        [EF_RENDER_OP_BLUR_MASK, width as i32, height as i32, spec.kx];
                    params.dst_rect = spec.destination;
                    params.content_rect = spec.content;
                    params.color_alpha = [spec.ky, flags, 0, 0];
                    params.tex_size = [
                        spec.tex_w as i32,
                        spec.tex_h as i32,
                        i32::from(spec.has_mask),
                        0,
                    ];
                    &self.blur_mask_pipeline
                }
            };
            let params_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("emberfall-layer-params"),
                size: std::mem::size_of::<LayerParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            queue.write_buffer(&params_buffer, 0, params.as_bytes());
            let picture_view = views[index][0].as_ref().unwrap_or(&self.dummy_view);
            let detail_view = views[index][1].as_ref().unwrap_or(&self.dummy_view);
            let src_view = &scene.views[current];
            let dst_view = &scene.views[1 - current];
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("emberfall-layer-bind-group"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(src_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(picture_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &params_buffer,
                            offset: 0,
                            size: None,
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: table.as_ref().unwrap_or(&self.empty_table).as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(detail_view),
                    },
                ],
            });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("emberfall-layer-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: dst_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            current = 1 - current;
        }
        Ok(RenderOutcome {
            target_index: current,
            texture_uploads,
            texture_reused,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    include!("wipe_tests.rs");
    include!("effects_tests.rs");

    #[test]
    fn gpu_last_slot_sees_complete_dialogue_and_clipped_backdrop() {
        let Some(mut gpu) = test_gpu() else { return };
        let plane = [0u8, 0, 0, 0, 18, 20, 38, 91, 255, 1, 2, 255];
        let mut ops = vec![tint_op([80, 61, 142], 255)];
        for (mode, color) in [(0, [0; 3]), (1, [0; 3]), (2, [50, 73, 101]), (3, [-40, 7, 21])] {
            ops.push(EfRenderLayerOp {
                kind: EF_RENDER_OP_BACKDROP,
                destination: EfRenderRect { x: 1, y: 0, width: 3, height: 1 },
                additive: mode, color, ..Default::default()
            });
        }
        ops.push(EfRenderLayerOp {
            kind: EF_RENDER_OP_MESSAGE,
            texture_width: 3, texture_height: 1,
            texture_rgba: plane.as_ptr(), texture_token: 230,
            ..Default::default()
        });
        ops.push(tint_op([0, 0, 0], 77));
        let grey = (76 * 175 + 150 * 194 + 29 * 113) / 256;
        let filtered = [grey / 2 - 40, (grey * 186) / 256 + 7, grey + 21];
        let mut rgb = vec![80, 61, 142];
        for (value, p) in filtered.iter().zip(&plane[4..7]) {
            rgb.push((i32::from(*p) + (value * 164 + 127) / 255) as u8);
        }
        rgb.extend_from_slice(&plane[8..11]);
        cpu_apply_tint(&mut rgb, 3, 1, [0; 3], 77);
        assert_eq!(gpu_render(&mut gpu, 3, 1, &ops), rgb);
    }

    #[test]
    fn gpu_eviction_does_not_change_an_earlier_op_in_the_same_frame() {
        let Some(mut gpu) = test_gpu() else { return };
        let count = MAX_CACHED_TEXTURES + 3;
        let pixels: Vec<_> = (0..count).map(|i| [i as u8, (200-i) as u8, 67, 255]).collect();
        let rect = EfRenderRect { x: 0, y: 0, width: 1, height: 1 };
        let ops: Vec<_> = pixels.iter().enumerate().map(|(i, p)| EfRenderLayerOp {
            kind: EF_RENDER_OP_PICTURE,
            texture_rgba: p.as_ptr(), texture_token: (i+1) as u64,
            texture_width: 1, texture_height: 1, content: rect, source: rect,
            destination: EfRenderRect { x: i as i32, ..rect },
            opacity: 100, ..Default::default()
        }).collect();
        let expected: Vec<_> = pixels.iter().flat_map(|p| p[..3].iter().copied()).collect();
        assert_eq!(gpu_render(&mut gpu, count as u32, 1, &ops), expected);
        assert!(gpu.state.cache.len() <= MAX_CACHED_TEXTURES);
    }

    #[test]
    fn abi_layout_matches_c_header() {
        assert_eq!(EF_RENDER_BACKEND_ABI, 2);
        assert_eq!(std::mem::size_of::<EfRenderRect>(), 16);
        assert_eq!(std::mem::align_of::<EfRenderRect>(), 4);
        assert_eq!(std::mem::offset_of!(EfRenderRect, x), 0);
        assert_eq!(std::mem::offset_of!(EfRenderRect, y), 4);
        assert_eq!(std::mem::offset_of!(EfRenderRect, width), 8);
        assert_eq!(std::mem::offset_of!(EfRenderRect, height), 12);

        assert_eq!(std::mem::size_of::<EfRenderLayerOp>(), 176);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, wipe_data), 128);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, wipe_len), 136);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, detail_rgba), 144);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, detail_token), 152);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, detail_content), 160);
        assert_eq!(std::mem::align_of::<EfRenderLayerOp>(), 8);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, kind), 0);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, texture_rgba), 8);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, texture_token), 16);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, texture_width), 24);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, texture_height), 28);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, has_mask), 32);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, content), 36);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, source), 52);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, destination), 68);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, opacity), 84);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, add), 88);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, use_alpha), 100);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, color_key), 104);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, additive), 108);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, color), 112);
        assert_eq!(std::mem::offset_of!(EfRenderLayerOp, alpha), 124);

        assert_eq!(std::mem::size_of::<LayerParams>(), 128);
        assert_eq!(std::mem::align_of::<LayerParams>(), 4);
    }

    #[test]
    fn cpu_tint_matches_integer_formula() {
        // 2 pixels of (10, 200, 255) and (3, 4, 5).
        let mut rgb = vec![10, 200, 255, 3, 4, 5];
        cpu_apply_tint(&mut rgb, 2, 1, [100, 50, 250], 127);
        let expected = |v: u32, c: u32| ((v * (255 - 127) + c * 127 + 127) / 255) as u8;
        assert_eq!(rgb[0], expected(10, 100));
        assert_eq!(rgb[1], expected(200, 50));
        assert_eq!(rgb[2], expected(255, 250));
        assert_eq!(rgb[3], expected(3, 100));
        // alpha 0 leaves pixels untouched.
        let mut rgb = vec![1, 2, 3];
        cpu_apply_tint(&mut rgb, 1, 1, [255, 255, 255], 0);
        assert_eq!(rgb, vec![1, 2, 3]);
        // alpha 255 replaces every channel even for a uniform colour.
        let mut rgb = vec![1, 2, 3, 200, 100, 50];
        cpu_apply_tint(&mut rgb, 2, 1, [9, 8, 7], 255);
        assert_eq!(rgb, vec![9, 8, 7, 9, 8, 7]);
        // negative colour is clamped to 0, alpha > 255 clamps to 255.
        let mut rgb = vec![10, 20, 30];
        cpu_apply_tint(&mut rgb, 1, 1, [-40, 300, 10], 999);
        assert_eq!(rgb, vec![0, 255, 10]);
    }

    fn pattern_texture(width: u32, height: u32, seed: u64) -> Vec<u8> {
        let mut state = seed;
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for index in 0..(width * height) as usize {
            for c in 0..4 {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let value = (state >> 33) as u8;
                let channel = if c == 3 {
                    [0u8, 1, 127, 128, 254, 255][(index + seed as usize) % 6]
                } else {
                    value
                };
                out.push(channel);
            }
        }
        out
    }

    fn solid_texture(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
        rgba.iter()
            .copied()
            .cycle()
            .take((width * height * 4) as usize)
            .collect()
    }

    fn tint_op(color: [i32; 3], alpha: i32) -> EfRenderLayerOp {
        let mut op = EfRenderLayerOp::default();
        op.kind = EF_RENDER_OP_TINT;
        op.color = color;
        op.alpha = alpha;
        op
    }

    struct TestGpu {
        device: wgpu::Device,
        queue: wgpu::Queue,
        state: LayerComposeState,
    }

    fn test_gpu() -> Option<TestGpu> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            #[cfg(target_os = "macos")]
            backends: wgpu::Backends::METAL,
            #[cfg(not(target_os = "macos"))]
            backends: wgpu::Backends::all(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("emberfall-layer-test"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .ok()?;
        let state = LayerComposeState::new(&device);
        Some(TestGpu {
            device,
            queue,
            state,
        })
    }

    fn read_rgba(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture, width: u32, height: u32) -> Vec<u8> {
        let bytes_per_row = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = bytes_per_row.div_ceil(align) * align;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("emberfall-layer-test-readback"),
            size: u64::from(padded) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("emberfall-layer-test-readback-encoder"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let slice = buffer.slice(..);
        let (sender, receiver) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("device poll");
        receiver
            .recv()
            .expect("map callback")
            .expect("buffer mapped");
        let view = slice.get_mapped_range().expect("mapped range");
        let mut out = vec![0u8; (width * height * 4) as usize];
        for y in 0..height as usize {
            let src = &view[y * padded as usize..y * padded as usize + bytes_per_row as usize];
            out[y * bytes_per_row as usize..(y + 1) * bytes_per_row as usize].copy_from_slice(src);
        }
        drop(view);
        buffer.unmap();
        out
    }

    /// Renders `ops` on the GPU and returns tightly packed RGB8. Asserts every
    /// output texel is opaque (alpha 255).
    fn gpu_render(gpu: &mut TestGpu, width: u32, height: u32, ops: &[EfRenderLayerOp]) -> Vec<u8> {
        gpu_render_with_stats(gpu, width, height, ops).0
    }

    fn gpu_render_with_stats(
        gpu: &mut TestGpu,
        width: u32,
        height: u32,
        ops: &[EfRenderLayerOp],
    ) -> (Vec<u8>, RenderOutcome) {
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("emberfall-layer-test-encoder"),
            });
        // SAFETY: the fixtures own the textures and tables for the entire call.
        let outcome = unsafe {
            gpu.state.render_ops(&gpu.device, &gpu.queue, &mut encoder, width, height, ops)
        }.expect("render ops");
        gpu.queue.submit(Some(encoder.finish()));
        let rgba = read_rgba(
            &gpu.device,
            &gpu.queue,
            gpu.state.scene_texture(outcome.target_index),
            width,
            height,
        );
        let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
        for pixel in rgba.chunks_exact(4) {
            assert_eq!(pixel[3], 255, "layer output texel must stay opaque");
            rgb.extend_from_slice(&pixel[..3]);
        }
        (rgb, outcome)
    }

    fn check(gpu: &mut TestGpu, width: u32, height: u32, specs: &[OpSpec], label: &str) {
        let mut cpu = vec![0u8; (width * height * 3) as usize];
        let mut ops = Vec::new();
        let mut textures: Vec<Rc<Vec<u8>>> = Vec::new();
        for spec in specs {
            match spec {
                OpSpec::Tint { color, alpha } => {
                    cpu_apply_tint(&mut cpu, width, height, *color, *alpha);
                    ops.push(tint_op(*color, *alpha));
                }
                OpSpec::Picture {
                    texture,
                    texture_width,
                    texture_height,
                    has_mask,
                    content,
                    source,
                    destination,
                    opacity,
                    add,
                    use_alpha,
                    color_key,
                    additive,
                    token,
                } => {
                    let pic = PictureRef {
                        texture_rgba: texture,
                        texture_width: *texture_width,
                        texture_height: *texture_height,
                        has_mask: *has_mask,
                        content: *content,
                        source: *source,
                        destination: *destination,
                        opacity: *opacity,
                        add: *add,
                        use_alpha: *use_alpha,
                        color_key: *color_key,
                        additive: *additive,
                    };
                    cpu_apply_picture(&mut cpu, width, height, &pic);
                    let mut op = EfRenderLayerOp::default();
                    op.kind = EF_RENDER_OP_PICTURE;
                    // Keep the texture alive until after the GPU call below.
                    textures.push(Rc::clone(texture));
                    op.texture_rgba = texture.as_ptr();
                    op.texture_token = *token;
                    op.texture_width = *texture_width;
                    op.texture_height = *texture_height;
                    op.has_mask = i32::from(*has_mask);
                    op.content = EfRenderRect {
                        x: content[0],
                        y: content[1],
                        width: content[2],
                        height: content[3],
                    };
                    op.source = EfRenderRect {
                        x: source[0],
                        y: source[1],
                        width: source[2],
                        height: source[3],
                    };
                    op.destination = EfRenderRect {
                        x: destination[0],
                        y: destination[1],
                        width: destination[2],
                        height: destination[3],
                    };
                    op.opacity = *opacity;
                    op.add = *add;
                    op.use_alpha = i32::from(*use_alpha);
                    op.color_key = i32::from(*color_key);
                    op.additive = i32::from(*additive);
                    ops.push(op);
                }
                OpSpec::Blur {
                    texture,
                    texture_width,
                    texture_height,
                    content,
                    destination,
                    kernel_x,
                    kernel_y,
                    token,
                } => {
                    let blur = BlurRef {
                        texture_rgba: texture,
                        texture_width: *texture_width,
                        texture_height: *texture_height,
                        content: *content,
                        destination: *destination,
                        kernel_x: *kernel_x,
                        kernel_y: *kernel_y,
                    };
                    cpu_apply_blur(&mut cpu, width, height, &blur);
                    let mut op = EfRenderLayerOp::default();
                    op.kind = EF_RENDER_OP_BLUR;
                    textures.push(Rc::clone(texture));
                    op.texture_rgba = texture.as_ptr();
                    op.texture_token = *token;
                    op.texture_width = *texture_width;
                    op.texture_height = *texture_height;
                    op.has_mask = 0;
                    op.content = EfRenderRect {
                        x: content[0],
                        y: content[1],
                        width: content[2],
                        height: content[3],
                    };
                    op.destination = EfRenderRect {
                        x: destination[0],
                        y: destination[1],
                        width: destination[2],
                        height: destination[3],
                    };
                    op.opacity = *kernel_x;
                    op.color[0] = *kernel_y;
                    op.alpha = 0;
                    ops.push(op);
                }
                OpSpec::BlurMask {
                    texture,
                    texture_width,
                    texture_height,
                    has_mask,
                    content,
                    destination,
                    kernel_x,
                    kernel_y,
                    background,
                    repeat_bottom,
                    token,
                } => {
                    let blur = BlurMaskRef {
                        texture_rgba: texture,
                        texture_width: *texture_width,
                        texture_height: *texture_height,
                        has_mask: *has_mask,
                        content: *content,
                        destination: *destination,
                        kernel_x: *kernel_x,
                        kernel_y: *kernel_y,
                        background: *background,
                        repeat_bottom: *repeat_bottom,
                    };
                    cpu_apply_blur_mask(&mut cpu, width, height, &blur);
                    let mut op = EfRenderLayerOp::default();
                    op.kind = EF_RENDER_OP_BLUR_MASK;
                    textures.push(Rc::clone(texture));
                    op.texture_rgba = texture.as_ptr();
                    op.texture_token = *token;
                    op.texture_width = *texture_width;
                    op.texture_height = *texture_height;
                    op.has_mask = i32::from(*has_mask);
                    op.content = EfRenderRect {
                        x: content[0],
                        y: content[1],
                        width: content[2],
                        height: content[3],
                    };
                    op.destination = EfRenderRect {
                        x: destination[0],
                        y: destination[1],
                        width: destination[2],
                        height: destination[3],
                    };
                    op.opacity = *kernel_x;
                    op.color[0] = *kernel_y;
                    op.alpha = i32::from(*background) | (i32::from(*repeat_bottom) << 1);
                    ops.push(op);
                }
            }
        }
        let gpu_rgb = gpu_render(gpu, width, height, &ops);
        assert_eq!(cpu.len(), gpu_rgb.len());
        if cpu != gpu_rgb {
            let mismatch = cpu
                .iter()
                .zip(gpu_rgb.iter())
                .position(|(a, b)| a != b)
                .unwrap_or(0);
            panic!(
                "{label}: GPU/CPU mismatch at byte {mismatch} (pixel {}, channel {}): cpu={} gpu={}",
                mismatch / 3,
                mismatch % 3,
                cpu[mismatch],
                gpu_rgb[mismatch]
            );
        }
    }

    #[derive(Clone)]
    enum OpSpec {
        Tint {
            color: [i32; 3],
            alpha: i32,
        },
        Picture {
            texture: Rc<Vec<u8>>,
            texture_width: u32,
            texture_height: u32,
            has_mask: bool,
            content: [i32; 4],
            source: [i32; 4],
            destination: [i32; 4],
            opacity: i32,
            add: [i32; 3],
            use_alpha: bool,
            color_key: bool,
            additive: bool,
            token: u64,
        },
        Blur {
            texture: Rc<Vec<u8>>,
            texture_width: u32,
            texture_height: u32,
            content: [i32; 4],
            destination: [i32; 4],
            kernel_x: i32,
            kernel_y: i32,
            token: u64,
        },
        BlurMask {
            texture: Rc<Vec<u8>>,
            texture_width: u32,
            texture_height: u32,
            has_mask: bool,
            content: [i32; 4],
            destination: [i32; 4],
            kernel_x: i32,
            kernel_y: i32,
            background: bool,
            repeat_bottom: bool,
            token: u64,
        },
    }

    #[allow(clippy::too_many_arguments)]
    fn blur_spec(
        token: u64,
        texture: Vec<u8>,
        tex_w: u32,
        tex_h: u32,
        content: [i32; 4],
        destination: [i32; 4],
        kernel_x: i32,
        kernel_y: i32,
    ) -> OpSpec {
        OpSpec::Blur {
            texture: Rc::new(texture),
            texture_width: tex_w,
            texture_height: tex_h,
            content,
            destination,
            kernel_x,
            kernel_y,
            token,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn blur_mask_spec(
        token: u64,
        texture: Vec<u8>,
        tex_w: u32,
        tex_h: u32,
        has_mask: bool,
        content: [i32; 4],
        destination: [i32; 4],
        kernel_x: i32,
        kernel_y: i32,
        background: bool,
        repeat_bottom: bool,
    ) -> OpSpec {
        OpSpec::BlurMask {
            texture: Rc::new(texture),
            texture_width: tex_w,
            texture_height: tex_h,
            has_mask,
            content,
            destination,
            kernel_x,
            kernel_y,
            background,
            repeat_bottom,
            token,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn picture_spec(
        token: u64,
        texture: Vec<u8>,
        tex_w: u32,
        tex_h: u32,
        content: [i32; 4],
        source: [i32; 4],
        destination: [i32; 4],
        opacity: i32,
        add: [i32; 3],
        use_alpha: bool,
        color_key: bool,
        additive: bool,
        has_mask: bool,
    ) -> OpSpec {
        OpSpec::Picture {
            texture: Rc::new(texture),
            texture_width: tex_w,
            texture_height: tex_h,
            has_mask,
            content,
            source,
            destination,
            opacity,
            add,
            use_alpha,
            color_key,
            additive,
            token,
        }
    }

    fn seed_picture(token: u64, width: u32, height: u32, seed: u64) -> OpSpec {
        picture_spec(
            token,
            pattern_texture(width, height, seed),
            width,
            height,
            [0, 0, width as i32, height as i32],
            [0, 0, width as i32, height as i32],
            [0, 0, width as i32, height as i32],
            100,
            [0, 0, 0],
            true,
            false,
            false,
            true,
        )
    }

    #[test]
    fn gpu_tint_matches_cpu_for_boundary_colors_and_alphas() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let sizes = [(11u32, 7u32), (16, 9), (1, 1)];
        let colors = [
            [0, 0, 0],
            [255, 255, 255],
            [200, 40, 10],
            [127, 128, 129],
            [-5, 300, 77],
            [64, 64, 64],
        ];
        let alphas = [0, 1, 2, 63, 127, 128, 254, 255, 300, -3];
        for &(width, height) in &sizes {
            for (ci, color) in colors.iter().enumerate() {
                for (ai, alpha) in alphas.iter().enumerate() {
                    // Start from a non-trivial scene so the blend matters.
                    let seed = seed_picture(10_000 + ci as u64 * 100 + ai as u64, width, height, (ci * 31 + ai) as u64 + 7);
                    check(
                        &mut gpu,
                        width,
                        height,
                        &[seed, OpSpec::Tint { color: *color, alpha: *alpha }],
                        &format!("tint {width}x{height} color#{ci} alpha={alpha}"),
                    );
                }
            }
        }
    }

    #[test]
    fn gpu_tint_covers_all_channel_values() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        // 16x16 = 256 pixels: every 8-bit channel value appears once per channel.
        let mut texture = Vec::with_capacity(256 * 4);
        for value in 0..=255u8 {
            texture.extend_from_slice(&[value, 255 - value, value, 255]);
        }
        let base = picture_spec(
            20_001,
            texture,
            16,
            16,
            [0, 0, 16, 16],
            [0, 0, 16, 16],
            [0, 0, 16, 16],
            100,
            [0, 0, 0],
            true,
            false,
            false,
            true,
        );
        for alpha in [1, 63, 127, 128, 200, 254, 255] {
            check(
                &mut gpu,
                16,
                16,
                &[base.clone(), OpSpec::Tint { color: [173, 91, 17], alpha }],
                &format!("tint all channels alpha={alpha}"),
            );
        }
        check(
            &mut gpu,
            16,
            16,
            &[base, OpSpec::Tint { color: [90, 210, 3], alpha: 255 }],
            "tint opaque overwrite all channels",
        );
    }

    #[test]
    fn gpu_opaque_picture_and_clipping_match_cpu() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let (w, h) = (11u32, 7u32);
        // Full opaque copy without alpha blending.
        let full = picture_spec(
            30_001,
            pattern_texture(w, h, 99),
            w,
            h,
            [0, 0, w as i32, h as i32],
            [0, 0, w as i32, h as i32],
            [0, 0, w as i32, h as i32],
            100,
            [0, 0, 0],
            false,
            false,
            false,
            true,
        );
        check(&mut gpu, w, h, &[full], "opaque full-canvas picture");
        // Content crop offset + source offset + negative destination clip.
        let tex = pattern_texture(5, 4, 123);
        let base = seed_picture(30_002, w, h, 5);
        let cases = [
            // (content, source, destination)
            ([2, 1, 5, 4], [2, 1, 5, 4], [-2, 1, 5, 4]),
            ([2, 1, 5, 4], [2, 1, 5, 4], [8, 5, 5, 4]),
            ([2, 1, 5, 4], [3, 2, 3, 3], [-4, -3, 5, 4]),
            ([2, 1, 5, 4], [0, 0, 5, 4], [5, 2, 5, 4]),
            ([2, 1, 5, 4], [2, 1, 5, 4], [-100, -100, 5, 4]),
            ([2, 1, 5, 4], [2, 1, 5, 4], [100, 100, 5, 4]),
        ];
        for (index, (content, source, destination)) in cases.iter().enumerate() {
            let pic = picture_spec(
                31_000 + index as u64,
                tex.clone(),
                5,
                4,
                *content,
                *source,
                *destination,
                100,
                [0, 0, 0],
                true,
                false,
                false,
                true,
            );
            check(
                &mut gpu,
                w,
                h,
                &[base.clone(), pic],
                &format!("picture clip case {index}"),
            );
        }
    }

    #[test]
    fn gpu_scaled_nearest_sampling_matches_cpu() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let (w, h) = (16u32, 9u32);
        let base = seed_picture(40_000, w, h, 11);
        // Destination larger than source (upscale).
        for (index, (content, source, destination)) in [
            ([0, 0, 5, 3], [0, 0, 5, 3], [0, 0, 16, 9]),
            ([0, 0, 3, 2], [0, 0, 3, 2], [-1, 2, 16, 9]),
            ([2, 1, 5, 4], [2, 1, 5, 4], [1, 1, 13, 7]),
            ([1, 1, 4, 3], [2, 2, 4, 3], [3, 0, 13, 9]),
        ]
        .iter()
        .enumerate()
        {
            let (cw, ch) = (content[2] as u32, content[3] as u32);
            let pic = picture_spec(
                41_000 + index as u64,
                pattern_texture(cw, ch, index as u64 + 21),
                cw,
                ch,
                *content,
                *source,
                *destination,
                100,
                [0, 0, 0],
                true,
                false,
                false,
                true,
            );
            check(
                &mut gpu,
                w,
                h,
                &[base.clone(), pic],
                &format!("scaled up case {index}"),
            );
        }
        // Destination smaller than source (downscale) and fractional ratios.
        for (index, (content, source, destination, opacity)) in [
            ([0, 0, 9, 6], [0, 0, 9, 6], [1, 2, 4, 3], 100),
            ([0, 0, 9, 6], [0, 0, 9, 6], [0, 0, 11, 7], 77),
            ([1, 0, 8, 6], [1, 0, 8, 6], [-2, -1, 9, 5], 50),
            ([0, 1, 7, 5], [0, 1, 7, 5], [2, 1, 13, 7], 33),
        ]
        .iter()
        .enumerate()
        {
            let (cw, ch) = (content[2] as u32, content[3] as u32);
            let pic = picture_spec(
                42_000 + index as u64,
                pattern_texture(cw, ch, index as u64 + 51),
                cw,
                ch,
                *content,
                *source,
                *destination,
                *opacity,
                [0, 0, 0],
                true,
                false,
                false,
                true,
            );
            check(
                &mut gpu,
                w,
                h,
                &[base.clone(), pic],
                &format!("scaled down case {index}"),
            );
        }
    }

    #[test]
    fn gpu_picture_alpha_opacity_add_color_key_and_additive_match_cpu() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let (w, h) = (11u32, 7u32);
        let base = seed_picture(50_000, w, h, 33);
        let tex = pattern_texture(6, 4, 77);
        for &opacity in &[1i32, 33, 50, 99, 100, 150, 0, -5] {
            for &use_alpha in &[true, false] {
                let pic = picture_spec(
                    51_000 + opacity.unsigned_abs() as u64 * 2 + u64::from(use_alpha),
                    tex.clone(),
                    6,
                    4,
                    [1, 1, 6, 4],
                    [1, 1, 6, 4],
                    [2, 2, 6, 4],
                    opacity,
                    [0, 0, 0],
                    use_alpha,
                    false,
                    false,
                    true,
                );
                check(
                    &mut gpu,
                    w,
                    h,
                    &[base.clone(), pic],
                    &format!("alpha/opacity opacity={opacity} use_alpha={use_alpha}"),
                );
            }
        }
        // Add channels including clamping to [-255, 255] and negative sums.
        for (index, add) in [
            [10, 20, 30],
            [-10, -20, -30],
            [255, 0, 128],
            [300, -300, 17],
            [1, 2, 3],
        ]
        .iter()
        .enumerate()
        {
            for &(opacity, use_alpha) in &[(100, true), (50, true), (33, false)] {
                let pic = picture_spec(
                    52_000 + index as u64 * 10 + opacity as u64,
                    pattern_texture(5, 3, index as u64 + 5),
                    5,
                    3,
                    [0, 0, 5, 3],
                    [0, 0, 5, 3],
                    [1, 1, 5, 3],
                    opacity,
                    *add,
                    use_alpha,
                    false,
                    false,
                    true,
                );
                check(
                    &mut gpu,
                    w,
                    h,
                    &[base.clone(), pic],
                    &format!("add case {index} opacity={opacity}"),
                );
            }
        }
        // Color key: only applied when has_mask is false; keyed on texel (0,0).
        let mut keyed = pattern_texture(6, 3, 1234);
        let key = [keyed[0], keyed[1], keyed[2]];
        for pixel in keyed.chunks_exact_mut(4) {
            if pixel[3] < 128 {
                pixel[0] = key[0];
                pixel[1] = key[1];
                pixel[2] = key[2];
            }
        }
        for &has_mask in &[false, true] {
            for &use_alpha in &[true, false] {
                let pic = picture_spec(
                    53_000 + u64::from(has_mask) * 2 + u64::from(use_alpha),
                    keyed.clone(),
                    6,
                    3,
                    [0, 0, 6, 3],
                    [0, 0, 6, 3],
                    [1, 1, 6, 3],
                    100,
                    [4, 8, 12],
                    use_alpha,
                    true,
                    false,
                    has_mask,
                );
                check(
                    &mut gpu,
                    w,
                    h,
                    &[base.clone(), pic],
                    &format!("color_key has_mask={has_mask} use_alpha={use_alpha}"),
                );
            }
        }
        // Additive blend.
        for (index, &(opacity, add)) in [
            (100, [0, 0, 0]),
            (50, [0, 0, 0]),
            (33, [20, -20, 7]),
            (100, [255, 255, 255]),
        ]
        .iter()
        .enumerate()
        {
            let pic = picture_spec(
                54_000 + index as u64,
                pattern_texture(5, 3, index as u64 + 9),
                5,
                3,
                [0, 0, 5, 3],
                [0, 0, 5, 3],
                [2, 1, 5, 3],
                opacity,
                add,
                true,
                false,
                true,
                true,
            );
            check(
                &mut gpu,
                w,
                h,
                &[base.clone(), pic],
                &format!("additive case {index}"),
            );
        }
    }

    #[test]
    fn gpu_multi_op_chains_match_cpu() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let sizes = [(11u32, 7u32), (16, 9), (13, 5)];
        let mut token = 60_000u64;
        for &(w, h) in &sizes {
            // tint -> picture -> tint -> picture (the Phase 4 fade / blink mix).
            let mut chain = vec![OpSpec::Tint {
                color: [30, 60, 90],
                alpha: 255,
            }];
            let pic1 = picture_spec(
                token,
                pattern_texture(7, 5, 401),
                7,
                5,
                [1, 0, 7, 5],
                [1, 0, 7, 5],
                [1, 1, 7, 5],
                100,
                [0, 0, 0],
                true,
                false,
                false,
                true,
            );
            token += 1;
            chain.push(pic1);
            chain.push(OpSpec::Tint {
                color: [120, 40, 200],
                alpha: 127,
            });
            let pic2 = picture_spec(
                token,
                pattern_texture(5, 4, 997),
                5,
                4,
                [2, 1, 5, 4],
                [2, 1, 5, 4],
                [-1, 2, 5, 4],
                60,
                [10, 0, -10],
                true,
                false,
                false,
                true,
            );
            token += 1;
            chain.push(pic2);
            check(&mut gpu, w, h, &chain, &format!("tint/picture chain {w}x{h}"));
            // Full-canvas tint + opaque picture + opacity picture + tint.
            let chain2 = vec![
                OpSpec::Tint {
                    color: [200, 150, 100],
                    alpha: 255,
                },
                seed_picture(token, w, h, 17),
                OpSpec::Tint {
                    color: [10, 20, 30],
                    alpha: 200,
                },
                picture_spec(
                    token + 1,
                    pattern_texture(4, 3, 5),
                    4,
                    3,
                    [0, 0, 4, 3],
                    [0, 0, 4, 3],
                    [2, 2, 4, 3],
                    50,
                    [0, 0, 0],
                    true,
                    false,
                    false,
                    true,
                ),
                OpSpec::Tint {
                    color: [0, 0, 0],
                    alpha: 0,
                },
            ];
            token += 2;
            check(&mut gpu, w, h, &chain2, &format!("multi-op chain2 {w}x{h}"));
        }
        // Randomized sequences with deterministic LCG parameters.
        let mut state = 0x1234_5678_9abc_def0u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let (w, h) = (11u32, 7u32);
        for round in 0..12 {
            let mut specs = Vec::new();
            for _ in 0..(2 + next() % 4) {
                if next() % 3 == 0 {
                    specs.push(OpSpec::Tint {
                        color: [
                            (next() % 256) as i32,
                            (next() % 256) as i32,
                            (next() % 256) as i32,
                        ],
                        alpha: (next() % 256) as i32,
                    });
                } else {
                    let tw = 1 + next() % 6;
                    let th = 1 + next() % 5;
                    let has_mask = next() % 2 == 0;
                    specs.push(picture_spec(
                        token,
                        pattern_texture(tw, th, u64::from(next())),
                        tw,
                        th,
                        [0, 0, tw as i32, th as i32],
                        [0, 0, tw as i32, th as i32],
                        [
                            (next() % 7) as i32 - 2,
                            (next() % 5) as i32 - 2,
                            tw as i32,
                            th as i32,
                        ],
                        (next() % 120) as i32,
                        [
                            (next() % 80) as i32 - 40,
                            (next() % 80) as i32 - 40,
                            (next() % 80) as i32 - 40,
                        ],
                        next() % 2 == 0,
                        false,
                        false,
                        has_mask,
                    ));
                    token += 1;
                }
            }
            check(&mut gpu, w, h, &specs, &format!("random chain round {round}"));
        }
    }

    #[test]
    fn gpu_texture_cache_reuses_tokens_and_uploads_new_ones() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let (w, h) = (8u32, 6u32);
        let tex_a = Rc::new(pattern_texture(w, h, 111));
        let tex_b = Rc::new(pattern_texture(w, h, 222));
        let build = |token: u64, tex: &Rc<Vec<u8>>| {
            let mut op = EfRenderLayerOp::default();
            op.kind = EF_RENDER_OP_PICTURE;
            op.texture_rgba = tex.as_ptr();
            op.texture_token = token;
            op.texture_width = w;
            op.texture_height = h;
            op.has_mask = 1;
            op.content = EfRenderRect { x: 0, y: 0, width: w as i32, height: h as i32 };
            op.source = EfRenderRect { x: 0, y: 0, width: w as i32, height: h as i32 };
            op.destination = EfRenderRect { x: 0, y: 0, width: w as i32, height: h as i32 };
            op.opacity = 100;
            op.use_alpha = 1;
            op
        };
        let (rgb1, outcome1) = gpu_render_with_stats(&mut gpu, w, h, &[build(777, &tex_a)]);
        assert_eq!(outcome1.texture_uploads, 1);
        assert_eq!(outcome1.texture_reused, 0);
        // Same token + size: cached texel data reused even if the raw pointer
        // now points to different bytes.
        let (rgb2, outcome2) = gpu_render_with_stats(&mut gpu, w, h, &[build(777, &tex_b)]);
        assert_eq!(outcome2.texture_uploads, 0);
        assert_eq!(outcome2.texture_reused, 1);
        assert_eq!(rgb1, rgb2);
        // New token: uploads the second texture.
        let (rgb3, outcome3) = gpu_render_with_stats(&mut gpu, w, h, &[build(778, &tex_b)]);
        assert_eq!(outcome3.texture_uploads, 1);
        assert_eq!(outcome3.texture_reused, 0);
        let mut expected = vec![0u8; (w * h * 3) as usize];
        let pic = PictureRef {
            texture_rgba: &tex_b,
            texture_width: w,
            texture_height: h,
            has_mask: true,
            content: [0, 0, w as i32, h as i32],
            source: [0, 0, w as i32, h as i32],
            destination: [0, 0, w as i32, h as i32],
            opacity: 100,
            add: [0, 0, 0],
            use_alpha: true,
            color_key: false,
            additive: false,
        };
        cpu_apply_picture(&mut expected, w, h, &pic);
        assert_eq!(rgb3, expected);
    }

    #[test]
    fn gpu_empty_ops_clear_to_opaque_black_and_invalid_ops_fail() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let (w, h) = (5u32, 3u32);
        let rgb = gpu_render(&mut gpu, w, h, &[]);
        assert_eq!(rgb, vec![0u8; (w * h * 3) as usize]);
        // No-op picture (opacity 0) is skipped without touching the scene.
        let tex = Rc::new(solid_texture(2, 2, [255, 0, 0, 255]));
        let mut op = EfRenderLayerOp::default();
        op.kind = EF_RENDER_OP_PICTURE;
        op.texture_rgba = tex.as_ptr();
        op.texture_token = 900;
        op.texture_width = 2;
        op.texture_height = 2;
        op.has_mask = 1;
        op.content = EfRenderRect { x: 0, y: 0, width: 2, height: 2 };
        op.source = EfRenderRect { x: 0, y: 0, width: 2, height: 2 };
        op.destination = EfRenderRect { x: 0, y: 0, width: 2, height: 2 };
        op.opacity = 0;
        op.use_alpha = 1;
        let rgb = gpu_render(&mut gpu, w, h, &[op]);
        assert_eq!(rgb, vec![0u8; (w * h * 3) as usize]);
        // Unknown op kind is rejected so C++ falls back to the software path.
        let mut bad = EfRenderLayerOp::default();
        bad.kind = 99;
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        // SAFETY: this deliberately unsupported operation has no input buffers.
        let result = unsafe {
            gpu.state.render_ops(&gpu.device, &gpu.queue, &mut encoder, w, h, &[bad])
        };
        assert!(result.is_err());
    }

    #[test]
    fn cpu_picture_clip_and_scale_known_values() {
        // 2x1 texture [red opaque, blue opaque], scaled to 4x1 (nearest):
        // x=0,1 -> texel 0; x=2,3 -> texel 1.
        let tex = [255, 0, 0, 255, 0, 0, 255, 255];
        let mut canvas = vec![0u8; 4 * 3];
        let pic = PictureRef {
            texture_rgba: &tex,
            texture_width: 2,
            texture_height: 1,
            has_mask: true,
            content: [0, 0, 2, 1],
            source: [0, 0, 2, 1],
            destination: [0, 0, 4, 1],
            opacity: 100,
            add: [0, 0, 0],
            use_alpha: false,
            color_key: false,
            additive: false,
        };
        cpu_apply_picture(&mut canvas, 4, 1, &pic);
        assert_eq!(
            canvas,
            vec![255, 0, 0, 255, 0, 0, 0, 0, 255, 0, 0, 255]
        );
        // Negative destination x clips the left columns.
        let mut canvas = vec![9u8; 4 * 3];
        let pic = PictureRef {
            destination: [-2, 0, 4, 1],
            opacity: 100,
            ..pic
        };
        cpu_apply_picture(&mut canvas, 4, 1, &pic);
        // Clip x0=max(0,-2)=0, x1=min(4,-2+4)=2; x=0 -> ((0+2)*2)/4=1 (blue),
        // x=1 -> ((1+2)*2)/4=1 (blue); columns 2,3 keep the background.
        assert_eq!(
            canvas,
            vec![0, 0, 255, 0, 0, 255, 9, 9, 9, 9, 9, 9]
        );
        // Unscaled picture with source offset and content offset.
        let tex = [1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];
        let mut canvas = vec![0u8; 4 * 4 * 3];
        let pic = PictureRef {
            texture_rgba: &tex,
            texture_width: 2,
            texture_height: 2,
            has_mask: true,
            content: [1, 1, 2, 2],
            source: [2, 2, 2, 2],
            destination: [1, 1, 2, 2],
            opacity: 100,
            add: [0, 0, 0],
            use_alpha: false,
            color_key: false,
            additive: false,
        };
        // source_x = 2-1 = 1, source_y = 1; visible output (1,1) maps to
        // texture (left-cut.x, top-cut.y) = (1,1) = (10,11,12); the rest of
        // the 2x2 content window falls outside the 2x2 destination clip.
        cpu_apply_picture(&mut canvas, 4, 4, &pic);
        let mut expected = vec![0u8; 4 * 4 * 3];
        expected[(1 * 4 + 1) * 3..(1 * 4 + 2) * 3].copy_from_slice(&[10, 11, 12]);
        assert_eq!(canvas, expected);
        let pic = PictureRef {
            source: [1, 1, 2, 2],
            ..pic
        };
        cpu_apply_picture(&mut canvas, 4, 4, &pic);
        // Pixel (1,1) <- texel (0,0) = (1,2,3), etc.
        let at = |x: usize, y: usize| &canvas[(y * 4 + x) * 3..(y * 4 + x + 1) * 3];
        assert_eq!(at(1, 1), [1, 2, 3]);
        assert_eq!(at(2, 1), [4, 5, 6]);
        assert_eq!(at(1, 2), [7, 8, 9]);
        assert_eq!(at(2, 2), [10, 11, 12]);
        assert_eq!(at(0, 0), [0, 0, 0]);
    }

    #[test]
    fn gpu_blur_77_matches_cpu_across_kernels_clip_and_chains() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let (w, h) = (9u32, 7u32);
        let base = seed_picture(70_000, w, h, 123);
        let tex = pattern_texture(5, 4, 321);
        let mut token = 70_100u64;
        // (1,1) branch: opaque picture copy clipping to content, keeping base
        // outside the crop.
        check(
            &mut gpu,
            w,
            h,
            &[
                base.clone(),
                blur_spec(token, tex.clone(), 5, 4, [1, 1, 5, 4], [-1, 0, 11, 9], 1, 1),
            ],
            "blur 77 (1,1) opaque picture",
        );
        token += 1;
        // Small kernels, negative destination offset and content zero fill.
        for (kx, ky) in [(2, 2), (3, 2), (2, 5), (5, 1), (1, 5), (4, 4), (8, 4)] {
            check(
                &mut gpu,
                w,
                h,
                &[
                    base.clone(),
                    blur_spec(
                        token,
                        tex.clone(),
                        5,
                        4,
                        [1, 1, 5, 4],
                        [-2, -1, 13, 11],
                        kx,
                        ky,
                    ),
                ],
                &format!("blur 77 kernel {kx}x{ky}"),
            );
            token += 1;
        }
        check(
            &mut gpu,
            w,
            h,
            &[
                base.clone(),
                blur_spec(token, tex.clone(), 5, 4, [1, 1, 5, 4], [-3, -2, 14, 12], 3, 3),
            ],
            "blur 77 negative destination clip",
        );
        token += 1;
        // 256-sample upper bound along either axis and the 16x16 product.
        check(
            &mut gpu,
            256,
            2,
            &[blur_spec(
                token,
                pattern_texture(128, 2, 777),
                128,
                2,
                [3, 0, 128, 2],
                [0, 0, 256, 2],
                256,
                1,
            )],
            "blur 77 kx=256",
        );
        token += 1;
        check(
            &mut gpu,
            3,
            256,
            &[blur_spec(
                token,
                pattern_texture(3, 128, 778),
                3,
                128,
                [0, 5, 3, 128],
                [0, 0, 3, 256],
                1,
                256,
            )],
            "blur 77 ky=256",
        );
        token += 1;
        check(
            &mut gpu,
            20,
            18,
            &[
                seed_picture(token, 20, 18, 5),
                blur_spec(
                    token + 1,
                    pattern_texture(16, 16, 779),
                    16,
                    16,
                    [2, 1, 16, 16],
                    [0, 0, 20, 18],
                    16,
                    16,
                ),
            ],
            "blur 77 16x16 product",
        );
        token += 2;
        // kx > canvas width / ky > canvas height are no-ops (base stays).
        let full = pattern_texture(w, h, 55);
        let base2 = seed_picture(token, w, h, 99);
        token += 1;
        for (kx, ky) in [(10, 1), (1, 8)] {
            check(
                &mut gpu,
                w,
                h,
                &[
                    base2.clone(),
                    blur_spec(
                        token,
                        full.clone(),
                        w,
                        h,
                        [0, 0, w as i32, h as i32],
                        [0, 0, w as i32, h as i32],
                        kx,
                        ky,
                    ),
                ],
                &format!("blur 77 no-op kernel {kx}x{ky}"),
            );
            token += 1;
        }
        // Multi-op chain: tint/picture base -> blur -> tint/picture.
        let chain = vec![
            OpSpec::Tint {
                color: [30, 60, 90],
                alpha: 255,
            },
            picture_spec(
                token,
                pattern_texture(6, 5, 12),
                6,
                5,
                [1, 0, 6, 5],
                [1, 0, 6, 5],
                [1, 1, 6, 5],
                100,
                [0, 0, 0],
                true,
                false,
                false,
                true,
            ),
            blur_spec(
                token + 1,
                pattern_texture(5, 4, 34),
                5,
                4,
                [1, 1, 5, 4],
                [-1, -1, 11, 9],
                3,
                3,
            ),
            OpSpec::Tint {
                color: [120, 40, 200],
                alpha: 100,
            },
            picture_spec(
                token + 2,
                pattern_texture(4, 3, 56),
                4,
                3,
                [0, 0, 4, 3],
                [0, 0, 4, 3],
                [3, 2, 4, 3],
                60,
                [5, -5, 10],
                true,
                false,
                false,
                true,
            ),
        ];
        check(&mut gpu, w, h, &chain, "blur 77 multi-op chain");
    }

    #[test]
    fn gpu_blur_mask_125_126_matches_cpu_for_branches_and_repeat() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let (w, h) = (7u32, 6u32);
        let base = seed_picture(80_000, w, h, 17);
        let pattern_tex = pattern_texture(5, 4, 222);
        let mut token = 80_100u64;
        // 126 background ignores texture alpha and has_mask.
        for has_mask in [true, false] {
            check(
                &mut gpu,
                w,
                h,
                &[
                    base.clone(),
                    blur_mask_spec(
                        token,
                        pattern_tex.clone(),
                        5,
                        4,
                        has_mask,
                        [1, 1, 5, 4],
                        [-1, 0, 8, 6],
                        3,
                        2,
                        true,
                        false,
                    ),
                ],
                &format!("blur 126 background has_mask={has_mask}"),
            );
            token += 1;
        }
        // 126 opaque overwrite inside the blurred region, lower base kept
        // outside it.
        check(
            &mut gpu,
            w,
            h,
            &[
                base.clone(),
                blur_mask_spec(
                    token,
                    pattern_tex.clone(),
                    5,
                    4,
                    true,
                    [1, 1, 5, 4],
                    [0, 0, 6, 5],
                    4,
                    4,
                    true,
                    false,
                ),
            ],
            "blur 126 overwrite and outside region",
        );
        token += 1;
        // 125 blends with the existing base (semi-transparent mask).
        for kernel in [(2, 2), (3, 2), (4, 3), (1, 5)] {
            check(
                &mut gpu,
                w,
                h,
                &[
                    base.clone(),
                    blur_mask_spec(
                        token,
                        pattern_tex.clone(),
                        5,
                        4,
                        true,
                        [1, 1, 5, 4],
                        [-1, 0, 8, 6],
                        kernel.0,
                        kernel.1,
                        false,
                        false,
                    ),
                ],
                &format!("blur 125 blend kernel {}x{}", kernel.0, kernel.1),
            );
            token += 1;
        }
        // 125 alpha=0 samples and sum[3]==0 keep the base unchanged.
        let mut zero_tex = pattern_texture(6, 6, 333);
        for y in 0..6 {
            for x in 0..6 {
                let index = ((y * 6 + x) * 4) as usize;
                if x < 3 {
                    zero_tex[index + 3] = 0;
                } else if (x + y) % 2 == 0 {
                    zero_tex[index + 3] = 128;
                }
            }
        }
        check(
            &mut gpu,
            7,
            7,
            &[
                seed_picture(token, 7, 7, 9),
                blur_mask_spec(
                    token + 1,
                    zero_tex,
                    6,
                    6,
                    true,
                    [0, 0, 6, 6],
                    [-1, -1, 8, 8],
                    3,
                    3,
                    false,
                    false,
                ),
            ],
            "blur 125 alpha=0 samples",
        );
        token += 2;
        // (1,1) normal_picture branches: 126 opaque copy; 125 masked alpha
        // picture; 125 unmasked colour-keyed full-canvas copy.
        check(
            &mut gpu,
            w,
            h,
            &[
                base.clone(),
                blur_mask_spec(
                    token,
                    pattern_tex.clone(),
                    5,
                    4,
                    false,
                    [1, 1, 5, 4],
                    [-1, 0, 8, 6],
                    1,
                    1,
                    true,
                    false,
                ),
            ],
            "blur 126 (1,1) normal_picture opaque",
        );
        token += 1;
        check(
            &mut gpu,
            w,
            h,
            &[
                base.clone(),
                blur_mask_spec(
                    token,
                    pattern_tex.clone(),
                    5,
                    4,
                    true,
                    [1, 1, 5, 4],
                    [-1, 0, 8, 6],
                    1,
                    1,
                    false,
                    false,
                ),
            ],
            "blur 125 (1,1) normal_picture alpha",
        );
        token += 1;
        let mut key_tex = pattern_texture(4, 4, 444);
        let key = [key_tex[0], key_tex[1], key_tex[2]];
        for pixel in 0..16 {
            if pixel % 5 == 0 {
                let index = pixel * 4;
                key_tex[index] = key[0];
                key_tex[index + 1] = key[1];
                key_tex[index + 2] = key[2];
            }
        }
        check(
            &mut gpu,
            6,
            5,
            &[
                seed_picture(token, 6, 5, 11),
                blur_mask_spec(
                    token + 1,
                    key_tex,
                    4,
                    4,
                    false,
                    [0, 0, 4, 4],
                    [-1, -1, 8, 7],
                    1,
                    1,
                    false,
                    false,
                ),
            ],
            "blur 125 (1,1) normal_picture color key",
        );
        token += 2;
        // repeat_bottom off/on including the top-clamped initial window.
        for repeat in [false, true] {
            check(
                &mut gpu,
                7,
                7,
                &[
                    seed_picture(token, 7, 7, 3),
                    blur_mask_spec(
                        token + 1,
                        pattern_tex.clone(),
                        5,
                        4,
                        true,
                        [0, 0, 5, 4],
                        [0, 0, 7, 7],
                        3,
                        3,
                        false,
                        repeat,
                    ),
                ],
                &format!("blur 125 repeat_bottom={repeat}"),
            );
            token += 2;
            check(
                &mut gpu,
                7,
                7,
                &[
                    seed_picture(token, 7, 7, 4),
                    blur_mask_spec(
                        token + 1,
                        pattern_tex.clone(),
                        5,
                        4,
                        true,
                        [0, 0, 5, 4],
                        [0, -4, 7, 10],
                        2,
                        2,
                        false,
                        repeat,
                    ),
                ],
                &format!("blur 125 repeat_bottom={repeat} top-clamped"),
            );
            token += 2;
        }
        // Multi-op chain: tint/picture base -> 125 blur -> tint -> 126 blur ->
        // picture.
        let chain = vec![
            OpSpec::Tint {
                color: [20, 40, 60],
                alpha: 255,
            },
            picture_spec(
                token,
                pattern_texture(6, 5, 71),
                6,
                5,
                [1, 0, 6, 5],
                [1, 0, 6, 5],
                [1, 1, 6, 5],
                100,
                [0, 0, 0],
                true,
                false,
                false,
                true,
            ),
            blur_mask_spec(
                token + 1,
                pattern_texture(5, 4, 72),
                5,
                4,
                true,
                [1, 1, 5, 4],
                [-1, 0, 8, 6],
                3,
                2,
                false,
                false,
            ),
            OpSpec::Tint {
                color: [90, 30, 150],
                alpha: 80,
            },
            blur_mask_spec(
                token + 2,
                pattern_texture(4, 3, 73),
                4,
                3,
                true,
                [0, 0, 4, 3],
                [0, 0, 7, 6],
                2,
                2,
                true,
                false,
            ),
            picture_spec(
                token + 3,
                pattern_texture(4, 3, 74),
                4,
                3,
                [0, 0, 4, 3],
                [0, 0, 4, 3],
                [2, 1, 4, 3],
                50,
                [4, 8, -4],
                true,
                false,
                false,
                true,
            ),
        ];
        check(&mut gpu, w, h, &chain, "blur 125/126 multi-op chain");
    }

    #[test]
    fn gpu_blur_family_randomized_chains_match_cpu() {
        let Some(mut gpu) = test_gpu() else {
            panic!("no headless wgpu adapter available for the Metal layer test");
        };
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let mut token = 90_000u64;
        for round in 0..40 {
            let w = 5 + next() % 6;
            let h = 5 + next() % 5;
            let mut specs = Vec::new();
            if next() % 2 == 0 {
                specs.push(OpSpec::Tint {
                    color: [
                        (next() % 256) as i32,
                        (next() % 256) as i32,
                        (next() % 256) as i32,
                    ],
                    alpha: (next() % 256) as i32,
                });
            }
            specs.push(seed_picture(token, w, h, u64::from(next())));
            token += 1;
            let count = 1 + next() % 2;
            for _ in 0..count {
                if next() % 5 == 0 {
                    let kx = 1 + (next() % 6) as i32;
                    let ky = 1 + (next() % 6) as i32;
                    let tw = 1 + next() % 5;
                    let th = 1 + next() % 4;
                    let cx = (next() % 3) as i32;
                    let cy = (next() % 3) as i32;
                    let dx = -((next() % 4) as i32);
                    let dy = -((next() % 4) as i32);
                    let dw = w as i32 - dx + (next() % 3) as i32;
                    let dh = h as i32 - dy + (next() % 3) as i32;
                    specs.push(blur_spec(
                        token,
                        pattern_texture(tw, th, u64::from(next())),
                        tw,
                        th,
                        [cx, cy, tw as i32, th as i32],
                        [dx, dy, dw, dh],
                        kx,
                        ky,
                    ));
                    token += 1;
                } else {
                    let kx = 1 + (next() % 8) as i32;
                    let ky = 1 + (next() % 8) as i32;
                    let tw = 1 + next() % 5;
                    let th = 1 + next() % 4;
                    let mut cx = (next() % 3) as i32;
                    let mut cy = (next() % 3) as i32;
                    let background = next() % 2 == 0;
                    let mut has_mask = true;
                    if kx * ky == 1 && !background && next() % 3 == 0 {
                        has_mask = false;
                        cx = 0;
                        cy = 0;
                    }
                    let dx = (next() % 7) as i32 - 3;
                    let dy = (next() % 7) as i32 - 3;
                    let dw = 1 + (next() % (w + 5)) as i32;
                    let dh = 1 + (next() % (h + 5)) as i32;
                    let mut repeat_bottom = false;
                    if !background && kx * ky > 1 && next() % 3 == 0 {
                        let clip_bottom = dh.min(cy + th as i32);
                        if clip_bottom > 1 {
                            repeat_bottom = true;
                        }
                    }
                    specs.push(blur_mask_spec(
                        token,
                        pattern_texture(tw, th, u64::from(next())),
                        tw,
                        th,
                        has_mask,
                        [cx, cy, tw as i32, th as i32],
                        [dx, dy, dw, dh],
                        kx,
                        ky,
                        background,
                        repeat_bottom,
                    ));
                    token += 1;
                }
            }
            check(&mut gpu, w, h, &specs, &format!("random blur family round {round}"));
        }
    }

    #[test]
    fn gpu_blur_family_validation_rejects_invalid_ops() {
        let tex = solid_texture(4, 4, [10, 20, 30, 255]);
        let base = |kind: i32| {
            let mut op = EfRenderLayerOp::default();
            op.kind = kind;
            op.texture_rgba = tex.as_ptr();
            op.texture_token = 1;
            op.texture_width = 4;
            op.texture_height = 4;
            op.has_mask = 1;
            op.content = EfRenderRect { x: 0, y: 0, width: 4, height: 4 };
            op.destination = EfRenderRect { x: 0, y: 0, width: 9, height: 7 };
            op.opacity = 2;
            op.color[0] = 2;
            op
        };
        let blur = base(EF_RENDER_OP_BLUR);
        assert!(validate_ops(&[blur], 9, 7).is_ok());
        let mask = base(EF_RENDER_OP_BLUR_MASK);
        assert!(validate_ops(&[mask], 9, 7).is_ok());
        // Kernel range and total sample budget.
        let mut bad = blur;
        bad.opacity = 17;
        bad.color[0] = 17;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = blur;
        bad.opacity = 257;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = mask;
        bad.opacity = 20;
        bad.color[0] = 20;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = blur;
        bad.opacity = 0;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        // Texture identity/size/content consistency.
        let mut bad = blur;
        bad.texture_token = 0;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = mask;
        bad.texture_width = 3;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = blur;
        bad.texture_rgba = std::ptr::null();
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = blur;
        bad.content.width = 3;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        // 77 coverage conditions and flags.
        let mut bad = blur;
        bad.destination.x = 1;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = blur;
        bad.destination.width = 8;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = blur;
        bad.alpha = 1;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        // BlurMask flags, mask and repeat rules.
        let mut bad = mask;
        bad.alpha = 4;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = mask;
        bad.alpha = 3;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = mask;
        bad.has_mask = 0;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = mask;
        bad.alpha = 2;
        bad.destination.height = 1;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = mask;
        bad.opacity = 1;
        bad.color[0] = 1;
        bad.alpha = 2;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        let mut bad = mask;
        bad.opacity = 1;
        bad.color[0] = 1;
        bad.has_mask = 0;
        bad.content.x = 1;
        assert!(validate_ops(&[bad], 9, 7).is_err());
        // Unknown kinds remain rejected.
        let mut bad = mask;
        bad.kind = 5;
        assert!(validate_ops(&[bad], 9, 7).is_err());
    }
}
