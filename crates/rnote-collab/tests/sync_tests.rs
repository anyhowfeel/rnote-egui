use rand::RngExt;
use rand::SeedableRng;
use rand_pcg::Pcg64Mcg;
use rnote_collab::{
    ApplyOutcome, CollabDocState, CollabError, CollabOp, CollabStrokeId, Hlc, HlcClock, HostConfig,
    JoinConfig, LocalUndoTracker, MAX_FRAME_SIZE, P2pSession, PeerId, PeerPresence, SessionEvent,
    ShareCode, VectorClock, WireElement, WireMessage, WireSegment, current_time_ms, read_frame,
    write_frame,
};
use std::io::Cursor;
use std::thread;
use std::time::{Duration, Instant};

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

fn assert_converged(peers: &[&CollabDocState]) {
    assert!(peers.len() >= 2);
    let expected_hash = peers[0].canonical_hash();
    let expected_live: Vec<_> = peers[0].live_strokes().collect();
    let expected_meta = peers[0].doc_meta();

    for (idx, peer) in peers.iter().enumerate().skip(1) {
        assert_eq!(
            peer.canonical_hash(),
            expected_hash,
            "peer {idx} canonical_hash diverged from peer 0"
        );
        let live: Vec<_> = peer.live_strokes().collect();
        assert_eq!(live, expected_live, "peer {idx} live strokes diverged");
        assert_eq!(
            peer.doc_meta(),
            expected_meta,
            "peer {idx} doc_meta diverged"
        );
    }
}

// ============================================================================
// 0. Clock & VectorClock Unit Tests
// ============================================================================

#[test]
fn test_hlc_monotonicity_and_causality() {
    let p1 = PeerId(1);
    let p2 = PeerId(2);
    let mut c1 = HlcClock::new(p1);
    let mut c2 = HlcClock::new(p2);

    // Same physical millisecond: counter must strictly advance.
    let a = c1.tick_local_at(1000);
    let b = c1.tick_local_at(1000);
    let c = c1.tick_local_at(900); // Wall clock went backwards!
    assert!(a < b);
    assert!(b < c);
    assert_eq!(c.time_ms, 1000);

    // Remote observation with future wall clock advances local clock causally.
    let future_remote = Hlc::new(5000, 7, p2);
    c1.observe_remote_at(&future_remote, 1000);
    let after_remote = c1.tick_local_at(1000);
    assert!(after_remote > future_remote);

    // Total order tie-breaking by peer_id when time_ms and counter match.
    let t1 = c1.tick_local_at(9000);
    let t2 = c2.tick_local_at(9000);
    assert_eq!(t1.time_ms, t2.time_ms);
    assert_eq!(t1.counter, t2.counter);
    assert!(t1 < t2); // PeerId(1) < PeerId(2)
}

#[test]
fn test_vector_clock_merge_and_missing_ranges() {
    let p1 = PeerId(1);
    let p2 = PeerId(2);
    let p3 = PeerId(3);

    let mut vc_a = VectorClock::new();
    vc_a.observe(p1, 10);
    vc_a.observe(p2, 4);

    let mut vc_b = VectorClock::new();
    vc_b.observe(p1, 6);
    vc_b.observe(p2, 9);
    vc_b.observe(p3, 3);

    assert!(!vc_a.dominates(&vc_b));
    assert_eq!(vc_a.missing_from(&vc_b), vec![(p1, 7, 10)]);
    assert_eq!(vc_b.missing_from(&vc_a), vec![(p2, 5, 9), (p3, 1, 3)]);

    vc_a.merge(&vc_b);
    assert!(vc_a.dominates(&vc_b));
    assert_eq!(vc_a.get(p1), 10);
    assert_eq!(vc_a.get(p2), 9);
    assert_eq!(vc_a.get(p3), 3);
}

// ============================================================================
// 1. Basic 2-Peer Insert / Update / Delete / Doc-Meta Sync
// ============================================================================

