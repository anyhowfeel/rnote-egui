use super::*;
use crate::StrokeStore;
use crate::strokes::{Content, Stroke};
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rnote_compose::shapes::Shapeable;
use std::f64::consts::FRAC_PI_2;

#[test]
fn diagram_all_18_shapes_metadata_and_paths() {
    assert_eq!(DiagramShapeKind::all().len(), 18);

    // Verify all 4 categories are represented
    for &cat in ShapeCategory::ALL {
        let shapes = DiagramShapeKind::by_category(cat);
        assert!(
            !shapes.is_empty(),
            "Category {:?} should have at least one shape",
            cat
        );
    }

    for &shape in DiagramShapeKind::all() {
        assert!(!shape.display_name().is_empty());
        assert!(!shape.default_label().is_empty());
        let size = shape.default_size();
        assert!(size.x >= 40.0 && size.y >= 40.0);

        let node = DiagramNode::with_default_size(shape, Vector2::new(200.0, 200.0));
        let path = node.outline_path();
        assert!(
            !path.elements().is_empty(),
            "Shape {:?} outline_path should not be empty",
            shape
        );
        let bounds = node.bounds();
        assert!(bounds.extents().x > 0.0 && bounds.extents().y > 0.0);
    }
}

#[test]
fn diagram_theme_presets_apply_cleanly() {
    assert!(DiagramThemePreset::all().len() >= 8);
    let mut node = DiagramNode::with_default_size(DiagramShapeKind::RoundedRect, Vector2::ZERO);

    for &preset in DiagramThemePreset::all() {
        assert!(!preset.display_name().is_empty());
        node.apply_preset(preset);
        assert_eq!(node.style.stroke_color, preset.stroke_color());
        assert_eq!(node.text_style.color, preset.text_color());
        assert_eq!(node.style.fill_color, preset.fill_color());
    }
}

#[test]
fn diagram_port_anchors_and_rotation() {
    let rect = DiagramNode::new(
        DiagramShapeKind::Rectangle,
        Vector2::new(100.0, 100.0),
        Vector2::new(120.0, 80.0),
    );

    let top = rect.port_anchor(PortId::Top);
    assert!((top.pos - Vector2::new(100.0, 60.0)).length() < 1e-6);
    assert!((top.normal - Vector2::new(0.0, -1.0)).length() < 1e-6);

    let right = rect.port_anchor(PortId::Right);
    assert!((right.pos - Vector2::new(160.0, 100.0)).length() < 1e-6);
    assert!((right.normal - Vector2::new(1.0, 0.0)).length() < 1e-6);

    let bottom = rect.port_anchor(PortId::Bottom);
    assert!((bottom.pos - Vector2::new(100.0, 140.0)).length() < 1e-6);
    assert!((bottom.normal - Vector2::new(0.0, 1.0)).length() < 1e-6);

    let left = rect.port_anchor(PortId::Left);
    assert!((left.pos - Vector2::new(40.0, 100.0)).length() < 1e-6);
    assert!((left.normal - Vector2::new(-1.0, 0.0)).length() < 1e-6);

    // Diamond diagonal port sits at half-extent midpoint on diamond edge
    let diamond = DiagramNode::new(
        DiagramShapeKind::Diamond,
        Vector2::new(0.0, 0.0),
        Vector2::new(100.0, 100.0),
    );
    let tr = diamond.port_anchor(PortId::TopRight);
    assert!((tr.pos - Vector2::new(25.0, -25.0)).length() < 1e-6);
    assert!((tr.normal.length() - 1.0).abs() < 1e-6);

    // Custom port (0.25, 0.0) sits on top edge left quarter
    let custom = rect.port_anchor(PortId::Custom(0.25, 0.0));
    assert!((custom.pos - Vector2::new(70.0, 60.0)).length() < 1e-6);

    // Rotated 90 degrees clockwise: Top port moves to Right side
    let mut rotated = rect.clone();
    rotated.rotation = FRAC_PI_2;
    let rot_top = rotated.port_anchor(PortId::Top);
    assert!((rot_top.pos - Vector2::new(140.0, 100.0)).length() < 1e-5);
    assert!((rot_top.normal - Vector2::new(1.0, 0.0)).length() < 1e-5);
}

#[test]
fn diagram_nearest_port_and_auto_best_ports() {
    let a = DiagramNode::new(
        DiagramShapeKind::RoundedRect,
        Vector2::new(0.0, 0.0),
        Vector2::new(100.0, 60.0),
    );
    let (pid, _, dist) = a.nearest_port(Vector2::new(52.0, 1.0));
    assert_eq!(pid, PortId::Right);
    assert!(dist < 5.0);

    let b_right = DiagramNode::new(
        DiagramShapeKind::RoundedRect,
        Vector2::new(300.0, 20.0),
        Vector2::new(100.0, 60.0),
    );
    assert_eq!(
        DiagramNode::auto_best_ports(&a, &b_right),
        (PortId::Right, PortId::Left)
    );

    let b_below = DiagramNode::new(
        DiagramShapeKind::RoundedRect,
        Vector2::new(10.0, 250.0),
        Vector2::new(100.0, 60.0),
    );
    assert_eq!(
        DiagramNode::auto_best_ports(&a, &b_below),
        (PortId::Bottom, PortId::Top)
    );
}

