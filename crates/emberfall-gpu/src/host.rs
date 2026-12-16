//! Host (desktop) presenters for Phase 6.
//!
//! - [`HeadlessPresenter`] renders into an offscreen `Rgba8Unorm` target and
//!   reads it back, used for `--headless` capture runs (works without a
//!   WindowServer session).
//! - [`WindowPresenter`] presents into a winit window's wgpu surface (Metal on
//!   macOS), with non-sRGB formats preferred so 8-bit channel values pass
//!   through unchanged.
//!
//! Unlike the Android story path these presenters do not need integer-exact
//! composition: the C++ software `Layers` already composed scene + message
//! plane into the RGB8 frame, so the GPU only uploads that frame and blits it
//! with nearest sampling (a `textureLoad` in the fragment shader, which also
//! scales the 1280x720 canvas to any window size).

use std::sync::Arc;

use winit::window::Window;

use crate::{rgb8_to_rgba8, MAX_FRAME_DIMENSION};

const HOST_SHADER: &str = r#"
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

@group(0) @binding(0) var source: texture_2d<f32>;

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(source));
    let coord = vec2<i32>(clamp(input.uv, vec2<f32>(0.0), vec2<f32>(0.999999)) * dims);
    let texel = textureLoad(source, coord, 0);
    return vec4<f32>(texel.rgb, 1.0);
}
"#;

struct Source {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

struct Target {
    width: u32,
    height: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

impl Target {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("emberfall-host-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            width,
            height,
            texture,
            view,
        }
    }
}

fn create_instance() -> wgpu::Instance {
    #[cfg(target_os = "macos")]
    let backends = wgpu::Backends::METAL;
    #[cfg(not(target_os = "macos"))]
    let backends = wgpu::Backends::all();
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    })
}

fn request_adapter(
    instance: &wgpu::Instance,
    surface: Option<&wgpu::Surface<'static>>,
) -> Result<wgpu::Adapter, String> {
    pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::default(),
        force_fallback_adapter: false,
        compatible_surface: surface,
        ..Default::default()
    }))
    .map_err(|error| format!("request_adapter: {error}"))
}

fn create_device(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), String> {
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("emberfall-host-device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::default(),
        ..Default::default()
    }))
    .map_err(|error| format!("request_device: {error}"))
}

fn create_host_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("emberfall-host-bind-group-layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    })
}

fn create_host_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("emberfall-host-shader"),
        source: wgpu::ShaderSource::Wgsl(HOST_SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("emberfall-host-pipeline-layout"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("emberfall-host-pipeline"),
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

fn create_source(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    width: u32,
    height: u32,
) -> Source {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("emberfall-host-source"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("emberfall-host-bind-group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    Source {
        width,
        height,
        texture,
        bind_group,
    }
}

fn upload_rgba(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    rgba: &[u8],
    width: u32,
    height: u32,
) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        rgba,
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

fn validate_frame(width: u32, height: u32, rgb: &[u8]) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err(format!("invalid frame size {width}x{height}"));
    }
    if width > MAX_FRAME_DIMENSION || height > MAX_FRAME_DIMENSION {
        return Err(format!(
            "frame {width}x{height} exceeds the {MAX_FRAME_DIMENSION} limit"
        ));
    }
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(3))
        .ok_or_else(|| "frame byte length overflow".to_string())?;
    if rgb.len() != expected {
        return Err(format!(
            "frame buffer has {} bytes, expected {expected}",
            rgb.len()
        ));
    }
    Ok(())
}

fn read_texture_rgba(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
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
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("emberfall-host-readback"),
        size: buffer_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("emberfall-host-readback-encoder"),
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
        .map_err(|error| format!("device poll: {error}"))?;
    receiver
        .recv()
        .map_err(|error| format!("map callback: {error}"))?
        .map_err(|error| format!("buffer map: {error}"))?;
    let view = slice
        .get_mapped_range()
        .map_err(|error| format!("mapped range: {error}"))?;
    let mut out = vec![0u8; bytes_per_row as usize * height as usize];
    for y in 0..height as usize {
        let start = y * padded as usize;
        out[y * bytes_per_row as usize..(y + 1) * bytes_per_row as usize]
            .copy_from_slice(&view[start..start + bytes_per_row as usize]);
    }
    drop(view);
    buffer.unmap();
    Ok(out)
}

