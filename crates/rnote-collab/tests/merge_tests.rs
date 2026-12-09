use rand::RngExt;
use rand::SeedableRng;
use rand_pcg::Pcg64Mcg;
use rnote_collab::{
    ApplyOutcome, CollabDocState, CollabOp, CollabStrokeId, Hlc, HostConfig, JoinConfig,
    LocalUndoTracker, P2pSession, PeerId,
};
use serde_json::{Value, json};
use std::thread;
use std::time::{Duration, Instant};

fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}

fn view(s: &CollabDocState, id: CollabStrokeId) -> Value {
    serde_json::from_slice(&s.get_stroke(&id).unwrap().payload).unwrap()
}

fn deliver(to: &mut CollabDocState, ops: &[CollabOp]) {
    for op in ops {
        to.apply_op(op);
    }
}

fn assert_identical(peers: &[&CollabDocState]) {
    let first = peers[0].export_snapshot();
    for p in &peers[1..] {
        let other = p.export_snapshot();
        assert_eq!(first.strokes.len(), other.strokes.len());
        for (id, a) in &first.strokes {
            let b = &other.strokes[id];
            assert_eq!(a.fields, b.fields, "registers of {id}");
            assert_eq!(a.payload, b.payload, "payload of {id}");
            assert_eq!(
                (a.layer, a.deleted, a.last_hlc, a.created_hlc),
                (b.layer, b.deleted, b.last_hlc, b.created_hlc)
            );
        }
        assert_eq!(first.doc_meta, other.doc_meta);
        assert_eq!(peers[0].canonical_hash(), p.canonical_hash());
    }
}

fn node() -> Value {
    json!({"DiagramNode": {"bounds": {"mins": [0.0, 0.0], "maxs": [100.0, 50.0]},
        "label": "Step", "style": {"fill": "red", "width": 2}, "z_index": 0}})
}

fn connector() -> Value {
    json!({"DiagramConnector": {"start": {"Free": [0.0, 0.0]}, "end": {"Free": [10.0, 0.0]},
        "label": "", "label_start": "", "label_end": "", "waypoints": [], "stroke_width": 2.0}})
}

/// Two peers share one stroke created by peer 1.
fn pair(payload: &Value) -> (CollabDocState, CollabDocState, CollabStrokeId) {
    let mut a = CollabDocState::new(PeerId(1));
    let mut b = CollabDocState::new(PeerId(2));
    let ins = a.local_insert(bytes(payload), 0);
    b.apply_op(&ins);
    (a, b, ins.stroke_id().unwrap())
}

fn edit(s: &mut CollabDocState, id: CollabStrokeId, f: impl FnOnce(&mut Value)) -> CollabOp {
    let (payload, layer) = s.get_stroke(&id).unwrap().data();
    let mut v: Value = serde_json::from_slice(&payload).unwrap();
    f(&mut v);
    s.local_update(id, bytes(&v), layer)
}

#[test]
fn move_vs_recolour_both_survive() {
    let (mut a, mut b, id) = pair(&node());
    let mv = edit(&mut a, id, |v| {
        v["DiagramNode"]["bounds"] = json!({"mins": [5.0, 5.0], "maxs": [105.0, 55.0]})
    });
    let col = edit(&mut b, id, |v| {
        v["DiagramNode"]["style"]["fill"] = json!("blue")
    });
    deliver(&mut a, &[col]);
    deliver(&mut b, &[mv]);
    assert_identical(&[&a, &b]);
    let v = view(&a, id);
    assert_eq!(v["DiagramNode"]["style"]["fill"], "blue");
    assert_eq!(v["DiagramNode"]["bounds"]["mins"], json!([5.0, 5.0]));
    assert_eq!(v["DiagramNode"]["style"]["width"], 2);
}

#[test]
fn label_start_vs_label_end_both_survive() {
    let (mut a, mut b, id) = pair(&connector());
    let o1 = edit(&mut a, id, |v| {
        v["DiagramConnector"]["label_start"] = json!("1..*")
    });
    let o2 = edit(&mut b, id, |v| {
        v["DiagramConnector"]["label_end"] = json!("0..1")
    });
    deliver(&mut a, &[o2]);
    deliver(&mut b, &[o1]);
    assert_identical(&[&a, &b]);
    let c = &view(&a, id)["DiagramConnector"];
    assert_eq!(
        (&c["label_start"], &c["label_end"]),
        (&json!("1..*"), &json!("0..1"))
    );
}

