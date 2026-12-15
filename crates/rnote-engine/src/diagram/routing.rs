// Imports
use super::style::{ArrowheadStyle, ConnectorRouting};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use serde::{Deserialize, Serialize};

/// Resolved world-space anchor point and outward unit normal for a connection port.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename = "port_anchor")]
pub struct PortAnchor {
    pub pos: Vector2,
    pub normal: Vector2,
}

impl PortAnchor {
    pub fn new(pos: Vector2, normal: Vector2) -> Self {
        let len = normal.length();
        let unit = if len > 1e-9 {
            normal / len
        } else {
            Vector2::new(1.0, 0.0)
        };
        Self { pos, normal: unit }
    }
}

/// Default port exit/entry stub distance in document units.
pub const DEFAULT_STUB_LEN: f64 = 24.0;
/// Clearance margin when detouring around source/target node bounding boxes.
pub const OBSTACLE_MARGIN: f64 = 16.0;

/// Result of routing a connector between two anchors.
#[derive(Debug, Clone)]
pub struct RoutedPath {
    /// Control / polyline points:
    /// - For `Straight` and `Orthogonal`: ordered polyline vertices `[p0, p1, ..., pn]`.
    /// - For `Curved`: `[p0, c1, c2, p3]` representing a cubic Bezier curve (or piecewise polyline if waypoints are provided).
    pub points: Vec<Vector2>,
    /// Whether `points` represents a single cubic Bezier `[p0, c1, c2, p3]`.
    pub is_cubic: bool,
    /// Unit direction vector pointing *away* from the start endpoint along the path.
    pub start_dir: Vector2,
    /// Unit direction vector pointing *into* the end endpoint along the path.
    pub end_dir: Vector2,
    /// Visual midpoint of the connector (ideal for placing a pill-backed label).
    pub midpoint: Vector2,
}

/// Snaps a normal vector to its dominant cardinal axis `(±1, 0)` or `(0, ±1)`.
fn cardinal_dir(v: Vector2) -> Vector2 {
    if v.x.abs() >= v.y.abs() {
        Vector2::new(if v.x >= 0.0 { 1.0 } else { -1.0 }, 0.0)
    } else {
        Vector2::new(0.0, if v.y >= 0.0 { 1.0 } else { -1.0 })
    }
}

fn safe_normalize(v: Vector2, fallback: Vector2) -> Vector2 {
    let len = v.length();
    if len > 1e-9 { v / len } else { fallback }
}

/// Pulls a dragged segment in line with a nearby parallel one, removing small jogs.
pub fn snap_segment_target(
    points: &[Vector2],
    index: usize,
    to: Vector2,
    tolerance: f64,
) -> Vector2 {
    let delta = points[index + 1] - points[index];
    let axis = usize::from(delta.x.abs() >= delta.y.abs());
    let last = points.len() - 1;
    let nearest = points
        .iter()
        .enumerate()
        // The segment's own corners move with it; its attached ends do not.
        .filter(|&(i, _)| i == 0 || i == last || (i != index && i != index + 1))
        .map(|(_, p)| p[axis])
        .min_by(|a, b| (a - to[axis]).abs().total_cmp(&(b - to[axis]).abs()));
    let mut snapped = to;
    if let Some(value) = nearest.filter(|v| (v - to[axis]).abs() <= tolerance) {
        snapped[axis] = value;
    }
    snapped
}

/// Lines `point` up with any of `anchors`, per axis, when within `tolerance`.
pub fn snap_to_anchors(mut point: Vector2, anchors: &[Vector2], tolerance: f64) -> Vector2 {
    for axis in 0..2 {
        let nearest = anchors
            .iter()
            .map(|a| a[axis])
            .min_by(|a, b| (a - point[axis]).abs().total_cmp(&(b - point[axis]).abs()));
        if let Some(value) = nearest.filter(|v| (v - point[axis]).abs() <= tolerance) {
            point[axis] = value;
        }
    }
    point
}

/// Rounds a line coordinate so a stroke `width_px` wide covers whole pixels at `scale`.
pub fn snap_to_pixels(value: f64, scale: f64, width_px: f64) -> f64 {
    ((value * scale - width_px * 0.5).round() + width_px * 0.5) / scale
}