#[test]
fn test_basic_two_peer_crud_and_doc_meta() {
    let mut a = CollabDocState::new(PeerId(1));
    let mut b = CollabDocState::new(PeerId(2));

    let op_ins = a.local_insert(b"stroke-1-v1".to_vec(), 0);
    let id = op_ins.stroke_id().unwrap();
    assert_eq!(
        b.apply_op(&op_ins),
        ApplyOutcome::Insert {
            id,
            payload: b"stroke-1-v1".to_vec(),
            layer: 0,
            appended: Vec::new(),
            translation: [0.0, 0.0],
        }
    );

    let op_upd = b.local_update(id, b"stroke-1-v2".to_vec(), 3);
    assert_eq!(
        a.apply_op(&op_upd),
        ApplyOutcome::Update {
            id,
            payload: b"stroke-1-v2".to_vec(),
            layer: 3,
            appended: Vec::new(),
            translation: [0.0, 0.0],
        }
    );

    let op_meta = a.local_update_doc_meta(br#"{"bg":"grid","dpi":96}"#.to_vec());
    assert_eq!(
        b.apply_op(&op_meta),
        ApplyOutcome::UpdateDocMeta {
            payload: br#"{"bg":"grid","dpi":96}"#.to_vec()
        }
    );

    assert_converged(&[&a, &b]);
    assert_eq!(a.live_stroke_count(), 1);

    let op_del = b.local_delete(id);
    assert_eq!(a.apply_op(&op_del), ApplyOutcome::Delete { id });
    assert_converged(&[&a, &b]);
    assert_eq!(a.live_stroke_count(), 0);
}

// ============================================================================
// 2. 3+ Peer Concurrent Disjoint Edits
// ============================================================================

#[test]
fn test_three_peer_concurrent_disjoint_edits() {
    let mut p1 = CollabDocState::new(PeerId(1));
    let mut p2 = CollabDocState::new(PeerId(2));
    let mut p3 = CollabDocState::new(PeerId(3));

    let ops1: Vec<_> = (0..10)
        .map(|i| p1.local_insert(format!("p1-{i}").into_bytes(), 0))
        .collect();
    let ops2: Vec<_> = (0..10)
        .map(|i| p2.local_insert(format!("p2-{i}").into_bytes(), 1))
        .collect();
    let ops3: Vec<_> = (0..10)
        .map(|i| p3.local_insert(format!("p3-{i}").into_bytes(), 2))
        .collect();

    // Deliver in completely different orders to each peer.
    for op in ops2.iter().chain(ops3.iter()) {
        p1.apply_op(op);
    }
    for op in ops3.iter().rev().chain(ops1.iter()) {
        p2.apply_op(op);
    }
    for op in ops1.iter().rev().chain(ops2.iter().rev()) {
        p3.apply_op(op);
    }

    assert_converged(&[&p1, &p2, &p3]);
    assert_eq!(p1.live_stroke_count(), 30);
}

// ============================================================================
// 3. Concurrent Conflicting Updates Under ALL Delivery Permutations
// ============================================================================

#[test]
fn test_concurrent_conflicting_updates_all_permutations() {
    let id = CollabStrokeId::new(PeerId(1), 1);
    let op_insert = CollabOp::Insert {
        id,
        payload: b"initial".to_vec(),
        layer: 0,
        hlc: Hlc::new(1000, 0, PeerId(1)),
    };
    // Exact same wall-clock time & counter, different peer IDs!
    let op_a =
        rnote_collab::merge::full_update(id, b"from-peer-1", 1, Hlc::new(2000, 0, PeerId(1)));
    let op_b =
        rnote_collab::merge::full_update(id, b"from-peer-2", 2, Hlc::new(2000, 0, PeerId(2)));
    let op_c =
        rnote_collab::merge::full_update(id, b"from-peer-3", 3, Hlc::new(2000, 0, PeerId(3)));

    let all_ops = [&op_insert, &op_a, &op_b, &op_c];
    // Test all 24 permutations of 4 operations!
    let perms: [[usize; 4]; 24] = [
        [0, 1, 2, 3],
        [0, 1, 3, 2],
        [0, 2, 1, 3],
        [0, 2, 3, 1],
        [0, 3, 1, 2],
        [0, 3, 2, 1],
        [1, 0, 2, 3],
        [1, 0, 3, 2],
        [1, 2, 0, 3],
        [1, 2, 3, 0],
        [1, 3, 0, 2],
        [1, 3, 2, 0],
        [2, 0, 1, 3],
        [2, 0, 3, 1],
        [2, 1, 0, 3],
        [2, 1, 3, 0],
        [2, 3, 0, 1],
        [2, 3, 1, 0],
        [3, 0, 1, 2],
        [3, 0, 2, 1],
        [3, 1, 0, 2],
        [3, 1, 2, 0],
        [3, 2, 0, 1],
        [3, 2, 1, 0],
    ];

    let mut states = Vec::new();
    for (idx, perm) in perms.iter().enumerate() {
        let mut s = CollabDocState::new(PeerId(100 + idx as u64));
        for &op_idx in perm {
            s.apply_op(all_ops[op_idx]);
        }
        // PeerId(3) has highest HLC, so it MUST win in every single permutation!
        let rec = s.get_stroke(&id).unwrap();
        assert!(!rec.deleted);
        assert_eq!(rec.payload, b"from-peer-3");
        assert_eq!(rec.layer, 3);
        states.push(s);
    }

    let refs: Vec<&CollabDocState> = states.iter().collect();
    assert_converged(&refs);
}

// ============================================================================
// 4. Concurrent Update vs Delete (Both Arrival Orders, Both HLC Directions)
// ============================================================================

#[test]
fn test_concurrent_update_vs_delete_both_orders() {
    let id = CollabStrokeId::new(PeerId(1), 1);
    let ins = CollabOp::Insert {
        id,
        payload: b"v1".to_vec(),
        layer: 0,
        hlc: Hlc::new(1000, 0, PeerId(1)),
    };

    // Case 1: Delete has higher HLC -> stroke MUST end up deleted in both arrival orders.
    let upd_low = rnote_collab::merge::full_update(id, b"v2", 1, Hlc::new(2000, 0, PeerId(1)));
    let del_high = CollabOp::Delete {
        id,
        hlc: Hlc::new(2000, 0, PeerId(2)),
    };

    let mut s1 = CollabDocState::new(PeerId(10));
    let mut s2 = CollabDocState::new(PeerId(11));
    for op in [&ins, &upd_low, &del_high] {
        s1.apply_op(op);
    }
    for op in [&ins, &del_high, &upd_low] {
        s2.apply_op(op);
    }
    assert_converged(&[&s1, &s2]);
    assert!(s1.get_stroke(&id).unwrap().deleted);
    assert_eq!(s1.live_stroke_count(), 0);

    // Case 2: an edit never revives a stroke, only a later Restore does, in both arrival orders.
    let del_low = CollabOp::Delete {
        id,
        hlc: Hlc::new(2000, 0, PeerId(1)),
    };
    let upd_high =
        rnote_collab::merge::full_update(id, b"v2-winner", 5, Hlc::new(2000, 0, PeerId(2)));

    let mut s3 = CollabDocState::new(PeerId(12));
    let mut s4 = CollabDocState::new(PeerId(13));
    for op in [&ins, &del_low, &upd_high] {
        s3.apply_op(op);
    }
    for op in [&ins, &upd_high, &del_low] {
        s4.apply_op(op);
    }
    assert_converged(&[&s3, &s4]);
    assert!(s3.get_stroke(&id).unwrap().deleted);

    let restore = CollabOp::Restore {
        id,
        payload: b"stale".to_vec(),
        layer: 0,
        hlc: Hlc::new(3000, 0, PeerId(1)),
    };
    s3.apply_op(&restore);
    s4.apply_op(&restore);
    assert_converged(&[&s3, &s4]);
    let rec = s3.get_stroke(&id).unwrap();
    assert!(!rec.deleted);
    assert_eq!(rec.payload, b"v2-winner");
    assert_eq!(rec.layer, 5);
}

// ============================================================================
// 5. Concurrent Delete vs Delete (Idempotency)
// ============================================================================

#[test]
fn test_concurrent_delete_vs_delete() {
    let id = CollabStrokeId::new(PeerId(1), 1);
    let ins = CollabOp::Insert {
        id,
        payload: b"hello".to_vec(),
        layer: 0,
        hlc: Hlc::new(1000, 0, PeerId(1)),
    };
    let del_a = CollabOp::Delete {
        id,
        hlc: Hlc::new(2000, 0, PeerId(1)),
    };
    let del_b = CollabOp::Delete {
        id,
        hlc: Hlc::new(2000, 0, PeerId(2)),
    };

    let mut p1 = CollabDocState::new(PeerId(1));
    let mut p2 = CollabDocState::new(PeerId(2));

    p1.apply_op(&ins);
    assert_eq!(p1.apply_op(&del_a), ApplyOutcome::Delete { id });
    assert_eq!(p1.apply_op(&del_b), ApplyOutcome::Ignored);

    p2.apply_op(&ins);
    assert_eq!(p2.apply_op(&del_b), ApplyOutcome::Delete { id });
    assert_eq!(p2.apply_op(&del_a), ApplyOutcome::Ignored);

    assert_converged(&[&p1, &p2]);
    assert!(p1.get_stroke(&id).unwrap().deleted);
}

// ============================================================================
// 6. Out-of-Order Delivery: Update before Insert; Delete before Insert
// ============================================================================

#[test]
fn test_out_of_order_update_and_delete_before_insert() {
    let id1 = CollabStrokeId::new(PeerId(1), 1);
    let ins1 = CollabOp::Insert {
        id: id1,
        payload: b"old-insert".to_vec(),
        layer: 0,
        hlc: Hlc::new(1000, 0, PeerId(1)),
    };
    let upd1 =
        rnote_collab::merge::full_update(id1, b"newer-update", 2, Hlc::new(1500, 0, PeerId(1)));

    let mut ordered = CollabDocState::new(PeerId(10));
    ordered.apply_op(&ins1);
    ordered.apply_op(&upd1);

    let mut reversed = CollabDocState::new(PeerId(11));
    // Update arrives BEFORE Insert: creates record with Insert outcome for local engine.
    assert_eq!(
        reversed.apply_op(&upd1),
        ApplyOutcome::Insert {
            id: id1,
            payload: b"newer-update".to_vec(),
            layer: 2,
            appended: Vec::new(),
            translation: [0.0, 0.0],
        }
    );
    // Older Insert arrives later: cleanly ignored without overwriting newer payload!
    assert_eq!(reversed.apply_op(&ins1), ApplyOutcome::Ignored);

    assert_converged(&[&ordered, &reversed]);
    assert_eq!(reversed.get_stroke(&id1).unwrap().payload, b"newer-update");

    // Delete arriving BEFORE Insert must record tombstone so older Insert does NOT resurrect it.
    let id2 = CollabStrokeId::new(PeerId(1), 2);
    let ins2 = CollabOp::Insert {
        id: id2,
        payload: b"should-stay-dead".to_vec(),
        layer: 0,
        hlc: Hlc::new(2000, 0, PeerId(1)),
    };
    let del2 = CollabOp::Delete {
        id: id2,
        hlc: Hlc::new(2500, 0, PeerId(2)),
    };

    ordered.apply_op(&ins2);
    ordered.apply_op(&del2);

    assert_eq!(reversed.apply_op(&del2), ApplyOutcome::Ignored);
    assert_eq!(reversed.apply_op(&ins2), ApplyOutcome::Ignored);

    assert_converged(&[&ordered, &reversed]);
    assert!(reversed.get_stroke(&id2).unwrap().deleted);
    assert_eq!(reversed.live_stroke_count(), 1);
}

// ============================================================================
// 7. Duplicate Op Delivery (3x Idempotency)
// ============================================================================

#[test]
fn test_duplicate_op_delivery_idempotency() {
    let mut a = CollabDocState::new(PeerId(1));
    let mut b = CollabDocState::new(PeerId(2));

    let op1 = a.local_insert(b"s1".to_vec(), 0);
    let id1 = op1.stroke_id().unwrap();
    let op2 = a.local_update(id1, b"s1-v2".to_vec(), 1);
    let op3 = a.local_insert(b"s2".to_vec(), 0);
    let id2 = op3.stroke_id().unwrap();
    let op4 = a.local_delete(id2);
    let op5 = a.local_update_doc_meta(b"meta-v1".to_vec());

    let ops = [op1, op2, op3, op4, op5];
    for op in &ops {
        let first = b.apply_op(op);
        assert!(!first.is_ignored());
        // Deliver 2 more times: must be completely ignored!
        assert_eq!(b.apply_op(op), ApplyOutcome::Ignored);
        assert_eq!(b.apply_op(op), ApplyOutcome::Ignored);
    }

    assert_converged(&[&a, &b]);
}

// ============================================================================
// 8. Late Joiner Mid-Session While Others Actively Edit
// ============================================================================

#[test]
fn test_late_joiner_mid_session_convergence() {
    let mut p1 = CollabDocState::new(PeerId(1));
    let mut p2 = CollabDocState::new(PeerId(2));

    // Phase 1: P1 and P2 exchange 20 ops before P3 joins.
    let mut phase1_ops = Vec::new();
    for i in 0..10 {
        phase1_ops.push(p1.local_insert(format!("p1-{i}").into_bytes(), 0));
        phase1_ops.push(p2.local_insert(format!("p2-{i}").into_bytes(), 1));
    }
    for op in &phase1_ops {
        p1.apply_op(op);
        p2.apply_op(op);
    }

    // P3 joins from P1's snapshot while P2 is already producing concurrent Phase 2 ops.
    let snap = p1.export_snapshot();
    let mut p3 = CollabDocState::new(PeerId(3));
    let delta = p3.merge_snapshot(&snap);
    assert_eq!(delta.len(), 20);

    // Phase 2: P1, P2, P3 all edit concurrently (including deleting some Phase 1 strokes).
    let target = phase1_ops[0].stroke_id().unwrap();
    let live_ops = vec![
        p1.local_update(target, b"edited-by-p1".to_vec(), 2),
        p2.local_delete(phase1_ops[1].stroke_id().unwrap()),
        p3.local_insert(b"from-late-joiner".to_vec(), 0),
        p2.local_update_doc_meta(b"a4-lined".to_vec()),
    ];

    for op in &live_ops {
        p1.apply_op(op);
        p2.apply_op(op);
        p3.apply_op(op);
    }

    assert_converged(&[&p1, &p2, &p3]);
    assert_eq!(p3.live_stroke_count(), 20); // 20 - 1 deleted + 1 inserted
}

// ============================================================================
// 9. Network Partition & Heal (Merge Commutativity, Associativity, Idempotency)
// ============================================================================

#[test]
fn test_network_partition_and_heal() {
    let mut part_a = CollabDocState::new(PeerId(1));
    let mut part_b = CollabDocState::new(PeerId(2));

    // Shared initial state before partition.
    let shared_1 = part_a.local_insert(b"shared-1".to_vec(), 0);
    let shared_2 = part_a.local_insert(b"shared-2".to_vec(), 0);
    let s1_id = shared_1.stroke_id().unwrap();
    let s2_id = shared_2.stroke_id().unwrap();
    part_b.apply_op(&shared_1);
    part_b.apply_op(&shared_2);

    // --- PARTITION BEGINS ---
    // Partition A edits shared_1, deletes shared_2, adds 5 new strokes, updates doc meta.
    part_a.local_update(s1_id, b"part-a-edit".to_vec(), 1);
    part_a.local_delete(s2_id);
    for i in 0..5 {
        part_a.local_insert(format!("only-a-{i}").into_bytes(), 0);
    }
    part_a.local_update_doc_meta(b"meta-from-a".to_vec());

    // Partition B independently edits shared_1, updates shared_2, adds 5 new strokes, updates doc meta.
    part_b.local_update(s1_id, b"part-b-edit".to_vec(), 2);
    part_b.local_update(s2_id, b"part-b-updated-s2".to_vec(), 3);
    for i in 0..5 {
        part_b.local_insert(format!("only-b-{i}").into_bytes(), 1);
    }
    part_b.local_update_doc_meta(b"meta-from-b".to_vec());

    // --- PARTITION HEALS ---
    // Test 1: Anti-entropy via compute_delta_since
    let mut heal_delta_a = part_a.clone();
    let mut heal_delta_b = part_b.clone();
    let delta_for_b = heal_delta_a.compute_delta_since(heal_delta_b.vector_clock());
    let delta_for_a = heal_delta_b.compute_delta_since(heal_delta_a.vector_clock());
    for op in &delta_for_b {
        heal_delta_b.apply_op(op);
    }
    for op in &delta_for_a {
        heal_delta_a.apply_op(op);
    }
    assert_converged(&[&heal_delta_a, &heal_delta_b]);

    // Test 2: Full snapshot CRDT merge
    let snap_a = part_a.export_snapshot();
    let snap_b = part_b.export_snapshot();

    part_a.merge_snapshot(&snap_b);
    part_b.merge_snapshot(&snap_a);

    assert_converged(&[&part_a, &part_b, &heal_delta_a, &heal_delta_b]);

    // Zero data loss of non-conflicting strokes: all 5 from A and all 5 from B must survive!
    for i in 0..5 {
        let a_id = CollabStrokeId::new(PeerId(1), 3 + i);
        let b_id = CollabStrokeId::new(PeerId(2), 1 + i);
        assert!(!part_a.get_stroke(&a_id).unwrap().deleted);
        assert!(!part_a.get_stroke(&b_id).unwrap().deleted);
    }

    // Idempotency of merge_snapshot: merging again produces empty delta and same hash.
    let hash_before = part_a.canonical_hash();
    let second_delta = part_a.merge_snapshot(&snap_b);
    assert!(second_delta.is_empty());
    assert_eq!(part_a.canonical_hash(), hash_before);
}

// ============================================================================
// 10. Per-Peer Undo / Redo Across Peers
// ============================================================================

#[test]
fn test_per_peer_undo_and_redo_with_resurrection() {
    let mut a = CollabDocState::new(PeerId(1));
    let mut b = CollabDocState::new(PeerId(2));
    let mut undo_a = LocalUndoTracker::new();

    // Peer A inserts stroke A1.
    let op_a1 = a.local_insert(b"stroke-A1".to_vec(), 0);
    let a1_id = op_a1.stroke_id().unwrap();
    undo_a.record_insert(a1_id, b"stroke-A1".to_vec(), 0);
    b.apply_op(&op_a1);

    // Peer B inserts stroke B1.
    let op_b1 = b.local_insert(b"stroke-B1".to_vec(), 1);
    let b1_id = op_b1.stroke_id().unwrap();
    a.apply_op(&op_b1);

    // Peer A deletes A1 and records delete in A's undo stack.
    let op_del_a1 = a.local_delete(a1_id);
    undo_a.record_delete(a1_id, b"stroke-A1".to_vec(), 0);
    b.apply_op(&op_del_a1);
    assert_converged(&[&a, &b]);
    assert!(b.get_stroke(&a1_id).unwrap().deleted);

    // Peer A undoes the delete -> A1 MUST resurrect on both A and B, B1 untouched!
    let op_undo_del = undo_a.undo(&mut a).expect("undo delete");
    assert_eq!(
        b.apply_op(&op_undo_del),
        ApplyOutcome::Insert {
            id: a1_id,
            payload: b"stroke-A1".to_vec(),
            layer: 0,
            appended: Vec::new(),
            translation: [0.0, 0.0],
        }
    );
    assert_converged(&[&a, &b]);
    assert!(!b.get_stroke(&a1_id).unwrap().deleted);
    assert!(!b.get_stroke(&b1_id).unwrap().deleted);

    // Peer A undoes the insert of A1 -> A1 is deleted, B1 is STILL completely untouched!
    let op_undo_ins = undo_a.undo(&mut a).expect("undo insert");
    assert_eq!(b.apply_op(&op_undo_ins), ApplyOutcome::Delete { id: a1_id });
    assert_converged(&[&a, &b]);
    assert!(b.get_stroke(&a1_id).unwrap().deleted);
    assert!(!b.get_stroke(&b1_id).unwrap().deleted);

    // Peer A redoes the insert of A1 -> A1 resurrects again!
    let op_redo_ins = undo_a.redo(&mut a).expect("redo insert");
    assert_eq!(
        b.apply_op(&op_redo_ins),
        ApplyOutcome::Insert {
            id: a1_id,
            payload: b"stroke-A1".to_vec(),
            layer: 0,
            appended: Vec::new(),
            translation: [0.0, 0.0],
        }
    );
    assert_converged(&[&a, &b]);
    assert_eq!(b.live_stroke_count(), 2);
}

// ============================================================================
// 11. Randomized Chaos / Fuzz Convergence Test (5 Peers, 350+ Random Ops)
// ============================================================================

#[test]
fn test_randomized_chaos_five_peers_convergence() {
    let mut rng = Pcg64Mcg::seed_from_u64(0xDEAD_BEEF_CAFE_BABE);
    let peer_count = 5usize;
    let mut peers: Vec<CollabDocState> = (1..=peer_count)
        .map(|i| CollabDocState::new(PeerId(i as u64)))
        .collect();

    // Per-peer in-flight network queues (simulating arbitrary reordering, duplication, and drops).
    let mut inboxes: Vec<Vec<CollabOp>> = vec![Vec::new(); peer_count];
    let mut known_ids: Vec<CollabStrokeId> = Vec::new();

    let total_ops = 360usize;
    for step in 0..total_ops {
        let actor = rng.random_range(0..peer_count);
        let action = rng.random_range(0..100);

        let op = if known_ids.is_empty() || action < 35 {
            // Insert
            let payload = format!("stroke-step-{step}-p{actor}").into_bytes();
            let layer = rng.random_range(-2..=5);
            let op = peers[actor].local_insert(payload, layer);
            known_ids.push(op.stroke_id().unwrap());
            op
        } else if action < 65 {
            // Update an existing stroke (possibly authored by another peer!)
            let target = known_ids[rng.random_range(0..known_ids.len())];
            let payload = format!("upd-step-{step}-p{actor}").into_bytes();
            let layer = rng.random_range(-2..=5);
            peers[actor].local_update(target, payload, layer)
        } else if action < 82 {
            // Delete
            let target = known_ids[rng.random_range(0..known_ids.len())];
            peers[actor].local_delete(target)
        } else if action < 92 {
            // Restore
            let target = known_ids[rng.random_range(0..known_ids.len())];
            let payload = format!("restored-step-{step}-p{actor}").into_bytes();
            let layer = rng.random_range(0..=3);
            peers[actor].local_restore(target, payload, layer)
        } else {
            // UpdateDocMeta
            let payload = format!("meta-step-{step}-p{actor}").into_bytes();
            peers[actor].local_update_doc_meta(payload)
        };

        // Enqueue to other peers with 20% packet drop and 25% duplicate delivery!
        for (dst, inbox) in inboxes.iter_mut().enumerate() {
            if dst == actor {
                continue;
            }
            let drop_roll = rng.random_range(0..100);
            if drop_roll < 20 {
                continue; // Dropped! Anti-entropy will heal this later.
            }
            inbox.push(op.clone());
            if drop_roll >= 75 {
                inbox.push(op.clone()); // Duplicate!
            }
        }

        // Randomly deliver shuffled subsets of queued ops.
        if step % 5 == 0 {
            for p in 0..peer_count {
                let len = inboxes[p].len();
                if len > 0 {
                    // Fisher-Yates shuffle
                    for i in (1..len).rev() {
                        let j = rng.random_range(0..=i);
                        inboxes[p].swap(i, j);
                    }
                    let deliver_count = rng.random_range(1..=len);
                    for _ in 0..deliver_count {
                        if let Some(op) = inboxes[p].pop() {
                            peers[p].apply_op(&op);
                        }
                    }
                }
            }
        }

        // Periodic random pairwise anti-entropy snapshot merge.
        if step % 45 == 0 {
            let a = rng.random_range(0..peer_count);
            let b = rng.random_range(0..peer_count);
            if a != b {
                let snap = peers[a].export_snapshot();
                peers[b].merge_snapshot(&snap);
            }
        }
    }

    // Drain any remaining in-flight ops (still shuffled).
    for p in 0..peer_count {
        for op in inboxes[p].drain(..) {
            peers[p].apply_op(&op);
        }
    }

    // Final anti-entropy gossip ring (0->1->2->3->4->0->1->2->3) so all dropped packets heal!
    for round in 0..2 {
        for i in 0..peer_count {
            let next = (i + 1) % peer_count;
            let snap = peers[i].export_snapshot();
            let _ = peers[next].merge_snapshot(&snap);
            let _ = round;
        }
    }

    let refs: Vec<&CollabDocState> = peers.iter().collect();
    assert_converged(&refs);
    assert!(peers[0].all_strokes().len() >= 50);
}

// ============================================================================
// 12. ShareCode & Wire Framing Unit Tests
// ============================================================================

#[test]
fn test_share_code_roundtrip_and_validation() {
    const KEY: [u8; 32] = [7; 32];
    // IPv4 with display name
    let c4 = ShareCode::new(
        "192.168.1.42",
        9001,
        "ABC123XYZ",
        KEY,
        Some("Math Notes".into()),
    );
    let encoded = c4.encode();
    assert!(encoded.starts_with("RNOTE-"));
    let decoded = ShareCode::decode(&format!("  {encoded}\n")).unwrap();
    assert_eq!(decoded, c4);
    assert_eq!(decoded.socket_addr_string(), "192.168.1.42:9001");

    // IPv6 literal bracketing
    let c6 = ShareCode::new("::1", 4444, "TOK6", KEY, None);
    let dec6 = ShareCode::decode(&c6.encode()).unwrap();
    assert_eq!(dec6, c6);
    assert_eq!(dec6.socket_addr_string(), "[::1]:4444");

    // Hostname
    let ch = ShareCode::new("notes.example.org", 8080, "HOSTTOK", KEY, None);
    let dech = ShareCode::decode(&ch.encode()).unwrap();
    assert_eq!(dech, ch);
    assert_eq!(dech.socket_addr_string(), "notes.example.org:8080");

    // Invalid codes
    assert!(matches!(
        ShareCode::decode("WRONG-abc"),
        Err(CollabError::InvalidShareCode(_))
    ));
    assert!(matches!(
        ShareCode::decode("RNOTE-"),
        Err(CollabError::InvalidShareCode(_))
    ));
    assert!(matches!(
        ShareCode::decode("RNOTE-!!!notbase64!!!"),
        Err(CollabError::InvalidShareCode(_))
    ));

    // Port 0 rejected on decode
    let bad_port = ShareCode::new("127.0.0.1", 0, "TOK", KEY, None);
    assert!(matches!(
        ShareCode::decode(&bad_port.encode()),
        Err(CollabError::InvalidShareCode(_))
    ));
}

#[test]
fn test_wire_framing_roundtrip_and_oversized_guard() {
    let msg = WireMessage::Ping {
        timestamp_ms: 123456,
    };
    let mut buf = Vec::new();
    write_frame(&mut buf, &msg).unwrap();
    let mut cursor = Cursor::new(buf);
    let decoded = read_frame(&mut cursor).unwrap();
    assert_eq!(decoded, msg);

    // Oversized frame header must be rejected before allocating.
    let huge_len: u32 = (MAX_FRAME_SIZE as u32) + 1024;
    let mut bad_cursor = Cursor::new(huge_len.to_be_bytes().to_vec());
    assert!(matches!(
        read_frame(&mut bad_cursor),
        Err(CollabError::FrameTooLarge { .. })
    ));
}

// ============================================================================
// 13. Real Loopback TCP Multi-Peer Integration Tests
// ============================================================================

#[test]
fn test_tcp_host_and_two_clients_concurrent_convergence() {
    let host_state = CollabDocState::new(PeerId(1));
    let (host, share_code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            peer_name: "Host".to_string(),
            ..Default::default()
        },
        host_state,
    )
    .expect("host start");

    let client1 = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Alice".to_string(),
            peer_id: Some(PeerId(2)),
            ..Default::default()
        },
    )
    .expect("client1 join");

    let client2 = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Bob".to_string(),
            peer_id: Some(PeerId(3)),
            ..Default::default()
        },
    )
    .expect("client2 join");

    // All three peers concurrently emit 15 inserts + 5 updates each.
    let mut host_ops = Vec::new();
    let mut c1_ops = Vec::new();
    let mut c2_ops = Vec::new();

    for i in 0..15 {
        let h_op = host.with_doc_state(|s| s.local_insert(json(&format!("host-{i}")), 0));
        host_ops.push(h_op);

        let a_op = client1.with_doc_state(|s| s.local_insert(json(&format!("alice-{i}")), 1));
        c1_ops.push(a_op);

        let b_op = client2.with_doc_state(|s| s.local_insert(json(&format!("bob-{i}")), 2));
        c2_ops.push(b_op);
    }

    host.send_local_ops(host_ops).unwrap();
    client1.send_local_ops(c1_ops).unwrap();
    client2.send_local_ops(c2_ops).unwrap();

    // Wait for all 3 peers to receive all 45 strokes and converge.
    let converged = wait_until(Duration::from_secs(5), || {
        let hs = host.doc_state();
        let s1 = client1.doc_state();
        let s2 = client2.doc_state();
        hs.live_stroke_count() == 45
            && s1.live_stroke_count() == 45
            && s2.live_stroke_count() == 45
            && hs.canonical_hash() == s1.canonical_hash()
            && hs.canonical_hash() == s2.canonical_hash()
    });
    assert!(converged, "3 TCP peers failed to converge within timeout");

    let hs = host.doc_state();
    let s1 = client1.doc_state();
    let s2 = client2.doc_state();
    assert_converged(&[&hs, &s1, &s2]);

    client2.stop();
    client1.stop();
    host.stop();
}