#[test]
fn microservice_gateway_branches_have_one_straight_vertical_leg() {
    let gateway = DiagramNode::new(
        DiagramShapeKind::Hexagon,
        Vector2::new(-70.0, 0.0),
        DiagramShapeKind::Hexagon.default_size(),
    );
    for y in [-90.0, 90.0] {
        let service = DiagramNode::new(
            DiagramShapeKind::RoundedRect,
            Vector2::new(130.0, y),
            DiagramShapeKind::RoundedRect.default_size(),
        );
        let connector =
            DiagramConnector::between_node_ports(&gateway, PortId::Right, &service, PortId::Left);
        let points = &connector.cached_points;
        assert_eq!(points.len(), 4, "{points:?}");
        let mid_x = (points[0].x + points[3].x) * 0.5;
        assert_eq!(points[1], Vector2::new(mid_x, points[0].y));
        assert_eq!(points[2], Vector2::new(mid_x, points[3].y));
    }
}

#[test]
fn diagram_routing_orthogonal_straight_and_curved() {
    let src = DiagramNode::new(
        DiagramShapeKind::Rectangle,
        Vector2::new(0.0, 0.0),
        Vector2::new(120.0, 60.0),
    );
    let dst = DiagramNode::new(
        DiagramShapeKind::Rectangle,
        Vector2::new(280.0, 120.0),
        Vector2::new(120.0, 60.0),
    );

    // 1. Orthogonal Z-shape (Right -> Left)
    let conn_ortho = DiagramConnector::between_node_ports(&src, PortId::Right, &dst, PortId::Left);
    assert!(conn_ortho.cached_points.len() >= 4);
    for seg in conn_ortho.cached_points.windows(2) {
        let dx = (seg[1].x - seg[0].x).abs();
        let dy = (seg[1].y - seg[0].y).abs();
        assert!(
            dx < 1e-4 || dy < 1e-4,
            "Orthogonal segment must be axis-aligned: {:?} -> {:?}",
            seg[0],
            seg[1]
        );
    }

    // 2. Orthogonal U-turn / obstacle detour (Right -> Right when dst is to the left)
    let conn_detour = DiagramConnector::between_node_ports(&dst, PortId::Right, &src, PortId::Left);
    assert!(conn_detour.cached_points.len() >= 4);
    for seg in conn_detour.cached_points.windows(2) {
        let dx = (seg[1].x - seg[0].x).abs();
        let dy = (seg[1].y - seg[0].y).abs();
        assert!(dx < 1e-4 || dy < 1e-4);
    }

    // 3. Curved cubic Bezier
    let mut conn_curved =
        DiagramConnector::between_node_ports(&src, PortId::Right, &dst, PortId::Left)
            .with_routing(ConnectorRouting::Curved);
    conn_curved.recompute_route(|id| {
        if id == src.id {
            Some(&src)
        } else if id == dst.id {
            Some(&dst)
        } else {
            None
        }
    });
    assert_eq!(conn_curved.cached_points.len(), 4);
    assert!(conn_curved.midpoint().is_some());

    // 4. Straight
    let mut conn_straight =
        DiagramConnector::between_node_ports(&src, PortId::Right, &dst, PortId::Left)
            .with_routing(ConnectorRouting::Straight);
    conn_straight.recompute_route(|id| {
        if id == src.id {
            Some(&src)
        } else if id == dst.id {
            Some(&dst)
        } else {
            None
        }
    });
    assert_eq!(conn_straight.cached_points.len(), 2);
}

#[test]
fn diagram_all_arrowheads_build_geometry() {
    for &style in ArrowheadStyle::ALL {
        let ah = routing::build_arrowhead(
            Vector2::new(100.0, 50.0),
            Vector2::new(1.0, 0.0),
            style,
            14.0,
        );
        if style == ArrowheadStyle::None {
            assert!(ah.is_none());
        } else {
            let geom = ah.expect("non-None arrowhead should produce geometry");
            assert!(!geom.path.elements().is_empty());
        }
    }
}

#[test]
fn diagram_auto_reroute_on_move_and_resize_in_store() {
    let mut store = StrokeStore::default();
    let n1 = DiagramNode::new(
        DiagramShapeKind::RoundedRect,
        Vector2::new(100.0, 100.0),
        Vector2::new(120.0, 60.0),
    );
    let n2 = DiagramNode::new(
        DiagramShapeKind::Diamond,
        Vector2::new(360.0, 100.0),
        Vector2::new(120.0, 80.0),
    );
    let n1_id = n1.id;
    let conn = DiagramConnector::between_node_ports(&n1, PortId::Right, &n2, PortId::Left);

    let k1 = store.insert_stroke(Stroke::DiagramNode(n1), None);
    let _k2 = store.insert_stroke(Stroke::DiagramNode(n2), None);
    let kc = store.insert_stroke(Stroke::DiagramConnector(conn), None);

    // Move node 1 down by (0, 150) using StrokeStore::translate_strokes
    store.translate_strokes(&[k1], Vector2::new(0.0, 150.0));

    let updated_conn = match store.get_stroke_ref(kc) {
        Some(Stroke::DiagramConnector(c)) => c,
        _ => panic!("expected DiagramConnector"),
    };
    let start_pt = updated_conn.cached_points.first().copied().unwrap();
    // Node 1 Right port was at (160, 100), now should be at (160, 250)
    assert!((start_pt - Vector2::new(160.0, 250.0)).length() < 1e-4);

    // Resize node 1 via ops::resize_node_and_reroute
    let new_bounds = Aabb::new(Vector2::new(40.0, 220.0), Vector2::new(220.0, 280.0));
    let rerouted = ops::resize_node_and_reroute(&mut store, k1, new_bounds);
    assert_eq!(rerouted, vec![kc]);

    let updated_conn2 = match store.get_stroke_ref(kc) {
        Some(Stroke::DiagramConnector(c)) => c,
        _ => panic!("expected DiagramConnector"),
    };
    let start_pt2 = updated_conn2.cached_points.first().copied().unwrap();
    assert!((start_pt2 - Vector2::new(220.0, 250.0)).length() < 1e-4);

    // Quick-add connected node from n1 Bottom port
    let qa = ops::quick_add_connected_node(
        &mut store,
        n1_id,
        PortId::Bottom,
        DiagramShapeKind::Cylinder,
        60.0,
    );
    assert!(qa.is_some());
    let (new_k, new_id, new_ck, _) = qa.unwrap();
    assert!(ops::find_node_by_diagram_id(&store, new_id).is_some());
    assert!(matches!(
        store.get_stroke_ref(new_k),
        Some(Stroke::DiagramNode(_))
    ));
    assert!(matches!(
        store.get_stroke_ref(new_ck),
        Some(Stroke::DiagramConnector(_))
    ));
}

