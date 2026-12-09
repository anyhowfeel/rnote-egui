//! Open strokes meant as a part of a circle.

use super::mean;
use super::spline::Spline;
use p2d::math::Vector2;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// Arcs spanning less than this are as well described by a single bezier curve.
const MIN_SWEEP: f64 = 150.0 * PI / 180.0;
/// Maximum mean and largest deviation from the circle, relative to its radius.
const MEAN_TOLERANCE: f64 = 0.045;
const MAX_TOLERANCE: f64 = 0.12;
/// How much further than its sweep the stroke may travel around the center, going back and forth.
const BACKTRACKING: f64 = 1.1;

/// The circular arc which equidistant samples of a stroke follow, if they do.
pub(super) fn fit_arc(samples: &[Vector2]) -> Option<Spline> {
    let (center, radius) = fit_circle(samples)?;
    let deviations: Vec<f64> = samples
        .iter()
        .map(|p| (p.distance(center) - radius).abs() / radius)
        .collect();
    let mean_deviation = deviations.iter().sum::<f64>() / deviations.len() as f64;
    if mean_deviation > MEAN_TOLERANCE || deviations.iter().any(|&d| d > MAX_TOLERANCE) {
        return None;
    }

    let turns = samples
        .windows(2)
        .map(|w| (w[0] - center).angle_to(w[1] - center));
    let sweep: f64 = turns.clone().sum();
    let travelled: f64 = turns.map(f64::abs).sum();
    if !(MIN_SWEEP..TAU).contains(&sweep.abs()) || travelled > sweep.abs() * BACKTRACKING {
        return None;
    }
    let first = samples[0] - center;
    Some(arc(center, radius, first.y.atan2(first.x), sweep))
}

/// The least squares circle through the points, by the method of Kåsa.
fn fit_circle(points: &[Vector2]) -> Option<(Vector2, f64)> {
    let middle = mean(points);
    let (mut xx, mut xy, mut yy, mut right) = (0.0, 0.0, 0.0, Vector2::ZERO);
    for p in points {
        let d = p - middle;
        xx += d.x * d.x;
        xy += d.x * d.y;
        yy += d.y * d.y;
        right += d * d.length_squared() * 0.5;
    }
    let determinant = xx * yy - xy * xy;
    if determinant <= f64::EPSILON * (xx + yy).powi(2) {
        return None;
    }
    let offset =
        Vector2::new(right.x * yy - right.y * xy, right.y * xx - right.x * xy) / determinant;
    let radius = (offset.length_squared() + (xx + yy) / points.len() as f64).sqrt();
    Some((middle + offset, radius))
}

/// The arc as bezier curves, none spanning more than a quarter circle.
fn arc(center: Vector2, radius: f64, start: f64, sweep: f64) -> Spline {
    let count = (sweep.abs() / FRAC_PI_2).ceil();
    let step = sweep / count;
    // The control point distance which makes a bezier curve match a circle best
    let reach = radius * 4.0 / 3.0 * (step / 4.0).tan();
    let at = |i: f64| {
        let angle = start + step * i;
        let outward = Vector2::new(angle.cos(), angle.sin());
        (center + outward * radius, outward.perp() * reach)
    };
    Spline {
        start: at(0.0).0,
        segments: (0..count as usize)
            .map(|i| {
                let (from, leaving) = at(i as f64);
                let (to, arriving) = at(i as f64 + 1.0);
                [from + leaving, to - arriving, to]
            })
            .collect(),
    }
}
