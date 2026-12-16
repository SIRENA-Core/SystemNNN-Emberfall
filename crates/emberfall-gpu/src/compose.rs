//! Phase 3 composition primitives shared by the Android presenter and the
//! host headless tests.
//!
//! The C++ software renderer blends the premultiplied RGBA message plane over
//! the opaque RGB scene (`blend_message_plane`, `platform/render/src/layers.cpp`)
//! and, for display only, the premultiplied RGBA floating plane over the clean
//! frame (`StoryCompositor::present`, `platform/scene/src/story_compositor.cpp`).
//! Both formulas are pure integer arithmetic; the WGSL shader below mirrors
//! them exactly:
//!
//! ```text
//! a == 255 -> out = src
//! a == 0   -> out = dst
//! else     -> out = min(255, src + (dst * (255 - a) + 127) / 255)
//! ```
//!
//! `textureLoad` reads the Rgba8Unorm texels, `round(v * 255.0)` recovers the
//! exact 8-bit value (the same conversion the unorm format performs, so the
//! round trip is lossless), the blend runs on `u32` with floor division, and
//! the result is written back as `f32(v) / 255.0` into an `Rgba8Unorm` target.
//! When no overlay is present the shader passes the base through unchanged.
//!
//! Channel order: the shader always outputs `vec4(r, g, b, 1)`; wgpu applies
//! the target format's component mapping, so the same shader is correct for
//! both `Rgba8Unorm` (offscreen clean texture) and `Bgra8Unorm` (swap chain).

/// One bind group layout for both phases: base texture, overlay texture and a
/// `vec4<u32>` uniform whose `x` selects whether the overlay is blended.
pub fn create_compose_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let texture_entry = |binding: u32| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("emberfall-compose-bind-group-layout"),
        entries: &[
            texture_entry(0),
            texture_entry(1),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    })
}

pub const COMPOSE_SHADER: &str = r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VertexOutput {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VertexOutput;
    out.position = vec4<f32>(positions[index], 0.0, 1.0);
    return out;
}

@group(0) @binding(0) var base_texture: texture_2d<f32>;
@group(0) @binding(1) var overlay_texture: texture_2d<f32>;
@group(0) @binding(2) var<uniform> params: vec4<u32>;

fn to_u8(value: f32) -> u32 {
    return u32(round(clamp(value, 0.0, 1.0) * 255.0));
}

fn blend_channel(dst: u32, src: u32, alpha: u32) -> u32 {
    if (alpha == 255u) {
        return src;
    }
    if (alpha == 0u) {
        return dst;
    }
    let remain = 255u - alpha;
    return min(255u, src + (dst * remain + 127u) / 255u);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let coords = vec2<i32>(input.position.xy);
    let base = textureLoad(base_texture, coords, 0);
    let base_rgb = vec3<u32>(to_u8(base.r), to_u8(base.g), to_u8(base.b));
    if (params.x == 0u) {
        return vec4<f32>(f32(base_rgb.x), f32(base_rgb.y), f32(base_rgb.z), 255.0) / 255.0;
    }
    let overlay = textureLoad(overlay_texture, coords, 0);
    let alpha = to_u8(overlay.a);
    let overlay_rgb = vec3<u32>(to_u8(overlay.r), to_u8(overlay.g), to_u8(overlay.b));
    let out_rgb = vec3<u32>(
        blend_channel(base_rgb.x, overlay_rgb.x, alpha),
        blend_channel(base_rgb.y, overlay_rgb.y, alpha),
        blend_channel(base_rgb.z, overlay_rgb.z, alpha),
    );
    return vec4<f32>(f32(out_rgb.x), f32(out_rgb.y), f32(out_rgb.z), 255.0) / 255.0;
}
"#;

pub fn create_compose_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("emberfall-compose-shader"),
        source: wgpu::ShaderSource::Wgsl(COMPOSE_SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("emberfall-compose-pipeline-layout"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("emberfall-compose-pipeline"),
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

pub fn create_compose_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    base: &wgpu::TextureView,
    overlay: &wgpu::TextureView,
    params: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("emberfall-compose-bind-group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(base),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(overlay),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: params,
                    offset: 0,
                    size: None,
                }),
            },
        ],
    })
}

/// Writes the 16-byte `vec4<u32>` uniform selecting the overlay branch.
pub fn write_compose_params(queue: &wgpu::Queue, params: &wgpu::Buffer, has_overlay: bool) {
    let mut bytes = [0u8; 16];
    bytes[..4].copy_from_slice(&(if has_overlay { 1u32 } else { 0u32 }).to_le_bytes());
    queue.write_buffer(params, 0, &bytes);
}

