//! Recognizes the intended geometric shape of a freehand stroke.

use super::arc::fit_arc;
use super::spline::{Spline, fit_spline};
use super::{
    chord_parameters, dedup_points, extent, fit_line, mean, path_length, project_onto, triangle,
};
use crate::Transformable;
use crate::shapes::{
    CubicBezier, Ellipse, Line, Polygon, Polyline, QuadraticBezier, Rectangle, Shape,
};
use p2d::glamx::DAffine2;
use p2d::math::Vector2;
use p2d::shape::Cuboid;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// Amount of equidistant samples the input is reduced to.
const SAMPLES: usize = 192;
/// Maximum deviation of a line from its chord, relative to the chord length.
const LINE_TOLERANCE: f64 = 0.065;
/// The same for shaky lines, which stray to both sides of the chord, unlike curves.
const SHAKY_LINE_TOLERANCE: f64 = 0.1;
/// How far a line has to stray to each side, relative to the chord length, to count as shaky.
const SHAKE: f64 = 0.015;
/// Polygon sides shorter than this share of the perimeter are a clumsily drawn corner.
const STUB_SHARE: f64 = 0.07;
/// Maximum bulge of a polygon edge, relative to the edge length.
const EDGE_TOLERANCE: f64 = 0.135;
/// Samples on either side of a point which its turning angle is measured over.
const CORNER_WINDOW: usize = 5;
/// Points turning less than this are not corners.
const MIN_CORNER_TURN: f64 = 26.0 * PI / 180.0;
const MAX_CORNERS: usize = 20;
/// Maximum mean deviation from a fitted ellipse, relative to the stroke extent.
const ELLIPSE_TOLERANCE: f64 = 0.032;
/// Maximum deviation from a fitted curve, relative to the stroke extent.
const CURVE_TOLERANCE: f64 = 0.04;
/// A single curve deviating more than this is replaced by a spline following the stroke closely.
const FAITHFUL_TOLERANCE: f64 = 0.018;
/// Angles this close to horizontal or vertical are snapped.
pub(super) const AXIS_SNAP: f64 = 6.0 * PI / 180.0;
/// Resizing rotations this small are ignored.
const ROTATION_SNAP: f64 = 4.0 * PI / 180.0;

/// What a stroke was recognized as.
#[derive(Debug, Clone)]
pub enum Figure {
    /// One of the shapes strokes of the document can have.
    Shape(Shape),
    /// A winding curve, which only a pen path can hold.
    Spline(Spline),
}

impl From<Shape> for Figure {
    fn from(shape: Shape) -> Self {
        Self::Shape(shape)
    }
}

impl Transformable for Figure {
    fn translate(&mut self, offset: Vector2) {
        match self {
            Self::Shape(shape) => shape.translate(offset),
            Self::Spline(spline) => spline.translate(offset),
        }
    }

    fn rotate(&mut self, angle: f64, center: Vector2) {
        match self {
            Self::Shape(shape) => shape.rotate(angle, center),
            Self::Spline(spline) => spline.rotate(angle, center),
        }
    }

    fn scale(&mut self, scale: Vector2) {
        match self {
            Self::Shape(shape) => shape.scale(scale),
            Self::Spline(spline) => spline.scale(scale),
        }
    }
}

/// A recognized shape, which can still be resized and rotated by dragging.
#[derive(Debug, Clone)]
pub struct RecognizedShape {
    /// The recognized shape.
    pub figure: Figure,
    /// The point which stays fixed while resizing.
    pub anchor: Vector2,
}

impl RecognizedShape {
    /// The shape resized and rotated about the anchor, so that the point which was at `grab`
    /// follows `target`.
    pub fn dragged(&self, grab: Vector2, target: Vector2) -> Figure {
        if let Figure::Shape(Shape::Line(line)) = &self.figure {
            let end = line.end + (target - grab);
            return Shape::Line(Line::new(line.start, snap_to_axis(line.start, end))).into();
        }

        let from = grab - self.anchor;
        let to = target - self.anchor;
        if from.length() < 1e-6 || to.length() < 1e-6 {
            return self.figure.clone();
        }
        let scale = (to.length() / from.length()).clamp(0.05, 50.0);
        let mut angle = from.angle_to(to);
        if angle.abs() < ROTATION_SNAP {
            angle = 0.0;
        }

        let mut figure = self.figure.clone();
        figure.translate(-self.anchor);
        figure.scale(Vector2::splat(scale));
        figure.rotate(angle, Vector2::ZERO);
        figure.translate(self.anchor);
        figure
    }
}

