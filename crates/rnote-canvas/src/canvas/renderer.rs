use super::batch::{self, DrawCall, Source, Vertex};
use super::geometry::SurfaceMapping;
use super::texture_cache::TextureCache;
use eframe::egui;
use eframe::egui_wgpu::{self, wgpu};
use kurbo::{Point, Rect};
use rnote_frame::{Blend, Command, Frame, Texture};
use std::sync::OnceLock;
use wgpu::util::DeviceExt as _;

/// Small, since the engine gives pen overlays a new texture every frame.
const MAX_IDLE_FRAMES: u64 = 2;

/// Premultiplied multiply: `dst * src + dst * (1 - src_a)`.
///
/// The full separable multiply also adds `src * (1 - dst_a)`, which vanishes on the opaque
/// document background the engine always draws first.
const MULTIPLY: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Dst,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::OVER,
};

/// Inverts destination RGB (`1 - dst`) weighted by premultiplied white mask alpha:
/// `src_a * (1 - dst) + (1 - src_a) * dst`.
const INVERT: wgpu::BlendState = wgpu::BlendState {
    color: wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::OneMinusDst,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    },
    alpha: wgpu::BlendComponent::OVER,
};

fn blend_state(blend: Blend) -> wgpu::BlendState {
    match blend {
        Blend::SourceOver => wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        Blend::Multiply => MULTIPLY,
        Blend::Invert => INVERT,
    }
}

/// What is drawn below the paper, for its shader to read. As large as the screen.
struct BelowPaper {
    size: [u32; 2],
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

/// Long-lived GPU state, stored in egui-wgpu's callback resources.
pub struct CanvasResources {
    source_over: wgpu::RenderPipeline,
    multiply: wgpu::RenderPipeline,
    invert: wgpu::RenderPipeline,
    paper: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    tile_sampler: wgpu::Sampler,
    solid: wgpu::BindGroup,
    target_format: wgpu::TextureFormat,
    below_paper: Option<(u64, BelowPaper)>,
    textures: TextureCache<wgpu::BindGroup>,
}

impl CanvasResources {
    pub fn install(render_state: &egui_wgpu::RenderState) {
        let resources = Self::new(
            &render_state.device,
            &render_state.queue,
            render_state.target_format,
        );
        render_state
            .renderer
            .write()
            .callback_resources
            .insert(resources);
    }

    fn new(device: &wgpu::Device, queue: &wgpu::Queue, target_format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rnote_canvas_texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rnote_canvas"),
            bind_group_layouts: &[Some(&bind_group_layout), Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let [fragment_entry, paper_entry] = if target_format.is_srgb() {
            ["fs_linear_framebuffer", "fs_paper_linear_framebuffer"]
        } else {
            ["fs_gamma_framebuffer", "fs_paper_gamma_framebuffer"]
        };
        let pipeline = |entry_point: &str, blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("rnote_canvas"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: size_of::<Vertex>() as wgpu::BufferAddress,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4],
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry_point),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rnote_canvas"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let tile_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rnote_canvas_tile"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let white = Texture::new(1, 1, std::sync::Arc::from([255u8; 4]));
        let solid = create_bind_group(device, queue, &bind_group_layout, &sampler, &white);
        Self {
            source_over: pipeline(fragment_entry, blend_state(Blend::SourceOver)),
            multiply: pipeline(fragment_entry, blend_state(Blend::Multiply)),
            invert: pipeline(fragment_entry, blend_state(Blend::Invert)),
            paper: pipeline(paper_entry, wgpu::BlendState::REPLACE),
            bind_group_layout,
            sampler,
            tile_sampler,
            solid,
            target_format,
            below_paper: None,
            textures: TextureCache::new(MAX_IDLE_FRAMES),
        }
    }

    fn pipeline(&self, draw: &DrawCall) -> &wgpu::RenderPipeline {
        match (draw.source, draw.blend) {
            (Source::Paper(_), _) => &self.paper,
            (_, Blend::SourceOver) => &self.source_over,
            (_, Blend::Multiply) => &self.multiply,
            (_, Blend::Invert) => &self.invert,
        }
    }

    fn bind_group(&self, source: Source) -> Option<&wgpu::BindGroup> {
        match source {
            Source::Solid => Some(&self.solid),
            Source::Texture(id) | Source::Paper(id) => self.textures.get(id),
        }
    }

