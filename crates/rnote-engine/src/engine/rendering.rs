// Imports
use super::frame::{push_border, push_fill, rgba};
use crate::document::background::PatternStyle;
use crate::drawable::DrawableOnDoc;
use crate::engine::visual_debug;
use crate::store::StrokeKey;
use crate::store::chrono_comp::StrokeLayer;
use crate::{Document, Image, engine_view};
use crate::{Engine, WidgetFlags};
use kurbo::{Affine, Rect};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use piet::RenderContext;
use rnote_compose::ext::AabbExt;
use rnote_compose::{SplitOrder, color};
use rnote_frame::{Blend, Command, Frame, Texture};
use std::sync::LazyLock;
use std::time::Instant;
use tracing::error;

impl Engine {
    /// Update the background rendering for the current viewport.
    pub fn update_background_rendering_current_viewport(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        widget_flags.redraw = true;
        widget_flags
    }

    /// Update the content rendering for the current viewport.
    pub fn update_content_rendering_current_viewport(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        self.store.regenerate_rendering_in_viewport_threaded(
            self.engine_tasks_tx(),
            false,
            self.camera.viewport(),
            self.camera.image_scale(),
        );
        widget_flags.redraw = true;
        widget_flags
    }

    /// Update the content and background rendering for the current viewport.
    ///
    /// If the background pattern or zoom has changed, the background pattern needs to be regenerated first.
    pub fn update_rendering_current_viewport(&mut self) -> WidgetFlags {
        self.update_background_rendering_current_viewport()
            | self.update_content_rendering_current_viewport()
    }

    /// Clear the rendering of the entire engine (e.g. when it becomes off-screen).
    pub fn clear_rendering(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        self.store.clear_rendering();
        self.background_tile_texture.take();
        self.origin_indicator_texture.take();
        self.highlight_cache.get_mut().unwrap().take();
        for painting in self.watercolor.get_mut().unwrap().values_mut() {
            painting.clear_images();
        }
        widget_flags.redraw = true;
        widget_flags
    }

    /// Regenerate the background tile image, origin indicator and updates the background rendering.
    pub fn background_rendering_regenerate(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        let image_scale = self.camera.image_scale();
        let scale_factor = self.camera.scale_factor();

        if self.document.config.background.pattern == PatternStyle::None {
            self.background_tile_texture = None;
        } else {
            match self
                .document
                .config
                .background
                .gen_tile_image(image_scale)
                .and_then(|image| image.to_texture())
            {
                Ok(texture) => {
                    self.background_tile_texture = Some(texture);
                }
                Err(e) => {
                    error!("Regenerating background tile image failed, Err: {e:?}");
                    return widget_flags;
                }
            }
        }
        match gen_origin_indicator_image(scale_factor).and_then(|image| image.to_texture()) {
            Ok(texture) => {
                self.origin_indicator_texture = Some(texture);
            }
            Err(e) => {
                error!("Regenerating origin indicator image failed, Err: {e:?}");
                widget_flags.redraw = true;
                return widget_flags;
            }
        }

        widget_flags |= self.update_background_rendering_current_viewport();
        widget_flags.redraw = true;
        widget_flags
    }