/// Recognizes a line, polyline, curve, spline, polygon, rectangle, circle or ellipse.
///
/// Returns [None] if the stroke does not resemble any of them closely enough.
pub fn recognize_shape(input: &[Vector2]) -> Option<RecognizedShape> {
    let size = extent(input);
    if !size.is_finite() || size <= 0.0 {
        return None;
    }
    let points = dedup_points(input, size * 0.004);
    if points.len() < 2 {
        return None;
    }
    let points = resample(&points, SAMPLES);
    let start = points[0];
    let end = points[points.len() - 1];

    if is_straight(&points) {
        let end = snap_to_axis(start, end);
        return Some(RecognizedShape {
            figure: Shape::Line(Line::new(start, end)).into(),
            anchor: start,
        });
    }

    if let Some(outline) = closed_outline(&points) {
        recognize_closed(&outline)
    } else {
        recognize_open(&points)
    }
}

/// If the stroke returns to its start, the closed outline without any overshooting tail.
fn closed_outline(points: &[Vector2]) -> Option<Vec<Vector2>> {
    let size = extent(points);
    if path_length(points) < size * 1.9 {
        return None;
    }
    let tail_start = points.len() * 3 / 4;
    let (closest, gap) = points
        .iter()
        .enumerate()
        .skip(tail_start)
        .map(|(i, p)| (i, p.distance(points[0])))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    (gap < size * 0.2).then(|| resample(&points[..=closest], SAMPLES))
}

fn recognize_closed(outline: &[Vector2]) -> Option<RecognizedShape> {
    let size = extent(outline);
    let ellipse = fit_ellipse(outline);
    let ellipse_error = ellipse.as_ref().map_or(f64::MAX, |e| {
        mean_distance(outline, &ellipse_outline(e), true) / size
    });

    let polygon = fit_corners(outline, true)
        .map(without_stubs)
        .filter(|corners| corners.len() >= 3);
    if let Some(corners) = polygon {
        let polygon_error = mean_distance(outline, &corners, true) / size;
        if polygon_error < ellipse_error * 0.85 {
            return Some(polygon_shape(&corners));
        }
    }

    let ellipse = ellipse.filter(|_| ellipse_error < ELLIPSE_TOLERANCE)?;
    let anchor = ellipse.affine.translation;
    Some(RecognizedShape {
        figure: Shape::Ellipse(ellipse).into(),
        anchor,
    })
}

fn recognize_open(points: &[Vector2]) -> Option<RecognizedShape> {
    let size = extent(points);
    let start = points[0];
    if let Some(arc) = fit_arc(points) {
        return Some(RecognizedShape {
            figure: Figure::Spline(arc),
            anchor: start,
        });
    }
    let polyline = fit_corners(points, false)
        .filter(|corners| corners.len() >= 3)
        .map(|corners| (mean_distance(points, &corners, false) / size, corners));
    let curve = fit_curve(points);

    let use_polyline = match (&polyline, &curve) {
        (Some((polyline_error, _)), Some((_, curve_error))) => {
            *polyline_error < curve_error / size * 0.8
        }
        (Some(_), None) => true,
        (None, _) => false,
    };

    let figure = if use_polyline {
        let (_, corners) = polyline?;
        Shape::Polyline(Polyline {
            start: corners[0],
            path: corners[1..].to_vec(),
        })
        .into()
    } else {
        match curve {
            Some((curve, error)) if error < size * FAITHFUL_TOLERANCE => curve.into(),
            curve => fit_spline(points)
                .map(Figure::Spline)
                .or(curve.map(|(curve, _)| curve.into()))?,
        }
    };

    Some(RecognizedShape {
        figure,
        anchor: start,
    })
}

/// Replaces very short sides of a polygon by the corner their neighbouring sides meet in.
fn without_stubs(mut corners: Vec<Vector2>) -> Vec<Vector2> {
    while corners.len() > 3 {
        let n = corners.len();
        let at = |i: usize| corners[i % n];
        let length = |i: usize| at(i).distance(at(i + 1));
        let perimeter: f64 = (0..n).map(length).sum();
        let Some(stub) = (0..n).min_by(|&a, &b| length(a).total_cmp(&length(b))) else {
            break;
        };
        let side = |from: usize| (at(from), at(from + 1) - at(from));
        let meeting = intersect(side(stub + n - 1), side(stub + 1))
            .filter(|p| p.distance(at(stub).midpoint(at(stub + 1))) < length(stub) * 2.0);
        let Some(corner) = meeting.filter(|_| length(stub) < perimeter * STUB_SHARE) else {
            break;
        };
        corners[stub] = corner;
        corners.remove((stub + 1) % n);
    }
    corners
}

