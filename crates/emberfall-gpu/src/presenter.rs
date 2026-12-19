//! Android wgpu presenter (Phase 2b full-frame + Phase 3 story composition).
//!
//! The legacy C++ engine composes the frame into an RGB8 `render::Surface`
//! and either hands the whole frame to [`ef_android_wgpu_present`] or, for the
//! single-pass story path, hands the GPU-ready scene base plus the
//! premultiplied message plane / display-only floating plane to
//! [`ef_android_wgpu_present_story`]. On success (return 1) C++ skips the
//! software presentation; on any failure (return 0) C++ falls back to the
//! software path for that frame, so the screen is never left black.
//!
//! Phase 3 story path:
//! - scene RGB8 -> RGBA8 (reusing the Phase 2b conversion/upload);
//! - message / floating planes uploaded as `Rgba8Unorm` textures and cached by
//!   `plane_revision` + dimensions + presence flags (unchanged frames skip the
//!   upload);
//! - clean texture (`Rgba8Unorm`, render attachment + bind + copy source) =
//!   scene ⊕ plane, display = clean ⊕ floating to the swap chain;
//! - the clean texture of the last successfully presented story frame is kept
//!   for `ef_android_gpu_readback_clean` (thumbnail RTT readback).
//!
//! Threading: `createSurface` runs on the Java UI thread, `present` on the
//! game worker thread and `releaseSurface` on the UI thread. C++ serializes
//! window operations through `SurfaceBinding::submit`, and every export here
//! additionally takes a global `Mutex`. The wgpu `Instance`/`Adapter`/
//! `Device`/`Queue` are created lazily on the first presented frame (never in
//! `JNI_OnLoad`), and per-window state (`Surface`, pipeline, source texture,
//! plane cache, clean texture) is dropped in [`ef_android_wgpu_release`]
//! *before* C++ releases the `ANativeWindow`, satisfying the
//! `create_surface_unsafe` safety contract.

use std::ffi::{c_char, c_void};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};

use crate::compose;
use crate::layer_compose::{EfRenderLayerOp, LayerComposeState};
use crate::{rgb8_to_rgba8, MAX_FRAME_DIMENSION};

const LOG_TAG: &[u8] = b"EmberfallGpu\0";
const LOG_INFO: i32 = 4; // ANDROID_LOG_INFO
const LOG_WARN: i32 = 5; // ANDROID_LOG_WARN
const LOG_ERROR: i32 = 6; // ANDROID_LOG_ERROR
const FRAME_LOG_INTERVAL: u64 = 300;

extern "C" {
    fn __android_log_print(
        prio: i32,
        tag: *const c_char,
        fmt: *const c_char,
        ...
    ) -> i32;
}

mod android_log {
    use super::*;

    /// Writes one line to logcat under the `EmberfallGpu` tag. No logging
    /// crate: the format string is always `"%s"` and the message is passed
    /// NUL-terminated, with embedded NULs replaced so CString::new cannot fail.
    pub fn write(prio: i32, message: &str) {
        let sanitized = if message.contains('\0') {
            message.replace('\0', " ")
        } else {
            message.to_owned()
        };
        if let Ok(c_message) = std::ffi::CString::new(sanitized) {
            // SAFETY: tag and fmt are static NUL-terminated literals, and the
            // single vararg matches the `%s` conversion.
            unsafe {
                __android_log_print(
                    prio,
                    super::LOG_TAG.as_ptr().cast(),
                    b"%s\0".as_ptr().cast(),
                    c_message.as_ptr(),
                );
            }
        }
    }
}

/// Immutable device-level state shared by every window/surface.
struct Core {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    max_dimension: u32,
    max_table_bytes: u64,
}

/// All pipelines are graphics-only, but the layer fragment shader reads
/// three textures, one uniform and a read-only storage buffer (wipe table).
/// Never request more than the adapter supports, even for unused limits such
/// as compute workgroups, which some Android GLES drivers report as zero.
fn presenter_limits(
    available: &wgpu::Limits,
    flags: wgpu::DownlevelFlags,
    width: u32,
    height: u32,
) -> Result<wgpu::Limits, String> {
    let limits = wgpu::Limits::default().or_worse_values_from(available);
    if !flags.contains(wgpu::DownlevelFlags::FRAGMENT_STORAGE)
        || limits.max_storage_buffers_in_fragment_stage < 1
        || limits.max_storage_buffers_per_shader_stage < 1
        || limits.max_storage_buffer_binding_size < 4
    {
        return Err("fragment storage buffer unavailable".into());
    }
    if limits.max_bind_groups < 1
        || limits.max_bindings_per_bind_group < 5
        || limits.max_sampled_textures_per_shader_stage < 3
        || limits.max_uniform_buffers_per_shader_stage < 1
        || limits.max_uniform_buffer_binding_size < 128
        || limits.max_buffer_size < 128
        || limits.max_samplers_per_shader_stage < 1
        || limits.max_color_attachments < 1
    {
        return Err("insufficient graphics resources for layer composition".into());
    }
    if width.max(height) > limits.max_texture_dimension_2d {
        return Err(format!("frame {width}x{height} exceeds texture limit"));
    }
    Ok(limits)
}

/// Per-frame RGB8 source texture, rebuilt when the frame size changes.
struct SourceTexture {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

/// Cached message / floating plane textures keyed by revision and geometry.
enum PlaneImageView {
    Owned {
        #[allow(dead_code)]
        texture: wgpu::Texture,
        view: wgpu::TextureView,
    },
    Dummy,
}

impl PlaneImageView {
    fn view<'a>(&'a self, dummy: &'a wgpu::TextureView) -> &'a wgpu::TextureView {
        match self {
            Self::Owned { view, .. } => view,
            Self::Dummy => dummy,
        }
    }
}

struct PlaneCache {
    width: u32,
    height: u32,
    revision: u64,
    has_plane: bool,
    has_floating: bool,
    plane: PlaneImageView,
    floating: PlaneImageView,
}

/// Offscreen clean frame of the story path (`scene ⊕ plane`).
struct CleanTarget {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// State bound to one `ANativeWindow` pointer.
struct WindowSurface {
    window: usize,
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    source: Option<SourceTexture>,
    /// Reused RGB8 -> RGBA8 conversion buffer.
    rgba: Vec<u8>,
    compose_layout: wgpu::BindGroupLayout,
    compose_clean_pipeline: wgpu::RenderPipeline,
    compose_display_pipeline: wgpu::RenderPipeline,
    clean_params: wgpu::Buffer,
    display_params: wgpu::Buffer,
    #[allow(dead_code)]
    dummy_texture: wgpu::Texture,
    dummy_view: wgpu::TextureView,
    clean: Option<CleanTarget>,
    plane: Option<PlaneCache>,
    /// Phase 4: GPU layer op pipelines + cached picture textures + ping-pong
    /// scene targets.
    layer: LayerComposeState,
    /// Set when the last successfully presented frame was a story GPU clean
    /// frame; cleared by any other present attempt, window switch or release.
    clean_valid: bool,
}

struct StoryOutcome {
    plane_uploaded: bool,
    plane_reused: bool,
}

struct StoryOpsOutcome {
    story: StoryOutcome,
    texture_uploads: u32,
    texture_reused: u32,
    op_count: u32,
}

struct Stats {
    frames: u64,
    total_present_ns: u128,
    failures: u64,
    story_gpu: u64,
    legacy: u64,
    plane_uploads: u64,
    plane_reused: u64,
    readbacks: u64,
    scene_gpu: u64,
    scene_legacy: u64,
    layer_ops: u64,
    layer_uploads: u64,
    layer_reused: u64,
}

impl Stats {
    const fn new() -> Self {
        Self {
            frames: 0,
            total_present_ns: 0,
            failures: 0,
            story_gpu: 0,
            legacy: 0,
            plane_uploads: 0,
            plane_reused: 0,
            readbacks: 0,
            scene_gpu: 0,
            scene_legacy: 0,
            layer_ops: 0,
            layer_uploads: 0,
            layer_reused: 0,
        }
    }

