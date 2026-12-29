use super::geometry::{ClipStack, ScissorRect, SurfaceMapping, quad_corners};
use kurbo::{Affine, Rect};
use rnote_frame::{Blend, Command, Frame, TextureId};
use std::ops::Range;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    /// Clip space position.
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    /// Premultiplied, multiplied with the sampled texel.
    pub color: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Solid,
    Texture(TextureId),
    Paper(TextureId),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrawCall {
    pub blend: Blend,
    pub source: Source,
    pub scissor: ScissorRect,
    pub vertices: Range<u32>,
}

#[derive(Debug, Default)]
pub struct Batch {
    pub vertices: Vec<Vertex>,
    pub draws: Vec<DrawCall>,
}

const WHITE: [f32; 4] = [1.0; 4];
const QUAD_UVS: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

/// Converts `frame` to triangles in clip space, merging consecutive draws with equal state.
/// `base_clip_px` bounds all draws, in framebuffer pixels.
pub fn build(frame: &Frame, mapping: &SurfaceMapping, base_clip_px: Rect) -> Batch {
    let mut batch = Batch::default();
    let mut clips = ClipStack::new(base_clip_px);
    let clip_from_surface = mapping.clip_from_surface();
    for command in &frame.commands {
        match command {
            Command::Texture {
                texture,
                rect,
                transform,
                blend,
            } => {
                let scissor = ScissorRect::from_px(clips.current(), mapping.screen_px());
                let to_clip = clip_from_surface * *transform;
                batch.push_quad(
                    *rect,
                    QUAD_UVS,
                    to_clip,
                    WHITE,
                    *blend,
                    Source::Texture(texture.id),
                    scissor,
                );
            }
            Command::Fill {
                rect,
                transform,
                color,
            } => {
                let scissor = ScissorRect::from_px(clips.current(), mapping.screen_px());
                let to_clip = clip_from_surface * *transform;
                batch.push_quad(
                    *rect,
                    QUAD_UVS,
                    to_clip,
                    color.0,
                    Blend::SourceOver,
                    Source::Solid,
                    scissor,
                );
            }
            Command::Paper {
                texture,
                tile,
                strength,
                rect,
                transform,
            } => {
                let scissor = ScissorRect::from_px(clips.current(), mapping.screen_px());
                batch.push_quad(
                    *rect,
                    tile_uvs(*rect, *tile),
                    clip_from_surface * *transform,
                    [*strength; 4],
                    Blend::SourceOver,
                    Source::Paper(texture.id),
                    scissor,
                );
            }
            Command::PushClip(rect) => clips.push(mapping.rect_to_px(*rect)),
            Command::PopClip => clips.pop(),
        }
    }
    batch
}

/// Counted from the tile `rect` starts in, as `f32` has too few digits for positions far from the origin.
fn tile_uvs(rect: Rect, tile: f64) -> [[f32; 2]; 4] {
    let (x0, y0) = (rect.x0 / tile, rect.y0 / tile);
    let uv = |x: f64, y: f64| {
        [
            (x / tile - x0.floor()) as f32,
            (y / tile - y0.floor()) as f32,
        ]
    };
    [
        uv(rect.x0, rect.y0),
        uv(rect.x1, rect.y0),
        uv(rect.x1, rect.y1),
        uv(rect.x0, rect.y1),
    ]
}