fn polygon_shape(corners: &[Vector2]) -> RecognizedShape {
    if let Some(rectangle) = fit_rectangle(corners) {
        let anchor = rectangle.affine.translation;
        return RecognizedShape {
            figure: Shape::Rectangle(rectangle).into(),
            anchor,
        };
    }
    let corners = match *corners {
        [a, b, c] => triangle::regularize([a, b, c]).to_vec(),
        _ => corners.to_vec(),
    };
    RecognizedShape {
        figure: Shape::Polygon(Polygon {
            start: corners[0],
            path: corners[1..].to_vec(),
        })
        .into(),
        anchor: mean(&corners),
    }
}

fn fit_rectangle(corners: &[Vector2]) -> Option<Rectangle> {
    if corners.len() != 4 {
        return None;
    }
    let edges: Vec<Vector2> = (0..4).map(|i| corners[(i + 1) % 4] - corners[i]).collect();
    let right_angled = (0..4).all(|i| {
        let turn = edges[i].angle_to(edges[(i + 1) % 4]).abs();
        (turn - FRAC_PI_2).abs() < 20.0_f64.to_radians()
    });
    if !right_angled {
        return None;
    }

    // The orientation as the length weighted mean of the edge angles, which repeat every 90°.
    let (sin, cos) = edges.iter().fold((0.0, 0.0), |(sin, cos), edge| {
        let quadrupled = 4.0 * edge.y.atan2(edge.x);
        (
            sin + edge.length() * quadrupled.sin(),
            cos + edge.length() * quadrupled.cos(),
        )
    });
    let mut angle = f64::atan2(sin, cos) / 4.0;
    if angle.abs() < AXIS_SNAP {
        angle = 0.0;
    }

    let axis = Vector2::new(angle.cos(), angle.sin());
    let normal = axis.perp();
    let mut u: Vec<f64> = corners.iter().map(|c| c.dot(axis)).collect();
    let mut v: Vec<f64> = corners.iter().map(|c| c.dot(normal)).collect();
    u.sort_by(f64::total_cmp);
    v.sort_by(f64::total_cmp);
    // Each side is the mean of its two corners
    let (u_min, u_max) = ((u[0] + u[1]) * 0.5, (u[2] + u[3]) * 0.5);
    let (v_min, v_max) = ((v[0] + v[1]) * 0.5, (v[2] + v[3]) * 0.5);
    let mut half = Vector2::new((u_max - u_min) * 0.5, (v_max - v_min) * 0.5);
    if half.min_element() / half.max_element() > 0.9 {
        half = Vector2::splat((half.x + half.y) * 0.5);
    }
    let center = axis * ((u_min + u_max) * 0.5) + normal * ((v_min + v_max) * 0.5);

    Some(Rectangle {
        cuboid: Cuboid::new(half),
        affine: DAffine2::from_angle_translation(angle, center),
    })
}

fn fit_ellipse(outline: &[Vector2]) -> Option<Ellipse> {
    let (_, mut axis) = fit_line(outline);

    let bounds_in = |axis: Vector2| {
        let normal = axis.perp();
        outline.iter().fold(
            (Vector2::splat(f64::MAX), Vector2::splat(f64::MIN)),
            |(mins, maxs), p| {
                let local = Vector2::new(p.dot(axis), p.dot(normal));
                (mins.min(local), maxs.max(local))
            },
        )
    };
    let (mins, maxs) = bounds_in(axis);
    let radii = (maxs - mins) * 0.5;
    if radii.min_element() <= 0.0 {
        return None;
    }
    let circular = radii.min_element() / radii.max_element() > 0.85;

    let mut angle = axis.y.atan2(axis.x);
    let quarter = (angle / FRAC_PI_2).round() * FRAC_PI_2;
    if circular {
        angle = 0.0;
    } else if (angle - quarter).abs() < AXIS_SNAP * 1.5 {
        angle = quarter;
    }
    axis = Vector2::new(angle.cos(), angle.sin());

    let (mins, maxs) = bounds_in(axis);
    let mut radii = (maxs - mins) * 0.5;
    if circular {
        radii = Vector2::splat((radii.x + radii.y) * 0.5);
    }
    let local_center = (mins + maxs) * 0.5;
    let center = axis * local_center.x + axis.perp() * local_center.y;

    Some(Ellipse {
        radii,
        affine: DAffine2::from_angle_translation(angle, center),
    })
}