#[test]
fn test_tcp_late_joiner_after_50_ops_plus_live_ops() {
    let mut host_state = CollabDocState::new(PeerId(1));
    for i in 0..50 {
        host_state.local_insert(json(&format!("preexisting-{i}")), i % 3);
    }
    host_state.local_update_doc_meta(json("grid-background"));

    let (host, share_code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            ..Default::default()
        },
        host_state,
    )
    .unwrap();

    // Late client joins and immediately receives all 50 strokes + doc meta via Welcome snapshot.
    let late = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Latecomer".to_string(),
            peer_id: Some(PeerId(99)),
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(late.doc_state().live_stroke_count(), 50);
    assert_eq!(
        late.doc_state().canonical_hash(),
        host.doc_state().canonical_hash()
    );

    // Now exchange additional live ops after joining.
    let live_host_op = host.with_doc_state(|s| s.local_insert(json("after-join-host"), 0));
    host.send_local_ops(vec![live_host_op]).unwrap();

    let live_late_op = late.with_doc_state(|s| s.local_insert(json("after-join-late"), 0));
    late.send_local_ops(vec![live_late_op]).unwrap();

    let ok = wait_until(Duration::from_secs(5), || {
        let hs = host.doc_state();
        let ls = late.doc_state();
        hs.live_stroke_count() == 52 && hs.canonical_hash() == ls.canonical_hash()
    });
    assert!(ok, "late joiner failed to converge on post-join live ops");

    late.stop();
    host.stop();
}