#[test]
fn diagram_snap_guides_alignment_and_equal_spacing() {
    let other1 = Aabb::new(Vector2::new(0.0, 0.0), Vector2::new(100.0, 60.0));
    let other2 = Aabb::new(Vector2::new(140.0, 0.0), Vector2::new(240.0, 60.0)); // gap = 40

    // 1. Edge alignment snap (mins.x = 3.0 should snap to 0.0 within threshold 8.0)
    let moving_align = Aabb::new(Vector2::new(3.0, 120.0), Vector2::new(103.0, 180.0));
    let res = compute_snap_guides(moving_align, &[other1, other2], 8.0);
    assert!((res.delta.x - (-3.0)).abs() < 1e-6);
    assert!((res.snapped_bounds.mins.x - 0.0).abs() < 1e-6);
    assert!(
        res.guides
            .iter()
            .any(|g| g.axis == SnapAxis::Vertical && g.kind == SnapGuideKind::Alignment)
    );

    // 2. Equal spacing snap: placing a 3rd box near x = 283 (ideal = 240 + 40 = 280)
    let moving_eq = Aabb::new(Vector2::new(283.0, 2.0), Vector2::new(383.0, 62.0));
    let res_eq = compute_snap_guides(moving_eq, &[other1, other2], 8.0);
    assert!((res_eq.snapped_bounds.mins.x - 280.0).abs() < 1e-6);
    assert!((res_eq.snapped_bounds.mins.y - 0.0).abs() < 1e-6);
    assert!(
        res_eq
            .guides
            .iter()
            .any(|g| g.kind == SnapGuideKind::EqualSpacing)
    );
}

#[test]
fn diagram_align_and_distribute_nodes() {
    let mut nodes = vec![
        DiagramNode::new(
            DiagramShapeKind::Rectangle,
            Vector2::new(50.0, 50.0),
            Vector2::new(80.0, 40.0),
        ),
        DiagramNode::new(
            DiagramShapeKind::Rectangle,
            Vector2::new(200.0, 120.0),
            Vector2::new(100.0, 60.0),
        ),
        DiagramNode::new(
            DiagramShapeKind::Rectangle,
            Vector2::new(450.0, 80.0),
            Vector2::new(80.0, 40.0),
        ),
    ];

    // Align Top -> all mins.y become equal to 30.0
    align_nodes(&mut nodes, AlignMode::Top);
    for n in &nodes {
        assert!((n.bounds.mins.y - 30.0).abs() < 1e-6);
    }

    // Align Left -> all mins.x become equal
    let mut left_nodes = nodes.clone();
    align_nodes(&mut left_nodes, AlignMode::Left);
    let expected_left = left_nodes[0].bounds.mins.x;
    for n in &left_nodes {
        assert!((n.bounds.mins.x - expected_left).abs() < 1e-6);
    }

    // Distribute Horizontal -> equal gaps between 0..1 and 1..2
    distribute_nodes(&mut nodes, DistributeAxis::Horizontal);
    let gap1 = nodes[1].bounds.mins.x - nodes[0].bounds.maxs.x;
    let gap2 = nodes[2].bounds.mins.x - nodes[1].bounds.maxs.x;
    assert!(
        (gap1 - gap2).abs() < 1e-6,
        "Expected equal horizontal gaps, got {} vs {}",
        gap1,
        gap2
    );
}

#[test]
fn diagram_serialization_round_trip() {
    let node =
        DiagramNode::with_default_size(DiagramShapeKind::UmlClass, Vector2::new(150.0, 220.0))
            .with_preset(DiagramThemePreset::Violet)
            .with_label("OrderService")
            .with_secondary_label("+ createOrder()\n+ cancelOrder()");
    let conn = DiagramConnector::new(
        ConnectorEndpoint::Attached {
            node_id: node.id,
            port: PortId::Right,
        },
        ConnectorEndpoint::Free(Vector2::new(400.0, 220.0)),
    )
    .with_label("async")
    .with_arrows(ArrowheadStyle::Circle, ArrowheadStyle::FilledArrow);

    let s_node = Stroke::DiagramNode(node.clone());
    let s_conn = Stroke::DiagramConnector(conn.clone());

    let json_node = serde_json::to_string(&s_node).expect("serialize DiagramNode stroke");
    let de_node: Stroke = serde_json::from_str(&json_node).expect("deserialize DiagramNode stroke");
    match de_node {
        Stroke::DiagramNode(n) => {
            assert_eq!(n.id, node.id);
            assert_eq!(n.shape, DiagramShapeKind::UmlClass);
            assert_eq!(n.label, "OrderService");
            assert_eq!(n.secondary_label, "+ createOrder()\n+ cancelOrder()");
        }
        _ => panic!("expected DiagramNode"),
    }

    let json_conn = serde_json::to_string(&s_conn).expect("serialize DiagramConnector stroke");
    let de_conn: Stroke =
        serde_json::from_str(&json_conn).expect("deserialize DiagramConnector stroke");
    match de_conn {
        Stroke::DiagramConnector(c) => {
            assert_eq!(c.id, conn.id);
            assert_eq!(c.label, "async");
            assert_eq!(c.start_arrow, ArrowheadStyle::Circle);
            assert_eq!(c.end_arrow, ArrowheadStyle::FilledArrow);
        }
        _ => panic!("expected DiagramConnector"),
    }
}

