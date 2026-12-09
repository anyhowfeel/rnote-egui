use crate::clock::{Hlc, HlcClock, PeerId, VectorClock};
use crate::merge;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Globally unique, stable stroke identifier across all collaborating peers.
///
/// Decoupled from any local `slotmap::StrokeKey` so each peer can map
/// `CollabStrokeId <-> StrokeKey` independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CollabStrokeId {
    pub origin: PeerId,
    pub seq: u64,
}

impl CollabStrokeId {
    pub const fn new(origin: PeerId, seq: u64) -> Self {
        Self { origin, seq }
    }
}

impl fmt::Display for CollabStrokeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.origin, self.seq)
    }
}

/// A point with pen pressure in a streamed brush or laser path.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WireElement {
    pub x: f64,
    pub y: f64,
    pub pressure: f64,
}

/// A path segment in an incremental `AppendPoints` operation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum WireSegment {
    LineTo {
        end: WireElement,
    },
    QuadBezTo {
        cp: [f64; 2],
        end: WireElement,
    },
    CubBezTo {
        cp1: [f64; 2],
        cp2: [f64; 2],
        end: WireElement,
    },
}

mod translations_serde {
    use crate::clock::Hlc;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<Hlc, [f64; 2]>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let entries: Vec<(Hlc, [f64; 2])> = map.iter().map(|(&k, &v)| (k, v)).collect();
        entries.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<Hlc, [f64; 2]>, D::Error> {
        let entries = Vec::<(Hlc, [f64; 2])>::deserialize(d)?;
        Ok(entries.into_iter().collect())
    }
}

mod appended_serde {
    use super::WireSegment;
    use crate::clock::{Hlc, PeerId};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<(PeerId, u32), (Hlc, WireSegment)>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let entries: Vec<(PeerId, u32, Hlc, WireSegment)> = map
            .iter()
            .map(|(&(p, i), &(h, seg))| (p, i, h, seg))
            .collect();
        entries.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<(PeerId, u32), (Hlc, WireSegment)>, D::Error> {
        let entries = Vec::<(PeerId, u32, Hlc, WireSegment)>::deserialize(d)?;
        Ok(entries
            .into_iter()
            .map(|(p, i, h, seg)| ((p, i), (h, seg)))
            .collect())
    }
}

/// CRDT state record for a single stroke (or tombstone if `deleted == true`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrokeRecord {
    pub id: CollabStrokeId,
    /// Serialized stroke payload derived from `fields` (empty when `deleted == true`).
    #[serde(default, skip_serializing)]
    pub payload: Vec<u8>,
    pub layer: i32,
    pub deleted: bool,
    pub last_hlc: Hlc,
    pub created_hlc: Hlc,
    /// Per-field last-writer-wins registers, the authoritative base state (see `merge`).
    #[serde(default, with = "crate::merge::fields_serde")]
    pub fields: crate::merge::Fields,
    /// Additive translation deltas keyed by unique op HLC.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "translations_serde"
    )]
    pub translations: BTreeMap<Hlc, [f64; 2]>,
    /// Append-only path segments keyed by `(author, index)`.
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        with = "appended_serde"
    )]
    pub appended: BTreeMap<(PeerId, u32), (Hlc, WireSegment)>,
}

impl StrokeRecord {
    /// Deterministic sum of all translation deltas applied to this stroke.
    pub fn total_translation(&self) -> [f64; 2] {
        let mut total = [0.0f64; 2];
        for &[dx, dy] in self.translations.values() {
            total[0] += dx;
            total[1] += dy;
        }
        total
    }

    /// HLC of the latest write to `brushstroke/path/segments` in `fields`.
    pub(crate) fn base_segments_hlc(&self) -> Hlc {
        let path = [
            "brushstroke".to_owned(),
            "path".to_owned(),
            "segments".to_owned(),
        ];
        self.fields
            .get(path.as_slice())
            .map_or(merge::ZERO_HLC, |f| f.hlc)
    }

    /// Appended segments newer than the base `fields` path, in deterministic `(author, index)` order.
    pub fn ordered_segments(&self) -> Vec<WireSegment> {
        let base_hlc = self.base_segments_hlc();
        self.appended
            .values()
            .filter(|(hlc, _)| *hlc > base_hlc)
            .map(|(_, seg)| *seg)
            .collect()
    }
}

/// CRDT state record for document-level metadata (background, format, layout, etc.).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocMetaRecord {
    pub payload: Vec<u8>,
    pub last_hlc: Hlc,
}