impl Batch {
    #[allow(clippy::too_many_arguments)]
    fn push_quad(
        &mut self,
        rect: Rect,
        uvs: [[f32; 2]; 4],
        transform: Affine,
        color: [f32; 4],
        blend: Blend,
        source: Source,
        scissor: ScissorRect,
    ) {
        if scissor.is_empty() {
            return;
        }
        let corners = quad_corners(rect, transform);
        let start = self.vertices.len() as u32;
        self.vertices.extend([0, 1, 2, 0, 2, 3].map(|i| Vertex {
            pos: [corners[i].x as f32, corners[i].y as f32],
            uv: uvs[i],
            color,
        }));
        let end = self.vertices.len() as u32;
        match self.draws.last_mut() {
            Some(last)
                if last.blend == blend
                    && last.source == source
                    && last.scissor == scissor
                    && last.vertices.end == start =>
            {
                last.vertices.end = end;
            }
            _ => self.draws.push(DrawCall {
                blend,
                source,
                scissor,
                vertices: start..end,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point;
    use rnote_frame::{Rgba, Texture};
    use std::sync::Arc;

    fn mapping() -> SurfaceMapping {
        SurfaceMapping::new(Point::ZERO, 1.0, [100, 100])
    }

    fn full() -> Rect {
        Rect::new(0.0, 0.0, 100.0, 100.0)
    }

    fn fill(rect: Rect) -> Command {
        Command::Fill {
            rect,
            transform: Affine::IDENTITY,
            color: Rgba([1.0, 0.0, 0.0, 1.0]),
        }
    }

    fn texture(texture: &Texture, blend: Blend) -> Command {
        Command::Texture {
            texture: texture.clone(),
            rect: Rect::new(0.0, 0.0, 10.0, 10.0),
            transform: Affine::IDENTITY,
            blend,
        }
    }

    #[test]
    fn merges_consecutive_draws_with_equal_state() {
        let tex = Texture::new(1, 1, Arc::from([0u8; 4]));
        let frame = Frame {
            commands: vec![
                fill(full()),
                fill(full()),
                texture(&tex, Blend::SourceOver),
                texture(&tex, Blend::SourceOver),
                texture(&tex, Blend::Multiply),
            ],
        };
        let batch = build(&frame, &mapping(), full());
        assert_eq!(batch.vertices.len(), 30);
        let ranges: Vec<_> = batch.draws.iter().map(|d| d.vertices.clone()).collect();
        assert_eq!(ranges, vec![0..12, 12..24, 24..30]);
        assert_eq!(batch.draws[2].blend, Blend::Multiply);
    }

    #[test]
    fn clips_split_batches_and_skip_empty_scissors() {
        let frame = Frame {
            commands: vec![
                fill(full()),
                Command::PushClip(Rect::new(10.0, 10.0, 20.0, 20.0)),
                fill(full()),
                Command::PushClip(Rect::new(50.0, 50.0, 60.0, 60.0)),
                fill(full()),
                Command::PopClip,
                Command::PopClip,
                fill(full()),
            ],
        };
        let batch = build(&frame, &mapping(), full());
        let scissors: Vec<_> = batch.draws.iter().map(|d| d.scissor).collect();
        let whole = ScissorRect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let inner = ScissorRect {
            x: 10,
            y: 10,
            width: 10,
            height: 10,
        };
        assert_eq!(scissors, vec![whole, inner, whole]);
    }

    #[test]
    fn tiles_stay_in_place_when_the_visible_rect_moves() {
        let paper = Texture::mipmapped(2, vec![0; 16]);
        let uv_at = |rect: Rect, at: Point| {
            let frame = Frame {
                commands: vec![Command::Paper {
                    texture: paper.clone(),
                    tile: 512.0,
                    strength: 0.5,
                    rect,
                    transform: Affine::IDENTITY,
                }],
            };
            let vertices = build(&frame, &mapping(), full()).vertices;
            assert_eq!(vertices[0].color, [0.5; 4]);
            let (start, end) = (vertices[0].uv, vertices[2].uv);
            let along = |a: f32, b: f32, t: f64| f64::from(a) + f64::from(b - a) * t;
            [
                along(start[0], end[0], (at.x - rect.x0) / rect.width()),
                along(start[1], end[1], (at.y - rect.y0) / rect.height()),
            ]
            .map(|v| v.rem_euclid(1.0))
        };
        let at = Point::new(-1_000_000.0, 700.0);
        let before = uv_at(Rect::new(-1_000_300.0, 0.0, -999_000.0, 900.0), at);
        let panned = uv_at(Rect::new(-1_000_013.7, 611.1, -998_713.7, 1511.1), at);
        for (a, b) in before.iter().zip(panned) {
            assert!((a - b).abs() < 1e-4, "{before:?} {panned:?}");
        }
    }

    #[test]
    fn vertices_are_in_clip_space() {
        let frame = Frame {
            commands: vec![fill(full())],
        };
        let batch = build(&frame, &mapping(), full());
        assert_eq!(batch.vertices[0].pos, [-1.0, 1.0]);
        assert_eq!(batch.vertices[2].pos, [1.0, -1.0]);
    }
}
