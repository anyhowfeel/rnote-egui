//! Recognition of gestures in freehand input.

// Modules
mod arc;
pub mod scribble;
pub mod shape;
pub mod snap;
pub mod spline;
mod triangle;

// Re-exports
pub use scribble::Scribble;
pub use shape::{Figure, RecognizedShape, recognize_shape};
pub use snap::SnapTargets;
pub use spline::Spline;

use p2d::math::Vector2;

/// Removes consecutive points which are closer than `min_distance`.
fn dedup_points(points: &[Vector2], min_distance: f64) -> Vec<Vector2> {
    let mut deduped: Vec<Vector2> = Vec::with_capacity(points.len());
    for &point in points {
        if deduped
            .last()
            .is_none_or(|last| last.distance(point) >= min_distance)
        {
            deduped.push(point);
        }
    }
    deduped
}

fn mean(points: &[Vector2]) -> Vector2 {
    points.iter().copied().sum::<Vector2>() / points.len() as f64
}

/// Total least squares fit of a line, as (point on the line, direction).
fn fit_line(points: &[Vector2]) -> (Vector2, Vector2) {
    let center = mean(points);
    (center, principal_axis(points.iter().map(|&p| p - center)).0)
}

fn path_length(points: &[Vector2]) -> f64 {
    points.windows(2).map(|w| w[0].distance(w[1])).sum()
}

/// How far along the path every point lies, from 0 to 1.
fn chord_parameters(points: &[Vector2]) -> Option<Vec<f64>> {
    let total = path_length(points);
    if total <= 0.0 {
        return None;
    }
    let travelled = points.windows(2).scan(0.0, |travelled, w| {
        *travelled += w[0].distance(w[1]);
        Some(*travelled / total)
    });
    Some(std::iter::once(0.0).chain(travelled).collect())
}

/// Sets every parameter to that of the point on the curve closest to the point it belongs to.
/// Returns the largest of those distances and the index of its point.
fn project_onto(
    points: &[Vector2],
    params: &mut [f64],
    curve: impl Fn(f64) -> Vector2,
) -> (f64, usize) {
    const STEPS: usize = 192;
    let samples: Vec<Vector2> = (0..=STEPS)
        .map(|i| curve(i as f64 / STEPS as f64))
        .collect();
    let mut worst = (0.0, 0);
    for (index, (&p, t)) in points.iter().zip(params).enumerate() {
        let (step, distance) = samples
            .iter()
            .map(|q| q.distance(p))
            .enumerate()
            .fold((0, f64::MAX), |a, b| if b.1 < a.1 { b } else { a });
        *t = step as f64 / STEPS as f64;
        if distance > worst.0 {
            worst = (distance, index);
        }
    }
    worst
}

/// The diagonal of the bounding box.
fn extent(points: &[Vector2]) -> f64 {
    let (mins, maxs) = points.iter().fold(
        (Vector2::splat(f64::MAX), Vector2::splat(f64::MIN)),
        |(mins, maxs), &p| (mins.min(p), maxs.max(p)),
    );
    if points.is_empty() {
        0.0
    } else {
        mins.distance(maxs)
    }
}

/// The principal axis of the vectors, and the share of their spread which lies along it.
fn principal_axis(vectors: impl Iterator<Item = Vector2>) -> (Vector2, f64) {
    let (xx, xy, yy) = vectors.fold((0.0, 0.0, 0.0), |(xx, xy, yy), v| {
        (xx + v.x * v.x, xy + v.x * v.y, yy + v.y * v.y)
    });
    let angle = 0.5 * f64::atan2(2.0 * xy, xx - yy);
    let spread = ((xx - yy).powi(2) + 4.0 * xy * xy).sqrt();
    let share = if xx + yy > 0.0 {
        0.5 * (1.0 + spread / (xx + yy))
    } else {
        0.0
    };
    (Vector2::new(angle.cos(), angle.sin()), share)
}