#[test]
fn diagram_svg_and_piet_rendering_all_shapes_and_connectors() {
    let viewport = Aabb::new(Vector2::new(-500.0, -500.0), Vector2::new(1000.0, 1000.0));

    // Render all 18 shapes to SVG and Piet bitmap images
    for &shape in DiagramShapeKind::all() {
        let node = DiagramNode::with_default_size(shape, Vector2::new(200.0, 200.0));
        let svg = node
            .gen_svg()
            .unwrap_or_else(|e| panic!("gen_svg failed for {:?}: {:?}", shape, e));
        assert!(
            !svg.svg_data.is_empty(),
            "SVG output for {:?} should not be empty",
            shape
        );

        let imgs = node
            .gen_images(viewport, 1.0)
            .unwrap_or_else(|e| panic!("gen_images failed for {:?}: {:?}", shape, e));
        match imgs {
            crate::strokes::content::GeneratedContentImages::Full(v) => assert!(!v.is_empty()),
            crate::strokes::content::GeneratedContentImages::Partial { images, .. } => {
                assert!(!images.is_empty())
            }
        }
    }

    // Render connectors across all routing modes with labels & arrowheads
    let a =
        DiagramNode::with_default_size(DiagramShapeKind::RoundedRect, Vector2::new(100.0, 100.0));
    let b = DiagramNode::with_default_size(DiagramShapeKind::Diamond, Vector2::new(380.0, 220.0));

    for &routing in ConnectorRouting::ALL {
        let mut conn = DiagramConnector::between_nodes(&a, &b)
            .with_routing(routing)
            .with_label("Yes")
            .with_arrows(ArrowheadStyle::HollowDiamond, ArrowheadStyle::FilledArrow);
        conn.line_style = LineDashStyle::Dashed;
        conn.recompute_route(|id| {
            if id == a.id {
                Some(&a)
            } else if id == b.id {
                Some(&b)
            } else {
                None
            }
        });

        let svg = conn
            .gen_svg()
            .unwrap_or_else(|e| panic!("connector gen_svg failed for {:?}: {:?}", routing, e));
        assert!(!svg.svg_data.is_empty());

        let imgs = conn
            .gen_images(viewport, 1.0)
            .unwrap_or_else(|e| panic!("connector gen_images failed for {:?}: {:?}", routing, e));
        match imgs {
            crate::strokes::content::GeneratedContentImages::Full(v) => assert!(!v.is_empty()),
            crate::strokes::content::GeneratedContentImages::Partial { images, .. } => {
                assert!(!images.is_empty())
            }
        }
    }
}

