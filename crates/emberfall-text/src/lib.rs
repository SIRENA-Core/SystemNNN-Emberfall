//! Desktop text stack for the Phase 6 story player.
//!
//! Two independent pieces:
//!  - [`decode`] ports the Android `SjisTunnelDecoder` / `GameTextDecoder`
//!    semantics: the canonical 58-entry tunnel profile over `sjis_ext.bin`,
//!    the explicit legacy 59 configuration profile, Windows CP932 single-byte
//!    quirks and ordinary CP932 runs via `encoding_rs` (strict: malformed
//!    runs are errors, never U+FFFD substitution).
//!  - [`render`] lays decoded text out with cosmic-text 0.19 + swash and
//!    rasterizes a premultiplied RGBA8 message plane matching the
//!    `emberfall::MessagePlaneDesc` contract (premultiplied pixels, stride =
//!    width * 4, optional floating layer).
//!
//! The renderer intentionally covers the first-version story plane only:
//! dialog window, speaker line, wrapped body text and a numbered option list.
//! Ruby/emphasis/`nextX` offsets/name textures/typewriter pacing are not
//! reproduced yet.

pub mod decode;
pub mod render;

pub use decode::{DecodeError, GameTextDecoder, SjisTunnelDecoder};
pub use render::{MenuPlaneInput, PlaneBuffers, PlaneInput, TextPlaneRenderer};
