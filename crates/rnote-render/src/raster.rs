use crate::context::{Backend, FillRule, Image};
use crate::{Pixels, RenderCx};
use kurbo::{Affine, BezPath, PathEl, Rect};
use piet::{Color, InterpolationMode, LineCap, LineJoin, StrokeStyle};
use std::sync::Arc;
use tiny_skia::{Mask, Paint, Pixmap, PixmapMut, PixmapPaint, Transform};

/// Renders `draw` into a new transparent pixel buffer of `width` x `height`,
/// with `transform` mapping user space to pixels.
pub fn render_raster(
    width: u32,
    height: u32,
    transform: Affine,
    draw: impl FnOnce(&mut RenderCx) -> anyhow::Result<()>,
) -> anyhow::Result<Pixels> {
    let mut pixmap = new_pixmap(width, height)?;
    let mut backend = RasterBackend {
        pixmap: pixmap.as_mut(),
        clip: None,
        saved: Vec::new(),
    };
    draw(&mut RenderCx::new(&mut backend, transform))?;
    Ok(into_pixels(pixmap))
}

/// Rasterizes a complete SVG document at its intrinsic size multiplied by `scale`.
pub fn rasterize_svg(svg: &str, scale: f64) -> anyhow::Result<Pixels> {
    let tree = crate::parse_svg(svg)?;
    let size = tree.size();
    let width = (size.width() as f64 * scale).round().max(1.0) as u32;
    let height = (size.height() as f64 * scale).round().max(1.0) as u32;
    let mut pixmap = new_pixmap(width, height)?;
    resvg::render(
        &tree,
        Transform::from_scale(scale as f32, scale as f32),
        &mut pixmap.as_mut(),
    );
    Ok(into_pixels(pixmap))
}

/// Rasterizes a region of an already parsed SVG tree. The region is in the
/// tree's user coordinates, so callers can reuse the parsed tree while panning.
pub fn rasterize_svg_tree_region(
    tree: &usvg::Tree,
    scale: f64,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> anyhow::Result<Pixels> {
    let width_px = (width * scale).ceil().max(1.0) as u32;
    let height_px = (height * scale).ceil().max(1.0) as u32;
    let mut pixmap = new_pixmap(width_px, height_px)?;
    let scale = scale as f32;
    let transform = Transform::from_scale(scale, scale)
        .post_translate(-(x as f32) * scale, -(y as f32) * scale);
    let root = tree.root();
    if walkable(root) && has_clip_layer(root) {
        render_canvas_bounded(root, transform, &mut pixmap.as_mut());
    } else {
        resvg::render(tree, transform, &mut pixmap.as_mut());
    }
    Ok(into_pixels(pixmap))
}

/// resvg sizes an isolated layer up to 5x the canvas on each axis, so a crop of a page-wide
/// clipped group costs up to 25x the crop. Clip and opacity are per-pixel, so those layers
/// are cut to the canvas here. Every other subtree is handed to resvg whole.
fn render_canvas_bounded(parent: &usvg::Group, ts: Transform, canvas: &mut PixmapMut) {
    for node in parent.children() {
        match node {
            usvg::Node::Group(group) if is_clip_layer(group) => {
                render_bounded_layer(group, ts.pre_concat(group.transform()), canvas)
            }
            usvg::Node::Group(group)
                if !group.should_isolate() && walkable(group) && has_clip_layer(group) =>
            {
                render_canvas_bounded(group, ts.pre_concat(group.transform()), canvas)
            }
            node => {
                // render_node shifts by the node's absolute bounds; cancel that to keep `ts`.
                // The parent is walkable, so the bounds exist.
                if let Some(bounds) = node.abs_layer_bounding_box() {
                    resvg::render_node(node, ts.pre_translate(bounds.x(), bounds.y()), canvas);
                }
            }
        }
    }
}

/// resvg::render_node skips horizontal and vertical paths, which have no fill bounds.
fn walkable(group: &usvg::Group) -> bool {
    group
        .children()
        .iter()
        .all(|node| node.abs_layer_bounding_box().is_some())
}

fn has_clip_layer(group: &usvg::Group) -> bool {
    group.children().iter().any(|node| {
        matches!(node, usvg::Node::Group(group) if is_clip_layer(group) || has_clip_layer(group))
    })
}

fn is_clip_layer(group: &usvg::Group) -> bool {
    group.should_isolate()
        && group.filters().is_empty()
        && group.mask().is_none()
        && group.blend_mode() == usvg::BlendMode::Normal
        && group.clip_path().is_none_or(is_plain_clip)
        && walkable(group)
}

fn is_plain_clip(clip: &usvg::ClipPath) -> bool {
    clip.clip_path().is_none_or(is_plain_clip)
        && clip.root().children().iter().all(|node| {
            matches!(node, usvg::Node::Path(path)
                if path.fill().is_none_or(|fill| matches!(fill.paint(), usvg::Paint::Color(_))))
        })
}

fn render_bounded_layer(group: &usvg::Group, ts: Transform, canvas: &mut PixmapMut) {
    let Some(bounds) = group.layer_bounding_box().transform(ts) else {
        return;
    };
    // Same 2px anti-aliasing margin as resvg.
    let x0 = (bounds.left().floor() - 2.).max(0.);
    let y0 = (bounds.top().floor() - 2.).max(0.);
    let x1 = (bounds.right().ceil() + 2.).min(canvas.width() as f32);
    let y1 = (bounds.bottom().ceil() + 2.).min(canvas.height() as f32);
    let Some(mut layer) = (x1 > x0 && y1 > y0)
        .then(|| Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32))
        .flatten()
    else {
        return;
    };
    let ts = Transform::from_translate(-x0, -y0).pre_concat(ts);
    render_canvas_bounded(group, ts, &mut layer.as_mut());
    if let Some(clip) = group.clip_path() {
        apply_plain_clip(clip, ts, &mut layer);
    }
    let paint = PixmapPaint {
        opacity: group.opacity().get(),
        ..PixmapPaint::default()
    };
    canvas.draw_pixmap(
        x0 as i32,
        y0 as i32,
        layer.as_ref(),
        &paint,
        Transform::identity(),
        None,
    );
}

