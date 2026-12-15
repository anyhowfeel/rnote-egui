// Modules
mod textureddotsdistribution;
mod texturedoptions;

// Re-exports
pub use textureddotsdistribution::TexturedDotsDistribution;
pub use texturedoptions::TexturedOptions;

// Imports
use super::Composer;
use crate::PenPath;
use crate::ext::Vector2Ext;
use crate::shapes::{Arrow, CubicBezier, Ellipse, Polygon, Polyline, QuadraticBezier, Rectangle};
use crate::shapes::{Line, Shapeable};
use kurbo::Shape;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rand_distr::{Distribution, Uniform};

// Follow the same outline used by the smooth renderer, including closed edges.
macro_rules! pencil_outline {
    ($($ty:ty),*) => {$(
        impl Composer<TexturedOptions> for $ty {
            fn composed_bounds(&self, options:&TexturedOptions) -> Aabb {
                self.bounds().loosened(options.stroke_width)
            }
            fn draw_composed(&self, cx:&mut impl piet::RenderContext, options:&TexturedOptions) {
                let mut options = options.clone();
                options.pressure_curve = super::PressureCurve::Const;
                for path in PenPath::trace(self.outline_path()) {
                    path.draw_composed(cx,&options);
                    options.advance_seed();
                }
            }
        }
    )*}
}
pencil_outline!(
    Line,
    Arrow,
    Rectangle,
    Ellipse,
    QuadraticBezier,
    CubicBezier,
    Polyline,
    Polygon
);

impl Composer<TexturedOptions> for PenPath {
    fn composed_bounds(&self, options: &TexturedOptions) -> Aabb {
        self.bounds().loosened(options.stroke_width)
    }

    fn draw_composed(&self, cx: &mut impl piet::RenderContext, options: &TexturedOptions) {
        let Some(color) = options.stroke_color else {
            return;
        };

        let mut full_path = kurbo::BezPath::new();
        let mut options = options.clone();
        let mut prev = self.start;

        // A faint graphite core keeps light strokes continuous under the grain.
        let mut core = color;
        core.a *= 0.18;
        if self.segments.is_empty() {
            let radius = options
                .pressure_curve
                .apply(options.stroke_width, prev.pressure)
                * 0.45;
            cx.fill(
                kurbo::Circle::new(prev.pos.to_kurbo_point(), radius),
                &Into::<piet::Color>::into(core),
            );
            return;
        }
        let mut underlay = kurbo::BezPath::new();
        for seg in &self.segments {
            let end = seg.end();
            let mut local = options.clone();
            local.stroke_width = options
                .pressure_curve
                .apply(options.stroke_width, (prev.pressure + end.pressure) * 0.5);
            let section = PenPath::new_w_segments(prev, [*seg].into_iter());
            let mut from = prev.pos;
            if local.stroke_width > 0. {
                for el in section.to_kurbo_flattened(0.2).elements() {
                    if let kurbo::PathEl::LineTo(p) = el {
                        let to = Vector2::from_kurbo_point(*p);
                        let line = Line {
                            start: from,
                            end: to,
                        };
                        if from != to {
                            full_path.extend(compose_textured_line_path(&line, &local));
                            underlay.extend(
                                line.line_w_width_to_rect(local.stroke_width * 0.68)
                                    .outline_path(),
                            );
                            local.advance_seed();
                        }
                        from = to;
                    }
                }
            }
            prev = end;
            options.advance_seed();
        }
        cx.fill(underlay, &Into::<piet::Color>::into(core));
        cx.fill(full_path, &Into::<piet::Color>::into(color));
    }
}

fn compose_textured_line_path(line: &Line, options: &TexturedOptions) -> kurbo::BezPath {
    // Return early if line has no length, else Uniform::new() will panic for range with low >= high
    if (line.end - line.start).length() <= 0.0 {
        return kurbo::BezPath::new();
    }

    let mut rng = crate::utils::new_rng_default_pcg64(options.seed);

    let line_vec = line.end - line.start;
    let line_rect = line.line_w_width_to_rect(options.stroke_width);

    let area = 4.0 * line_rect.cuboid.half_extents[0] * line_rect.cuboid.half_extents[1];

    // Fine, elongated flecks stay visible at writing sizes.
    let dots_radii = TexturedOptions::DOTS_RADII_DEFAULT
        * (1.0 + options.stroke_width.sqrt() * TexturedOptions::STROKE_WIDTH_RADII_WEIGHT);

    // Ranges for randomization
    let range_x = -line_rect.cuboid.half_extents[0]..line_rect.cuboid.half_extents[0];
    let range_y = -line_rect.cuboid.half_extents[1]..line_rect.cuboid.half_extents[1];
    let range_dots_rot = -std::f64::consts::FRAC_PI_8..std::f64::consts::FRAC_PI_8;
    let range_dots_rx = dots_radii[0] * 0.8..dots_radii[0] * 1.25;
    let range_dots_ry = dots_radii[1] * 0.8..dots_radii[1] * 1.25;

    let distr_x = Uniform::try_from(range_x).unwrap();
    let distr_dots_rot = Uniform::try_from(range_dots_rot).unwrap();
    let distr_dots_rx = Uniform::try_from(range_dots_rx).unwrap();
    let distr_dots_ry = Uniform::try_from(range_dots_ry).unwrap();

    let n_dots = (area * 0.17 * options.density).round().min(50000.) as usize;

    let mut bez_path = kurbo::BezPath::new();

    for _ in 0..n_dots {
        let x_pos = distr_x.sample(&mut rng);
        let y_pos = options
            .distribution
            .sample_for_range_symmetrical_clipped(&mut rng, range_y.clone());
        let pos = line_rect
            .affine
            .transform_point2(Vector2::new(x_pos, y_pos));
        let rotation_angle = Vector2::X.angle_to(line_vec) + distr_dots_rot.sample(&mut rng);
        let radii = Vector2::new(
            distr_dots_rx.sample(&mut rng),
            distr_dots_ry.sample(&mut rng),
        );
        let ellipse = kurbo::Ellipse::new(
            kurbo::Point {
                x: pos[0],
                y: pos[1],
            },
            radii.to_kurbo_vec(),
            rotation_angle,
        );
        bez_path.extend(ellipse.to_path(0.1));
    }

    bez_path
}