    fn record_failure(&mut self, message: &str) {
        self.failures += 1;
        // Rate-limit fallback logging: first five failures, then every 300th.
        if self.failures <= 5 || self.failures % FRAME_LOG_INTERVAL == 0 {
            android_log::write(
                LOG_WARN,
                &format!("{message} (failures={})", self.failures),
            );
        }
    }
}

struct Presenter {
    core: Option<Core>,
    active: Option<WindowSurface>,
    /// ANativeWindow_lock takes ownership on software fallback. Do not try
    /// to attach a GPU surface to that window again before its release.
    software_window: Option<usize>,
    /// Set when GPU initialization failed once: later frames return 0
    /// immediately so C++ stays on the software path without retrying.
    disabled: bool,
    stats: Stats,
}

impl Presenter {
    const fn new() -> Self {
        Self {
            core: None,
            active: None,
            software_window: None,
            disabled: false,
            stats: Stats::new(),
        }
    }

    fn log_stats(&self, last_ns: u128) {
        let Some(active) = self.active.as_ref() else {
            return;
        };
        let stats = &self.stats;
        let frames = stats.frames;
        let average_us = stats.total_present_ns / (frames as u128 * 1_000);
        android_log::write(
            LOG_INFO,
            &format!(
                "present frames={frames} avg_us={average_us} last_us={} extent={}x{} format={:?} failures={} story_gpu={} legacy={} plane_uploads={} plane_reused={} readbacks={} scene_gpu={} scene_legacy={} layer_ops={} layer_uploads={} layer_reused={}",
                last_ns / 1_000,
                active.config.width,
                active.config.height,
                active.config.format,
                stats.failures,
                stats.story_gpu,
                stats.legacy,
                stats.plane_uploads,
                stats.plane_reused,
                stats.readbacks,
                stats.scene_gpu,
                stats.scene_legacy,
                stats.layer_ops,
                stats.layer_uploads,
                stats.layer_reused,
            ),
        );
    }

    /// Lazily creates the device and binds (or rebinds) the per-window state.
    /// Returns false when GPU presentation is unavailable for this frame.
    fn ensure_active(&mut self, window: *mut c_void, width: u32, height: u32) -> bool {
        let window_addr = window as usize;
        if self.disabled || self.software_window == Some(window_addr) {
            return false;
        }
        if self.core.as_ref().is_some_and(|core| width.max(height) > core.max_dimension) {
            self.active = None;
            self.software_window = Some(window_addr);
            self.stats.record_failure("frame exceeds device texture limit");
            return false;
        }

        if self.core.is_none() {
            match Self::init_all(window, width, height) {
                Ok((core, active)) => {
                    self.core = Some(core);
                    self.active = Some(active);
                    true
                }
                Err(error) => {
                    self.disabled = true;
                    android_log::write(
                        LOG_ERROR,
                        &format!(
                            "init failed; GPU presenter disabled, software path remains active: {error}"
                        ),
                    );
                    false
                }
            }
        } else if self.active.as_ref().map(|state| state.window) != Some(window_addr) {
            // Window changed (new Surface/TextureView): drop the old surface
            // state first, then attach to the new ANativeWindow.
            self.active = None;
            let outcome = {
                let core = self.core.as_ref().expect("core initialized");
                create_surface(&core.instance, window)
                    .and_then(|surface| build_window_surface(core, surface, window, width, height))
            };
            match outcome {
                Ok(state) => {
                    self.active = Some(state);
                    true
                }
                Err(error) => {
                    self.software_window = Some(window_addr);
                    self.stats.record_failure(&format!(
                        "surface init failed for window {window_addr:#x}: {error}"
                    ));
                    false
                }
            }
        } else {
            true
        }
    }