/// resvg's clip algorithm, on a layer-sized buffer.
fn apply_plain_clip(clip: &usvg::ClipPath, ts: Transform, layer: &mut Pixmap) {
    let Some(mut clip_pixmap) = Pixmap::new(layer.width(), layer.height()) else {
        return;
    };
    clip_pixmap.fill(tiny_skia::Color::BLACK);
    let clip_ts = ts.pre_concat(clip.transform());
    for node in clip.root().children() {
        let usvg::Node::Path(path) = node else {
            continue;
        };
        let Some(fill) = path.fill().filter(|_| path.is_visible()) else {
            continue;
        };
        let (bounds, usvg::Paint::Color(c)) = (path.data().bounds(), fill.paint()) else {
            continue;
        };
        if bounds.width() == 0. || bounds.height() == 0. {
            continue;
        }
        let mut paint = Paint::default();
        paint.set_color_rgba8(c.red, c.green, c.blue, fill.opacity().to_u8());
        paint.anti_alias = path.rendering_mode().use_shape_antialiasing();
        paint.blend_mode = tiny_skia::BlendMode::Clear;
        let rule = match fill.rule() {
            usvg::FillRule::NonZero => tiny_skia::FillRule::Winding,
            usvg::FillRule::EvenOdd => tiny_skia::FillRule::EvenOdd,
        };
        clip_pixmap.fill_path(path.data(), &paint, rule, clip_ts, None);
    }
    if let Some(inner) = clip.clip_path() {
        apply_plain_clip(inner, ts, layer);
    }
    let mut mask = Mask::from_pixmap(clip_pixmap.as_ref(), tiny_skia::MaskType::Alpha);
    mask.invert();
    layer.apply_mask(&mask);
}