/// Atomic collaborative operation exchanged between peers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CollabOp {
    Insert {
        id: CollabStrokeId,
        payload: Vec<u8>,
        layer: i32,
        hlc: Hlc,
    },
    /// Field-level patch; `hlc` is the op stamp (the greatest field stamp).
    Update {
        id: CollabStrokeId,
        fields: Vec<crate::merge::FieldPatch>,
        hlc: Hlc,
    },
    /// Pure translation delta; shifts geometry and rendered images without re-rendering.
    Translate {
        id: CollabStrokeId,
        dx: f64,
        dy: f64,
        hlc: Hlc,
    },
    /// Incremental path segments appended to a brush stroke or ephemeral laser trail.
    AppendPoints {
        id: CollabStrokeId,
        from_index: u32,
        segments: Vec<WireSegment>,
        #[serde(default)]
        ephemeral: bool,
        hlc: Hlc,
    },
    /// Starts an ephemeral laser trail (never persisted in CRDT state, snapshots, or undo).
    LaserStart {
        id: CollabStrokeId,
        start: WireElement,
        color: [u8; 4],
        width: f32,
        hlc: Hlc,
    },
    Delete {
        id: CollabStrokeId,
        hlc: Hlc,
    },
    Restore {
        id: CollabStrokeId,
        payload: Vec<u8>,
        layer: i32,
        hlc: Hlc,
    },
    UpdateDocMeta {
        payload: Vec<u8>,
        hlc: Hlc,
    },
}

impl CollabOp {
    /// Returns the HLC timestamp associated with this operation.
    pub fn hlc(&self) -> Hlc {
        match self {
            CollabOp::Insert { hlc, .. }
            | CollabOp::Update { hlc, .. }
            | CollabOp::Translate { hlc, .. }
            | CollabOp::AppendPoints { hlc, .. }
            | CollabOp::LaserStart { hlc, .. }
            | CollabOp::Delete { hlc, .. }
            | CollabOp::Restore { hlc, .. }
            | CollabOp::UpdateDocMeta { hlc, .. } => *hlc,
        }
    }

    /// Returns the target stroke ID, or `None` for document metadata operations.
    pub fn stroke_id(&self) -> Option<CollabStrokeId> {
        match self {
            CollabOp::Insert { id, .. }
            | CollabOp::Update { id, .. }
            | CollabOp::Translate { id, .. }
            | CollabOp::AppendPoints { id, .. }
            | CollabOp::LaserStart { id, .. }
            | CollabOp::Delete { id, .. }
            | CollabOp::Restore { id, .. } => Some(*id),
            CollabOp::UpdateDocMeta { .. } => None,
        }
    }
}

/// Action the local rendering/document engine should execute after applying a `CollabOp`.
#[derive(Debug, Clone, PartialEq)]
pub enum ApplyOutcome {
    Insert {
        id: CollabStrokeId,
        payload: Vec<u8>,
        layer: i32,
        appended: Vec<WireSegment>,
        translation: [f64; 2],
    },
    Update {
        id: CollabStrokeId,
        payload: Vec<u8>,
        layer: i32,
        appended: Vec<WireSegment>,
        translation: [f64; 2],
    },
    Translate {
        id: CollabStrokeId,
        dx: f64,
        dy: f64,
    },
    AppendPoints {
        id: CollabStrokeId,
        from_index: u32,
        segments: Vec<WireSegment>,
    },
    EphemeralInsert {
        id: CollabStrokeId,
        start: WireElement,
        color: [u8; 4],
        width: f32,
    },
    EphemeralAppendPoints {
        id: CollabStrokeId,
        from_index: u32,
        segments: Vec<WireSegment>,
    },
    Delete {
        id: CollabStrokeId,
    },
    UpdateDocMeta {
        payload: Vec<u8>,
    },
    Ignored,
}

impl ApplyOutcome {
    pub fn is_ignored(&self) -> bool {
        matches!(self, ApplyOutcome::Ignored)
    }
}

mod strokes_map_serde {
    use super::{CollabStrokeId, StrokeRecord};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::collections::BTreeMap;

    pub fn serialize<S>(
        map: &BTreeMap<CollabStrokeId, StrokeRecord>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let records: Vec<&StrokeRecord> = map.values().collect();
        records.serialize(serializer)
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<BTreeMap<CollabStrokeId, StrokeRecord>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let records = Vec::<StrokeRecord>::deserialize(deserializer)?;
        Ok(records
            .into_iter()
            .map(|mut r| {
                r.refresh();
                (r.id, r)
            })
            .collect())
    }
}

/// Complete serializable snapshot of a `CollabDocState` for late joiners
/// and state-based CRDT anti-entropy merges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocSnapshot {
    #[serde(with = "strokes_map_serde")]
    pub strokes: BTreeMap<CollabStrokeId, StrokeRecord>,
    pub doc_meta: Option<DocMetaRecord>,
    pub vector_clock: VectorClock,
}

impl DocSnapshot {
    pub fn empty() -> Self {
        Self {
            strokes: BTreeMap::new(),
            doc_meta: None,
            vector_clock: VectorClock::new(),
        }
    }
}

