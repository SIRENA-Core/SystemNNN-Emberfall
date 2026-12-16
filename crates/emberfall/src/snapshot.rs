//! Session snapshots and PC save helpers.

use std::ffi::c_void;
use std::path::Path;
use std::ptr;

use nnn_sys as sys;

use crate::ffi::{self, copy_borrowed_bytes, PcSavePreviewDto};
use crate::session::Session;
use crate::state::FrameState;
use crate::{path_to_cstring, Error};

fn verify_args<'a>(
    holder: &mut Option<&'a mut (dyn FnMut(&FrameState) -> bool + 'a)>,
) -> (sys::ef_snapshot_verify_cb, *mut c_void) {
    match holder {
        Some(callback) => {
            // `callback` is a thin reference to the fat trait-object pointer;
            // that local stays alive for the duration of the facade call.
            let ptr: *mut &'a mut (dyn FnMut(&FrameState) -> bool + 'a) = callback;
            (Some(verify_trampoline), ptr as *mut c_void)
        }
        None => (None, ptr::null_mut()),
    }
}

unsafe fn invoke_verify<'a>(user: *mut c_void, state: &FrameState) -> bool {
    let callback = &mut *(user as *mut &'a mut (dyn FnMut(&FrameState) -> bool + 'a));
    (*callback)(state)
}

/// Trampoline for `ef_snapshot_verify_cb`. Deep-copies the borrowed DTO into an
/// owned [`FrameState`] (without taking ownership of its chart handle), calls
/// the Rust closure and converts panics into a failed verification (0).
unsafe extern "C" fn verify_trampoline(
    user: *mut c_void,
    state: *const sys::ef_frame_state,
) -> i32 {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> bool {
        if user.is_null() || state.is_null() {
            return false;
        }
        // SAFETY: the facade borrows the DTO for the duration of this callback;
        // the owned copy does not free the chart handle.
        let owned = FrameState::from_borrowed(state);
        invoke_verify(user, &owned)
    }));
    match outcome {
        Ok(true) => 1,
        _ => 0,
    }
}

/// PC save layout diagnostics (`ef_pc_save_layout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PcSaveLayout {
    pub render_layers: u32,
    pub layer_limit: u32,
    pub layer_records: u32,
    pub message_width: u64,
    pub loaded_message_width: u64,
    /// 0 = GameFiles, 2 = Executable.
    pub source: i32,
}

/// Read-only PC save preview (`ef_pc_save_preview`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PcSavePreview {
    pub time: [i32; 7],
    pub artwork: i32,
    pub width: i32,
    pub height: i32,
    pub summary: Vec<u8>,
    pub pixels: Vec<u32>,
    pub vars: Vec<i32>,
}

impl Session {
    /// Serializes the current session (including the audio payload).
    pub fn snapshot(&mut self) -> Result<Vec<u8>, Error> {
        let raw = self.raw;
        ffi::bytes_out(|out| unsafe { sys::ef_session_snapshot(raw, out) })
    }

    /// Parses and validates a snapshot without loading game assets. The
    /// optional callback receives a deep copy of the restored frame state.
    pub fn inspect_snapshot(
        data: &[u8],
        verify: Option<&mut dyn FnMut(&FrameState) -> bool>,
    ) -> Result<(), Error> {
        let mut holder = verify;
        let (callback, user) = verify_args(&mut holder);
        // SAFETY: data stays alive for the call and is non-null even when
        // empty; callback/user borrow the local holder while it is alive.
        let status = unsafe {
            sys::ef_session_inspect_snapshot(data.as_ptr(), data.len(), callback, user)
        };
        ffi::check(status)
    }

    /// Restores a snapshot produced by [`Session::snapshot`].
    pub fn restore_snapshot(
        &mut self,
        data: &[u8],
        verify: Option<&mut dyn FnMut(&FrameState) -> bool>,
        keep_music_position: bool,
        migrate_legacy_system_variables: bool,
        restart_music: bool,
    ) -> Result<(), Error> {
        let mut holder = verify;
        let (callback, user) = verify_args(&mut holder);
        // SAFETY: self.raw is live; data and the local holder stay alive for
        // the duration of the call.
        let status = unsafe {
            sys::ef_session_restore_snapshot(
                self.raw,
                data.as_ptr(),
                data.len(),
                callback,
                user,
                keep_music_position as i32,
                migrate_legacy_system_variables as i32,
                restart_music as i32,
            )
        };
        ffi::check(status)
    }

    /// Imports a PC save (staged owner; commits only a fully validated slot).
    pub fn restore_pc_save(&mut self, bytes: &[u8]) -> Result<(), Error> {
        // SAFETY: self.raw is live and bytes stays alive for the call.
        let status = unsafe {
            sys::ef_session_restore_pc_save(self.raw, bytes.as_ptr(), bytes.len())
        };
        ffi::check(status)
    }

