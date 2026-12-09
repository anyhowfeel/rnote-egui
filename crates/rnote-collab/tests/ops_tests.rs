use rand::RngExt;
use rand::SeedableRng;
use rand_pcg::Pcg64Mcg;
use rnote_collab::guard::{
    MAX_COORD, MAX_LASER_WIDTH, MAX_POINTS_PER_OP, MAX_POINTS_PER_STROKE, MAX_TRANSLATE_OFFSET,
    MAX_TRANSLATIONS_PER_STROKE, admit_ops, check_snapshot,
};
use rnote_collab::{
    ApplyOutcome, CollabDocState, CollabOp, CollabStrokeId, Hlc, HostConfig, JoinConfig,
    P2pSession, PeerId, WireElement, WireMessage, WireSegment, current_time_ms, write_frame,
};
use serde_json::{Value, json};
use std::io::Cursor;
use std::thread;
use std::time::{Duration, Instant};

fn el(x: f64, y: f64) -> WireElement {
    WireElement {
        x,
        y,
        pressure: 0.5,
    }
}

fn line(x: f64, y: f64) -> WireSegment {
    WireSegment::LineTo { end: el(x, y) }
}

fn brush_payload() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "brushstroke": {
            "path": { "start": { "pos": [0.0, 0.0], "pressure": 0.5 }, "segments": [] },
            "style": { "smooth": { "stroke_width": 2.0, "stroke_color": [0, 0, 0, 1] } }
        }
    }))
    .unwrap()
}

fn node_payload(color: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "diagramnode": {
            "bounds": { "mins": [0.0, 0.0], "maxs": [100.0, 50.0] },
            "label": "Node",
            "style": { "stroke_color": color }
        }
    }))
    .unwrap()
}

fn assert_identical(peers: &[&CollabDocState]) {
    let first = peers[0].export_snapshot();
    for p in &peers[1..] {
        let other = p.export_snapshot();
        assert_eq!(first.strokes.len(), other.strokes.len());
        for (id, a) in &first.strokes {
            let b = &other.strokes[id];
            assert_eq!(a.fields, b.fields, "fields mismatch for {id}");
            assert_eq!(
                a.translations, b.translations,
                "translations mismatch for {id}"
            );
            assert_eq!(a.appended, b.appended, "appended mismatch for {id}");
            assert_eq!(a.payload, b.payload, "payload mismatch for {id}");
            assert_eq!(
                (a.layer, a.deleted, a.last_hlc, a.created_hlc),
                (b.layer, b.deleted, b.last_hlc, b.created_hlc)
            );
        }
        assert_eq!(first.doc_meta, other.doc_meta);
        assert_eq!(peers[0].canonical_hash(), p.canonical_hash());
    }
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    pred()
}

#[test]
fn concurrent_translate_vs_recolor_both_survive() {
    let mut a = CollabDocState::new(PeerId(1));
    let mut b = CollabDocState::new(PeerId(2));
    let ins = a.local_insert(node_payload("red"), 0);
    let id = ins.stroke_id().unwrap();
    b.apply_op(&ins);

    let mv = a.local_translate(id, 42.5, -18.0);
    let recolor = b.local_update(id, node_payload("blue"), 0);

    let out_a = a.apply_op(&recolor);
    let out_b = b.apply_op(&mv);

    assert!(matches!(out_b, ApplyOutcome::Translate { id: i, dx, dy }
        if i == id && (dx - 42.5).abs() < 1e-9 && (dy + 18.0).abs() < 1e-9));
    assert!(matches!(out_a, ApplyOutcome::Update { translation, .. }
        if (translation[0] - 42.5).abs() < 1e-9 && (translation[1] + 18.0).abs() < 1e-9));

    assert_identical(&[&a, &b]);
    let rec = a.get_stroke(&id).unwrap();
    let v: Value = serde_json::from_slice(&rec.payload).unwrap();
    assert_eq!(v["diagramnode"]["style"]["stroke_color"], "blue");
    assert_eq!(rec.total_translation(), [42.5, -18.0]);
}

