// Imports
use super::node::DiagramNode;
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rnote_compose::ext::AabbExt;
use serde::{Deserialize, Serialize};

/// Axis of a smart snap guide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "snap_axis")]
pub enum SnapAxis {
    /// Horizontal guide line (constant Y coordinate).
    #[serde(rename = "horizontal")]
    Horizontal,
    /// Vertical guide line (constant X coordinate).
    #[serde(rename = "vertical")]
    Vertical,
}

/// Visual kind of a smart snap guide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "snap_guide_kind")]
pub enum SnapGuideKind {
    /// Edge or center alignment line between shapes.
    #[serde(rename = "alignment")]
    Alignment,
    /// Equal-spacing indicator between three or more shapes.
    #[serde(rename = "equal_spacing")]
    EqualSpacing,
}

/// A single smart snap guide line for rendering Lucidchart-style overlays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename = "snap_guide")]
pub struct SnapGuide {
    pub axis: SnapAxis,
    pub kind: SnapGuideKind,
    /// Constant X (for `Vertical`) or constant Y (for `Horizontal`).
    pub coord: f64,
    /// Start coordinate along the perpendicular axis.
    pub span_start: f64,
    /// End coordinate along the perpendicular axis.
    pub span_end: f64,
    /// Optional spacing distance label (e.g. `"40"` for equal-spacing indicators).
    pub label: Option<String>,
}

/// Output of [`compute_snap_guides`].
#[derive(Debug, Clone, PartialEq)]
pub struct SnapResult {
    /// Translation delta to apply to `moving_bounds` to snap it cleanly.
    pub delta: Vector2,
    /// Resulting snapped bounding box (`moving_bounds.translate(delta)`).
    pub snapped_bounds: Aabb,
    /// Active alignment & equal-spacing guides to display on screen.
    pub guides: Vec<SnapGuide>,
}

/// Alignment mode for [`align_nodes`] and [`align_bounds`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "align_mode")]
pub enum AlignMode {
    #[serde(rename = "left")]
    Left,
    #[serde(rename = "center_h")]
    CenterH,
    #[serde(rename = "right")]
    Right,
    #[serde(rename = "top")]
    Top,
    #[serde(rename = "center_v")]
    CenterV,
    #[serde(rename = "bottom")]
    Bottom,
}

/// Distribution axis for [`distribute_nodes`] and [`distribute_bounds`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "distribute_axis")]
pub enum DistributeAxis {
    #[serde(rename = "horizontal")]
    Horizontal,
    #[serde(rename = "vertical")]
    Vertical,
}

