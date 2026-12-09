// Imports
use super::node::{DiagramId, DiagramNode, NodeTextStyle, PortId};
use super::render;
use super::routing::{self, PortAnchor, RoutedPath};
use super::style::{ArrowheadStyle, ConnectorRouting, LineDashStyle};
use crate::Drawable;
use crate::strokes::Content;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::ext::AabbExt;
use rnote_compose::shapes::Shapeable;
use rnote_compose::{Color, Transformable};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Where along a connector its label sits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelPlacement {
    Start,
    #[default]
    Middle,
    End,
}

impl LabelPlacement {
    pub const ALL: [Self; 3] = [Self::Start, Self::Middle, Self::End];
}

/// How a connector's label is set against its line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabelStyle {
    /// Outlined pill over the line.
    Pill,
    /// The label hides the line behind it.
    #[default]
    Cut,
    /// Bare text beside the line.
    Plain,
}

impl LabelStyle {
    pub const ALL: [Self; 3] = [Self::Pill, Self::Cut, Self::Plain];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Pill => "Pill",
            Self::Cut => "Cut line",
            Self::Plain => "Plain",
        }
    }
}

/// Endpoint of a [`DiagramConnector`]: either attached to a node port or free-floating in canvas space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename = "connector_endpoint")]
pub enum ConnectorEndpoint {
    #[serde(rename = "attached")]
    Attached { node_id: DiagramId, port: PortId },
    #[serde(rename = "free")]
    Free(Vector2),
}

impl Default for ConnectorEndpoint {
    fn default() -> Self {
        Self::Free(Vector2::ZERO)
    }
}

impl ConnectorEndpoint {
    pub fn attached_node_id(&self) -> Option<DiagramId> {
        match self {
            Self::Attached { node_id, .. } => Some(*node_id),
            Self::Free(_) => None,
        }
    }

    pub fn is_attached_to(&self, id: DiagramId) -> bool {
        matches!(self, Self::Attached { node_id, .. } if *node_id == id)
    }
}

/// Reusable style bundle for [`DiagramConnector`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename = "connector_style")]
pub struct ConnectorStyle {
    pub routing: ConnectorRouting,
    pub start_arrow: ArrowheadStyle,
    pub end_arrow: ArrowheadStyle,
    pub line_style: LineDashStyle,
    pub stroke_width: f64,
    pub stroke_color: Color,
    pub corner_radius: f64,
}

impl Default for ConnectorStyle {
    fn default() -> Self {
        Self {
            routing: ConnectorRouting::Orthogonal,
            start_arrow: ArrowheadStyle::None,
            end_arrow: ArrowheadStyle::FilledArrow,
            line_style: LineDashStyle::Solid,
            stroke_width: 2.0,
            stroke_color: Color {
                r: 100.0 / 255.0,
                g: 116.0 / 255.0,
                b: 139.0 / 255.0,
                a: 1.0,
            },
            corner_radius: 10.0,
        }
    }
}

/// Smart diagram connector stored as [`crate::strokes::Stroke::DiagramConnector`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename = "diagram_connector")]
pub struct DiagramConnector {
    pub id: DiagramId,
    pub start: ConnectorEndpoint,
    pub end: ConnectorEndpoint,
    pub routing: ConnectorRouting,
    pub start_arrow: ArrowheadStyle,
    pub end_arrow: ArrowheadStyle,
    pub line_style: LineDashStyle,
    pub stroke_width: f64,
    pub stroke_color: Color,
    pub corner_radius: f64,
    /// The middle label; the start and end ones sit near the endpoints.
    pub label: String,
    pub label_start: String,
    pub label_end: String,
    pub label_text: NodeTextStyle,
    pub label_bg: Color,
    pub label_style: LabelStyle,
    /// Optional user-defined intermediate waypoints.
    pub waypoints: Vec<Vector2>,
    /// Cached routed points updated by [`DiagramConnector::recompute_route`].
    pub cached_points: Vec<Vector2>,
}