fn pick_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    for preferred in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8Unorm,
    ] {
        if formats.contains(&preferred) {
            return Some(preferred);
        }
    }
    formats
        .iter()
        .copied()
        .find(|format| !format.has_srgb_suffix())
        .or_else(|| formats.first().copied())
}

fn draw_present_pass(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    view: &wgpu::TextureView,
    bind_group: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("emberfall-host-present-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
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
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

/// Offscreen presenter with RGBA readback (headless capture mode).
pub struct HeadlessPresenter {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    source: Option<Source>,
    target: Target,
    scratch: Vec<u8>,
}

impl HeadlessPresenter {
    /// Creates a presenter with an initial offscreen target size.
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        let width = width.max(1).min(MAX_FRAME_DIMENSION);
        let height = height.max(1).min(MAX_FRAME_DIMENSION);
        let instance = create_instance();
        let adapter = request_adapter(&instance, None)?;
        let (device, queue) = create_device(&adapter)?;
        let layout = create_host_layout(&device);
        let pipeline =
            create_host_pipeline(&device, &layout, wgpu::TextureFormat::Rgba8Unorm);
        let target = Target::new(&device, width, height);
        Ok(Self {
            device,
            queue,
            layout,
            pipeline,
            source: None,
            target,
            scratch: Vec::new(),
        })
    }

    /// Uploads an RGB8 frame and renders it into the offscreen target.
    pub fn present_rgb(&mut self, width: u32, height: u32, rgb: &[u8]) -> Result<(), String> {
        validate_frame(width, height, rgb)?;
        if self.target.width != width || self.target.height != height {
            self.target = Target::new(&self.device, width, height);
        }
        let needs_source = self
            .source
            .as_ref()
            .map_or(true, |source| source.width != width || source.height != height);
        if needs_source {
            self.source = Some(create_source(&self.device, &self.layout, width, height));
        }
        let source = self.source.as_ref().expect("source created above");
        rgb8_to_rgba8(rgb, width, height, &mut self.scratch);
        upload_rgba(&self.queue, &source.texture, &self.scratch, width, height);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("emberfall-host-headless-encoder"),
            });
        draw_present_pass(&mut encoder, &self.pipeline, &self.target.view, &source.bind_group);
        self.queue.submit(Some(encoder.finish()));
        Ok(())
    }

    /// Reads the offscreen target back as tightly packed RGBA8.
    pub fn capture_rgba(&self) -> Result<Vec<u8>, String> {
        read_texture_rgba(
            &self.device,
            &self.queue,
            &self.target.texture,
            self.target.width,
            self.target.height,
        )
    }

    /// Target dimensions (the frame size of the last present).
    pub fn size(&self) -> (u32, u32) {
        (self.target.width, self.target.height)
    }
}

/// winit-window presenter backed by a wgpu surface.
pub struct WindowPresenter {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    source: Option<Source>,
    scratch: Vec<u8>,
    alpha_mode: wgpu::CompositeAlphaMode,
}

impl WindowPresenter {
    /// Creates a presenter that prefers an opaque, non-sRGB `Fifo` surface.
    pub fn new(window: Arc<Window>) -> Result<Self, String> {
        Self::new_with_alpha(window, None)
    }

