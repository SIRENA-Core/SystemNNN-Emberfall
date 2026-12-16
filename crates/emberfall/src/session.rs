//! The owning game session handle and its stepping, surface, plane, layer and
//! variable APIs.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::path::Path;
use std::ptr;

use nnn_sys as sys;

use crate::ffi::{
    self, bool_out, bytes_out, copy_borrowed_bytes, copied_bytes_array, copied_i32_array, i32_out,
    u32_out, u64_out, BytesArrayDto, FrameStateDto, IntArrayDto, LayerListDto, SurfaceDto,
};
use crate::input::Input;
use crate::options::{validate_entry_and_films, CallbackState, SessionOptions};
use crate::state::{DrawMessage, FrameState, SurfaceKind};
use crate::Error;

/// Owned RGB8 surface copy (`ef_surface`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Surface {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Borrowed RGB8 surface view valid until the next mutating session call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceView<'a> {
    pub width: u32,
    pub height: u32,
    pub rgb: &'a [u8],
}

/// Texture reference of a layer slot.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LayerTexture {
    pub name: Vec<u8>,
    pub source: Vec<u8>,
    pub canvas: [u32; 2],
    pub content: [i32; 4],
}

/// One of the 32 layer slots.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LayerInfo {
    pub slot: u32,
    pub effect: i32,
    pub tick: u32,
    pub enabled: bool,
    /// `[x, y, width, height]`.
    pub from: [i32; 4],
    pub texture: Option<LayerTexture>,
}

/// Session statistics counters (`ef_session_stats`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionStats {
    pub cache_hits: u64,
    pub decodes: u64,
    pub evictions: u64,
    pub cached_bytes: u64,
    pub packed_reads: u64,
    pub loose_reads: u64,
    pub draws: u64,
    pub overlaps: u64,
    pub choices: u64,
    pub file_transfers: u64,
    pub audio_events: u64,
    pub cg_unlocks: u64,
}

/// Script restrictions mirrored from `ScriptRestrictions`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScriptRestrictions {
    pub auto_message: i32,
    pub cannot_click: i32,
    pub cannot_skip: i32,
    pub option_off: i32,
}

/// Descriptor for creating a [`MessagePlane`]. `rgba` holds premultiplied
/// RGBA8 pixels, `stride * height` bytes in total.
#[derive(Debug, Clone, Copy)]
pub struct MessagePlaneDesc<'a> {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub rgba: &'a [u8],
    pub floating_rgba: Option<&'a [u8]>,
    pub show_backdrop: bool,
}

impl<'a> MessagePlaneDesc<'a> {
    /// Creates a tightly packed plane descriptor with the default backdrop.
    pub fn new(width: u32, height: u32, rgba: &'a [u8]) -> Self {
        Self {
            width,
            height,
            stride: (width as usize).saturating_mul(4),
            rgba,
            floating_rgba: None,
            show_backdrop: true,
        }
    }

    pub fn with_stride(mut self, stride: usize) -> Self {
        self.stride = stride;
        self
    }

    pub fn with_floating_rgba(mut self, floating_rgba: &'a [u8]) -> Self {
        self.floating_rgba = Some(floating_rgba);
        self
    }

    pub fn with_show_backdrop(mut self, show_backdrop: bool) -> Self {
        self.show_backdrop = show_backdrop;
        self
    }
}

/// Owned message plane handle; freed with `ef_plane_free` on drop.
pub struct MessagePlane {
    raw: *mut sys::ef_plane,
}

