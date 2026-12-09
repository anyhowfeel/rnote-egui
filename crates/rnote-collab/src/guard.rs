//! Trust-boundary checks for data received from remote peers.

use crate::clock::{Hlc, PeerId, current_time_ms};
use crate::crdt::{
    ApplyOutcome, CollabDocState, CollabOp, CollabStrokeId, DocSnapshot, WireElement, WireSegment,
};
use crate::merge::FieldPatch;
use crate::protocol::{PeerInfo, PeerPresence};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const MAX_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_DOC_PAYLOAD_BYTES: usize = 512 * 1024 * 1024;
pub const MAX_STROKES: usize = 200_000;
pub const MAX_OPS_PER_FRAME: usize = 256;
pub const MAX_PEERS: usize = 32;
pub const MAX_CLOCK_SKEW_MS: u64 = 5 * 60 * 1000;
pub const MAX_TEXT_CHARS: usize = 64;
pub const MAX_SELECTED_STROKES: usize = 4096;
pub const MAX_MSGS_PER_SEC: u32 = 1000;
pub const MAX_OPS_PER_SEC: u32 = 2000;
pub const MAX_BYTES_PER_SEC: usize = 64 * 1024 * 1024;
pub const MAX_COORD: f64 = 1.0e7;
pub const MAX_TRANSLATE_OFFSET: f64 = 1.0e7;
pub const MAX_POINTS_PER_OP: usize = 512;
pub const MAX_POINTS_PER_STROKE: usize = 50_000;
pub const MAX_TRANSLATIONS_PER_STROKE: usize = 50_000;
pub const MAX_LASER_WIDTH: f32 = 500.0;

/// Fixed one-second window limiter for messages, ops and payload bytes of a single connection.
pub struct RateLimiter {
    window_start: Instant,
    msgs: u32,
    ops: u32,
    bytes: usize,
}

impl RateLimiter {
    pub fn new() -> Self {
        Self {
            window_start: Instant::now(),
            msgs: 0,
            ops: 0,
            bytes: 0,
        }
    }

    /// Records one message; returns `false` once the peer exceeds its budget for this second.
    pub fn allow(&mut self, ops: usize, bytes: usize) -> bool {
        if self.window_start.elapsed() >= Duration::from_secs(1) {
            *self = Self::new();
        }
        self.msgs = self.msgs.saturating_add(1);
        self.ops = self.ops.saturating_add(ops as u32);
        self.bytes = self.bytes.saturating_add(bytes);
        self.msgs <= MAX_MSGS_PER_SEC
            && self.ops <= MAX_OPS_PER_SEC
            && self.bytes <= MAX_BYTES_PER_SEC
    }
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

pub fn op_payload(op: &CollabOp) -> Option<&[u8]> {
    match op {
        CollabOp::Insert { payload, .. }
        | CollabOp::Restore { payload, .. }
        | CollabOp::UpdateDocMeta { payload, .. } => Some(payload),
        CollabOp::Update { .. }
        | CollabOp::Translate { .. }
        | CollabOp::AppendPoints { .. }
        | CollabOp::LaserStart { .. }
        | CollabOp::Delete { .. } => None,
    }
}

/// Estimated byte cost of an operation for rate-limiting and budget accounting.
pub fn op_byte_size(op: &CollabOp) -> usize {
    match op {
        CollabOp::Insert { payload, .. }
        | CollabOp::Restore { payload, .. }
        | CollabOp::UpdateDocMeta { payload, .. } => payload.len(),
        CollabOp::Update { fields, .. } => fields.len().saturating_mul(64),
        CollabOp::Translate { .. } => 32,
        CollabOp::AppendPoints { segments, .. } => segments.len().saturating_mul(64),
        CollabOp::LaserStart { .. } => 48,
        CollabOp::Delete { .. } => 16,
    }
}

fn check_coord(v: f64) -> Result<(), &'static str> {
    if !v.is_finite() || v.abs() > MAX_COORD {
        return Err("coordinate out of range");
    }
    Ok(())
}

fn check_element(e: &WireElement) -> Result<(), &'static str> {
    check_coord(e.x)?;
    check_coord(e.y)?;
    if !e.pressure.is_finite() || !(0.0..=1.0).contains(&e.pressure) {
        return Err("pressure out of range");
    }
    Ok(())
}

