//! Detects a deliberate zigzag, used to erase what is underneath it.
//!
//! The zigzag alone is not enough to tell it apart from handwriting (think "mmm"), so the
//! caller additionally has to check which existing paths it crosses with [Scribble::targets].

use super::{dedup_points, extent, path_length, principal_axis};
use p2d::math::Vector2;

/// Minimum amount of back and forth passes.
const MIN_PASSES: usize = 5;
/// A direction change only counts after travelling back this share of the zigzag amplitude.
const REVERSAL_HYSTERESIS: f64 = 0.25;
/// Minimum share of motion along the main axis.
const MIN_AXIS_SHARE: f64 = 0.7;
/// Minimum travelled distance along the main axis, relative to the zigzag amplitude.
const MIN_TRAVEL: f64 = 3.2;
/// Crossings needed for a single path to be erased.
const MIN_CROSSINGS: usize = 2;
/// Passes which need to cross something for the gesture to count as erasing.
const MIN_CROSSING_PASSES: usize = 3;
/// Share of a path which has to be covered to be erased without being crossed.
const COVERED_SHARE: f64 = 0.85;

/// A detected zigzag.
#[derive(Debug, Clone)]
pub struct Scribble {
    points: Vec<Vector2>,
    /// Indices into `points` where the passes start and end.
    turns: Vec<usize>,
    hull: Vec<Vector2>,
}

impl Scribble {
    /// Detects whether the input is a zigzag.
    pub fn detect(input: &[Vector2]) -> Option<Self> {
        let size = extent(input);
        if !size.is_finite() || size <= 0.0 {
            return None;
        }
        let points = dedup_points(input, size * 0.01);
        if points.len() <= MIN_PASSES {
            return None;
        }

        // Scaled so that every segment is weighted by its length
        let (axis, share) = principal_axis(points.windows(2).map(|w| {
            let segment = w[1] - w[0];
            segment / segment.length().sqrt()
        }));
        if share < MIN_AXIS_SHARE {
            return None;
        }

        let projected: Vec<f64> = points.iter().map(|p| p.dot(axis)).collect();
        let range = projected.iter().copied().fold(f64::MIN, f64::max)
            - projected.iter().copied().fold(f64::MAX, f64::min);
        let hysteresis = range * REVERSAL_HYSTERESIS;

        let mut turns = vec![0];
        let mut direction = 0.0;
        let mut extreme = 0;
        for i in 1..projected.len() {
            if direction == 0.0 {
                let moved = projected[i] - projected[0];
                if moved.abs() > hysteresis {
                    direction = moved.signum();
                    extreme = i;
                }
            } else if (projected[i] - projected[extreme]) * direction > 0.0 {
                extreme = i;
            } else if (projected[extreme] - projected[i]) * direction > hysteresis {
                turns.push(extreme);
                direction = -direction;
                extreme = i;
            }
        }
        turns.push(points.len() - 1);

        let passes = turns.len() - 1;
        if passes < MIN_PASSES {
            return None;
        }
        let travel: f64 = points
            .windows(2)
            .map(|w| (w[1] - w[0]).dot(axis).abs())
            .sum();
        if travel < range * MIN_TRAVEL || path_length(&points) < size * MIN_TRAVEL {
            return None;
        }

        let hull = convex_hull(&points);
        Some(Self {
            points,
            turns,
            hull,
        })
    }

    /// Given candidate paths (as polylines), returns the indices of those the zigzag erases.
    ///
    /// Returns an empty list if the zigzag does not cross existing paths often enough to be
    /// considered an intentional erase.
    pub fn targets(&self, paths: &[Vec<Vec<Vector2>>]) -> Vec<usize> {
        let passes = self.turns.len() - 1;
        let mut crossing_passes = vec![false; passes];
        let mut erased = vec![];

        for (index, path) in paths.iter().enumerate() {
            let mut crossings = 0;
            let mut crossed = vec![];
            for pass in 0..passes {
                let own = &self.points[self.turns[pass]..=self.turns[pass + 1]];
                let count: usize = own
                    .windows(2)
                    .map(|a| {
                        path.iter()
                            .flat_map(|sub| sub.windows(2))
                            .filter(|b| segments_cross(a[0], a[1], b[0], b[1]))
                            .count()
                    })
                    .sum();
                if count > 0 {
                    crossings += count;
                    crossed.push(pass);
                }
            }
            if crossings >= MIN_CROSSINGS {
                erased.push(index);
                for pass in crossed {
                    crossing_passes[pass] = true;
                }
            }
        }

        if crossing_passes.iter().filter(|&&c| c).count() < MIN_CROSSING_PASSES {
            return vec![];
        }

        // Small paths which lie underneath the zigzag (dots, short dashes) are erased with it
        for (index, path) in paths.iter().enumerate() {
            if erased.contains(&index) {
                continue;
            }
            let total = path.iter().map(Vec::len).sum::<usize>();
            let covered = path
                .iter()
                .flatten()
                .filter(|&&p| hull_contains(&self.hull, p))
                .count();
            if total > 0 && covered as f64 >= total as f64 * COVERED_SHARE {
                erased.push(index);
            }
        }

        erased.sort_unstable();
        erased
    }
}