impl MessagePlane {
    /// Creates an owned message plane from premultiplied RGBA8 pixels.
    pub fn new(desc: &MessagePlaneDesc<'_>) -> Result<Self, Error> {
        let (floating_ptr, floating_len) = match desc.floating_rgba {
            Some(bytes) => (bytes.as_ptr(), bytes.len()),
            None => (ptr::null(), 0),
        };
        let raw_desc = sys::ef_message_plane_desc {
            struct_size: std::mem::size_of::<sys::ef_message_plane_desc>() as u32,
            width: desc.width,
            height: desc.height,
            stride: desc.stride,
            rgba: desc.rgba.as_ptr(),
            rgba_len: desc.rgba.len(),
            floating_rgba: floating_ptr,
            floating_len,
            show_backdrop: desc.show_backdrop as i32,
        };
        let mut raw: *mut sys::ef_plane = ptr::null_mut();
        // SAFETY: raw_desc points to valid slices for the duration of the call
        // and the facade copies all pixel bytes before returning.
        let status = unsafe { sys::ef_message_plane_create(&raw_desc, &mut raw) };
        ffi::check(status)?;
        if raw.is_null() {
            return Err(Error::unknown("ef_message_plane_create returned a null handle"));
        }
        Ok(Self { raw })
    }
}

impl Drop for MessagePlane {
    fn drop(&mut self) {
        // SAFETY: self.raw is owned by this handle and released once here;
        // ef_plane_free accepts NULL.
        unsafe { sys::ef_plane_free(self.raw) };
        self.raw = ptr::null_mut();
    }
}

impl std::fmt::Debug for MessagePlane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MessagePlane")
            .field("raw", &self.raw)
            .finish()
    }
}

/// Dimensions and capture flag of a [`ScreenFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenFrameInfo {
    pub width: u32,
    pub height: u32,
    pub captures_screen: bool,
}

/// Owned detached screen layer frame (`ef_screen_frame`); freed on drop.
pub struct ScreenFrame {
    raw: *mut sys::ef_screen_frame,
}

impl ScreenFrame {
    pub fn info(&self) -> Result<ScreenFrameInfo, Error> {
        let mut width = 0u32;
        let mut height = 0u32;
        let mut captures_screen = 0i32;
        // SAFETY: self.raw is live and all out parameters are writable locals.
        let status = unsafe {
            sys::ef_screen_frame_info(
                self.raw,
                &mut width,
                &mut height,
                &mut captures_screen,
            )
        };
        ffi::check(status)?;
        Ok(ScreenFrameInfo {
            width,
            height,
            captures_screen: captures_screen != 0,
        })
    }

    pub fn copy_composed(&self) -> Result<Surface, Error> {
        let raw = self.raw;
        surface_from(|out| unsafe { sys::ef_screen_frame_copy_composed(raw, out) })
    }

    pub fn copy_without_ui(&self) -> Result<Surface, Error> {
        let raw = self.raw;
        surface_from(|out| unsafe { sys::ef_screen_frame_copy_without_ui(raw, out) })
    }

    /// Composites the premultiplied RGBA message plane in `rgba` in place; the
    /// buffer receives the opaque straight RGBA8 result.
    pub fn composite_in_place(
        &self,
        rgba: &mut [u8],
        stride: usize,
        show_backdrop: bool,
    ) -> Result<(), Error> {
        // SAFETY: self.raw is live; rgba has len bytes and the facade validates
        // stride and length before writing.
        let status = unsafe {
            sys::ef_screen_frame_composite(
                self.raw,
                rgba.as_mut_ptr(),
                stride,
                rgba.len(),
                show_backdrop as i32,
            )
        };
        ffi::check(status)
    }
}

impl Drop for ScreenFrame {
    fn drop(&mut self) {
        // SAFETY: self.raw was returned by ef_session_take_screen_frame and is
        // released once here; ef_screen_frame_free accepts NULL.
        unsafe { sys::ef_screen_frame_free(self.raw) };
        self.raw = ptr::null_mut();
    }
}

impl std::fmt::Debug for ScreenFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenFrame")
            .field("raw", &self.raw)
            .finish()
    }
}

/// Copies an `ef_surface` DTO through a guard so the owned buffer is always
/// released.
fn surface_from(
    call: impl FnOnce(*mut sys::ef_surface) -> sys::ef_status,
) -> Result<Surface, Error> {
    let mut dto = SurfaceDto::zeroed();
    let status = call(&mut dto.0);
    if status != sys::EF_STATUS_OK {
        return Err(Error::from_last_error(status));
    }
    let raw = &dto.0;
    // SAFETY: raw.rgb belongs to dto and is copied before Drop frees it.
    let rgb = unsafe { copy_borrowed_bytes(&raw.rgb) };
    Ok(Surface {
        width: raw.width,
        height: raw.height,
        rgb,
    })
}

