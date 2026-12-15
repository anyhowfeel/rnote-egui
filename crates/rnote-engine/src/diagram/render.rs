// Imports
use super::connector::{DiagramConnector, LabelPlacement, LabelStyle};
use super::node::{DiagramNode, DiagramShapeKind};
use super::routing;
use super::style::LineDashStyle;
use crate::Svg;
use crate::strokes::{Content, Stroke};
use kurbo::{Affine, BezPath, Point, Rect, RoundedRect, Shape, Vec2};
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use piet::{LineCap, LineJoin, RenderContext, StrokeStyle, Text, TextLayout, TextLayoutBuilder};
use rnote_compose::Color;

/// Builds a `piet::StrokeStyle` from a [`LineDashStyle`] and `stroke_width`.
pub fn piet_stroke_style(dash: LineDashStyle, _stroke_width: f64) -> StrokeStyle {
    const DASHED: &[f64] = &[8.0, 5.0];
    const DOTTED: &[f64] = &[2.0, 5.0];
    let mut style = StrokeStyle::new()
        .line_join(LineJoin::Round)
        .line_cap(LineCap::Round);
    match dash {
        LineDashStyle::Solid => {}
        LineDashStyle::Dashed => {
            style = style.dash_pattern(DASHED);
        }
        LineDashStyle::Dotted => {
            style = style.dash_pattern(DOTTED);
        }
    }
    style
}