    fn present(&mut self, window: *mut c_void, rgb: &[u8], width: u32, height: u32) -> i32 {
        if !self.ensure_active(window, width, height) {
            return 0;
        }

        let started = Instant::now();
        let outcome = {
            let core = self.core.as_ref().expect("core initialized");
            let active = self.active.as_mut().expect("surface initialized");
            // A legacy full-frame present replaces whatever the previous
            // story clean texture held on screen.
            active.clean_valid = false;
            active.present_frame(&core.device, &core.queue, rgb, width, height)
        };
        match outcome {
            Ok(()) => {
                let elapsed_ns = started.elapsed().as_nanos();
                self.stats.frames += 1;
                self.stats.legacy += 1;
                self.stats.total_present_ns += elapsed_ns;
                if self.stats.frames % FRAME_LOG_INTERVAL == 0 {
                    self.log_stats(elapsed_ns);
                }
                1
            }
            Err(error) => {
                // A failed story pass can still use the RGB8 pipeline, but
                // this is the last GPU attempt before C++ locks the window.
                self.active = None;
                self.software_window = Some(window as usize);
                self.stats
                    .record_failure(&format!("present failed: {error}"));
                0
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn present_story(
        &mut self,
        window: *mut c_void,
        scene: &[u8],
        width: u32,
        height: u32,
        plane: Option<&[u8]>,
        has_plane: bool,
        floating: Option<&[u8]>,
        plane_revision: u64,
    ) -> i32 {
        if !self.ensure_active(window, width, height) {
            return 0;
        }

        let started = Instant::now();
        let outcome = {
            let core = self.core.as_ref().expect("core initialized");
            let active = self.active.as_mut().expect("surface initialized");
            active.present_story(
                &core.device,
                &core.queue,
                scene,
                width,
                height,
                plane,
                has_plane,
                floating,
                plane_revision,
            )
        };
        match outcome {
            Ok(info) => {
                let elapsed_ns = started.elapsed().as_nanos();
                self.stats.frames += 1;
                self.stats.story_gpu += 1;
                self.stats.scene_legacy += 1;
                if info.plane_uploaded {
                    self.stats.plane_uploads += 1;
                }
                if info.plane_reused {
                    self.stats.plane_reused += 1;
                }
                self.stats.total_present_ns += elapsed_ns;
                if self.stats.frames % FRAME_LOG_INTERVAL == 0 {
                    self.log_stats(elapsed_ns);
                }
                1
            }
            Err(error) => {
                if let Some(active) = self.active.as_mut() {
                    active.clean_valid = false;
                }
                self.stats
                    .record_failure(&format!("story present failed: {error}"));
                0
            }
        }
    }

    /// Phase 4 story ops path: composes the scene from `ops` on the GPU and
    /// then runs the same plane/floating composition as `present_story`.
    #[allow(clippy::too_many_arguments)]
    fn present_story_ops(
        &mut self,
        window: *mut c_void,
        ops: &[EfRenderLayerOp],
        width: u32,
        height: u32,
        plane: Option<&[u8]>,
        has_plane: bool,
        floating: Option<&[u8]>,
        plane_revision: u64,
    ) -> i32 {
        if !self.ensure_active(window, width, height) {
            return 0;
        }

        let started = Instant::now();
        let outcome = {
            let core = self.core.as_ref().expect("core initialized");
            let active = self.active.as_mut().expect("surface initialized");
            if ops.iter().any(|op| {
                op.texture_width.max(op.texture_height) > core.max_dimension
                    || op.detail_content.width.max(op.detail_content.height) > core.max_dimension as i32
                    || u64::from(op.wipe_len) * 4 > core.max_table_bytes
            }) {
                active.clean_valid = false;
                self.stats.record_failure("layer texture or table exceeds device limit");
                return 0;
            }
            active.present_story_ops(
                &core.device,
                &core.queue,
                ops,
                width,
                height,
                plane,
                has_plane,
                floating,
                plane_revision,
            )
        };
        match outcome {
            Ok(info) => {
                let elapsed_ns = started.elapsed().as_nanos();
                self.stats.frames += 1;
                self.stats.story_gpu += 1;
                self.stats.scene_gpu += 1;
                self.stats.layer_ops += u64::from(info.op_count);
                self.stats.layer_uploads += u64::from(info.texture_uploads);
                self.stats.layer_reused += u64::from(info.texture_reused);
                if info.story.plane_uploaded {
                    self.stats.plane_uploads += 1;
                }
                if info.story.plane_reused {
                    self.stats.plane_reused += 1;
                }
                self.stats.total_present_ns += elapsed_ns;
                if self.stats.frames % FRAME_LOG_INTERVAL == 0 {
                    self.log_stats(elapsed_ns);
                }
                1
            }
            Err(error) => {
                if let Some(active) = self.active.as_mut() {
                    active.clean_valid = false;
                }
                self.stats
                    .record_failure(&format!("story ops present failed: {error}"));
                0
            }
        }
    }

    fn readback_clean(
        &mut self,
        out_rgb: *mut u8,
        len: usize,
        out_width: *mut u32,
        out_height: *mut u32,
    ) -> i32 {
        // SAFETY: out pointers are either null or valid caller output slots.
        unsafe {
            if !out_width.is_null() {
                *out_width = 0;
            }
            if !out_height.is_null() {
                *out_height = 0;
            }
        }
        let result: Result<Vec<u8>, String> = {
            let Some(core) = self.core.as_ref() else {
                return 0;
            };
            let Some(active) = self.active.as_ref() else {
                return 0;
            };
            if !active.clean_valid {
                return 0;
            }
            let Some(clean) = active.clean.as_ref() else {
                return 0;
            };
            let width = clean.width;
            let height = clean.height;
            unsafe {
                if !out_width.is_null() {
                    *out_width = width;
                }
                if !out_height.is_null() {
                    *out_height = height;
                }
            }
            let Some(need) = (width as usize)
                .checked_mul(height as usize)
                .and_then(|pixels| pixels.checked_mul(3))
            else {
                return 0;
            };
            if out_rgb.is_null() || len < need {
                return 0;
            }
            readback_texture_rgb(&core.device, &core.queue, &clean.texture, width, height)
        };
        match result {
            Ok(rgb) => {
                let need = rgb.len();
                // SAFETY: capacity was checked above (len >= width*height*3)
                // and rgb has exactly that length.
                unsafe {
                    std::ptr::copy_nonoverlapping(rgb.as_ptr(), out_rgb, need);
                }
                self.stats.readbacks += 1;
                1
            }
            Err(error) => {
                self.stats
                    .record_failure(&format!("clean readback failed: {error}"));
                0
            }
        }
    }

    fn release(&mut self, window: *mut c_void) {
        let addr = window as usize;
        if self.software_window == Some(addr) {
            self.software_window = None;
        }
        if self
            .active
            .as_ref()
            .is_some_and(|state| state.window == addr)
        {
            // Drop the wgpu Surface and all per-window resources while the
            // ANativeWindow is still alive (C++ releases it right after this).
            let old = self.active.take();
            drop(old);
            android_log::write(
                LOG_INFO,
                &format!(
                    "released window={addr:#x} total_frames={} story_gpu={} legacy={} plane_uploads={} plane_reused={} readbacks={} scene_gpu={} scene_legacy={} layer_ops={} layer_uploads={} layer_reused={}",
                    self.stats.frames,
                    self.stats.story_gpu,
                    self.stats.legacy,
                    self.stats.plane_uploads,
                    self.stats.plane_reused,
                    self.stats.readbacks,
                    self.stats.scene_gpu,
                    self.stats.scene_legacy,
                    self.stats.layer_ops,
                    self.stats.layer_uploads,
                    self.stats.layer_reused,
                ),
            );
        }
    }

    /// First-time GPU initialization: instance -> surface -> adapter ->
    /// device/queue -> per-window resources. Runs on the presenting thread.
    fn init_all(
        window: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<(Core, WindowSurface), String> {
        // A multi-backend Instance can connect both Vulkan and EGL to the
        // same Android buffer queue. Drop the entire failed attempt first.
        let mut failures = Vec::new();
        for backend in [wgpu::Backends::VULKAN, wgpu::Backends::GL] {
            let result = catch_unwind(AssertUnwindSafe(|| {
                Self::init_backend(backend, window, width, height)
            }));
            let error = match result {
                Ok(Ok(initialized)) => return Ok(initialized),
                Ok(Err(error)) => error,
                Err(_) => "backend initialization panicked".into(),
            };
            let message = format!("{backend:?}: {error}");
            android_log::write(LOG_WARN, &message);
            failures.push(message);
        }
        Err(failures.join("; "))
    }

    fn init_backend(
        backend: wgpu::Backends,
        window: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<(Core, WindowSurface), String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backend,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let surface = create_surface(&instance, window)?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            ..Default::default()
        }))
        .map_err(|error| format!("request_adapter: {error}"))?;
        let info = adapter.get_info();
        let required_limits = presenter_limits(
            &adapter.limits(),
            adapter.get_downlevel_capabilities().flags,
            width,
            height,
        )?;
        let max_dimension = required_limits.max_texture_dimension_2d;
        let max_table_bytes = required_limits.max_storage_buffer_binding_size
            .min(required_limits.max_buffer_size);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("emberfall-presenter"),
                required_features: wgpu::Features::empty(),
                required_limits,
                ..Default::default()
            }))
            .map_err(|error| format!("request_device: {error}"))?;
        let core = Core {
            instance,
            adapter,
            device,
            queue,
            max_dimension,
            max_table_bytes,
        };
        let active = build_window_surface(&core, surface, window, width, height)?;
        android_log::write(
            LOG_INFO,
            &format!(
                "adapter=\"{}\" backend={:?} device_type={:?} driver=\"{}\" driver_info=\"{}\" vendor={:#x} device={:#x}",
                info.name, info.backend, info.device_type, info.driver, info.driver_info, info.vendor, info.device
            ),
        );
        let code = match info.backend {
            wgpu::Backend::Vulkan => 2,
            wgpu::Backend::Gl => 3,
            _ => 4,
        };
        ADAPTER_BACKEND.store(code, Ordering::Relaxed);
        Ok((core, active))
    }
}