/// Trampoline for `ef_overlap_capture_cb`; catches panics and returns 0.
unsafe extern "C" fn overlap_capture_trampoline(
    user: *mut c_void,
    rgb: *mut u8,
    width: u32,
    height: u32,
) -> i32 {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> bool {
        if user.is_null() {
            return false;
        }
        let callback =
            &mut *(user as *mut &mut dyn FnMut(&mut [u8], u32, u32) -> bool);
        let Some(len) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(3))
        else {
            return false;
        };
        if len == 0 {
            return (*callback)(&mut [], width, height);
        }
        if rgb.is_null() {
            return false;
        }
        let slice = std::slice::from_raw_parts_mut(rgb, len);
        (*callback)(slice, width, height)
    }));
    match outcome {
        Ok(true) => 1,
        _ => 0,
    }
}

/// The owning story session. Not `Send` and not `Sync`: every `ef_session_*`
/// call must be serialized on one game thread.
pub struct Session {
    pub(crate) raw: *mut sys::ef_session,
    /// Keeps the callback `Box<CallbackState>` at a stable address for the
    /// entire lifetime of the native session. `Drop::drop` destroys the native
    /// session before this field is freed.
    _callbacks: Option<Box<CallbackState>>,
    _not_send_sync: PhantomData<*mut ()>,
}

impl Session {
    /// Creates a story session for a UTF-8 game root.
    pub fn create(root: &Path, options: &SessionOptions<'_>) -> Result<Self, Error> {
        Self::create_inner(root, options, None, false)
    }

    /// Creates a decorative UI preview session optionally sharing the asset
    /// cache with `asset_peer`.
    pub fn create_ui_preview(
        root: &Path,
        options: &SessionOptions<'_>,
        asset_peer: Option<&Session>,
    ) -> Result<Self, Error> {
        Self::create_inner(root, options, asset_peer, true)
    }

    fn create_inner(
        root: &Path,
        options: &SessionOptions<'_>,
        asset_peer: Option<&Session>,
        preview: bool,
    ) -> Result<Self, Error> {
        let c_root = crate::path_to_cstring(root)?;
        let entry = validate_entry_and_films(options)?;
        let mut callbacks = options.take_callbacks();
        let raw_options = options.to_raw(&entry, &mut callbacks);
        let mut raw: *mut sys::ef_session = ptr::null_mut();
        // SAFETY: c_root, entry, options.replay_films and the callback Box all
        // stay alive for the duration of the call; raw is a writable local.
        let status = unsafe {
            if preview {
                let peer_raw = asset_peer
                    .map(|peer| peer.raw as *const sys::ef_session)
                    .unwrap_or(ptr::null());
                sys::ef_session_create_ui_preview(
                    c_root.as_ptr(),
                    &raw_options,
                    peer_raw,
                    &mut raw,
                )
            } else {
                sys::ef_session_create(c_root.as_ptr(), &raw_options, &mut raw)
            }
        };
        if status != sys::EF_STATUS_OK {
            let error = Error::from_last_error(status);
            options.restore_callbacks(callbacks);
            return Err(error);
        }
        if raw.is_null() {
            options.restore_callbacks(callbacks);
            return Err(Error::unknown("session create returned a null handle"));
        }
        Ok(Self {
            raw,
            _callbacks: callbacks,
            _not_send_sync: PhantomData,
        })
    }

    /// Advances the session by `elapsed_ms`; `input` may be `None` for native
    /// defaults.
    pub fn step(&mut self, elapsed_ms: u32, input: Option<&Input>) -> Result<(), Error> {
        let raw_input = input.map(Input::to_raw);
        let input_ptr = raw_input
            .as_ref()
            .map_or(ptr::null(), |raw| raw as *const sys::ef_input);
        // SAFETY: self.raw is live; raw_input stays alive through the call or
        // is NULL.
        let status = unsafe { sys::ef_session_step(self.raw, elapsed_ms, input_ptr) };
        ffi::check(status)
    }

