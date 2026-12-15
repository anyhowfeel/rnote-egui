//! Gestures of the brush: holding still to snap to a shape, and scribbling to erase.

// Imports
use super::pensconfig::brushconfig::BrushStyle;
use crate::WidgetFlags;
use crate::engine::EngineViewMut;
use crate::store::StrokeKey;
use crate::strokes::{BrushStroke, ShapeStroke, Stroke};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::Style;
use rnote_compose::eventresult::{EventPropagation, EventResult};
use rnote_compose::penevent::{PenEvent, PenProgress};
use rnote_compose::penpath::Element;
use rnote_compose::recognition::{Figure, RecognizedShape, Scribble, SnapTargets, recognize_shape};
use rnote_compose::shapes::Shapeable;
use rnote_compose::style::PressureCurve;
use rnote_compose::style::smooth::{LineCap, SmoothOptions};
use std::time::{Duration, Instant};

/// How long the pen has to rest for the stroke to snap to a shape.
const HOLD_DURATION: Duration = Duration::from_millis(550);
/// Movement within this radius (in surface pixels) still counts as resting.
const REST_RADIUS: f64 = 6.0;
/// Gestures smaller than this (in surface pixels) are ignored.
const MIN_GESTURE_SIZE: f64 = 24.0;
/// Distance (in surface pixels) within which shapes attach to each other.
const SNAP_RADIUS: f64 = 12.0;

/// The raw input of the stroke being drawn.
#[derive(Debug)]
pub(super) struct GestureTrack {
    elements: Vec<Element>,
    /// Index of the element where the pen came to its current rest.
    rest_index: usize,
    rest_since: Instant,
    /// Set once recognition was attempted for the current rest.
    attempted: bool,
}

impl GestureTrack {
    pub(super) fn new(start: Element, now: Instant) -> Self {
        Self {
            elements: vec![start],
            rest_index: 0,
            rest_since: now,
            attempted: false,
        }
    }

    pub(super) fn add(&mut self, element: Element, now: Instant, total_zoom: f64) {
        let rest_pos = self.elements[self.rest_index].pos;
        self.elements.push(element);
        if element.pos.distance(rest_pos) > REST_RADIUS / total_zoom {
            self.rest_index = self.elements.len() - 1;
            self.rest_since = now;
            self.attempted = false;
        }
    }

    pub(super) fn awaiting_hold(&self) -> bool {
        !self.attempted
    }

    pub(super) fn hold_elapsed(&self, now: Instant) -> bool {
        !self.attempted && now.saturating_duration_since(self.rest_since) >= HOLD_DURATION
    }

    fn positions(&self) -> impl Iterator<Item = Vector2> + '_ {
        self.elements.iter().map(|element| element.pos)
    }

    /// The path without the jitter of the pen resting at its end.
    fn drawn_path(&self) -> Vec<Vector2> {
        self.positions()
            .take(self.rest_index + 1)
            .chain(self.elements.last().map(|element| element.pos))
            .collect()
    }

    fn median_pressure(&self) -> f64 {
        let mut pressures: Vec<f64> = self.elements[..=self.rest_index]
            .iter()
            .map(|element| element.pressure)
            .collect();
        pressures.sort_by(f64::total_cmp);
        pressures[pressures.len() / 2]
    }

    fn bounds(&self) -> Aabb {
        Aabb::from_points(self.positions())
    }

    fn is_large_enough(&self, total_zoom: f64) -> bool {
        self.bounds().extents().length() >= MIN_GESTURE_SIZE / total_zoom
    }
}

/// A stroke which was turned into a shape while the pen is still down.
#[derive(Debug)]
pub(super) struct Snapped {
    key: StrokeKey,
    /// The freehand stroke which the shape replaced.
    drawn: Stroke,
    recognized: RecognizedShape,
    grab: Vector2,
    style: Style,
    targets: SnapTargets,
}

impl Snapped {
    pub(super) fn handle_event(
        &mut self,
        event: PenEvent,
        engine_view: &mut EngineViewMut,
    ) -> (EventResult<PenProgress>, WidgetFlags) {
        let mut widget_flags = WidgetFlags::default();
        let mut finished = false;

        match event {
            PenEvent::Down { element, .. } => {
                self.resize(element.pos, engine_view);
            }
            PenEvent::Up { element, .. } => {
                self.resize(element.pos, engine_view);
                widget_flags |= self.finish(engine_view);
                finished = true;
            }
            PenEvent::Cancel => {
                widget_flags |= self.finish(engine_view);
                finished = true;
            }
            PenEvent::Proximity { .. } | PenEvent::KeyPressed { .. } | PenEvent::Text { .. } => {}
        }

        widget_flags.redraw = true;
        let event_result = EventResult {
            handled: true,
            propagate: EventPropagation::Stop,
            progress: if finished {
                PenProgress::Finished
            } else {
                PenProgress::InProgress
            },
        };

        (event_result, widget_flags)
    }