static STATE: Mutex<Presenter> = Mutex::new(Presenter::new());

// Device-level information only. A window change does not replace the adapter.
// The C++ session samples this after its own successful GPU submission, never
// as a liveness signal or as evidence that a frame used GPU scene composition.
static ADAPTER_BACKEND: AtomicI32 = AtomicI32::new(0);

pub fn adapter_backend_ffi() -> i32 {
    ADAPTER_BACKEND.load(Ordering::Relaxed)
}

fn lock_state() -> std::sync::MutexGuard<'static, Presenter> {
    // Recover the guard after an unwind to detach the surface before
    // returning control to ANativeWindow_lock.
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn disable_after_panic(entry: &str) -> i32 {
    // Even driver teardown must not unwind through the C boundary.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let mut state = lock_state();
        state.disabled = true;
        let active = state.active.take();
        let core = state.core.take();
        android_log::write(LOG_ERROR, &format!("panic in {entry}; GPU presenter disabled"));
        drop(active);
        drop(core);
    }));
    0
}

/// Keeps the presenter entry points linked into the cdylib (called from
/// `JNI_OnLoad` via `emberfall_gpu::link_anchor`).
pub fn anchor() {
    let present: unsafe fn(*mut c_void, *const u8, u32, u32) -> i32 = present_frame_ffi;
    let present_story: unsafe fn(*mut c_void, u32, u32, *const u8, *const u8, u32, *const u8, u64) -> i32 =
        present_story_ffi;
    let present_story_ops: unsafe fn(
        *mut c_void,
        u32,
        u32,
        *const EfRenderLayerOp,
        u32,
        *const u8,
        u32,
        *const u8,
        u64,
    ) -> i32 = present_story_ops_ffi;
    let readback: unsafe fn(*mut u8, usize, *mut u32, *mut u32) -> i32 = readback_clean_ffi;
    let release: unsafe fn(*mut c_void) = release_surface_ffi;
    std::hint::black_box(present);
    std::hint::black_box(present_story);
    std::hint::black_box(present_story_ops);
    std::hint::black_box(readback);
    std::hint::black_box(release);
}

/// Presents one RGB8 frame on the `ANativeWindow` through wgpu.
///
/// Returns 1 when the frame was submitted to the surface (GPU path took the
/// frame), 0 when the caller must fall back to the software path.
///
/// Exported to C by the root crate (`emberfall-android`) as
/// `ef_android_wgpu_present`; the Rust ABI is used here so the `#[no_mangle]`
/// C symbol is defined only once, in the cdylib root crate.
///
/// # Safety
/// `window` must be a live `ANativeWindow*` and `rgb` must point to at least
/// `width * height * 3` readable bytes for the duration of the call.
pub unsafe fn present_frame_ffi(
    window: *mut c_void,
    rgb: *const u8,
    width: u32,
    height: u32,
) -> i32 {
    match catch_unwind(AssertUnwindSafe(|| {
        present_entry(window, rgb, width, height)
    })) {
        Ok(value) => value,
        Err(_) => disable_after_panic("ef_android_wgpu_present"),
    }
}

/// Phase 3 story composition entry: renders `clean = scene ⊕ plane` offscreen
/// and `display = clean ⊕ floating` to the swap chain.
///
/// `scene_rgb` is `width * height * 3` opaque RGB bytes. When `has_plane` is
/// nonzero `plane_rgba` must point to `width * height * 4` premultiplied RGBA
/// bytes. `floating_rgba`, when non-null, points to `width * height * 4`
/// premultiplied RGBA bytes presented on top of the clean frame only.
/// `plane_revision` caches the uploaded plane/floating textures; a different
/// revision, size or presence flag re-uploads them.
///
/// Returns 1 when the frame was submitted, 0 to fall back to the software path.
///
/// # Safety
/// The pointers must be valid for the duration of the call as described above.
#[allow(clippy::too_many_arguments)]
pub unsafe fn present_story_ffi(
    window: *mut c_void,
    width: u32,
    height: u32,
    scene_rgb: *const u8,
    plane_rgba: *const u8,
    has_plane: u32,
    floating_rgba: *const u8,
    plane_revision: u64,
) -> i32 {
    match catch_unwind(AssertUnwindSafe(|| {
        present_story_entry(
            window,
            width,
            height,
            scene_rgb,
            plane_rgba,
            has_plane,
            floating_rgba,
            plane_revision,
        )
    })) {
        Ok(value) => value,
        Err(_) => disable_after_panic("ef_android_wgpu_present_story"),
    }
}

