//! Gently attaches shapes to other shapes and to the grid of the page.

use super::shape::Figure;
use crate::Transformable;
use crate::shapes::{Line, Rectangle, Shape};
use p2d::math::Vector2;
use std::f64::consts::PI;

/// Rectangle sides this close to parallel with an edge can be laid onto it.
const PARALLEL_SNAP: f64 = 8.0 * PI / 180.0;

/// What the shapes around a new one offer it to attach to.
#[derive(Debug, Clone, Default)]
pub struct SnapTargets {
    /// Corners, ends, middles of edges and centers.
    anchors: Vec<Vector2>,
    /// Straight edges.
    edges: Vec<Line>,
}

impl SnapTargets {
    /// Offers the characteristic points and edges of the shape.
    pub fn add(&mut self, shape: &Shape) {
        self.anchors.extend(anchor_points(shape));
        self.edges.extend(straight_edges(shape));
    }

    /// Like [Self::snap], where splines only have their ends moved.
    pub fn snap_figure(
        &self,
        figure: &Figure,
        radius: f64,
        grid_point: impl Fn(Vector2) -> Option<Vector2>,
    ) -> Figure {
        match figure {
            Figure::Shape(shape) => self.snap(shape, radius, grid_point).into(),
            Figure::Spline(spline) => {
                let mut spline = spline.clone();
                spline.move_ends(|end| self.point_offset(end, radius, &grid_point));
                Figure::Spline(spline)
            }
        }
    }

    /// The way from a point to the anchor, or else grid point, it attaches to.
    fn point_offset(
        &self,
        point: Vector2,
        radius: f64,
        grid_point: impl Fn(Vector2) -> Option<Vector2>,
    ) -> Vector2 {
        self.anchor_offset(point, radius)
            .or_else(|| {
                grid_point(point)
                    .map(|target| target - point)
                    .filter(|offset| offset.length() <= radius)
            })
            .unwrap_or_default()
    }

    fn anchor_offset(&self, point: Vector2, radius: f64) -> Option<Vector2> {
        self.anchors
            .iter()
            .map(|&anchor| anchor - point)
            .filter(|offset| offset.length() <= radius)
            .min_by(|a, b| a.length().total_cmp(&b.length()))
    }

    /// Moves the ends and corners of the shape within `radius` onto anchors, or else onto the grid.
    ///
    /// Rectangles and ellipses keep their form and are moved as a whole. A rectangle with a side
    /// nearly lying on an edge is turned and moved to rest on it.
    pub fn snap(
        &self,
        shape: &Shape,
        radius: f64,
        grid_point: impl Fn(Vector2) -> Option<Vector2>,
    ) -> Shape {
        let offset_to_anchor = |point| self.anchor_offset(point, radius);
        let attach = |point: &mut Vector2| *point += self.point_offset(*point, radius, &grid_point);

        let mut snapped = shape.clone();
        match &mut snapped {
            Shape::Line(line) => {
                let Line { start, end } = line;
                attach(start);
                attach(end);
                if start.distance(*end) <= radius {
                    return shape.clone();
                }
            }
            Shape::QuadraticBezier(curve) => {
                attach(&mut curve.start);
                attach(&mut curve.end);
            }
            Shape::CubicBezier(curve) => {
                attach(&mut curve.start);
                attach(&mut curve.end);
            }
            Shape::Polyline(polyline) => {
                attach(&mut polyline.start);
                polyline.path.iter_mut().for_each(attach);
            }
            Shape::Polygon(polygon) => {
                attach(&mut polygon.start);
                polygon.path.iter_mut().for_each(attach);
            }
            Shape::Rectangle(rectangle) => {
                if let Some(resting) = self.rest_on_edge(rectangle, radius * 2.0) {
                    *rectangle = resting;
                } else {
                    translate_to_anchor(&mut snapped, offset_to_anchor);
                }
            }
            Shape::Ellipse(_) => translate_to_anchor(&mut snapped, offset_to_anchor),
            Shape::Arrow(_) => {}
        }
        snapped
    }

    /// The rectangle turned and moved so that its side closest to a nearly parallel edge lies on
    /// it, if one is within `reach`.
    fn rest_on_edge(&self, rectangle: &Rectangle, reach: f64) -> Option<Rectangle> {
        rectangle
            .outline_lines()
            .iter()
            .flat_map(|side| self.edges.iter().map(move |edge| (side, edge)))
            .filter_map(|(side, edge)| {
                let along = (edge.end - edge.start).try_normalize()?;
                let side_direction = side.end - side.start;
                // Lines have no orientation, so angles only differ up to half a turn
                let mut turn = side_direction.angle_to(along);
                turn -= (turn / PI).round() * PI;
                if turn.abs() > PARALLEL_SNAP {
                    return None;
                }
                let center = rectangle.affine.translation;
                let rotation = Vector2::new(turn.cos(), turn.sin());
                let middle = center + rotation.rotate(side.start.midpoint(side.end) - center);
                let position = (middle - edge.start).dot(along);
                if position < 0.0 || position > edge.start.distance(edge.end) {
                    return None;
                }
                let gap = along.perp() * (middle - edge.start).dot(along.perp());
                (gap.length() <= reach).then_some((turn, gap))
            })
            .min_by(|a, b| a.1.length().total_cmp(&b.1.length()))
            .map(|(turn, gap)| {
                let mut resting = rectangle.clone();
                resting.rotate(turn, rectangle.affine.translation);
                resting.translate(-gap);
                resting
            })
    }
}