/// Computes Lucidchart-style smart alignment and equal-spacing snap guides for `moving_bounds`
/// relative to `other_bounds` within `threshold` document units.
pub fn compute_snap_guides(
    moving_bounds: Aabb,
    other_bounds: &[Aabb],
    threshold: f64,
) -> SnapResult {
    let thresh = threshold.max(0.0);
    if other_bounds.is_empty() || thresh <= 0.0 {
        return SnapResult {
            delta: Vector2::ZERO,
            snapped_bounds: moving_bounds,
            guides: Vec::new(),
        };
    }

    let mov_cx = moving_bounds.center().x;
    let mov_cy = moving_bounds.center().y;
    let mov_x_anchors = [moving_bounds.mins.x, mov_cx, moving_bounds.maxs.x];
    let mov_y_anchors = [moving_bounds.mins.y, mov_cy, moving_bounds.maxs.y];

    let mut best_dx: Option<f64> = None;
    let mut best_dy: Option<f64> = None;

    // 1. Edge & center alignment candidates
    for other in other_bounds {
        let oth_x = [other.mins.x, other.center().x, other.maxs.x];
        let oth_y = [other.mins.y, other.center().y, other.maxs.y];

        for &mx in &mov_x_anchors {
            for &ox in &oth_x {
                let dx = ox - mx;
                if dx.abs() <= thresh && best_dx.is_none_or(|cur| dx.abs() < cur.abs()) {
                    best_dx = Some(dx);
                }
            }
        }
        for &my in &mov_y_anchors {
            for &oy in &oth_y {
                let dy = oy - my;
                if dy.abs() <= thresh && best_dy.is_none_or(|cur| dy.abs() < cur.abs()) {
                    best_dy = Some(dy);
                }
            }
        }
    }

    let mut guides = Vec::new();

    // 2. Equal horizontal spacing candidate (if X wasn't snapped by alignment yet, or if closer)
    if let Some((eq_dx, eq_guides)) =
        find_equal_horizontal_spacing(moving_bounds, other_bounds, thresh)
    {
        if best_dx.is_none_or(|cur| eq_dx.abs() < cur.abs()) {
            best_dx = Some(eq_dx);
            guides.extend(eq_guides);
        }
    }

    // 3. Equal vertical spacing candidate
    if let Some((eq_dy, eq_guides)) =
        find_equal_vertical_spacing(moving_bounds, other_bounds, thresh)
    {
        if best_dy.is_none_or(|cur| eq_dy.abs() < cur.abs()) {
            best_dy = Some(eq_dy);
            guides.extend(eq_guides);
        }
    }

    let delta = Vector2::new(best_dx.unwrap_or(0.0), best_dy.unwrap_or(0.0));
    let snapped = moving_bounds.translate(delta);

    // 4. Collect all alignment guides that match the final snapped position
    let eps = 0.5;
    let snap_x = [snapped.mins.x, snapped.center().x, snapped.maxs.x];
    let snap_y = [snapped.mins.y, snapped.center().y, snapped.maxs.y];

    for other in other_bounds {
        let oth_x = [other.mins.x, other.center().x, other.maxs.x];
        let oth_y = [other.mins.y, other.center().y, other.maxs.y];

        for &sx in &snap_x {
            for &ox in &oth_x {
                if (sx - ox).abs() <= eps {
                    guides.push(SnapGuide {
                        axis: SnapAxis::Vertical,
                        kind: SnapGuideKind::Alignment,
                        coord: ox,
                        span_start: snapped.mins.y.min(other.mins.y),
                        span_end: snapped.maxs.y.max(other.maxs.y),
                        label: None,
                    });
                }
            }
        }

        for &sy in &snap_y {
            for &oy in &oth_y {
                if (sy - oy).abs() <= eps {
                    guides.push(SnapGuide {
                        axis: SnapAxis::Horizontal,
                        kind: SnapGuideKind::Alignment,
                        coord: oy,
                        span_start: snapped.mins.x.min(other.mins.x),
                        span_end: snapped.maxs.x.max(other.maxs.x),
                        label: None,
                    });
                }
            }
        }
    }

    SnapResult {
        delta,
        snapped_bounds: snapped,
        guides,
    }
}

fn find_equal_horizontal_spacing(
    moving: Aabb,
    others: &[Aabb],
    thresh: f64,
) -> Option<(f64, Vec<SnapGuide>)> {
    // Filter to shapes that roughly overlap vertically with `moving`
    let mut row: Vec<Aabb> = others
        .iter()
        .copied()
        .filter(|o| o.maxs.y >= moving.mins.y - 40.0 && o.mins.y <= moving.maxs.y + 40.0)
        .collect();
    if row.len() < 2 {
        return None;
    }
    row.sort_by(|a, b| a.mins.x.total_cmp(&b.mins.x));

    let mov_w = moving.extents().x;
    let mid_y = moving.center().y;
    let mut best: Option<(f64, Vec<SnapGuide>)> = None;

    // Case A: `moving` sits between two adjacent shapes `left` and `right`
    for pair in row.windows(2) {
        let left = pair[0];
        let right = pair[1];
        if right.mins.x - left.maxs.x > mov_w + 2.0 {
            let target_min_x = left.maxs.x + ((right.mins.x - left.maxs.x) - mov_w) * 0.5;
            let dx = target_min_x - moving.mins.x;
            if dx.abs() <= thresh && best.as_ref().is_none_or(|b| dx.abs() < b.0.abs()) {
                let gap = target_min_x - left.maxs.x;
                let lbl = Some(format!("{:.0}", gap));
                best = Some((
                    dx,
                    vec![
                        SnapGuide {
                            axis: SnapAxis::Horizontal,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_y,
                            span_start: left.maxs.x,
                            span_end: target_min_x,
                            label: lbl.clone(),
                        },
                        SnapGuide {
                            axis: SnapAxis::Horizontal,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_y,
                            span_start: target_min_x + mov_w,
                            span_end: right.mins.x,
                            label: lbl,
                        },
                    ],
                ));
            }
        }
    }

    // Case B: `moving` sits to the right of `pair[1]` matching the gap between `pair[0]` and `pair[1]`
    for pair in row.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let gap = b.mins.x - a.maxs.x;
        if gap > 2.0 {
            let target_min_x = b.maxs.x + gap;
            let dx = target_min_x - moving.mins.x;
            if dx.abs() <= thresh && best.as_ref().is_none_or(|cur| dx.abs() < cur.0.abs()) {
                let lbl = Some(format!("{:.0}", gap));
                best = Some((
                    dx,
                    vec![
                        SnapGuide {
                            axis: SnapAxis::Horizontal,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_y,
                            span_start: a.maxs.x,
                            span_end: b.mins.x,
                            label: lbl.clone(),
                        },
                        SnapGuide {
                            axis: SnapAxis::Horizontal,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_y,
                            span_start: b.maxs.x,
                            span_end: target_min_x,
                            label: lbl,
                        },
                    ],
                ));
            }

            // Or to the left of `a` matching the gap
            let target_max_x = a.mins.x - gap;
            let dx_left = (target_max_x - mov_w) - moving.mins.x;
            if dx_left.abs() <= thresh
                && best.as_ref().is_none_or(|cur| dx_left.abs() < cur.0.abs())
            {
                let lbl = Some(format!("{:.0}", gap));
                best = Some((
                    dx_left,
                    vec![
                        SnapGuide {
                            axis: SnapAxis::Horizontal,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_y,
                            span_start: target_max_x,
                            span_end: a.mins.x,
                            label: lbl.clone(),
                        },
                        SnapGuide {
                            axis: SnapAxis::Horizontal,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_y,
                            span_start: a.maxs.x,
                            span_end: b.mins.x,
                            label: lbl,
                        },
                    ],
                ));
            }
        }
    }

    best
}