    fn draw(
        &self,
        render_pass: &mut wgpu::RenderPass<'_>,
        vertices: &wgpu::Buffer,
        draws: &[DrawCall],
        below_paper: Option<&wgpu::BindGroup>,
    ) {
        render_pass.set_vertex_buffer(0, vertices.slice(..));
        // The layout has it, but only the paper uses it.
        render_pass.set_bind_group(1, &self.solid, &[]);
        for draw in draws {
            let Some(bind_group) = self.bind_group(draw.source) else {
                continue;
            };
            render_pass.set_pipeline(self.pipeline(draw));
            render_pass.set_bind_group(0, bind_group, &[]);
            if matches!(draw.source, Source::Paper(_)) {
                // Never replace the canvas with a sample from the placeholder texture.
                let Some(below) = below_paper else { continue };
                render_pass.set_bind_group(1, below, &[]);
            }
            let s = draw.scissor;
            render_pass.set_scissor_rect(s.x, s.y, s.width, s.height);
            render_pass.draw(draw.vertices.clone(), 0..1);
        }
    }

    /// Draws what is below the paper into a texture, as a shader can not read its own target.
    fn draw_below_paper(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        size: [u32; 2],
        vertices: &wgpu::Buffer,
        draws: &[DrawCall],
        frame_nr: u64,
    ) -> wgpu::BindGroup {
        // A second canvas in the same frame must not overwrite the first one's pixels.
        let below = match self.below_paper.take() {
            Some((last, below)) if last != frame_nr && below.size == size => below,
            _ => self.create_below_paper(device, size),
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("rnote_canvas_below_paper"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &below.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations::default(),
            })],
            ..Default::default()
        });
        self.draw(&mut pass, vertices, draws, None);
        drop(pass);
        let binding = below.bind_group.clone();
        self.below_paper = Some((frame_nr, below));
        binding
    }

    fn create_below_paper(&self, device: &wgpu::Device, size: [u32; 2]) -> BelowPaper {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("rnote_canvas_below_paper"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = bind_view(device, &self.bind_group_layout, &self.sampler, &view);
        BelowPaper {
            size,
            view,
            bind_group,
        }
    }

    fn upload_textures(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &Frame,
        now: u64,
    ) {
        let max_dim = device.limits().max_texture_dimension_2d;
        for command in &frame.commands {
            let (texture, sampler) = match command {
                Command::Texture { texture, .. } => (texture, &self.sampler),
                Command::Paper { texture, .. } => (texture, &self.tile_sampler),
                _ => continue,
            };
            if texture.width == 0
                || texture.height == 0
                || texture.width.max(texture.height) > max_dim
            {
                tracing::warn!(
                    "skipping texture of size {}x{}, limit is {max_dim}",
                    texture.width,
                    texture.height
                );
                continue;
            }
            let layout = &self.bind_group_layout;
            self.textures.touch_or_insert_with(texture.id, now, || {
                create_bind_group(device, queue, layout, sampler, texture)
            });
        }
        self.textures.evict(now);
    }
}

fn create_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    texture: &Texture,
) -> wgpu::BindGroup {
    let gpu_texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("rnote_canvas"),
            size: wgpu::Extent3d {
                width: texture.width,
                height: texture.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: texture.mip_levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &texture.pixels,
    );
    let view = gpu_texture.create_view(&wgpu::TextureViewDescriptor::default());
    bind_view(device, layout, sampler, &view)
}