/// Deterministic LWW-Element-Set CRDT document state with HLC total ordering.
///
/// Guarantees:
/// - **Idempotency**: Applying the same operation multiple times is a no-op.
/// - **Commutativity & Associativity**: Any permutation of operations or snapshot
///   merges converges to the exact same live strokes, tombstones, metadata, and
///   `canonical_hash()`.
/// - **Out-of-order resilience**: `Update` or `Delete` arriving before `Insert`
///   never loses data and never resurrects deleted strokes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollabDocState {
    local_peer: PeerId,
    next_local_seq: u64,
    clock: HlcClock,
    vector_clock: VectorClock,
    #[serde(with = "strokes_map_serde")]
    strokes: BTreeMap<CollabStrokeId, StrokeRecord>,
    doc_meta: Option<DocMetaRecord>,
}

impl CollabDocState {
    /// Creates an empty collaborative document state for `local_peer`.
    pub fn new(local_peer: PeerId) -> Self {
        Self {
            local_peer,
            next_local_seq: 1,
            clock: HlcClock::new(local_peer),
            vector_clock: VectorClock::new(),
            strokes: BTreeMap::new(),
            doc_meta: None,
        }
    }

    pub fn local_peer(&self) -> PeerId {
        self.local_peer
    }

    pub fn clock(&self) -> &HlcClock {
        &self.clock
    }

    pub fn clock_mut(&mut self) -> &mut HlcClock {
        &mut self.clock
    }

    pub fn vector_clock(&self) -> &VectorClock {
        &self.vector_clock
    }

    /// Allocates the next globally unique stroke ID authored by this peer.
    pub fn next_stroke_id(&mut self) -> CollabStrokeId {
        let seq = self.next_local_seq;
        self.next_local_seq = self.next_local_seq.saturating_add(1);
        CollabStrokeId::new(self.local_peer, seq)
    }

    /// Advances and returns a fresh local HLC timestamp.
    pub fn tick_hlc(&mut self) -> Hlc {
        self.clock.tick_local()
    }

    /// Creates, applies, and returns a local `Insert` operation.
    pub fn local_insert(&mut self, payload: Vec<u8>, layer: i32) -> CollabOp {
        let id = self.next_stroke_id();
        self.local_insert_with_id(id, payload, layer)
    }

    /// Creates, applies, and returns a local `Insert` operation with an explicit ID.
    pub fn local_insert_with_id(
        &mut self,
        id: CollabStrokeId,
        payload: Vec<u8>,
        layer: i32,
    ) -> CollabOp {
        let hlc = self.clock.tick_local();
        let op = CollabOp::Insert {
            id,
            payload,
            layer,
            hlc,
        };
        self.apply_op(&op);
        op
    }

    /// Creates, applies, and returns a local `Update` operation.
    ///
    /// The patch covers the fields that differ from this peer's current merged state.
    pub fn local_update(&mut self, id: CollabStrokeId, payload: Vec<u8>, layer: i32) -> CollabOp {
        let (base, base_layer) = self
            .strokes
            .get(&id)
            .map_or((Vec::new(), 0), StrokeRecord::data);
        self.local_update_from(id, &base, base_layer, &payload, layer)
    }

    /// Like `local_update`, but the patch only covers what changed from `base` to `payload`,
    /// so fields other peers changed meanwhile are not overwritten.
    pub fn local_update_from(
        &mut self,
        id: CollabStrokeId,
        base: &[u8],
        base_layer: i32,
        payload: &[u8],
        layer: i32,
    ) -> CollabOp {
        let hlc = self.clock.tick_local();
        let fields = merge::update_patches(base, base_layer, payload, layer, hlc);
        let op = CollabOp::Update { id, fields, hlc };
        self.apply_op(&op);
        op
    }

    /// Creates, applies, and returns a local `Translate` operation.
    pub fn local_translate(&mut self, id: CollabStrokeId, dx: f64, dy: f64) -> CollabOp {
        let hlc = self.clock.tick_local();
        let op = CollabOp::Translate { id, dx, dy, hlc };
        self.apply_op(&op);
        op
    }

    /// Creates, applies, and returns a local `AppendPoints` operation for a brush stroke.
    pub fn local_append_points(
        &mut self,
        id: CollabStrokeId,
        from_index: u32,
        segments: Vec<WireSegment>,
    ) -> CollabOp {
        let hlc = self.clock.tick_local();
        let op = CollabOp::AppendPoints {
            id,
            from_index,
            segments,
            ephemeral: false,
            hlc,
        };
        self.apply_op(&op);
        op
    }

    /// Creates a local `LaserStart` operation (ephemeral, never stored in CRDT state).
    pub fn local_laser_start(
        &mut self,
        start: WireElement,
        color: [u8; 4],
        width: f32,
    ) -> CollabOp {
        let id = self.next_stroke_id();
        let hlc = self.clock.tick_local();
        let op = CollabOp::LaserStart {
            id,
            start,
            color,
            width,
            hlc,
        };
        self.apply_op(&op);
        op
    }