#[test]
fn two_handles_dragged_concurrently_keep_both() {
    let (mut a, mut b, id) = pair(&connector());
    let o1 = edit(&mut a, id, |v| {
        v["DiagramConnector"]["start"] = json!({"Free": [-5.0, 1.0]})
    });
    let o2 = edit(&mut b, id, |v| {
        v["DiagramConnector"]["end"] = json!({"Free": [50.0, 9.0]})
    });
    deliver(&mut a, &[o2]);
    deliver(&mut b, &[o1]);
    assert_identical(&[&a, &b]);
    let c = &view(&a, id)["DiagramConnector"];
    assert_eq!(c["start"], json!({"Free": [-5.0, 1.0]}));
    assert_eq!(c["end"], json!({"Free": [50.0, 9.0]}));
}

#[test]
fn same_field_conflict_converges_to_later_stamp() {
    let (mut a, mut b, id) = pair(&node());
    let o1 = edit(&mut a, id, |v| v["DiagramNode"]["label"] = json!("from A"));
    let o2 = edit(&mut b, id, |v| v["DiagramNode"]["label"] = json!("from B"));
    let winner = if o1.hlc() > o2.hlc() {
        "from A"
    } else {
        "from B"
    };
    deliver(&mut a, &[o2.clone(), o2]);
    deliver(&mut b, &[o1.clone(), o1]);
    assert_identical(&[&a, &b]);
    assert_eq!(view(&a, id)["DiagramNode"]["label"], winner);
}

#[test]
fn delete_beats_concurrent_edit_and_edit_stays_hidden() {
    let (mut a, mut b, id) = pair(&node());
    let del = a.local_delete(id);
    let upd = edit(&mut b, id, |v| v["DiagramNode"]["label"] = json!("late"));
    let out = a.apply_op(&upd);
    assert!(out.is_ignored(), "edit to a deleted stroke is hidden");
    assert_eq!(b.apply_op(&del), ApplyOutcome::Delete { id });
    assert_identical(&[&a, &b]);
    assert_eq!(a.live_stroke_count(), 0);

    let restore = a.local_restore(id, bytes(&node()), 0);
    b.apply_op(&restore);
    assert_identical(&[&a, &b]);
    assert_eq!(view(&a, id)["DiagramNode"]["label"], "late");
}

#[test]
fn edit_after_delete_does_not_resurrect_in_either_order() {
    let (mut a, mut b, id) = pair(&node());
    let del = a.local_delete(id);
    b.apply_op(&del);
    let upd = edit(&mut b, id, |v| v["DiagramNode"]["label"] = json!("x"));
    assert!(upd.hlc() > del.hlc());
    a.apply_op(&upd);
    assert_identical(&[&a, &b]);
    assert_eq!(a.live_stroke_count(), 0);
}

#[test]
fn undo_reverts_only_own_fields_and_redo_reapplies() {
    let (mut a, mut b, id) = pair(&node());
    let mut undo = LocalUndoTracker::new();
    let old = a.get_stroke(&id).unwrap().payload.clone();
    let o1 = edit(&mut a, id, |v| {
        v["DiagramNode"]["bounds"]["mins"] = json!([9.0, 9.0])
    });
    let new = a.get_stroke(&id).unwrap().payload.clone();
    undo.record_update(id, old, 0, new, 0);
    let o2 = edit(&mut b, id, |v| {
        v["DiagramNode"]["style"]["fill"] = json!("green")
    });
    deliver(&mut a, &[o2.clone()]);
    deliver(&mut b, &[o1]);

    let u = undo.undo(&mut a).unwrap();
    b.apply_op(&u);
    assert_identical(&[&a, &b]);
    let v = view(&a, id);
    assert_eq!(v["DiagramNode"]["bounds"]["mins"], json!([0.0, 0.0]));
    assert_eq!(
        v["DiagramNode"]["style"]["fill"], "green",
        "remote edit survives undo"
    );

    let r = undo.redo(&mut a).unwrap();
    b.apply_op(&r);
    assert_identical(&[&a, &b]);
    assert_eq!(
        view(&b, id)["DiagramNode"]["bounds"]["mins"],
        json!([9.0, 9.0])
    );
}