/// Phase 4 GPU layer ops entry: renders `ops` into the scene texture
/// (`scene = ops(black)`), then reuses the Phase 3 pipeline
/// (`clean = scene ⊕ plane`, `display = clean ⊕ floating -> swap chain`).
///
/// `ops` is an array of `op_count` `ef_render_layer_op` commands pointing at
/// straight RGBA8 crop textures that stay valid for the duration of the call.
/// Returns 1 when the frame was submitted, 0 to fall back to the software path.
///
/// # Safety
/// `window` must be a live `ANativeWindow*`; `ops` must point to `op_count`
/// readable structs; picture ops must carry valid `texture_rgba` buffers;
/// plane/floating pointers follow the same contract as `present_story_ffi`.
#[allow(clippy::too_many_arguments)]
pub unsafe fn present_story_ops_ffi(
    window: *mut c_void,
    width: u32,
    height: u32,
    ops: *const EfRenderLayerOp,
    op_count: u32,
    plane_rgba: *const u8,
    has_plane: u32,
    floating_rgba: *const u8,
    plane_revision: u64,
) -> i32 {
    match catch_unwind(AssertUnwindSafe(|| {
        present_story_ops_entry(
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
    })) {
        Ok(value) => value,
        Err(_) => disable_after_panic("ef_android_wgpu_present_story_ops"),
    }
}

/// Copies the clean texture of the last successfully presented story frame
/// back as tightly packed RGB8 (`width * height * 3` bytes).
///
/// Returns 1 on success. When the clean texture is valid but `len` is smaller
/// than required (or `out_rgb` is null), returns 0 and still writes
/// `out_width`/`out_height` so callers can probe the size first. Returns 0
/// with zeroed dimensions when no story GPU clean frame is current or on any
/// failure.
///
/// # Safety
/// `out_rgb` must point to `len` writable bytes when non-null; `out_width` and
/// `out_height` must be null or valid `u32` outputs.
pub unsafe fn readback_clean_ffi(
    out_rgb: *mut u8,
    len: usize,
    out_width: *mut u32,
    out_height: *mut u32,
) -> i32 {
    match catch_unwind(AssertUnwindSafe(|| {
        let mut state = lock_state();
        state.readback_clean(out_rgb, len, out_width, out_height)
    })) {
        Ok(value) => value,
        Err(_) => disable_after_panic("ef_android_gpu_readback_clean"),
    }
}

/// Releases the wgpu `Surface` and per-window resources bound to `window`.
///
/// Exported to C by the root crate as `ef_android_wgpu_release`.
///
/// # Safety
/// `window` must be the `ANativeWindow*` previously passed to
/// `ef_android_wgpu_present` and must still be alive (C++ calls this right
/// before `ANativeWindow_release`).
pub unsafe fn release_surface_ffi(window: *mut c_void) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if window.is_null() {
            return;
        }
        let mut state = lock_state();
        state.release(window);
    }));
}

fn present_entry(window: *mut c_void, rgb: *const u8, width: u32, height: u32) -> i32 {
    if window.is_null()
        || rgb.is_null()
        || width == 0
        || height == 0
        || width > MAX_FRAME_DIMENSION
        || height > MAX_FRAME_DIMENSION
    {
        return 0;
    }
    let Some(byte_len) = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
    else {
        return 0;
    };
    // SAFETY: the caller guarantees `rgb` points to `width * height * 3`
    // readable bytes (validated non-null and bounded above).
    let frame = unsafe { std::slice::from_raw_parts(rgb, byte_len) };
    let mut state = lock_state();
    state.present(window, frame, width, height)
}

#[allow(clippy::too_many_arguments)]
fn present_story_entry(
    window: *mut c_void,
    width: u32,
    height: u32,
    scene_rgb: *const u8,
    plane_rgba: *const u8,
    has_plane: u32,
    floating_rgba: *const u8,
    plane_revision: u64,
) -> i32 {
    if window.is_null()
        || scene_rgb.is_null()
        || width == 0
        || height == 0
        || width > MAX_FRAME_DIMENSION
        || height > MAX_FRAME_DIMENSION
    {
        return 0;
    }
    let Some(pixels) = (width as usize).checked_mul(height as usize) else {
        return 0;
    };
    let Some(scene_len) = pixels.checked_mul(3) else {
        return 0;
    };
    let Some(rgba_len) = pixels.checked_mul(4) else {
        return 0;
    };
    let plane = if has_plane != 0 {
        if plane_rgba.is_null() {
            return 0;
        }
        // SAFETY: caller guarantees `width * height * 4` readable bytes.
        Some(unsafe { std::slice::from_raw_parts(plane_rgba, rgba_len) })
    } else {
        None
    };
    let floating = if floating_rgba.is_null() {
        None
    } else {
        // SAFETY: caller guarantees `width * height * 4` readable bytes.
        Some(unsafe { std::slice::from_raw_parts(floating_rgba, rgba_len) })
    };
    // SAFETY: caller guarantees `width * height * 3` readable bytes.
    let scene = unsafe { std::slice::from_raw_parts(scene_rgb, scene_len) };
    let mut state = lock_state();
    state.present_story(
        window,
        scene,
        width,
        height,
        plane,
        has_plane != 0,
        floating,
        plane_revision,
    )
}

#[allow(clippy::too_many_arguments)]
fn present_story_ops_entry(
    window: *mut c_void,
    width: u32,
    height: u32,
    ops: *const EfRenderLayerOp,
    op_count: u32,
    plane_rgba: *const u8,
    has_plane: u32,
    floating_rgba: *const u8,
    plane_revision: u64,
) -> i32 {
    if window.is_null()
        || width == 0
        || height == 0
        || width > MAX_FRAME_DIMENSION
        || height > MAX_FRAME_DIMENSION
        || (ops.is_null() && op_count != 0)
        || op_count > 65536
    {
        return 0;
    }
    let Some(pixels) = (width as usize).checked_mul(height as usize) else {
        return 0;
    };
    let Some(rgba_len) = pixels.checked_mul(4) else {
        return 0;
    };
    let plane = if has_plane != 0 {
        if plane_rgba.is_null() {
            return 0;
        }
        // SAFETY: caller guarantees `width * height * 4` readable bytes.
        Some(unsafe { std::slice::from_raw_parts(plane_rgba, rgba_len) })
    } else {
        None
    };
    let floating = if floating_rgba.is_null() {
        None
    } else {
        // SAFETY: caller guarantees `width * height * 4` readable bytes.
        Some(unsafe { std::slice::from_raw_parts(floating_rgba, rgba_len) })
    };
    let ops_slice: &[EfRenderLayerOp] = if op_count == 0 {
        &[]
    } else {
        // SAFETY: caller guarantees `op_count` readable structs.
        unsafe { std::slice::from_raw_parts(ops, op_count as usize) }
    };
    let mut state = lock_state();
    state.present_story_ops(
        window,
        ops_slice,
        width,
        height,
        plane,
        has_plane != 0,
        floating,
        plane_revision,
    )
}