#[test]
fn concurrent_append_while_deleted_and_restored_converges() {
    let mut author = CollabDocState::new(PeerId(1));
    let mut deleter = CollabDocState::new(PeerId(2));

    let ins = author.local_insert(brush_payload(), 0);
    let id = ins.stroke_id().unwrap();
    deleter.apply_op(&ins);

    let app1 = author.local_append_points(id, 0, vec![line(1.0, 1.0), line(2.0, 2.0)]);
    let del = deleter.local_delete(id);
    let app2 = author.local_append_points(id, 2, vec![line(3.0, 3.0)]);

    // Order 1: deleter receives appends after delete (must stay deleted).
    assert_eq!(deleter.apply_op(&app1), ApplyOutcome::Ignored);
    assert_eq!(deleter.apply_op(&app2), ApplyOutcome::Ignored);
    assert!(deleter.get_stroke(&id).unwrap().deleted);

    // Order 2: author receives delete after appends.
    assert_eq!(author.apply_op(&del), ApplyOutcome::Delete { id });
    assert_identical(&[&author, &deleter]);

    // Restore revives the stroke with all appended segments intact.
    let res = deleter.local_restore(id, brush_payload(), 0);
    let out = author.apply_op(&res);
    assert!(matches!(out, ApplyOutcome::Insert { appended, .. } if appended.len() == 3));
    assert_identical(&[&author, &deleter]);
    assert_eq!(author.get_stroke(&id).unwrap().ordered_segments().len(), 3);
}

#[test]
fn late_joiner_mid_stroke_converges_to_full_path() {
    let mut author = CollabDocState::new(PeerId(1));
    let ins = author.local_insert(brush_payload(), 0);
    let id = ins.stroke_id().unwrap();

    for i in 0..100u32 {
        author.local_append_points(id, i, vec![line(f64::from(i), f64::from(i) * 2.0)]);
    }

    // Late joiner joins mid-stroke via snapshot.
    let snap = author.export_snapshot();
    assert!(check_snapshot(&snap).is_ok());
    let mut joiner = CollabDocState::new(PeerId(2));
    joiner.merge_snapshot(&snap);
    assert_eq!(
        joiner.get_stroke(&id).unwrap().ordered_segments().len(),
        100
    );

    // Author streams the remaining 100 segments.
    for i in 100..200u32 {
        let op = author.local_append_points(id, i, vec![line(f64::from(i), f64::from(i) * 2.0)]);
        let out = joiner.apply_op(&op);
        assert!(matches!(out, ApplyOutcome::AppendPoints { from_index, .. } if from_index == i));
    }

    assert_identical(&[&author, &joiner]);
    assert_eq!(
        joiner.get_stroke(&id).unwrap().ordered_segments().len(),
        200
    );
}