#[test]
fn undo_of_delete_restores_and_converges_with_concurrent_edit() {
    let (mut a, mut b, id) = pair(&node());
    let payload = a.get_stroke(&id).unwrap().payload.clone();
    let del = a.local_delete(id);
    let upd = edit(&mut b, id, |v| v["DiagramNode"]["z_index"] = json!(7));
    let mut undo = LocalUndoTracker::new();
    undo.record_delete(id, payload, 0);
    deliver(&mut a, &[upd]);
    let restore = undo.undo(&mut a).unwrap();
    deliver(&mut b, &[del, restore]);
    assert_identical(&[&a, &b]);
    assert_eq!(view(&a, id)["DiagramNode"]["z_index"], 7);
}

#[test]
fn late_joiner_snapshot_carries_registers() {
    let (mut a, mut b, id) = pair(&node());
    let o1 = edit(&mut a, id, |v| v["DiagramNode"]["label"] = json!("A"));
    let o2 = edit(&mut b, id, |v| {
        v["DiagramNode"]["style"]["fill"] = json!("blue")
    });
    deliver(&mut a, &[o2]);
    deliver(&mut b, &[o1]);

    let mut late = CollabDocState::new(PeerId(9));
    let delta = late.merge_snapshot(&a.export_snapshot());
    assert!(matches!(delta[0], CollabOp::Insert { .. }));
    assert_identical(&[&a, &late]);

    let o3 = edit(&mut late, id, |v| v["DiagramNode"]["z_index"] = json!(3));
    deliver(&mut a, &[o3.clone()]);
    deliver(&mut b, &[o3]);
    assert_identical(&[&a, &b, &late]);
}

#[test]
fn snapshot_roundtrip_through_json_keeps_state() {
    let (mut a, _b, id) = pair(&connector());
    edit(&mut a, id, |v| {
        v["DiagramConnector"]["waypoints"] = json!([[1.0, 2.0]])
    });
    a.local_delete(id);
    let wire = serde_json::to_vec(&a.export_snapshot()).unwrap();
    let mut c = CollabDocState::new(PeerId(3));
    c.merge_snapshot(&serde_json::from_slice(&wire).unwrap());
    assert_identical(&[&a, &c]);
}

#[test]
fn reconnect_after_partition_converges_via_snapshots() {
    let (mut a, mut b, id) = pair(&connector());
    edit(&mut a, id, |v| {
        v["DiagramConnector"]["label_start"] = json!("a1")
    });
    edit(&mut a, id, |v| {
        v["DiagramConnector"]["waypoints"] = json!([[3.0, 3.0]])
    });
    a.local_insert(bytes(&node()), 1);
    edit(&mut b, id, |v| {
        v["DiagramConnector"]["label_end"] = json!("b1")
    });
    edit(&mut b, id, |v| {
        v["DiagramConnector"]["stroke_width"] = json!(4.0)
    });
    let (sa, sb) = (a.export_snapshot(), b.export_snapshot());
    a.merge_snapshot(&sb);
    b.merge_snapshot(&sa);
    assert_identical(&[&a, &b]);
    let c = &view(&a, id)["DiagramConnector"];
    assert_eq!(
        (&c["label_start"], &c["label_end"]),
        (&json!("a1"), &json!("b1"))
    );
    assert_eq!(c["stroke_width"], 4.0);
    assert_eq!(a.live_stroke_count(), 2);
}

#[test]
fn delta_since_vector_clock_catches_up_a_stale_peer() {
    let (mut a, mut b, id) = pair(&node());
    let stale_clock = b.vector_clock().clone();
    edit(&mut a, id, |v| v["DiagramNode"]["label"] = json!("new"));
    a.local_insert(bytes(&node()), 0);
    let delta = a.compute_delta_since(&stale_clock);
    deliver(&mut b, &delta);
    assert_identical(&[&a, &b]);
}

#[test]
fn linear_history_replays_to_identical_state() {
    let (mut a, mut b, id) = pair(&node());
    let o = edit(&mut b, id, |v| v["DiagramNode"]["label"] = json!("b"));
    edit(&mut a, id, |v| v["DiagramNode"]["z_index"] = json!(2));
    a.apply_op(&o);
    let dead = a.local_insert(bytes(&node()), 0);
    a.local_delete(dead.stroke_id().unwrap());
    let mut replay = CollabDocState::new(PeerId(7));
    deliver(&mut replay, &a.linear_history());
    assert_identical(&[&a, &replay]);
}