fn translate_to_anchor(shape: &mut Shape, offset_to_anchor: impl Fn(Vector2) -> Option<Vector2>) {
    let offset = anchor_points(shape)
        .into_iter()
        .filter_map(offset_to_anchor)
        .min_by(|a, b| a.length().total_cmp(&b.length()));
    shape.translate(offset.unwrap_or_default());
}

/// The points other shapes can attach to: corners, ends, middles of edges and centers.
fn anchor_points(shape: &Shape) -> Vec<Vector2> {
    match shape {
        Shape::Ellipse(ellipse) => {
            let x = Vector2::new(ellipse.radii.x, 0.0);
            let y = Vector2::new(0.0, ellipse.radii.y);
            [Vector2::ZERO, x, -x, y, -y]
                .map(|p| ellipse.affine.transform_point2(p))
                .to_vec()
        }
        Shape::QuadraticBezier(curve) => vec![curve.start, curve.end],
        Shape::CubicBezier(curve) => vec![curve.start, curve.end],
        _ => {
            let edges = straight_edges(shape);
            let mut points: Vec<Vector2> = edges
                .iter()
                .flat_map(|edge| [edge.start, edge.end, edge.start.midpoint(edge.end)])
                .collect();
            if let Shape::Rectangle(rectangle) = shape {
                points.push(rectangle.affine.translation);
            }
            points
        }
    }
}

fn straight_edges(shape: &Shape) -> Vec<Line> {
    let path_edges = |start: Vector2, path: &[Vector2], closed: bool| {
        let vertices: Vec<Vector2> = std::iter::once(start).chain(path.iter().copied()).collect();
        let count = if closed {
            vertices.len()
        } else {
            vertices.len() - 1
        };
        (0..count)
            .map(|i| Line::new(vertices[i], vertices[(i + 1) % vertices.len()]))
            .collect()
    };
    match shape {
        Shape::Line(line) => vec![line.clone()],
        Shape::Arrow(arrow) => vec![Line::new(arrow.start, arrow.tip)],
        Shape::Rectangle(rectangle) => rectangle.outline_lines().to_vec(),
        Shape::Polyline(polyline) => path_edges(polyline.start, &polyline.path, false),
        Shape::Polygon(polygon) => path_edges(polygon.start, &polygon.path, true),
        Shape::Ellipse(_) | Shape::QuadraticBezier(_) | Shape::CubicBezier(_) => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p2d::glamx::DAffine2;
    use p2d::shape::Cuboid;

    fn rectangle(half: Vector2, angle: f64, center: Vector2) -> Shape {
        Shape::Rectangle(Rectangle {
            cuboid: Cuboid::new(half),
            affine: DAffine2::from_angle_translation(angle, center),
        })
    }

    fn targets(shape: &Shape) -> SnapTargets {
        let mut targets = SnapTargets::default();
        targets.add(shape);
        targets
    }

    fn square() -> SnapTargets {
        targets(&rectangle(
            Vector2::splat(100.0),
            0.0,
            Vector2::splat(100.0),
        ))
    }

    fn snapped_line(targets: &SnapTargets, start: Vector2, end: Vector2) -> Line {
        let line = Shape::Line(Line::new(start, end));
        let grid = |p: Vector2| Some((p / 50.0).round() * 50.0);
        match targets.snap(&line, 12.0, grid) {
            Shape::Line(line) => line,
            other => panic!("shape kind changed: {other:?}"),
        }
    }

    #[test]
    fn line_ends_attach_to_corners_and_middles() {
        let line = snapped_line(
            &square(),
            Vector2::new(5.0, -4.0),
            Vector2::new(194.0, 106.0),
        );
        assert!(line.start.distance(Vector2::ZERO) < 1e-9);
        assert!(line.end.distance(Vector2::new(200.0, 100.0)) < 1e-9);
    }

    #[test]
    fn free_line_ends_attach_to_nearby_grid_points_only() {
        let line = snapped_line(
            &SnapTargets::default(),
            Vector2::new(305.0, 296.0),
            Vector2::new(425.0, 330.0),
        );
        assert_eq!(line.start, Vector2::new(300.0, 300.0));
        assert_eq!(line.end, Vector2::new(425.0, 330.0));
    }

    #[test]
    fn short_lines_do_not_collapse() {
        let (start, end) = (Vector2::new(-5.0, 0.0), Vector2::new(6.0, 0.0));
        let line = snapped_line(&square(), start, end);
        assert_eq!((line.start, line.end), (start, end));
    }

    #[test]
    fn rectangles_turn_to_rest_on_a_slope() {
        let slope = Line::new(Vector2::ZERO, Vector2::new(900.0, 600.0));
        let along = slope.end.normalize();
        let outwards = Vector2::new(along.y, -along.x);
        let drawn = rectangle(
            Vector2::new(80.0, 40.0),
            along.y.atan2(along.x) + 0.05,
            slope.end * 0.5 + outwards * 52.0,
        );
        let targets = targets(&Shape::Line(slope));

        let Shape::Rectangle(resting) = targets.snap(&drawn, 12.0, |_| None) else {
            panic!("not a rectangle");
        };
        let corners_on_slope = resting
            .outline_lines()
            .iter()
            .filter(|side| side.start.perp_dot(along).abs() < 1e-9)
            .count();
        assert_eq!(corners_on_slope, 2);
    }
}