fn find_equal_vertical_spacing(
    moving: Aabb,
    others: &[Aabb],
    thresh: f64,
) -> Option<(f64, Vec<SnapGuide>)> {
    let mut col: Vec<Aabb> = others
        .iter()
        .copied()
        .filter(|o| o.maxs.x >= moving.mins.x - 40.0 && o.mins.x <= moving.maxs.x + 40.0)
        .collect();
    if col.len() < 2 {
        return None;
    }
    col.sort_by(|a, b| a.mins.y.total_cmp(&b.mins.y));

    let mov_h = moving.extents().y;
    let mid_x = moving.center().x;
    let mut best: Option<(f64, Vec<SnapGuide>)> = None;

    for pair in col.windows(2) {
        let top = pair[0];
        let bot = pair[1];
        if bot.mins.y - top.maxs.y > mov_h + 2.0 {
            let target_min_y = top.maxs.y + ((bot.mins.y - top.maxs.y) - mov_h) * 0.5;
            let dy = target_min_y - moving.mins.y;
            if dy.abs() <= thresh && best.as_ref().is_none_or(|cur| dy.abs() < cur.0.abs()) {
                let gap = target_min_y - top.maxs.y;
                let lbl = Some(format!("{:.0}", gap));
                best = Some((
                    dy,
                    vec![
                        SnapGuide {
                            axis: SnapAxis::Vertical,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_x,
                            span_start: top.maxs.y,
                            span_end: target_min_y,
                            label: lbl.clone(),
                        },
                        SnapGuide {
                            axis: SnapAxis::Vertical,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_x,
                            span_start: target_min_y + mov_h,
                            span_end: bot.mins.y,
                            label: lbl,
                        },
                    ],
                ));
            }
        }
    }

    for pair in col.windows(2) {
        let a = pair[0];
        let b = pair[1];
        let gap = b.mins.y - a.maxs.y;
        if gap > 2.0 {
            let target_min_y = b.maxs.y + gap;
            let dy = target_min_y - moving.mins.y;
            if dy.abs() <= thresh && best.as_ref().is_none_or(|cur| dy.abs() < cur.0.abs()) {
                let lbl = Some(format!("{:.0}", gap));
                best = Some((
                    dy,
                    vec![
                        SnapGuide {
                            axis: SnapAxis::Vertical,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_x,
                            span_start: a.maxs.y,
                            span_end: b.mins.y,
                            label: lbl.clone(),
                        },
                        SnapGuide {
                            axis: SnapAxis::Vertical,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_x,
                            span_start: b.maxs.y,
                            span_end: target_min_y,
                            label: lbl,
                        },
                    ],
                ));
            }

            let target_max_y = a.mins.y - gap;
            let dy_up = (target_max_y - mov_h) - moving.mins.y;
            if dy_up.abs() <= thresh && best.as_ref().is_none_or(|cur| dy_up.abs() < cur.0.abs()) {
                let lbl = Some(format!("{:.0}", gap));
                best = Some((
                    dy_up,
                    vec![
                        SnapGuide {
                            axis: SnapAxis::Vertical,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_x,
                            span_start: target_max_y,
                            span_end: a.mins.y,
                            label: lbl.clone(),
                        },
                        SnapGuide {
                            axis: SnapAxis::Vertical,
                            kind: SnapGuideKind::EqualSpacing,
                            coord: mid_x,
                            span_start: a.maxs.y,
                            span_end: b.mins.y,
                            label: lbl,
                        },
                    ],
                ));
            }
        }
    }

    best
}