fn create_surface(
    instance: &wgpu::Instance,
    window: *mut c_void,
) -> Result<wgpu::Surface<'static>, String> {
    let Some(ptr) = NonNull::new(window) else {
        return Err("null ANativeWindow".to_string());
    };
    let raw_window_handle =
        RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(ptr.cast::<c_void>()));
    let raw_display_handle = RawDisplayHandle::Android(AndroidDisplayHandle::new());
    // SAFETY: `SurfaceBinding` owns an `ANativeWindow` reference for as long
    // as the pointer is used and `ef_android_wgpu_release` drops this surface
    // before C++ calls `ANativeWindow_release`.
    let surface: wgpu::Surface<'static> = unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(raw_display_handle),
            raw_window_handle,
        })
    }
    .map_err(|error| format!("create_surface: {error}"))?;
    Ok(surface)
}

/// Picks a non-sRGB format first so 8-bit channel values pass through
/// unchanged (no gamma conversion). Falls back to an sRGB format with a flag
/// indicating that a warning should be logged.
fn pick_format(formats: &[wgpu::TextureFormat]) -> Option<(wgpu::TextureFormat, bool)> {
    for preferred in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8Unorm,
    ] {
        if formats.contains(&preferred) {
            return Some((preferred, false));
        }
    }
    if let Some(&format) = formats.iter().find(|format| !format.has_srgb_suffix()) {
        return Some((format, false));
    }
    formats.first().copied().map(|format| (format, true))
}

fn build_window_surface(
    core: &Core,
    surface: wgpu::Surface<'static>,
    window: *mut c_void,
    width: u32,
    height: u32,
) -> Result<WindowSurface, String> {
    let window_addr = window as usize;
    let caps = surface.get_capabilities(&core.adapter);
    if caps.formats.is_empty() {
        return Err(format!(
            "surface for window {window_addr:#x} has no supported formats"
        ));
    }
    let (format, srgb_fallback) =
        pick_format(&caps.formats).ok_or_else(|| "no surface format available".to_string())?;
    let alpha_mode = caps
        .alpha_modes
        .iter()
        .copied()
        .find(|mode| *mode == wgpu::CompositeAlphaMode::Opaque)
        .or_else(|| caps.alpha_modes.first().copied())
        .unwrap_or(wgpu::CompositeAlphaMode::Auto);
    let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
        wgpu::PresentMode::Fifo
    } else {
        caps.present_modes
            .first()
            .copied()
            .unwrap_or(wgpu::PresentMode::Fifo)
    };
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Auto,
        width,
        height,
        present_mode,
        desired_maximum_frame_latency: 2,
        alpha_mode,
        view_formats: Vec::new(),
    };
    let validation = core.device.push_error_scope(wgpu::ErrorFilter::Validation);
    surface.configure(&core.device, &config);

    let layout = core
        .device
        .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("emberfall-present-bind-group-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });
    let sampler = core.device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("emberfall-present-sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Nearest,
        min_filter: wgpu::FilterMode::Nearest,
        mipmap_filter: wgpu::MipmapFilterMode::Nearest,
        ..Default::default()
    });
    let pipeline = create_pipeline(&core.device, &layout, format);

    let compose_layout = compose::create_compose_bind_group_layout(&core.device);
    let compose_clean_pipeline = compose::create_compose_pipeline(
        &core.device,
        &compose_layout,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let compose_display_pipeline =
        compose::create_compose_pipeline(&core.device, &compose_layout, format);
    let clean_params = create_params_buffer(&core.device);
    let display_params = create_params_buffer(&core.device);
    let dummy_texture = create_rgba_texture(
        &core.device,
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        1,
        1,
        "emberfall-compose-dummy",
        wgpu::TextureFormat::Rgba8Unorm,
    );
    upload_rgba8(&core.queue, &dummy_texture, &[0, 0, 0, 0], 1, 1);
    let dummy_view = dummy_texture.create_view(&wgpu::TextureViewDescriptor::default());
    let layer = LayerComposeState::new(&core.device);
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(format!("surface or pipeline validation: {error}"));
    }

    android_log::write(
        LOG_INFO,
        &format!(
            "window={window_addr:#x} configured format={format:?} alpha={alpha_mode:?} present={present_mode:?} extent={width}x{height} caps_formats={:?}",
            caps.formats
        ),
    );
    if srgb_fallback {
        android_log::write(
            LOG_WARN,
            &format!(
                "only sRGB surface formats are available; selected {format:?}, colors may shift due to sRGB encoding"
            ),
        );
    }

    Ok(WindowSurface {
        window: window_addr,
        surface,
        config,
        pipeline,
        layout,
        sampler,
        source: None,
        rgba: Vec::new(),
        compose_layout,
        compose_clean_pipeline,
        compose_display_pipeline,
        clean_params,
        display_params,
        dummy_texture,
        dummy_view,
        clean: None,
        plane: None,
        layer,
        clean_valid: false,
    })
}

fn create_params_buffer(device: &wgpu::Device) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("emberfall-compose-params"),
        size: 16,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_rgba_texture(
    device: &wgpu::Device,
    usage: wgpu::TextureUsages,
    width: u32,
    height: u32,
    label: &str,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn upload_rgba8(queue: &wgpu::Queue, texture: &wgpu::Texture, data: &[u8], width: u32, height: u32) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

fn readback_texture_rgb(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION {
        return Err("invalid clean texture dimensions".to_string());
    }
    let bytes_per_row = width
        .checked_mul(4)
        .ok_or_else(|| "row byte count overflow".to_string())?;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = bytes_per_row
        .div_ceil(align)
        .checked_mul(align)
        .ok_or_else(|| "padded row byte count overflow".to_string())?;
    let buffer_size = (padded as u64)
        .checked_mul(height as u64)
        .ok_or_else(|| "readback buffer size overflow".to_string())?;
    if buffer_size > device.limits().max_buffer_size {
        return Err("readback exceeds device buffer limit".into());
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("emberfall-clean-readback"),
        size: buffer_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("emberfall-clean-readback-encoder"),
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));
    let slice = buffer.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|error| format!("poll: {error:?}"))?;
    receiver
        .recv()
        .map_err(|_| "map callback dropped".to_string())?
        .map_err(|_| "buffer map failed".to_string())?;
    let view = slice
        .get_mapped_range()
        .map_err(|error| format!("mapped range: {error:?}"))?;
    let row_bytes = width as usize * 4;
    let mut rgb = vec![0u8; width as usize * height as usize * 3];
    for y in 0..height as usize {
        let row = &view[y * padded as usize..y * padded as usize + row_bytes];
        let dst = &mut rgb[y * width as usize * 3..(y + 1) * width as usize * 3];
        for (pixel, out) in row.chunks_exact(4).zip(dst.chunks_exact_mut(3)) {
            out.copy_from_slice(&pixel[..3]);
        }
    }
    drop(view);
    buffer.unmap();
    Ok(rgb)
}

const PRESENT_SHADER: &str = r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(2.0, 1.0),
        vec2<f32>(0.0, -1.0),
    );
    var out: VertexOutput;
    out.position = vec4<f32>(positions[index], 0.0, 1.0);
    out.uv = uvs[index];
    return out;
}