    /// Advances with distinct wall-clock and animation budgets plus an
    /// optional overlap-capture callback.
    pub fn step_timing(
        &mut self,
        elapsed_ms: u32,
        animation_ms: u32,
        input: Option<&Input>,
        capture: Option<&mut dyn FnMut(&mut [u8], u32, u32) -> bool>,
    ) -> Result<(), Error> {
        let raw_input = input.map(Input::to_raw);
        let input_ptr = raw_input
            .as_ref()
            .map_or(ptr::null(), |raw| raw as *const sys::ef_input);
        let mut holder = capture;
        let (callback, user): (sys::ef_overlap_capture_cb, *mut c_void) = match holder.as_mut() {
            Some(callback) => {
                let ptr: *mut &mut dyn FnMut(&mut [u8], u32, u32) -> bool = callback;
                (Some(overlap_capture_trampoline), ptr as *mut c_void)
            }
            None => (None, ptr::null_mut()),
        };
        // SAFETY: self.raw is live; input and the capture holder stay alive for
        // the call; the trampoline never unwinds across the ABI.
        let status = unsafe {
            sys::ef_session_step_timing(
                self.raw,
                elapsed_ms,
                animation_ms,
                input_ptr,
                callback,
                user,
            )
        };
        ffi::check(status)
    }

    /// Returns an owned deep copy of the current frame state.
    pub fn state(&self) -> Result<FrameState, Error> {
        let mut dto = FrameStateDto::zeroed();
        // SAFETY: self.raw is live; dto is owned by the guard and released
        // through ef_frame_state_free.
        let status = unsafe { sys::ef_session_state(self.raw, &mut dto.0) };
        ffi::check(status)?;
        // SAFETY: on success dto holds owned buffers; take_from deep-copies
        // them and transfers the chart handle before the guard drops.
        Ok(unsafe { FrameState::take_from(&mut dto.0) })
    }

    /// Converts elapsed wall time to the animation budget for this update.
    pub fn pace(&mut self, elapsed_ms: u32) -> Result<u32, Error> {
        let raw = self.raw;
        u32_out(|out| unsafe { sys::ef_session_pace(raw, elapsed_ms, out) })
    }

    pub fn frame_ms(&self) -> Result<u32, Error> {
        let raw = self.raw;
        u32_out(|out| unsafe { sys::ef_session_frame_ms(raw, out) })
    }

    pub fn mode(&self) -> Result<i32, Error> {
        let raw = self.raw;
        i32_out(|out| unsafe { sys::ef_session_mode(raw, out) })
    }