    /// Creates a local ephemeral `AppendPoints` operation for an active laser trail.
    pub fn local_laser_append(
        &mut self,
        id: CollabStrokeId,
        from_index: u32,
        segments: Vec<WireSegment>,
    ) -> CollabOp {
        let hlc = self.clock.tick_local();
        let op = CollabOp::AppendPoints {
            id,
            from_index,
            segments,
            ephemeral: true,
            hlc,
        };
        self.apply_op(&op);
        op
    }

    /// Creates, applies, and returns a local `Delete` (tombstone) operation.
    pub fn local_delete(&mut self, id: CollabStrokeId) -> CollabOp {
        let hlc = self.clock.tick_local();
        let op = CollabOp::Delete { id, hlc };
        self.apply_op(&op);
        op
    }

    /// Creates, applies, and returns a local `Restore` (resurrection) operation.
    pub fn local_restore(&mut self, id: CollabStrokeId, payload: Vec<u8>, layer: i32) -> CollabOp {
        let hlc = self.clock.tick_local();
        let op = CollabOp::Restore {
            id,
            payload,
            layer,
            hlc,
        };
        self.apply_op(&op);
        op
    }

    /// Creates, applies, and returns a local `UpdateDocMeta` operation.
    pub fn local_update_doc_meta(&mut self, payload: Vec<u8>) -> CollabOp {
        let hlc = self.clock.tick_local();
        let op = CollabOp::UpdateDocMeta { payload, hlc };
        self.apply_op(&op);
        op
    }

    /// Applies a collaborative operation idempotently and deterministically.
    ///
    /// Returns the `ApplyOutcome` describing what the local document engine
    /// should do (`Insert`, `Update`, `Delete`, `UpdateDocMeta`, or `Ignored`).
    pub fn apply_op(&mut self, op: &CollabOp) -> ApplyOutcome {
        let op_hlc = op.hlc();

        if op_hlc.peer_id != self.local_peer {
            self.clock.observe_remote(&op_hlc);
        }
        self.vector_clock
            .observe(op_hlc.peer_id, op_hlc.compact_stamp());

        match op {
            CollabOp::Insert {
                id,
                payload,
                layer,
                hlc,
            } => self.apply_patches(*id, *hlc, merge::insert_patches(payload, *layer, *hlc)),
            CollabOp::Restore {
                id,
                payload,
                layer,
                hlc,
            } => self.apply_patches(*id, *hlc, merge::restore_patches(payload, *layer, *hlc)),
            CollabOp::Update { fields, .. } if fields.is_empty() => ApplyOutcome::Ignored,
            CollabOp::Update { id, fields, hlc } => self.apply_patches(*id, *hlc, fields.clone()),
            CollabOp::Translate { id, dx, dy, hlc } => self.apply_translate(*id, *dx, *dy, *hlc),
            CollabOp::AppendPoints {
                id,
                from_index,
                segments,
                ephemeral: true,
                ..
            } => {
                if segments.is_empty() {
                    ApplyOutcome::Ignored
                } else {
                    ApplyOutcome::EphemeralAppendPoints {
                        id: *id,
                        from_index: *from_index,
                        segments: segments.clone(),
                    }
                }
            }
            CollabOp::AppendPoints {
                id,
                from_index,
                segments,
                ephemeral: false,
                hlc,
            } => self.apply_append_points(*id, *from_index, segments, *hlc),
            CollabOp::LaserStart {
                id,
                start,
                color,
                width,
                ..
            } => ApplyOutcome::EphemeralInsert {
                id: *id,
                start: *start,
                color: *color,
                width: *width,
            },
            CollabOp::Delete { id, hlc } => {
                self.apply_patches(*id, *hlc, merge::delete_patches(*hlc))
            }
            CollabOp::UpdateDocMeta { payload, hlc } => match &mut self.doc_meta {
                Some(existing) => {
                    if *hlc <= existing.last_hlc {
                        return ApplyOutcome::Ignored;
                    }
                    existing.payload = payload.clone();
                    existing.last_hlc = *hlc;
                    ApplyOutcome::UpdateDocMeta {
                        payload: payload.clone(),
                    }
                }
                None => {
                    self.doc_meta = Some(DocMetaRecord {
                        payload: payload.clone(),
                        last_hlc: *hlc,
                    });
                    ApplyOutcome::UpdateDocMeta {
                        payload: payload.clone(),
                    }
                }
            },
        }
    }

    fn apply_patches(
        &mut self,
        id: CollabStrokeId,
        hlc: Hlc,
        patches: Vec<merge::FieldPatch>,
    ) -> ApplyOutcome {
        if id.origin == self.local_peer && id.seq >= self.next_local_seq {
            self.next_local_seq = id.seq.saturating_add(1);
        }
        let rec = self
            .strokes
            .entry(id)
            .or_insert_with(|| StrokeRecord::blank(id));
        rec.apply(hlc, patches).0
    }