#[test]
fn randomized_typed_ops_convergence_reorder_duplicate_partition_snapshot() {
    let iters: usize = std::env::var("COLLAB_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(200);

    let mut rng = Pcg64Mcg::seed_from_u64(0xC011_AB03_2026);
    let colors = ["red", "blue", "green", "orange", "purple"];

    for iter in 0..iters {
        let n_peers = rng.random_range(2..=5);
        let mut peers: Vec<CollabDocState> = (1..=n_peers as u64)
            .map(|p| CollabDocState::new(PeerId(p)))
            .collect();
        let mut ids: Vec<(CollabStrokeId, usize)> = Vec::new();
        let mut next_seg_idx: std::collections::HashMap<CollabStrokeId, u32> =
            std::collections::HashMap::new();
        let mut op_pool: Vec<CollabOp> = Vec::new();

        // Seed 2-4 strokes.
        let initial = rng.random_range(2..=4);
        for _ in 0..initial {
            let p = rng.random_range(0..n_peers);
            let op = if rng.random_bool(0.5) {
                peers[p].local_insert(brush_payload(), 0)
            } else {
                peers[p].local_insert(node_payload(colors[0]), 0)
            };
            let id = op.stroke_id().unwrap();
            ids.push((id, p));
            next_seg_idx.insert(id, 0);
            op_pool.push(op);
        }

        // Generate 15-30 mixed typed ops.
        let n_ops = rng.random_range(15..=30);
        for _ in 0..n_ops {
            let p = rng.random_range(0..n_peers);
            let &(id, owner) = &ids[rng.random_range(0..ids.len())];
            let kind = rng.random_range(0..6);
            let op = match kind {
                0 => {
                    let dx = f64::from(rng.random_range(-50..=50));
                    let dy = f64::from(rng.random_range(-50..=50));
                    peers[p].local_translate(id, dx, dy)
                }
                1 => {
                    // Append by the stroke owner.
                    let idx = next_seg_idx.entry(id).or_insert(0);
                    let count = rng.random_range(1..=4);
                    let segs: Vec<WireSegment> = (0..count)
                        .map(|k| line(f64::from(*idx + k), f64::from(k)))
                        .collect();
                    let from = *idx;
                    *idx += count;
                    peers[owner].local_append_points(id, from, segs)
                }
                2 => {
                    let c = colors[rng.random_range(0..colors.len())];
                    peers[p].local_update(id, node_payload(c), rng.random_range(0..3))
                }
                3 => peers[p].local_delete(id),
                4 => {
                    let c = colors[rng.random_range(0..colors.len())];
                    peers[p].local_restore(id, node_payload(c), 0)
                }
                _ => {
                    let op = peers[p].local_insert(brush_payload(), 0);
                    let new_id = op.stroke_id().unwrap();
                    ids.push((new_id, p));
                    next_seg_idx.insert(new_id, 0);
                    op
                }
            };
            op_pool.push(op);
        }

        // Deliver a shuffled + duplicated subset (simulating drops/reorders/partitions).
        for peer in &mut peers {
            let mut order: Vec<usize> = (0..op_pool.len()).collect();
            for i in (1..order.len()).rev() {
                let j = rng.random_range(0..=i);
                order.swap(i, j);
            }
            for &idx in &order {
                if rng.random_bool(0.75) {
                    peer.apply_op(&op_pool[idx]);
                    if rng.random_bool(0.25) {
                        peer.apply_op(&op_pool[idx]);
                    }
                }
            }
        }

        // Heal partition via pairwise snapshot exchange or remaining op delivery.
        if iter % 2 == 0 {
            for i in 0..n_peers {
                let snap = peers[i].export_snapshot();
                for j in 0..n_peers {
                    if i != j {
                        peers[j].merge_snapshot(&snap);
                    }
                }
            }
        } else {
            for peer in &mut peers {
                for op in &op_pool {
                    peer.apply_op(op);
                }
            }
        }

        let refs: Vec<&CollabDocState> = peers.iter().collect();
        assert_identical(&refs);
    }
}

#[test]
fn hostile_ops_are_rejected_for_every_new_op() {
    let mut host = CollabDocState::new(PeerId(1));
    let guest = PeerId(2);
    let other = PeerId(3);
    let now = current_time_ms();
    let owned_id = CollabStrokeId::new(guest, 1);
    let foreign_id = CollabStrokeId::new(other, 1);

    // Seed one owned stroke and one foreign stroke on host.
    let ins_owned = CollabOp::Insert {
        id: owned_id,
        payload: brush_payload(),
        layer: 0,
        hlc: Hlc::new(now, 1, guest),
    };
    let ins_foreign = CollabOp::Insert {
        id: foreign_id,
        payload: brush_payload(),
        layer: 0,
        hlc: Hlc::new(now, 1, other),
    };
    assert!(
        admit_ops(&mut host, vec![ins_owned], Some(guest))
            .violation
            .is_none()
    );
    assert!(
        admit_ops(&mut host, vec![ins_foreign], Some(other))
            .violation
            .is_none()
    );

    let mut counter = 10u32;
    let mut next_hlc = |peer: PeerId| {
        counter += 1;
        Hlc::new(now, counter, peer)
    };

    let hostile_ops = vec![
        // Translate: NaN, Inf, huge offset, wrong author.
        CollabOp::Translate {
            id: owned_id,
            dx: f64::NAN,
            dy: 0.0,
            hlc: next_hlc(guest),
        },
        CollabOp::Translate {
            id: owned_id,
            dx: 0.0,
            dy: f64::INFINITY,
            hlc: next_hlc(guest),
        },
        CollabOp::Translate {
            id: owned_id,
            dx: MAX_TRANSLATE_OFFSET + 1.0,
            dy: 0.0,
            hlc: next_hlc(guest),
        },
        CollabOp::Translate {
            id: owned_id,
            dx: 1.0,
            dy: 1.0,
            hlc: next_hlc(other),
        },
        // AppendPoints: NaN coord, huge coord, invalid pressure, too many points in one op,
        // id not owned, wrong author, exceeding total stroke point cap.
        CollabOp::AppendPoints {
            id: owned_id,
            from_index: 0,
            segments: vec![line(f64::NAN, 1.0)],
            ephemeral: false,
            hlc: next_hlc(guest),
        },
        CollabOp::AppendPoints {
            id: owned_id,
            from_index: 0,
            segments: vec![WireSegment::QuadBezTo {
                cp: [MAX_COORD + 10.0, 0.0],
                end: el(0.0, 0.0),
            }],
            ephemeral: false,
            hlc: next_hlc(guest),
        },
        CollabOp::AppendPoints {
            id: owned_id,
            from_index: 0,
            segments: vec![WireSegment::LineTo {
                end: WireElement {
                    x: 1.0,
                    y: 2.0,
                    pressure: 1.5,
                },
            }],
            ephemeral: false,
            hlc: next_hlc(guest),
        },
        CollabOp::AppendPoints {
            id: owned_id,
            from_index: 0,
            segments: vec![line(1.0, 1.0); MAX_POINTS_PER_OP + 1],
            ephemeral: false,
            hlc: next_hlc(guest),
        },
        CollabOp::AppendPoints {
            id: owned_id,
            from_index: MAX_POINTS_PER_STROKE as u32,
            segments: vec![line(1.0, 1.0)],
            ephemeral: false,
            hlc: next_hlc(guest),
        },
        CollabOp::AppendPoints {
            id: foreign_id,
            from_index: 0,
            segments: vec![line(1.0, 1.0)],
            ephemeral: false,
            hlc: next_hlc(guest),
        },
        // LaserStart: NaN coord, bad width, foreign id.
        CollabOp::LaserStart {
            id: CollabStrokeId::new(guest, 99),
            start: el(f64::NAN, 0.0),
            color: [255, 0, 0, 255],
            width: 6.0,
            hlc: next_hlc(guest),
        },
        CollabOp::LaserStart {
            id: CollabStrokeId::new(guest, 100),
            start: el(1.0, 1.0),
            color: [255, 0, 0, 255],
            width: MAX_LASER_WIDTH + 1.0,
            hlc: next_hlc(guest),
        },
        CollabOp::LaserStart {
            id: CollabStrokeId::new(other, 101),
            start: el(1.0, 1.0),
            color: [255, 0, 0, 255],
            width: 6.0,
            hlc: next_hlc(guest),
        },
    ];

    let hash_before = host.canonical_hash();
    for bad in hostile_ops {
        let admitted = admit_ops(&mut host, vec![bad.clone()], Some(guest));
        assert!(
            admitted.violation.is_some() && admitted.ops.is_empty(),
            "hostile op was not rejected: {bad:?}"
        );
    }
    assert_eq!(host.canonical_hash(), hash_before);

    // Snapshot with NaN translation or too many translations is rejected.
    let mut bad_snap = host.export_snapshot();
    bad_snap
        .strokes
        .get_mut(&owned_id)
        .unwrap()
        .translations
        .insert(Hlc::new(now, 500, guest), [f64::NAN, 0.0]);
    assert!(check_snapshot(&bad_snap).is_err());

    let mut huge_snap = host.export_snapshot();
    let rec = huge_snap.strokes.get_mut(&owned_id).unwrap();
    for i in 0..=MAX_TRANSLATIONS_PER_STROKE as u32 {
        rec.translations.insert(Hlc::new(now, i, guest), [1.0, 0.0]);
    }
    assert!(check_snapshot(&huge_snap).is_err());
}

#[test]
fn tcp_loopback_host_and_two_guests_drawing_and_moving_concurrently() {
    let mut host_state = CollabDocState::new(PeerId(1));
    let seed = host_state.local_insert(node_payload("red"), 0);
    let node_id = seed.stroke_id().unwrap();

    let (host, share_code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            peer_name: "Host".to_string(),
            ..Default::default()
        },
        host_state,
    )
    .unwrap();

    let guest1 = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Drawer".to_string(),
            peer_id: Some(PeerId(2)),
            ..Default::default()
        },
    )
    .unwrap();
    let guest2 = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Mover".to_string(),
            peer_id: Some(PeerId(3)),
            ..Default::default()
        },
    )
    .unwrap();

    // Guest 1 draws a stroke with streamed AppendPoints; Guest 2 translates the shared node;
    // Host recolors the shared node — all concurrently over encrypted TCP.
    let ins_brush = guest1.with_doc_state(|s| s.local_insert(brush_payload(), 0));
    let brush_id = ins_brush.stroke_id().unwrap();
    guest1.send_local_ops(vec![ins_brush]).unwrap();

    for batch in 0..10u32 {
        let from = batch * 20;
        let segs: Vec<WireSegment> = (0..20u32)
            .map(|k| line(f64::from(from + k), f64::from(batch)))
            .collect();
        let app = guest1.with_doc_state(|s| s.local_append_points(brush_id, from, segs));
        guest1.send_local_ops(vec![app]).unwrap();

        let mv = guest2.with_doc_state(|s| s.local_translate(node_id, 3.0, -2.0));
        guest2.send_local_ops(vec![mv]).unwrap();
    }

    let recolor = host.with_doc_state(|s| s.local_update(node_id, node_payload("green"), 0));
    host.send_local_ops(vec![recolor]).unwrap();

    let converged = wait_until(Duration::from_secs(5), || {
        let h = host.doc_state().canonical_hash();
        let g1 = guest1.doc_state().canonical_hash();
        let g2 = guest2.doc_state().canonical_hash();
        h == g1
            && g1 == g2
            && host
                .doc_state()
                .get_stroke(&brush_id)
                .is_some_and(|r| r.ordered_segments().len() == 200)
            && host
                .doc_state()
                .get_stroke(&node_id)
                .is_some_and(|r| r.translations.len() == 10)
    });
    assert!(converged, "host and 2 guests failed to converge over TCP");

    let final_node = guest1.doc_state().get_stroke(&node_id).unwrap().clone();
    assert_eq!(final_node.total_translation(), [30.0, -20.0]);
    let v: Value = serde_json::from_slice(&final_node.payload).unwrap();
    assert_eq!(v["diagramnode"]["style"]["stroke_color"], "green");

    guest2.stop();
    guest1.stop();
    host.stop();
}