    /// Records the freehand stroke before the shape, so that undoing an unwanted recognition
    /// brings back what was drawn.
    fn finish(&self, engine_view: &mut EngineViewMut) -> WidgetFlags {
        let Some(stroke) = engine_view.store.get_stroke_mut(self.key) else {
            return WidgetFlags::default();
        };
        let shape = std::mem::replace(stroke, self.drawn.clone());
        engine_view.store.update_geometry_for_stroke(self.key);
        let mut widget_flags = engine_view.store.record(Instant::now());
        if let Some(stroke) = engine_view.store.get_stroke_mut(self.key) {
            *stroke = shape;
        }
        widget_flags |= finish_stroke(self.key, engine_view);
        widget_flags
    }

    fn resize(&self, pos: Vector2, engine_view: &mut EngineViewMut) {
        let rest_radius = REST_RADIUS / engine_view.camera.total_zoom();
        let figure = if pos.distance(self.grab) <= rest_radius {
            self.recognized.figure.clone()
        } else {
            self.recognized.dragged(self.grab, pos)
        };
        self.place(&figure, engine_view);
    }

    fn place(&self, figure: &Figure, engine_view: &mut EngineViewMut) {
        let radius = SNAP_RADIUS / engine_view.camera.total_zoom();
        let to_grid = engine_view.config.pens_config.brush_config.snap_to_grid;
        let figure = self.targets.snap_figure(figure, radius, |pos| {
            engine_view.document.pattern_point(pos).filter(|_| to_grid)
        });
        replace_with_figure(self.key, figure, self.style.clone(), engine_view);
    }
}

/// Turns the stroke being drawn into a shape, if one is recognized.
pub(super) fn snap(
    track: &mut GestureTrack,
    key: StrokeKey,
    engine_view: &mut EngineViewMut,
) -> Option<Snapped> {
    track.attempted = true;
    if !track.is_large_enough(engine_view.camera.total_zoom()) {
        return None;
    }
    let recognized = recognize_shape(&track.drawn_path())?;
    let brush_style = engine_view
        .config
        .pens_config
        .brush_config
        .style_for_current_options();
    let Stroke::BrushStroke(mut drawn) = engine_view.store.get_stroke_ref(key)?.clone() else {
        return None;
    };
    drawn.style = brush_style.clone();
    let snapped = Snapped {
        key,
        drawn: Stroke::BrushStroke(drawn),
        grab: track.elements.last()?.pos,
        style: shape_style(brush_style, track.median_pressure()),
        targets: visible_targets(key, engine_view),
        recognized,
    };
    snapped.place(&snapped.recognized.figure, engine_view);

    Some(snapped)
}

fn visible_targets(excluded: StrokeKey, engine_view: &EngineViewMut) -> SnapTargets {
    let mut targets = SnapTargets::default();
    engine_view
        .store
        .stroke_keys_as_rendered_intersecting_bounds(engine_view.camera.viewport())
        .into_iter()
        .filter(|&key| key != excluded)
        .for_each(|key| {
            if let Some(Stroke::ShapeStroke(stroke)) = engine_view.store.get_stroke_ref(key) {
                targets.add(&stroke.shape);
            }
        });
    targets
}

/// A shape has a single width, so it takes the one the brush has at the typical pressure.
/// It is never filled, as brush strokes aren't.
fn shape_style(brush_style: Style, pressure: f64) -> Style {
    let (curve, mut options) = match brush_style {
        Style::Smooth(options) => (options.pressure_curve, options),
        Style::Textured(mut pencil) => {
            pencil.stroke_width = pencil.pressure_curve.apply(pencil.stroke_width, pressure);
            pencil.pressure_curve = PressureCurve::Const;
            return Style::Textured(pencil);
        }
        other => {
            let mut options = SmoothOptions::default();
            options.stroke_width = other.stroke_width();
            options.stroke_color = other.stroke_color();
            (PressureCurve::Const, options)
        }
    };
    options.stroke_width = curve.apply(options.stroke_width, pressure);
    options.pressure_curve = PressureCurve::Const;
    options.fill_color = None;
    // Ends like those of pen strokes
    options.update_line_cap(LineCap::Rounded);
    Style::Smooth(options)
}

