//! A merged highlighter paints all the outlines of one RGBA color with one fill.
//! Keep the underlying strokes separate for selection, erasing and undo.
use crate::strokes::Stroke;
use kurbo::Affine;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use piet::RenderContext;
use rnote_compose::{Color, PenPath, Style, shapes::Shapeable, style::smooth::SmoothOptions};
use rnote_frame::{Command, Frame};
use std::sync::{Arc, Weak};

fn options(stroke: &Stroke) -> Option<&SmoothOptions> {
    let style = match stroke {
        Stroke::BrushStroke(b) => &b.style,
        Stroke::ShapeStroke(s) => &s.style,
        _ => return None,
    };
    match style {
        Style::Smooth(o) if o.merge_highlights && o.stroke_color.is_some() => Some(o),
        _ => None,
    }
}

pub(super) fn merged(stroke: &Stroke) -> bool {
    options(stroke).is_some()
}

pub(super) fn draw(cx: &mut rnote_render::RenderCx, strokes: &[Arc<Stroke>]) {
    let mut groups: Vec<(Color, kurbo::BezPath)> = Vec::new();
    for stroke in strokes {
        let Some(opts) = options(stroke) else {
            continue;
        };
        let color = opts.stroke_color.unwrap();
        // Compare at file precision so reopening a document preserves grouping.
        let key = |c: Color| [c.r, c.g, c.b, c.a].map(|v| (v * 1000.).round() as i32);
        let index = groups
            .iter()
            .position(|(c, _)| key(*c) == key(color))
            .unwrap_or_else(|| {
                groups.push((color, kurbo::BezPath::new()));
                groups.len() - 1
            });
        let path = &mut groups[index].1;
        match stroke.as_ref() {
            Stroke::BrushStroke(b) => path.extend(b.path.ink_outline(opts)),
            Stroke::ShapeStroke(s) => {
                for part in PenPath::trace(s.shape.outline_path()) {
                    path.extend(part.ink_outline(opts));
                }
            }
            _ => unreachable!(),
        }
    }
    for (color, path) in groups {
        cx.fill(path, &Into::<piet::Color>::into(color));
    }
}

// StrokeStore uses Arc::make_mut. Weak references detect edits without retaining
// removed strokes or forcing a deep copy on every pen sample.
#[derive(Debug)]
pub(super) struct Cache {
    strokes: Vec<Weak<Stroke>>,
    transform: Affine,
    scale: f64,
    viewport: Aabb,
    commands: Vec<Command>,
}

impl super::Engine {
    pub(super) fn push_highlights(
        &self,
        frame: &mut Frame,
        strokes: Vec<Arc<Stroke>>,
        transform: Affine,
    ) -> anyhow::Result<()> {
        let mut cache = self.highlight_cache.lock().unwrap();
        let Some(first) = strokes.first() else {
            *cache = None;
            return Ok(());
        };
        let scale = self.camera.scale_factor();
        let viewport = self.camera.viewport();
        if let Some(old) = cache.as_ref()
            && old.transform == transform
            && old.scale == scale
            && old.viewport == viewport
            && old.strokes.len() == strokes.len()
            && old
                .strokes
                .iter()
                .zip(&strokes)
                .all(|(a, b)| a.as_ptr() == Arc::as_ptr(b))
        {
            frame.commands.extend_from_slice(&old.commands);
            return Ok(());
        }
        let bounds = strokes
            .iter()
            .skip(1)
            .fold(first.bounds(), |a, b| a.merged(&b.bounds()));
        let Some(bounds) = bounds.intersection(&viewport) else {
            return Ok(());
        };
        let screen = self.camera.transform_bounds(bounds).loosened(1.);
        let start = frame.commands.len();
        super::frame::push_rasterized(frame, screen, scale, |cx| {
            cx.transform(transform);
            draw(cx, &strokes);
            Ok(())
        })?;
        *cache = Some(Cache {
            strokes: strokes.iter().map(Arc::downgrade).collect(),
            transform,
            scale,
            viewport,
            commands: frame.commands[start..].to_vec(),
        });
        Ok(())
    }
}