/// Waypoints after dragging segment `index` of the orthogonal polyline `points` to `to`.
pub fn move_segment(points: &[Vector2], index: usize, to: Vector2) -> Vec<Vector2> {
    let (a, b) = (points[index], points[index + 1]);
    let dir = safe_normalize(b - a, Vector2::new(1.0, 0.0));
    let normal = Vector2::new(dir.y.abs(), dir.x.abs());
    let offset = normal * (to - a).dot(normal);
    let stub = dir * DEFAULT_STUB_LEN.min((b - a).length() * 0.25);

    let mut waypoints = points[1..points.len() - 1].to_vec();
    // The endpoints stay attached, so an end segment gets a short stub to bend from.
    let (a_new, b_new) = (a + offset, b + offset);
    let first = index == 0;
    let last = index + 2 == points.len();
    let mut moved = Vec::with_capacity(4);
    if first {
        moved.extend([a + stub, a_new + stub]);
    } else {
        moved.push(a_new);
    }
    if last {
        moved.extend([b_new - stub, b - stub]);
    } else {
        moved.push(b_new);
    }
    let start = index.saturating_sub(1);
    let end = (index + 1).min(waypoints.len());
    waypoints.splice(start..end, moved);
    waypoints
}

/// Computes a smart connector route between `start_anchor` and `end_anchor`.
pub fn compute_route(
    start_anchor: PortAnchor,
    end_anchor: PortAnchor,
    start_bounds: Option<Aabb>,
    end_bounds: Option<Aabb>,
    routing: ConnectorRouting,
    waypoints: &[Vector2],
) -> RoutedPath {
    match routing {
        ConnectorRouting::Straight => route_straight(start_anchor, end_anchor, waypoints),
        ConnectorRouting::Orthogonal => route_orthogonal(
            start_anchor,
            end_anchor,
            start_bounds,
            end_bounds,
            waypoints,
        ),
        ConnectorRouting::Curved => route_curved(start_anchor, end_anchor, waypoints),
    }
}

fn route_straight(
    start_anchor: PortAnchor,
    end_anchor: PortAnchor,
    waypoints: &[Vector2],
) -> RoutedPath {
    let mut points = Vec::with_capacity(2 + waypoints.len());
    points.push(start_anchor.pos);
    points.extend_from_slice(waypoints);
    points.push(end_anchor.pos);

    let start_dir = safe_normalize(points[1] - points[0], start_anchor.normal);
    let n = points.len();
    let end_dir = safe_normalize(points[n - 1] - points[n - 2], -end_anchor.normal);
    let midpoint = polyline_midpoint(&points);

    RoutedPath {
        points,
        is_cubic: false,
        start_dir,
        end_dir,
        midpoint,
    }
}

fn route_curved(
    start_anchor: PortAnchor,
    end_anchor: PortAnchor,
    waypoints: &[Vector2],
) -> RoutedPath {
    let p0 = start_anchor.pos;
    let p3 = end_anchor.pos;
    let dist = (p3 - p0).length();
    let tangent = (dist * 0.42).clamp(24.0, 180.0);

    let mut c1 = p0 + start_anchor.normal * tangent;
    let mut c2 = p3 + end_anchor.normal * tangent;
    // Both handles move together until the curve passes through the dragged point.
    if let Some(&through) = waypoints.first() {
        let shift = (through - eval_cubic_bezier(p0, c1, c2, p3, 0.5)) * (4.0 / 3.0);
        c1 += shift;
        c2 += shift;
    }

    let start_dir = safe_normalize(c1 - p0, start_anchor.normal);
    let end_dir = safe_normalize(p3 - c2, -end_anchor.normal);
    let midpoint = eval_cubic_bezier(p0, c1, c2, p3, 0.5);

    RoutedPath {
        points: vec![p0, c1, c2, p3],
        is_cubic: true,
        start_dir,
        end_dir,
        midpoint,
    }
}

/// Evaluates a cubic Bezier curve at parameter `t` in `[0, 1]`.
pub fn eval_cubic_bezier(p0: Vector2, c1: Vector2, c2: Vector2, p3: Vector2, t: f64) -> Vector2 {
    let u = 1.0 - t;
    let tt = t * t;
    let uu = u * u;
    let uuu = uu * u;
    let ttt = tt * t;
    p0 * uuu + c1 * (3.0 * uu * t) + c2 * (3.0 * u * tt) + p3 * ttt
}