/// Builds the primary outer `kurbo::BezPath` for `shape` in the local rectangle `rect`.
pub fn shape_primary_path(shape: DiagramShapeKind, rect: Rect, corner_radius: f64) -> BezPath {
    let x0 = rect.x0;
    let y0 = rect.y0;
    let x1 = rect.x1;
    let y1 = rect.y1;
    let w = rect.width().max(1.0);
    let h = rect.height().max(1.0);
    let cx = (x0 + x1) * 0.5;
    let cy = (y0 + y1) * 0.5;

    match shape {
        DiagramShapeKind::Rectangle
        | DiagramShapeKind::Subroutine
        | DiagramShapeKind::RoundedRect
        | DiagramShapeKind::UmlClass
        | DiagramShapeKind::Container => {
            let r = corner_radius.clamp(0.0, w.min(h) * 0.5);
            RoundedRect::from_rect(rect, r).to_path(0.1)
        }
        DiagramShapeKind::Stadium => {
            let r = (h * 0.5).min(w * 0.5);
            RoundedRect::from_rect(rect, r).to_path(0.1)
        }
        DiagramShapeKind::Diamond => {
            let mut p = BezPath::new();
            p.move_to((cx, y0));
            p.line_to((x1, cy));
            p.line_to((cx, y1));
            p.line_to((x0, cy));
            p.close_path();
            p
        }
        DiagramShapeKind::Parallelogram => {
            let skew = (w * 0.14).min(h * 0.35);
            let mut p = BezPath::new();
            p.move_to((x0 + skew, y0));
            p.line_to((x1, y0));
            p.line_to((x1 - skew, y1));
            p.line_to((x0, y1));
            p.close_path();
            p
        }
        DiagramShapeKind::Trapezoid => {
            let inset = w * 0.12;
            let mut p = BezPath::new();
            p.move_to((x0 + inset, y0));
            p.line_to((x1 - inset, y0));
            p.line_to((x1, y1));
            p.line_to((x0, y1));
            p.close_path();
            p
        }
        DiagramShapeKind::Hexagon => {
            let inset = (w * 0.16).min(h * 0.45);
            let mut p = BezPath::new();
            p.move_to((x0 + inset, y0));
            p.line_to((x1 - inset, y0));
            p.line_to((x1, cy));
            p.line_to((x1 - inset, y1));
            p.line_to((x0 + inset, y1));
            p.line_to((x0, cy));
            p.close_path();
            p
        }
        DiagramShapeKind::Triangle => {
            let mut p = BezPath::new();
            p.move_to((cx, y0));
            p.line_to((x1, y1));
            p.line_to((x0, y1));
            p.close_path();
            p
        }
        DiagramShapeKind::Circle => {
            let ellipse = kurbo::Ellipse::new((cx, cy), (w * 0.5, h * 0.5), 0.0);
            ellipse.to_path(0.1)
        }
        DiagramShapeKind::Cylinder => {
            let ry = (h * 0.14).clamp(6.0, 22.0);
            let rx = w * 0.5;
            let k = 0.5522847498; // cubic Bezier circle approximation
            let top_y = y0 + ry;
            let bot_y = y1 - ry;
            let mut p = BezPath::new();
            // Start at left of top ellipse, trace upper arc, right side, bottom arc, left side
            p.move_to((x0, top_y));
            p.curve_to((x0, top_y - ry * k), (cx - rx * k, y0), (cx, y0));
            p.curve_to((cx + rx * k, y0), (x1, top_y - ry * k), (x1, top_y));
            p.line_to((x1, bot_y));
            p.curve_to((x1, bot_y + ry * k), (cx + rx * k, y1), (cx, y1));
            p.curve_to((cx - rx * k, y1), (x0, bot_y + ry * k), (x0, bot_y));
            p.close_path();
            p
        }
        DiagramShapeKind::Document => {
            let wave_h = (h * 0.16).clamp(8.0, 24.0);
            let base_y = y1 - wave_h * 0.5;
            let mut p = BezPath::new();
            p.move_to((x0, y0));
            p.line_to((x1, y0));
            p.line_to((x1, base_y));
            p.curve_to(
                (x0 + w * 0.72, base_y - wave_h * 1.15),
                (x0 + w * 0.28, base_y + wave_h * 1.15),
                (x0, base_y),
            );
            p.close_path();
            p
        }
        DiagramShapeKind::Cloud => {
            let mut p = BezPath::new();
            // Smooth 6-lobe cloud centered in rect
            let pt = |u: f64, v: f64| (x0 + u * w, y0 + v * h);
            p.move_to(pt(0.25, 0.82));
            p.curve_to(pt(0.06, 0.82), pt(0.02, 0.56), pt(0.14, 0.45));
            p.curve_to(pt(0.08, 0.22), pt(0.28, 0.08), pt(0.45, 0.16));
            p.curve_to(pt(0.56, 0.02), pt(0.82, 0.08), pt(0.82, 0.30));
            p.curve_to(pt(0.98, 0.32), pt(0.99, 0.62), pt(0.86, 0.74));
            p.curve_to(pt(0.84, 0.88), pt(0.62, 0.92), pt(0.50, 0.84));
            p.curve_to(pt(0.40, 0.90), pt(0.28, 0.86), pt(0.25, 0.82));
            p.close_path();
            p
        }
        DiagramShapeKind::StickyNote => {
            let fold = (w.min(h) * 0.18).clamp(12.0, 28.0);
            let mut p = BezPath::new();
            p.move_to((x0, y0));
            p.line_to((x1 - fold, y0));
            p.line_to((x1, y0 + fold));
            p.line_to((x1, y1));
            p.line_to((x0, y1));
            p.close_path();
            p
        }
        DiagramShapeKind::Callout => {
            let tail_h = (h * 0.22).clamp(12.0, 28.0);
            let body_y1 = y1 - tail_h;
            let r = corner_radius.clamp(4.0, (w.min(body_y1 - y0)) * 0.35);
            let tail_x0 = x0 + w * 0.22;
            let tail_tip_x = x0 + w * 0.14;
            let tail_x1 = x0 + w * 0.38;

            let mut p = BezPath::new();
            p.move_to((x0 + r, y0));
            p.line_to((x1 - r, y0));
            p.quad_to((x1, y0), (x1, y0 + r));
            p.line_to((x1, body_y1 - r));
            p.quad_to((x1, body_y1), (x1 - r, body_y1));
            p.line_to((tail_x1, body_y1));
            p.line_to((tail_tip_x, y1));
            p.line_to((tail_x0, body_y1));
            p.line_to((x0 + r, body_y1));
            p.quad_to((x0, body_y1), (x0, body_y1 - r));
            p.line_to((x0, y0 + r));
            p.quad_to((x0, y0), (x0 + r, y0));
            p.close_path();
            p
        }
        DiagramShapeKind::Actor => {
            // Outline path for hit/highlight is the bounding rect; stick figure is drawn in detail pass
            rect.to_path(0.1)
        }
    }
}

/// Returns the world-space outline path of a [`DiagramNode`] (accounting for rotation).
pub fn node_outline_path(node: &DiagramNode) -> BezPath {
    let rect = aabb_to_rect(node.bounds);
    let mut path = shape_primary_path(node.shape, rect, node.style.corner_radius);
    if node.rotation.abs() > 1e-12 {
        let c = node.center();
        let tf = Affine::translate((c.x, c.y))
            * Affine::rotate(node.rotation)
            * Affine::translate((-c.x, -c.y));
        path.apply_affine(tf);
    }
    path
}

fn aabb_to_rect(aabb: Aabb) -> Rect {
    Rect::new(aabb.mins.x, aabb.mins.y, aabb.maxs.x, aabb.maxs.y)
}