    fn apply_translate(&mut self, id: CollabStrokeId, dx: f64, dy: f64, hlc: Hlc) -> ApplyOutcome {
        if id.origin == self.local_peer && id.seq >= self.next_local_seq {
            self.next_local_seq = id.seq.saturating_add(1);
        }
        let rec = self
            .strokes
            .entry(id)
            .or_insert_with(|| StrokeRecord::blank(id));
        if rec.translations.contains_key(&hlc) {
            return ApplyOutcome::Ignored;
        }
        rec.translations.insert(hlc, [dx, dy]);
        if hlc > rec.last_hlc {
            rec.last_hlc = hlc;
        }
        if rec.deleted || (dx == 0.0 && dy == 0.0) {
            ApplyOutcome::Ignored
        } else {
            ApplyOutcome::Translate { id, dx, dy }
        }
    }

    fn apply_append_points(
        &mut self,
        id: CollabStrokeId,
        from_index: u32,
        segments: &[WireSegment],
        hlc: Hlc,
    ) -> ApplyOutcome {
        if segments.is_empty() {
            return ApplyOutcome::Ignored;
        }
        if id.origin == self.local_peer && id.seq >= self.next_local_seq {
            self.next_local_seq = id.seq.saturating_add(1);
        }
        let rec = self
            .strokes
            .entry(id)
            .or_insert_with(|| StrokeRecord::blank(id));
        let base_hlc = rec.base_segments_hlc();
        let prev_max_key = rec.appended.keys().next_back().copied();
        let mut inserted = Vec::new();
        let mut contiguous_at_end = true;
        for (i, &seg) in segments.iter().enumerate() {
            let Some(idx) = from_index.checked_add(i as u32) else {
                break;
            };
            let key = (hlc.peer_id, idx);
            if rec.appended.contains_key(&key) {
                continue;
            }
            if let Some(prev) = prev_max_key
                && key <= prev
            {
                contiguous_at_end = false;
            }
            rec.appended.insert(key, (hlc, seg));
            inserted.push(seg);
        }
        if hlc > rec.last_hlc {
            rec.last_hlc = hlc;
        }
        if inserted.is_empty() || rec.deleted || hlc <= base_hlc {
            return ApplyOutcome::Ignored;
        }
        if contiguous_at_end && inserted.len() == segments.len() {
            ApplyOutcome::AppendPoints {
                id,
                from_index,
                segments: inserted,
            }
        } else {
            ApplyOutcome::Update {
                id,
                payload: rec.payload.clone(),
                layer: rec.layer,
                appended: rec.ordered_segments(),
                translation: rec.total_translation(),
            }
        }
    }

    /// State-based CRDT join: merges a remote `DocSnapshot` into `self`.
    ///
    /// Commutative, associative, and idempotent. Returns the exact list of
    /// `CollabOp`s representing the delta that changed local live state.
    pub fn merge_snapshot(&mut self, remote: &DocSnapshot) -> Vec<CollabOp> {
        let mut delta = Vec::new();

        self.vector_clock.merge(&remote.vector_clock);

        for (&id, remote_rec) in &remote.strokes {
            if remote_rec.last_hlc.peer_id != self.local_peer {
                self.clock.observe_remote(&remote_rec.last_hlc);
            }
            self.vector_clock.observe(
                remote_rec.last_hlc.peer_id,
                remote_rec.last_hlc.compact_stamp(),
            );
            if id.origin == self.local_peer && id.seq >= self.next_local_seq {
                self.next_local_seq = id.seq.saturating_add(1);
            }

            let local_rec = self
                .strokes
                .entry(id)
                .or_insert_with(|| StrokeRecord::blank(id));
            let (outcome, won) =
                local_rec.apply(remote_rec.created_hlc, remote_rec.fields.values().cloned());

            let mut new_translations = Vec::new();
            for (&hlc, &offset) in &remote_rec.translations {
                if hlc.peer_id != self.local_peer {
                    self.clock.observe_remote(&hlc);
                }
                self.vector_clock.observe(hlc.peer_id, hlc.compact_stamp());
                if local_rec.translations.insert(hlc, offset).is_none() {
                    new_translations.push((hlc, offset));
                    if hlc > local_rec.last_hlc {
                        local_rec.last_hlc = hlc;
                    }
                }
            }

            let mut new_appended = Vec::new();
            for (&(peer, idx), &(hlc, seg)) in &remote_rec.appended {
                if hlc.peer_id != self.local_peer {
                    self.clock.observe_remote(&hlc);
                }
                self.vector_clock.observe(hlc.peer_id, hlc.compact_stamp());
                if local_rec.appended.insert((peer, idx), (hlc, seg)).is_none() {
                    new_appended.push((idx, hlc, seg));
                    if hlc > local_rec.last_hlc {
                        local_rec.last_hlc = hlc;
                    }
                }
            }

            let hlc = local_rec.last_hlc;
            delta.extend(match outcome {
                ApplyOutcome::Insert { payload, layer, .. } => Some(CollabOp::Insert {
                    id,
                    payload,
                    layer,
                    hlc,
                }),
                ApplyOutcome::Delete { .. } => Some(CollabOp::Delete { id, hlc }),
                ApplyOutcome::Update { .. } => Some(CollabOp::Update {
                    id,
                    fields: won,
                    hlc,
                }),
                _ => None,
            });
            if !local_rec.deleted {
                for (t_hlc, [dx, dy]) in new_translations {
                    delta.push(CollabOp::Translate {
                        id,
                        dx,
                        dy,
                        hlc: t_hlc,
                    });
                }
                let base_hlc = local_rec.base_segments_hlc();
                for (idx, a_hlc, seg) in new_appended {
                    if a_hlc > base_hlc {
                        delta.push(CollabOp::AppendPoints {
                            id,
                            from_index: idx,
                            segments: vec![seg],
                            ephemeral: false,
                            hlc: a_hlc,
                        });
                    }
                }
            }
        }

        if let Some(remote_meta) = &remote.doc_meta {
            if remote_meta.last_hlc.peer_id != self.local_peer {
                self.clock.observe_remote(&remote_meta.last_hlc);
            }
            self.vector_clock.observe(
                remote_meta.last_hlc.peer_id,
                remote_meta.last_hlc.compact_stamp(),
            );

            let should_adopt = match &self.doc_meta {
                Some(local_meta) => remote_meta.last_hlc > local_meta.last_hlc,
                None => true,
            };

            if should_adopt {
                self.doc_meta = Some(remote_meta.clone());
                delta.push(CollabOp::UpdateDocMeta {
                    payload: remote_meta.payload.clone(),
                    hlc: remote_meta.last_hlc,
                });
            }
        }

        delta
    }