fn replace_with_figure(
    key: StrokeKey,
    figure: Figure,
    style: Style,
    engine_view: &mut EngineViewMut,
) {
    if let Some(stroke) = engine_view.store.get_stroke_mut(key) {
        *stroke = match figure {
            Figure::Shape(shape) => Stroke::ShapeStroke(ShapeStroke::new(shape, style)),
            Figure::Spline(spline) => match spline.pen_path() {
                Some(path) => Stroke::BrushStroke(BrushStroke::from_penpath(path, style)),
                None => return,
            },
        };
    }
    engine_view.store.update_geometry_for_stroke(key);
    engine_view.store.regenerate_rendering_for_stroke(
        key,
        engine_view.camera.viewport(),
        engine_view.camera.image_scale(),
    );
}

/// Updates geometry and rendering of the finished stroke and records it in the history.
pub(super) fn finish_stroke(key: StrokeKey, engine_view: &mut EngineViewMut) -> WidgetFlags {
    engine_view.store.update_geometry_for_stroke(key);
    engine_view.store.regenerate_rendering_for_stroke_threaded(
        engine_view.tasks_tx.clone(),
        key,
        engine_view.camera.viewport(),
        engine_view.camera.image_scale(),
    );
    let mut widget_flags = engine_view
        .document
        .resize_autoexpand(engine_view.store, engine_view.camera);
    widget_flags |= engine_view.store.record(Instant::now());
    widget_flags.store_modified = true;
    widget_flags
}

/// If the finished stroke is a zigzag over other strokes, removes those together with the zigzag.
///
/// This is recorded as its own history entry, so a single undo brings everything back.
pub(super) fn erase_if_scribbled(
    track: &GestureTrack,
    key: StrokeKey,
    engine_view: &mut EngineViewMut,
) -> WidgetFlags {
    let mut widget_flags = WidgetFlags::default();
    let config = &engine_view.config.pens_config.brush_config;
    let total_zoom = engine_view.camera.total_zoom();
    // Going back and forth is how highlighters are used
    if !config.scribble_to_erase
        || config.style == BrushStyle::Marker
        || !track.is_large_enough(total_zoom)
    {
        return widget_flags;
    }
    let Some(scribble) = Scribble::detect(&track.positions().collect::<Vec<_>>()) else {
        return widget_flags;
    };

    let bounds = track.bounds();
    let (keys, paths): (Vec<StrokeKey>, Vec<Vec<Vec<Vector2>>>) = engine_view
        .store
        .stroke_keys_as_rendered_intersecting_bounds(bounds)
        .into_iter()
        .filter(|&other| other != key)
        .filter_map(|other| {
            let stroke = engine_view.store.get_stroke_ref(other)?;
            if !stroke.is_erasable()
                || !stroke
                    .hitboxes()
                    .iter()
                    .any(|hitbox| hitbox.intersects(&bounds))
            {
                return None;
            }
            Some((
                other,
                polylines(stroke.scribble_targets(), 0.5 / total_zoom),
            ))
        })
        .unzip();

    let mut erased: Vec<StrokeKey> = scribble
        .targets(&paths)
        .into_iter()
        .map(|i| keys[i])
        .collect();
    if erased.is_empty() {
        return widget_flags;
    }
    erased.push(key);
    engine_view.store.set_trashed_keys(&erased, true);

    widget_flags |= engine_view
        .document
        .resize_autoexpand(engine_view.store, engine_view.camera);
    widget_flags |= engine_view.store.record(Instant::now());
    widget_flags.store_modified = true;
    widget_flags.redraw = true;
    widget_flags
}

fn polylines(path: kurbo::BezPath, tolerance: f64) -> Vec<Vec<Vector2>> {
    let mut polylines: Vec<Vec<Vector2>> = vec![];
    kurbo::flatten(path, tolerance, |element| match element {
        kurbo::PathEl::MoveTo(p) => polylines.push(vec![Vector2::new(p.x, p.y)]),
        kurbo::PathEl::LineTo(p) => {
            if let Some(current) = polylines.last_mut() {
                current.push(Vector2::new(p.x, p.y));
            }
        }
        kurbo::PathEl::ClosePath => {
            if let Some(current) = polylines.last_mut()
                && let Some(&first) = current.first()
            {
                current.push(first);
            }
        }
        _ => {}
    });
    polylines
}