impl Default for DiagramConnector {
    fn default() -> Self {
        let style = ConnectorStyle::default();
        Self {
            id: DiagramId::new(),
            start: ConnectorEndpoint::Free(Vector2::ZERO),
            end: ConnectorEndpoint::Free(Vector2::new(120.0, 0.0)),
            routing: style.routing,
            start_arrow: style.start_arrow,
            end_arrow: style.end_arrow,
            line_style: style.line_style,
            stroke_width: style.stroke_width,
            stroke_color: style.stroke_color,
            corner_radius: style.corner_radius,
            label: String::new(),
            label_start: String::new(),
            label_end: String::new(),
            label_text: NodeTextStyle {
                font_size: 12.0,
                color: Color {
                    r: 30.0 / 255.0,
                    g: 41.0 / 255.0,
                    b: 59.0 / 255.0,
                    a: 1.0,
                },
                ..NodeTextStyle::default()
            },
            label_bg: Color::WHITE,
            label_style: LabelStyle::default(),
            waypoints: Vec::new(),
            cached_points: vec![Vector2::ZERO, Vector2::new(120.0, 0.0)],
        }
    }
}

impl DiagramConnector {
    /// Creates a new connector between two endpoints and computes its initial route if endpoints are free.
    pub fn new(start: ConnectorEndpoint, end: ConnectorEndpoint) -> Self {
        let mut conn = Self {
            id: DiagramId::new(),
            start,
            end,
            ..Self::default()
        };
        conn.recompute_route(|_| None);
        conn
    }

    /// Creates a connector attached to `src` and `dst` using automatic best port selection,
    /// and immediately computes its smart route.
    pub fn between_nodes(src: &DiagramNode, dst: &DiagramNode) -> Self {
        let (src_port, dst_port) = DiagramNode::auto_best_ports(src, dst);
        Self::between_node_ports(src, src_port, dst, dst_port)
    }

    /// Creates a connector attached to specific ports on `src` and `dst` and computes its route.
    pub fn between_node_ports(
        src: &DiagramNode,
        src_port: PortId,
        dst: &DiagramNode,
        dst_port: PortId,
    ) -> Self {
        let mut conn = Self {
            id: DiagramId::new(),
            start: ConnectorEndpoint::Attached {
                node_id: src.id,
                port: src_port,
            },
            end: ConnectorEndpoint::Attached {
                node_id: dst.id,
                port: dst_port,
            },
            ..Self::default()
        };
        conn.recompute_route(|id| {
            if id == src.id {
                Some(src)
            } else if id == dst.id {
                Some(dst)
            } else {
                None
            }
        });
        conn
    }