    /// Returns a canonical, HLC-sorted linearized operation log representing
    /// the converged state of all strokes (including tombstones) and document metadata.
    ///
    /// Replaying the returned ops sequentially onto a fresh `CollabDocState` is
    /// guaranteed to produce the exact same `canonical_hash()`.
    pub fn linear_history(&self) -> Vec<CollabOp> {
        let mut ops = Vec::with_capacity(self.strokes.len() + usize::from(self.doc_meta.is_some()));

        for rec in self.strokes.values() {
            let fields_hlc = rec
                .fields
                .values()
                .map(|f| f.hlc)
                .max()
                .unwrap_or(rec.last_hlc);
            ops.push(CollabOp::Update {
                id: rec.id,
                fields: merge::fields_to_patches(&rec.fields),
                hlc: fields_hlc,
            });
            for (&hlc, &[dx, dy]) in &rec.translations {
                ops.push(CollabOp::Translate {
                    id: rec.id,
                    dx,
                    dy,
                    hlc,
                });
            }
            for (&(_, idx), &(hlc, seg)) in &rec.appended {
                ops.push(CollabOp::AppendPoints {
                    id: rec.id,
                    from_index: idx,
                    segments: vec![seg],
                    ephemeral: false,
                    hlc,
                });
            }
        }

        if let Some(meta) = &self.doc_meta {
            ops.push(CollabOp::UpdateDocMeta {
                payload: meta.payload.clone(),
                hlc: meta.last_hlc,
            });
        }

        ops.sort_by_key(|op| op.hlc());
        ops
    }

    /// Exports a full serializable snapshot of the document state.
    pub fn export_snapshot(&self) -> DocSnapshot {
        DocSnapshot {
            strokes: self.strokes.clone(),
            doc_meta: self.doc_meta.clone(),
            vector_clock: self.vector_clock.clone(),
        }
    }

    /// Computes operations representing records whose latest update has not yet
    /// been observed by `remote_clock` (anti-entropy delta sync).
    pub fn compute_delta_since(&self, remote_clock: &VectorClock) -> Vec<CollabOp> {
        let mut ops = Vec::new();

        for record in self.strokes.values() {
            let fields: Vec<_> = record
                .fields
                .values()
                .filter(|f| remote_clock.get(f.hlc.peer_id) < f.hlc.compact_stamp())
                .cloned()
                .collect();
            if let Some(hlc) = fields.iter().map(|f| f.hlc).max() {
                ops.push(CollabOp::Update {
                    id: record.id,
                    fields,
                    hlc,
                });
            }
            for (&hlc, &[dx, dy]) in &record.translations {
                if remote_clock.get(hlc.peer_id) < hlc.compact_stamp() {
                    ops.push(CollabOp::Translate {
                        id: record.id,
                        dx,
                        dy,
                        hlc,
                    });
                }
            }
            for (&(_, idx), &(hlc, seg)) in &record.appended {
                if remote_clock.get(hlc.peer_id) < hlc.compact_stamp() {
                    ops.push(CollabOp::AppendPoints {
                        id: record.id,
                        from_index: idx,
                        segments: vec![seg],
                        ephemeral: false,
                        hlc,
                    });
                }
            }
        }

        if let Some(meta) = &self.doc_meta {
            let author = meta.last_hlc.peer_id;
            let stamp = meta.last_hlc.compact_stamp();
            if remote_clock.get(author) < stamp {
                ops.push(CollabOp::UpdateDocMeta {
                    payload: meta.payload.clone(),
                    hlc: meta.last_hlc,
                });
            }
        }

        // Sort deterministically by HLC so causal order is preserved when applied.
        ops.sort_by_key(|op| op.hlc());
        ops
    }