#[test]
fn engine_diagram_hit_test_selection_move_and_orphan_delete() {
    let mut engine = crate::Engine::default();

    let mut n1 = DiagramNode::new(
        DiagramShapeKind::RoundedRect,
        Vector2::new(100.0, 100.0),
        Vector2::new(120.0, 60.0),
    );
    n1.label = "Node A".into();
    let mut n2 = DiagramNode::new(
        DiagramShapeKind::Diamond,
        Vector2::new(360.0, 100.0),
        Vector2::new(120.0, 80.0),
    );
    n2.label = "Node B".into();
    let n3 = DiagramNode::new(
        DiagramShapeKind::Rectangle,
        Vector2::new(100.0, 320.0),
        Vector2::new(120.0, 60.0),
    );

    let conn_ab = DiagramConnector::between_node_ports(&n1, PortId::Right, &n2, PortId::Left);

    let k1 = engine.diagram_insert_node(n1);
    let k2 = engine.diagram_insert_node(n2);
    let k3 = engine.diagram_insert_node(n3);
    let kc = engine.diagram_insert_connector(conn_ab);

    // 1. Hit-test nodes and connector
    assert_eq!(
        engine.diagram_hit_test(Vector2::new(100.0, 100.0), 10.0),
        Some((k1, false))
    );
    assert_eq!(
        engine.diagram_hit_test(Vector2::new(360.0, 100.0), 10.0),
        Some((k2, false))
    );
    // Midpoint between Right port of n1 (160, 100) and Left port of n2 (300, 100) is (230, 100)
    assert_eq!(
        engine.diagram_hit_test(Vector2::new(230.0, 102.0), 10.0),
        Some((kc, true))
    );
    // Empty space miss
    assert_eq!(
        engine.diagram_hit_test(Vector2::new(900.0, 900.0), 10.0),
        None
    );

    // 2. Single select, toggle select, style snapshot, deselect, marquee rect select
    engine.diagram_select_single(k1);
    assert_eq!(engine.diagram_selected_node_keys(), vec![k1]);
    let snap = engine
        .diagram_selected_style_snapshot()
        .expect("expected style snapshot for selected node");
    assert_eq!(snap.0.as_ref().map(|n| n.label.as_str()), Some("Node A"));
    assert!(snap.1.is_none());

    engine.diagram_toggle_select(k2);
    let sel_nodes = engine.diagram_selected_node_keys();
    assert_eq!(sel_nodes.len(), 2);
    assert!(sel_nodes.contains(&k1) && sel_nodes.contains(&k2));

    engine.diagram_toggle_select(k1);
    assert_eq!(engine.diagram_selected_node_keys(), vec![k2]);

    engine.diagram_deselect_all();
    assert!(engine.diagram_selected_node_keys().is_empty());
    assert!(engine.diagram_selected_style_snapshot().is_none());

    // Select n1 + conn_ab via marquee rect covering x=[50..250], y=[50..150]
    engine.diagram_select_in_rect(Aabb::new(
        Vector2::new(50.0, 50.0),
        Vector2::new(250.0, 150.0),
    ));
    let sel_all = engine.collab_selection_keys();
    assert!(sel_all.contains(&k1));
    assert!(sel_all.contains(&kc));
    assert!(!sel_all.contains(&k3));

    // 3. Move node 1 and verify attached connector auto-reroutes
    engine.diagram_move_nodes(&[k1], Vector2::new(0.0, 80.0));
    match engine.collab_get_stroke(kc) {
        Some(Stroke::DiagramConnector(c)) => {
            let start = c.cached_points.first().copied().unwrap();
            assert!((start - Vector2::new(160.0, 180.0)).length() < 1e-4);
        }
        _ => panic!("expected DiagramConnector"),
    }

    // 4. Delete selected node k1 -> should also delete orphaned connector kc, leaving k2 & k3
    engine.diagram_select_single(k1);
    let flags = engine.diagram_delete_selection_and_orphans();
    assert!(flags.redraw);
    assert!(flags.store_modified);

    let remaining = engine.collab_stroke_keys();
    assert!(!remaining.contains(&k1), "k1 should be trashed");
    assert!(
        !remaining.contains(&kc),
        "orphaned connector kc should be trashed"
    );
    assert!(remaining.contains(&k2), "k2 should remain");
    assert!(remaining.contains(&k3), "k3 should remain");
}

#[test]
fn dragging_a_segment_moves_only_that_segment() {
    use super::routing::move_segment;
    let v = Vector2::new;
    let pts = [v(0.0, 0.0), v(100.0, 0.0), v(100.0, 100.0), v(200.0, 100.0)];
    assert_eq!(
        move_segment(&pts, 1, v(140.0, 50.0)),
        vec![v(140.0, 0.0), v(140.0, 100.0)]
    );
    let first = move_segment(&pts, 0, v(50.0, -40.0));
    assert_eq!(first[1].y, -40.0);
    assert_eq!(first[2], v(100.0, -40.0));
    let last = move_segment(&pts, 2, v(150.0, 130.0));
    assert_eq!(last[1], v(100.0, 130.0));
    assert_eq!(last.last().unwrap().y, 100.0);
}

#[test]
fn selected_shapes_are_copied_with_their_arrow_and_a_png() {
    use crate::engine::StrokeContent;
    let mut engine = crate::Engine::default();
    let a = DiagramNode::default();
    let mut b = DiagramNode::default();
    rnote_compose::Transformable::translate(&mut b, Vector2::new(300.0, 0.0));
    let attach = |node_id| ConnectorEndpoint::Attached {
        node_id,
        port: PortId::Right,
    };
    let arrow = DiagramConnector::new(attach(a.id), attach(b.id));
    engine.diagram_insert_batch(vec![a, b], vec![arrow]);
    for (key, ..) in engine.diagram_nodes_snapshot().0 {
        engine.diagram_toggle_select(key);
    }

    let (content, _) = futures::executor::block_on(engine.fetch_clipboard_content())
        .unwrap()
        .unwrap();
    let find = |mime: &str| {
        content
            .iter()
            .find(|(_, m)| m == mime)
            .map(|(data, _)| data)
    };
    let strokes: StrokeContent =
        serde_json::from_slice(find(StrokeContent::MIME_TYPE).unwrap()).unwrap();
    assert_eq!(strokes.strokes.len(), 3);
    assert!(find("image/png").is_some_and(|png| png.starts_with(&[0x89, b'P', b'N', b'G'])));
}

#[test]
fn a_dragged_segment_snaps_to_its_neighbours_when_close() {
    use super::routing::snap_segment_target;
    let v = Vector2::new;
    let pts = [
        v(0.0, 0.0),
        v(50.0, 0.0),
        v(50.0, 5.0),
        v(200.0, 5.0),
        v(200.0, 90.0),
    ];
    assert_eq!(snap_segment_target(&pts, 2, v(90.0, 2.0), 8.0).y, 0.0);
    assert_eq!(snap_segment_target(&pts, 2, v(90.0, 40.0), 8.0).y, 40.0);
}