    pub fn with_routing(mut self, routing: ConnectorRouting) -> Self {
        self.routing = routing;
        self
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn with_arrows(mut self, start: ArrowheadStyle, end: ArrowheadStyle) -> Self {
        self.start_arrow = start;
        self.end_arrow = end;
        self
    }

    pub fn style(&self) -> ConnectorStyle {
        ConnectorStyle {
            routing: self.routing,
            start_arrow: self.start_arrow,
            end_arrow: self.end_arrow,
            line_style: self.line_style,
            stroke_width: self.stroke_width,
            stroke_color: self.stroke_color,
            corner_radius: self.corner_radius,
        }
    }

    pub fn apply_style(&mut self, style: ConnectorStyle) {
        // Bends dragged for another routing would keep a curve from curving.
        if self.routing != style.routing {
            self.waypoints.clear();
        }
        self.routing = style.routing;
        self.start_arrow = style.start_arrow;
        self.end_arrow = style.end_arrow;
        self.line_style = style.line_style;
        self.stroke_width = style.stroke_width;
        self.stroke_color = style.stroke_color;
        self.corner_radius = style.corner_radius;
    }

    pub fn is_attached_to(&self, node_id: DiagramId) -> bool {
        self.start.is_attached_to(node_id) || self.end.is_attached_to(node_id)
    }

    /// Recomputes `cached_points` using `node_lookup` to resolve any attached endpoints.
    pub fn recompute_route<'a, F>(&mut self, node_lookup: F)
    where
        F: Fn(DiagramId) -> Option<&'a DiagramNode>,
    {
        let fallback_start = self.cached_points.first().copied().unwrap_or(Vector2::ZERO);
        let fallback_end = self
            .cached_points
            .last()
            .copied()
            .unwrap_or(Vector2::new(120.0, 0.0));

        let (start_pos, start_normal_opt, start_bounds) = match self.start {
            ConnectorEndpoint::Attached { node_id, port } => {
                if let Some(node) = node_lookup(node_id) {
                    let a = node.port_anchor(port);
                    (a.pos, Some(a.normal), Some(node.bounds))
                } else {
                    (fallback_start, None, None)
                }
            }
            ConnectorEndpoint::Free(pos) => (pos, None, None),
        };

        let (end_pos, end_normal_opt, end_bounds) = match self.end {
            ConnectorEndpoint::Attached { node_id, port } => {
                if let Some(node) = node_lookup(node_id) {
                    let a = node.port_anchor(port);
                    (a.pos, Some(a.normal), Some(node.bounds))
                } else {
                    (fallback_end, None, None)
                }
            }
            ConnectorEndpoint::Free(pos) => (pos, None, None),
        };

        let delta = end_pos - start_pos;
        let default_start_normal = if delta.x.abs() >= delta.y.abs() {
            Vector2::new(if delta.x >= 0.0 { 1.0 } else { -1.0 }, 0.0)
        } else {
            Vector2::new(0.0, if delta.y >= 0.0 { 1.0 } else { -1.0 })
        };
        let default_end_normal = -default_start_normal;

        let start_anchor =
            PortAnchor::new(start_pos, start_normal_opt.unwrap_or(default_start_normal));
        let end_anchor = PortAnchor::new(end_pos, end_normal_opt.unwrap_or(default_end_normal));

        let routed: RoutedPath = routing::compute_route(
            start_anchor,
            end_anchor,
            start_bounds,
            end_bounds,
            self.routing,
            &self.waypoints,
        );

        self.cached_points = routed.points;
    }

    /// Convenience wrapper for [`Self::recompute_route`] using a map of `DiagramId -> DiagramNode`.
    pub fn recompute_route_from_map(&mut self, nodes: &HashMap<DiagramId, DiagramNode>) {
        self.recompute_route(|id| nodes.get(&id));
    }

    /// Returns the visual midpoint of the connector (for label placement).
    pub fn midpoint(&self) -> Option<Vector2> {
        if self.cached_points.is_empty() {
            return None;
        }
        if self.routing == ConnectorRouting::Curved && self.cached_points.len() == 4 {
            Some(routing::eval_cubic_bezier(
                self.cached_points[0],
                self.cached_points[1],
                self.cached_points[2],
                self.cached_points[3],
                0.5,
            ))
        } else {
            Some(routing::polyline_midpoint(&self.cached_points))
        }
    }

    /// Arrowhead length, scaled with the stroke.
    pub fn arrow_size(&self) -> f64 {
        (self.stroke_width * 4.5 + 4.0).clamp(10.0, 26.0)
    }

    pub fn label_at(&self, placement: LabelPlacement) -> &str {
        match placement {
            LabelPlacement::Start => &self.label_start,
            LabelPlacement::Middle => &self.label,
            LabelPlacement::End => &self.label_end,
        }
    }

    pub fn label_at_mut(&mut self, placement: LabelPlacement) -> &mut String {
        match placement {
            LabelPlacement::Start => &mut self.label_start,
            LabelPlacement::Middle => &mut self.label,
            LabelPlacement::End => &mut self.label_end,
        }
    }

    /// Half extent of a label box, measured from the actual text layout when non-empty.
    pub fn label_half_size(&self, placement: LabelPlacement) -> Vector2 {
        let text = self.label_at(placement);
        let font = self.label_text.font_size;
        if text.is_empty() {
            return Vector2::new(12.0, (font * 1.6 + 12.0) * 0.5);
        }
        if let Some(measured) = super::render::connector_label_box_half_size(self, placement) {
            return measured;
        }
        let longest = text
            .split('\n')
            .map(|line| line.chars().count())
            .max()
            .unwrap_or(0);
        let lines = text.split('\n').count();
        Vector2::new(
            (longest as f64 * font + 24.0) * 0.5,
            (lines as f64 * font * 1.6 + 12.0) * 0.5,
        )
    }

    fn path_samples(&self) -> Vec<Vector2> {
        if self.routing == ConnectorRouting::Curved && self.cached_points.len() == 4 {
            let [p0, c1, c2, p3] = [0, 1, 2, 3].map(|i| self.cached_points[i]);
            (0..=32)
                .map(|i| routing::eval_cubic_bezier(p0, c1, c2, p3, i as f64 / 32.0))
                .collect()
        } else {
            self.cached_points.clone()
        }
    }

    /// Where the label's centre sits for `placement`.
    pub fn label_point_at(&self, placement: LabelPlacement) -> Option<Vector2> {
        let mut points = self.path_samples();
        if points.len() < 2 {
            return None;
        }
        let half = self.label_half_size(placement);
        let (point, dir) = match placement {
            LabelPlacement::Middle => {
                let length: f64 = points.windows(2).map(|w| (w[1] - w[0]).length()).sum();
                (
                    self.midpoint()?,
                    routing::point_along(&points, length * 0.5).1,
                )
            }
            LabelPlacement::Start | LabelPlacement::End => {
                let has_arrow = match placement {
                    LabelPlacement::Start => self.start_arrow != ArrowheadStyle::None,
                    LabelPlacement::End => self.end_arrow != ArrowheadStyle::None,
                    LabelPlacement::Middle => false,
                };
                if placement == LabelPlacement::End {
                    points.reverse();
                }
                let (_, dir0) = routing::point_along(&points, 0.0);
                // Pin the near edge of the label clear of the endpoint/arrowhead so typing
                // grows the label away from the attached shape instead of into it.
                let margin = if has_arrow {
                    self.arrow_size() * 1.4 + 6.0
                } else {
                    14.0
                };
                let along_half = half.x * dir0.x.abs() + half.y * dir0.y.abs();
                routing::point_along(&points, margin + along_half)
            }
        };
        if self.label_style != LabelStyle::Plain {
            return Some(point);
        }
        let mut normal = Vector2::new(-dir.y, dir.x);
        if normal.y > 0.0 {
            normal = -normal;
        }
        Some(point + normal * (half.y * 0.8 + self.stroke_width * 0.5))
    }

    /// The placement whose label position is closest to `point`.
    pub fn nearest_label_placement(&self, point: Vector2) -> LabelPlacement {
        let distance = |placement| {
            self.label_point_at(placement)
                .map_or(f64::INFINITY, |at| (at - point).length())
        };
        LabelPlacement::ALL
            .into_iter()
            .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
            .unwrap_or_default()
    }

    /// Start tangent direction pointing *away* from the start endpoint.
    pub fn start_direction(&self) -> Vector2 {
        if self.cached_points.len() >= 2 {
            let d = self.cached_points[1] - self.cached_points[0];
            let len = d.length();
            if len > 1e-9 {
                return d / len;
            }
        }
        Vector2::new(1.0, 0.0)
    }

    /// End tangent direction pointing *into* the end endpoint.
    pub fn end_direction(&self) -> Vector2 {
        let n = self.cached_points.len();
        if n >= 2 {
            let d = self.cached_points[n - 1] - self.cached_points[n - 2];
            let len = d.length();
            if len > 1e-9 {
                return d / len;
            }
        }
        Vector2::new(1.0, 0.0)
    }

    /// Computes minimum distance from `point` to the connector path (for hit-testing).
    pub fn distance_to_point(&self, point: Vector2) -> f64 {
        if self.routing == ConnectorRouting::Curved && self.cached_points.len() == 4 {
            let p0 = self.cached_points[0];
            let c1 = self.cached_points[1];
            let c2 = self.cached_points[2];
            let p3 = self.cached_points[3];
            let samples: Vec<Vector2> = (0..=16)
                .map(|i| routing::eval_cubic_bezier(p0, c1, c2, p3, i as f64 / 16.0))
                .collect();
            routing::distance_to_polyline(point, &samples)
        } else {
            routing::distance_to_polyline(point, &self.cached_points)
        }
    }

    /// Builds the `kurbo::BezPath` representing this connector's curve/polyline.
    pub fn bez_path(&self) -> kurbo::BezPath {
        routing::build_routed_bez_path(&self.cached_points, self.routing, self.corner_radius)
    }
}

impl Shapeable for DiagramConnector {
    fn bounds(&self) -> Aabb {
        let mut aabb = Aabb::new_invalid();
        if self.cached_points.is_empty() {
            aabb = Aabb::new(Vector2::ZERO, Vector2::splat(1.0));
        } else {
            for &pt in &self.cached_points {
                aabb.take_point(pt.into());
            }
        }

        // Expand for arrowheads, stroke width, and optional midpoint label pill
        let arrow_pad = self.stroke_width * 4.5 + 14.0;
        let mut out = aabb.loosened(arrow_pad);
        for placement in LabelPlacement::ALL {
            if !self.label_at(placement).is_empty()
                && let Some(at) = self.label_point_at(placement)
            {
                let half = self.label_half_size(placement);
                out.merge(&Aabb::new(at - half, at + half));
            }
        }
        out.ensure_positive();
        out
    }