#[test]
fn non_json_payload_is_one_opaque_field() {
    let mut a = CollabDocState::new(PeerId(1));
    let mut b = CollabDocState::new(PeerId(2));
    let ins = a.local_insert(b"\xff\x00raw".to_vec(), 2);
    b.apply_op(&ins);
    let id = ins.stroke_id().unwrap();
    let up = b.local_update(id, b"other".to_vec(), 2);
    a.apply_op(&up);
    assert_eq!(a.get_stroke(&id).unwrap().payload, b"other");
    assert_identical(&[&a, &b]);
}

// ---------------------------------------------------------------------------
// Property-style randomized convergence
// ---------------------------------------------------------------------------

fn iterations() -> u64 {
    std::env::var("COLLAB_FUZZ_ITERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(150)
}

struct Net {
    peers: Vec<CollabDocState>,
    inflight: Vec<(usize, CollabOp)>,
    log: Vec<CollabOp>,
    partition: Option<Vec<usize>>,
    ids: Vec<CollabStrokeId>,
}

impl Net {
    fn new(n: usize) -> Self {
        Self {
            peers: (0..n)
                .map(|i| CollabDocState::new(PeerId(i as u64 + 1)))
                .collect(),
            inflight: Vec::new(),
            log: Vec::new(),
            partition: None,
            ids: Vec::new(),
        }
    }

    fn broadcast(&mut self, from: usize, op: CollabOp) {
        for to in 0..self.peers.len() {
            if to != from {
                self.inflight.push((to, op.clone()));
            }
        }
        self.log.push(op);
    }

    fn blocked(&self, from: usize, to: usize) -> bool {
        self.partition
            .as_ref()
            .is_some_and(|g| g.contains(&from) != g.contains(&to))
    }

    fn author(op: &CollabOp) -> usize {
        op.hlc().peer_id.0 as usize - 1
    }

    fn deliver_random(&mut self, rng: &mut Pcg64Mcg) {
        if self.inflight.is_empty() {
            return;
        }
        let i = rng.random_range(0..self.inflight.len());
        let (to, op) = self.inflight[i].clone();
        if self.blocked(Self::author(&op), to) {
            return;
        }
        self.peers[to].apply_op(&op);
        if rng.random_range(0..100) < 85 {
            self.inflight.swap_remove(i);
        }
    }
}

fn random_edit(rng: &mut Pcg64Mcg, v: &mut Value) {
    let root = v
        .as_object_mut()
        .unwrap()
        .entry("K")
        .or_insert_with(|| json!({}));
    match rng.random_range(0..7) {
        0 => root["pos"] = json!([rng.random_range(0..100), rng.random_range(0..100)]),
        1 => {
            let fill = ["red", "green", "blue"][rng.random_range(0..3)];
            root["style"] = json!({ "fill": fill });
        }
        2 => root["label_start"] = json!(format!("s{}", rng.random_range(0..50))),
        3 => root["label_end"] = json!(format!("e{}", rng.random_range(0..50))),
        4 => {
            root["waypoints"] = json!(
                (0..rng.random_range(0..4))
                    .map(|i| [i, i * 2])
                    .collect::<Vec<_>>()
            )
        }
        5 => root["style"] = json!(rng.random_range(0..10)),
        _ => {
            root.as_object_mut().unwrap().remove("label_start");
        }
    }
}

fn run_scenario(seed: u64) {
    let mut rng = Pcg64Mcg::seed_from_u64(seed);
    let n = rng.random_range(2..=5);
    let mut net = Net::new(n);
    let base = json!({"K": {"pos": [0, 0], "style": {"fill": "red"}, "label_start": "", "label_end": "", "waypoints": []}});
    for _ in 0..rng.random_range(1..=3) {
        let op = net.peers[0].local_insert(bytes(&base), 0);
        net.ids.push(op.stroke_id().unwrap());
        net.broadcast(0, op);
    }
    for _ in 0..rng.random_range(20..120) {
        let p = rng.random_range(0..n);
        match rng.random_range(0..100) {
            0..=44 => {
                let id = net.ids[rng.random_range(0..net.ids.len())];
                if net.peers[p].get_stroke(&id).is_none() {
                    continue;
                }
                let op = edit(&mut net.peers[p], id, |v| {
                    for _ in 0..rng.random_range(1..3) {
                        random_edit(&mut rng, v);
                    }
                });
                net.broadcast(p, op);
            }
            45..=52 => {
                let id = net.ids[rng.random_range(0..net.ids.len())];
                if net.peers[p].get_stroke(&id).is_some() {
                    let op = net.peers[p].local_delete(id);
                    net.broadcast(p, op);
                }
            }
            53..=60 => {
                let id = net.ids[rng.random_range(0..net.ids.len())];
                if let Some(rec) = net.peers[p].get_stroke(&id) {
                    let (payload, layer) = rec.data();
                    let op = net.peers[p].local_restore(id, payload, layer);
                    net.broadcast(p, op);
                }
            }
            61..=64 => {
                let op = net.peers[p].local_insert(bytes(&base), rng.random_range(0..3));
                net.ids.push(op.stroke_id().unwrap());
                net.broadcast(p, op);
            }
            65..=67 => {
                net.partition = match net.partition {
                    Some(_) => None,
                    None => Some((0..n).filter(|_| rng.random_bool(0.5)).collect()),
                }
            }
            68..=70 => {
                let q = rng.random_range(0..n);
                let snap = net.peers[q].export_snapshot();
                if !net.blocked(p, q) {
                    net.peers[p].merge_snapshot(&snap);
                }
            }
            _ => {
                for _ in 0..rng.random_range(1..6) {
                    net.deliver_random(&mut rng);
                }
            }
        }
    }
    net.partition = None;
    while !net.inflight.is_empty() {
        let (to, op) = net
            .inflight
            .swap_remove(rng.random_range(0..net.inflight.len()));
        net.peers[to].apply_op(&op);
        if rng.random_bool(0.1) {
            net.peers[to].apply_op(&op);
        }
    }
    let refs: Vec<_> = net.peers.iter().collect();
    assert_identical(&refs);

    // Replaying the whole log in a shuffled order on a fresh peer gives the same state.
    let mut fresh = CollabDocState::new(PeerId(99));
    while !net.log.is_empty() {
        let op = net.log.swap_remove(rng.random_range(0..net.log.len()));
        fresh.apply_op(&op);
    }
    assert_identical(&[&net.peers[0], &fresh]);
}

#[test]
fn randomized_convergence_any_order_duplicates_partitions() {
    for seed in 0..iterations() {
        let r = std::panic::catch_unwind(|| run_scenario(seed));
        assert!(r.is_ok(), "scenario failed for seed {seed}");
    }
}

#[test]
fn randomized_snapshot_exchange_heals_dropped_messages() {
    for seed in 0..iterations() {
        let mut rng = Pcg64Mcg::seed_from_u64(seed ^ 0xABCD);
        let n = rng.random_range(2..=5);
        let mut peers: Vec<_> = (0..n)
            .map(|i| CollabDocState::new(PeerId(i as u64 + 1)))
            .collect();
        let ins = peers[0].local_insert(bytes(&connector()), 0);
        let id = ins.stroke_id().unwrap();
        for p in &mut peers[1..] {
            p.apply_op(&ins);
        }
        for _ in 0..rng.random_range(10..60) {
            let p = rng.random_range(0..n);
            match rng.random_range(0..10) {
                0 => {
                    peers[p].local_delete(id);
                }
                1 => {
                    let (payload, layer) = peers[p].get_stroke(&id).unwrap().data();
                    peers[p].local_restore(id, payload, layer);
                }
                _ => {
                    edit(&mut peers[p], id, |v| random_edit(&mut rng, v));
                }
            }
        }
        for _ in 0..2 {
            for i in 0..n {
                for j in 0..n {
                    let snap = peers[j].export_snapshot();
                    peers[i].merge_snapshot(&snap);
                }
            }
        }
        let refs: Vec<_> = peers.iter().collect();
        assert_identical(&refs);
    }
}

#[test]
fn randomized_disjoint_fields_all_survive() {
    for seed in 0..iterations() {
        let mut rng = Pcg64Mcg::seed_from_u64(seed ^ 0x5151);
        let n = rng.random_range(2..=5);
        let mut peers: Vec<_> = (0..n)
            .map(|i| CollabDocState::new(PeerId(i as u64 + 1)))
            .collect();
        let base: Value = (0..n)
            .map(|i| (format!("f{i}"), json!(0)))
            .collect::<serde_json::Map<_, _>>()
            .into();
        let ins = peers[0].local_insert(bytes(&base), 0);
        let id = ins.stroke_id().unwrap();
        for p in &mut peers[1..] {
            p.apply_op(&ins);
        }
        let mut ops = Vec::new();
        let mut last = vec![json!(0); n];
        for step in 1..=rng.random_range(5..40) {
            let p = rng.random_range(0..n);
            last[p] = json!(step);
            let v = last[p].clone();
            ops.push((p, edit(&mut peers[p], id, |s| s[format!("f{p}")] = v)));
        }
        for i in 0..n {
            let mut theirs: Vec<_> = ops
                .iter()
                .filter(|(p, _)| *p != i)
                .map(|(_, o)| o.clone())
                .collect();
            for k in (1..theirs.len()).rev() {
                theirs.swap(k, rng.random_range(0..=k));
            }
            deliver(&mut peers[i], &theirs);
        }
        let refs: Vec<_> = peers.iter().collect();
        assert_identical(&refs);
        let v = view(&peers[0], id);
        for (p, want) in last.iter().enumerate() {
            assert_eq!(&v[format!("f{p}")], want, "seed {seed}: field f{p} lost");
        }
    }
}

// ---------------------------------------------------------------------------
// Real TCP loopback
// ---------------------------------------------------------------------------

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
fn tcp_three_peers_concurrent_field_edits_all_survive() {
    let (host, code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".into(),
            advertise_host: Some("127.0.0.1".into()),
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap();
    let join = |id| {
        P2pSession::join(
            &code,
            JoinConfig {
                peer_id: Some(PeerId(id)),
                ..Default::default()
            },
        )
        .unwrap()
    };
    let (c1, c2) = (join(2), join(3));

    let ins = host.with_doc_state(|s| s.local_insert(bytes(&connector()), 0));
    let id = ins.stroke_id().unwrap();
    host.send_local_ops(vec![ins]).unwrap();
    assert!(wait_until(Duration::from_secs(5), || {
        c1.doc_state().get_stroke(&id).is_some() && c2.doc_state().get_stroke(&id).is_some()
    }));

    let o_host =
        host.with_doc_state(|s| edit(s, id, |v| v["DiagramConnector"]["label"] = json!("mid")));
    let o_c1 =
        c1.with_doc_state(|s| edit(s, id, |v| v["DiagramConnector"]["label_start"] = json!("A")));
    let o_c2 =
        c2.with_doc_state(|s| edit(s, id, |v| v["DiagramConnector"]["label_end"] = json!("B")));
    host.send_local_ops(vec![o_host]).unwrap();
    c1.send_local_ops(vec![o_c1]).unwrap();
    c2.send_local_ops(vec![o_c2]).unwrap();

    let converged = wait_until(Duration::from_secs(5), || {
        let (h, a, b) = (host.doc_state(), c1.doc_state(), c2.doc_state());
        h.canonical_hash() == a.canonical_hash()
            && h.canonical_hash() == b.canonical_hash()
            && view(&h, id)["DiagramConnector"]["label_end"] == "B"
    });
    assert!(converged, "peers did not converge");
    let (h, a, b) = (host.doc_state(), c1.doc_state(), c2.doc_state());
    assert_identical(&[&h, &a, &b]);
    let c = &view(&h, id)["DiagramConnector"];
    assert_eq!(
        (&c["label"], &c["label_start"], &c["label_end"]),
        (&json!("mid"), &json!("A"), &json!("B"))
    );

    let late = join(4);
    assert_identical(&[&host.doc_state(), &late.doc_state()]);
    for s in [&late, &c1, &c2, &host] {
        s.stop();
    }
}

#[test]
fn guard_rejects_patches_stamped_by_someone_else_or_the_future() {
    use rnote_collab::guard::admit_ops;
    let (mut a, _b, id) = pair(&node());
    let mut forged = edit(&mut a.clone(), id, |v| {
        v["DiagramNode"]["label"] = json!("x")
    });
    let CollabOp::Update { fields, .. } = &mut forged else {
        unreachable!()
    };
    fields[0].hlc = Hlc::new(u64::MAX >> 20, 0, PeerId(1));
    let admitted = admit_ops(&mut a, vec![forged], Some(PeerId(1)));
    assert!(admitted.ops.is_empty() && admitted.violation.is_some());
}