    /// Returns a stroke record by ID (including tombstones).
    pub fn get_stroke(&self, id: &CollabStrokeId) -> Option<&StrokeRecord> {
        self.strokes.get(id)
    }

    /// Iterates over all live (non-deleted) strokes in deterministic ID order.
    pub fn live_strokes(&self) -> impl Iterator<Item = &StrokeRecord> {
        self.strokes.values().filter(|r| !r.deleted)
    }

    /// Returns the number of live (non-deleted) strokes.
    pub fn live_stroke_count(&self) -> usize {
        self.strokes.values().filter(|r| !r.deleted).count()
    }

    /// Returns the underlying map of all stroke records (including tombstones).
    pub fn all_strokes(&self) -> &BTreeMap<CollabStrokeId, StrokeRecord> {
        &self.strokes
    }

    /// Total bytes held in stroke and document metadata payloads.
    pub fn payload_bytes(&self) -> usize {
        let meta = self.doc_meta.as_ref().map_or(0, |m| m.payload.len());
        self.strokes
            .values()
            .map(|r| r.payload.len())
            .sum::<usize>()
            + meta
    }

    /// Returns the current document metadata record, if set.
    pub fn doc_meta(&self) -> Option<&DocMetaRecord> {
        self.doc_meta.as_ref()
    }

    /// Computes a deterministic 64-bit FNV-1a hash of the converged CRDT state
    /// (live strokes, tombstones, layers, payloads, winning HLCs, and doc meta).
    ///
    /// Two peers that have converged to the same CRDT state are guaranteed to
    /// produce the exact same `canonical_hash()`, regardless of arrival order
    /// or process hash randomization.
    pub fn canonical_hash(&self) -> u64 {
        let mut h = Fnv1a64::new();

        h.write_u64(self.strokes.len() as u64);
        for (id, rec) in &self.strokes {
            h.write_u64(id.origin.0);
            h.write_u64(id.seq);
            h.write_u8(u8::from(rec.deleted));
            let fields = rec.fields_bytes();
            h.write_u64(fields.len() as u64);
            h.write_bytes(&fields);
            h.write_u64(rec.translations.len() as u64);
            for (&hlc, &[dx, dy]) in &rec.translations {
                h.write_u64(hlc.time_ms);
                h.write_u32(hlc.counter);
                h.write_u64(hlc.peer_id.0);
                h.write_f64(dx);
                h.write_f64(dy);
            }
            h.write_u64(rec.appended.len() as u64);
            for (&(peer, idx), &(hlc, seg)) in &rec.appended {
                h.write_u64(peer.0);
                h.write_u32(idx);
                h.write_u64(hlc.time_ms);
                h.write_u32(hlc.counter);
                h.write_u64(hlc.peer_id.0);
                h.write_segment(&seg);
            }
            h.write_u64(rec.last_hlc.time_ms);
            h.write_u32(rec.last_hlc.counter);
            h.write_u64(rec.last_hlc.peer_id.0);
        }

        match &self.doc_meta {
            Some(meta) => {
                h.write_u8(1);
                h.write_u64(meta.payload.len() as u64);
                h.write_bytes(&meta.payload);
                h.write_u64(meta.last_hlc.time_ms);
                h.write_u32(meta.last_hlc.counter);
                h.write_u64(meta.last_hlc.peer_id.0);
            }
            None => {
                h.write_u8(0);
            }
        }

        h.finish()
    }
}

/// Deterministic FNV-1a 64-bit hasher.
struct Fnv1a64(u64);