@group(0) @binding(0) var source_texture: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(source_texture, source_sampler, input.uv);
    return vec4<f32>(color.rgb, 1.0);
}
"#;

fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("emberfall-present-shader"),
        source: wgpu::ShaderSource::Wgsl(PRESENT_SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("emberfall-present-pipeline-layout"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("emberfall-present-pipeline"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_source_texture(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
) -> SourceTexture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("emberfall-present-source"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("emberfall-present-bind-group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    SourceTexture {
        width,
        height,
        texture,
        view,
        bind_group,
    }
}

impl WindowSurface {
    fn upload_source(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgb: &[u8],
        width: u32,
        height: u32,
    ) {
        rgb8_to_rgba8(rgb, width, height, &mut self.rgba);
        let needs_source = match self.source.as_ref() {
            Some(source) => source.width != width || source.height != height,
            None => true,
        };
        if needs_source {
            self.source = Some(create_source_texture(
                device,
                &self.layout,
                &self.sampler,
                width,
                height,
            ));
        }
        let source = self.source.as_ref().expect("source texture created");
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &source.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &self.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    fn present_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgb: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        self.upload_source(device, queue, rgb, width, height);
        if self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(device, &self.config);
        }

        let source = self.source.as_ref().expect("source texture created");
        let frame = self.acquire_frame(device)?;
        {
            let view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("emberfall-present-encoder"),
            });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("emberfall-present-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &source.bind_group, &[]);
                pass.draw(0..3, 0..1);
            }
            queue.submit(Some(encoder.finish()));
        }
        queue.present(frame);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn present_story(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene_rgb: &[u8],
        width: u32,
        height: u32,
        plane_rgba: Option<&[u8]>,
        has_plane: bool,
        floating_rgba: Option<&[u8]>,
        plane_revision: u64,
    ) -> Result<StoryOutcome, String> {
        self.upload_source(device, queue, scene_rgb, width, height);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("emberfall-story-encoder"),
        });
        let source_view = &self
            .source
            .as_ref()
            .ok_or_else(|| "missing source texture".to_string())?
            .view;
        let (outcome, frame) = finish_story_present(
            device,
            queue,
            &self.surface,
            &mut self.config,
            &self.compose_layout,
            &self.compose_clean_pipeline,
            &self.compose_display_pipeline,
            &self.clean_params,
            &self.display_params,
            &self.dummy_view,
            &mut self.plane,
            &mut self.clean,
            &mut self.clean_valid,
            source_view,
            width,
            height,
            plane_rgba,
            has_plane,
            floating_rgba,
            plane_revision,
            &mut encoder,
        )?;
        queue.submit(Some(encoder.finish()));
        queue.present(frame);
        self.clean_valid = true;
        Ok(outcome)
    }

    /// Phase 4: composes the scene texture from `ops`, then runs the shared
    /// clean/display composition (`scene ⊕ plane -> clean`, `clean ⊕ floating`).
    #[allow(clippy::too_many_arguments)]
    fn present_story_ops(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        ops: &[EfRenderLayerOp],
        width: u32,
        height: u32,
        plane_rgba: Option<&[u8]>,
        has_plane: bool,
        floating_rgba: Option<&[u8]>,
        plane_revision: u64,
    ) -> Result<StoryOpsOutcome, String> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("emberfall-story-ops-encoder"),
        });
        // SAFETY: the C++ owner retains all op buffers until this synchronous
        // present call returns. No CPU pointer is retained by the cache.
        let layer_outcome = unsafe {
            self.layer.render_ops(device, queue, &mut encoder, width, height, ops)?
        };
        let scene_view = self.layer.scene_view(layer_outcome.target_index);
        let (outcome, frame) = finish_story_present(
            device,
            queue,
            &self.surface,
            &mut self.config,
            &self.compose_layout,
            &self.compose_clean_pipeline,
            &self.compose_display_pipeline,
            &self.clean_params,
            &self.display_params,
            &self.dummy_view,
            &mut self.plane,
            &mut self.clean,
            &mut self.clean_valid,
            scene_view,
            width,
            height,
            plane_rgba,
            has_plane,
            floating_rgba,
            plane_revision,
            &mut encoder,
        )?;
        queue.submit(Some(encoder.finish()));
        queue.present(frame);
        self.clean_valid = true;
        Ok(StoryOpsOutcome {
            story: outcome,
            texture_uploads: layer_outcome.texture_uploads,
            texture_reused: layer_outcome.texture_reused,
            op_count: ops.len() as u32,
        })
    }

    /// Acquires the next surface texture. `Lost`/`Outdated` reconfigure the
    /// surface and retry once; every other failure is returned to the caller,
    /// which falls back to the software path.
    fn acquire_frame(&self, device: &wgpu::Device) -> Result<wgpu::SurfaceTexture, String> {
        use wgpu::CurrentSurfaceTexture as Current;
        match self.surface.get_current_texture() {
            Current::Success(texture) | Current::Suboptimal(texture) => Ok(texture),
            Current::Lost | Current::Outdated => {
                self.surface.configure(device, &self.config);
                match self.surface.get_current_texture() {
                    Current::Success(texture) | Current::Suboptimal(texture) => Ok(texture),
                    Current::Lost | Current::Outdated => {
                        Err("surface lost/outdated after reconfigure".to_string())
                    }
                    Current::Timeout => Err("surface timeout after reconfigure".to_string()),
                    Current::Occluded => Err("surface occluded after reconfigure".to_string()),
                    Current::Validation => {
                        Err("surface validation error after reconfigure".to_string())
                    }
                }
            }
            Current::Timeout => Err("surface timeout".to_string()),
            Current::Occluded => Err("surface occluded".to_string()),
            Current::Validation => Err("surface validation error".to_string()),
        }
    }
}

fn acquire_surface_frame(
    surface: &wgpu::Surface<'static>,
    config: &mut wgpu::SurfaceConfiguration,
    device: &wgpu::Device,
) -> Result<wgpu::SurfaceTexture, String> {
    use wgpu::CurrentSurfaceTexture as Current;
    match surface.get_current_texture() {
        Current::Success(texture) | Current::Suboptimal(texture) => Ok(texture),
        Current::Lost | Current::Outdated => {
            surface.configure(device, config);
            match surface.get_current_texture() {
                Current::Success(texture) | Current::Suboptimal(texture) => Ok(texture),
                Current::Lost | Current::Outdated => {
                    Err("surface lost/outdated after reconfigure".to_string())
                }
                Current::Timeout => Err("surface timeout after reconfigure".to_string()),
                Current::Occluded => Err("surface occluded after reconfigure".to_string()),
                Current::Validation => {
                    Err("surface validation error after reconfigure".to_string())
                }
            }
        }
        Current::Timeout => Err("surface timeout".to_string()),
        Current::Occluded => Err("surface occluded".to_string()),
        Current::Validation => Err("surface validation error".to_string()),
    }
}