    fn push_strokes(&self, frame: &mut Frame, transform: Affine) {
        let keys = self
            .store
            .stroke_keys_as_rendered_intersecting_bounds(self.camera.viewport());
        let watercolor = self
            .store
            .strokes_as_rendered_where(super::watercolor::is_watercolor);
        let (mut keys, mut watercolor) = (&keys[..], &watercolor[..]);
        let deadline = Instant::now() + super::watercolor::PAINTING_TIME;
        self.watercolor
            .lock()
            .unwrap()
            .retain(|&id, _| self.store.layers().index(id).is_some());

        for &page in self.store.split_off_layer(&mut keys, None, |&key| key) {
            self.store
                .push_stroke_key_to_frame(frame, page, transform, Blend::SourceOver);
        }
        self.store
            .split_off_layer(&mut watercolor, None, |&(key, _)| key);
        for layer in self.store.layers().iter().filter(|layer| layer.visible) {
            let id = Some(layer.id);
            let keys = self.store.split_off_layer(&mut keys, id, |&key| key);
            let watercolor = self
                .store
                .split_off_layer(&mut watercolor, id, |&(key, _)| key);
            let highlighter = keys.partition_point(|&key| {
                self.store.layer(key).unwrap_or_default() != StrokeLayer::Highlighter
            });
            let (keys, highlighter_keys) = keys.split_at(highlighter);

            let merged = self.push_back_strokes(frame, keys, transform);
            if let Err(err) = self.push_watercolor(frame, layer.id, watercolor, deadline, transform)
            {
                error!("Rendering watercolor failed: {err}");
            }
            if let Err(err) = self.push_highlights(frame, layer.id, merged, transform) {
                error!("Rendering merged highlights failed: {err}");
            }
            for &key in highlighter_keys {
                self.store
                    .push_stroke_key_to_frame(frame, key, transform, Blend::Multiply);
            }
        }
    }

    /// Returns the merged highlights and leaves out watercolor, which are both drawn as a whole.
    fn push_back_strokes(
        &self,
        frame: &mut Frame,
        keys: &[StrokeKey],
        transform: Affine,
    ) -> Vec<StrokeKey> {
        let mut merged = Vec::new();
        for &key in keys {
            let Some(stroke) = self.store.get_stroke_ref(key) else {
                continue;
            };
            if super::watercolor::is_watercolor(stroke) {
                continue;
            }
            if super::highlights::merged(stroke) {
                merged.push(key);
            } else if self.store.has_live_ink(key) {
                if let Err(err) = self.push_live_ink(frame, key, transform) {
                    error!("Rendering live ink failed: {err}");
                }
            } else {
                self.store
                    .push_stroke_key_to_frame(frame, key, transform, Blend::SourceOver);
            }
        }
        merged
    }

    /// Renders the entire engine (doc, pens, strokes, selection, ..) into a frame in surface coordinates.
    ///
    /// `surface_bounds` are the bounds of the canvas surface.
    pub fn render_frame(&self, surface_bounds: Aabb) -> Frame {
        let mut frame = Frame::default();
        // Snap the camera offset to physical pixels so 1:1 stroke textures don't land on
        // fractional pixels and get bilinearly blurred by the GPU sampler.
        let scale_factor = self.camera.scale_factor();
        let snapped_offset = (self.camera.offset() * scale_factor).round() / scale_factor;
        let transform = Affine::translate((-snapped_offset.x, -snapped_offset.y))
            * Affine::scale(self.camera.total_zoom());
        let doc_bounds = self.document.bounds();

        if !self.config.read().hide_page_shadow {
            self.push_document_shadow(&mut frame, transform);
        }

        frame.push(Command::PushClip(
            self.camera.transform_bounds(doc_bounds).to_kurbo_rect(),
        ));
        self.push_background(&mut frame, transform);
        self.push_format_borders(&mut frame, transform);

        self.push_strokes(&mut frame, transform);
        self.push_paper(&mut frame, transform);
        frame.push(Command::PopClip);

        self.push_origin_indicator(&mut frame, transform);

        if let Err(e) = self
            .penholder
            .draw_on_doc_to_frame(&mut frame, &engine_view!(self))
        {
            error!("Drawing the pens on the frame failed, Err: {e:?}");
        }

        if self.config.read().visual_debug {
            visual_debug::push_stroke_debug(&mut frame, self, transform);
            if let Err(e) = visual_debug::push_statistics(&mut frame, self, surface_bounds) {
                error!("Drawing the visual debug statistics failed, Err: {e:?}");
            }
        }

        frame
    }