impl Fnv1a64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0100_0000_01b3;

    fn new() -> Self {
        Self(Self::OFFSET_BASIS)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(Self::PRIME);
        }
    }

    fn write_u8(&mut self, v: u8) {
        self.write_bytes(&[v]);
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_f64(&mut self, v: f64) {
        let normalized = if v == 0.0 { 0.0f64 } else { v };
        self.write_u64(normalized.to_bits());
    }

    fn write_element(&mut self, e: &WireElement) {
        self.write_f64(e.x);
        self.write_f64(e.y);
        self.write_f64(e.pressure);
    }

    fn write_segment(&mut self, s: &WireSegment) {
        match s {
            WireSegment::LineTo { end } => {
                self.write_u8(0);
                self.write_element(end);
            }
            WireSegment::QuadBezTo { cp, end } => {
                self.write_u8(1);
                self.write_f64(cp[0]);
                self.write_f64(cp[1]);
                self.write_element(end);
            }
            WireSegment::CubBezTo { cp1, cp2, end } => {
                self.write_u8(2);
                self.write_f64(cp1[0]);
                self.write_f64(cp1[1]);
                self.write_f64(cp2[0]);
                self.write_f64(cp2[1]);
                self.write_element(end);
            }
        }
    }

    fn finish(self) -> u64 {
        self.0
    }
}

/// An entry in a peer's local undo/redo history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoEntry {
    Inserted {
        id: CollabStrokeId,
        payload: Vec<u8>,
        layer: i32,
    },
    Updated {
        id: CollabStrokeId,
        old_payload: Vec<u8>,
        old_layer: i32,
        new_payload: Vec<u8>,
        new_layer: i32,
    },
    Deleted {
        id: CollabStrokeId,
        old_payload: Vec<u8>,
        old_layer: i32,
    },
    DocMetaChanged {
        old_payload: Vec<u8>,
        new_payload: Vec<u8>,
    },
}

/// Per-peer undo/redo stack that emits compensating `CollabOp`s with fresh HLCs.
///
/// Only tracks the local user's own edits so local Undo/Redo never reverts
/// another collaborator's strokes.
#[derive(Debug, Clone, Default)]
pub struct LocalUndoTracker {
    undo_stack: Vec<UndoEntry>,
    redo_stack: Vec<UndoEntry>,
}

impl LocalUndoTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn record_insert(&mut self, id: CollabStrokeId, payload: Vec<u8>, layer: i32) {
        self.undo_stack
            .push(UndoEntry::Inserted { id, payload, layer });
        self.redo_stack.clear();
    }

    pub fn record_update(
        &mut self,
        id: CollabStrokeId,
        old_payload: Vec<u8>,
        old_layer: i32,
        new_payload: Vec<u8>,
        new_layer: i32,
    ) {
        self.undo_stack.push(UndoEntry::Updated {
            id,
            old_payload,
            old_layer,
            new_payload,
            new_layer,
        });
        self.redo_stack.clear();
    }

    pub fn record_delete(&mut self, id: CollabStrokeId, old_payload: Vec<u8>, old_layer: i32) {
        self.undo_stack.push(UndoEntry::Deleted {
            id,
            old_payload,
            old_layer,
        });
        self.redo_stack.clear();
    }

    pub fn record_doc_meta(&mut self, old_payload: Vec<u8>, new_payload: Vec<u8>) {
        self.undo_stack.push(UndoEntry::DocMetaChanged {
            old_payload,
            new_payload,
        });
        self.redo_stack.clear();
    }

    /// Undoes the most recent local action, applying the compensating op to `state`
    /// with a fresh HLC and returning it for broadcast to peers.
    pub fn undo(&mut self, state: &mut CollabDocState) -> Option<CollabOp> {
        let entry = self.undo_stack.pop()?;
        let op = match &entry {
            UndoEntry::Inserted { id, .. } => state.local_delete(*id),
            UndoEntry::Updated {
                id,
                old_payload,
                old_layer,
                new_payload,
                new_layer,
            } => state.local_update_from(*id, new_payload, *new_layer, old_payload, *old_layer),
            UndoEntry::Deleted {
                id,
                old_payload,
                old_layer,
            } => state.local_restore(*id, old_payload.clone(), *old_layer),
            UndoEntry::DocMetaChanged { old_payload, .. } => {
                state.local_update_doc_meta(old_payload.clone())
            }
        };
        self.redo_stack.push(entry);
        Some(op)
    }

    /// Redoes the most recently undone local action, applying the forward op to `state`
    /// with a fresh HLC and returning it for broadcast to peers.
    pub fn redo(&mut self, state: &mut CollabDocState) -> Option<CollabOp> {
        let entry = self.redo_stack.pop()?;
        let op = match &entry {
            UndoEntry::Inserted { id, payload, layer } => {
                state.local_restore(*id, payload.clone(), *layer)
            }
            UndoEntry::Updated {
                id,
                old_payload,
                old_layer,
                new_payload,
                new_layer,
            } => state.local_update_from(*id, old_payload, *old_layer, new_payload, *new_layer),
            UndoEntry::Deleted { id, .. } => state.local_delete(*id),
            UndoEntry::DocMetaChanged { new_payload, .. } => {
                state.local_update_doc_meta(new_payload.clone())
            }
        };
        self.undo_stack.push(entry);
        Some(op)
    }
}