    fn hitboxes(&self) -> Vec<Aabb> {
        let pad = (self.stroke_width * 0.5 + 6.0).max(8.0);
        if self.cached_points.len() < 2 {
            return vec![self.bounds()];
        }

        let pts: Vec<Vector2> =
            if self.routing == ConnectorRouting::Curved && self.cached_points.len() == 4 {
                let p0 = self.cached_points[0];
                let c1 = self.cached_points[1];
                let c2 = self.cached_points[2];
                let p3 = self.cached_points[3];
                (0..=12)
                    .map(|i| routing::eval_cubic_bezier(p0, c1, c2, p3, i as f64 / 12.0))
                    .collect()
            } else {
                self.cached_points.clone()
            };

        pts.windows(2)
            .map(|w| Aabb::new_positive(w[0], w[1]).loosened(pad))
            .collect()
    }

    fn outline_path(&self) -> kurbo::BezPath {
        self.bez_path()
    }
}

impl Transformable for DiagramConnector {
    fn translate(&mut self, offset: Vector2) {
        if let ConnectorEndpoint::Free(ref mut p) = self.start {
            *p += offset;
        }
        if let ConnectorEndpoint::Free(ref mut p) = self.end {
            *p += offset;
        }
        for wp in &mut self.waypoints {
            *wp += offset;
        }
        for pt in &mut self.cached_points {
            *pt += offset;
        }
    }