#[test]
fn test_tcp_invalid_room_token_rejected() {
    let (host, mut share_code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            room_token: Some("Xk9mQ2vL7rT4wZp8Hn".to_string()),
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap();

    share_code.token = "WRONG_TOKEN".to_string();
    let res = P2pSession::join(&share_code, JoinConfig::default());
    assert!(
        matches!(res, Err(CollabError::HandshakeFailed(_))),
        "expected HandshakeFailed for wrong room token"
    );

    host.stop();
}

#[test]
fn test_tcp_read_only_mode_and_kick() {
    let (host, share_code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            allow_guests_edit: false,
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap();

    let guest = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Viewer".to_string(),
            peer_id: Some(PeerId(7)),
            ..Default::default()
        },
    )
    .unwrap();

    assert!(guest.local_peer().read_only);

    // Guest tries to send an op -> host rejects it and guest receives Error event.
    let rogue_op = guest.with_doc_state(|s| s.local_insert(b"rogue".to_vec(), 0));
    guest.send_local_ops(vec![rogue_op]).unwrap();

    let got_error = wait_until(Duration::from_secs(3), || {
        guest
            .try_recv_events()
            .iter()
            .any(|e| matches!(e, SessionEvent::Error(_)))
    });
    assert!(got_error, "read-only guest should receive Error event");
    assert_eq!(host.doc_state().live_stroke_count(), 0);

    // Host kicks the guest -> guest receives Kicked event.
    host.kick_peer(PeerId(7), "Session ended for viewer")
        .unwrap();
    let got_kicked = wait_until(Duration::from_secs(3), || {
        guest
            .try_recv_events()
            .iter()
            .any(|e| matches!(e, SessionEvent::Kicked(_)))
    });
    assert!(got_kicked, "kicked guest should receive Kicked event");

    guest.stop();
    host.stop();
}

