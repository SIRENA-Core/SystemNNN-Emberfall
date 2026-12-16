//! Opaque native `RuntimeContext` handle and parameter access.

use std::fmt;
use std::path::Path;
use std::ptr;

use nnn_sys as sys;

use crate::ffi::{self, ParamArrayDto};
use crate::{path_to_cstring, Error};

/// Opaque native `RuntimeContext` handle.
///
/// The handle is owned by the creating thread unless the caller serializes
/// access; it is therefore intentionally neither `Send` nor `Sync`.
/// `RuntimeContext` guards its parameter state with an internal mutex, so the
/// parameter methods take `&self`.
pub struct Runtime {
    raw: *mut sys::ef_runtime,
}

impl Runtime {
    /// Creates a runtime rooted at `path`.
    ///
    /// The directory may be empty; the native side falls back to built-in
    /// defaults for missing files. The path must be valid UTF-8 and contain no
    /// interior NUL byte.
    pub fn create(path: &Path) -> Result<Self, Error> {
        let c_path = path_to_cstring(path)?;
        let mut raw: *mut sys::ef_runtime = ptr::null_mut();
        // SAFETY: c_path is a valid NUL-terminated string for the duration of
        // the call and raw points to a writable local.
        let status = unsafe { sys::ef_runtime_create(c_path.as_ptr(), &mut raw) };
        if status != sys::EF_STATUS_OK {
            return Err(Error::from_last_error(status));
        }
        if raw.is_null() {
            return Err(Error::unknown("ef_runtime_create returned a null handle"));
        }
        Ok(Self { raw })
    }

    /// Deep-copies the shared context into an independent handle.
    pub fn fork(&self) -> Result<Self, Error> {
        let mut raw: *mut sys::ef_runtime = ptr::null_mut();
        // SAFETY: self.raw is a live handle owned by this Runtime and raw
        // points to a writable local; the source handle stays valid.
        let status = unsafe { sys::ef_runtime_fork(self.raw, &mut raw) };
        if status != sys::EF_STATUS_OK {
            return Err(Error::from_last_error(status));
        }
        if raw.is_null() {
            return Err(Error::unknown("ef_runtime_fork returned a null handle"));
        }
        Ok(Self { raw })
    }

    /// Returns the stored NNNPARAM value for `id`, or `None` for unknown ids.
    pub fn get_parameter(&self, id: u32) -> Option<i32> {
        self.try_get_parameter(id).ok().flatten()
    }

    /// Fallible variant of [`Runtime::get_parameter`].
    pub fn try_get_parameter(&self, id: u32) -> Result<Option<i32>, Error> {
        let mut value = 0i32;
        let mut has_value = 0i32;
        // SAFETY: self.raw is live; both out pointers are writable locals.
        let status = unsafe {
            sys::ef_runtime_get_parameter(self.raw, id, &mut value, &mut has_value)
        };
        ffi::check(status)?;
        Ok((has_value != 0).then_some(value))
    }

    /// Stores `value` for `id`. Unknown ids are rejected (`false`) and leave
    /// the runtime unchanged.
    pub fn set_parameter(&self, id: u32, value: i32) -> bool {
        self.try_set_parameter(id, value).unwrap_or(false)
    }

    /// Fallible variant of [`Runtime::set_parameter`].
    pub fn try_set_parameter(&self, id: u32, value: i32) -> Result<bool, Error> {
        let mut accepted = 0i32;
        // SAFETY: self.raw is live and accepted points to a writable local.
        let status = unsafe {
            sys::ef_runtime_set_parameter(self.raw, id, value, &mut accepted)
        };
        ffi::check(status)?;
        Ok(accepted != 0)
    }

    /// Applies a batch of parameter updates atomically. Any unknown id rejects
    /// the whole batch and returns `false`.
    pub fn update_parameters(&self, updates: &[(u32, i32)]) -> bool {
        self.try_update_parameters(updates).unwrap_or(false)
    }

    /// Fallible variant of [`Runtime::update_parameters`].
    pub fn try_update_parameters(&self, updates: &[(u32, i32)]) -> Result<bool, Error> {
        let count = u32::try_from(updates.len())
            .map_err(|_| Error::invalid_argument("too many parameter updates"))?;
        let items: Vec<sys::ef_param> = updates
            .iter()
            .map(|&(id, value)| sys::ef_param { id, value })
            .collect();
        let ptr = if items.is_empty() {
            ptr::null()
        } else {
            items.as_ptr()
        };
        let mut accepted = 0i32;
        // SAFETY: items (when non-empty) is a contiguous array of count
        // ef_param elements that stays alive for the duration of the call.
        let status = unsafe {
            sys::ef_runtime_update_parameters(self.raw, ptr, count, &mut accepted)
        };
        ffi::check(status)?;
        Ok(accepted != 0)
    }

    /// Returns every known NNNPARAM as `(id, value)` in ascending id order.
    pub fn snapshot_parameters(&self) -> Vec<(u32, i32)> {
        self.try_snapshot_parameters().unwrap_or_default()
    }

    /// Fallible variant of [`Runtime::snapshot_parameters`].
    pub fn try_snapshot_parameters(&self) -> Result<Vec<(u32, i32)>, Error> {
        let mut dto = ParamArrayDto::zeroed();
        // SAFETY: self.raw is live and dto is owned by the guard; the facade
        // fills dto.0 with malloc-allocated items released by ParamArrayDto.
        let status = unsafe { sys::ef_runtime_snapshot_parameters(self.raw, &mut dto.0) };
        ffi::check(status)?;
        let items = &dto.0;
        if items.items.is_null() || items.count == 0 {
            return Ok(Vec::new());
        }
        // SAFETY: on success items.items points to items.count ef_param values.
        let entries = unsafe { std::slice::from_raw_parts(items.items, items.count as usize) };
        Ok(entries.iter().map(|p| (p.id, p.value)).collect())
    }

    /// Borrows the underlying opaque handle.
    pub fn as_raw(&self) -> *mut sys::ef_runtime {
        self.raw
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: self.raw is either a live handle from create/fork or already
        // freed exactly once here; ef_runtime_free accepts NULL as a no-op.
        unsafe { sys::ef_runtime_free(self.raw) };
        self.raw = ptr::null_mut();
    }
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime").field("raw", &self.raw).finish()
    }
}