fn apply_opacity(mut c: Color, opacity: f64) -> piet::Color {
    c.a = (c.a * opacity).clamp(0.0, 1.0);
    piet::Color::from(c)
}

/// Renders a [`DiagramNode`] onto any `piet::RenderContext` (used for both canvas bitmap rendering and SVG export).
pub fn draw_node(node: &DiagramNode, cx: &mut impl RenderContext) -> anyhow::Result<()> {
    cx.save().map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let rect = aabb_to_rect(node.bounds);
    let center = node.center();

    if node.rotation.abs() > 1e-12 {
        let tf = Affine::translate((center.x, center.y))
            * Affine::rotate(node.rotation)
            * Affine::translate((-center.x, -center.y));
        cx.transform(tf);
    }

    let opacity = node.style.opacity.clamp(0.0, 1.0);
    let fill_color = apply_opacity(node.style.fill_color, opacity);
    let stroke_color = apply_opacity(node.style.stroke_color, opacity);
    let stroke_style = piet_stroke_style(node.style.border_style, node.style.stroke_width);

    if node.shape == DiagramShapeKind::Actor {
        draw_actor(node, rect, fill_color, stroke_color, &stroke_style, cx)?;
        cx.restore().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        return Ok(());
    }

    let primary = shape_primary_path(node.shape, rect, node.style.corner_radius);

    // 1. Subtle drop shadow
    if node.style.shadow && node.shape != DiagramShapeKind::Container {
        let mut shadow_path = primary.clone();
        shadow_path.apply_affine(Affine::translate((
            node.style.shadow_offset.x,
            node.style.shadow_offset.y,
        )));
        let shadow_color = apply_opacity(node.style.shadow_color, opacity);
        cx.fill(&shadow_path, &shadow_color);
    }

    // 2. Main shape fill
    cx.fill(&primary, &fill_color);

    // 3. Shape-specific decorative details (before outer stroke so borders stay crisp)
    draw_shape_details(node, rect, stroke_color, &stroke_style, cx);

    // 4. Outer border stroke
    if node.style.stroke_width > 0.0 {
        cx.stroke_styled(
            &primary,
            &stroke_color,
            node.style.stroke_width,
            &stroke_style,
        );
    }

    // 5. Text labels
    draw_node_labels(node, rect, opacity, cx);

    cx.restore().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(())
}

fn draw_shape_details(
    node: &DiagramNode,
    rect: Rect,
    stroke_color: piet::Color,
    stroke_style: &StrokeStyle,
    cx: &mut impl RenderContext,
) {
    let w = rect.width().max(1.0);
    let h = rect.height().max(1.0);
    let cx_mid = (rect.x0 + rect.x1) * 0.5;
    let sw = node.style.stroke_width.max(1.0);

    match node.shape {
        DiagramShapeKind::Cylinder => {
            // Draw front half of top ellipse rim
            let ry = (h * 0.14).clamp(6.0, 22.0);
            let rx = w * 0.5;
            let k = 0.5522847498;
            let top_y = rect.y0 + ry;
            let mut rim = BezPath::new();
            rim.move_to((rect.x0, top_y));
            rim.curve_to(
                (rect.x0, top_y + ry * k),
                (cx_mid - rx * k, top_y + ry),
                (cx_mid, top_y + ry),
            );
            rim.curve_to(
                (cx_mid + rx * k, top_y + ry),
                (rect.x1, top_y + ry * k),
                (rect.x1, top_y),
            );
            cx.stroke_styled(&rim, &stroke_color, sw, stroke_style);
        }
        DiagramShapeKind::Subroutine => {
            let inset = (w * 0.1).clamp(10.0, 20.0);
            let mut bars = BezPath::new();
            bars.move_to((rect.x0 + inset, rect.y0));
            bars.line_to((rect.x0 + inset, rect.y1));
            bars.move_to((rect.x1 - inset, rect.y0));
            bars.line_to((rect.x1 - inset, rect.y1));
            cx.stroke_styled(&bars, &stroke_color, sw, stroke_style);
        }
        DiagramShapeKind::StickyNote => {
            let fold = (w.min(h) * 0.18).clamp(12.0, 28.0);
            let mut flap = BezPath::new();
            flap.move_to((rect.x1 - fold, rect.y0));
            flap.line_to((rect.x1 - fold, rect.y0 + fold));
            flap.line_to((rect.x1, rect.y0 + fold));
            flap.close_path();
            // Slightly darker shade for folded flap
            let mut flap_col = node.style.stroke_color;
            flap_col.a = 0.22;
            cx.fill(&flap, &piet::Color::from(flap_col));
            cx.stroke_styled(&flap, &stroke_color, sw * 0.85, stroke_style);
        }
        DiagramShapeKind::UmlClass => {
            let header_h = (node.text_style.font_size * 2.1).clamp(26.0, h * 0.4);
            let header_y = rect.y0 + header_h;
            let mut header_bg = node.style.stroke_color;
            header_bg.a = 0.14;
            let r = node.style.corner_radius.clamp(0.0, w.min(h) * 0.5);
            let header_rect = Rect::new(rect.x0, rect.y0, rect.x1, header_y);
            cx.fill(
                RoundedRect::from_rect(header_rect, (r, r, 0.0, 0.0)),
                &piet::Color::from(header_bg),
            );
            let mut div = BezPath::new();
            div.move_to((rect.x0, header_y));
            div.line_to((rect.x1, header_y));
            cx.stroke_styled(&div, &stroke_color, sw, &StrokeStyle::new());
        }
        DiagramShapeKind::Container => {
            let header_h = (node.text_style.font_size * 2.0).clamp(26.0, h * 0.3);
            let header_y = rect.y0 + header_h;
            let mut header_bg = node.style.stroke_color;
            header_bg.a = 0.16;
            let r = node.style.corner_radius.clamp(0.0, w.min(h) * 0.5);
            let header_rect = Rect::new(rect.x0, rect.y0, rect.x1, header_y);
            // The title stays readable on any canvas under the see-through body.
            if node.style.fill_color.a > 0.0 {
                let mut base = node.style.fill_color;
                base.a = 1.0;
                cx.fill(
                    RoundedRect::from_rect(header_rect, (r, r, 0.0, 0.0)),
                    &apply_opacity(base, node.style.opacity),
                );
            }
            cx.fill(
                RoundedRect::from_rect(header_rect, (r, r, 0.0, 0.0)),
                &piet::Color::from(header_bg),
            );
            let mut div = BezPath::new();
            div.move_to((rect.x0, header_y));
            div.line_to((rect.x1, header_y));
            cx.stroke_styled(&div, &stroke_color, sw * 0.85, stroke_style);
        }
        _ => {}
    }
}

