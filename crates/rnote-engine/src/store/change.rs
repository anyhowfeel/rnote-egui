use super::StrokeKey;
use p2d::math::Vector2;
use rnote_compose::penpath::{Element, Segment};

#[derive(Debug, Clone, PartialEq)]
pub enum TransformKind {
    Translate(Vector2),
    Rotate { angle: f64, center: Vector2 },
    Scale(Vector2),
}

#[derive(Debug, Clone)]
pub enum StrokeChange {
    Inserted {
        key: StrokeKey,
    },
    Removed {
        key: StrokeKey,
    },
    Restored {
        key: StrokeKey,
    },
    Transformed {
        keys: Vec<StrokeKey>,
        kind: TransformKind,
    },
    PointsAppended {
        key: StrokeKey,
        from_index: usize,
        segments: Vec<Segment>,
    },
    Edited {
        key: StrokeKey,
    },
    LaserStarted {
        start: Element,
        color: [u8; 4],
        width: f32,
    },
    LaserAppended {
        segments: Vec<Segment>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::diagram::{DiagramConnector, DiagramNode, DiagramShapeKind};
    use crate::pens::PenStyle;
    use crate::pens::pensconfig::toolsconfig::ToolStyle;
    use crate::store::StrokeStore;
    use crate::store::render_comp::RenderCompState;
    use crate::strokes::{BrushStroke, Stroke};
    use p2d::bounding_volume::Aabb;
    use rnote_compose::Color;
    use rnote_compose::Style;
    use rnote_compose::penevent::PenEvent;
    use rnote_compose::shapes::Shapeable;
    use std::time::Instant;

    fn sample_brush() -> Stroke {
        Stroke::BrushStroke(BrushStroke::new(
            Element::new(Vector2::new(10.0, 20.0), 0.5),
            Style::default(),
        ))
    }

    #[test]
    fn store_choke_points_emit_expected_changes() {
        let mut store = StrokeStore::default();
        store.set_change_feed_enabled(true);

        let k1 = store.insert_stroke(sample_brush(), None);
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Inserted { key }] if *key == k1
        ));

        let segs = vec![Segment::LineTo {
            end: Element::new(Vector2::new(30.0, 40.0), 0.7),
        }];
        assert!(store.append_brush_segments(k1, segs.clone()));
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::PointsAppended { key, from_index: 0, segments }]
                if *key == k1 && segments.len() == 1
        ));

        store.translate_strokes(&[k1], Vector2::new(5.0, -3.0));
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Transformed { keys, kind: TransformKind::Translate(v) }]
                if keys == &[k1] && *v == Vector2::new(5.0, -3.0)
        ));

        store.rotate_strokes(&[k1], 0.5, Vector2::ZERO);
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Transformed { keys, kind: TransformKind::Rotate { .. } }]
                if keys == &[k1]
        ));

        store.scale_strokes(&[k1], Vector2::new(1.5, 1.5));
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Transformed { keys, kind: TransformKind::Scale(s) }]
                if keys == &[k1] && *s == Vector2::new(1.5, 1.5)
        ));

        store.scale_strokes_with_pivot(&[k1], Vector2::new(2.0, 2.0), Vector2::new(10.0, 10.0));
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Transformed { keys, kind: TransformKind::Scale(s) }]
                if keys == &[k1] && *s == Vector2::new(2.0, 2.0)
        ));

        let _ = store.change_stroke_colors(&[k1], Color::RED);
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Edited { key }] if *key == k1
        ));

        let _ = store.change_fill_colors(&[k1], Color::BLUE);
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Edited { key }] if *key == k1
        ));

        let _ = store.invert_color_brightness(&[k1]);
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Edited { key }] if *key == k1
        ));

        store.set_stroke_pos(k1, Vector2::new(100.0, 100.0));
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Edited { key }] if *key == k1
        ));

        assert!(store.get_stroke_mut(k1).is_some());
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Edited { key }] if *key == k1
        ));

        store.set_trashed(k1, true);
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Removed { key }] if *key == k1
        ));

        store.set_trashed(k1, false);
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Restored { key }] if *key == k1
        ));

        assert!(store.remove_stroke(k1).is_some());
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Removed { key }] if *key == k1
        ));
    }

    #[test]
    fn diagram_move_emits_translate_and_connector_edit() {
        let mut store = StrokeStore::default();
        store.set_change_feed_enabled(true);

        let n1 =
            DiagramNode::with_default_size(DiagramShapeKind::RoundedRect, Vector2::new(0.0, 0.0));
        let n2 =
            DiagramNode::with_default_size(DiagramShapeKind::RoundedRect, Vector2::new(300.0, 0.0));
        let conn = DiagramConnector::between_nodes(&n1, &n2);
        let k1 = store.insert_stroke(Stroke::DiagramNode(n1), None);
        let _k2 = store.insert_stroke(Stroke::DiagramNode(n2), None);
        let kc = store.insert_stroke(Stroke::DiagramConnector(conn), None);
        let _ = store.drain_changes();

        store.translate_strokes(&[k1], Vector2::new(0.0, 80.0));
        let changes = store.drain_changes();
        assert!(changes.iter().any(|c| matches!(
            c,
            StrokeChange::Transformed { keys, kind: TransformKind::Translate(v) }
                if keys == &[k1] && *v == Vector2::new(0.0, 80.0)
        )));
        assert!(
            changes
                .iter()
                .any(|c| matches!(c, StrokeChange::Edited { key } if *key == kc))
        );
    }

    #[test]
    fn undo_and_redo_emit_removed_and_restored() {
        let mut store = StrokeStore::default();
        store.set_change_feed_enabled(true);

        let k1 = store.insert_stroke(sample_brush(), None);
        let _ = store.record(Instant::now());
        let _ = store.drain_changes();

        let _ = store.undo(Instant::now());
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Removed { key }] if *key == k1
        ));

        let _ = store.redo(Instant::now());
        assert!(matches!(
            store.drain_changes().as_slice(),
            [StrokeChange::Inserted { key } | StrokeChange::Restored { key }] if *key == k1
        ));
    }

    #[test]
    fn brush_and_laser_tools_emit_incremental_changes() {
        let mut engine = Engine::default();
        engine.set_collab_change_feed(true);

        let _ = engine.change_pen_style(PenStyle::Brush);
        let t0 = Instant::now();
        let _ = engine.handle_pen_event(
            PenEvent::Down {
                element: Element::new(Vector2::new(50.0, 50.0), 0.5),
                modifier_keys: std::collections::HashSet::new(),
            },
            None,
            t0,
        );
        let _ = engine.handle_pen_event(
            PenEvent::Down {
                element: Element::new(Vector2::new(80.0, 70.0), 0.5),
                modifier_keys: std::collections::HashSet::new(),
            },
            None,
            t0,
        );
        let _ = engine.handle_pen_event(
            PenEvent::Up {
                element: Element::new(Vector2::new(110.0, 90.0), 0.5),
                modifier_keys: std::collections::HashSet::new(),
            },
            None,
            t0,
        );
        let brush_changes = engine.drain_stroke_changes();
        assert!(
            brush_changes
                .iter()
                .any(|c| matches!(c, StrokeChange::Inserted { .. }))
        );
        assert!(
            brush_changes
                .iter()
                .any(|c| matches!(c, StrokeChange::PointsAppended { .. }))
        );

        let _ = engine.change_pen_style(PenStyle::Tools);
        engine.config.write().pens_config.tools_config.style = ToolStyle::Laser;
        let _ = engine.handle_pen_event(
            PenEvent::Down {
                element: Element::new(Vector2::new(20.0, 20.0), 0.5),
                modifier_keys: std::collections::HashSet::new(),
            },
            None,
            t0,
        );
        let _ = engine.handle_pen_event(
            PenEvent::Down {
                element: Element::new(Vector2::new(40.0, 30.0), 0.5),
                modifier_keys: std::collections::HashSet::new(),
            },
            None,
            t0,
        );
        let _ = engine.handle_pen_event(
            PenEvent::Up {
                element: Element::new(Vector2::new(60.0, 40.0), 0.5),
                modifier_keys: std::collections::HashSet::new(),
            },
            None,
            t0,
        );
        let laser_changes = engine.drain_stroke_changes();
        assert!(
            laser_changes
                .iter()
                .any(|c| matches!(c, StrokeChange::LaserStarted { .. }))
        );
        assert!(
            laser_changes
                .iter()
                .any(|c| matches!(c, StrokeChange::LaserAppended { .. }))
        );
    }

    #[test]
    fn remote_translate_keeps_rendered_images_without_spawning_render_task() {
        let mut engine = Engine::default();
        engine.set_collab_change_feed(true);

        let node =
            DiagramNode::with_default_size(DiagramShapeKind::RoundedRect, Vector2::new(20.0, 30.0));
        let key = engine.collab_insert_stroke(Stroke::DiagramNode(node), None);
        assert!(engine.drain_stroke_changes().is_empty());

        let viewport = Aabb::new(Vector2::new(-500.0, -500.0), Vector2::new(1000.0, 1000.0));
        engine
            .store
            .regenerate_rendering_for_stroke(key, viewport, 1.0);
        assert!(engine.store.holds_images(key));
        let gen_before = engine.store.render_generation(key).unwrap();
        let state_before = engine.store.render_comp_state(key).unwrap();
        assert_ne!(state_before, RenderCompState::Dirty);
        assert_ne!(state_before, RenderCompState::BusyRenderingInTask);
        let bounds_before = engine.collab_get_stroke(key).unwrap().bounds();

        let offset = Vector2::new(45.0, -15.0);
        assert!(engine.collab_translate_stroke(key, offset));

        assert!(engine.store.holds_images(key));
        assert_eq!(engine.store.render_generation(key).unwrap(), gen_before);
        assert_eq!(engine.store.render_comp_state(key).unwrap(), state_before);
        let bounds_after = engine.collab_get_stroke(key).unwrap().bounds();
        assert!((bounds_after.mins.x - (bounds_before.mins.x + offset.x)).abs() < 1e-6);
        assert!((bounds_after.mins.y - (bounds_before.mins.y + offset.y)).abs() < 1e-6);
        assert!(engine.drain_stroke_changes().is_empty());
    }
}