#[inline]
fn blend_channel_cpu(dst: u8, src: u8, alpha: u8) -> u8 {
    match alpha {
        255 => src,
        0 => dst,
        a => {
            let remain = 255u32 - a as u32;
            let value = src as u32 + (dst as u32 * remain + 127) / 255;
            value.min(255) as u8
        }
    }
}

/// CPU reference for the message plane pass (premultiplied RGBA over opaque
/// RGB, producing opaque RGB). Matches `blend_message_plane` byte for byte.
pub fn cpu_blend_plane(
    scene_rgb: &[u8],
    plane_rgba: &[u8],
    width: u32,
    height: u32,
) -> Vec<u8> {
    let pixels = width as usize * height as usize;
    let mut out = vec![0u8; pixels * 3];
    for index in 0..pixels {
        let alpha = plane_rgba.get(index * 4 + 3).copied().unwrap_or(0);
        for c in 0..3 {
            let dst = scene_rgb.get(index * 3 + c).copied().unwrap_or(0);
            let src = plane_rgba.get(index * 4 + c).copied().unwrap_or(0);
            out[index * 3 + c] = blend_channel_cpu(dst, src, alpha);
        }
    }
    out
}

/// CPU reference for the display-only floating overlay pass (premultiplied
/// RGBA over the clean RGB frame). Matches the loop in `StoryCompositor::present`.
pub fn cpu_overlay_floating(
    clean_rgb: &[u8],
    floating_rgba: &[u8],
    width: u32,
    height: u32,
) -> Vec<u8> {
    let pixels = width as usize * height as usize;
    let mut out = vec![0u8; pixels * 3];
    for index in 0..pixels {
        let alpha = floating_rgba.get(index * 4 + 3).copied().unwrap_or(0);
        for c in 0..3 {
            let dst = clean_rgb.get(index * 3 + c).copied().unwrap_or(0);
            let src = floating_rgba.get(index * 4 + c).copied().unwrap_or(0);
            out[index * 3 + c] = if alpha == 0 {
                dst
            } else {
                blend_channel_cpu(dst, src, alpha)
            };
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rgb8_to_rgba8;

    const ALPHAS: [u8; 6] = [0, 1, 127, 128, 254, 255];
    const CHANNELS: [u8; 6] = [0, 1, 127, 128, 254, 255];

    fn test_instance() -> wgpu::Instance {
        #[cfg(target_os = "macos")]
        let backends = wgpu::Backends::METAL;
        #[cfg(not(target_os = "macos"))]
        let backends = wgpu::Backends::all();
        wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        })
    }

    struct Gpu {
        device: wgpu::Device,
        queue: wgpu::Queue,
        layout: wgpu::BindGroupLayout,
        clean_pipeline: wgpu::RenderPipeline,
        display_pipeline: wgpu::RenderPipeline,
    }

    fn gpu() -> Option<Gpu> {
        let instance = test_instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::default(),
            force_fallback_adapter: false,
            compatible_surface: None,
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("emberfall-gpu-test"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                ..Default::default()
            }))
            .ok()?;
        let layout = create_compose_bind_group_layout(&device);
        let clean_pipeline =
            create_compose_pipeline(&device, &layout, wgpu::TextureFormat::Rgba8Unorm);
        let display_pipeline =
            create_compose_pipeline(&device, &layout, wgpu::TextureFormat::Rgba8Unorm);
        Some(Gpu {
            device,
            queue,
            layout,
            clean_pipeline,
            display_pipeline,
        })
    }

    fn create_texture(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        usage: wgpu::TextureUsages,
        label: &str,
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
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    fn upload_rgba(queue: &wgpu::Queue, texture: &wgpu::Texture, rgba: &[u8], width: u32, height: u32) {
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

    fn create_params(device: &wgpu::Device) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("emberfall-compose-test-params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn read_rgba(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        width: u32,
        height: u32,
    ) -> Vec<u8> {
        let bytes_per_row = width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = bytes_per_row.div_ceil(align) * align;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("emberfall-compose-test-readback"),
            size: padded as u64 * height as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("emberfall-compose-test-readback-encoder"),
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
            .expect("device poll");
        receiver
            .recv()
            .expect("map callback")
            .expect("buffer mapped");
        let view = slice.get_mapped_range().expect("mapped range");
        let mut out = vec![0u8; (width * height * 4) as usize];
        for y in 0..height as usize {
            let src = &view[y * padded as usize..y * padded as usize + bytes_per_row as usize];
            out[y * bytes_per_row as usize..(y + 1) * bytes_per_row as usize].copy_from_slice(src);
        }
        drop(view);
        buffer.unmap();
        out
    }

    fn rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
        for pixel in rgba.chunks_exact(4) {
            assert_eq!(pixel[3], 255, "composited texel must stay opaque");
            rgb.extend_from_slice(&pixel[..3]);
        }
        rgb
    }

    /// Runs clean = scene ⊕ plane and display = clean ⊕ floating on the GPU
    /// and returns the Rgba8Unorm readbacks as RGB triples.
    fn gpu_compose(
        gpu: &Gpu,
        scene_rgb: &[u8],
        plane_rgba: Option<&[u8]>,
        floating_rgba: Option<&[u8]>,
        width: u32,
        height: u32,
    ) -> (Vec<u8>, Vec<u8>) {
        let device = &gpu.device;
        let queue = &gpu.queue;
        let mut scene_rgba = Vec::new();
        rgb8_to_rgba8(scene_rgb, width, height, &mut scene_rgba);
        let scene_texture = create_texture(
            device,
            width,
            height,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            "test-scene",
        );
        upload_rgba(queue, &scene_texture, &scene_rgba, width, height);
        let scene_view = scene_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let dummy_texture = create_texture(
            device,
            1,
            1,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            "test-dummy",
        );
        upload_rgba(queue, &dummy_texture, &[0, 0, 0, 0], 1, 1);
        let dummy_view = dummy_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let plane_texture = create_texture(
            device,
            width,
            height,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            "test-plane",
        );
        if let Some(rgba) = plane_rgba {
            upload_rgba(queue, &plane_texture, rgba, width, height);
        }
        let plane_view = plane_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let floating_texture = create_texture(
            device,
            width,
            height,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            "test-floating",
        );
        if let Some(rgba) = floating_rgba {
            upload_rgba(queue, &floating_texture, rgba, width, height);
        }
        let floating_view = floating_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let clean_texture = create_texture(
            device,
            width,
            height,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            "test-clean",
        );
        let clean_view = clean_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let display_texture = create_texture(
            device,
            width,
            height,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            "test-display",
        );
        let display_view = display_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let clean_params = create_params(device);
        let display_params = create_params(device);
        write_compose_params(queue, &clean_params, plane_rgba.is_some());
        write_compose_params(queue, &display_params, floating_rgba.is_some());
        let clean_overlay = if plane_rgba.is_some() {
            &plane_view
        } else {
            &dummy_view
        };
        let floating_overlay = if floating_rgba.is_some() {
            &floating_view
        } else {
            &dummy_view
        };
        let clean_group = create_compose_bind_group(
            device,
            &gpu.layout,
            &scene_view,
            clean_overlay,
            &clean_params,
        );
        let display_group = create_compose_bind_group(
            device,
            &gpu.layout,
            &clean_view,
            floating_overlay,
            &display_params,
        );

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("test-compose-encoder"),
        });
        for (view, pipeline, group) in [
            (&clean_view, &gpu.clean_pipeline, &clean_group),
            (&display_view, &gpu.display_pipeline, &display_group),
        ] {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-compose-pass"),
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
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
        queue.submit(Some(encoder.finish()));

        let clean = rgba_to_rgb(&read_rgba(device, queue, &clean_texture, width, height));
        let display = rgba_to_rgb(&read_rgba(device, queue, &display_texture, width, height));
        (clean, display)
    }

    fn boundary_plane(pixels: usize, salt: usize) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(pixels * 4);
        for index in 0..pixels {
            for c in 0..3 {
                rgba.push(CHANNELS[(index * 7 + c * 11 + salt) % CHANNELS.len()]);
            }
            rgba.push(ALPHAS[(index * 5 + salt) % ALPHAS.len()]);
        }
        rgba
    }

    fn boundary_scene(pixels: usize, salt: usize) -> Vec<u8> {
        let mut rgb = Vec::with_capacity(pixels * 3);
        for index in 0..pixels {
            for c in 0..3 {
                rgb.push(CHANNELS[(index * 3 + c * 13 + salt * 2) % CHANNELS.len()]);
            }
        }
        rgb
    }

    fn lcg_bytes(len: usize, mut state: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            out.push((state >> 33) as u8);
        }
        out
    }

    #[test]
    fn cpu_reference_matches_integer_formula() {
        // Premultiplied plane over opaque scene; alpha 255 replaces, alpha 0
        // keeps, and intermediate alpha uses min(255, src + (dst*remain+127)/255).
        let scene = [10u8, 200, 255, 3, 4, 5, 10, 200, 255, 3, 4, 5];
        let plane = [
            7, 80, 250, 255, // opaque
            1, 2, 3, 0, // transparent
            128, 128, 128, 128, // 50% premultiplied grey
            0, 255, 0, 1, // nearly transparent
        ];
        let out = cpu_blend_plane(&scene, &plane, 2, 2);
        assert_eq!(out[0..3], [7, 80, 250]);
        assert_eq!(out[3..6], [3, 4, 5]);
        // 128 + (10*127+127)/255 = 128 + (1397/255=5) = 133
        assert_eq!(out[6], 133);
        assert_eq!(out[7] as u32, 128u32 + (200u32 * 127 + 127) / 255);
        assert_eq!(out[8] as u32, 128u32 + (255u32 * 127 + 127) / 255);
        // alpha 1: 0 + (3*254+127)/255 = 3; saturated channels clamp at 255
        assert_eq!(out[9], 3);
        assert_eq!(out[10] as u32, (255u32 + (4u32 * 254 + 127) / 255).min(255));
        assert_eq!(out[11] as u32, (5u32 * 254 + 127) / 255);

        let clean = [10u8, 200, 255, 3, 4, 5, 10, 200, 255, 3, 4, 5];
        let floating = [
            240, 220, 0, 255, //
            99, 99, 99, 0, //
            10, 20, 30, 128, //
            1, 2, 3, 1, //
        ];
        let display = cpu_overlay_floating(&clean, &floating, 2, 2);
        assert_eq!(display[0..3], [240, 220, 0]);
        assert_eq!(display[3..6], [3, 4, 5]);
        for c in 0..3 {
            let expected = (floating[8 + c] as u32
                + (clean[c] as u32 * 127 + 127) / 255)
                .min(255) as u8;
            assert_eq!(display[6 + c], expected);
        }
        for c in 0..3 {
            let expected =
                (floating[12 + c] as u32 + (clean[3 + c] as u32 * 254 + 127) / 255).min(255) as u8;
            assert_eq!(display[9 + c], expected);
        }
    }

    #[test]
    fn headless_gpu_clean_pass_matches_cpu_byte_for_byte() {
        let Some(gpu) = gpu() else {
            panic!("no headless wgpu adapter available for the Metal composition test");
        };
        let sizes = [(7u32, 5u32), (16, 9), (13, 17), (1, 1), (256, 2)];
        for (width, height) in sizes {
            let pixels = width as usize * height as usize;
            let patterns = [
                (boundary_scene(pixels, 1), boundary_plane(pixels, 3)),
                (
                    lcg_bytes(pixels * 3, 0x1234_5678_9abc_def0),
                    lcg_bytes(pixels * 4, 0x0fed_cba9_8765_4321),
                ),
            ];
            for (scene, plane) in patterns {
                let (clean, _display) = gpu_compose(&gpu, &scene, Some(&plane), None, width, height);
                let expected = cpu_blend_plane(&scene, &plane, width, height);
                assert_eq!(
                    clean, expected,
                    "clean pass mismatch at {width}x{height}"
                );
                // No plane: the pass-through branch must preserve the scene.
                let (passthrough, _) = gpu_compose(&gpu, &scene, None, None, width, height);
                assert_eq!(
                    passthrough, scene,
                    "pass-through mismatch at {width}x{height}"
                );
            }
        }
    }

    #[test]
    fn headless_gpu_floating_pass_matches_cpu_byte_for_byte() {
        let Some(gpu) = gpu() else {
            panic!("no headless wgpu adapter available for the Metal composition test");
        };
        let sizes = [(7u32, 5u32), (16, 9), (13, 17), (1, 1), (256, 2)];
        for (width, height) in sizes {
            let pixels = width as usize * height as usize;
            let patterns = [
                (
                    boundary_scene(pixels, 2),
                    boundary_plane(pixels, 5),
                    boundary_plane(pixels, 1),
                ),
                (
                    lcg_bytes(pixels * 3, 0xdead_beef_cafe_1234),
                    lcg_bytes(pixels * 4, 0x1111_2222_3333_4444),
                    lcg_bytes(pixels * 4, 0x9999_8888_7777_6666),
                ),
            ];
            for (scene, plane, floating) in patterns {
                let (clean, display) =
                    gpu_compose(&gpu, &scene, Some(&plane), Some(&floating), width, height);
                let expected_clean = cpu_blend_plane(&scene, &plane, width, height);
                assert_eq!(
                    clean, expected_clean,
                    "clean pass mismatch at {width}x{height}"
                );
                let expected_display =
                    cpu_overlay_floating(&expected_clean, &floating, width, height);
                assert_eq!(
                    display, expected_display,
                    "floating display pass mismatch at {width}x{height}"
                );
                // Floating without a message plane still overlays the scene.
                let (clean_no_plane, display_no_plane) =
                    gpu_compose(&gpu, &scene, None, Some(&floating), width, height);
                assert_eq!(clean_no_plane, scene);
                let expected_no_plane = cpu_overlay_floating(&scene, &floating, width, height);
                assert_eq!(
                    display_no_plane, expected_no_plane,
                    "floating-only display mismatch at {width}x{height}"
                );
                // Clean frame without floating passes through unchanged.
                let (clean_plain, display_plain) =
                    gpu_compose(&gpu, &scene, Some(&plane), None, width, height);
                assert_eq!(display_plain, clean_plain, "display pass altered clean without floating");
            }
        }
    }
}