    fn rotate(&mut self, angle: f64, center: Vector2) {
        let (s, c) = angle.sin_cos();
        let rot = |p: Vector2| {
            let r = p - center;
            center + Vector2::new(r.x * c - r.y * s, r.x * s + r.y * c)
        };
        if let ConnectorEndpoint::Free(ref mut p) = self.start {
            *p = rot(*p);
        }
        if let ConnectorEndpoint::Free(ref mut p) = self.end {
            *p = rot(*p);
        }
        for wp in &mut self.waypoints {
            *wp = rot(*wp);
        }
        for pt in &mut self.cached_points {
            *pt = rot(*pt);
        }
    }

    fn scale(&mut self, scale: Vector2) {
        let sc = |p: Vector2| Vector2::new(p.x * scale.x, p.y * scale.y);
        if let ConnectorEndpoint::Free(ref mut p) = self.start {
            *p = sc(*p);
        }
        if let ConnectorEndpoint::Free(ref mut p) = self.end {
            *p = sc(*p);
        }
        for wp in &mut self.waypoints {
            *wp = sc(*wp);
        }
        for pt in &mut self.cached_points {
            *pt = sc(*pt);
        }
    }
}

impl Drawable for DiagramConnector {
    fn draw(&self, cx: &mut impl piet::RenderContext, image_scale: f64) -> anyhow::Result<()> {
        if image_scale <= 0.0 {
            return render::draw_connector(self, cx);
        }
        let mut crisp = self.clone();
        let width_px = (self.stroke_width * image_scale).round().max(1.0);
        let snap = |v: f64| super::routing::snap_to_pixels(v, image_scale, width_px);
        crisp.stroke_width = width_px / image_scale;
        for point in &mut crisp.cached_points {
            *point = Vector2::new(snap(point.x), snap(point.y));
        }
        render::draw_connector(&crisp, cx)
    }
}

impl Content for DiagramConnector {
    fn update_geometry(&mut self) {
        // Ensure at least two cached points exist for free-floating connectors
        if self.cached_points.is_empty() {
            if let (ConnectorEndpoint::Free(a), ConnectorEndpoint::Free(b)) = (self.start, self.end)
            {
                self.cached_points = vec![a, b];
            }
        }
    }
}
