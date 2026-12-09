use crate::RenderCx;
use crate::context::{Backend, FillRule, Image};
use crate::text::{TextRun, embolden_width, xml_escape};
use base64::Engine;
use kurbo::{Affine, BezPath, Rect};
use piet::{Color, InterpolationMode, LineCap, LineJoin, StrokeStyle};
use std::cell::Cell;
use std::fmt::Write;
use std::hash::BuildHasher;

thread_local! {
    static TEXT_AS_TEXT: Cell<bool> = const { Cell::new(false) };
}

/// Runs `draw` against an SVG target and returns the resulting SVG fragment (no root element),
/// in user space coordinates. Text is emitted as glyph outlines, or as `<text>` inside [with_svg_text].
pub fn render_svg(
    draw: impl FnOnce(&mut RenderCx) -> anyhow::Result<()>,
) -> anyhow::Result<String> {
    let mut backend = SvgBackend {
        text_as_text: TEXT_AS_TEXT.get(),
        ..Default::default()
    };
    draw(&mut RenderCx::new(&mut backend, Affine::IDENTITY))?;
    Ok(backend.finish())
}

/// Runs `f` with [render_svg] on the current thread writing text as SVG `<text>` elements,
/// positioned per cluster, instead of glyph outlines. Meant for SVGs that become PDFs
/// ([crate::svg_pages_to_pdf]), where the text then stays selectable.
pub fn with_svg_text<R>(f: impl FnOnce() -> R) -> R {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEXT_AS_TEXT.set(self.0);
        }
    }
    let _restore = Restore(TEXT_AS_TEXT.replace(true));
    f()
}

#[derive(Default)]
struct SvgBackend {
    out: String,
    open_groups: usize,
    saved: Vec<usize>,
    id_prefix: Option<String>,
    next_id: usize,
    text_as_text: bool,
}

impl SvgBackend {
    fn finish(mut self) -> String {
        self.close_groups(0);
        self.out
    }

    fn close_groups(&mut self, keep: usize) {
        while self.open_groups > keep {
            self.out.push_str("</g>");
            self.open_groups -= 1;
        }
    }

    /// Ids unique across fragments, because fragments of separate renders get merged into one document.
    fn new_id(&mut self) -> String {
        let prefix = self.id_prefix.get_or_insert_with(|| {
            let random = std::collections::hash_map::RandomState::new().hash_one(0u8);
            format!("rr{:08x}", random as u32)
        });
        let id = format!("{prefix}-{}", self.next_id);
        self.next_id += 1;
        id
    }
}

impl Backend for SvgBackend {
    fn save(&mut self) {
        self.saved.push(self.open_groups);
    }

    fn restore(&mut self) {
        if let Some(keep) = self.saved.pop() {
            self.close_groups(keep);
        }
    }

    fn clip(&mut self, path: &BezPath, transform: Affine) {
        let id = self.new_id();
        let _ = write!(
            self.out,
            r#"<clipPath id="{id}" clipPathUnits="userSpaceOnUse"><path d="{}"{}/></clipPath><g clip-path="url(#{id})">"#,
            path.to_svg(),
            transform_attr(transform),
        );
        self.open_groups += 1;
    }