    /// Pushes the blurred outset shadow of the document as nine slices of two cached textures.
    fn push_document_shadow(&self, frame: &mut Frame, transform: Affine) {
        let Some(textures) = &*SHADOW_TEXTURES else {
            return;
        };
        let Rect { x0, y0, x1, y1 } = self
            .document
            .bounds()
            .translate(Document::SHADOW_OFFSET)
            .to_kurbo_rect();
        let e = SHADOW_EXTENT.min((x1 - x0) * 0.5).min((y1 - y0) * 0.5);
        let mirror_x = Affine::new([-1.0, 0.0, 0.0, 1.0, x0 + x1, 0.0]);
        let mirror_y = Affine::new([1.0, 0.0, 0.0, -1.0, 0.0, y0 + y1]);
        let transpose = Affine::new([0.0, 1.0, 1.0, 0.0, 0.0, 0.0]);

        let corner = Rect::new(x0 - e, y0 - e, x0 + e, y0 + e);
        let top_edge = Rect::new(x0 + e, y0 - e, x1 - e, y0 + e);
        let left_edge_transposed = Rect::new(y0 + e, x0 - e, y1 - e, x0 + e);
        for (texture, rect, placement) in [
            (&textures.corner, corner, Affine::IDENTITY),
            (&textures.corner, corner, mirror_x),
            (&textures.corner, corner, mirror_y),
            (&textures.corner, corner, mirror_x * mirror_y),
            (&textures.edge, top_edge, Affine::IDENTITY),
            (&textures.edge, top_edge, mirror_y),
            (&textures.edge, left_edge_transposed, transpose),
            (&textures.edge, left_edge_transposed, mirror_x * transpose),
        ] {
            frame.push(Command::Texture {
                texture: texture.clone(),
                rect,
                transform: transform * placement,
                blend: Blend::SourceOver,
            });
        }
        frame.push(Command::Fill {
            rect: Rect::new(x0 + e, y0 + e, x1 - e, y1 - e),
            transform,
            color: rgba(Document::SHADOW_COLOR),
        });
    }

    fn push_background(&self, frame: &mut Frame, transform: Affine) {
        // Fill with background color just in case there is any space left between the tiles
        push_fill(
            frame,
            self.document.bounds(),
            transform,
            self.document.config.background.color,
        );

        if self.document.config.background.pattern != PatternStyle::None
            && let Some(texture) = &self.background_tile_texture
            && let Some(visible) = self.camera.viewport().intersection(&self.document.bounds())
        {
            for tile_bounds in visible.split_extended_origin_aligned(
                self.document.config.background.tile_size(),
                SplitOrder::default(),
            ) {
                frame.push(Command::Texture {
                    texture: texture.clone(),
                    rect: tile_bounds.to_kurbo_rect(),
                    transform,
                    blend: Blend::SourceOver,
                });
            }
        }
    }

    /// Lays the paper over the page and everything drawn on it.
    fn push_paper(&self, frame: &mut Frame, transform: Affine) {
        let pixel = 1.0 / self.camera.total_zoom();
        if let Some(paper) = self.document.config.background.paper_layer()
            && let Some(visible) = self
                .camera
                .viewport()
                .loosened(pixel)
                .intersection(&self.document.bounds())
        {
            frame.push(paper.command(visible, transform));
        }
    }

    fn push_format_borders(&self, frame: &mut Frame, transform: Affine) {
        if !self.document.config.format.show_borders {
            return;
        }
        let border_width = 1.0 / self.camera.total_zoom();
        let viewport = self.camera.viewport();

        let Some(visible) = viewport.intersection(&self.document.bounds()) else {
            return;
        };
        for page_bounds in visible.split_extended_origin_aligned(
            self.document.config.format.size(),
            SplitOrder::default(),
        ) {
            if page_bounds.intersects(&viewport) {
                push_border(
                    frame,
                    page_bounds,
                    border_width,
                    transform,
                    self.document.config.format.border_color,
                );
            }
        }
    }

    /// Draw the document origin indicator cross.
    fn push_origin_indicator(&self, frame: &mut Frame, transform: Affine) {
        if !self.document.config.format.show_origin_indicator {
            return;
        }
        if let Some(texture) = &self.origin_indicator_texture {
            frame.push(Command::Texture {
                texture: texture.clone(),
                rect: origin_indicator_bounds()
                    .scaled(Vector2::splat(1.0 / self.camera.total_zoom()))
                    .to_kurbo_rect(),
                transform,
                blend: Blend::SourceOver,
            });
        }
    }
}