/// Smart Lucidchart-style orthogonal / elbow router with port-normal exit stubs
/// and obstacle-aware detours around source and target bounding boxes.
fn route_orthogonal(
    start_anchor: PortAnchor,
    end_anchor: PortAnchor,
    start_bounds: Option<Aabb>,
    end_bounds: Option<Aabb>,
    waypoints: &[Vector2],
) -> RoutedPath {
    let p0 = start_anchor.pos;
    let p_end = end_anchor.pos;
    let d0 = cardinal_dir(start_anchor.normal);
    let d1 = cardinal_dir(end_anchor.normal);

    // If manual waypoints exist, connect orthogonally through them.
    if !waypoints.is_empty() {
        let mut pts = Vec::with_capacity(waypoints.len() * 2 + 4);
        pts.push(p0);
        let mut prev = p0;
        let mut horiz_first = d0.x.abs() > 0.5;
        for &wp in waypoints {
            if horiz_first {
                pts.push(Vector2::new(wp.x, prev.y));
            } else {
                pts.push(Vector2::new(prev.x, wp.y));
            }
            pts.push(wp);
            prev = wp;
            horiz_first = !horiz_first;
        }
        if d1.x.abs() > 0.5 {
            pts.push(Vector2::new(prev.x, p_end.y));
        } else {
            pts.push(Vector2::new(p_end.x, prev.y));
        }
        pts.push(p_end);
        let cleaned = simplify_orthogonal_points(pts);
        let crosses_a_shape = cleaned.windows(2).any(|seg| {
            [start_bounds, end_bounds]
                .into_iter()
                .flatten()
                .any(|b| segment_hits_aabb(seg[0], seg[1], b))
        });
        // Bends left behind by a moved shape are kept, but not followed through it.
        if !crosses_a_shape {
            return finalize_polyline(cleaned, d0, -d1);
        }
    }

    let delta = p_end - p0;
    let mut stub = DEFAULT_STUB_LEN.min((delta.length() * 0.35).max(8.0));
    // Facing ports share the available gap. Overlapping stubs force a
    // backwards step halfway along an otherwise straight connecting leg.
    let gap = delta.dot(d0);
    if d0 == -d1 && gap > 0.0 {
        stub = stub.min(gap * 0.5);
    }
    let s1 = p0 + d0 * stub;
    let e1 = p_end + d1 * stub;
    let shapes: Vec<Aabb> = [start_bounds, end_bounds].into_iter().flatten().collect();

    // Corridors to try: halfway, level with either stub, and around the outside of the shapes.
    let around = shapes
        .iter()
        .fold(Aabb::new(s1.min(e1), s1.max(e1)), |all, b| {
            all.merged(&b.loosened(OBSTACLE_MARGIN))
        });
    let mid = (s1 + e1) * 0.5;
    let xs = [mid.x, s1.x, e1.x, around.mins.x, around.maxs.x];
    let ys = [mid.y, s1.y, e1.y, around.mins.y, around.maxs.y];
    let v = Vector2::new;
    let via_x = xs.map(|x| vec![v(x, s1.y), v(x, e1.y)]);
    let via_y = ys.map(|y| vec![v(s1.x, y), v(e1.x, y)]);
    let via_both = xs.iter().flat_map(|&x| {
        ys.into_iter().flat_map(move |y| {
            [
                vec![v(x, s1.y), v(x, y), v(e1.x, y)],
                vec![v(s1.x, y), v(x, y), v(x, e1.y)],
            ]
        })
    });

    let best = via_x
        .into_iter()
        .chain(via_y)
        .chain(via_both)
        .map(|corners| {
            let mut points = vec![p0, s1];
            points.extend(corners);
            points.extend([e1, p_end]);
            (route_cost(&points, d0, d1, &shapes), points)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, points)| points)
        .unwrap_or_else(|| vec![p0, s1, e1, p_end]);

    finalize_polyline(simplify_orthogonal_points(best), d0, -d1)
}

/// Length plus penalties; crossing a shape or doubling back is worse than any detour.
fn route_cost(points: &[Vector2], d0: Vector2, d1: Vector2, shapes: &[Aabb]) -> f64 {
    const BEND: f64 = 30.0;
    const CRAMPED: f64 = 2_000.0;
    const BROKEN: f64 = 1_000_000.0;
    let mut cost = 0.0;
    let mut heading = d0;
    for (i, seg) in points.windows(2).enumerate() {
        let delta = seg[1] - seg[0];
        let length = delta.length();
        if length < 1e-6 {
            continue;
        }
        let dir = delta / length;
        cost += length;
        if dir.dot(heading) < -0.5 {
            cost += BROKEN;
        } else if dir.dot(heading) < 0.5 {
            cost += BEND;
        }
        heading = dir;
        let is_stub = i == 0 || i + 2 == points.len();
        for shape in shapes {
            if segment_hits_aabb(seg[0], seg[1], *shape) {
                cost += BROKEN;
            } else if !is_stub
                && segment_hits_aabb(seg[0], seg[1], shape.loosened(OBSTACLE_MARGIN - 1.0))
            {
                cost += CRAMPED;
            }
        }
    }
    // The last stretch has to run into the end port.
    if heading.dot(-d1) < -0.5 {
        cost += BROKEN;
    }
    cost
}

