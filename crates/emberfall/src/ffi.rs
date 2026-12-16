//! Internal FFI helpers: status mapping, owned DTO guards and byte copies.
//!
//! Nothing in this module is part of the public API. Every helper assumes the
//! pointers it receives come from a live facade object as documented in
//! `platform/ffi/emberfall_c.h`.

use nnn_sys as sys;

use crate::Error;

/// Maps an `ef_status` into `Result<(), Error>`, copying `ef_last_error()`
/// immediately on failure.
pub(crate) fn check(status: sys::ef_status) -> Result<(), Error> {
    if status == sys::EF_STATUS_OK {
        Ok(())
    } else {
        Err(Error::from_last_error(status))
    }
}

pub(crate) fn bool_out(call: impl FnOnce(*mut i32) -> sys::ef_status) -> Result<bool, Error> {
    let mut out = 0i32;
    check(call(&mut out))?;
    Ok(out != 0)
}

pub(crate) fn i32_out(call: impl FnOnce(*mut i32) -> sys::ef_status) -> Result<i32, Error> {
    let mut out = 0i32;
    check(call(&mut out))?;
    Ok(out)
}

pub(crate) fn u32_out(call: impl FnOnce(*mut u32) -> sys::ef_status) -> Result<u32, Error> {
    let mut out = 0u32;
    check(call(&mut out))?;
    Ok(out)
}

pub(crate) fn u64_out(call: impl FnOnce(*mut u64) -> sys::ef_status) -> Result<u64, Error> {
    let mut out = 0u64;
    check(call(&mut out))?;
    Ok(out)
}

pub(crate) fn i64_out(call: impl FnOnce(*mut i64) -> sys::ef_status) -> Result<i64, Error> {
    let mut out = 0i64;
    check(call(&mut out))?;
    Ok(out)
}

/// Runs a facade call that returns an owned `ef_bytes` span, copies the bytes
/// into a `Vec<u8>` and always releases the span.
pub(crate) fn bytes_out(
    call: impl FnOnce(*mut sys::ef_bytes) -> sys::ef_status,
) -> Result<Vec<u8>, Error> {
    let mut span = sys::ef_bytes {
        data: std::ptr::null(),
        len: 0,
    };
    let status = call(&mut span);
    if status != sys::EF_STATUS_OK {
        let error = Error::from_last_error(status);
        // SAFETY: span is either untouched by the failed call or left in a
        // state the facade expects released through ef_bytes_free.
        unsafe { free_bytes_span(&mut span) };
        return Err(error);
    }
    // SAFETY: on success the facade transferred ownership of span.data.
    Ok(unsafe { copy_and_free_bytes(&mut span) })
}

/// Copies a borrowed `ef_bytes` view without freeing it.
pub(crate) unsafe fn copy_borrowed_bytes(span: &sys::ef_bytes) -> Vec<u8> {
    if span.data.is_null() || span.len == 0 {
        Vec::new()
    } else {
        std::slice::from_raw_parts(span.data, span.len).to_vec()
    }
}

/// Releases an owned `ef_bytes` span and resets it to empty.
pub(crate) unsafe fn free_bytes_span(span: &mut sys::ef_bytes) {
    let owned = *span;
    span.data = std::ptr::null();
    span.len = 0;
    sys::ef_bytes_free(owned);
}

/// Copies an owned `ef_bytes` span into a `Vec<u8>` and frees the original.
pub(crate) unsafe fn copy_and_free_bytes(span: &mut sys::ef_bytes) -> Vec<u8> {
    let bytes = copy_borrowed_bytes(span);
    free_bytes_span(span);
    bytes
}

/// Copies a `count`-element array of `ef_bytes` into `Vec<Vec<u8>>`.
pub(crate) unsafe fn copied_bytes_array(items: *const sys::ef_bytes, count: u32) -> Vec<Vec<u8>> {
    if items.is_null() || count == 0 {
        return Vec::new();
    }
    std::slice::from_raw_parts(items, count as usize)
        .iter()
        .map(|item| copy_borrowed_bytes(item))
        .collect()
}

/// Copies a `count`-element array of `int32_t` into `Vec<i32>`.
pub(crate) unsafe fn copied_i32_array(items: *const i32, count: u32) -> Vec<i32> {
    if items.is_null() || count == 0 {
        Vec::new()
    } else {
        std::slice::from_raw_parts(items, count as usize).to_vec()
    }
}

/// Generates a zero-initialized owned DTO guard that calls the matching
/// `ef_*_free` entry point on drop.
macro_rules! dto_guard {
    ($name:ident, $dto:ty, $free:ident) => {
        pub(crate) struct $name(pub(crate) $dto);

        impl $name {
            pub(crate) fn zeroed() -> Self {
                // SAFETY: every guarded DTO is a plain C struct of integers and
                // nullable pointers where all-zero is a valid empty state that
                // the matching free function accepts.
                Self(unsafe { std::mem::zeroed() })
            }
        }

        impl Drop for $name {
            fn drop(&mut self) {
                // SAFETY: self.0 is owned by this guard and is freed exactly
                // once; the facade free functions are idempotent on zeroed
                // structs and accept null pointers.
                unsafe { sys::$free(&mut self.0) };
            }
        }
    };
}

dto_guard!(ParamArrayDto, sys::ef_param_array, ef_param_array_free);
dto_guard!(FrameStateDto, sys::ef_frame_state, ef_frame_state_free);
dto_guard!(SurfaceDto, sys::ef_surface, ef_surface_free);
dto_guard!(RgbaImageDto, sys::ef_rgba_image, ef_rgba_image_free);
dto_guard!(LayerListDto, sys::ef_layer_list, ef_layer_list_free);
dto_guard!(IntArrayDto, sys::ef_int_array, ef_int_array_free);
dto_guard!(BytesArrayDto, sys::ef_bytes_array, ef_bytes_array_free);
dto_guard!(
    AudioEventArrayDto,
    sys::ef_audio_event_array,
    ef_audio_event_array_free
);
dto_guard!(
    PcSavePreviewDto,
    sys::ef_pc_save_preview,
    ef_pc_save_preview_free
);

/// `ef_texture_desc` has no dedicated free function; its two `ef_bytes`
/// members are released individually through `ef_bytes_free`.
pub(crate) struct TextureDescDto(pub(crate) sys::ef_texture_desc);

impl TextureDescDto {
    pub(crate) fn zeroed() -> Self {
        // SAFETY: plain C struct; all-zero is the empty descriptor.
        Self(unsafe { std::mem::zeroed() })
    }
}

impl Drop for TextureDescDto {
    fn drop(&mut self) {
        // SAFETY: both spans are owned copies created by ef_texture_describe;
        // copy_and_free_bytes clears them before this runs, and ef_bytes_free
        // accepts empty/null spans.
        unsafe {
            let mut name = self.0.name;
            free_bytes_span(&mut name);
            let mut source = self.0.source;
            free_bytes_span(&mut source);
            self.0.name = name;
            self.0.source = source;
        }
    }
}