#[cfg(test)]
mod tests {
    use crate::Engine;
    use crate::strokes::Stroke;
    use crate::strokes::VectorImage;
    use crate::typeset::Formula;
    use p2d::math::Vector2;
    use rnote_compose::Style;
    use rnote_compose::penevent::PenEvent;
    use rnote_compose::penpath::Element;
    use rnote_compose::shapes::Shape;
    use rnote_compose::shapes::Shapeable;
    use rnote_compose::{Color, Transformable};
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    fn engine() -> Engine {
        let mut engine = Engine::default();
        let _ = engine.camera_set_size(Vector2::new(800.0, 600.0));
        engine
    }

    /// Moves the pen along the points, timed in the past so that a final rest counts as a hold.
    fn press(engine: &mut Engine, points: &[Vector2]) {
        let start = Instant::now() - Duration::from_secs(10);
        for (i, &pos) in points.iter().enumerate() {
            let event = PenEvent::Down {
                element: Element::new(pos, 0.5),
                modifier_keys: HashSet::new(),
            };
            let _ =
                engine.handle_pen_event(event, None, start + Duration::from_millis(8 * i as u64));
        }
    }

    fn lift(engine: &mut Engine, pos: Vector2) {
        let event = PenEvent::Up {
            element: Element::new(pos, 0.5),
            modifier_keys: HashSet::new(),
        };
        let _ = engine.handle_pen_event(event, None, Instant::now());
    }

    fn draw(engine: &mut Engine, points: &[Vector2]) {
        press(engine, points);
        lift(engine, points[points.len() - 1]);
    }

    fn line(from: (f64, f64), to: (f64, f64)) -> Vec<Vector2> {
        let from = Vector2::new(from.0, from.1);
        let to = Vector2::new(to.0, to.1);
        (0..=30)
            .map(|i| from.lerp(to, f64::from(i) / 30.0))
            .collect()
    }

    fn zigzag_around(x: f64) -> Vec<Vector2> {
        (0..8)
            .flat_map(|pass| {
                let y = 150.0 + f64::from(pass) * 10.0;
                let side = if pass % 2 == 0 { 40.0 } else { -40.0 };
                line((x - side, y), (x + side, y + 10.0))
            })
            .collect()
    }

    fn strokes(engine: &Engine) -> Vec<Stroke> {
        let keys = engine.store.stroke_keys_as_rendered();
        engine.store.clone_strokes(&keys)
    }

    #[test]
    fn live_highlighter_has_one_fill_before_lift() {
        use crate::pens::pensconfig::brushconfig::BrushStyle;
        use rnote_frame::Command;
        for merge in [false, true] {
            let mut engine = engine();
            {
                let mut config = engine.config.write();
                let brush = &mut config.pens_config.brush_config;
                brush.style = BrushStyle::Marker;
                brush.marker_options.merge_highlights = merge;
                brush.marker_options.stroke_color = Some(Color::new(1., 1., 0., 1.));
                brush.marker_opacity = 0.4;
            }
            press(&mut engine, &line((100., 100.), (250., 100.)));
            let frame = engine.render_frame(p2d::bounding_volume::Aabb::new(
                Vector2::ZERO,
                engine.camera.size(),
            ));
            let yellow: Vec<_> = frame
                .commands
                .iter()
                .filter_map(|cmd| {
                    let Command::Texture { texture, .. } = cmd else {
                        return None;
                    };
                    texture
                        .pixels
                        .chunks_exact(4)
                        .filter(|p| p[0] > 80 && p[1] > 80 && p[2] == 0)
                        .map(|p| p[3])
                        .max()
                })
                .collect();
            assert_eq!(yellow.len(), 1, "merge {merge}, texture alphas {yellow:?}");
            assert!((101..=103).contains(&yellow[0]));
        }
    }

    #[test]
    fn holding_snaps_to_a_resizable_shape() {
        let mut engine = engine();
        press(&mut engine, &line((100.0, 100.0), (300.0, 102.0)));
        engine.handle_animation_frame();
        let drag_to = Vector2::new(400.0, 300.0);
        press(&mut engine, &[drag_to]);
        lift(&mut engine, drag_to);

        let strokes = strokes(&engine);
        let [Stroke::ShapeStroke(stroke)] = strokes.as_slice() else {
            panic!("expected one shape: {strokes:?}");
        };
        let Shape::Line(line) = &stroke.shape else {
            panic!("expected a line");
        };
        assert!(line.end.distance(drag_to) < 5.0, "{:?}", line.end);
    }