    fn fill(&mut self, path: &BezPath, color: Color, rule: FillRule, transform: Affine) {
        let rule = match rule {
            FillRule::NonZero => "",
            FillRule::EvenOdd => r#" fill-rule="evenodd""#,
        };
        let _ = write!(
            self.out,
            r#"<path d="{}"{}{}{rule}/>"#,
            path.to_svg(),
            paint_attrs("fill", color),
            transform_attr(transform),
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
        let _ = write!(
            self.out,
            r#"<path d="{}" fill="none"{} stroke-width="{width}"{}{}/>"#,
            path.to_svg(),
            paint_attrs("stroke", color),
            stroke_style_attrs(style),
            transform_attr(transform),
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
        let full = Rect::new(0.0, 0.0, image.0.width() as f64, image.0.height() as f64);
        let src = src.intersect(full);
        let cropped;
        let pixmap = if src == full {
            image.0.as_ref()
        } else {
            let Some(rect) = tiny_skia::IntRect::from_xywh(
                src.x0 as i32,
                src.y0 as i32,
                src.width().round() as u32,
                src.height().round() as u32,
            )
            .and_then(|r| image.0.clone_rect(r)) else {
                return;
            };
            cropped = rect;
            &cropped
        };
        let Ok(png) = pixmap.encode_png() else { return };
        let rendering = match interp {
            InterpolationMode::NearestNeighbor => r#" image-rendering="optimizeSpeed""#,
            InterpolationMode::Bilinear => "",
        };
        let dst = dst.abs();
        let _ = write!(
            self.out,
            r#"<image x="{}" y="{}" width="{}" height="{}" preserveAspectRatio="none"{rendering}{} href="data:image/png;base64,{}"/>"#,
            dst.x0,
            dst.y0,
            dst.width(),
            dst.height(),
            transform_attr(transform),
            base64::engine::general_purpose::STANDARD.encode(png),
        );
    }

    fn draw_svg(&mut self, svg: &str, dst: Rect, transform: Affine) -> anyhow::Result<()> {
        let dst = dst.abs();
        let _ = write!(
            self.out,
            r#"<image x="{}" y="{}" width="{}" height="{}" preserveAspectRatio="none"{} href="data:image/svg+xml;base64,{}"/>"#,
            dst.x0,
            dst.y0,
            dst.width(),
            dst.height(),
            transform_attr(transform),
            base64::engine::general_purpose::STANDARD.encode(svg),
        );
        Ok(())
    }

    fn emits_text(&self) -> bool {
        self.text_as_text
    }

    fn draw_text_run(&mut self, run: &TextRun, transform: Affine) {
        let skew = Affine::new([1.0, 0.0, run.skew, 1.0, -run.skew * run.baseline, 0.0]);
        let _ = write!(
            self.out,
            r#"<text xml:space="preserve" font-family="'{}'" font-size="{}" font-weight="{}"{}"#,
            xml_escape(&run.family),
            run.size,
            run.weight,
            if run.italic {
                r#" font-style="italic""#
            } else {
                ""
            },
        );
        if !run.variations.is_empty() {
            let settings: Vec<String> = run
                .variations
                .iter()
                .map(|(tag, value)| format!("'{tag}' {value}"))
                .collect();
            let _ = write!(
                self.out,
                r#" font-variation-settings="{}""#,
                xml_escape(&settings.join(", "))
            );
        }
        self.out.push_str(&paint_attrs("fill", run.color));
        if run.embolden {
            let _ = write!(
                self.out,
                r#"{} stroke-width="{}""#,
                paint_attrs("stroke", run.color),
                embolden_width(run.size)
            );
        }
        let _ = write!(
            self.out,
            r#"{} y="{}">"#,
            transform_attr(transform * skew),
            run.baseline
        );
        for (x, range) in &run.clusters {
            let _ = write!(
                self.out,
                r#"<tspan x="{x}">{}</tspan>"#,
                xml_escape(&run.text[range.clone()])
            );
        }
        self.out.push_str("</text>");
    }

    /// Only regions can be cleared, an SVG has no extent. Clipping and blending are not undone.
    fn clear(&mut self, region: Option<Rect>, color: Color) {
        if let Some(region) = region {
            self.fill(
                &kurbo::Shape::to_path(&region, 0.1),
                color,
                FillRule::NonZero,
                Affine::IDENTITY,
            );
        }
    }
}

fn paint_attrs(kind: &str, color: Color) -> String {
    let (r, g, b, a) = color.as_rgba8();
    let mut attrs = format!(r##" {kind}="#{r:02x}{g:02x}{b:02x}""##);
    if a != 255 {
        let _ = write!(attrs, r#" {kind}-opacity="{}""#, a as f64 / 255.0);
    }
    attrs
}

fn transform_attr(transform: Affine) -> String {
    if transform == Affine::IDENTITY {
        return String::new();
    }
    let [a, b, c, d, e, f] = transform.as_coeffs();
    format!(r#" transform="matrix({a} {b} {c} {d} {e} {f})""#)
}

fn stroke_style_attrs(style: &StrokeStyle) -> String {
    let mut attrs = String::new();
    match style.line_join {
        LineJoin::Miter { limit } => {
            if limit != 4.0 {
                let _ = write!(attrs, r#" stroke-miterlimit="{limit}""#);
            }
        }
        LineJoin::Round => attrs.push_str(r#" stroke-linejoin="round""#),
        LineJoin::Bevel => attrs.push_str(r#" stroke-linejoin="bevel""#),
    }
    match style.line_cap {
        LineCap::Butt => {}
        LineCap::Round => attrs.push_str(r#" stroke-linecap="round""#),
        LineCap::Square => attrs.push_str(r#" stroke-linecap="square""#),
    }
    if !style.dash_pattern.is_empty() {
        let dashes: Vec<String> = style.dash_pattern.iter().map(f64::to_string).collect();
        let _ = write!(attrs, r#" stroke-dasharray="{}""#, dashes.join(" "));
        if style.dash_offset != 0.0 {
            let _ = write!(attrs, r#" stroke-dashoffset="{}""#, style.dash_offset);
        }
    }
    attrs
}