#[test]
fn moving_selected_shapes_takes_the_arrow_bends_along() {
    let mut engine = crate::Engine::default();
    let a = DiagramNode::default();
    let mut b = DiagramNode::default();
    rnote_compose::Transformable::translate(&mut b, Vector2::new(300.0, 200.0));
    let attach = |node_id| ConnectorEndpoint::Attached {
        node_id,
        port: PortId::Right,
    };
    let mut arrow = DiagramConnector::new(attach(a.id), attach(b.id));
    arrow.waypoints = vec![Vector2::new(500.0, 100.0)];
    engine.diagram_insert_batch(vec![a, b], vec![arrow]);
    let keys: Vec<_> = engine
        .diagram_nodes_snapshot()
        .0
        .iter()
        .map(|n| n.0)
        .collect();
    for &key in &keys {
        engine.diagram_toggle_select(key);
    }

    engine.diagram_move_nodes(&keys, Vector2::new(10.0, 20.0));

    let bend = engine
        .store
        .stroke_keys_as_rendered()
        .into_iter()
        .find_map(|key| match engine.store.get_stroke_ref(key) {
            Some(Stroke::DiagramConnector(c)) => Some(c.waypoints[0]),
            _ => None,
        });
    assert_eq!(bend, Some(Vector2::new(510.0, 120.0)));
}

#[test]
fn orthogonal_arrows_never_cross_their_own_shapes() {
    let size = Vector2::new(160.0, 80.0);
    let ports = [PortId::Top, PortId::Right, PortId::Bottom, PortId::Left];
    let node_at = |x, y| {
        let mut node = DiagramNode::default();
        node.bounds = Aabb::new(Vector2::new(x, y), Vector2::new(x, y) + size);
        node
    };
    let inside = |p: Vector2, b: Aabb| {
        p.x > b.mins.x + 1.0 && p.x < b.maxs.x - 1.0 && p.y > b.mins.y + 1.0 && p.y < b.maxs.y - 1.0
    };
    let a = node_at(0.0, 0.0);
    let mut crossing = Vec::new();
    let steps = [
        -500.0, -260.0, -190.0, -60.0, 0.0, 70.0, 200.0, 270.0, 520.0,
    ];
    for (dx, dy) in steps.iter().flat_map(|&x| steps.map(|y| (x, y))) {
        // Overlapping shapes have no clean route.
        if f64::abs(dx) < 190.0 && f64::abs(dy) < 110.0 {
            continue;
        }
        let b = node_at(dx, dy);
        for (from, to) in ports.iter().flat_map(|&f| ports.map(|t| (f, t))) {
            for waypoints in [vec![], vec![Vector2::new(80.0, 40.0)]] {
                let mut arrow = DiagramConnector::between_node_ports(&a, from, &b, to);
                arrow.waypoints = waypoints;
                arrow.recompute_route(|id| [&a, &b].into_iter().find(|n| n.id == id));
                let crosses = arrow.cached_points.windows(2).any(|s| {
                    (1..100).any(|i| {
                        let p = s[0] + (s[1] - s[0]) * (f64::from(i) / 100.0);
                        inside(p, a.bounds) || inside(p, b.bounds)
                    })
                });
                if crosses {
                    crossing.push((dx, dy, from, to));
                }
            }
        }
    }
    assert!(
        crossing.is_empty(),
        "{} routes cross, e.g. {:?}",
        crossing.len(),
        &crossing[..crossing.len().min(8)]
    );
}

#[test]
fn typing_grows_the_shape_and_the_caret_follows_the_drawn_text() {
    let mut engine = crate::Engine::default();
    let key = engine.diagram_insert_node(DiagramNode::default());
    let (id, ..) = engine.diagram_label(key, LabelPlacement::Middle).unwrap();
    let bounds = |engine: &crate::Engine| engine.diagram_nodes_snapshot().0[0].2;
    let before = bounds(&engine);

    engine.diagram_set_label(id, false, LabelPlacement::Middle, "ab".into());
    assert_eq!(bounds(&engine), before);
    let start = engine
        .diagram_label_caret(key, LabelPlacement::Middle, [0, 0])
        .unwrap()
        .caret[0];
    let end = engine
        .diagram_label_caret(key, LabelPlacement::Middle, [2, 0])
        .unwrap();
    assert!(end.caret[0].x > start.x && before.contains_local_point(start));
    assert_eq!(end.selection.len(), 1);
    assert_eq!(
        engine.diagram_label_hit(
            key,
            LabelPlacement::Middle,
            end.caret[0] + Vector2::new(5.0, 2.0)
        ),
        Some(2)
    );

    engine.diagram_set_label(id, false, LabelPlacement::Middle, "line\n".repeat(12));
    assert!(bounds(&engine).extents().y > before.extents().y);
}

#[test]
fn shape_borders_render_on_whole_pixels() {
    use crate::drawable::Drawable;
    let mut node = DiagramNode::default();
    node.style.shadow = false;
    node.label = String::new();
    node.bounds = Aabb::new(Vector2::new(10.3, 20.7), Vector2::new(110.4, 80.2));
    for scale in [1.0, 1.25, 1.5, 2.0] {
        let image =
            crate::Image::gen_with_piet(|cx| node.draw(cx, scale), node.bounds, scale).unwrap();
        let width = image.pixel_width as usize;
        let row = image.pixel_height as usize / 2;
        let soft = image.data[row * width * 4..(row + 1) * width * 4]
            .chunks(4)
            .filter(|px| px[3] != 0 && px[3] != 255)
            .count();
        assert_eq!(soft, 0, "scale {scale}");
    }
}

#[test]
fn a_dragged_arrow_tip_levels_with_the_other_end() {
    use super::routing::snap_to_anchors;
    let start = [Vector2::new(0.0, 100.0)];
    assert_eq!(
        snap_to_anchors(Vector2::new(300.0, 95.0), &start, 8.0),
        Vector2::new(300.0, 100.0)
    );
    assert_eq!(
        snap_to_anchors(Vector2::new(300.0, 60.0), &start, 8.0),
        Vector2::new(300.0, 60.0)
    );
}