/// Largest pixel buffer ever allocated (256 MiB of RGBA8), so hostile sizes fail instead of aborting.
const MAX_PIXELS: u64 = 1 << 26;

fn new_pixmap(width: u32, height: u32) -> anyhow::Result<Pixmap> {
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        anyhow::bail!("pixel buffer size {width}x{height} exceeds the limit");
    }
    Pixmap::new(width, height)
        .ok_or_else(|| anyhow::anyhow!("invalid pixel buffer size {width}x{height}"))
}

fn into_pixels(pixmap: Pixmap) -> Pixels {
    Pixels {
        width: pixmap.width(),
        height: pixmap.height(),
        data: pixmap.take(),
    }
}

struct RasterBackend<'p> {
    pixmap: PixmapMut<'p>,
    clip: Option<Arc<Mask>>,
    saved: Vec<Option<Arc<Mask>>>,
}

impl Backend for RasterBackend<'_> {
    fn save(&mut self) {
        self.saved.push(self.clip.clone());
    }

    fn restore(&mut self) {
        if let Some(clip) = self.saved.pop() {
            self.clip = clip;
        }
    }

    fn clip(&mut self, path: &BezPath, transform: Affine) {
        let mut mask = match &self.clip {
            Some(mask) => Mask::clone(mask),
            None => {
                let Some(mut mask) = Mask::new(self.pixmap.width(), self.pixmap.height()) else {
                    return;
                };
                mask.data_mut().fill(255);
                mask
            }
        };
        match to_path(path) {
            Some(path) => mask.intersect_path(
                &path,
                tiny_skia::FillRule::Winding,
                true,
                to_transform(transform),
            ),
            None => mask.data_mut().fill(0),
        }
        self.clip = Some(Arc::new(mask));
    }

    fn fill(&mut self, path: &BezPath, color: Color, rule: FillRule, transform: Affine) {
        let Some(path) = to_path(path) else { return };
        let rule = match rule {
            FillRule::NonZero => tiny_skia::FillRule::Winding,
            FillRule::EvenOdd => tiny_skia::FillRule::EvenOdd,
        };
        let paint = solid_paint(color);
        self.pixmap.fill_path(
            &path,
            &paint,
            rule,
            to_transform(transform),
            self.clip.as_deref(),
        );
    }

    fn stroke(
        &mut self,
        path: &BezPath,
        color: Color,
        width: f64,
        style: &StrokeStyle,
        transform: Affine,
    ) {
        let Some(path) = to_path(path) else { return };
        let paint = solid_paint(color);
        let stroke = to_stroke(width, style);
        self.pixmap.stroke_path(
            &path,
            &paint,
            &stroke,
            to_transform(transform),
            self.clip.as_deref(),
        );
    }

    fn draw_image(
        &mut self,
        image: &Image,
        src: Rect,
        dst: Rect,
        interp: InterpolationMode,
        transform: Affine,
    ) {
        let (Some(dst_rect), false) = (to_rect(dst), src.is_zero_area()) else {
            return;
        };
        let quality = match interp {
            InterpolationMode::NearestNeighbor => tiny_skia::FilterQuality::Nearest,
            InterpolationMode::Bilinear => tiny_skia::FilterQuality::Bilinear,
        };
        let image_to_dst = Affine::translate(dst.origin().to_vec2())
            * Affine::scale_non_uniform(dst.width() / src.width(), dst.height() / src.height())
            * Affine::translate(-src.origin().to_vec2());
        let paint = Paint {
            shader: tiny_skia::Pattern::new(
                image.0.as_ref().as_ref(),
                tiny_skia::SpreadMode::Pad,
                quality,
                1.0,
                to_transform(image_to_dst),
            ),
            ..Default::default()
        };
        self.pixmap.fill_rect(
            dst_rect,
            &paint,
            to_transform(transform),
            self.clip.as_deref(),
        );
    }

    fn draw_svg(&mut self, svg: &str, dst: Rect, transform: Affine) -> anyhow::Result<()> {
        let tree = crate::parse_svg(svg)?;
        let size = tree.size();
        let fit = Affine::translate(dst.origin().to_vec2())
            * Affine::scale_non_uniform(
                dst.width() / size.width() as f64,
                dst.height() / size.height() as f64,
            );
        let ts = to_transform(transform * fit);
        match self.clip.as_deref() {
            None => resvg::render(&tree, ts, &mut self.pixmap),
            Some(mask) => {
                let mut layer = new_pixmap(self.pixmap.width(), self.pixmap.height())?;
                resvg::render(&tree, ts, &mut layer.as_mut());
                self.pixmap.draw_pixmap(
                    0,
                    0,
                    layer.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    Some(mask),
                );
            }
        }
        Ok(())
    }

    fn clear(&mut self, region: Option<Rect>, color: Color) {
        let (r, g, b, a) = color.as_rgba8();
        let color = tiny_skia::Color::from_rgba8(r, g, b, a);
        match region {
            None => self.pixmap.fill(color),
            Some(region) => {
                let Some(rect) = to_rect(region) else { return };
                let mut paint = Paint::default();
                paint.set_color(color);
                paint.blend_mode = tiny_skia::BlendMode::Source;
                self.pixmap
                    .fill_rect(rect, &paint, Transform::identity(), None);
            }
        }
    }
}

