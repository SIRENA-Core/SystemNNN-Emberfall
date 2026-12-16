//! Raw FFI bindings to the Emberfall C ABI facade (`platform/ffi/emberfall_c.h`)
//! and the native build glue that compiles/links the C++ core into Rust crates.
//!
//! The bindings are pre-generated and committed in `bindings.rs`; regenerate
//! them with:
//!
//! ```text
//! LIBCLANG_PATH=<path-to-libclang-dir> \
//!   cargo build -p nnn-sys --features regenerate-bindings
//! ```
//!
//! Normal builds only include the checked-in file and do not require libclang.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

include!("bindings.rs");