fn ellipse_outline(ellipse: &Ellipse) -> Vec<Vector2> {
    (0..SAMPLES)
        .map(|i| {
            let t = TAU * i as f64 / SAMPLES as f64;
            ellipse
                .affine
                .transform_point2(Vector2::new(t.cos(), t.sin()) * ellipse.radii)
        })
        .collect()
}

/// Reduces the path to its corners, if it consists of straight edges.
fn fit_corners(points: &[Vector2], closed: bool) -> Option<Vec<Vector2>> {
    let size = extent(points);
    let n = points.len();
    let mut indices = sharp_turns(points, closed);
    if !closed {
        indices.insert(0, 0);
        indices.push(n - 1);
    }
    let count = indices.len();
    if count > MAX_CORNERS || count < if closed { 3 } else { 2 } {
        return None;
    }

    let edge_count = if closed { count } else { count - 1 };
    let edges: Vec<Vec<Vector2>> = (0..edge_count)
        .map(|i| {
            let from = indices[i];
            let to = indices[(i + 1) % count];
            let to = if to > from { to } else { to + n };
            (from..=to).map(|j| points[j % n]).collect()
        })
        .collect();
    let straight = |edge: &Vec<Vector2>| {
        let chord = edge[0].distance(edge[edge.len() - 1]);
        // Short edges get an absolute allowance, as hand jitter does not shrink with them
        let allowance = (chord * EDGE_TOLERANCE).max(size * 0.02);
        edge.iter()
            .all(|&p| segment_distance(p, edge[0], edge[edge.len() - 1]) <= allowance)
    };
    if !edges.iter().all(straight) {
        return None;
    }

    // Intersecting fitted edges is more accurate than the sampled corners, which get rounded
    let lines: Vec<(Vector2, Vector2)> =
        edges.iter().map(|edge| fit_line(trim_ends(edge))).collect();
    let corners = (0..count)
        .map(|i| {
            let raw = points[indices[i]];
            let incoming = if i > 0 {
                Some(i - 1)
            } else {
                closed.then_some(edge_count - 1)
            };
            let outgoing = (i < edge_count).then_some(i);
            match (incoming, outgoing) {
                (Some(a), Some(b)) => intersect(lines[a], lines[b])
                    .filter(|p| p.distance(raw) < size * 0.04)
                    .unwrap_or(raw),
                _ => raw,
            }
        })
        .collect();

    Some(corners)
}

/// Indices where the direction changes sharply within a short stretch of the path.
///
/// Looking only at the neighbourhood tells corners apart from curves independently of how
/// long the adjoining edges are.
fn sharp_turns(points: &[Vector2], closed: bool) -> Vec<usize> {
    let n = points.len();
    if n <= 2 * CORNER_WINDOW {
        return vec![];
    }
    let range = if closed {
        0..n
    } else {
        CORNER_WINDOW..n - CORNER_WINDOW
    };
    let mut turns: Vec<(usize, f64)> = range
        .map(|i| {
            let before = points[(i + n - CORNER_WINDOW) % n];
            let after = points[(i + CORNER_WINDOW) % n];
            let turn = (points[i] - before).angle_to(after - points[i]).abs();
            (i, turn)
        })
        .filter(|&(_, turn)| turn >= MIN_CORNER_TURN)
        .collect();
    turns.sort_by(|a, b| b.1.total_cmp(&a.1));

    let mut corners: Vec<usize> = vec![];
    for (i, _) in turns {
        let isolated = corners.iter().all(|&other| {
            let apart = i.abs_diff(other);
            let apart = if closed { apart.min(n - apart) } else { apart };
            apart > CORNER_WINDOW
        });
        if isolated {
            corners.push(i);
        }
    }
    corners.sort_unstable();
    corners
}

fn is_straight(points: &[Vector2]) -> bool {
    let (Some(&start), Some(&end)) = (points.first(), points.last()) else {
        return false;
    };
    let chord = start.distance(end);
    if chord <= 0.0 || path_length(points) >= chord * 1.15 {
        return false;
    }
    let (furthest, shaky) = points
        .iter()
        .fold((0.0_f64, [0.0_f64; 2]), |(furthest, sides), &p| {
            let signed = (end - start).perp_dot(p - start) / (chord * chord);
            (
                furthest.max(segment_distance(p, start, end) / chord),
                [sides[0].max(signed), sides[1].max(-signed)],
            )
        });
    let tolerance = if shaky.iter().all(|&side| side > SHAKE) {
        SHAKY_LINE_TOLERANCE
    } else {
        LINE_TOLERANCE
    };
    furthest <= tolerance
}