fn check_segment(seg: &WireSegment) -> Result<(), &'static str> {
    match seg {
        WireSegment::LineTo { end } => check_element(end),
        WireSegment::QuadBezTo { cp, end } => {
            check_coord(cp[0])?;
            check_coord(cp[1])?;
            check_element(end)
        }
        WireSegment::CubBezTo { cp1, cp2, end } => {
            check_coord(cp1[0])?;
            check_coord(cp1[1])?;
            check_coord(cp2[0])?;
            check_coord(cp2[1])?;
            check_element(end)
        }
    }
}

/// Wire patches must be stamped by the op itself, so a peer cannot forge another author's
/// timestamps or pin a register with a far-future one.
fn check_patch(fields: &[FieldPatch], op_hlc: Hlc, budget: &mut usize) -> Result<(), &'static str> {
    for f in fields {
        if f.hlc != op_hlc {
            return Err("field stamp does not match op");
        }
        let size = serde_json::to_vec(&f.value).map_or(usize::MAX, |v| v.len());
        if size > MAX_PAYLOAD_BYTES || size > *budget {
            return Err("document payload budget exhausted");
        }
        *budget -= size;
    }
    Ok(())
}

fn check_payload(payload: &[u8]) -> Result<(), &'static str> {
    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err("payload too large");
    }
    serde_json::from_slice::<serde::de::IgnoredAny>(payload)
        .map(drop)
        .map_err(|_| "payload is not valid JSON")
}

fn check_clock(time_ms: u64, now_ms: u64) -> Result<(), &'static str> {
    if time_ms > now_ms.saturating_add(MAX_CLOCK_SKEW_MS) {
        return Err("clock too far in the future");
    }
    Ok(())
}

/// What earlier ops of the same frame will have done to the state once the frame is applied.
#[derive(Default)]
struct BatchView {
    inserted: HashSet<CollabStrokeId>,
    stamps: HashMap<PeerId, u64>,
    added_points: HashMap<CollabStrokeId, usize>,
    added_translations: HashMap<CollabStrokeId, usize>,
}

/// Validates one op against `state`. `from` is the authenticated author when the op arrives at
/// the host, `None` when it is relayed to a guest by the host.
///
/// `Ok(false)` means "drop silently" (stale duplicate or unknown target).
fn check_op(
    state: &CollabDocState,
    op: &CollabOp,
    from: Option<PeerId>,
    budget: &mut usize,
    now_ms: u64,
    batch: &mut BatchView,
) -> Result<bool, &'static str> {
    let hlc = op.hlc();
    match from {
        Some(peer) if hlc.peer_id != peer => return Err("op author does not match connection"),
        None if hlc.peer_id == state.local_peer() => return Ok(false),
        _ => {}
    }
    check_clock(hlc.time_ms, now_ms)?;

    if let Some(payload) = op_payload(op) {
        check_payload(payload)?;
        if payload.len() > *budget {
            return Err("document payload budget exhausted");
        }
        *budget -= payload.len();
    }
    if let CollabOp::Update { fields, .. } = op {
        check_patch(fields, hlc, budget)?;
    }
    match op {
        CollabOp::Translate { id, dx, dy, .. } => {
            if !dx.is_finite()
                || !dy.is_finite()
                || dx.abs() > MAX_TRANSLATE_OFFSET
                || dy.abs() > MAX_TRANSLATE_OFFSET
            {
                return Err("translate offset out of range");
            }
            let existing = state.get_stroke(id).map_or(0, |r| r.translations.len());
            let pending = batch.added_translations.entry(*id).or_insert(0);
            if existing.saturating_add(*pending).saturating_add(1) > MAX_TRANSLATIONS_PER_STROKE {
                return Err("too many translations on stroke");
            }
            *pending += 1;
        }
        CollabOp::AppendPoints {
            id,
            from_index,
            segments,
            ephemeral,
            ..
        } => {
            if segments.len() > MAX_POINTS_PER_OP {
                return Err("too many points in one op");
            }
            let end_index = (*from_index as usize).saturating_add(segments.len());
            if end_index > MAX_POINTS_PER_STROKE {
                return Err("too many points on stroke");
            }
            for seg in segments {
                check_segment(seg)?;
            }
            let cost = op_byte_size(op);
            if cost > *budget {
                return Err("document payload budget exhausted");
            }
            *budget -= cost;
            if !ephemeral {
                let existing = state.get_stroke(id).map_or(0, |r| r.appended.len());
                let pending = batch.added_points.entry(*id).or_insert(0);
                if existing
                    .saturating_add(*pending)
                    .saturating_add(segments.len())
                    > MAX_POINTS_PER_STROKE
                {
                    return Err("too many points on stroke");
                }
                *pending += segments.len();
            }
        }
        CollabOp::LaserStart { start, width, .. } => {
            check_element(start)?;
            if !width.is_finite() || *width < 0.0 || *width > MAX_LASER_WIDTH {
                return Err("laser width out of range");
            }
        }
        _ => {}
    }

    let Some(author) = from else {
        return Ok(true);
    };
    let stamp = hlc.compact_stamp();
    let seen = state
        .vector_clock()
        .get(author)
        .max(batch.stamps.get(&author).copied().unwrap_or(0));
    if stamp <= seen {
        return Ok(false);
    }
    batch.stamps.insert(author, stamp);
    let Some(id) = op.stroke_id() else {
        return Ok(true);
    };
    let known = state.get_stroke(&id).is_some() || batch.inserted.contains(&id);
    match op {
        CollabOp::Insert { .. } => {
            if id.origin != author {
                return Err("stroke id belongs to another peer");
            }
            if !known && state.all_strokes().len() + batch.inserted.len() >= MAX_STROKES {
                return Err("stroke limit reached");
            }
            batch.inserted.insert(id);
            Ok(true)
        }
        CollabOp::LaserStart { .. } => {
            if id.origin != author {
                return Err("stroke id belongs to another peer");
            }
            Ok(true)
        }
        CollabOp::AppendPoints { ephemeral, .. } => {
            if id.origin != author {
                return Err("stroke id belongs to another peer");
            }
            Ok(*ephemeral || known)
        }
        _ => Ok(known),
    }
}