fn segment_hits_aabb(a: Vector2, b: Vector2, aabb: Aabb) -> bool {
    // Shrink aabb slightly so points lying on its border are not treated as interior collisions
    let eps = 0.5;
    let min_x = aabb.mins.x + eps;
    let max_x = aabb.maxs.x - eps;
    let min_y = aabb.mins.y + eps;
    let max_y = aabb.maxs.y - eps;
    if min_x >= max_x || min_y >= max_y {
        return false;
    }

    let seg_min_x = a.x.min(b.x);
    let seg_max_x = a.x.max(b.x);
    let seg_min_y = a.y.min(b.y);
    let seg_max_y = a.y.max(b.y);

    seg_max_x > min_x && seg_min_x < max_x && seg_max_y > min_y && seg_min_y < max_y
}

/// Removes consecutive duplicate points and redundant collinear intermediate vertices.
pub fn simplify_orthogonal_points(points: Vec<Vector2>) -> Vec<Vector2> {
    if points.len() <= 2 {
        return points;
    }

    // 1. Deduplicate near-identical consecutive vertices
    let mut dedup: Vec<Vector2> = Vec::with_capacity(points.len());
    for p in points {
        if let Some(&last) = dedup.last() {
            if (p - last).length() < 1e-4 {
                continue;
            }
        }
        dedup.push(p);
    }
    if dedup.len() <= 2 {
        return dedup;
    }

    // 2. Remove collinear intermediate vertices
    let mut out: Vec<Vector2> = Vec::with_capacity(dedup.len());
    out.push(dedup[0]);
    for i in 1..dedup.len() - 1 {
        let a = *out.last().unwrap();
        let b = dedup[i];
        let c = dedup[i + 1];
        let same_x = (a.x - b.x).abs() < 1e-4 && (b.x - c.x).abs() < 1e-4;
        let same_y = (a.y - b.y).abs() < 1e-4 && (b.y - c.y).abs() < 1e-4;
        if same_x || same_y {
            continue;
        }
        out.push(b);
    }
    out.push(*dedup.last().unwrap());
    out
}

fn finalize_polyline(
    points: Vec<Vector2>,
    fallback_start: Vector2,
    fallback_end: Vector2,
) -> RoutedPath {
    let n = points.len();
    let start_dir = if n >= 2 {
        safe_normalize(points[1] - points[0], fallback_start)
    } else {
        fallback_start
    };
    let end_dir = if n >= 2 {
        safe_normalize(points[n - 1] - points[n - 2], fallback_end)
    } else {
        fallback_end
    };
    let midpoint = polyline_midpoint(&points);
    RoutedPath {
        points,
        is_cubic: false,
        start_dir,
        end_dir,
        midpoint,
    }
}

/// Computes the exact arc-length midpoint along a polyline.
pub fn polyline_midpoint(points: &[Vector2]) -> Vector2 {
    if points.is_empty() {
        return Vector2::ZERO;
    }
    if points.len() == 1 {
        return points[0];
    }

    let mut total_len = 0.0;
    for w in points.windows(2) {
        total_len += (w[1] - w[0]).length();
    }
    if total_len < 1e-9 {
        return points[0];
    }

    let half = total_len * 0.5;
    let mut accum = 0.0;
    for w in points.windows(2) {
        let seg_len = (w[1] - w[0]).length();
        if accum + seg_len >= half {
            let t = if seg_len > 1e-9 {
                (half - accum) / seg_len
            } else {
                0.0
            };
            return w[0] + (w[1] - w[0]) * t;
        }
        accum += seg_len;
    }

    *points.last().unwrap()
}

