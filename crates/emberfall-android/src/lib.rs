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
//! Story frames use the wgpu compositor with a software fallback.
//! All panics are caught at the JNI boundary.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use emberfall::Runtime;
use jni::objects::{JClass, JString};
use jni::{EnvUnowned, Outcome};

pub mod legacy_trampolines;

/// C ABI exports of the `emberfall-gpu` wgpu presenter (Phase 2b).
///
/// rustc's cdylib export list only covers `#[no_mangle]` symbols defined in
/// the root crate; symbols in dependency rlibs are linked but kept local.
/// These thin root-crate wrappers are what `gpu_present.hpp` calls, and each
/// forwards to the implementation in `emberfall-gpu` (which also runs
/// `catch_unwind` and returns 0 on any error so C++ falls back to software).
#[cfg(target_os = "android")]
#[no_mangle]
pub unsafe extern "C" fn ef_android_wgpu_present(
    window: *mut std::ffi::c_void,
    rgb: *const u8,
    width: u32,
    height: u32,
) -> i32 {
    unsafe { emberfall_gpu::present_frame_ffi(window, rgb, width, height) }
}

/// Adapter selected for successful wgpu submissions (2 Vulkan, 3 GLES, 4 other).
/// This does not change the existing 1/0 result of any present entry point.
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "C" fn ef_android_wgpu_backend() -> i32 {
    emberfall_gpu::adapter_backend_ffi()
}

/// Phase 3 story composition export: `scene ⊕ plane` offscreen clean texture
/// plus `clean ⊕ floating` display to the swap chain. Returns 1 on success,
/// 0 when C++ must fall back to its software path.
#[cfg(target_os = "android")]
#[no_mangle]
pub unsafe extern "C" fn ef_android_wgpu_present_story(
    window: *mut std::ffi::c_void,
    width: u32,
    height: u32,
    scene_rgb: *const u8,
    plane_rgba: *const u8,
    has_plane: u32,
    floating_rgba: *const u8,
    plane_revision: u64,
) -> i32 {
    unsafe {
        emberfall_gpu::present_story_ffi(
            window,
            width,
            height,
            scene_rgb,
            plane_rgba,
            has_plane,
            floating_rgba,
            plane_revision,
        )
    }
}

/// Phase 4 GPU layer ops export: composes `scene = ops(black)` into a scene
/// texture, then `clean = scene ⊕ plane` and `display = clean ⊕ floating`.
/// `ops` points to `op_count` `ef_render_layer_op` records (layout checked in
/// `emberfall-gpu::layer_compose`). Returns 1 on success, 0 on fallback.
#[cfg(target_os = "android")]
#[no_mangle]
pub unsafe extern "C" fn ef_android_wgpu_present_story_ops_v2(
    window: *mut std::ffi::c_void,
    width: u32,
    height: u32,
    ops: *const emberfall_gpu::EfRenderLayerOp,
    op_count: u32,
    plane_rgba: *const u8,
    has_plane: u32,
    floating_rgba: *const u8,
    plane_revision: u64,
) -> i32 {
    unsafe {
        emberfall_gpu::present_story_ops_ffi(
            window,
            width,
            height,
            ops,
            op_count,
            plane_rgba,
            has_plane,
            floating_rgba,
            plane_revision,
        )
    }
}

/// Compatibility entry point for Android hosts built with the original
/// LP64 128-byte operation. ABI 2 uses a separate symbol and only appends fields.
///
/// # Safety
/// The GPU presenter requires a live window and valid pixel buffers. Each
/// operation must be a readable ABI 1 record with its original texture lifetime.
#[cfg(target_os = "android")]
#[no_mangle]
pub unsafe extern "C" fn ef_android_wgpu_present_story_ops(
    window: *mut std::ffi::c_void,
    width: u32,
    height: u32,
    ops: *const u8,
    op_count: u32,
    plane_rgba: *const u8,
    has_plane: u32,
    floating_rgba: *const u8,
    plane_revision: u64,
) -> i32 {
    use emberfall_gpu::EfRenderLayerOp;
    const LEGACY_SIZE: usize = std::mem::offset_of!(EfRenderLayerOp, wipe_data);
    if op_count > 65536 || (op_count != 0 && ops.is_null()) {
        return 0;
    }
    let mut expanded = Vec::new();
    if expanded.try_reserve_exact(op_count as usize).is_err() {
        return 0;
    }
    for i in 0..op_count as usize {
        let mut op = EfRenderLayerOp::default();
        // SAFETY: the old record is precisely the common prefix (including
        // alignment padding), and the new tail remains zero-initialised.
        unsafe {
            std::ptr::copy_nonoverlapping(
                ops.add(i * LEGACY_SIZE),
                std::ptr::addr_of_mut!(op).cast::<u8>(),
                LEGACY_SIZE,
            );
        }
        if !(1..=4).contains(&op.kind) {
            return 0;
        }
        expanded.push(op);
    }
    unsafe {
        ef_android_wgpu_present_story_ops_v2(
            window, width, height, expanded.as_ptr(), op_count,
            plane_rgba, has_plane, floating_rgba, plane_revision,
        )
    }
}

/// Copies the clean texture of the last story GPU frame back as RGB8. Returns
/// 1 on success; with valid clean state but insufficient capacity returns 0
/// and still reports `out_width`/`out_height`.
#[cfg(target_os = "android")]
#[no_mangle]
pub unsafe extern "C" fn ef_android_gpu_readback_clean(
    out_rgb: *mut u8,
    len: u64,
    out_width: *mut u32,
    out_height: *mut u32,
) -> i32 {
    unsafe {
        emberfall_gpu::readback_clean_ffi(out_rgb, len as usize, out_width, out_height)
    }
}

/// Drops the wgpu Surface bound to `window`; called by C++ before releasing
/// the `ANativeWindow` reference.
#[cfg(target_os = "android")]
#[no_mangle]
pub unsafe extern "C" fn ef_android_wgpu_release(window: *mut std::ffi::c_void) {
    unsafe { emberfall_gpu::release_surface_ffi(window) }
}

/// Returned when a panic or JNI string conversion failure is caught.
const FAILURE: i32 = -1;

/// `JNI_VERSION_1_6`; `JNI_OnLoad` must return a valid JNI version on every
/// path, otherwise `System.loadLibrary("systemnnn")` fails.
const JNI_VERSION_1_6: jni::sys::jint = 0x0001_0006;

/// JNI library entry point (the legacy C++ sources do not define one).
/// Keeps the `emberfall-gpu` C ABI exports (`ef_android_wgpu_present` /
/// `ef_android_wgpu_present_story` / `ef_android_wgpu_present_story_ops` /
/// `ef_android_gpu_readback_clean` / `ef_android_wgpu_release`) referenced
/// from the cdylib root so section GC and symbol pruning retain them. GPU
/// initialization stays lazy (first presented frame), never in `JNI_OnLoad`.
/// Panics are caught and still return a valid JNI version.
#[no_mangle]
pub extern "system" fn JNI_OnLoad(
    _vm: *mut std::ffi::c_void,
    _reserved: *mut std::ffi::c_void,
) -> jni::sys::jint {
    let _ = catch_unwind(|| emberfall_gpu::link_anchor());
    JNI_VERSION_1_6
}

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
