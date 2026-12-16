//! Safe Rust wrapper around the Emberfall C ABI facade (`platform/ffi`).
//!
//! Phase 0 exposes ABI/version queries and the opaque runtime handle
//! (`Runtime::create`, `Runtime::fork`, drop-based release).

use std::ffi::{CStr, CString};
use std::fmt;
use std::path::Path;
use std::ptr;

use nnn_sys as sys;

/// Returns the C ABI version advertised by the native facade.
pub fn abi_version() -> u32 {
    // SAFETY: ef_abi_version takes no arguments and has no preconditions.
    unsafe { sys::ef_abi_version() }
}

/// Error returned by an Emberfall facade call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    code: u32,
    message: String,
}

impl Error {
    /// Numeric `ef_status` code (0 is success and never stored in an `Error`).
    pub fn code(&self) -> u32 {
        self.code
    }

    /// Human-readable detail copied from `ef_last_error()` (or a Rust-side
    /// validation message when the call was rejected before reaching C).
    pub fn message(&self) -> &str {
        &self.message
    }

    fn from_last_error(code: sys::ef_status) -> Self {
        // SAFETY: ef_last_error returns a thread-local, facade-owned C string
        // that stays valid until the next facade call on this thread; copy it
        // immediately and never free it.
        let message = unsafe {
            let ptr = sys::ef_last_error();
            if ptr.is_null() {
                String::new()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        };
        Self {
            code: code as u32,
            message,
        }
    }

    fn invalid_argument(message: impl Into<String>) -> Self {
        Self {
            code: sys::EF_STATUS_INVALID_ARGUMENT as u32,
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.message.is_empty() {
            write!(f, "emberfall error (status {})", self.code)
        } else {
            write!(f, "emberfall error (status {}): {}", self.code, self.message)
        }
    }
}

impl std::error::Error for Error {}

/// Opaque native `RuntimeContext` handle.
///
/// The handle is owned by the creating thread unless the caller serializes
/// access; it is therefore intentionally neither `Send` nor `Sync`.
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
            return Err(Error::from_last_error(sys::EF_STATUS_UNKNOWN));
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
            return Err(Error::from_last_error(sys::EF_STATUS_UNKNOWN));
        }
        Ok(Self { raw })
    }

    /// Borrows the underlying opaque handle (for future Phase 1 bindings).
    pub fn as_raw(&self) -> *mut sys::ef_runtime {
        self.raw
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: self.raw is either a live handle from create/fork or already
        // freed exactly once here; ef_runtime_free accepts NULL as a no-op.
        unsafe { sys::ef_runtime_free(self.raw) };
    }
}

impl fmt::Debug for Runtime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runtime").field("raw", &self.raw).finish()
    }
}

fn path_to_cstring(path: &Path) -> Result<CString, Error> {
    let text = path
        .to_str()
        .ok_or_else(|| Error::invalid_argument("path is not valid UTF-8"))?;
    CString::new(text)
        .map_err(|_| Error::invalid_argument("path contains an interior NUL byte"))
}