#[test]
fn per_op_apply_is_independent_of_doc_size_and_5000_point_stroke_streams_bounded() {
    // 1. Compare Translate and AppendPoints apply cost in a 10-stroke doc vs a 5,000-stroke doc.
    let mut small = CollabDocState::new(PeerId(1));
    let mut large = CollabDocState::new(PeerId(1));
    let mut target_small = CollabStrokeId::new(PeerId(2), 1);
    let mut target_large = CollabStrokeId::new(PeerId(2), 1);

    let now = current_time_ms();
    for i in 1..=10u64 {
        let id = CollabStrokeId::new(PeerId(2), i);
        let op = CollabOp::Insert {
            id,
            payload: brush_payload(),
            layer: 0,
            hlc: Hlc::new(now, i as u32, PeerId(2)),
        };
        small.apply_op(&op);
        target_small = id;
    }
    for i in 1..=5_000u64 {
        let id = CollabStrokeId::new(PeerId(2), i);
        let op = CollabOp::Insert {
            id,
            payload: brush_payload(),
            layer: 0,
            hlc: Hlc::new(now, i as u32, PeerId(2)),
        };
        large.apply_op(&op);
        target_large = id;
    }

    let ops_count = 500u32;
    let t_small_start = Instant::now();
    for k in 0..ops_count {
        let op = CollabOp::Translate {
            id: target_small,
            dx: 1.0,
            dy: 0.5,
            hlc: Hlc::new(now + 1, k, PeerId(2)),
        };
        assert!(matches!(
            small.apply_op(&op),
            ApplyOutcome::Translate { .. }
        ));
    }
    let small_elapsed = t_small_start.elapsed();

    let t_large_start = Instant::now();
    for k in 0..ops_count {
        let op = CollabOp::Translate {
            id: target_large,
            dx: 1.0,
            dy: 0.5,
            hlc: Hlc::new(now + 1, k, PeerId(2)),
        };
        assert!(matches!(
            large.apply_op(&op),
            ApplyOutcome::Translate { .. }
        ));
    }
    let large_elapsed = t_large_start.elapsed();

    // 500 translates in a 5,000-stroke doc must finish well under 50 ms total (< 100 us/op),
    // proving O(log N) / O(1) cost rather than O(N) document diffing.
    assert!(
        large_elapsed < Duration::from_millis(50),
        "500 translates in 5,000-stroke doc took {large_elapsed:?} (small: {small_elapsed:?})"
    );

    // 2. Stream a 5,000-point brush stroke in bounded per-frame chunks and verify frame sizes.
    let mut sender = CollabDocState::new(PeerId(1));
    let mut receiver = CollabDocState::new(PeerId(2));
    let ins = sender.local_insert(brush_payload(), 0);
    let sid = ins.stroke_id().unwrap();
    receiver.apply_op(&ins);

    let chunk_size = 50usize;
    let mut max_frame_bytes = 0usize;
    let mut total_bytes = 0usize;
    for chunk_start in (0..5_000usize).step_by(chunk_size) {
        let segs: Vec<WireSegment> = (chunk_start..chunk_start + chunk_size)
            .map(|i| line(i as f64 * 0.5, (i as f64).sin() * 20.0))
            .collect();
        let op = sender.local_append_points(sid, chunk_start as u32, segs);
        let mut buf = Cursor::new(Vec::new());
        write_frame(&mut buf, &WireMessage::Ops(vec![op.clone()])).unwrap();
        let frame_len = buf.into_inner().len();
        max_frame_bytes = max_frame_bytes.max(frame_len);
        total_bytes += frame_len;

        let out = receiver.apply_op(&op);
        assert!(matches!(out, ApplyOutcome::AppendPoints { .. }));
    }

    assert!(
        max_frame_bytes < 4096,
        "per-message frame size should stay tiny and bounded, got {max_frame_bytes} bytes"
    );
    assert!(
        total_bytes < 256 * 1024,
        "total streamed bytes for 5,000 points should be linear, got {total_bytes} bytes"
    );
    assert_eq!(
        receiver.get_stroke(&sid).unwrap().ordered_segments().len(),
        5_000
    );
    assert_identical(&[&sender, &receiver]);
}