fn bind_view(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rnote_canvas"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

/// Paints one [`Frame`] into the canvas rect during egui's render pass.
pub struct CanvasCallback {
    frame: Frame,
    canvas_rect: egui::Rect,
    clip_rect: egui::Rect,
    frame_nr: u64,
    prepared: OnceLock<Prepared>,
}

struct Prepared {
    // All callbacks prepare before any paint. A stylus overlay has no paper of its own.
    below_paper: Option<wgpu::BindGroup>,
    vertices: Option<wgpu::Buffer>,
    draws: Vec<DrawCall>,
}

impl CanvasCallback {
    pub fn new(
        frame: Frame,
        canvas_rect: egui::Rect,
        clip_rect: egui::Rect,
        frame_nr: u64,
    ) -> Self {
        Self {
            frame,
            canvas_rect,
            clip_rect: clip_rect.intersect(canvas_rect),
            frame_nr,
            prepared: OnceLock::new(),
        }
    }
}

impl egui_wgpu::CallbackTrait for CanvasCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(canvas) = resources.get_mut::<CanvasResources>() else {
            tracing::error!("canvas resources not installed");
            return Vec::new();
        };
        canvas.upload_textures(device, queue, &self.frame, self.frame_nr);

        let ppp = f64::from(screen.pixels_per_point);
        let origin = Point::new(
            f64::from(self.canvas_rect.min.x),
            f64::from(self.canvas_rect.min.y),
        );
        let mapping = SurfaceMapping::new(origin, ppp, screen.size_in_pixels);
        let clip = self.clip_rect;
        let base_clip_px = Rect::new(
            f64::from(clip.min.x) * ppp,
            f64::from(clip.min.y) * ppp,
            f64::from(clip.max.x) * ppp,
            f64::from(clip.max.y) * ppp,
        );
        let batch = batch::build(&self.frame, &mapping, base_clip_px);
        let vertices = (!batch.vertices.is_empty()).then(|| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("rnote_canvas_vertices"),
                contents: bytemuck::cast_slice(&batch.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });
        let paper = |draw: &DrawCall| matches!(draw.source, Source::Paper(_));
        let below_paper = if let (Some(vertices), Some(paper)) =
            (&vertices, batch.draws.iter().position(paper))
        {
            let below = &batch.draws[..paper];
            Some(canvas.draw_below_paper(
                device,
                encoder,
                screen.size_in_pixels,
                vertices,
                below,
                self.frame_nr,
            ))
        } else {
            if canvas
                .below_paper
                .as_ref()
                .is_some_and(|(last, _)| *last != self.frame_nr)
            {
                canvas.below_paper = None;
            }
            None
        };
        let _ = self.prepared.set(Prepared {
            below_paper,
            vertices,
            draws: batch.draws,
        });
        Vec::new()
    }

    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        resources: &egui_wgpu::CallbackResources,
    ) {
        let (Some(canvas), Some(prepared)) =
            (resources.get::<CanvasResources>(), self.prepared.get())
        else {
            return;
        };
        let Some(vertices) = &prepared.vertices else {
            return;
        };
        let [width, height] = info.screen_size_px;
        render_pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
        canvas.draw(
            render_pass,
            vertices,
            &prepared.draws,
            prepared.below_paper.as_ref(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn factor(factor: wgpu::BlendFactor, src: [f32; 4], dst: [f32; 4], channel: usize) -> f32 {
        use wgpu::BlendFactor as F;
        match factor {
            F::Zero => 0.0,
            F::One => 1.0,
            F::Src => src[channel],
            F::Dst => dst[channel],
            F::SrcAlpha => src[3],
            F::DstAlpha => dst[3],
            F::OneMinusSrcAlpha => 1.0 - src[3],
            F::OneMinusDstAlpha => 1.0 - dst[3],
            other => unimplemented!("{other:?}"),
        }
    }

    fn apply(state: wgpu::BlendState, src: [f32; 4], dst: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|c| {
            let component = if c == 3 { state.alpha } else { state.color };
            assert_eq!(component.operation, wgpu::BlendOperation::Add);
            src[c] * factor(component.src_factor, src, dst, c)
                + dst[c] * factor(component.dst_factor, src, dst, c)
        })
    }

    fn assert_close(a: [f32; 4], b: [f32; 4]) {
        assert!(
            a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6),
            "{a:?} != {b:?}"
        );
    }

    #[test]
    fn multiply_matches_premultiplied_formula() {
        let src = [0.4, 0.3, 0.1, 0.5];
        let dst = [0.8, 0.6, 1.0, 1.0];
        let expected: [f32; 4] = std::array::from_fn(|c| {
            if c == 3 {
                src[3] + dst[3] * (1.0 - src[3])
            } else {
                dst[c] * src[c] + dst[c] * (1.0 - src[3])
            }
        });
        assert_close(apply(blend_state(Blend::Multiply), src, dst), expected);
    }

    #[test]
    fn multiply_with_opaque_source_multiplies_colors() {
        let src = [1.0, 0.9, 0.2, 1.0];
        let dst = [0.5, 0.5, 0.5, 1.0];
        assert_close(
            apply(blend_state(Blend::Multiply), src, dst),
            [0.5, 0.45, 0.1, 1.0],
        );
    }

    #[test]
    fn multiply_with_white_or_transparent_source_keeps_destination() {
        let dst = [0.3, 0.6, 0.9, 1.0];
        let state = blend_state(Blend::Multiply);
        assert_close(apply(state, [1.0; 4], dst), dst);
        assert_close(apply(state, [0.0; 4], dst), dst);
    }

    #[test]
    fn source_over_is_premultiplied() {
        let src = [0.25, 0.0, 0.0, 0.5];
        let dst = [0.0, 0.0, 1.0, 1.0];
        assert_close(
            apply(blend_state(Blend::SourceOver), src, dst),
            [0.25, 0.0, 0.5, 1.0],
        );
    }

    /// The pixels of a frame that covers the whole target. `None` on machines without a GPU.
    fn paint_offscreen(
        frame: Frame,
        [width, height]: [u32; 2],
        with_cursor: bool,
    ) -> Option<Vec<u8>> {
        use egui_wgpu::CallbackTrait as _;
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let instance = wgpu::Instance::default();
        let adapter =
            futures::executor::block_on(instance.request_adapter(&Default::default())).ok()?;
        let (device, queue) =
            futures::executor::block_on(adapter.request_device(&Default::default())).ok()?;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let mut resources = egui_wgpu::CallbackResources::default();
        resources.insert(CanvasResources::new(&device, &queue, format));
        let rect =
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width as f32, height as f32));
        let callback = CanvasCallback::new(frame, rect, rect, 1);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point: 1.0,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        callback.prepare(&device, &queue, &screen, &mut encoder, &mut resources);
        // egui prepares every callback before it paints any of them.
        let cursor = with_cursor.then(|| {
            let mut mask = Frame::default();
            mask.push(Command::Texture {
                texture: Texture::new(1, 1, [255; 4].into()),
                rect: Rect::new(0., 0., 4., 4.),
                transform: kurbo::Affine::IDENTITY,
                blend: Blend::Invert,
            });
            let cursor = CanvasCallback::new(mask, rect, rect, 1);
            cursor.prepare(&device, &queue, &screen, &mut encoder, &mut resources);
            cursor
        });
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations::default(),
            })],
            ..Default::default()
        });
        let info = egui::PaintCallbackInfo {
            viewport: rect,
            clip_rect: rect,
            pixels_per_point: 1.0,
            screen_size_px: [width, height],
        };
        let mut pass = pass.forget_lifetime();
        callback.paint(info.clone(), &mut pass, &resources);
        if let Some(cursor) = cursor {
            cursor.paint(info, &mut pass, &resources);
        }
        drop(pass);

        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(width * height * 4),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4),
                    rows_per_image: None,
                },
            },
            target.size(),
        );
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        Some(buffer.slice(..).get_mapped_range().ok()?.to_vec())
    }

    #[test]
    fn inverted_stylus_cursor_preserves_paper_and_ink() {
        let mut frame = Frame::default();
        let rect = Rect::new(0., 0., 64., 64.);
        let transform = kurbo::Affine::IDENTITY;
        frame.push(Command::Fill {
            rect,
            transform,
            color: rnote_frame::Rgba([1.; 4]),
        });
        frame.push(Command::Fill {
            rect: Rect::new(8., 8., 56., 12.),
            transform,
            color: rnote_frame::Rgba([1., 0., 0., 1.]),
        });
        frame.push(Command::Paper {
            texture: Texture::mipmapped(1, vec![0, 0, 128, 255]),
            tile: 16.,
            strength: 1.,
            rect,
            transform,
        });
        let Some(pixels) = paint_offscreen(frame, [64; 2], true) else {
            eprintln!("skipped, there is no GPU");
            return;
        };
        let pixel = |x: usize, y: usize| &pixels[(y * 64 + x) * 4..(y * 64 + x + 1) * 4];
        assert_eq!(pixel(32, 32), [255; 4], "paper");
        assert_eq!(pixel(32, 10), [255, 0, 0, 255], "ink");
        assert_eq!(pixel(1, 1), [0, 0, 0, 255], "cursor");
    }

    #[test]
    fn canvas_shows_the_paper_like_exported_images() {
        use parry2d_f64::bounding_volume::Aabb;
        use parry2d_f64::math::Vector2;
        use rnote_engine::document::{Background, Paper};
        use rnote_engine::engine::strokecontent::StrokeContent;

        let background = Background {
            paper: Paper::ColdPress,
            paper_strength: 1.0,
            // Dark enough for the hairs in dark paint.
            color: rnote_compose::Color::new(0.2, 0.1, 0.05, 1.0),
            ..Default::default()
        };
        let layer = background.paper_layer().unwrap();
        // Rows of 512 pixels have the alignment that copying to a buffer needs.
        let size = 512;
        for scale in [0.2, 0.5, 1.0, 1.8, 4.0] {
            let mins = Vector2::new(-333.0, 471.0);
            let page = Aabb::new(mins, mins + Vector2::splat(f64::from(size) / scale));
            let rect = Rect::new(page.mins.x, page.mins.y, page.maxs.x, page.maxs.y);
            let transform = kurbo::Affine::scale(scale) * kurbo::Affine::translate((333.0, -471.0));
            let mut frame = Frame::default();
            frame.push(Command::Fill {
                rect,
                transform,
                color: rnote_frame::Rgba([0.2, 0.1, 0.05, 1.0]),
            });
            frame.push(Command::Paper {
                texture: layer.tile.clone(),
                tile: Paper::TILE_SIZE,
                strength: layer.strength,
                rect,
                transform,
            });
            let Some(canvas) = paint_offscreen(frame, [size; 2], false) else {
                eprintln!("skipped, there is no GPU");
                return;
            };
            let exported = StrokeContent::default()
                .with_bounds(page)
                .with_background(background)
                .gen_image_on_paper(true, false, false, 0.0, scale)
                .unwrap()
                .unwrap();
            let largest = canvas
                .iter()
                .zip(exported.data.iter())
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            assert!(largest <= Some(2), "{largest:?} at a scale of {scale}");
        }
    }
}