    /// Loads a PC save candidate into a fresh story session; `previous` is an
    /// optional backlog source from another session for the same game.
    pub fn load_pc_save_candidate(
        &mut self,
        bytes: &[u8],
        previous: Option<&Session>,
    ) -> Result<(), Error> {
        let previous_raw = previous
            .map(|session| session.raw as *const sys::ef_session)
            .unwrap_or(ptr::null());
        // SAFETY: self.raw and previous_raw are live session handles and
        // bytes stays alive for the call.
        let status = unsafe {
            sys::ef_session_load_pc_save_candidate(
                self.raw,
                bytes.as_ptr(),
                bytes.len(),
                previous_raw,
            )
        };
        ffi::check(status)
    }

    /// Exports a PC save with an optional RGB thumbnail (`pixels` as native
    /// `0xAARRGGBB` words). An empty `pixels` slice passes NULL.
    pub fn export_pc_save(
        &mut self,
        pixels: &[u32],
        width: i32,
        height: i32,
    ) -> Result<Vec<u8>, Error> {
        let raw = self.raw;
        let count = u32::try_from(pixels.len())
            .map_err(|_| Error::invalid_argument("too many thumbnail pixels"))?;
        let ptr = if pixels.is_empty() {
            ptr::null()
        } else {
            pixels.as_ptr()
        };
        // SAFETY: raw is live; ptr is null exactly when count == 0 and
        // otherwise points to count readable u32 values.
        ffi::bytes_out(|out| unsafe {
            sys::ef_session_export_pc_save(raw, ptr, count, width, height, out)
        })
    }

    /// Exports a PC save using the most recently presented frame state.
    pub fn export_presented_pc_save(&mut self) -> Result<Vec<u8>, Error> {
        let raw = self.raw;
        ffi::bytes_out(|out| unsafe { sys::ef_session_export_presented_pc_save(raw, out) })
    }

    /// Returns the current save-slot artwork number.
    pub fn save_slot_art(&self) -> Result<i32, Error> {
        let raw = self.raw;
        ffi::i32_out(|out| unsafe { sys::ef_session_save_slot_art(raw, out) })
    }

    /// Returns PC save layout diagnostics for this session.
    pub fn pc_save_layout(&self) -> Result<PcSaveLayout, Error> {
        let mut raw: sys::ef_pc_save_layout = unsafe { std::mem::zeroed() };
        // SAFETY: self.raw is live and raw is a writable local.
        let status = unsafe { sys::ef_session_pc_save_layout(self.raw, &mut raw) };
        ffi::check(status)?;
        Ok(PcSaveLayout {
            render_layers: raw.render_layers,
            layer_limit: raw.layer_limit,
            layer_records: raw.layer_records,
            message_width: raw.message_width,
            loaded_message_width: raw.loaded_message_width,
            source: raw.source,
        })
    }

    /// Inspects a PC save without creating a session. `picture_budget` limits
    /// the number of thumbnail pixels copied into the preview.
    pub fn inspect_pc_save(data: &[u8], picture_budget: usize) -> Result<PcSavePreview, Error> {
        let mut dto = PcSavePreviewDto::zeroed();
        // SAFETY: data stays alive for the call; dto is owned by the guard and
        // released through ef_pc_save_preview_free.
        let status = unsafe {
            sys::ef_session_inspect_pc_save(
                data.as_ptr(),
                data.len(),
                picture_budget,
                &mut dto.0,
            )
        };
        ffi::check(status)?;
        let raw = &dto.0;
        // SAFETY: pixels/vars/summary are owned by dto and copied before Drop.
        let (pixels, vars, summary) = unsafe {
            let pixels = if raw.pixels.is_null() || raw.pixel_count == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(raw.pixels, raw.pixel_count as usize).to_vec()
            };
            let vars = if raw.vars.is_null() || raw.var_count == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(raw.vars, raw.var_count as usize).to_vec()
            };
            let summary = copy_borrowed_bytes(&raw.summary);
            (pixels, vars, summary)
        };
        Ok(PcSavePreview {
            time: raw.time,
            artwork: raw.artwork,
            width: raw.width,
            height: raw.height,
            summary,
            pixels,
            vars,
        })
    }

    /// Returns `[game-file default version, EXE version]` for `root`.
    pub fn pc_save_versions(
        root: &Path,
        analyze_executable: bool,
    ) -> Result<[i32; 2], Error> {
        let c_root = path_to_cstring(root)?;
        let mut out = [0i32; 2];
        // SAFETY: c_root is NUL-terminated and out has room for two int32 values.
        let status = unsafe {
            sys::ef_pc_save_versions(c_root.as_ptr(), analyze_executable as i32, out.as_mut_ptr())
        };
        ffi::check(status)?;
        Ok(out)
    }

    /// Returns `[resolved archive version, trial flag]` for `root`.
    pub fn pc_save_format(
        root: &Path,
        analyze_executable: bool,
    ) -> Result<[i32; 2], Error> {
        let c_root = path_to_cstring(root)?;
        let mut out = [0i32; 2];
        // SAFETY: c_root is NUL-terminated and out has room for two int32 values.
        let status = unsafe {
            sys::ef_pc_save_format(c_root.as_ptr(), analyze_executable as i32, out.as_mut_ptr())
        };
        ffi::check(status)?;
        Ok(out)
    }
}