/// Builds a `kurbo::BezPath` for a polyline with smooth rounded corners of radius `corner_radius`.
pub fn build_rounded_polyline_path(points: &[Vector2], corner_radius: f64) -> kurbo::BezPath {
    let mut path = kurbo::BezPath::new();
    if points.is_empty() {
        return path;
    }
    path.move_to((points[0].x, points[0].y));
    if points.len() == 1 {
        return path;
    }
    if points.len() == 2 || corner_radius <= 0.1 {
        for p in &points[1..] {
            path.line_to((p.x, p.y));
        }
        return path;
    }

    for i in 1..points.len() - 1 {
        let prev = points[i - 1];
        let curr = points[i];
        let next = points[i + 1];

        let v1 = prev - curr;
        let v2 = next - curr;
        let len1 = v1.length();
        let len2 = v2.length();

        if len1 < 1e-6 || len2 < 1e-6 {
            path.line_to((curr.x, curr.y));
            continue;
        }

        let r = corner_radius.min(len1 * 0.45).min(len2 * 0.45);
        let p_in = curr + (v1 / len1) * r;
        let p_out = curr + (v2 / len2) * r;

        path.line_to((p_in.x, p_in.y));
        path.quad_to((curr.x, curr.y), (p_out.x, p_out.y));
    }

    let last = *points.last().unwrap();
    path.line_to((last.x, last.y));
    path
}

/// Builds a `kurbo::BezPath` for a [`RoutedPath`] (either cubic Bezier or rounded polyline).
pub fn build_routed_bez_path(
    points: &[Vector2],
    routing: ConnectorRouting,
    corner_radius: f64,
) -> kurbo::BezPath {
    if routing == ConnectorRouting::Curved && points.len() == 4 {
        let mut path = kurbo::BezPath::new();
        path.move_to((points[0].x, points[0].y));
        path.curve_to(
            (points[1].x, points[1].y),
            (points[2].x, points[2].y),
            (points[3].x, points[3].y),
        );
        path
    } else if routing == ConnectorRouting::Orthogonal {
        build_rounded_polyline_path(points, corner_radius)
    } else {
        build_rounded_polyline_path(points, 0.0)
    }
}

/// Geometry descriptor for drawing an arrowhead at a connector endpoint.
#[derive(Debug, Clone)]
pub struct ArrowheadGeometry {
    pub path: kurbo::BezPath,
    pub filled: bool,
    pub hollow_fill_white: bool,
    pub stroked: bool,
}

