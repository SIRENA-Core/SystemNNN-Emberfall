//! wgpu rendering layer (Phases 2-4): Android `Surface` presenter, message
//! plane / last-slot compositing and the full GPU composition backend.
//!
//! Phase 2b implements the Android presenter: the legacy C++ engine keeps
//! composing RGB8 frames in software (`emberfall::render::Surface`) and hands
//! each frame to [`ef_android_wgpu_present`], which uploads it as an RGBA8
//! texture and draws a full-screen triangle through wgpu onto the
//! `ANativeWindow` backing the Java `TextureView`/`SurfaceTexture`. When wgpu
//! is unavailable the export returns 0 and C++ falls back to the original
//! `ANativeWindow_lock` software copy path, so the screen is never left black.
//!
//! The wgpu dependency is confined to this crate (D8). Host builds enable the
//! Metal backend on macOS so the Phase 3 integer-exact composition shaders are
//! covered by headless byte-for-byte tests (`compose::tests`).

pub mod compose;
pub mod layer_compose;

#[cfg(not(target_os = "android"))]
pub mod host;

#[cfg(not(target_os = "android"))]
pub use host::{HeadlessPresenter, WindowPresenter};

pub use layer_compose::{
    EfRenderLayerOp, EfRenderRect, EF_RENDER_BACKEND_ABI, EF_RENDER_OP_PICTURE, EF_RENDER_OP_TINT,
    EF_RENDER_OP_BLUR, EF_RENDER_OP_BLUR_MASK, EF_RENDER_OP_WIPE, EF_RENDER_OP_EFFECT,
    EF_RENDER_OP_MESSAGE, EF_RENDER_OP_BACKDROP,
};

/// Upper bound on the logical frame dimensions accepted by the presenter.
/// Matches the default WebGPU `max_texture_dimension_2d` limit requested for
/// the device.
pub const MAX_FRAME_DIMENSION: u32 = 8192;

/// Converts tightly packed RGB8 pixels (`width * height * 3` bytes) into
/// tightly packed RGBA8 pixels (`width * height * 4` bytes, alpha = 255),
/// reusing `out`'s allocation. Pixels missing from a short input are written
/// as opaque black so the output always has exactly `width * height` pixels.
pub fn rgb8_to_rgba8(rgb: &[u8], width: u32, height: u32, out: &mut Vec<u8>) {
    let pixels = (width as usize).saturating_mul(height as usize);
    out.clear();
    out.reserve(pixels.saturating_mul(4));
    let mut chunks = rgb.chunks_exact(3);
    for _ in 0..pixels {
        match chunks.next() {
            Some(pixel) => out.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]),
            None => out.extend_from_slice(&[0, 0, 0, 255]),
        }
    }
}

/// Keeps the Android C ABI exports (`ef_android_wgpu_present` /
/// `ef_android_wgpu_release`) referenced from `JNI_OnLoad` so `--gc-sections`
/// and cdylib symbol pruning can never drop them. No-op on host builds.
#[inline(never)]
pub fn link_anchor() {
    #[cfg(target_os = "android")]
    presenter::anchor();
}

#[cfg(target_os = "android")]
mod presenter;

#[cfg(any(target_os = "android", test))]
mod plane_cache;

#[cfg(any(target_os = "android", test))]
mod surface_policy;

#[cfg(target_os = "android")]
pub use presenter::{
    adapter_backend_ffi, present_frame_ffi, present_story_ffi, present_story_ops_ffi, readback_clean_ffi,
    release_surface_ffi,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb8_to_rgba8_converts_known_2x2_pixels() {
        let rgb = [
            1, 2, 3, // top-left
            4, 5, 6, // top-right
            7, 8, 9, // bottom-left
            10, 11, 12, // bottom-right
        ];
        let mut out = Vec::new();
        rgb8_to_rgba8(&rgb, 2, 2, &mut out);
        assert_eq!(
            out,
            vec![
                1, 2, 3, 255, //
                4, 5, 6, 255, //
                7, 8, 9, 255, //
                10, 11, 12, 255,
            ]
        );
    }

    #[test]
    fn rgb8_to_rgba8_reuses_buffer_and_replaces_previous_contents() {
        let mut out = vec![0xAA; 64];
        rgb8_to_rgba8(&[255, 0, 128], 1, 1, &mut out);
        assert_eq!(out, vec![255, 0, 128, 255]);
        let capacity = out.capacity();
        rgb8_to_rgba8(&[1, 2, 3, 4, 5, 6], 2, 1, &mut out);
        assert_eq!(out, vec![1, 2, 3, 255, 4, 5, 6, 255]);
        assert!(out.capacity() >= capacity);
    }

    #[test]
    fn rgb8_to_rgba8_pads_short_input_with_opaque_black() {
        let mut out = Vec::new();
        rgb8_to_rgba8(&[9, 8, 7], 2, 1, &mut out);
        assert_eq!(out, vec![9, 8, 7, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn zero_sized_frames_produce_no_pixels() {
        let mut out = vec![1, 2, 3, 4];
        rgb8_to_rgba8(&[], 0, 4, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn link_anchor_is_callable_on_host() {
        link_anchor();
    }
}
