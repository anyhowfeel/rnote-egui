// Imports
use super::frame::{push_border, push_fill, push_rasterized};
use crate::drawable::DrawableOnDoc;
use crate::{Engine, engine_view};
use kurbo::Affine;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use piet::{RenderContext, Text, TextLayoutBuilder};
use rnote_compose::Color;
use rnote_compose::ext::{AabbExt, Vector2Ext};
use rnote_frame::Frame;

pub const COLOR_POS: Color = Color {
    r: 1.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};
pub const COLOR_STROKE_HITBOX: Color = Color {
    r: 0.0,
    g: 0.8,
    b: 0.2,
    a: 0.5,
};
pub const COLOR_STROKE_BOUNDS: Color = Color {
    r: 0.0,
    g: 0.8,
    b: 0.8,
    a: 1.0,
};
pub const COLOR_IMAGE_BOUNDS: Color = Color {
    r: 0.0,
    g: 0.5,
    b: 1.0,
    a: 1.0,
};
pub const COLOR_STROKE_RENDERING_DIRTY: Color = Color {
    r: 0.9,
    g: 0.0,
    b: 0.8,
    a: 0.10,
};
pub const COLOR_STROKE_RENDERING_BUSY: Color = Color {
    r: 0.0,
    g: 0.8,
    b: 1.0,
    a: 0.10,
};
pub const COLOR_SELECTOR_BOUNDS: Color = Color {
    r: 1.0,
    g: 0.0,
    b: 0.8,
    a: 1.0,
};
pub const COLOR_DOC_BOUNDS: Color = Color {
    r: 0.8,
    g: 0.0,
    b: 0.8,
    a: 1.0,
};

pub(crate) fn push_pos(
    frame: &mut Frame,
    pos: Vector2,
    color: Color,
    width: f64,
    transform: Affine,
) {
    push_fill(
        frame,
        Aabb::from_half_extents(pos, Vector2::splat(0.5 * width)),
        transform,
        color,
    );
}

/// Draw some engine statistics for debugging purposes.
pub(crate) fn push_statistics(
    frame: &mut Frame,
    engine: &Engine,
    surface_bounds: Aabb,
) -> anyhow::Result<()> {
    let text_bounds = Aabb::new(
        Vector2::new(
            surface_bounds.maxs[0] - 320.0,
            surface_bounds.mins[1] + 20.0,
        ),
        Vector2::new(
            surface_bounds.maxs[0] - 20.0,
            surface_bounds.mins[1] + 120.0,
        ),
    );

    let strokes_total = engine.store.keys_unordered();
    let strokes_in_viewport = engine
        .store
        .keys_unordered_intersecting_bounds(engine.camera.viewport());
    let selected_strokes = engine.store.selection_keys_unordered();
    let trashed_strokes = engine.store.trashed_keys_unordered();
    let strokes_hold_image = strokes_total
        .iter()
        .filter(|&&key| engine.store.holds_images(key))
        .count();

    let statistics_text_string = format!(
        "strokes in store:   {}\nstrokes in current viewport:   {}\nstrokes selected: {}\nstroke trashed: {}\nstrokes holding images: {}",
        strokes_total.len(),
        strokes_in_viewport.len(),
        selected_strokes.len(),
        trashed_strokes.len(),
        strokes_hold_image,
    );

    push_rasterized(
        frame,
        text_bounds,
        engine.camera.scale_factor(),
        |piet_cx| {
            let text_layout = piet_cx
                .text()
                .new_text_layout(statistics_text_string)
                .text_color(piet::Color::rgba(0.8, 1.0, 1.0, 1.0))
                .max_width(text_bounds.extents()[0] - 20.0)
                .alignment(piet::TextAlignment::End)
                .font(piet::FontFamily::MONOSPACE, 10.0)
                .build()
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;

            piet_cx.fill(
                text_bounds.to_kurbo_rect(),
                &piet::Color::rgba(0.1, 0.1, 0.1, 0.8),
            );
            piet_cx.draw_text(
                &text_layout,
                (text_bounds.mins + Vector2::splat(10.0)).to_kurbo_point(),
            );
            Ok(())
        },
    )
}

/// Draw stroke bounds, positions, etc. for visual debugging purposes.
pub(crate) fn push_stroke_debug(frame: &mut Frame, engine: &Engine, transform: Affine) {
    let viewport = engine.camera.viewport();
    let total_zoom = engine.camera.total_zoom();
    let border_widths = 1.0 / total_zoom;

    push_border(
        frame,
        engine.document.bounds(),
        border_widths,
        transform,
        COLOR_DOC_BOUNDS,
    );
    push_border(
        frame,
        viewport.tightened(2.0 / total_zoom),
        border_widths,
        transform,
        COLOR_STROKE_BOUNDS,
    );

    engine
        .store
        .push_debug_to_frame(frame, border_widths, transform);

    if let Some(bounds) = engine.penholder.bounds_on_doc(&engine_view!(engine)) {
        push_border(
            frame,
            bounds,
            border_widths,
            transform,
            COLOR_SELECTOR_BOUNDS,
        );
    }
}