/// Shared Phase 3/4 story composition: configures the surface/clean target,
/// updates the message/floating plane cache, encodes `clean = scene ⊕ plane`
/// and `display = clean ⊕ floating` passes into `encoder`, and returns the
/// acquired swap-chain frame for the caller to submit/present. `scene_view`
/// must be an `Rgba8Unorm` view of `width x height`.
#[allow(clippy::too_many_arguments)]
fn finish_story_present(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    surface: &wgpu::Surface<'static>,
    config: &mut wgpu::SurfaceConfiguration,
    compose_layout: &wgpu::BindGroupLayout,
    clean_pipeline: &wgpu::RenderPipeline,
    display_pipeline: &wgpu::RenderPipeline,
    clean_params: &wgpu::Buffer,
    display_params: &wgpu::Buffer,
    dummy: &wgpu::TextureView,
    plane_cache: &mut Option<PlaneCache>,
    clean: &mut Option<CleanTarget>,
    clean_valid: &mut bool,
    scene_view: &wgpu::TextureView,
    width: u32,
    height: u32,
    plane_rgba: Option<&[u8]>,
    has_plane: bool,
    floating_rgba: Option<&[u8]>,
    plane_revision: u64,
    encoder: &mut wgpu::CommandEncoder,
) -> Result<(StoryOutcome, wgpu::SurfaceTexture), String> {
    if config.width != width || config.height != height {
        config.width = width;
        config.height = height;
        surface.configure(device, config);
    }

    // Offscreen clean target: rebuilt when the logical canvas size changes.
    let needs_clean = match clean.as_ref() {
        Some(item) => item.width != width || item.height != height,
        None => true,
    };
    if needs_clean {
        let texture = create_rgba_texture(
            device,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            width,
            height,
            "emberfall-clean-target",
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        *clean = Some(CleanTarget {
            width,
            height,
            texture,
            view,
        });
        *clean_valid = false;
    }

    // Message / floating plane cache keyed by revision, geometry and flags.
    let has_floating = floating_rgba.is_some();
    let mut plane_uploaded = false;
    let mut plane_reused = false;
    if has_plane || has_floating {
        let cache_hit = match plane_cache.as_ref() {
            Some(cache) => {
                cache.width == width
                    && cache.height == height
                    && cache.revision == plane_revision
                    && cache.has_plane == has_plane
                    && cache.has_floating == has_floating
            }
            None => false,
        };
        if cache_hit {
            plane_reused = true;
        } else {
            let plane = if has_plane {
                let data =
                    plane_rgba.ok_or_else(|| "missing message plane pixels".to_string())?;
                let texture = create_rgba_texture(
                    device,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    width,
                    height,
                    "emberfall-plane-texture",
                    wgpu::TextureFormat::Rgba8Unorm,
                );
                upload_rgba8(queue, &texture, data, width, height);
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                PlaneImageView::Owned { texture, view }
            } else {
                PlaneImageView::Dummy
            };
            let floating = if has_floating {
                let data =
                    floating_rgba.ok_or_else(|| "missing floating plane pixels".to_string())?;
                let texture = create_rgba_texture(
                    device,
                    wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    width,
                    height,
                    "emberfall-floating-texture",
                    wgpu::TextureFormat::Rgba8Unorm,
                );
                upload_rgba8(queue, &texture, data, width, height);
                let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
                PlaneImageView::Owned { texture, view }
            } else {
                PlaneImageView::Dummy
            };
            *plane_cache = Some(PlaneCache {
                width,
                height,
                revision: plane_revision,
                has_plane,
                has_floating,
                plane,
                floating,
            });
            plane_uploaded = true;
        }
    } else if plane_cache.is_some() {
        *plane_cache = None;
    }

    compose::write_compose_params(queue, clean_params, has_plane);
    compose::write_compose_params(queue, display_params, has_floating);

    let clean_target = clean
        .as_ref()
        .ok_or_else(|| "missing clean target".to_string())?;
    let plane_view = match plane_cache.as_ref() {
        Some(cache) => cache.plane.view(dummy),
        None => dummy,
    };
    let floating_view = match plane_cache.as_ref() {
        Some(cache) => cache.floating.view(dummy),
        None => dummy,
    };
    let clean_group = compose::create_compose_bind_group(
        device,
        compose_layout,
        scene_view,
        plane_view,
        clean_params,
    );
    let display_group = compose::create_compose_bind_group(
        device,
        compose_layout,
        &clean_target.view,
        floating_view,
        display_params,
    );

    let frame = acquire_surface_frame(surface, config, device)?;
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    for (target, pipeline, group) in [
        (&clean_target.view, clean_pipeline, &clean_group),
        (&view, display_pipeline, &display_group),
    ] {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("emberfall-story-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
    Ok((
        StoryOutcome {
            plane_uploaded,
            plane_reused,
        },
        frame,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphics_limits_accept_zero_compute_and_smaller_textures() {
        let available = wgpu::Limits {
            max_compute_workgroups_per_dimension: 0,
            max_compute_invocations_per_workgroup: 0,
            max_texture_dimension_2d: 4096,
            max_storage_buffers_in_fragment_stage: 1,
            max_storage_buffers_per_shader_stage: 1,
            max_storage_buffers_in_vertex_stage: 1,
            ..Default::default()
        };
        let flags = wgpu::DownlevelFlags::FRAGMENT_STORAGE;
        let limits = presenter_limits(&available, flags, 1280, 720).unwrap();
        assert!(limits.check_limits(&available));
        assert_eq!(limits.max_compute_workgroups_per_dimension, 0);
        assert_eq!(limits.max_storage_buffers_in_fragment_stage, 1);
        assert!(presenter_limits(&available, flags, 4097, 720).is_err());
    }

    #[test]
    fn graphics_limits_require_layer_shader_resources() {
        let flags = wgpu::DownlevelFlags::FRAGMENT_STORAGE;
        assert!(presenter_limits(&wgpu::Limits::default(), wgpu::DownlevelFlags::empty(), 800, 600).is_err());
        for available in [
            wgpu::Limits { max_storage_buffers_in_fragment_stage: 0, ..Default::default() },
            wgpu::Limits { max_sampled_textures_per_shader_stage: 2, ..Default::default() },
            wgpu::Limits { max_uniform_buffers_per_shader_stage: 0, ..Default::default() },
            wgpu::Limits { max_uniform_buffer_binding_size: 127, ..Default::default() },
        ] {
            assert!(presenter_limits(&available, flags, 800, 600).is_err());
        }
    }
}