#[test]
fn switching_to_curved_drops_dragged_bends() {
    let mut connector = DiagramConnector::new(
        ConnectorEndpoint::Free(Vector2::new(0.0, 0.0)),
        ConnectorEndpoint::Free(Vector2::new(300.0, 120.0)),
    );
    connector.waypoints = vec![Vector2::new(150.0, -60.0)];
    let mut style = ConnectorStyle {
        routing: ConnectorRouting::Curved,
        start_arrow: connector.start_arrow,
        end_arrow: connector.end_arrow,
        line_style: connector.line_style,
        stroke_width: connector.stroke_width,
        stroke_color: connector.stroke_color,
        corner_radius: connector.corner_radius,
    };
    connector.apply_style(style.clone());
    connector.recompute_route(|_| None);
    assert!(connector.waypoints.is_empty());
    assert_eq!(connector.cached_points.len(), 4);

    // Restyling without changing the routing keeps the bends.
    connector.waypoints = vec![Vector2::new(150.0, -60.0)];
    style.stroke_width = 4.0;
    connector.apply_style(style.clone());
    assert_eq!(connector.waypoints.len(), 1);
}

#[test]
fn text_is_selected_and_moved_like_a_shape() {
    let mut engine = crate::Engine::default();
    engine.insert_text("hello".into(), Some(Vector2::new(100.0, 100.0)));
    let (key, is_arrow) = engine
        .diagram_hit_test(Vector2::new(108.0, 108.0), 20.0)
        .expect("the text is found");
    assert!(!is_arrow);

    engine.diagram_select_single(key);
    let before = engine.diagram_selected_ink_bounds()[0];
    engine.diagram_move_nodes(
        &engine.diagram_selected_movable_keys(),
        Vector2::new(50.0, 0.0),
    );
    let after = engine.diagram_selected_ink_bounds()[0];
    assert!((after.mins.x - before.mins.x - 50.0).abs() < 1e-6);

    engine.diagram_deselect_all();
    engine.diagram_select_in_rect(Aabb::new(Vector2::ZERO, Vector2::new(1000.0, 1000.0)));
    assert_eq!(engine.diagram_selected_movable_keys(), vec![key]);
}

#[test]
fn a_curve_bends_through_the_dragged_point() {
    let mut curve = DiagramConnector::new(
        ConnectorEndpoint::Free(Vector2::new(0.0, 0.0)),
        ConnectorEndpoint::Free(Vector2::new(400.0, 0.0)),
    );
    curve.routing = ConnectorRouting::Curved;
    curve.waypoints = vec![Vector2::new(200.0, -150.0)];
    curve.recompute_route(|_| None);
    let mid = curve.midpoint().unwrap();
    assert!(
        (mid - Vector2::new(200.0, -150.0)).length() < 1.0,
        "{mid:?}"
    );
}

#[test]
fn a_label_snaps_to_the_start_middle_or_end() {
    let mut arrow = DiagramConnector::new(
        ConnectorEndpoint::Free(Vector2::new(0.0, 0.0)),
        ConnectorEndpoint::Free(Vector2::new(400.0, 0.0)),
    );
    arrow.label = "1".into();
    let near = |x| arrow.nearest_label_placement(Vector2::new(x, 10.0));
    assert_eq!(near(20.0), LabelPlacement::Start);
    assert_eq!(near(210.0), LabelPlacement::Middle);
    assert_eq!(near(390.0), LabelPlacement::End);
    let start = arrow.label_point_at(LabelPlacement::Start).unwrap();
    assert!(start.x > 20.0 && start.x < 100.0, "{start:?}");
    arrow.label_style = LabelStyle::Plain;
    assert!(arrow.label_point_at(LabelPlacement::Middle).unwrap().y < 0.0);
}

#[test]
fn cardinality_marks_have_geometry() {
    for style in [
        ArrowheadStyle::ExactlyOne,
        ArrowheadStyle::ZeroOrOne,
        ArrowheadStyle::Many,
        ArrowheadStyle::OneOrMany,
        ArrowheadStyle::ZeroOrMany,
    ] {
        let head = routing::build_arrowhead(Vector2::ZERO, Vector2::new(1.0, 0.0), style, 13.0);
        assert!(head.is_some_and(|h| h.stroked && !h.path.elements().is_empty()));
    }
}

#[test]
fn moving_a_label_swaps_it_with_the_one_in_the_slot() {
    let mut engine = crate::Engine::default();
    let mut arrow = DiagramConnector::new(
        ConnectorEndpoint::Free(Vector2::new(0.0, 0.0)),
        ConnectorEndpoint::Free(Vector2::new(400.0, 0.0)),
    );
    arrow.label = "mid".into();
    arrow.label_end = "end".into();
    let key = engine.diagram_insert_connector(arrow);
    let slot =
        engine.diagram_move_connector_label(key, LabelPlacement::Middle, Vector2::new(390.0, 0.0));
    assert_eq!(slot, LabelPlacement::End);
    let Some(Stroke::DiagramConnector(arrow)) = engine.store.get_stroke_ref(key) else {
        panic!("the arrow is gone");
    };
    assert_eq!(
        (arrow.label.as_str(), arrow.label_end.as_str()),
        ("end", "mid")
    );
}