fn segments_cross(a1: Vector2, a2: Vector2, b1: Vector2, b2: Vector2) -> bool {
    let a = a2 - a1;
    let b = b2 - b1;
    let denominator = a.perp_dot(b);
    if denominator == 0.0 {
        return false;
    }
    let t = (b1 - a1).perp_dot(b) / denominator;
    let u = (b1 - a1).perp_dot(a) / denominator;
    // half open, so that crossing through a joint is not counted twice
    (0.0..1.0).contains(&t) && (0.0..1.0).contains(&u)
}

/// Monotone chain, counter clockwise.
fn convex_hull(points: &[Vector2]) -> Vec<Vector2> {
    let mut sorted = points.to_vec();
    sorted.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let half = |points: &mut dyn Iterator<Item = &Vector2>| {
        let mut chain: Vec<Vector2> = vec![];
        for &p in points {
            while chain.len() >= 2 {
                let last = chain[chain.len() - 1];
                let before = chain[chain.len() - 2];
                if (last - before).perp_dot(p - before) > 0.0 {
                    break;
                }
                chain.pop();
            }
            chain.push(p);
        }
        chain.pop();
        chain
    };
    let mut hull = half(&mut sorted.iter());
    hull.extend(half(&mut sorted.iter().rev()));
    hull
}

fn hull_contains(hull: &[Vector2], point: Vector2) -> bool {
    hull.len() >= 3
        && (0..hull.len()).all(|i| {
            let a = hull[i];
            let b = hull[(i + 1) % hull.len()];
            (b - a).perp_dot(point - a) >= 0.0
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zigzag(passes: usize, width: f64, advance: f64) -> Vec<Vector2> {
        let mut points = vec![];
        for pass in 0..passes {
            for i in 0..20 {
                let t = i as f64 / 20.0;
                let x = if pass % 2 == 0 { t } else { 1.0 - t } * width;
                points.push(Vector2::new(x, (pass as f64 + t) * advance));
            }
        }
        points
    }

    fn vertical_line(x: f64) -> Vec<Vec<Vector2>> {
        vec![vec![Vector2::new(x, -50.0), Vector2::new(x, 200.0)]]
    }

    #[test]
    fn zigzag_erases_what_it_crosses() {
        let scribble = Scribble::detect(&zigzag(7, 100.0, 8.0)).expect("a zigzag");
        let dot = vec![vec![Vector2::new(50.0, 20.0), Vector2::new(52.0, 21.0)]];
        let paths = [vertical_line(50.0), vertical_line(400.0), dot];
        assert_eq!(scribble.targets(&paths), vec![0, 2]);
    }

    #[test]
    fn zigzag_over_nothing_erases_nothing() {
        let scribble = Scribble::detect(&zigzag(7, 100.0, 8.0)).expect("a zigzag");
        assert!(scribble.targets(&[vertical_line(400.0)]).is_empty());
        // touching something only in passing is not intentional
        let nick = vec![vec![Vector2::new(95.0, -5.0), Vector2::new(95.0, 10.0)]];
        assert!(scribble.targets(&[nick]).is_empty());
    }

    #[test]
    fn ordinary_strokes_are_no_zigzag() {
        // a line, a "Z", a "W"
        assert!(Scribble::detect(&zigzag(1, 100.0, 8.0)).is_none());
        assert!(Scribble::detect(&zigzag(3, 100.0, 40.0)).is_none());
        assert!(Scribble::detect(&zigzag(4, 100.0, 40.0)).is_none());
        // a spiral turns often but has no main axis
        let spiral: Vec<Vector2> = (0..400)
            .map(|i| {
                let t = i as f64 * 0.1;
                Vector2::new(t.cos(), t.sin()) * (10.0 + t)
            })
            .collect();
        assert!(Scribble::detect(&spiral).is_none());
    }
}