fn trim_ends(edge: &[Vector2]) -> &[Vector2] {
    let trim = edge.len() / 8;
    if edge.len() - 2 * trim >= 2 {
        &edge[trim..edge.len() - trim]
    } else {
        edge
    }
}

fn intersect(a: (Vector2, Vector2), b: (Vector2, Vector2)) -> Option<Vector2> {
    let denominator = a.1.perp_dot(b.1);
    if denominator.abs() < 1e-6 {
        return None;
    }
    let t = (b.0 - a.0).perp_dot(b.1) / denominator;
    Some(a.0 + a.1 * t)
}

/// Fits a quadratic or cubic bezier curve, returned with its maximum deviation.
fn fit_curve(points: &[Vector2]) -> Option<(Shape, f64)> {
    let size = extent(points);
    let start = points[0];
    let end = points[points.len() - 1];
    let quadratic = fit_bezier(points, 1).map(|(cps, error)| {
        let shape = Shape::QuadraticBezier(QuadraticBezier {
            start,
            cp: cps[0],
            end,
        });
        (shape, error)
    });
    if let Some((_, error)) = &quadratic
        && *error < size * FAITHFUL_TOLERANCE
    {
        return quadratic;
    }
    let cubic = fit_bezier(points, 2).map(|(cps, error)| {
        let shape = Shape::CubicBezier(CubicBezier {
            start,
            cp1: cps[0],
            cp2: cps[1],
            end,
        });
        (shape, error)
    });
    cubic
        .filter(|(_, error)| *error < size * CURVE_TOLERANCE)
        .or(quadratic.filter(|(_, error)| *error < size * CURVE_TOLERANCE))
}

/// Least squares fit of the `n` (1 or 2) inner control points of a bezier curve with fixed ends.
fn fit_bezier(points: &[Vector2], n: usize) -> Option<(Vec<Vector2>, f64)> {
    let start = points[0];
    let end = points[points.len() - 1];
    let mut params = chord_parameters(points)?;

    let mut fitted = None;
    for _ in 0..12 {
        let (mut a11, mut a12, mut a22) = (0.0, 0.0, 0.0);
        let (mut b1, mut b2) = (Vector2::ZERO, Vector2::ZERO);
        for (&p, &t) in points.iter().zip(&params) {
            let s = 1.0 - t;
            let (w1, w2, ends) = if n == 1 {
                (2.0 * s * t, 0.0, start * (s * s) + end * (t * t))
            } else {
                (
                    3.0 * s * s * t,
                    3.0 * s * t * t,
                    start * (s * s * s) + end * (t * t * t),
                )
            };
            let residual = p - ends;
            a11 += w1 * w1;
            a12 += w1 * w2;
            a22 += w2 * w2;
            b1 += residual * w1;
            b2 += residual * w2;
        }
        let cps = if n == 1 {
            if a11 <= 0.0 {
                return None;
            }
            vec![b1 / a11]
        } else {
            let determinant = a11 * a22 - a12 * a12;
            if determinant.abs() < 1e-12 {
                return None;
            }
            vec![
                (b1 * a22 - b2 * a12) / determinant,
                (b2 * a11 - b1 * a12) / determinant,
            ]
        };

        // Reparameterize by projecting every point onto the curve
        let (error, _) = project_onto(points, &mut params, |t| {
            let s = 1.0 - t;
            if n == 1 {
                start * (s * s) + cps[0] * (2.0 * s * t) + end * (t * t)
            } else {
                start * (s * s * s)
                    + cps[0] * (3.0 * s * s * t)
                    + cps[1] * (3.0 * s * t * t)
                    + end * (t * t * t)
            }
        });
        fitted = Some((cps, error));
    }

    fitted
}

fn snap_to_axis(start: Vector2, end: Vector2) -> Vector2 {
    let delta = end - start;
    let angle = delta.y.atan2(delta.x);
    let quarter = (angle / FRAC_PI_2).round() * FRAC_PI_2;
    if (angle - quarter).abs() < AXIS_SNAP * 0.75 {
        start + Vector2::new(quarter.cos(), quarter.sin()) * delta.length()
    } else {
        end
    }
}

fn segment_distance(p: Vector2, a: Vector2, b: Vector2) -> f64 {
    let ab = b - a;
    let length_squared = ab.length_squared();
    if length_squared == 0.0 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / length_squared).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Mean distance of the points to the path.
