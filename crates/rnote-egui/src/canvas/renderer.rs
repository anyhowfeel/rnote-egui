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

/// Long-lived GPU state, stored in egui-wgpu's callback resources.
pub struct CanvasResources {
    source_over: wgpu::RenderPipeline,
    multiply: wgpu::RenderPipeline,
    invert: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    solid: wgpu::BindGroup,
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
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let fragment_entry = if target_format.is_srgb() {
            "fs_linear_framebuffer"
        } else {
            "fs_gamma_framebuffer"
        };
        let pipeline = |blend: Blend| {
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
                    entry_point: Some(fragment_entry),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(blend_state(blend)),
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
        let white = Texture::new(1, 1, std::sync::Arc::from([255u8; 4]));
        let solid = create_bind_group(device, queue, &bind_group_layout, &sampler, &white);
        Self {
            source_over: pipeline(Blend::SourceOver),
            multiply: pipeline(Blend::Multiply),
            invert: pipeline(Blend::Invert),
            bind_group_layout,
            sampler,
            solid,
            textures: TextureCache::new(MAX_IDLE_FRAMES),
        }
    }

    fn pipeline(&self, blend: Blend) -> &wgpu::RenderPipeline {
        match blend {
            Blend::SourceOver => &self.source_over,
            Blend::Multiply => &self.multiply,
            Blend::Invert => &self.invert,
        }
    }

    fn bind_group(&self, source: Source) -> Option<&wgpu::BindGroup> {
        match source {
            Source::Solid => Some(&self.solid),
            Source::Texture(id) => self.textures.get(id),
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
            let Command::Texture { texture, .. } = command else {
                continue;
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
            let (layout, sampler) = (&self.bind_group_layout, &self.sampler);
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
            mip_level_count: 1,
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
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rnote_canvas"),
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
        _encoder: &mut wgpu::CommandEncoder,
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
        let _ = self.prepared.set(Prepared {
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
        render_pass.set_vertex_buffer(0, vertices.slice(..));
        for draw in &prepared.draws {
            let Some(bind_group) = canvas.bind_group(draw.source) else {
                continue;
            };
            render_pass.set_pipeline(canvas.pipeline(draw.blend));
            render_pass.set_bind_group(0, bind_group, &[]);
            let s = draw.scissor;
            render_pass.set_scissor_rect(s.x, s.y, s.width, s.height);
            render_pass.draw(draw.vertices.clone(), 0..1);
        }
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
}