    #[test]
    fn recognized_shapes_keep_pencil_and_line_pattern() {
        use super::shape_style;
        use rnote_compose::style::smooth::{LineStyle, SmoothOptions};
        let pencil = Style::Textured(Default::default());
        assert!(matches!(shape_style(pencil, 0.5), Style::Textured(_)));
        for line in [LineStyle::Dotted, LineStyle::DashedEquidistant] {
            let mut ink = SmoothOptions::default();
            ink.update_line_style(line);
            let Style::Smooth(shape) = shape_style(Style::Smooth(ink), 0.5) else {
                panic!()
            };
            assert_eq!(shape.line_style, line);
            assert!(!shape.piet_stroke_style.dash_pattern.is_empty());
        }
    }

    #[test]
    fn snapped_shapes_take_the_median_width_and_attach() {
        let mut engine = engine();
        for (from, to) in [
            ((100.0, 100.0), (300.0, 100.0)),
            ((306.0, 105.0), (306.0, 300.0)),
        ] {
            press(&mut engine, &line(from, to));
            engine.handle_animation_frame();
            lift(&mut engine, Vector2::new(to.0, to.1));
        }

        let strokes = strokes(&engine);
        let [Stroke::ShapeStroke(first), Stroke::ShapeStroke(second)] = strokes.as_slice() else {
            panic!("expected two shapes: {strokes:?}");
        };
        let brush = engine
            .config
            .read()
            .pens_config
            .brush_config
            .style_for_current_options();
        let Style::Smooth(options) = brush else {
            panic!("the default brush is solid");
        };
        let expected = options.pressure_curve.apply(options.stroke_width, 0.5);
        assert!((first.style.stroke_width() - expected).abs() < 1e-9);
        let Shape::Line(second) = &second.shape else {
            panic!("expected a line");
        };
        assert!(
            second.start.distance(Vector2::new(300.0, 100.0)) < 1e-9,
            "{second:?}"
        );
    }

    #[test]
    fn disabled_shape_recognition_keeps_the_stroke() {
        let mut engine = engine();
        engine
            .config
            .write()
            .pens_config
            .brush_config
            .shape_recognition = false;
        let points = line((100.0, 100.0), (300.0, 102.0));
        press(&mut engine, &points);
        engine.handle_animation_frame();
        lift(&mut engine, points[points.len() - 1]);

        assert!(matches!(
            strokes(&engine).as_slice(),
            [Stroke::BrushStroke(_)]
        ));
    }

    #[test]
    fn scribbling_erases_and_undo_restores() {
        let mut engine = engine();
        draw(&mut engine, &line((200.0, 100.0), (200.0, 300.0)));
        draw(&mut engine, &line((600.0, 100.0), (600.0, 300.0)));
        draw(&mut engine, &zigzag_around(200.0));
        assert_eq!(strokes(&engine).len(), 1);

        let _ = engine.undo(Instant::now());
        assert_eq!(strokes(&engine).len(), 3);
    }

    #[test]
    fn scribbling_erases_formulas() {
        let mut engine = engine();
        let mut formula = VectorImage::from_formula(Formula {
            latex: "f(x)=4y+3x^2".to_owned(),
            color: Color::BLACK,
        })
        .unwrap();
        formula.translate(Vector2::new(200.0, 190.0) - formula.bounds().center());
        engine
            .store
            .insert_stroke(Stroke::VectorImage(formula), None);

        draw(&mut engine, &zigzag_around(200.0));

        assert!(strokes(&engine).is_empty());
    }

    #[test]
    fn undoing_a_recognized_shape_brings_back_the_drawn_stroke() {
        let mut engine = engine();
        press(&mut engine, &line((100.0, 100.0), (300.0, 106.0)));
        engine.handle_animation_frame();
        lift(&mut engine, Vector2::new(300.0, 106.0));
        assert!(matches!(strokes(&engine)[..], [Stroke::ShapeStroke(_)]));

        let _ = engine.undo(Instant::now());
        let [Stroke::BrushStroke(ref drawn)] = strokes(&engine)[..] else {
            panic!("the drawn stroke is not back");
        };
        assert!(drawn.path.bounds().extents().y > 3.0);

        let _ = engine.undo(Instant::now());
        assert!(strokes(&engine).is_empty());
    }

    #[test]
    fn scribbling_on_empty_paper_is_kept() {
        let mut engine = engine();
        draw(&mut engine, &zigzag_around(200.0));
        assert_eq!(strokes(&engine).len(), 1);
    }
}
