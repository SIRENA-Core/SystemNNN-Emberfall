//! Safe Rust wrapper around the Emberfall C ABI facade (`platform/ffi`).
//!
//! Phase 0 exposes ABI/version queries and the opaque runtime handle
//! (`Runtime::create`, `Runtime::fork`, drop-based release). Phase 1 adds the
//! full session API: runtime parameters, session options and callbacks, frame
//! stepping, frame state inspection, surfaces, message planes, screen layer
//! frames, audio, textures, snapshots and PC saves.
//!
//! Safety model:
//!  - All `unsafe` FFI calls are confined to this crate's internal modules.
//!  - Every owned DTO returned by the C ABI is released through its matching
//!    `ef_*_free` entry point, normally through an RAII guard.
//!  - Callback trampolines catch Rust panics so they never unwind across the
//!    C ABI boundary.
//!  - [`Session`] is neither `Send` nor `Sync`; it mirrors the single game
//!    thread ownership contract of the native facade.

mod audio;
mod ffi;
mod input;
mod options;
mod runtime;
mod session;
mod snapshot;
mod state;
mod texture;

use std::ffi::{CStr, CString};
use std::fmt;
use std::path::Path;

use nnn_sys as sys;

pub use audio::{Audio, AudioEvent, AudioSnapshotOptions, AudioStats};
pub use input::Input;
pub use options::{cp932_filename_encoder, AudioSettings, CallbackState, SessionOptions};
pub use runtime::Runtime;
pub use session::{
    LayerInfo, LayerTexture, MessagePlane, MessagePlaneDesc, ScreenFrame, ScreenFrameInfo,
    ScriptRestrictions, Session, SessionStats, Surface, SurfaceView,
};
pub use snapshot::{PcSaveLayout, PcSavePreview};
pub use state::{
    Chart, DialogueState, DrawMessage, EndReason, FrameState, Modal, ModalRow, Selection,
    SurfaceKind, SystemPayload, Wait,
};
pub use texture::{RgbaImage, Texture, TextureDesc};

/// Returns the C ABI version advertised by the native facade.
pub fn abi_version() -> u32 {
    // SAFETY: ef_abi_version takes no arguments and has no preconditions.
    unsafe { sys::ef_abi_version() }
}

/// Returns the native facade version banner (`ef_version_string`).
pub fn version_string() -> String {
    // SAFETY: ef_version_string returns a static NUL-terminated C string owned
    // by the facade; copy it immediately.
    unsafe {
        let ptr = sys::ef_version_string();
        if ptr.is_null() {
            String::new()
        } else {
            CStr::from_ptr(ptr).to_string_lossy().into_owned()
        }
    }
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

    /// Alias for [`Error::code`] that mirrors the C `ef_status` naming.
    pub fn status(&self) -> u32 {
        self.code
    }

    /// Returns `true` when the facade reported `EF_STATUS_NOT_FOUND` (2).
    pub fn is_not_found(&self) -> bool {
        self.code == sys::EF_STATUS_NOT_FOUND as u32
    }

    /// Human-readable detail copied from `ef_last_error()` (or a Rust-side
    /// validation message when the call was rejected before reaching C).
    pub fn message(&self) -> &str {
        &self.message
    }

    pub(crate) fn from_last_error(code: sys::ef_status) -> Self {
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

    pub(crate) fn invalid_argument(message: impl Into<String>) -> Self {
        Self {
            code: sys::EF_STATUS_INVALID_ARGUMENT as u32,
            message: message.into(),
        }
    }

    pub(crate) fn unknown(message: impl Into<String>) -> Self {
        Self {
            code: sys::EF_STATUS_UNKNOWN as u32,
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

/// Converts a filesystem path into a C string accepted by the facade.
pub(crate) fn path_to_cstring(path: &Path) -> Result<CString, Error> {
    let text = path
        .to_str()
        .ok_or_else(|| Error::invalid_argument("path is not valid UTF-8"))?;
    CString::new(text)
        .map_err(|_| Error::invalid_argument("path contains an interior NUL byte"))
}