/// Builds arrowhead geometry at `tip` where `dir` is the unit direction pointing *into* `tip`.
pub fn build_arrowhead(
    tip: Vector2,
    dir: Vector2,
    style: ArrowheadStyle,
    size: f64,
) -> Option<ArrowheadGeometry> {
    if style == ArrowheadStyle::None {
        return None;
    }

    let d = safe_normalize(dir, Vector2::new(1.0, 0.0));
    let perp = Vector2::new(-d.y, d.x);
    let len = size.max(6.0);
    let half_w = len * 0.48;

    let mut path = kurbo::BezPath::new();
    match style {
        ArrowheadStyle::None => return None,
        ArrowheadStyle::OpenArrow => {
            let p1 = tip - d * len + perp * half_w;
            let p2 = tip - d * len - perp * half_w;
            path.move_to((p1.x, p1.y));
            path.line_to((tip.x, tip.y));
            path.line_to((p2.x, p2.y));
            Some(ArrowheadGeometry {
                path,
                filled: false,
                hollow_fill_white: false,
                stroked: true,
            })
        }
        ArrowheadStyle::FilledArrow => {
            let p1 = tip - d * len + perp * half_w;
            let p2 = tip - d * len - perp * half_w;
            let notch = tip - d * (len * 0.78);
            path.move_to((tip.x, tip.y));
            path.line_to((p1.x, p1.y));
            path.line_to((notch.x, notch.y));
            path.line_to((p2.x, p2.y));
            path.close_path();
            Some(ArrowheadGeometry {
                path,
                filled: true,
                hollow_fill_white: false,
                stroked: false,
            })
        }
        ArrowheadStyle::HollowTriangle => {
            let p1 = tip - d * len + perp * half_w;
            let p2 = tip - d * len - perp * half_w;
            path.move_to((tip.x, tip.y));
            path.line_to((p1.x, p1.y));
            path.line_to((p2.x, p2.y));
            path.close_path();
            Some(ArrowheadGeometry {
                path,
                filled: false,
                hollow_fill_white: true,
                stroked: true,
            })
        }
        ArrowheadStyle::FilledDiamond | ArrowheadStyle::HollowDiamond => {
            let mid = tip - d * (len * 0.65);
            let back = tip - d * (len * 1.3);
            let left = mid + perp * (half_w * 0.85);
            let right = mid - perp * (half_w * 0.85);
            path.move_to((tip.x, tip.y));
            path.line_to((left.x, left.y));
            path.line_to((back.x, back.y));
            path.line_to((right.x, right.y));
            path.close_path();
            let filled = style == ArrowheadStyle::FilledDiamond;
            Some(ArrowheadGeometry {
                path,
                filled,
                hollow_fill_white: !filled,
                stroked: !filled,
            })
        }
        ArrowheadStyle::ExactlyOne
        | ArrowheadStyle::ZeroOrOne
        | ArrowheadStyle::Many
        | ArrowheadStyle::OneOrMany
        | ArrowheadStyle::ZeroOrMany => {
            let foot = matches!(
                style,
                ArrowheadStyle::Many | ArrowheadStyle::OneOrMany | ArrowheadStyle::ZeroOrMany
            );
            let at = |dist: f64| tip - d * dist;
            let bar = |path: &mut kurbo::BezPath, dist: f64| {
                let (a, b) = (at(dist) + perp * half_w, at(dist) - perp * half_w);
                path.move_to((a.x, a.y));
                path.line_to((b.x, b.y));
            };
            if foot {
                let base = at(len);
                for side in [half_w, 0.0, -half_w] {
                    let end = tip + perp * side;
                    path.move_to((end.x, end.y));
                    path.line_to((base.x, base.y));
                }
            }
            let mut reach = if foot { len } else { 0.0 };
            match style {
                ArrowheadStyle::ExactlyOne => {
                    bar(&mut path, len * 0.3);
                    bar(&mut path, len * 0.6);
                }
                ArrowheadStyle::ZeroOrOne => {
                    bar(&mut path, len * 0.3);
                    reach = len * 0.3;
                }
                ArrowheadStyle::OneOrMany => bar(&mut path, len * 1.25),
                _ => {}
            }
            if matches!(
                style,
                ArrowheadStyle::ZeroOrOne | ArrowheadStyle::ZeroOrMany
            ) {
                let r = len * 0.28;
                let centre = at(reach + len * 0.2 + r);
                let circle =
                    kurbo::Shape::to_path(&kurbo::Circle::new((centre.x, centre.y), r), 0.1);
                path.extend(circle.elements().iter().copied());
            }
            Some(ArrowheadGeometry {
                path,
                filled: false,
                hollow_fill_white: false,
                stroked: true,
            })
        }
        ArrowheadStyle::Circle => {
            let r = len * 0.36;
            let center = tip - d * r;
            let circle = kurbo::Circle::new((center.x, center.y), r);
            let path = kurbo::Shape::to_path(&circle, 0.1);
            Some(ArrowheadGeometry {
                path,
                filled: true,
                hollow_fill_white: false,
                stroked: false,
            })
        }
    }
}

/// The point `dist` along the polyline (clamped to its end) and the direction of travel there.
pub fn point_along(points: &[Vector2], dist: f64) -> (Vector2, Vector2) {
    let mut left = dist;
    let mut last = (
        points.first().copied().unwrap_or(Vector2::ZERO),
        Vector2::new(1.0, 0.0),
    );
    for w in points.windows(2) {
        let seg = w[1] - w[0];
        let len = seg.length();
        if len < 1e-9 {
            continue;
        }
        let dir = seg / len;
        if left <= len {
            return (w[0] + dir * left, dir);
        }
        left -= len;
        last = (w[1], dir);
    }
    last
}

/// Minimum Euclidean distance from `point` to a polyline segment list.
pub fn distance_to_polyline(point: Vector2, points: &[Vector2]) -> f64 {
    if points.is_empty() {
        return f64::INFINITY;
    }
    if points.len() == 1 {
        return (point - points[0]).length();
    }

    let mut min_dist = f64::INFINITY;
    for w in points.windows(2) {
        let d = distance_to_segment(point, w[0], w[1]);
        if d < min_dist {
            min_dist = d;
        }
    }
    min_dist
}

/// Minimum Euclidean distance from `point` to segment `[a, b]`.
pub fn distance_to_segment(point: Vector2, a: Vector2, b: Vector2) -> f64 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    if len_sq < 1e-12 {
        return (point - a).length();
    }
    let t = ((point - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    (point - proj).length()
}
