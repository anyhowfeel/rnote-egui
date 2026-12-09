//! Makes roughly drawn special triangles exact.

use super::mean;
use super::shape::AXIS_SNAP;
use p2d::math::Vector2;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

/// Maximum deviation of every angle of a triangle meant to be equilateral from 60°.
const EQUILATERAL_TOLERANCE: f64 = 9.0 * PI / 180.0;
/// Maximum deviation of an angle meant to be right.
const RIGHT_TOLERANCE: f64 = 10.0 * PI / 180.0;
/// Maximum relative length difference of sides meant to be equal.
const SIDE_TOLERANCE: f64 = 0.1;

/// Turns triangles which are close to equilateral, right angled or isosceles into exactly that,
/// and makes a nearly horizontal or vertical side exactly so.
pub(super) fn regularize(corners: [Vector2; 3]) -> [Vector2; 3] {
    let angles: [f64; 3] = std::array::from_fn(|i| turn_at(&corners, i).abs());
    let regular = if angles
        .iter()
        .all(|angle| (angle - PI / 3.0).abs() < EQUILATERAL_TOLERANCE)
    {
        equilateral(&corners)
    } else if let Some(apex) = (0..3).find(|&i| (angles[i] - FRAC_PI_2).abs() < RIGHT_TOLERANCE) {
        right_angled(corners, apex)
    } else {
        isosceles(corners)
    };
    align_to_axes(regular)
}

/// The vectors from the corner `i` to the following two corners.
fn legs(corners: &[Vector2; 3], i: usize) -> (Vector2, Vector2) {
    (
        corners[(i + 1) % 3] - corners[i],
        corners[(i + 2) % 3] - corners[i],
    )
}

/// The signed angle between the legs at the corner `i`.
fn turn_at(corners: &[Vector2; 3], i: usize) -> f64 {
    let (a, b) = legs(corners, i);
    a.angle_to(b)
}

fn nearly_equal(a: f64, b: f64) -> bool {
    (a - b).abs() <= a.max(b) * SIDE_TOLERANCE
}

fn direction(angle: f64) -> Vector2 {
    Vector2::new(angle.cos(), angle.sin())
}

fn equilateral(corners: &[Vector2; 3]) -> [Vector2; 3] {
    let center = mean(corners);
    let radius = corners.iter().map(|c| c.distance(center)).sum::<f64>() / 3.0;
    let step = turn_at(corners, 0).signum() * TAU / 3.0;
    let phases = corners.map(|c| (c - center).y.atan2((c - center).x));
    // Tripled angles are the same for all three corners, which makes them averageable
    let (sin, cos) = phases.iter().fold((0.0, 0.0), |(sin, cos), phase| {
        (sin + (3.0 * phase).sin(), cos + (3.0 * phase).cos())
    });
    let mut first = f64::atan2(sin, cos) / 3.0;
    first += ((phases[0] - first) / step).round() * step;
    std::array::from_fn(|i| center + direction(first + step * i as f64) * radius)
}

fn right_angled(mut corners: [Vector2; 3], apex: usize) -> [Vector2; 3] {
    let (a, b) = legs(&corners, apex);
    let turn = a.angle_to(b);
    let correction = (turn - turn.signum() * FRAC_PI_2) * 0.5;
    let mut lengths = (a.length(), b.length());
    if nearly_equal(lengths.0, lengths.1) {
        let both = (lengths.0 + lengths.1) * 0.5;
        lengths = (both, both);
    }
    let a = direction(a.y.atan2(a.x) + correction) * lengths.0;
    let b = direction(b.y.atan2(b.x) - correction) * lengths.1;
    corners[(apex + 1) % 3] = corners[apex] + a;
    corners[(apex + 2) % 3] = corners[apex] + b;
    corners
}

/// Moves the apex between the two most similar sides onto the bisector of the third.
fn isosceles(mut corners: [Vector2; 3]) -> [Vector2; 3] {
    let difference = |i: usize| {
        let (a, b) = legs(&corners, i);
        (a.length() - b.length()).abs() / a.length().max(b.length())
    };
    let Some(apex) = (0..3)
        .min_by(|&i, &j| difference(i).total_cmp(&difference(j)))
        .filter(|&i| difference(i) <= SIDE_TOLERANCE)
    else {
        return corners;
    };
    let (left, right) = (corners[(apex + 1) % 3], corners[(apex + 2) % 3]);
    let middle = left.midpoint(right);
    let normal = (right - left).perp().normalize_or_zero();
    corners[apex] = middle + normal * (corners[apex] - middle).dot(normal);
    corners
}

/// Rotates the triangle about its center, if one side is nearly horizontal or vertical.
fn align_to_axes(corners: [Vector2; 3]) -> [Vector2; 3] {
    let deviation = (0..3)
        .map(|i| {
            let (side, _) = legs(&corners, i);
            let angle = side.y.atan2(side.x);
            angle - (angle / FRAC_PI_2).round() * FRAC_PI_2
        })
        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
        .filter(|deviation| deviation.abs() < AXIS_SNAP);
    let Some(deviation) = deviation else {
        return corners;
    };
    let center = mean(&corners);
    let rotation = direction(-deviation);
    corners.map(|c| center + rotation.rotate(c - center))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sides(corners: [(f64, f64); 3]) -> ([Vector2; 3], [f64; 3]) {
        let regular = regularize(corners.map(|(x, y)| Vector2::new(x, y)));
        let lengths = std::array::from_fn(|i| legs(&regular, i).0.length());
        (regular, lengths)
    }

    #[test]
    fn equilateral_triangles_get_equal_sides_and_a_flat_base() {
        for corners in [
            [(0.0, 0.0), (200.0, 6.0), (106.0, -165.0)],
            [(106.0, -165.0), (200.0, 6.0), (0.0, 0.0)],
        ] {
            let (regular, lengths) = sides(corners);
            assert!((lengths[0] - lengths[1]).abs() < 1e-9);
            assert!((lengths[0] - lengths[2]).abs() < 1e-9);
            assert!(
                (0..3).any(|i| legs(&regular, i).0.y.abs() < 1e-9),
                "{regular:?}"
            );
            assert!(regular[0].distance(Vector2::new(corners[0].0, corners[0].1)) < 15.0);
        }
    }

    #[test]
    fn right_angles_become_exact() {
        let (regular, lengths) = sides([(0.0, 0.0), (0.0, 200.0), (300.0, 212.0)]);
        assert!((turn_at(&regular, 1).abs() - FRAC_PI_2).abs() < 1e-9);
        assert!(legs(&regular, 0).0.x.abs() < 1e-9, "{regular:?}");
        assert!(lengths[0] < 220.0 && lengths[1] > 280.0);
    }

    #[test]
    fn isosceles_triangles_get_two_equal_sides() {
        let (_, lengths) = sides([(0.0, 0.0), (100.0, 0.0), (58.0, -200.0)]);
        assert!((lengths[1] - lengths[2]).abs() < 1e-9, "{lengths:?}");
    }

    #[test]
    fn other_triangles_stay() {
        let corners = [(0.0, 0.0), (400.0, 150.0), (60.0, 90.0)];
        let (regular, _) = sides(corners);
        assert_eq!(regular, corners.map(|(x, y)| Vector2::new(x, y)));
    }
}