fn draw_actor(
    node: &DiagramNode,
    rect: Rect,
    fill_color: piet::Color,
    stroke_color: piet::Color,
    stroke_style: &StrokeStyle,
    cx: &mut impl RenderContext,
) -> anyhow::Result<()> {
    let w = rect.width().max(20.0);
    let h = rect.height().max(30.0);
    let cx_mid = (rect.x0 + rect.x1) * 0.5;
    let figure_h = if node.label.is_empty() { h } else { h * 0.78 };
    let head_r = (figure_h * 0.16).min(w * 0.28);
    let head_cy = rect.y0 + head_r + 2.0;
    let neck_y = head_cy + head_r;
    let shoulder_y = neck_y + figure_h * 0.12;
    let hip_y = neck_y + figure_h * 0.42;
    let foot_y = rect.y0 + figure_h;
    let arm_half = (w * 0.4).min(figure_h * 0.34);
    let leg_half = (w * 0.34).min(figure_h * 0.3);

    let head = kurbo::Circle::new((cx_mid, head_cy), head_r);
    cx.fill(head, &fill_color);
    cx.stroke_styled(
        head,
        &stroke_color,
        node.style.stroke_width.max(1.5),
        stroke_style,
    );

    let mut body = BezPath::new();
    // Torso
    body.move_to((cx_mid, neck_y));
    body.line_to((cx_mid, hip_y));
    // Arms
    body.move_to((cx_mid - arm_half, shoulder_y));
    body.line_to((cx_mid + arm_half, shoulder_y));
    // Legs
    body.move_to((cx_mid, hip_y));
    body.line_to((cx_mid - leg_half, foot_y));
    body.move_to((cx_mid, hip_y));
    body.line_to((cx_mid + leg_half, foot_y));

    cx.stroke_styled(
        &body,
        &stroke_color,
        node.style.stroke_width.max(1.5),
        stroke_style,
    );

    draw_node_labels(node, rect, node.style.opacity, cx);

    Ok(())
}

fn draw_node_labels(node: &DiagramNode, rect: Rect, opacity: f64, cx: &mut impl RenderContext) {
    let color = apply_opacity(node.text_style.color, opacity);
    for block in node_text_blocks(node, rect) {
        if !block.text.is_empty()
            && let Some((layout, origin)) = block.layout(cx.text(), color)
        {
            if node.shape == DiagramShapeKind::Actor {
                let pill = Rect::from_origin_size(origin, piet::TextLayout::size(&layout));
                let fill = apply_opacity(node.style.fill_color, opacity);
                cx.fill(pill.inflate(4.0, 1.0).to_rounded_rect(6.0), &fill);
            }
            cx.draw_text(&layout, origin);
        }
    }
}