pub struct Admitted {
    pub ops: Vec<(CollabOp, ApplyOutcome)>,
    pub violation: Option<&'static str>,
}

/// Validates the whole frame first and applies it only if every op passes, so a violating frame
/// changes nothing and relays nothing.
pub fn admit_ops(state: &mut CollabDocState, ops: Vec<CollabOp>, from: Option<PeerId>) -> Admitted {
    let now_ms = current_time_ms();
    let mut budget = MAX_DOC_PAYLOAD_BYTES.saturating_sub(state.payload_bytes());
    let reject = |violation| Admitted {
        ops: Vec::new(),
        violation: Some(violation),
    };
    if ops.len() > MAX_OPS_PER_FRAME {
        return reject("too many ops in one frame");
    }
    let mut batch = BatchView::default();
    let mut apply = Vec::with_capacity(ops.len());
    for op in &ops {
        match check_op(state, op, from, &mut budget, now_ms, &mut batch) {
            Ok(admit) => apply.push(admit),
            Err(violation) => return reject(violation),
        }
    }
    let admitted = ops
        .into_iter()
        .zip(apply)
        .filter(|(_, admit)| *admit)
        .map(|(op, _)| {
            let outcome = state.apply_op(&op);
            (op, outcome)
        })
        .collect();
    Admitted {
        ops: admitted,
        violation: None,
    }
}

/// Validates a snapshot received from the host before it is merged.
pub fn check_snapshot(snapshot: &DocSnapshot) -> Result<(), &'static str> {
    if snapshot.strokes.len() > MAX_STROKES {
        return Err("snapshot has too many strokes");
    }
    let now_ms = current_time_ms();
    let mut total = 0usize;
    for rec in snapshot.strokes.values() {
        check_clock(rec.last_hlc.time_ms, now_ms)?;
        check_clock(rec.created_hlc.time_ms, now_ms)?;
        for f in rec.fields.values() {
            check_clock(f.hlc.time_ms, now_ms)?;
        }
        if rec.translations.len() > MAX_TRANSLATIONS_PER_STROKE {
            return Err("snapshot stroke has too many translations");
        }
        for (&hlc, &[dx, dy]) in &rec.translations {
            check_clock(hlc.time_ms, now_ms)?;
            if !dx.is_finite()
                || !dy.is_finite()
                || dx.abs() > MAX_TRANSLATE_OFFSET
                || dy.abs() > MAX_TRANSLATE_OFFSET
            {
                return Err("snapshot translate offset out of range");
            }
        }
        if rec.appended.len() > MAX_POINTS_PER_STROKE {
            return Err("snapshot stroke has too many appended points");
        }
        for &(hlc, ref seg) in rec.appended.values() {
            check_clock(hlc.time_ms, now_ms)?;
            check_segment(seg)?;
        }
        if !rec.deleted {
            check_payload(&rec.payload)?;
            total = total.saturating_add(rec.payload.len());
        }
    }
    if let Some(meta) = &snapshot.doc_meta {
        check_clock(meta.last_hlc.time_ms, now_ms)?;
        check_payload(&meta.payload)?;
        total = total.saturating_add(meta.payload.len());
    }
    if total > MAX_DOC_PAYLOAD_BYTES {
        return Err("snapshot payload too large");
    }
    Ok(())
}

