//! Android wgpu presenter (Phase 2b).
//!
//! The legacy C++ engine composes the frame into an RGB8 `render::Surface`
//! and calls [`ef_android_wgpu_present`] from the game worker thread while the
//! `SurfaceBinding` lock is held. On success (return 1) C++ skips the
//! `ANativeWindow_lock` / `unlockAndPost` software copy; on any failure
//! (return 0) C++ falls back to the software path for that frame, so the
//! screen is never left black.
//!
//! Threading: `createSurface` runs on the Java UI thread, `present` on the
//! game worker thread and `releaseSurface` on the UI thread. C++ serializes
//! window operations through `SurfaceBinding::submit`, and every export here
//! additionally takes a global `Mutex`. The wgpu `Instance`/`Adapter`/
//! `Device`/`Queue` are created lazily on the first presented frame (never in
//! `JNI_OnLoad`), and per-window state (`Surface`, pipeline, source texture)
//! is dropped in [`ef_android_wgpu_release`] *before* C++ releases the
//! `ANativeWindow`, satisfying the `create_surface_unsafe` safety contract.

use std::ffi::{c_char, c_void};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr::NonNull;
use std::sync::Mutex;
use std::time::Instant;

use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};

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
}

/// Per-frame RGB8 source texture, rebuilt when the frame size changes.
struct SourceTexture {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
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
}

struct Stats {
    frames: u64,
    total_present_ns: u128,
    failures: u64,
}

impl Stats {
    const fn new() -> Self {
        Self {
            frames: 0,
            total_present_ns: 0,
            failures: 0,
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
            disabled: false,
            stats: Stats::new(),
        }
    }

    fn present(&mut self, window: *mut c_void, rgb: &[u8], width: u32, height: u32) -> i32 {
        if self.disabled {
            return 0;
        }
        let window_addr = window as usize;

        if self.core.is_none() {
            match Self::init_all(window, width, height) {
                Ok((core, active)) => {
                    self.core = Some(core);
                    self.active = Some(active);
                }
                Err(error) => {
                    self.disabled = true;
                    android_log::write(
                        LOG_ERROR,
                        &format!(
                            "init failed; GPU presenter disabled, software path remains active: {error}"
                        ),
                    );
                    return 0;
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
                Ok(state) => self.active = Some(state),
                Err(error) => {
                    self.stats.record_failure(&format!(
                        "surface init failed for window {window_addr:#x}: {error}"
                    ));
                    return 0;
                }
            }
        }

        let started = Instant::now();
        let outcome = {
            let core = self.core.as_ref().expect("core initialized");
            let active = self.active.as_mut().expect("surface initialized");
            active.present_frame(&core.device, &core.queue, rgb, width, height)
        };
        match outcome {
            Ok(()) => {
                let elapsed_ns = started.elapsed().as_nanos();
                self.stats.frames += 1;
                self.stats.total_present_ns += elapsed_ns;
                if self.stats.frames % FRAME_LOG_INTERVAL == 0 {
                    let frames = self.stats.frames;
                    let average_us = self.stats.total_present_ns / (frames as u128 * 1_000);
                    let failures = self.stats.failures;
                    if let Some(active) = self.active.as_ref() {
                        android_log::write(
                            LOG_INFO,
                            &format!(
                                "present frames={frames} avg_us={average_us} last_us={} extent={}x{} format={:?} failures={failures}",
                                elapsed_ns / 1_000,
                                active.config.width,
                                active.config.height,
                                active.config.format,
                            ),
                        );
                    }
                }
                1
            }
            Err(error) => {
                self.stats
                    .record_failure(&format!("present failed: {error}"));
                0
            }
        }
    }

    fn release(&mut self, window: *mut c_void) {
        let addr = window as usize;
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
                    "released window={addr:#x} total_frames={}",
                    self.stats.frames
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
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            // Vulkan is preferred, GLES (ANGLE/emulator) is the fallback.
            backends: wgpu::Backends::VULKAN | wgpu::Backends::GL,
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
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("emberfall-presenter"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            }))
            .map_err(|error| format!("request_device: {error}"))?;
        android_log::write(
            LOG_INFO,
            &format!(
                "adapter=\"{}\" backend={:?} device_type={:?} driver=\"{}\" driver_info=\"{}\" vendor={:#x} device={:#x}",
                info.name, info.backend, info.device_type, info.driver, info.driver_info, info.vendor, info.device
            ),
        );
        let core = Core {
            instance,
            adapter,
            device,
            queue,
        };
        let active = build_window_surface(&core, surface, window, width, height)?;
        Ok((core, active))
    }
}

static STATE: Mutex<Presenter> = Mutex::new(Presenter::new());

fn lock_state() -> std::sync::MutexGuard<'static, Presenter> {
    // Recover from a poisoned lock: the presenter state is plain data and a
    // panic is already caught at the FFI boundary.
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Keeps the presenter entry points linked into the cdylib (called from
/// `JNI_OnLoad` via `emberfall_gpu::link_anchor`).
pub fn anchor() {
    let present: unsafe fn(*mut c_void, *const u8, u32, u32) -> i32 = present_frame_ffi;
    let release: unsafe fn(*mut c_void) = release_surface_ffi;
    std::hint::black_box(present);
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
        Err(_) => {
            android_log::write(LOG_ERROR, "panic caught in ef_android_wgpu_present");
            0
        }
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
    })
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
    drop(view);
    SourceTexture {
        width,
        height,
        texture,
        bind_group,
    }
}

impl WindowSurface {
    fn present_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgb: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), String> {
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
        if self.config.width != width || self.config.height != height {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(device, &self.config);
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