#[test]
fn render_frame_snaps_camera_offset_to_physical_pixels() {
    let mut engine = crate::Engine::default();
    let _ = engine.set_scale_factor(1.5);
    let _ = engine.camera_set_offset(Vector2::new(12.37, 45.61));
    let node = DiagramNode::new(
        DiagramShapeKind::RoundedRect,
        Vector2::new(200.0, 200.0),
        Vector2::new(160.0, 90.0),
    );
    let _key = engine.diagram_insert_node(node);
    let frame = engine.render_frame(Aabb::new(Vector2::ZERO, Vector2::new(800.0, 600.0)));
    let scale = engine.camera.scale_factor();
    let mut found_stroke_tex = false;
    for cmd in &frame.commands {
        if let rnote_frame::Command::Texture {
            texture,
            rect,
            transform,
            ..
        } = cmd
        {
            if texture.width >= 200 && texture.height >= 100 {
                found_stroke_tex = true;
                let top_left = *transform * kurbo::Point::new(rect.x0, rect.y0);
                let px_x = top_left.x * scale;
                let px_y = top_left.y * scale;
                assert!(
                    (px_x - px_x.round()).abs() < 1e-4 && (px_y - px_y.round()).abs() < 1e-4,
                    "stroke texture landed on subpixel ({px_x}, {px_y})"
                );
            }
        }
    }
    assert!(found_stroke_tex, "expected diagram node texture in frame");
}

#[test]
fn diagram_edit_during_temporary_zoom_renders_at_total_zoom() {
    let mut engine = crate::Engine::default();
    let _ = engine.set_scale_factor(1.5);
    let node = DiagramNode::new(
        DiagramShapeKind::RoundedRect,
        Vector2::new(200.0, 200.0),
        Vector2::new(160.0, 90.0),
    );
    let node_id = node.id;
    let _key = engine.diagram_insert_node(node);
    let _ = engine.zoom_w_timeout(2.5);
    // Edit label while temporary zoom is still active (before 400ms timeout).
    engine.diagram_set_label(node_id, false, LabelPlacement::Middle, "Nickel Chr".into());
    let frame = engine.render_frame(Aabb::new(Vector2::ZERO, Vector2::new(800.0, 600.0)));
    let max_width = frame
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            rnote_frame::Command::Texture { texture, .. } => Some(texture.width),
            _ => None,
        })
        .max()
        .unwrap_or(0);
    assert!(
        max_width >= 550,
        "expected crisp texture rendered at total_zoom*scale_factor, got width {max_width}"
    );
}

#[test]
fn text_stroke_can_be_resized_in_diagram_mode() {
    let mut engine = crate::Engine::default();
    let _ = engine.insert_text("Hello world".into(), Some(Vector2::new(100.0, 100.0)));
    let (key, _) = engine
        .diagram_hit_test(Vector2::new(108.0, 108.0), 20.0)
        .expect("text found");
    let Some(Stroke::TextStroke(before)) = engine.store.get_stroke_ref(key) else {
        panic!("expected TextStroke");
    };
    let orig_bounds = before.bounds();
    let orig_size = before.text_style.font_size;
    let bigger = Aabb::new(
        orig_bounds.mins,
        orig_bounds.mins + orig_bounds.extents() * 2.0,
    );
    engine.diagram_resize_text(key, bigger, orig_bounds, orig_size);
    let Some(Stroke::TextStroke(after)) = engine.store.get_stroke_ref(key) else {
        panic!("expected TextStroke");
    };
    assert!(
        (after.text_style.font_size - orig_size * 2.0).abs() < 1e-3,
        "expected doubled font size, got {}",
        after.text_style.font_size
    );
    assert!(after.bounds().extents().y > orig_bounds.extents().y * 1.5);
}

#[test]
fn long_start_and_end_labels_stay_clear_of_endpoints() {
    let mut arrow = DiagramConnector::new(
        ConnectorEndpoint::Free(Vector2::new(0.0, 0.0)),
        ConnectorEndpoint::Free(Vector2::new(600.0, 0.0)),
    );
    arrow.label_start = "this is a very long text that starts on the left".into();
    arrow.label_end = "this is a very long text that ends on the right".into();

    let start_center = arrow.label_point_at(LabelPlacement::Start).unwrap();
    let start_half = arrow.label_half_size(LabelPlacement::Start);
    assert!(
        start_center.x - start_half.x >= 10.0,
        "start label left edge overlapped endpoint: {}",
        start_center.x - start_half.x
    );

    let end_center = arrow.label_point_at(LabelPlacement::End).unwrap();
    let end_half = arrow.label_half_size(LabelPlacement::End);
    assert!(
        end_center.x + end_half.x <= 590.0,
        "end label right edge overlapped endpoint: {}",
        end_center.x + end_half.x
    );
}

#[test]
fn collab_replace_translates_rendering_only_for_pure_moves() {
    let mut engine = crate::Engine::default();
    let node = DiagramNode::with_default_size(DiagramShapeKind::RoundedRect, Vector2::ZERO);
    let key = engine.collab_insert_stroke(Stroke::DiagramNode(node.clone()), None);

    let mut moved = node.clone();
    rnote_compose::Transformable::translate(&mut moved, Vector2::new(40.0, 25.0));
    assert!(engine.collab_replace_stroke(key, Stroke::DiagramNode(moved.clone())));

    let mut renamed = moved;
    renamed.label = "renamed".into();
    assert!(!engine.collab_replace_stroke(key, Stroke::DiagramNode(renamed)));
}
