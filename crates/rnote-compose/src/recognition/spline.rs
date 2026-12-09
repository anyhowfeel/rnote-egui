//! Smooth curves too winding for a single bezier curve.

use super::{chord_parameters, extent, project_onto};
use crate::Transformable;
use crate::ext::Vector2Ext;
use crate::penpath::PenPath;
use p2d::math::Vector2;

/// Maximum deviation from the drawn path, relative to its extent.
const TOLERANCE: f64 = 0.01;
/// Strokes needing more curves than this are scrawls rather than drawings.
const MAX_SEGMENTS: usize = 12;
/// Passes of averaging neighbouring samples, to remove hand jitter before fitting.
const SMOOTHING_PASSES: usize = 3;
/// Samples on either side of a point which the tangent there is taken over.
const TANGENT_WINDOW: usize = 2;
/// Curves over fewer samples than this are not split further.
const MIN_SAMPLES: usize = 8;
const REFINEMENTS: usize = 5;

/// A chain of cubic bezier curves with continuous direction.
#[derive(Debug, Clone, PartialEq)]
pub struct Spline {
    /// Where the first curve starts.
    pub start: Vector2,
    /// The two control points and the end of every curve.
    pub segments: Vec<[Vector2; 3]>,
}

impl Spline {
    /// The spline as a pen path of constant pressure.
    pub fn pen_path(&self) -> Option<PenPath> {
        let point = |p: Vector2| p.to_kurbo_point();
        let mut path = kurbo::BezPath::new();
        path.move_to(point(self.start));
        for &[cp1, cp2, end] in &self.segments {
            path.curve_to(point(cp1), point(cp2), point(end));
        }
        PenPath::trace(path).pop()
    }

    /// Moves the two ends, each together with the control point which gives it its direction.
    pub(super) fn move_ends(&mut self, offset: impl Fn(Vector2) -> Vector2) {
        let start_offset = offset(self.start);
        self.start += start_offset;
        if let Some(first) = self.segments.first_mut() {
            first[0] += start_offset;
        }
        if let Some(last) = self.segments.last_mut() {
            let end_offset = offset(last[2]);
            last[1] += end_offset;
            last[2] += end_offset;
        }
    }

    fn map(&mut self, f: impl Fn(Vector2) -> Vector2) {
        self.start = f(self.start);
        for point in self.segments.iter_mut().flatten() {
            *point = f(*point);
        }
    }
}

impl Transformable for Spline {
    fn translate(&mut self, offset: Vector2) {
        self.map(|p| p + offset);
    }

    fn rotate(&mut self, angle: f64, center: Vector2) {
        let rotation = Vector2::new(angle.cos(), angle.sin());
        self.map(|p| center + rotation.rotate(p - center));
    }

    fn scale(&mut self, scale: Vector2) {
        self.map(|p| p * scale);
    }
}

/// Fits a spline to equidistant samples of a stroke, unless that takes too many curves.
pub(super) fn fit_spline(samples: &[Vector2]) -> Option<Spline> {
    if samples.len() < MIN_SAMPLES {
        return None;
    }
    let points = smooth(samples);
    let last = points.len() - 1;
    let mut fitter = Fitter {
        tolerance: extent(&points) * TOLERANCE,
        segments: vec![],
    };
    fitter.fit(
        &points,
        tangent(&points, 0, TANGENT_WINDOW + 1),
        tangent(&points, last, last - TANGENT_WINDOW - 1),
    )?;
    Some(Spline {
        start: points[0],
        segments: fitter.segments,
    })
}

/// Averages every point with its neighbours, keeping the ends.
fn smooth(points: &[Vector2]) -> Vec<Vector2> {
    let mut smoothed = points.to_vec();
    for _ in 0..SMOOTHING_PASSES {
        let previous = smoothed.clone();
        for i in 1..previous.len() - 1 {
            smoothed[i] = (previous[i - 1] + previous[i] * 2.0 + previous[i + 1]) * 0.25;
        }
    }
    smoothed
}

fn tangent(points: &[Vector2], from: usize, to: usize) -> Vector2 {
    (points[to] - points[from]).normalize_or_zero()
}

struct Fitter {
    tolerance: f64,
    segments: Vec<[Vector2; 3]>,
}

impl Fitter {
    /// Appends curves following the points, which leave the first one in `leaving` direction and
    /// reach the last one from the `arriving` direction, both pointing into the curve.
    ///
    /// This is the algorithm of P. J. Schneider, "An Algorithm for Automatically Fitting
    /// Digitized Curves", Graphics Gems, 1990.
    fn fit(&mut self, points: &[Vector2], leaving: Vector2, arriving: Vector2) -> Option<()> {
        let (curve, error, worst) = fit_one(points, leaving, arriving)?;
        if error <= self.tolerance || points.len() < MIN_SAMPLES {
            self.segments.push(curve);
            return (self.segments.len() <= MAX_SEGMENTS).then_some(());
        }
        let split = worst.clamp(MIN_SAMPLES / 2 - 1, points.len() - MIN_SAMPLES / 2);
        let through = tangent(
            points,
            split.saturating_sub(TANGENT_WINDOW),
            (split + TANGENT_WINDOW).min(points.len() - 1),
        );
        self.fit(&points[..=split], leaving, -through)?;
        self.fit(&points[split..], through, arriving)
    }
}

/// The best single curve with the given end directions, its largest deviation and where it is.
fn fit_one(
    points: &[Vector2],
    leaving: Vector2,
    arriving: Vector2,
) -> Option<([Vector2; 3], f64, usize)> {
    let start = points[0];
    let end = points[points.len() - 1];
    let mut params = chord_parameters(points)?;
    let fallback = start.distance(end) / 3.0;
    let mut best = None;
    for _ in 0..REFINEMENTS {
        // Least squares for the distances of the control points from the ends
        let (mut a11, mut a12, mut a22, mut b1, mut b2) = (0.0, 0.0, 0.0, 0.0, 0.0);
        for (&p, &t) in points.iter().zip(&params) {
            let s = 1.0 - t;
            let (near_start, near_end) = (3.0 * s * s * t, 3.0 * s * t * t);
            let along_start = leaving * near_start;
            let along_end = arriving * near_end;
            let residual = p - start * (s * s * s + near_start) - end * (t * t * t + near_end);
            a11 += along_start.length_squared();
            a12 += along_start.dot(along_end);
            a22 += along_end.length_squared();
            b1 += residual.dot(along_start);
            b2 += residual.dot(along_end);
        }
        let determinant = a11 * a22 - a12 * a12;
        let mut reach = (
            (b1 * a22 - b2 * a12) / determinant,
            (b2 * a11 - b1 * a12) / determinant,
        );
        if !(reach.0 > 0.0 && reach.1 > 0.0) {
            reach = (fallback, fallback);
        }
        let curve = [start + leaving * reach.0, end + arriving * reach.1, end];
        let (error, worst) = project_onto(points, &mut params, |t| {
            let s = 1.0 - t;
            start * (s * s * s)
                + curve[0] * (3.0 * s * s * t)
                + curve[1] * (3.0 * s * t * t)
                + end * (t * t * t)
        });
        best = Some((curve, error, worst));
    }
    best
}