/// One piece of a node's label and where it goes. Drawing and text editing both use these.
struct TextBlock<'a> {
    text: &'a str,
    /// Character index of this block within the edited text.
    start: usize,
    rect: Rect,
    family: &'a str,
    size: f64,
    weight: u16,
    italic: bool,
    underline: bool,
    strikethrough: bool,
    alignment: piet::TextAlignment,
    centered_vertically: bool,
}

impl TextBlock<'_> {
    fn layout<T: Text>(&self, text: &mut T, color: piet::Color) -> Option<(T::TextLayout, Point)> {
        let family = text
            .font_family(self.family)
            .unwrap_or(piet::FontFamily::SANS_SERIF);
        let layout = text
            .new_text_layout(self.text.to_string())
            .font(family, self.size)
            .max_width(self.rect.width().max(12.0))
            .alignment(self.alignment)
            .default_attribute(piet::TextAttribute::Weight(piet::FontWeight::new(
                self.weight,
            )))
            .default_attribute(piet::TextAttribute::Style(if self.italic {
                piet::FontStyle::Italic
            } else {
                piet::FontStyle::Regular
            }))
            .default_attribute(piet::TextAttribute::Underline(self.underline))
            .default_attribute(piet::TextAttribute::Strikethrough(self.strikethrough))
            .text_color(color)
            .build()
            .ok()?;
        let size = layout.size();
        let (mut x, mut y) = (self.rect.x0, self.rect.y0);
        if self.centered_vertically {
            let free = self.rect.width() - size.width;
            x += match self.alignment {
                piet::TextAlignment::Center => (free * 0.5).max(0.0),
                piet::TextAlignment::End => free.max(0.0),
                _ => 0.0,
            };
            y += ((self.rect.height() - size.height) * 0.5).max(0.0);
        }
        Some((layout, Point::new(x, y)))
    }
}

fn node_text_blocks(node: &DiagramNode, rect: Rect) -> Vec<TextBlock<'_>> {
    let pad = node.text_style.padding.max(4.0);
    let h = rect.height().max(1.0);
    let style = &node.text_style;
    let block = |rect, weight, alignment| TextBlock {
        text: &node.label,
        start: 0,
        rect,
        family: &style.font_family,
        size: style.font_size,
        weight,
        italic: style.italic,
        underline: style.underline,
        strikethrough: style.strikethrough,
        alignment,
        centered_vertically: true,
    };
    let header = |height_factor: f64, max_part: f64| {
        let header_h = (style.font_size * height_factor).clamp(26.0, (h * max_part).max(26.0));
        Rect::new(
            rect.x0 + pad,
            rect.y0 + 2.0,
            rect.x1 - pad,
            rect.y0 + header_h - 2.0,
        )
    };

    match node.shape {
        DiagramShapeKind::UmlClass => {
            let title = header(2.1, 0.4);
            let mut blocks = vec![block(title, 700, piet::TextAlignment::Center)];
            let body = Rect::new(rect.x0 + pad, title.y1 + 8.0, rect.x1 - pad, rect.y1 - 6.0);
            blocks.push(TextBlock {
                text: &node.secondary_label,
                start: node.label.chars().count() + 1,
                size: (style.font_size * 0.88).max(10.0),
                centered_vertically: false,
                ..block(body, 400, piet::TextAlignment::Start)
            });
            blocks
        }
        DiagramShapeKind::Container => {
            vec![block(header(2.0, 0.3), 700, piet::TextAlignment::Start)]
        }
        shape => {
            let (w, full_h) = (rect.width(), rect.height());
            let text_rect = match shape {
                DiagramShapeKind::Actor => Rect::new(
                    rect.x0,
                    rect.y0 + h.max(30.0) * 0.78 + 2.0,
                    rect.x1,
                    rect.y1,
                ),
                DiagramShapeKind::Cylinder => {
                    let ry = (h * 0.14).clamp(6.0, 22.0);
                    Rect::new(
                        rect.x0 + pad,
                        rect.y0 + ry * 2.0 + 2.0,
                        rect.x1 - pad,
                        rect.y1 - ry,
                    )
                }
                DiagramShapeKind::Callout => {
                    let tail_h = (h * 0.22).clamp(12.0, 28.0);
                    Rect::new(
                        rect.x0 + pad,
                        rect.y0 + pad * 0.5,
                        rect.x1 - pad,
                        rect.y1 - tail_h - pad * 0.5,
                    )
                }
                DiagramShapeKind::Diamond => rect.inset((-w * 0.18, -full_h * 0.18)),
                DiagramShapeKind::Triangle => Rect::new(
                    rect.x0 + w * 0.18,
                    rect.y0 + full_h * 0.32,
                    rect.x1 - w * 0.18,
                    rect.y1 - pad * 0.5,
                ),
                _ => Rect::new(
                    rect.x0 + pad,
                    rect.y0 + pad * 0.5,
                    rect.x1 - pad,
                    rect.y1 - pad * 0.5,
                ),
            };
            vec![block(
                text_rect,
                style.font_weight,
                node.text_style.alignment.into(),
            )]
        }
    }
}

