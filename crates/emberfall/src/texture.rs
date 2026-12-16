//! Owned UI texture handles and pixel copies.

use std::ffi::c_char;
use std::ptr;

use nnn_sys as sys;

use crate::ffi::{self, copy_borrowed_bytes, TextureDescDto};
use crate::session::Session;
use crate::Error;

/// Descriptor of a loaded UI texture (`ef_texture_desc`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TextureDesc {
    pub name: Vec<u8>,
    pub source: Vec<u8>,
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub content_x: i32,
    pub content_y: i32,
    pub content_width: i32,
    pub content_height: i32,
    pub has_mask: bool,
    pub width: u32,
    pub height: u32,
}

/// Straight RGBA8 pixel copy of a texture.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Owned UI texture handle; freed with `ef_texture_free` on drop.
pub struct Texture {
    raw: *mut sys::ef_texture,
}

impl Session {
    /// Loads a UI texture by original name bytes (`GameSession::ui_texture`).
    ///
    /// Missing textures are reported as `EF_STATUS_NOT_FOUND` and surface as
    /// an [`Error`] with `is_not_found() == true`.
    pub fn load_texture(&mut self, name: &[u8]) -> Result<Texture, Error> {
        let mut raw: *mut sys::ef_texture = ptr::null_mut();
        // SAFETY: self.raw is live; name is a valid byte slice (non-null even
        // when empty) and raw points to a writable local.
        let status = unsafe {
            sys::ef_session_load_texture(
                self.raw,
                name.as_ptr() as *const c_char,
                name.len(),
                &mut raw,
            )
        };
        ffi::check(status)?;
        if raw.is_null() {
            return Err(Error::unknown("ef_session_load_texture returned a null handle"));
        }
        Ok(Texture { raw })
    }
}

impl Texture {
    /// Returns the texture descriptor (name, source, canvas and crop metrics).
    pub fn describe(&self) -> Result<TextureDesc, Error> {
        let mut dto = TextureDescDto::zeroed();
        // SAFETY: self.raw is live; dto is a writable local whose owned byte
        // spans are released by TextureDescDto.
        let status = unsafe { sys::ef_texture_describe(self.raw, &mut dto.0) };
        ffi::check(status)?;
        // Copy and free both owned spans immediately; the guard's Drop also
        // frees them (now empty) on any error path.
        let name = unsafe { ffi::copy_and_free_bytes(&mut dto.0.name) };
        let source = unsafe { ffi::copy_and_free_bytes(&mut dto.0.source) };
        let raw = &dto.0;
        Ok(TextureDesc {
            name,
            source,
            canvas_width: raw.canvas_width,
            canvas_height: raw.canvas_height,
            content_x: raw.content_x,
            content_y: raw.content_y,
            content_width: raw.content_width,
            content_height: raw.content_height,
            has_mask: raw.has_mask != 0,
            width: raw.width,
            height: raw.height,
        })
    }

    /// Copies the straight RGBA8 texture pixels.
    pub fn copy_pixels(&self) -> Result<RgbaImage, Error> {
        let mut dto = ffi::RgbaImageDto::zeroed();
        // SAFETY: self.raw is live; dto is owned by the guard and freed with
        // ef_rgba_image_free.
        let status = unsafe { sys::ef_texture_copy_pixels(self.raw, &mut dto.0) };
        ffi::check(status)?;
        let raw = &dto.0;
        // SAFETY: the span belongs to the DTO and is copied before Drop frees it.
        let rgba = unsafe { copy_borrowed_bytes(&raw.rgba) };
        Ok(RgbaImage {
            width: raw.width,
            height: raw.height,
            rgba,
        })
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        // SAFETY: self.raw was returned by ef_session_load_texture and is
        // released exactly once here; ef_texture_free accepts NULL.
        unsafe { sys::ef_texture_free(self.raw) };
        self.raw = ptr::null_mut();
    }
}

impl std::fmt::Debug for Texture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Texture").field("raw", &self.raw).finish()
    }
}