/// How far the document shadow reaches out from (and fades in inside) the shadow rect, about 3 sigma.
const SHADOW_EXTENT: f64 = Document::SHADOW_WIDTH * 1.5;
/// Texture pixels per document unit; the blur is smooth enough to be magnified.
const SHADOW_TEXTURE_SCALE: f64 = 2.0;

/// The top left corner and a vertical strip across the top edge of the document shadow.
struct ShadowTextures {
    corner: Texture,
    edge: Texture,
}

static SHADOW_TEXTURES: LazyLock<Option<ShadowTextures>> = LazyLock::new(|| {
    // Like the GTK outset shadow, whose blur radius is twice the standard deviation.
    let blur_radius = Document::SHADOW_WIDTH * std::f64::consts::FRAC_1_SQRT_2;
    let size = (2.0 * SHADOW_EXTENT * SHADOW_TEXTURE_SCALE).ceil() as u32;
    // A rect big enough that its far edges don't fade the slices, which span `SHADOW_EXTENT` around the near edges.
    let rect = kurbo::Rect::new(0.0, 0.0, 3.0 * SHADOW_EXTENT, 3.0 * SHADOW_EXTENT);
    let render = |width, offset: kurbo::Vec2| -> anyhow::Result<Texture> {
        let pixels = rnote_render::render_raster(
            width,
            size,
            Affine::scale(SHADOW_TEXTURE_SCALE) * Affine::translate(offset),
            |cx| {
                cx.blurred_rect(
                    rect,
                    blur_radius,
                    &piet::Color::from(Document::SHADOW_COLOR),
                );
                Ok(())
            },
        )?;
        Ok(Texture::new(
            pixels.width,
            pixels.height,
            pixels.data.into(),
        ))
    };
    let textures = || -> anyhow::Result<ShadowTextures> {
        Ok(ShadowTextures {
            corner: render(size, kurbo::Vec2::splat(SHADOW_EXTENT))?,
            edge: render(
                1,
                kurbo::Vec2::new(0.5 / SHADOW_TEXTURE_SCALE - rect.center().x, SHADOW_EXTENT),
            )?,
        })
    };
    textures()
        .inspect_err(|e| error!("Generating the document shadow textures failed, Err: {e:?}"))
        .ok()
});

/// Origin indicator bounds in document coordinate space.
fn origin_indicator_bounds() -> Aabb {
    const SIZE: Vector2 = Vector2::splat(17.);
    Aabb::from_half_extents(Vector2::ZERO, SIZE * 0.5)
}

fn gen_origin_indicator_image(scale_factor: f64) -> anyhow::Result<Image> {
    const PATH_COLOR: piet::Color = color::GNOME_GREENS[4];
    const PATH_WIDTH: f64 = 1.5;
    let bounds = origin_indicator_bounds();

    Image::gen_with_piet(
        |piet_cx| {
            let path = kurbo::BezPath::from_iter([
                kurbo::PathEl::MoveTo(kurbo::Point::new(
                    bounds.mins[0] + PATH_WIDTH * 0.5,
                    bounds.mins[1] + PATH_WIDTH * 0.5,
                )),
                kurbo::PathEl::LineTo(kurbo::Point::new(
                    bounds.maxs[0] - PATH_WIDTH * 0.5,
                    bounds.maxs[1] - PATH_WIDTH * 0.5,
                )),
                kurbo::PathEl::MoveTo(kurbo::Point::new(
                    bounds.mins[0] + PATH_WIDTH * 0.5,
                    bounds.maxs[1] - PATH_WIDTH * 0.5,
                )),
                kurbo::PathEl::LineTo(kurbo::Point::new(
                    bounds.maxs[0] - PATH_WIDTH * 0.5,
                    bounds.mins[1] + PATH_WIDTH * 0.5,
                )),
            ]);
            piet_cx.stroke_styled(
                path,
                &PATH_COLOR,
                PATH_WIDTH,
                &piet::StrokeStyle::default().line_cap(piet::LineCap::Round),
            );
            Ok(())
        },
        bounds,
        scale_factor,
    )
}