fn node_rect(node: &DiagramNode) -> Rect {
    Rect::new(
        node.bounds.mins.x,
        node.bounds.mins.y,
        node.bounds.maxs.x,
        node.bounds.maxs.y,
    )
}

/// How much the node has to grow to hold its label.
pub fn label_overflow(node: &DiagramNode) -> Vector2 {
    let mut extra = Vector2::ZERO;
    for block in node_text_blocks(node, node_rect(node)) {
        let black = piet::Color::BLACK;
        if let Some((layout, _)) = block.layout(&mut rnote_render::Text::new(), black) {
            let size = layout.size();
            extra = extra.max(Vector2::new(
                size.width - block.rect.width(),
                size.height - block.rect.height(),
            ));
        }
    }
    extra
}

/// The laid out label of a diagram item (`slot` picks one of a connector's labels) as `(first character index, layout, top left)`.
fn label_layouts(
    stroke: &Stroke,
    slot: LabelPlacement,
) -> Vec<(usize, rnote_render::TextLayout, Point)> {
    let text = &mut rnote_render::Text::new();
    match stroke {
        Stroke::DiagramNode(node) => node_text_blocks(node, node_rect(node))
            .iter()
            .filter_map(|block| {
                let (layout, origin) = block.layout(text, piet::Color::BLACK)?;
                Some((block.start, layout, origin))
            })
            .collect(),
        Stroke::DiagramConnector(connector) => connector
            .label_point_at(slot)
            .and_then(|at| connector_label_layout(connector, slot, at, text))
            .map(|(layout, origin)| (0, layout, origin))
            .into_iter()
            .collect(),
        _ => Vec::new(),
    }
}

/// Text cursor and selection in document coordinates.
#[derive(Debug)]
pub struct LabelCaret {
    pub caret: [Vector2; 2],
    pub selection: Vec<Rect>,
}

pub fn label_caret(
    stroke: &Stroke,
    slot: LabelPlacement,
    [caret, anchor]: [usize; 2],
) -> Option<LabelCaret> {
    let layouts = label_layouts(stroke, slot);
    let byte_of = |layout: &rnote_render::TextLayout, chars: usize| {
        let text = layout.text();
        text.char_indices()
            .nth(chars)
            .map_or(text.len(), |(i, _)| i)
    };
    let selection = layouts
        .iter()
        .flat_map(|(start, layout, origin)| {
            let from = byte_of(layout, caret.min(anchor).saturating_sub(*start));
            let to = byte_of(layout, caret.max(anchor).saturating_sub(*start));
            let rects = if from < to {
                layout.rects_for_range(from..to)
            } else {
                Vec::new()
            };
            rects.into_iter().map(|r| r + origin.to_vec2())
        })
        .collect();

    let (start, layout, origin) = layouts.iter().rev().find(|(start, ..)| *start <= caret)?;
    let position = layout.hit_test_text_position(byte_of(layout, caret - start));
    let line = layout.line_metric(position.line)?;
    let x = origin.x + position.point.x;
    let top = origin.y + line.y_offset;
    Some(LabelCaret {
        caret: [Vector2::new(x, top), Vector2::new(x, top + line.height)],
        selection,
    })
}

pub fn label_hit(stroke: &Stroke, slot: LabelPlacement, pos: Vector2) -> Option<usize> {
    let layouts = label_layouts(stroke, slot);
    let (start, layout, origin) = layouts
        .iter()
        .rev()
        .find(|(_, _, origin)| origin.y <= pos.y)
        .or_else(|| layouts.first())?;
    let idx = layout
        .hit_test_point(Point::new(pos.x - origin.x, pos.y - origin.y))
        .idx;
    Some(
        start
            + layout.text()[..idx.min(layout.text().len())]
                .chars()
                .count(),
    )
}