    pub fn needs_redraw(&mut self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_needs_redraw(raw, out) })
    }

    pub fn overlap_type(&self) -> Result<i32, Error> {
        let raw = self.raw;
        i32_out(|out| unsafe { sys::ef_session_overlap_type(raw, out) })
    }

    pub fn reset_frame_pacing(&mut self) -> Result<(), Error> {
        // SAFETY: self.raw is a live session.
        let status = unsafe { sys::ef_session_reset_frame_pacing(self.raw) };
        ffi::check(status)
    }

    /* ---------------------------------------------------------------- */
    /* Input gates and text pacing                                       */
    /* ---------------------------------------------------------------- */

    pub fn film_skip_available(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_film_skip_available(raw, out) })
    }

    pub fn request_film_skip(&mut self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_request_film_skip(raw, out) })
    }

    pub fn complete_minigame(&mut self, number: u32) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_complete_minigame(raw, number, out) })
    }

    pub fn begin_player_line(
        &mut self,
        has_voice: bool,
        full_voice_ms: u32,
        script_speed: i32,
    ) -> Result<(), Error> {
        // SAFETY: self.raw is a live session.
        let status = unsafe {
            sys::ef_session_begin_player_line(
                self.raw,
                has_voice as i32,
                full_voice_ms,
                script_speed,
            )
        };
        ffi::check(status)
    }

    pub fn text_characters(&mut self, elapsed_ms: u32) -> Result<u32, Error> {
        let raw = self.raw;
        u32_out(|out| unsafe { sys::ef_session_text_characters(raw, elapsed_ms, out) })
    }

    pub fn text_delay_ms(&self) -> Result<i32, Error> {
        let raw = self.raw;
        i32_out(|out| unsafe { sys::ef_session_text_delay_ms(raw, out) })
    }

    pub fn set_text_length(
        &mut self,
        length: u32,
        visible: Option<u32>,
    ) -> Result<(), Error> {
        // SAFETY: self.raw is a live session.
        let status = unsafe {
            sys::ef_session_set_text_length(
                self.raw,
                length,
                visible.is_some() as i32,
                visible.unwrap_or(0),
            )
        };
        ffi::check(status)
    }

    pub fn visible_text(&self) -> Result<u32, Error> {
        let raw = self.raw;
        u32_out(|out| unsafe { sys::ef_session_visible_text(raw, out) })
    }

    pub fn text_fraction(&self) -> Result<u32, Error> {
        let raw = self.raw;
        u32_out(|out| unsafe { sys::ef_session_text_fraction(raw, out) })
    }

    pub fn text_length(&self) -> Result<u32, Error> {
        let raw = self.raw;
        u32_out(|out| unsafe { sys::ef_session_text_length(raw, out) })
    }

    pub fn text_complete(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_text_complete(raw, out) })
    }

    pub fn request_advance(&mut self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_request_advance(raw, out) })
    }

    pub fn auto_ready(
        &mut self,
        elapsed_ms: u32,
        text_complete: bool,
    ) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe {
            sys::ef_session_auto_ready(raw, elapsed_ms, text_complete as i32, out)
        })
    }

    pub fn auto_remaining_ms(&self) -> Result<i64, Error> {
        let raw = self.raw;
        ffi::i64_out(|out| unsafe { sys::ef_session_auto_remaining_ms(raw, out) })
    }

    pub fn continue_voice(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_continue_voice(raw, out) })
    }

    pub fn auto_continue(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_auto_continue(raw, out) })
    }

    pub fn auto_skip(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_auto_skip(raw, out) })
    }

    pub fn skip_read_only(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_skip_read_only(raw, out) })
    }

    pub fn set_skip_active(&mut self, enabled: bool) -> Result<(), Error> {
        // SAFETY: self.raw is a live session.
        let status = unsafe { sys::ef_session_set_skip_active(self.raw, enabled as i32) };
        ffi::check(status)
    }

    pub fn set_ctrl_skip(&mut self, enabled: bool) -> Result<(), Error> {
        // SAFETY: self.raw is a live session.
        let status = unsafe { sys::ef_session_set_ctrl_skip(self.raw, enabled as i32) };
        ffi::check(status)
    }

    pub fn skip_active(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_skip_active(raw, out) })
    }

    pub fn skip_effective(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_skip_effective(raw, out) })
    }

    pub fn script_restrictions(&self) -> Result<ScriptRestrictions, Error> {
        let mut dto: sys::ef_script_restrictions = unsafe { std::mem::zeroed() };
        // SAFETY: self.raw is live and dto is a writable local.
        let status = unsafe { sys::ef_session_script_restrictions(self.raw, &mut dto) };
        ffi::check(status)?;
        Ok(ScriptRestrictions {
            auto_message: dto.auto_message,
            cannot_click: dto.cannot_click,
            cannot_skip: dto.cannot_skip,
            option_off: dto.option_off,
        })
    }

    pub fn options_enabled(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_options_enabled(raw, out) })
    }

    pub fn draw_message(&self) -> Result<DrawMessage, Error> {
        let raw = self.raw;
        let value = i32_out(|out| unsafe { sys::ef_session_draw_message(raw, out) })?;
        Ok(DrawMessage::from_i32(value).unwrap_or(DrawMessage::None))
    }

    pub fn settings_text_rate(&self, index: i32, automatic: bool) -> Result<u32, Error> {
        let raw = self.raw;
        u32_out(|out| unsafe {
            sys::ef_session_settings_text_rate(raw, index, automatic as i32, out)
        })
    }

    pub fn settings_auto_speed(&self) -> Result<i32, Error> {
        let raw = self.raw;
        i32_out(|out| unsafe { sys::ef_session_settings_auto_speed(raw, out) })
    }

    pub fn append_prefix(&self) -> Result<Vec<u8>, Error> {
        let raw = self.raw;
        bytes_out(|out| unsafe { sys::ef_session_append_prefix(raw, out) })
    }

    /* ---------------------------------------------------------------- */
    /* Surfaces, message planes, screen frames, layers and statistics    */
    /* ---------------------------------------------------------------- */

    /// Copies the selected surface into an owned RGB8 buffer.
    pub fn copy_surface(&mut self, kind: SurfaceKind) -> Result<Surface, Error> {
        let raw = self.raw;
        surface_from(|out| unsafe { sys::ef_session_copy_surface(raw, kind.as_i32(), out) })
    }

    /// Borrows the selected surface. The returned slice is tied to `&mut self`
    /// by the borrow checker and stays valid until the next mutating session
    /// call (the C++ facade's stated contract).
    pub fn borrow_surface(&mut self, kind: SurfaceKind) -> Result<SurfaceView<'_>, Error> {
        let mut rgb: *const u8 = ptr::null();
        let mut width = 0u32;
        let mut height = 0u32;
        // SAFETY: self.raw is live and all out parameters are writable locals.
        let status = unsafe {
            sys::ef_session_borrow_surface(
                self.raw,
                kind.as_i32(),
                &mut rgb,
                &mut width,
                &mut height,
            )
        };
        ffi::check(status)?;
        if width == 0 || height == 0 || rgb.is_null() {
            return Ok(SurfaceView {
                width,
                height,
                rgb: &[],
            });
        }
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(3))
            .ok_or_else(|| Error::unknown("surface dimensions overflow byte length"))?;
        // SAFETY: per the facade contract rgb points to width*height*3 bytes
        // that remain valid until the next mutating session call, and the
        // borrow of self prevents any such call while the view is alive.
        let slice = unsafe { std::slice::from_raw_parts(rgb, len) };
        Ok(SurfaceView {
            width,
            height,
            rgb: slice,
        })
    }

    pub fn set_message_plane(&mut self, plane: &MessagePlane) -> Result<(), Error> {
        // SAFETY: self.raw and plane.raw are live handles.
        let status = unsafe { sys::ef_session_set_message_plane(self.raw, plane.raw) };
        ffi::check(status)
    }

    pub fn clear_message_plane(&mut self) {
        // SAFETY: self.raw is live; the facade clear is noexcept.
        unsafe { sys::ef_session_clear_message_plane(self.raw) };
    }

    pub fn needs_message_plane(&self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_needs_message_plane(raw, out) })
    }

    pub fn expected_plane_key(&self) -> Result<[i32; 6], Error> {
        let mut key = [0i32; 6];
        // SAFETY: self.raw is live and key has exactly six writable elements.
        let status = unsafe { sys::ef_session_expected_plane_key(self.raw, key.as_mut_ptr()) };
        ffi::check(status)?;
        Ok(key)
    }

    pub fn after_present(&mut self) -> Result<(), Error> {
        // SAFETY: self.raw is a live session.
        let status = unsafe { sys::ef_session_after_present(self.raw) };
        ffi::check(status)
    }

    pub fn screen_layer_active(&mut self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_screen_layer_active(raw, out) })
    }

    pub fn story_draws_screen_layer(&mut self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_story_draws_screen_layer(raw, out) })
    }

    pub fn screen_layer_revision(&mut self) -> Result<u64, Error> {
        let raw = self.raw;
        u64_out(|out| unsafe { sys::ef_session_screen_layer_revision(raw, out) })
    }

    pub fn capture_screen_layer(&mut self, enable: bool) -> Result<(), Error> {
        // SAFETY: self.raw is a live session.
        let status = unsafe { sys::ef_session_capture_screen_layer(self.raw, enable as i32) };
        ffi::check(status)
    }

    /// Takes the pending screen layer frame, if any.
    pub fn take_screen_frame(&mut self) -> Option<ScreenFrame> {
        self.try_take_screen_frame().ok().flatten()
    }

    /// Fallible variant of [`Session::take_screen_frame`].
    pub fn try_take_screen_frame(&mut self) -> Result<Option<ScreenFrame>, Error> {
        let mut raw: *mut sys::ef_screen_frame = ptr::null_mut();
        // SAFETY: self.raw is live and raw points to a writable local.
        let status = unsafe { sys::ef_session_take_screen_frame(self.raw, &mut raw) };
        ffi::check(status)?;
        if raw.is_null() {
            Ok(None)
        } else {
            Ok(Some(ScreenFrame { raw }))
        }
    }

    /// Adopts a previously captured RGB8 frame (`width * height * 3` bytes).
    pub fn commit_screen_capture(
        &mut self,
        width: u32,
        height: u32,
        rgb: &[u8],
    ) -> Result<(), Error> {
        // SAFETY: self.raw is live; rgb is non-null even when empty and the
        // facade validates the expected byte length before reading.
        let status = unsafe {
            sys::ef_session_commit_screen_capture(
                self.raw,
                width,
                height,
                rgb.as_ptr(),
                rgb.len(),
            )
        };
        ffi::check(status)
    }

    /// Snapshot of all 32 layer slots (enabled flag included).
    pub fn layers(&mut self) -> Result<Vec<LayerInfo>, Error> {
        let mut dto = LayerListDto::zeroed();
        // SAFETY: self.raw is live; dto is owned by the guard and released
        // through ef_layer_list_free.
        let status = unsafe { sys::ef_session_layers(self.raw, &mut dto.0) };
        ffi::check(status)?;
        let list = &dto.0;
        if list.items.is_null() || list.count == 0 {
            return Ok(Vec::new());
        }
        // SAFETY: on success items points to count ef_layer_info values whose
        // byte spans are owned by the DTO; copy before the guard drops.
        let items = unsafe { std::slice::from_raw_parts(list.items, list.count as usize) };
        let mut layers = Vec::with_capacity(items.len());
        for item in items {
            let texture = if item.texture.has_texture != 0 {
                // SAFETY: texture spans belong to the DTO and are copied now.
                let (name, source) = unsafe {
                    (
                        copy_borrowed_bytes(&item.texture.name),
                        copy_borrowed_bytes(&item.texture.source),
                    )
                };
                Some(LayerTexture {
                    name,
                    source,
                    canvas: [item.texture.canvas_width, item.texture.canvas_height],
                    content: [
                        item.texture.content_x,
                        item.texture.content_y,
                        item.texture.content_width,
                        item.texture.content_height,
                    ],
                })
            } else {
                None
            };
            layers.push(LayerInfo {
                slot: item.slot,
                effect: item.effect,
                tick: item.tick,
                enabled: item.enabled != 0,
                from: [
                    item.from_x,
                    item.from_y,
                    item.from_width,
                    item.from_height,
                ],
                texture,
            });
        }
        Ok(layers)
    }

    pub fn stats(&mut self) -> Result<SessionStats, Error> {
        let mut dto: sys::ef_session_stats = unsafe { std::mem::zeroed() };
        // SAFETY: self.raw is live and dto is a writable local.
        let status = unsafe { sys::ef_session_get_stats(self.raw, &mut dto) };
        ffi::check(status)?;
        Ok(SessionStats {
            cache_hits: dto.cache_hits,
            decodes: dto.decodes,
            evictions: dto.evictions,
            cached_bytes: dto.cached_bytes,
            packed_reads: dto.packed_reads,
            loose_reads: dto.loose_reads,
            draws: dto.draws,
            overlaps: dto.overlaps,
            choices: dto.choices,
            file_transfers: dto.file_transfers,
            audio_events: dto.audio_events,
            cg_unlocks: dto.cg_unlocks,
        })
    }

    /* ---------------------------------------------------------------- */
    /* Places, warnings, variables and notices                           */
    /* ---------------------------------------------------------------- */

    /// Returns 0 hidden, 1 disabled, 2 selectable for each place.
    pub fn places(&self) -> Result<Vec<i32>, Error> {
        let raw = self.raw;
        int_array_from(|out| unsafe { sys::ef_session_places(raw, out) })
    }

    pub fn place_characters(&self) -> Result<Vec<i32>, Error> {
        let raw = self.raw;
        int_array_from(|out| unsafe { sys::ef_session_place_characters(raw, out) })
    }

    pub fn place_mode(&self) -> Result<i32, Error> {
        let raw = self.raw;
        i32_out(|out| unsafe { sys::ef_session_place_mode(raw, out) })
    }

    pub fn warnings(&self) -> Result<Vec<Vec<u8>>, Error> {
        let raw = self.raw;
        bytes_array_from(|out| unsafe { sys::ef_session_warnings(raw, out) })
    }

    pub fn variable(&self, index: u32) -> Result<i32, Error> {
        let raw = self.raw;
        i32_out(|out| unsafe { sys::ef_session_variable(raw, index, out) })
    }

    pub fn named_variable(
        &self,
        name: &[u8],
        prefer_story: bool,
        fallback: i32,
    ) -> Result<i32, Error> {
        let raw = self.raw;
        i32_out(|out| unsafe {
            sys::ef_session_named_variable(
                raw,
                name.as_ptr() as *const std::ffi::c_char,
                name.len(),
                prefer_story as i32,
                fallback,
                out,
            )
        })
    }

    pub fn set_story_variable(&mut self, name: &[u8], value: i32) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe {
            sys::ef_session_set_story_variable(
                raw,
                name.as_ptr() as *const std::ffi::c_char,
                name.len(),
                value,
                out,
            )
        })
    }

    pub fn script_random_state(&self) -> Result<u32, Error> {
        let raw = self.raw;
        u32_out(|out| unsafe { sys::ef_session_script_random_state(raw, out) })
    }

    pub fn set_script_random_state(&mut self, state: u32) -> Result<(), Error> {
        // SAFETY: self.raw is a live session.
        let status = unsafe { sys::ef_session_set_script_random_state(self.raw, state) };
        ffi::check(status)
    }

    pub fn take_system_save_request(&mut self) -> Result<bool, Error> {
        let raw = self.raw;
        bool_out(|out| unsafe { sys::ef_session_take_system_save_request(raw, out) })
    }

    pub fn take_notice(&mut self) -> Result<u32, Error> {
        let raw = self.raw;
        u32_out(|out| unsafe { sys::ef_session_take_notice(raw, out) })
    }
}

fn int_array_from(
    call: impl FnOnce(*mut sys::ef_int_array) -> sys::ef_status,
) -> Result<Vec<i32>, Error> {
    let mut dto = IntArrayDto::zeroed();
    let status = call(&mut dto.0);
    ffi::check(status)?;
    // SAFETY: items/count belong to dto and are copied before the guard drops.
    Ok(unsafe { copied_i32_array(dto.0.items, dto.0.count) })
}

fn bytes_array_from(
    call: impl FnOnce(*mut sys::ef_bytes_array) -> sys::ef_status,
) -> Result<Vec<Vec<u8>>, Error> {
    let mut dto = BytesArrayDto::zeroed();
    let status = call(&mut dto.0);
    ffi::check(status)?;
    // SAFETY: items/count belong to dto and are copied before the guard drops.
    Ok(unsafe { copied_bytes_array(dto.0.items, dto.0.count) })
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: self.raw is owned by this Session and released exactly once;
        // `_callbacks` is still alive here because fields drop after this
        // method returns.
        unsafe { sys::ef_session_destroy(self.raw) };
        self.raw = ptr::null_mut();
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session").field("raw", &self.raw).finish()
    }
}