#[test]
fn test_tcp_disconnect_reconnect_and_anti_entropy_sync() {
    let (host, share_code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap();

    let client = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Mobile".to_string(),
            peer_id: Some(PeerId(20)),
            ..Default::default()
        },
    )
    .unwrap();

    let op1 = host.with_doc_state(|s| s.local_insert(json("before-disconnect"), 0));
    host.send_local_ops(vec![op1]).unwrap();
    assert!(wait_until(Duration::from_secs(3), || {
        client.doc_state().live_stroke_count() == 1
    }));

    // Client disconnects.
    let identity = client.identity().cloned();
    client.stop();
    assert!(wait_until(Duration::from_secs(3), || {
        host.connected_peers().is_empty()
    }));

    // While client is offline, host adds 10 more strokes.
    let mut offline_ops = Vec::new();
    for i in 0..10 {
        offline_ops.push(host.with_doc_state(|s| s.local_insert(json(&format!("offline-{i}")), 0)));
    }
    host.send_local_ops(offline_ops).unwrap();

    // Client reconnects and catches up via Welcome snapshot + explicit SyncRequest.
    let reconnected = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Mobile".to_string(),
            peer_id: Some(PeerId(20)),
            identity,
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(reconnected.doc_state().live_stroke_count(), 11);
    assert_eq!(
        reconnected.doc_state().canonical_hash(),
        host.doc_state().canonical_hash()
    );

    reconnected.request_sync().unwrap();
    let got_sync = wait_until(Duration::from_secs(3), || {
        reconnected
            .try_recv_events()
            .iter()
            .any(|e| matches!(e, SessionEvent::SnapshotMerged(_)))
    });
    assert!(
        got_sync,
        "client should receive SnapshotMerged after request_sync"
    );

    reconnected.stop();
    host.stop();
}