    /// Creates a presenter with an explicit alpha mode preference (`Opaque`
    /// is used when unsupported, then `Inherit`/`Auto`/first supported).
    pub fn new_with_alpha(
        window: Arc<Window>,
        alpha_preference: Option<wgpu::CompositeAlphaMode>,
    ) -> Result<Self, String> {
        let instance = create_instance();
        let surface = instance
            .create_surface(window.clone())
            .map_err(|error| format!("create_surface: {error}"))?;
        let adapter = request_adapter(&instance, Some(&surface))?;
        let (device, queue) = create_device(&adapter)?;
        let caps = surface.get_capabilities(&adapter);
        if caps.formats.is_empty() {
            return Err("window surface has no supported formats".to_string());
        }
        let format = pick_format(&caps.formats).ok_or("no surface format available")?;
        let alpha_mode = choose_alpha_mode(&caps.alpha_modes, alpha_preference);
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Fifo) {
            wgpu::PresentMode::Fifo
        } else {
            caps.present_modes
                .first()
                .copied()
                .unwrap_or(wgpu::PresentMode::Fifo)
        };
        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);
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
        surface.configure(&device, &config);
        let layout = create_host_layout(&device);
        let pipeline = create_host_pipeline(&device, &layout, format);
        Ok(Self {
            surface,
            config,
            device,
            queue,
            layout,
            pipeline,
            source: None,
            scratch: Vec::new(),
            alpha_mode,
        })
    }

    /// Reconfigures the swap chain for a new physical window size.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        if self.config.width == width && self.config.height == height {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    pub fn surface_format(&self) -> wgpu::TextureFormat {
        self.config.format
    }

    pub fn alpha_mode(&self) -> wgpu::CompositeAlphaMode {
        self.alpha_mode
    }

    /// Uploads an RGB8 frame and blits it into the window surface (stretched
    /// to the current surface size).
    pub fn present_rgb(&mut self, width: u32, height: u32, rgb: &[u8]) -> Result<(), String> {
        validate_frame(width, height, rgb)?;
        let needs_source = self
            .source
            .as_ref()
            .map_or(true, |source| source.width != width || source.height != height);
        if needs_source {
            self.source = Some(create_source(&self.device, &self.layout, width, height));
        }
        let source = self.source.as_ref().expect("source created above");
        rgb8_to_rgba8(rgb, width, height, &mut self.scratch);
        upload_rgba(&self.queue, &source.texture, &self.scratch, width, height);

        let frame = self.acquire_frame()?;
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("emberfall-host-window-encoder"),
            });
        draw_present_pass(&mut encoder, &self.pipeline, &view, &source.bind_group);
        self.queue.submit(Some(encoder.finish()));
        self.queue.present(frame);
        Ok(())
    }

    fn acquire_frame(&self) -> Result<wgpu::SurfaceTexture, String> {
        use wgpu::CurrentSurfaceTexture as Current;
        match self.surface.get_current_texture() {
            Current::Success(texture) | Current::Suboptimal(texture) => Ok(texture),
            Current::Lost | Current::Outdated => {
                self.surface.configure(&self.device, &self.config);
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

    /// Reads the last uploaded (canvas-sized) frame back as RGBA8.
    pub fn capture_rgba(&self) -> Result<Vec<u8>, String> {
        let Some(source) = &self.source else {
            return Err("no frame has been presented yet".to_string());
        };
        read_texture_rgba(
            &self.device,
            &self.queue,
            &source.texture,
            source.width,
            source.height,
        )
    }
}

fn choose_alpha_mode(
    supported: &[wgpu::CompositeAlphaMode],
    preference: Option<wgpu::CompositeAlphaMode>,
) -> wgpu::CompositeAlphaMode {
    if let Some(preferred) = preference {
        if supported.contains(&preferred) {
            return preferred;
        }
    }
    for candidate in [
        wgpu::CompositeAlphaMode::Opaque,
        wgpu::CompositeAlphaMode::Inherit,
        wgpu::CompositeAlphaMode::Auto,
    ] {
        if supported.contains(&candidate) {
            return candidate;
        }
    }
    supported
        .first()
        .copied()
        .unwrap_or(wgpu::CompositeAlphaMode::Auto)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern_rgb(width: u32, height: u32) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for y in 0..height {
            for x in 0..width {
                rgb.push(((x * 17 + y * 3) % 256) as u8);
                rgb.push(((x * 5 + y * 29 + 7) % 256) as u8);
                rgb.push(((x * 11 + y * 13 + 128) % 256) as u8);
            }
        }
        rgb
    }

    fn expected_rgba(rgb: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(rgb.len() / 3 * 4);
        for pixel in rgb.chunks_exact(3) {
            out.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
        out
    }

    #[test]
    fn headless_present_round_trips_rgb_bytes() {
        let mut presenter = match HeadlessPresenter::new(16, 9) {
            Ok(presenter) => presenter,
            Err(error) => panic!("no headless wgpu adapter available: {error}"),
        };
        for (width, height) in [(16u32, 9u32), (5, 3), (13, 17), (256, 2)] {
            let rgb = pattern_rgb(width, height);
            presenter
                .present_rgb(width, height, &rgb)
                .unwrap_or_else(|error| panic!("present {width}x{height}: {error}"));
            let captured = presenter.capture_rgba().expect("capture");
            assert_eq!(presenter.size(), (width, height));
            assert_eq!(
                captured,
                expected_rgba(&rgb),
                "readback mismatch at {width}x{height}"
            );
        }
    }

    #[test]
    fn invalid_frames_are_rejected() {
        let error = validate_frame(0, 1, &[]).expect_err("zero width");
        assert!(error.contains("invalid frame size"));
        let error = validate_frame(2, 2, &[0; 11]).expect_err("short buffer");
        assert!(error.contains("expected 12"));
    }
}