fn solid_paint(color: Color) -> Paint<'static> {
    let (r, g, b, a) = color.as_rgba8();
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint
}

fn to_transform(a: Affine) -> Transform {
    let [sx, ky, kx, sy, tx, ty] = a.as_coeffs().map(|c| c as f32);
    Transform::from_row(sx, ky, kx, sy, tx, ty)
}

fn to_rect(rect: Rect) -> Option<tiny_skia::Rect> {
    let rect = rect.abs();
    tiny_skia::Rect::from_ltrb(
        rect.x0 as f32,
        rect.y0 as f32,
        rect.x1 as f32,
        rect.y1 as f32,
    )
}

fn to_path(path: &BezPath) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    let p = |p: kurbo::Point| (p.x as f32, p.y as f32);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(a) => {
                let (x, y) = p(a);
                pb.move_to(x, y)
            }
            PathEl::LineTo(a) => {
                let (x, y) = p(a);
                pb.line_to(x, y)
            }
            PathEl::QuadTo(a, b) => {
                let ((x1, y1), (x, y)) = (p(a), p(b));
                pb.quad_to(x1, y1, x, y)
            }
            PathEl::CurveTo(a, b, c) => {
                let ((x1, y1), (x2, y2), (x, y)) = (p(a), p(b), p(c));
                pb.cubic_to(x1, y1, x2, y2, x, y)
            }
            PathEl::ClosePath => pb.close(),
        }
    }
    pb.finish()
}

fn to_stroke(width: f64, style: &StrokeStyle) -> tiny_skia::Stroke {
    let (line_join, miter_limit) = match style.line_join {
        LineJoin::Miter { limit } => (tiny_skia::LineJoin::Miter, limit as f32),
        LineJoin::Round => (
            tiny_skia::LineJoin::Round,
            LineJoin::DEFAULT_MITER_LIMIT as f32,
        ),
        LineJoin::Bevel => (
            tiny_skia::LineJoin::Bevel,
            LineJoin::DEFAULT_MITER_LIMIT as f32,
        ),
    };
    let line_cap = match style.line_cap {
        LineCap::Butt => tiny_skia::LineCap::Butt,
        LineCap::Round => tiny_skia::LineCap::Round,
        LineCap::Square => tiny_skia::LineCap::Square,
    };
    let mut dashes: Vec<f32> = style.dash_pattern.iter().map(|d| *d as f32).collect();
    if dashes.len() % 2 == 1 {
        dashes.extend_from_within(..);
    }
    tiny_skia::Stroke {
        width: width as f32,
        miter_limit,
        line_cap,
        line_join,
        dash: tiny_skia::StrokeDash::new(dashes, style.dash_offset as f32),
    }
}
