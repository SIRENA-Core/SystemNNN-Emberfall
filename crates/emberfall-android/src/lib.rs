//! Android `libsystemnnn.so` cdylib.
//!
//! Phase 0 exported two thin JNI shims used by `platform/ffi/smoke` to prove
//! the Rust cdylib -> C++ static library -> static C++ runtime link chain works
//! on arm64-v8a (D11 go/no-go gate).
//!
//! Phase 2a adds the full set of Java-declared
//! `Java_com_tyranor_runtime_systemnnn_*` JNI symbols as generated thin
//! trampolines (`legacy_trampolines.rs`) that forward unchanged to the legacy
//! C++ JNI implementation compiled with `EF_LEGACY_JNI` (`ef_legacy_*`).
//! Presentation still goes through the legacy C++ software path.
//! All panics are caught at the JNI boundary.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use emberfall::Runtime;
use jni::objects::{JClass, JString};
use jni::{EnvUnowned, Outcome};

pub mod legacy_trampolines;

/// Returned when a panic or JNI string conversion failure is caught.
const FAILURE: i32 = -1;

#[no_mangle]
pub extern "system" fn Java_com_emberfall_smoke_Smoke_nativeAbiVersion<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> i32 {
    catch_unwind(|| emberfall::abi_version() as i32).unwrap_or(FAILURE)
}

#[no_mangle]
pub extern "system" fn Java_com_emberfall_smoke_Smoke_nativeRuntimeProbe<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    path: JString<'local>,
) -> i32 {
    catch_unwind(AssertUnwindSafe(move || {
        let outcome = env.with_env(|env| -> jni::errors::Result<i32> {
            let path: String = path.try_to_string(env)?;
            let runtime = match Runtime::create(Path::new(&path)) {
                Ok(runtime) => runtime,
                Err(error) => return Ok(error.code() as i32),
            };
            match runtime.fork() {
                Ok(forked) => drop(forked),
                Err(error) => return Ok(error.code() as i32),
            }
            drop(runtime);
            Ok(0)
        });

        match outcome.into_outcome() {
            Outcome::Ok(code) => code,
            // String conversion error or panic: report a non-zero code so the
            // Java smoke activity shows the failure without crossing FFI.
            _ => FAILURE,
        }
    }))
    .unwrap_or(FAILURE)
}