/// Computes per-item translation deltas to align a slice of bounding boxes according to `mode`.
pub fn align_bounds(bounds: &[Aabb], mode: AlignMode) -> Vec<Vector2> {
    if bounds.len() < 2 {
        return vec![Vector2::ZERO; bounds.len()];
    }

    let min_x = bounds
        .iter()
        .map(|b| b.mins.x)
        .fold(f64::INFINITY, f64::min);
    let max_x = bounds
        .iter()
        .map(|b| b.maxs.x)
        .fold(f64::NEG_INFINITY, f64::max);
    let min_y = bounds
        .iter()
        .map(|b| b.mins.y)
        .fold(f64::INFINITY, f64::min);
    let max_y = bounds
        .iter()
        .map(|b| b.maxs.y)
        .fold(f64::NEG_INFINITY, f64::max);

    let center_x = (min_x + max_x) * 0.5;
    let center_y = (min_y + max_y) * 0.5;

    bounds
        .iter()
        .map(|b| match mode {
            AlignMode::Left => Vector2::new(min_x - b.mins.x, 0.0),
            AlignMode::CenterH => Vector2::new(center_x - b.center().x, 0.0),
            AlignMode::Right => Vector2::new(max_x - b.maxs.x, 0.0),
            AlignMode::Top => Vector2::new(0.0, min_y - b.mins.y),
            AlignMode::CenterV => Vector2::new(0.0, center_y - b.center().y),
            AlignMode::Bottom => Vector2::new(0.0, max_y - b.maxs.y),
        })
        .collect()
}

/// Aligns a slice of [`DiagramNode`]s in-place according to `mode`.
pub fn align_nodes(nodes: &mut [DiagramNode], mode: AlignMode) {
    let boxes: Vec<Aabb> = nodes.iter().map(|n| n.bounds).collect();
    let deltas = align_bounds(&boxes, mode);
    for (node, delta) in nodes.iter_mut().zip(deltas) {
        node.bounds = node.bounds.translate(delta);
    }
}

/// Computes per-item translation deltas to distribute bounding boxes evenly along `axis`
/// (preserving the first and last outer items and making gaps between adjacent items equal).
pub fn distribute_bounds(bounds: &[Aabb], axis: DistributeAxis) -> Vec<Vector2> {
    let n = bounds.len();
    let mut deltas = vec![Vector2::ZERO; n];
    if n < 3 {
        return deltas;
    }

    let mut order: Vec<usize> = (0..n).collect();
    match axis {
        DistributeAxis::Horizontal => {
            order.sort_by(|&a, &b| bounds[a].mins.x.total_cmp(&bounds[b].mins.x));
            let first = bounds[order[0]];
            let last = bounds[order[n - 1]];
            let total_span = last.maxs.x - first.mins.x;
            let sum_widths: f64 = order.iter().map(|&i| bounds[i].extents().x).sum();
            let gap = (total_span - sum_widths) / (n - 1) as f64;

            let mut cursor = first.mins.x;
            for &idx in &order {
                let b = bounds[idx];
                deltas[idx] = Vector2::new(cursor - b.mins.x, 0.0);
                cursor += b.extents().x + gap;
            }
        }
        DistributeAxis::Vertical => {
            order.sort_by(|&a, &b| bounds[a].mins.y.total_cmp(&bounds[b].mins.y));
            let first = bounds[order[0]];
            let last = bounds[order[n - 1]];
            let total_span = last.maxs.y - first.mins.y;
            let sum_heights: f64 = order.iter().map(|&i| bounds[i].extents().y).sum();
            let gap = (total_span - sum_heights) / (n - 1) as f64;

            let mut cursor = first.mins.y;
            for &idx in &order {
                let b = bounds[idx];
                deltas[idx] = Vector2::new(0.0, cursor - b.mins.y);
                cursor += b.extents().y + gap;
            }
        }
    }

    deltas
}

/// Distributes a slice of [`DiagramNode`]s evenly along `axis` in-place.
pub fn distribute_nodes(nodes: &mut [DiagramNode], axis: DistributeAxis) {
    let boxes: Vec<Aabb> = nodes.iter().map(|n| n.bounds).collect();
    let deltas = distribute_bounds(&boxes, axis);
    for (node, delta) in nodes.iter_mut().zip(deltas) {
        node.bounds = node.bounds.translate(delta);
    }
}