pub fn clean_text(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_TEXT_CHARS)
        .collect()
}

pub fn clean_peer_info(peer: &mut PeerInfo) {
    peer.name = clean_text(&peer.name);
}

fn finite_or_zero(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

pub fn clean_presence(p: &mut PeerPresence) {
    p.name = clean_text(&p.name);
    p.active_tool = clean_text(&p.active_tool);
    p.cursor_x = finite_or_zero(p.cursor_x);
    p.cursor_y = finite_or_zero(p.cursor_y);
    p.selected_strokes.truncate(MAX_SELECTED_STROKES);
    if let Some(b) = &mut p.viewport_bounds {
        b.iter_mut().for_each(|v| *v = finite_or_zero(*v));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_text_strips_control_chars_and_truncates() {
        let s = format!("a\u{0}b\n{}", "x".repeat(500));
        let c = clean_text(&s);
        assert!(!c.contains('\u{0}') && !c.contains('\n'));
        assert_eq!(c.chars().count(), MAX_TEXT_CHARS);
    }

    #[test]
    fn guest_drops_ops_claiming_its_own_id_and_rejects_future_clocks() {
        let mut guest = CollabDocState::new(PeerId(2));
        let forged = crate::crdt::CollabOp::Delete {
            id: crate::crdt::CollabStrokeId::new(PeerId(2), 1),
            hlc: crate::clock::Hlc::new(1, 0, PeerId(2)),
        };
        let admitted = admit_ops(&mut guest, vec![forged], None);
        assert!(admitted.ops.is_empty() && admitted.violation.is_none());

        let future = crate::crdt::CollabOp::UpdateDocMeta {
            payload: b"{}".to_vec(),
            hlc: crate::clock::Hlc::new(current_time_ms() + 10 * MAX_CLOCK_SKEW_MS, 0, PeerId(1)),
        };
        let admitted = admit_ops(&mut guest, vec![future], None);
        assert!(admitted.violation.is_some());
    }

    #[test]
    fn violating_batch_applies_and_relays_nothing() {
        let mut host = CollabDocState::new(PeerId(1));
        let id = CollabStrokeId::new(PeerId(2), 1);
        let good = CollabOp::Insert {
            id,
            payload: b"{}".to_vec(),
            layer: 0,
            hlc: Hlc::new(current_time_ms(), 1, PeerId(2)),
        };
        let bad = CollabOp::UpdateDocMeta {
            payload: b"not json".to_vec(),
            hlc: Hlc::new(current_time_ms(), 2, PeerId(2)),
        };
        let admitted = admit_ops(&mut host, vec![good.clone(), bad], Some(PeerId(2)));
        assert!(admitted.violation.is_some() && admitted.ops.is_empty());
        assert!(host.get_stroke(&id).is_none());

        let delete = CollabOp::Delete {
            id,
            hlc: Hlc::new(current_time_ms(), 2, PeerId(2)),
        };
        let admitted = admit_ops(&mut host, vec![good, delete], Some(PeerId(2)));
        assert!(admitted.violation.is_none() && admitted.ops.len() == 2);
    }

    #[test]
    fn snapshot_with_future_clock_or_bad_payload_is_rejected() {
        let mut host = CollabDocState::new(PeerId(1));
        host.local_insert(b"{}".to_vec(), 0);
        assert!(check_snapshot(&host.export_snapshot()).is_ok());

        let mut bad = CollabDocState::new(PeerId(1));
        bad.local_insert(b"nope".to_vec(), 0);
        assert!(check_snapshot(&bad.export_snapshot()).is_err());

        let mut future = CollabDocState::new(PeerId(1));
        let id = future.next_stroke_id();
        future.apply_op(&crate::crdt::CollabOp::Insert {
            id,
            payload: b"{}".to_vec(),
            layer: 0,
            hlc: crate::clock::Hlc::new(current_time_ms() + 10 * MAX_CLOCK_SKEW_MS, 0, PeerId(1)),
        });
        assert!(check_snapshot(&future.export_snapshot()).is_err());
    }

    #[test]
    fn rate_limiter_trips_on_message_flood() {
        let mut r = RateLimiter::new();
        let allowed = (0..MAX_MSGS_PER_SEC + 10).filter(|_| r.allow(0, 0)).count();
        assert_eq!(allowed, MAX_MSGS_PER_SEC as usize);
    }
}