fn mean_distance(points: &[Vector2], path: &[Vector2], closed: bool) -> f64 {
    let segments = if closed { path.len() } else { path.len() - 1 };
    points
        .iter()
        .map(|&p| {
            (0..segments)
                .map(|i| segment_distance(p, path[i], path[(i + 1) % path.len()]))
                .fold(f64::MAX, f64::min)
        })
        .sum::<f64>()
        / points.len() as f64
}

/// Resamples the path into `count` equidistant points.
fn resample(points: &[Vector2], count: usize) -> Vec<Vector2> {
    let total = path_length(points);
    if points.len() < 2 || total <= 0.0 {
        return points.to_vec();
    }
    let step = total / (count - 1) as f64;
    let mut resampled = vec![points[0]];
    let mut travelled = 0.0;
    for w in points.windows(2) {
        let length = w[0].distance(w[1]);
        while resampled.len() < count - 1 && travelled + length >= step * resampled.len() as f64 {
            let t = (step * resampled.len() as f64 - travelled) / length;
            resampled.push(w[0].lerp(w[1], t));
        }
        travelled += length;
    }
    resampled.push(points[points.len() - 1]);
    resampled
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic substitute for hand jitter.
    fn wobble(i: usize) -> Vector2 {
        let t = i as f64;
        Vector2::new((t * 0.73).sin() + (t * 0.31).cos(), (t * 0.57).cos()) * 1.2
    }

    fn trace(vertices: &[(f64, f64)]) -> Vec<Vector2> {
        let mut points = vec![];
        for w in vertices.windows(2) {
            let a = Vector2::new(w[0].0, w[0].1);
            let b = Vector2::new(w[1].0, w[1].1);
            for i in 0..40 {
                points.push(a.lerp(b, i as f64 / 40.0) + wobble(points.len()));
            }
        }
        let last = vertices[vertices.len() - 1];
        points.push(Vector2::new(last.0, last.1));
        points
    }

    fn oval(rx: f64, ry: f64, angle: f64, turns: f64) -> Vec<Vector2> {
        let affine = DAffine2::from_angle_translation(angle, Vector2::new(300.0, 300.0));
        (0..=120)
            .map(|i| {
                let t = TAU * turns * i as f64 / 120.0;
                affine.transform_point2(Vector2::new(rx * t.cos(), ry * t.sin())) + wobble(i)
            })
            .collect()
    }

    fn shape_of(points: &[Vector2]) -> Option<Shape> {
        match recognize_shape(points)?.figure {
            Figure::Shape(shape) => Some(shape),
            Figure::Spline(_) => None,
        }
    }

    /// A hand drawn curve through the points.
    fn through(points: &[(f64, f64)]) -> Vec<Vector2> {
        let at = |i: usize| {
            let (x, y) = points[i.min(points.len() - 1)];
            Vector2::new(x, y)
        };
        (0..points.len() - 1)
            .flat_map(|i| {
                let (a, b, c, d) = (at(i.saturating_sub(1)), at(i), at(i + 1), at(i + 2));
                (0..20).map(move |step| {
                    let t = f64::from(step) / 20.0;
                    (b * 2.0
                        + (c - a) * t
                        + (a * 2.0 - b * 5.0 + c * 4.0 - d) * (t * t)
                        + (b * 3.0 - a - c * 3.0 + d) * (t * t * t))
                        * 0.5
                })
            })
            .enumerate()
            .map(|(i, p)| p + wobble(i))
            .collect()
    }

    #[test]
    fn shaky_lines_stay_lines() {
        let shaky: Vec<Vector2> = (0..=100)
            .map(|i| {
                let x = f64::from(i) * 3.0;
                Vector2::new(x, 22.0 * (x / 300.0 * TAU).sin()) + wobble(i as usize)
            })
            .collect();
        let shape = shape_of(&shaky);
        assert!(matches!(shape, Some(Shape::Line(_))), "{shape:?}");
    }

    #[test]
    fn clipped_corners_are_completed() {
        let shape = shape_of(&trace(&[
            (98., 213.),
            (197., 99.),
            (232., 97.),
            (401., 237.),
            (285., 371.),
            (98., 213.),
        ]));
        assert!(matches!(shape, Some(Shape::Rectangle(_))), "{shape:?}");
    }

    #[test]
    fn bumpy_arcs_become_circular() {
        let drawn = through(&[
            (793., 506.),
            (762., 440.),
            (762., 360.),
            (800., 296.),
            (890., 269.),
            (945., 280.),
            (968., 300.),
            (997., 322.),
            (1019., 380.),
            (1019., 440.),
            (978., 506.),
        ]);
        let Some(Figure::Spline(arc)) = recognize_shape(&drawn).map(|r| r.figure) else {
            panic!("not an arc");
        };
        let center = Vector2::new(890.0, 400.0);
        let radius = arc.start.distance(center);
        for [_, _, end] in arc.segments {
            assert!((end.distance(center) - radius).abs() < 6.0, "{end:?}");
        }
    }

    #[test]
    fn winding_curves_become_splines() {
        let hook = through(&[
            (1845., 190.),
            (1765., 320.),
            (1850., 410.),
            (2000., 520.),
            (2085., 660.),
            (2085., 800.),
            (1990., 940.),
            (1740., 1040.),
            (1400., 1120.),
            (950., 1155.),
            (650., 1090.),
            (500., 980.),
            (440., 820.),
            (415., 705.),
        ]);
        let double_loop = through(&[
            (1055., 177.),
            (960., 150.),
            (780., 190.),
            (630., 295.),
            (570., 430.),
            (620., 525.),
            (780., 560.),
            (1000., 530.),
            (1360., 475.),
            (1550., 540.),
            (1590., 660.),
            (1520., 830.),
            (1330., 955.),
            (1030., 1030.),
            (850., 995.),
            (775., 890.),
            (785., 790.),
        ]);
        for drawn in [hook, double_loop] {
            let Some(Figure::Spline(spline)) = recognize_shape(&drawn).map(|r| r.figure) else {
                panic!("not a spline");
            };
            let path = spline.pen_path().unwrap();
            assert!(path.segments.len() > 500, "too coarse to be drawn smoothly");
            let fitted: Vec<Vector2> = path
                .to_kurbo_flattened(0.1)
                .elements()
                .iter()
                .filter_map(|element| element.end_point())
                .map(|p| Vector2::new(p.x, p.y))
                .collect();
            let deviation = drawn
                .iter()
                .map(|&p| mean_distance(&[p], &fitted, false))
                .fold(0.0, f64::max);
            assert!(deviation < extent(&drawn) * 0.015, "{deviation}");
        }
    }

    #[test]
    fn line() {
        let Some(Shape::Line(line)) = shape_of(&trace(&[(0.0, 0.0), (300.0, 8.0)])) else {
            panic!("not a line");
        };
        assert!((line.start.y - line.end.y).abs() < 1e-9);
    }

    #[test]
    fn circle() {
        for turns in [0.95, 1.0, 1.08] {
            let shape = shape_of(&oval(100.0, 100.0, 0.0, turns));
            let Some(Shape::Ellipse(circle)) = shape else {
                panic!("not a circle: {shape:?}");
            };
            assert_eq!(circle.radii.x, circle.radii.y);
            assert!((circle.radii.x - 100.0).abs() < 6.0);
        }
    }

    #[test]
    fn ellipse() {
        for (rx, ry, angle) in [(150.0, 70.0, 0.0), (180.0, 50.0, 0.6), (60.0, 140.0, -0.3)] {
            let shape = shape_of(&oval(rx, ry, angle, 1.0));
            assert!(matches!(shape, Some(Shape::Ellipse(_))), "{shape:?}");
        }
    }

    #[test]
    fn rectangle() {
        let drawn = trace(&[
            (100.0, 100.0),
            (400.0, 106.0),
            (396.0, 300.0),
            (98.0, 296.0),
            (101.0, 108.0),
        ]);
        let shape = shape_of(&drawn);
        let Some(Shape::Rectangle(rect)) = shape else {
            panic!("not a rectangle: {shape:?}");
        };
        assert!((rect.cuboid.half_extents.x - 149.0).abs() < 8.0);
        assert!((rect.cuboid.half_extents.y - 96.0).abs() < 8.0);
    }

    #[test]
    fn rectangle_started_mid_edge() {
        let drawn = trace(&[
            (250.0, 100.0),
            (400.0, 100.0),
            (400.0, 300.0),
            (100.0, 300.0),
            (100.0, 100.0),
            (245.0, 102.0),
        ]);
        let shape = shape_of(&drawn);
        assert!(matches!(shape, Some(Shape::Rectangle(_))), "{shape:?}");
    }

    #[test]
    fn triangle_and_pentagon() {
        let triangle = trace(&[
            (100.0, 300.0),
            (250.0, 80.0),
            (400.0, 300.0),
            (105.0, 297.0),
        ]);
        let shape = shape_of(&triangle);
        assert!(
            matches!(&shape, Some(Shape::Polygon(p)) if p.path.len() == 2),
            "{shape:?}"
        );

        let pentagon: Vec<(f64, f64)> = (0..=5)
            .map(|i| {
                let t = TAU * i as f64 / 5.0;
                (300.0 + 150.0 * t.cos(), 300.0 + 150.0 * t.sin())
            })
            .collect();
        let shape = shape_of(&trace(&pentagon));
        assert!(
            matches!(&shape, Some(Shape::Polygon(p)) if p.path.len() == 4),
            "{shape:?}"
        );
    }

    #[test]
    fn polyline() {
        let shape = shape_of(&trace(&[(0.0, 0.0), (200.0, 0.0), (200.0, 150.0)]));
        assert!(
            matches!(&shape, Some(Shape::Polyline(p)) if p.path.len() == 2),
            "{shape:?}"
        );
    }

    /// Hand drawn polygons: unevenly bowed edges, many corners, ends not quite meeting.
    fn bowed(vertices: &[(f64, f64)]) -> Vec<Vector2> {
        let mut points = vec![];
        for (edge, w) in vertices.windows(2).enumerate() {
            let a = Vector2::new(w[0].0, w[0].1);
            let b = Vector2::new(w[1].0, w[1].1);
            let bow = (b - a).perp() * if edge % 2 == 0 { 0.06 } else { -0.04 };
            for i in 0..40 {
                let t = f64::from(i) / 40.0;
                points.push(a.lerp(b, t) + bow * (PI * t).sin() + wobble(points.len()));
            }
        }
        points
    }

    #[test]
    fn many_cornered_polygons() {
        let arrowhead = bowed(&[
            (283.0, 466.0),
            (338.0, 550.0),
            (453.0, 495.0),
            (875.0, 765.0),
            (653.0, 882.0),
            (556.0, 700.0),
            (393.0, 783.0),
            (146.0, 593.0),
            (248.0, 485.0),
        ]);
        let shape = shape_of(&arrowhead);
        assert!(
            matches!(&shape, Some(Shape::Polygon(p)) if (7..=8).contains(&p.path.len())),
            "{shape:?}"
        );

        let spiked = bowed(&[
            (508.0, 300.0),
            (513.0, 202.0),
            (538.0, 296.0),
            (662.0, 198.0),
            (740.0, 365.0),
            (568.0, 510.0),
            (478.0, 348.0),
            (508.0, 300.0),
        ]);
        let shape = shape_of(&spiked);
        assert!(
            matches!(&shape, Some(Shape::Polygon(p)) if (5..=6).contains(&p.path.len())),
            "{shape:?}"
        );
    }

    #[test]
    fn curves() {
        let arc = oval(150.0, 150.0, PI, 0.4);
        let shape = shape_of(&arc);
        assert!(
            matches!(
                shape,
                Some(Shape::QuadraticBezier(_) | Shape::CubicBezier(_))
            ),
            "{shape:?}"
        );

        let wave: Vec<Vector2> = (0..=100)
            .map(|i| {
                let x = i as f64 * 4.0;
                Vector2::new(x, 70.0 * (x / 400.0 * TAU).sin()) + wobble(i)
            })
            .collect();
        let shape = shape_of(&wave);
        assert!(matches!(shape, Some(Shape::CubicBezier(_))), "{shape:?}");
    }

    #[test]
    fn irregular_input_is_left_alone() {
        // cursive loops
        let scrawl: Vec<Vector2> = (0..=300)
            .map(|i| {
                let t = f64::from(i) / 300.0 * 5.0 * TAU;
                Vector2::new(t * 8.0 - 30.0 * t.sin(), -40.0 * t.cos())
            })
            .collect();
        let shape = shape_of(&scrawl);
        assert!(shape.is_none(), "{shape:?}");
        assert!(shape_of(&[Vector2::ZERO]).is_none());
        assert!(shape_of(&[Vector2::ZERO, Vector2::ZERO]).is_none());
    }

    #[test]
    fn dragging_resizes() {
        let recognized = recognize_shape(&oval(100.0, 100.0, 0.0, 1.0)).unwrap();
        let grab = recognized.anchor + Vector2::new(100.0, 0.0);
        let target = recognized.anchor + Vector2::new(200.0, 0.0);
        let Figure::Shape(Shape::Ellipse(resized)) = recognized.dragged(grab, target) else {
            panic!("shape kind changed");
        };
        assert!(resized.affine.translation.distance(recognized.anchor) < 1e-6);
        let radius = resized
            .affine
            .transform_vector2(Vector2::X * resized.radii.x);
        assert!((radius.length() - 200.0).abs() < 12.0);
    }
}