#[test]
fn test_tcp_presence_and_live_preview_broadcast() {
    let (host, share_code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap();

    let alice = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Alice".to_string(),
            peer_id: Some(PeerId(2)),
            ..Default::default()
        },
    )
    .unwrap();

    let bob = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Bob".to_string(),
            peer_id: Some(PeerId(3)),
            ..Default::default()
        },
    )
    .unwrap();

    // Alice broadcasts her cursor presence and live stroke preview.
    alice
        .send_presence(PeerPresence {
            peer_id: PeerId(2),
            name: "Alice".to_string(),
            color: [255, 0, 0, 255],
            cursor_x: 123.5,
            cursor_y: 456.75,
            active_tool: "brush".to_string(),
            is_drawing: true,
            following: false,
            last_seen_ms: 99999,
            viewport_bounds: None,
            selected_strokes: Vec::new(),
        })
        .unwrap();

    let laser_start = alice.with_doc_state(|s| {
        s.local_laser_start(
            WireElement {
                x: 10.0,
                y: 20.0,
                pressure: 0.5,
            },
            [255, 0, 0, 255],
            6.0,
        )
    });
    let laser_id = laser_start.stroke_id().unwrap();
    let laser_append = alice.with_doc_state(|s| {
        s.local_laser_append(
            laser_id,
            0,
            vec![WireSegment::LineTo {
                end: WireElement {
                    x: 15.0,
                    y: 25.0,
                    pressure: 0.5,
                },
            }],
        )
    });
    alice
        .send_local_ops(vec![laser_start, laser_append])
        .unwrap();

    // Both host and Bob must receive Alice's presence!
    let host_got_presence = wait_until(Duration::from_secs(3), || {
        host.peer_presences()
            .iter()
            .any(|p| p.peer_id == PeerId(2) && (p.cursor_x - 123.5).abs() < 1e-6)
    });
    assert!(host_got_presence, "host did not receive Alice's presence");

    let bob_got_presence = wait_until(Duration::from_secs(3), || {
        bob.peer_presences()
            .iter()
            .any(|p| p.peer_id == PeerId(2) && p.is_drawing)
    });
    assert!(bob_got_presence, "Bob did not receive Alice's presence");

    let mut bob_got_start = false;
    let mut bob_got_append = false;
    let bob_got_laser = wait_until(Duration::from_secs(3), || {
        for ev in bob.try_recv_events() {
            if let SessionEvent::RemoteOpsApplied(pairs) = ev {
                for (_, out) in pairs {
                    match out {
                        ApplyOutcome::EphemeralInsert { id, .. } if id == laser_id => {
                            bob_got_start = true;
                        }
                        ApplyOutcome::EphemeralAppendPoints { id, segments, .. }
                            if id == laser_id && segments.len() == 1 =>
                        {
                            bob_got_append = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        bob_got_start && bob_got_append
    });
    assert!(bob_got_laser, "Bob did not receive Alice's ephemeral laser");
    assert_eq!(bob.doc_state().live_stroke_count(), 0);
    assert_eq!(host.doc_state().live_stroke_count(), 0);

    bob.stop();
    alice.stop();
    host.stop();
}

// ============================================================================
// 14. Extra Selection Conflicts, Linearized History & Viewport/Selection Presence
// ============================================================================

#[test]
fn test_concurrent_same_selection_move_and_resize_conflict() {
    let mut a = CollabDocState::new(PeerId(1));
    let mut b = CollabDocState::new(PeerId(2));
    let mut c = CollabDocState::new(PeerId(3));

    // Shared initial stroke created by A and synced to B and C.
    let ins = a.local_insert(
        br#"{"x":0,"y":0,"w":100,"h":50,"color":"black"}"#.to_vec(),
        0,
    );
    let id = ins.stroke_id().unwrap();
    let t = ins.hlc().time_ms + 100;
    b.apply_op(&ins);
    c.apply_op(&ins);

    // Peer A and Peer B select the EXACT SAME stroke concurrently:
    // A translates it, B resizes and recolors it.
    let op_move_a = rnote_collab::merge::full_update(
        id,
        br#"{"x":250,"y":120,"w":100,"h":50,"color":"black"}"#,
        0,
        Hlc::new(t, 1, PeerId(1)),
    );
    let op_resize_b = rnote_collab::merge::full_update(
        id,
        br#"{"x":0,"y":0,"w":300,"h":180,"color":"blue"}"#,
        1,
        Hlc::new(t, 1, PeerId(2)),
    );

    // Deliver in opposite orders across peers (A sees move->resize, B sees resize->move,
    // C sees resize->move->resize duplicate).
    a.apply_op(&op_move_a);
    a.apply_op(&op_resize_b);

    b.apply_op(&op_resize_b);
    b.apply_op(&op_move_a);

    c.apply_op(&op_resize_b);
    c.apply_op(&op_move_a);
    c.apply_op(&op_resize_b);

    assert_converged(&[&a, &b, &c]);
    // Exactly 1 live stroke (no duplicates, no split-brain).
    assert_eq!(a.live_stroke_count(), 1);
    let payload: serde_json::Value =
        serde_json::from_slice(&a.get_stroke(&id).unwrap().payload).unwrap();
    assert_eq!(
        payload,
        serde_json::json!({"x":0,"y":0,"w":300,"h":180,"color":"blue"})
    );
}

#[test]
fn test_overlapping_multi_selection_batch_conflict() {
    let mut a = CollabDocState::new(PeerId(1));
    let mut b = CollabDocState::new(PeerId(2));
    let mut observer = CollabDocState::new(PeerId(3));

    let ins1 = a.local_insert(b"S1-orig".to_vec(), 0);
    let ins2 = a.local_insert(b"S2-orig".to_vec(), 0);
    let ins3 = a.local_insert(b"S3-orig".to_vec(), 0);
    let s1 = ins1.stroke_id().unwrap();
    let s2 = ins2.stroke_id().unwrap();
    let s3 = ins3.stroke_id().unwrap();
    let t = ins3.hlc().time_ms + 100;

    for op in [&ins1, &ins2, &ins3] {
        b.apply_op(op);
        observer.apply_op(op);
    }

    // Peer A selects {S1, S2} and moves both concurrently with Peer B.
    let batch_a = vec![
        rnote_collab::merge::full_update(s1, b"S1-moved-by-A", 0, Hlc::new(t, 0, PeerId(1))),
        rnote_collab::merge::full_update(s2, b"S2-moved-by-A", 0, Hlc::new(t, 1, PeerId(1))),
    ];

    // Peer B selects {S2, S3}, deletes S2 and moves S3 concurrently.
    let batch_b = vec![
        CollabOp::Delete {
            id: s2,
            hlc: Hlc::new(t, 1, PeerId(2)),
        },
        rnote_collab::merge::full_update(s3, b"S3-moved-by-B", 0, Hlc::new(t, 2, PeerId(2))),
    ];

    // A applies A then B; B applies B then A; observer applies interleaved reverse order.
    for op in batch_a.iter().chain(batch_b.iter()) {
        a.apply_op(op);
    }
    for op in batch_b.iter().chain(batch_a.iter()) {
        b.apply_op(op);
    }
    for op in [&batch_b[1], &batch_a[1], &batch_b[0], &batch_a[0]] {
        observer.apply_op(op);
    }

    assert_converged(&[&a, &b, &observer]);
    assert_eq!(a.get_stroke(&s1).unwrap().payload, b"S1-moved-by-A");
    assert_eq!(a.get_stroke(&s3).unwrap().payload, b"S3-moved-by-B");
    assert!(a.get_stroke(&s2).unwrap().deleted);
    assert_eq!(a.live_stroke_count(), 2);
}

#[test]
fn test_linearized_history_matches_arbitrary_interleaving() {
    let mut rng = Pcg64Mcg::seed_from_u64(0x1122_3344_5566_7788);
    let mut peers: Vec<CollabDocState> = (1..=4).map(|i| CollabDocState::new(PeerId(i))).collect();
    let mut all_ops: Vec<CollabOp> = Vec::new();
    let mut ids: Vec<CollabStrokeId> = Vec::new();

    for step in 0..120usize {
        let actor = rng.random_range(0..peers.len());
        let roll = rng.random_range(0..100);
        let op = if ids.is_empty() || roll < 35 {
            let op = peers[actor].local_insert(format!("ins-{step}").into_bytes(), step as i32 % 4);
            ids.push(op.stroke_id().unwrap());
            op
        } else if roll < 65 {
            let target = ids[rng.random_range(0..ids.len())];
            peers[actor].local_update(target, format!("upd-{step}").into_bytes(), step as i32 % 4)
        } else if roll < 80 {
            let target = ids[rng.random_range(0..ids.len())];
            peers[actor].local_delete(target)
        } else if roll < 92 {
            let target = ids[rng.random_range(0..ids.len())];
            peers[actor].local_restore(target, format!("res-{step}").into_bytes(), 0)
        } else {
            peers[actor].local_update_doc_meta(format!("meta-{step}").into_bytes())
        };
        all_ops.push(op);
    }

    // Deliver all ops in a different shuffled order to each peer.
    for peer in &mut peers {
        let mut shuffled = all_ops.clone();
        for i in (1..shuffled.len()).rev() {
            let j = rng.random_range(0..=i);
            shuffled.swap(i, j);
        }
        for op in &shuffled {
            peer.apply_op(op);
        }
    }

    // Sort all ops by HLC total order and replay linearly onto a fresh state.
    let mut sorted_ops = all_ops.clone();
    sorted_ops.sort_by_key(|op| op.hlc());
    let mut linear_replay = CollabDocState::new(PeerId(999));
    for op in &sorted_ops {
        linear_replay.apply_op(op);
    }

    // Also verify `linear_history()` replays identically onto a fresh state!
    let canonical_log = peers[0].linear_history();
    assert!(canonical_log.windows(2).all(|w| w[0].hlc() <= w[1].hlc()));
    let mut from_linear_history = CollabDocState::new(PeerId(1000));
    for op in &canonical_log {
        from_linear_history.apply_op(op);
    }

    let mut refs: Vec<&CollabDocState> = peers.iter().collect();
    refs.push(&linear_replay);
    assert_converged(&refs);

    // Compacted `linear_history()` must also produce the exact same canonical hash,
    // live stroke payloads/layers/HLCs, and doc metadata.
    assert_eq!(
        from_linear_history.canonical_hash(),
        peers[0].canonical_hash()
    );
    assert_eq!(from_linear_history.doc_meta(), peers[0].doc_meta());
    assert_eq!(
        from_linear_history.live_stroke_count(),
        peers[0].live_stroke_count()
    );
    for (a, b) in from_linear_history
        .live_strokes()
        .zip(peers[0].live_strokes())
    {
        assert_eq!(a.id, b.id);
        assert_eq!(a.payload, b.payload);
        assert_eq!(a.layer, b.layer);
        assert_eq!(a.last_hlc, b.last_hlc);
    }
}

#[test]
fn test_concurrent_undo_vs_remote_edit_conflict() {
    let mut a = CollabDocState::new(PeerId(1));
    let mut b = CollabDocState::new(PeerId(2));
    let mut c = CollabDocState::new(PeerId(3));
    let mut undo_a = LocalUndoTracker::new();

    // Peer A inserts S1 and edits it.
    let op_ins = a.local_insert(b"S1-v1".to_vec(), 0);
    let s1 = op_ins.stroke_id().unwrap();
    undo_a.record_insert(s1, b"S1-v1".to_vec(), 0);

    let op_a_edit = a.local_update(s1, b"S1-v2-by-A".to_vec(), 1);
    undo_a.record_update(s1, b"S1-v1".to_vec(), 0, b"S1-v2-by-A".to_vec(), 1);

    for op in [&op_ins, &op_a_edit] {
        b.apply_op(op);
        c.apply_op(op);
    }

    // Concurrently: Peer B edits S1 while Peer A hits Undo (reverting A's edit to v1).
    let op_b_edit = b.local_update(s1, b"S1-v3-by-B".to_vec(), 2);
    let op_a_undo = undo_a.undo(&mut a).expect("A undo");

    // Deliver in opposite orders across A, B, C.
    a.apply_op(&op_b_edit);
    b.apply_op(&op_a_undo);
    c.apply_op(&op_b_edit);
    c.apply_op(&op_a_undo);

    assert_converged(&[&a, &b, &c]);
    assert_eq!(a.live_stroke_count(), 1);
    assert!(!a.get_stroke(&s1).unwrap().deleted);
}

#[test]
fn test_rapid_ping_pong_same_stroke_convergence() {
    let mut rng = Pcg64Mcg::seed_from_u64(0xCAFE_F00D_1234_5678);
    let mut p1 = CollabDocState::new(PeerId(1));
    let mut p2 = CollabDocState::new(PeerId(2));
    let mut p3 = CollabDocState::new(PeerId(3));

    let init = p1.local_insert(b"ping-pong-init".to_vec(), 0);
    let id = init.stroke_id().unwrap();
    p2.apply_op(&init);
    p3.apply_op(&init);

    let mut ops = Vec::with_capacity(60);
    for i in 0..60 {
        let op = match i % 3 {
            0 => p1.local_update(id, format!("p1-turn-{i}").into_bytes(), i % 5),
            1 => p2.local_update(id, format!("p2-turn-{i}").into_bytes(), i % 5),
            _ => p3.local_update(id, format!("p3-turn-{i}").into_bytes(), i % 5),
        };
        ops.push(op);
    }

    // Deliver shuffled copies to all 3 peers.
    for peer in [&mut p1, &mut p2, &mut p3] {
        let mut shuffled = ops.clone();
        for i in (1..shuffled.len()).rev() {
            let j = rng.random_range(0..=i);
            shuffled.swap(i, j);
        }
        for op in &shuffled {
            peer.apply_op(op);
        }
    }

    assert_converged(&[&p1, &p2, &p3]);
    assert_eq!(p1.live_stroke_count(), 1);
}

#[test]
fn test_tcp_presence_viewport_and_selection_broadcast() {
    let (host, share_code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            peer_name: "Host".to_string(),
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap();

    let client = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_name: "Friend".to_string(),
            peer_id: Some(PeerId(42)),
            ..Default::default()
        },
    )
    .unwrap();

    let sel_a = CollabStrokeId::new(PeerId(1), 7);
    let sel_b = CollabStrokeId::new(PeerId(42), 3);

    // Client broadcasts its viewport bounds and selected strokes.
    client
        .send_presence(PeerPresence {
            peer_id: PeerId(42),
            name: "Friend".to_string(),
            color: [0x10, 0xb9, 0x81, 0xff],
            cursor_x: 512.0,
            cursor_y: 768.0,
            active_tool: "selector".to_string(),
            is_drawing: false,
            following: false,
            last_seen_ms: 123456,
            viewport_bounds: Some([100.0, 200.0, 1100.0, 900.0]),
            selected_strokes: vec![sel_a, sel_b],
        })
        .unwrap();

    let host_received = wait_until(Duration::from_secs(3), || {
        host.peer_presences().iter().any(|p| {
            p.peer_id == PeerId(42)
                && p.viewport_bounds == Some([100.0, 200.0, 1100.0, 900.0])
                && p.selected_strokes == vec![sel_a, sel_b]
        })
    });
    assert!(
        host_received,
        "host did not receive client viewport_bounds and selected_strokes"
    );

    // Host broadcasts its viewport bounds and selection back to client.
    host.send_presence(PeerPresence {
        peer_id: PeerId(1),
        name: "Host".to_string(),
        color: [0x25, 0x63, 0xeb, 0xff],
        cursor_x: 20.0,
        cursor_y: 40.0,
        active_tool: "brush".to_string(),
        is_drawing: true,
        following: false,
        last_seen_ms: 123457,
        viewport_bounds: Some([0.0, 0.0, 800.0, 600.0]),
        selected_strokes: vec![sel_a],
    })
    .unwrap();

    let client_received = wait_until(Duration::from_secs(3), || {
        client.peer_presences().iter().any(|p| {
            p.peer_id == PeerId(1)
                && p.viewport_bounds == Some([0.0, 0.0, 800.0, 600.0])
                && p.selected_strokes == vec![sel_a]
        })
    });
    assert!(
        client_received,
        "client did not receive host viewport_bounds and selected_strokes"
    );

    client.stop();
    host.stop();
}

/// Hands out its bytes one at a time, with a read timeout between every two.
struct Stutter<'a>(&'a [u8], bool);

impl std::io::Read for Stutter<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.1 = !self.1;
        if self.1 {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let n = self.0.len().min(1).min(buf.len());
        buf[..n].copy_from_slice(&self.0[..n]);
        self.0 = &self.0[n..];
        Ok(n)
    }
}

#[test]
fn a_frame_survives_read_timeouts_half_way() {
    let mut bytes = Vec::new();
    write_frame(&mut bytes, &WireMessage::Ping { timestamp_ms: 7 }).unwrap();
    // The reader starts with a timeout before the first byte: that one is a clean idle.
    let mut reader = Stutter(&bytes, true);
    let msg = read_frame(&mut reader).unwrap();
    assert!(matches!(msg, WireMessage::Ping { timestamp_ms: 7 }));
}

#[test]
fn an_unauthenticated_peer_cannot_make_the_host_read_a_big_frame() {
    let mut bytes = Vec::new();
    write_frame(
        &mut bytes,
        &WireMessage::Error {
            message: "x".repeat(200_000),
        },
    )
    .unwrap();
    let result = rnote_collab::read_frame_limited(&mut std::io::Cursor::new(bytes), 64 * 1024);
    assert!(result.is_err());
}

#[test]
fn guest_frame_limit_rejects_oversized_header_before_allocating() {
    let header = (rnote_collab::GUEST_MAX_FRAME_SIZE as u32 + 1).to_be_bytes();
    let result = rnote_collab::read_frame_limited(
        &mut std::io::Cursor::new(header),
        rnote_collab::GUEST_MAX_FRAME_SIZE,
    );
    assert!(matches!(
        result,
        Err(rnote_collab::CollabError::FrameTooLarge { .. })
    ));
}

fn json(s: &str) -> Vec<u8> {
    serde_json::to_vec(s).unwrap()
}

fn host_and_guest(allow_guests_edit: bool, guest_id: u64) -> (P2pSession, ShareCode, P2pSession) {
    let (host, share_code) = P2pSession::host(
        HostConfig {
            bind_addr: "127.0.0.1:0".to_string(),
            advertise_host: Some("127.0.0.1".to_string()),
            allow_guests_edit,
            ..Default::default()
        },
        CollabDocState::new(PeerId(1)),
    )
    .unwrap();
    let guest = P2pSession::join(
        &share_code,
        JoinConfig {
            peer_id: Some(PeerId(guest_id)),
            ..Default::default()
        },
    )
    .unwrap();
    (host, share_code, guest)
}

fn evicted(guest: &P2pSession) -> bool {
    wait_until(Duration::from_secs(5), || {
        guest
            .try_recv_events()
            .iter()
            .any(|e| matches!(e, SessionEvent::Kicked(_) | SessionEvent::Disconnected(_)))
    })
}

fn insert_op(id_origin: u64, hlc_time: u64, hlc_peer: u64, payload: Vec<u8>) -> CollabOp {
    CollabOp::Insert {
        id: CollabStrokeId::new(PeerId(id_origin), 1),
        payload,
        layer: 0,
        hlc: Hlc::new(hlc_time, 0, PeerId(hlc_peer)),
    }
}

#[test]
fn read_only_guest_cannot_mutate_strokes_or_meta() {
    let (host, _code, guest) = host_and_guest(false, 7);
    let stroke = host.with_doc_state(|s| s.local_insert(json("keep"), 0));
    host.send_local_ops(vec![stroke.clone()]).unwrap();
    let id = stroke.stroke_id().unwrap();
    assert!(wait_until(Duration::from_secs(3), || guest
        .doc_state()
        .get_stroke(&id)
        .is_some()));
    let before = host.doc_state().canonical_hash();

    let del = guest.with_doc_state(|s| s.local_delete(id));
    let meta = guest.with_doc_state(|s| s.local_update_doc_meta(json("meta")));
    guest.send_local_ops(vec![del, meta]).unwrap();

    let mut errors = 0;
    assert!(wait_until(Duration::from_secs(3), || {
        errors += guest
            .try_recv_events()
            .iter()
            .filter(|e| matches!(e, SessionEvent::Error(_)))
            .count();
        errors > 0
    }));
    assert_eq!(host.doc_state().canonical_hash(), before);
}

#[test]
fn spoofed_author_is_rejected_and_evicted() {
    let (host, _code, guest) = host_and_guest(true, 7);
    let now = current_time_ms();
    guest
        .send_local_ops(vec![insert_op(7, now, 999, json("x"))])
        .unwrap();
    assert!(evicted(&guest));
    assert_eq!(host.doc_state().all_strokes().len(), 0);
}

#[test]
fn stroke_id_of_another_peer_is_rejected() {
    let (host, _code, guest) = host_and_guest(true, 7);
    let now = current_time_ms();
    guest
        .send_local_ops(vec![insert_op(1, now, 7, json("x"))])
        .unwrap();
    assert!(evicted(&guest));
    assert_eq!(host.doc_state().all_strokes().len(), 0);
}

#[test]
fn future_clock_is_rejected_and_does_not_poison_host_clock() {
    let (host, _code, guest) = host_and_guest(true, 7);
    let far = current_time_ms() + 24 * 3600 * 1000;
    guest
        .send_local_ops(vec![insert_op(7, far, 7, json("x"))])
        .unwrap();
    assert!(evicted(&guest));
    assert_eq!(host.doc_state().all_strokes().len(), 0);
    assert!(host.with_doc_state(|s| s.tick_hlc()).time_ms < far);
}

#[test]
fn oversized_or_non_json_payload_is_rejected() {
    for payload in [
        json(&"x".repeat(rnote_collab::guard::MAX_PAYLOAD_BYTES)),
        b"not json".to_vec(),
    ] {
        let (host, _code, guest) = host_and_guest(true, 7);
        let now = current_time_ms();
        guest
            .send_local_ops(vec![insert_op(7, now, 7, payload)])
            .unwrap();
        assert!(evicted(&guest));
        assert_eq!(host.doc_state().all_strokes().len(), 0);
    }
}

#[test]
fn ops_on_unknown_strokes_are_dropped() {
    let (host, _code, guest) = host_and_guest(true, 7);
    let hlc = Hlc::new(current_time_ms(), 0, PeerId(7));
    let id = CollabStrokeId::new(PeerId(7), 5);
    guest
        .send_local_ops(vec![
            CollabOp::Delete { id, hlc },
            CollabOp::Update {
                id,
                fields: Vec::new(),
                hlc,
            },
        ])
        .unwrap();
    let real = guest.with_doc_state(|s| s.local_insert(json("real"), 0));
    guest.send_local_ops(vec![real]).unwrap();
    assert!(wait_until(Duration::from_secs(3), || host
        .doc_state()
        .live_stroke_count()
        == 1));
    assert!(host.doc_state().get_stroke(&id).is_none());
}

#[test]
fn message_flood_disconnects_the_guest() {
    let (_host, _code, guest) = host_and_guest(true, 7);
    for _ in 0..(rnote_collab::guard::MAX_MSGS_PER_SEC + 200) {
        if guest.request_sync().is_err() {
            break;
        }
    }
    assert!(evicted(&guest));
}

#[test]
fn duplicate_peer_id_is_refused() {
    let (host, code, _guest) = host_and_guest(true, 7);
    let second = P2pSession::join(
        &code,
        JoinConfig {
            peer_id: Some(PeerId(7)),
            ..Default::default()
        },
    );
    assert!(second.is_err());
    assert_eq!(host.connected_peers().len(), 1);
}

#[test]
fn kicked_peer_cannot_rejoin_by_id_or_key() {
    let (host, code, guest) = host_and_guest(true, 7);
    let identity = guest.identity().unwrap().clone();
    host.kick_peer(PeerId(7), "bye").unwrap();
    assert!(evicted(&guest));

    let by_id = JoinConfig {
        peer_id: Some(PeerId(7)),
        ..Default::default()
    };
    let by_key = JoinConfig {
        peer_id: Some(PeerId(8)),
        identity: Some(identity),
        ..Default::default()
    };
    for cfg in [by_id, by_key] {
        assert!(
            P2pSession::join(&code, cfg).is_err(),
            "kicked peer rejoined"
        );
    }
}