/// Renders a [`DiagramConnector`] (routed path, arrowheads, and pill-backed midpoint label) onto `cx`.
pub fn draw_connector(
    connector: &DiagramConnector,
    cx: &mut impl RenderContext,
) -> anyhow::Result<()> {
    if connector.cached_points.len() < 2 {
        return Ok(());
    }

    cx.save().map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let stroke_color = piet::Color::from(connector.stroke_color);
    let mut stroke_style = piet_stroke_style(connector.line_style, connector.stroke_width);
    let arrow_size = connector.arrow_size();

    // Trim shaft ends back into the arrowhead base so the stroke cap never pokes past the sharp tip.
    let start_trim = arrowhead_shaft_trim(connector.start_arrow, arrow_size);
    let end_trim = arrowhead_shaft_trim(connector.end_arrow, arrow_size);
    if start_trim > 0.0 || end_trim > 0.0 {
        stroke_style = stroke_style.line_cap(LineCap::Butt);
    }
    let path = trimmed_connector_path(connector, start_trim, end_trim);

    // Clip only the shaft. Each reversed inner rectangle cuts a transparent
    // hole, including on patterned paper and in vector exports.
    cx.save().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    if connector.label_style == LabelStyle::Cut {
        let outer = path
            .bounding_box()
            .inflate(connector.stroke_width + 1., connector.stroke_width + 1.);
        for slot in LabelPlacement::ALL {
            if connector.label_at(slot).is_empty() {
                continue;
            }
            if let Some(at) = connector.label_point_at(slot) {
                let half = connector.label_half_size(slot);
                let mut clip = outer.to_path(0.1);
                let hole = Rect::new(at.x + half.x, at.y - half.y, at.x - half.x, at.y + half.y);
                clip.extend(hole.path_elements(0.1));
                cx.clip(clip);
            }
        }
    }
    cx.stroke_styled(&path, &stroke_color, connector.stroke_width, &stroke_style);
    cx.restore().map_err(|e| anyhow::anyhow!("{e:?}"))?;

    // 2. Start & End Arrowheads
    let solid_style = StrokeStyle::new()
        .line_join(LineJoin::Miter { limit: 4.0 })
        .line_cap(LineCap::Butt);

    if let Some(&start_tip) = connector.cached_points.first() {
        let dir_into_start = -connector.start_direction();
        if let Some(ah) =
            routing::build_arrowhead(start_tip, dir_into_start, connector.start_arrow, arrow_size)
        {
            draw_arrowhead(&ah, stroke_color, connector.stroke_width, &solid_style, cx);
        }
    }

    if let Some(&end_tip) = connector.cached_points.last() {
        let dir_into_end = connector.end_direction();
        if let Some(ah) =
            routing::build_arrowhead(end_tip, dir_into_end, connector.end_arrow, arrow_size)
        {
            draw_arrowhead(&ah, stroke_color, connector.stroke_width, &solid_style, cx);
        }
    }

    // 3. Labels near the start, middle and end
    for placement in LabelPlacement::ALL {
        if !connector.label_at(placement).is_empty()
            && let Some(at) = connector.label_point_at(placement)
        {
            draw_connector_label(connector, placement, at, cx);
        }
    }

    cx.restore().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(())
}

fn arrowhead_shaft_trim(style: crate::diagram::ArrowheadStyle, arrow_size: f64) -> f64 {
    use crate::diagram::ArrowheadStyle;
    match style {
        ArrowheadStyle::None => 0.0,
        ArrowheadStyle::OpenArrow => arrow_size * 0.18,
        ArrowheadStyle::FilledArrow => arrow_size * 0.65,
        ArrowheadStyle::HollowTriangle => arrow_size * 0.92,
        ArrowheadStyle::FilledDiamond | ArrowheadStyle::HollowDiamond => arrow_size * 1.05,
        ArrowheadStyle::Circle => arrow_size * 0.42,
        ArrowheadStyle::ExactlyOne => 0.0,
        ArrowheadStyle::ZeroOrOne => arrow_size * 1.06,
        ArrowheadStyle::Many | ArrowheadStyle::OneOrMany => arrow_size,
        ArrowheadStyle::ZeroOrMany => arrow_size * 1.76,
    }
}

fn trimmed_connector_path(connector: &DiagramConnector, start_trim: f64, end_trim: f64) -> BezPath {
    if (start_trim <= 0.0 && end_trim <= 0.0) || connector.cached_points.len() < 2 {
        return connector.bez_path();
    }
    let mut pts = connector.cached_points.clone();
    if start_trim > 0.0 && pts.len() >= 2 {
        let seg = pts[1] - pts[0];
        let len = seg.length();
        if len > 1e-3 {
            let t = start_trim.min(len * 0.48);
            pts[0] += (seg / len) * t;
        }
    }
    if end_trim > 0.0 && pts.len() >= 2 {
        let n = pts.len();
        let seg = pts[n - 2] - pts[n - 1];
        let len = seg.length();
        if len > 1e-3 {
            let t = end_trim.min(len * 0.48);
            pts[n - 1] += (seg / len) * t;
        }
    }
    routing::build_routed_bez_path(&pts, connector.routing, connector.corner_radius)
}

fn draw_arrowhead(
    ah: &routing::ArrowheadGeometry,
    stroke_color: piet::Color,
    stroke_width: f64,
    solid_style: &StrokeStyle,
    cx: &mut impl RenderContext,
) {
    if ah.filled {
        cx.fill(&ah.path, &stroke_color);
    } else if ah.hollow_fill_white {
        cx.fill(&ah.path, &piet::Color::WHITE);
    }
    if ah.stroked {
        cx.stroke_styled(&ah.path, &stroke_color, stroke_width.max(1.5), solid_style);
    }
}

fn connector_label_layout<T: Text>(
    connector: &DiagramConnector,
    placement: LabelPlacement,
    at: Vector2,
    text: &mut T,
) -> Option<(T::TextLayout, Point)> {
    let style = &connector.label_text;
    let family = text
        .font_family(&style.font_family)
        .unwrap_or(piet::FontFamily::SANS_SERIF);
    let layout = text
        .new_text_layout(connector.label_at(placement).to_string())
        .font(family, style.font_size)
        .default_attribute(piet::TextAttribute::Weight(piet::FontWeight::new(
            style.font_weight,
        )))
        .default_attribute(piet::TextAttribute::Style(if style.italic {
            piet::FontStyle::Italic
        } else {
            piet::FontStyle::Regular
        }))
        .default_attribute(piet::TextAttribute::Underline(style.underline))
        .default_attribute(piet::TextAttribute::Strikethrough(style.strikethrough))
        .text_color(piet::Color::from(style.color))
        .build()
        .ok()?;
    let size = layout.size();
    let origin = Point::new(at.x - size.width * 0.5, at.y - size.height * 0.5);
    Some((layout, origin))
}

/// Exact half-extents of the rendered connector label box (text + style padding).
pub(super) fn connector_label_box_half_size(
    connector: &DiagramConnector,
    placement: LabelPlacement,
) -> Option<Vector2> {
    let (layout, _) = connector_label_layout(
        connector,
        placement,
        Vector2::ZERO,
        &mut rnote_render::Text::new(),
    )?;
    let size = layout.size();
    let (pad_x, pad_y) = match connector.label_style {
        LabelStyle::Pill => (8.0, 4.0),
        LabelStyle::Cut | LabelStyle::Plain => (4.0, 2.0),
    };
    Some(Vector2::new(
        size.width * 0.5 + pad_x,
        size.height * 0.5 + pad_y,
    ))
}

fn draw_connector_label(
    connector: &DiagramConnector,
    placement: LabelPlacement,
    at: Vector2,
    cx: &mut impl RenderContext,
) {
    let Some((layout, text_origin)) = connector_label_layout(connector, placement, at, cx.text())
    else {
        return;
    };

    let size = layout.size();
    let (pad_x, pad_y) = match connector.label_style {
        LabelStyle::Pill => (8.0, 4.0),
        LabelStyle::Cut | LabelStyle::Plain => (4.0, 2.0),
    };
    let box_w = size.width + pad_x * 2.0;
    let box_h = size.height + pad_y * 2.0;
    let box_rect = Rect::from_center_size(Point::new(at.x, at.y), (box_w, box_h));
    let background = piet::Color::from(connector.label_bg);
    match connector.label_style {
        LabelStyle::Pill => {
            let pill = RoundedRect::from_rect(box_rect, box_h * 0.5);
            cx.fill(pill, &background);
            let mut border_col = connector.stroke_color;
            border_col.a = 0.35;
            cx.stroke(pill, &piet::Color::from(border_col), 1.0);
        }
        LabelStyle::Cut | LabelStyle::Plain => {}
    }

    cx.draw_text(&layout, text_origin);
}

/// Convenience helper: exports a [`DiagramNode`] directly to an [`Svg`].
pub fn node_to_svg(node: &DiagramNode) -> anyhow::Result<Svg> {
    node.gen_svg()
}

/// Convenience helper: exports a [`DiagramConnector`] directly to an [`Svg`].
pub fn connector_to_svg(connector: &DiagramConnector) -> anyhow::Result<Svg> {
    connector.gen_svg()
}

#[allow(dead_code)]
fn _vec2_helper(v: Vector2) -> Vec2 {
    Vec2::new(v.x, v.y)
}
