//! Field-level conflict-free merge of stroke payloads.
//!
//! A stroke is a set of last-writer-wins registers keyed by JSON path. Objects are
//! flattened into leaf paths, arrays and scalars are atomic leaves, a payload that is
//! not a JSON object is one opaque leaf at the root path. Liveness (`deleted`), the
//! layer and the creation stamp are registers under reserved `\0` keys. Registers join
//! by greatest `Hlc` (peer id breaks ties through the `Hlc` order), so any delivery
//! order, duplication or snapshot merge converges. Edits never change liveness, so a
//! delete wins unless a later restore, and edits to a deleted stroke are kept hidden.
//! Limit: text is a scalar leaf, concurrent edits of the same label resolve to one writer.

use crate::clock::{Hlc, PeerId};
use crate::crdt::{ApplyOutcome, CollabOp, CollabStrokeId, StrokeRecord};
use base64::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub type Path = Vec<String>;
pub type Fields = BTreeMap<Path, FieldPatch>;

pub const LAYER_KEY: &str = "\0layer";
pub const DELETED_KEY: &str = "\0deleted";
pub const CREATED_KEY: &str = "\0created";
pub const ZERO_HLC: Hlc = Hlc::new(0, 0, PeerId(0));

/// One register write: `path` becomes `value` (or is removed) as of `hlc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldPatch {
    pub path: Path,
    pub value: Value,
    pub removed: bool,
    pub hlc: Hlc,
}

impl FieldPatch {
    fn set(path: Path, value: Value, hlc: Hlc) -> Self {
        Self {
            path,
            value,
            removed: false,
            hlc,
        }
    }

    fn meta(key: &str, value: Value, hlc: Hlc) -> Self {
        Self::set(vec![key.to_owned()], value, hlc)
    }
}

fn is_meta(path: &[String]) -> bool {
    path.first().is_some_and(|s| s.starts_with('\0'))
}

fn is_valid_meta(path: &[String]) -> bool {
    matches!(path, [k] if [LAYER_KEY, DELETED_KEY, CREATED_KEY].contains(&k.as_str()))
}

/// Joins `p` into `fields`; returns whether it changed the register.
pub fn insert_field(fields: &mut Fields, p: FieldPatch) -> bool {
    if is_meta(&p.path) && !is_valid_meta(&p.path) {
        return false;
    }
    let earliest_wins = p.path.as_slice() == [CREATED_KEY.to_owned()];
    match fields.get_mut(&p.path) {
        Some(cur) => {
            let wins = if earliest_wins {
                p.hlc < cur.hlc
            } else if p.hlc == cur.hlc {
                (p.removed, serde_json::to_vec(&p.value).unwrap_or_default())
                    > (
                        cur.removed,
                        serde_json::to_vec(&cur.value).unwrap_or_default(),
                    )
            } else {
                p.hlc > cur.hlc
            };
            if wins {
                *cur = p;
            }
            wins
        }
        None => {
            fields.insert(p.path.clone(), p);
            true
        }
    }
}

fn flatten(prefix: &mut Path, obj: &Map<String, Value>, out: &mut BTreeMap<Path, Value>) {
    for (k, v) in obj {
        if k.starts_with('\0') {
            continue;
        }
        prefix.push(k.clone());
        match v {
            Value::Object(o) if !o.is_empty() => flatten(prefix, o, out),
            _ => {
                out.insert(prefix.clone(), v.clone());
            }
        }
        prefix.pop();
    }
}

fn leaves(payload: &[u8]) -> BTreeMap<Path, Value> {
    let mut out = BTreeMap::new();
    match serde_json::from_slice::<Value>(payload) {
        Ok(Value::Object(o)) => flatten(&mut Vec::new(), &o, &mut out),
        _ => {
            out.insert(Vec::new(), Value::String(BASE64_STANDARD.encode(payload)));
        }
    }
    out
}

/// Writes every leaf of `payload` at `hlc`.
pub fn set_all(payload: &[u8], hlc: Hlc) -> Vec<FieldPatch> {
    leaves(payload)
        .into_iter()
        .map(|(p, v)| FieldPatch::set(p, v, hlc))
        .collect()
}

fn values_equal(a: &Value, b: &Value) -> bool {
    if a == b {
        return true;
    }
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-6,
        _ => false,
    }
}

/// Leaf-level changes turning `old` into `new`, all stamped `hlc`.
pub fn diff(old: &[u8], new: &[u8], hlc: Hlc) -> Vec<FieldPatch> {
    let (old, new) = (leaves(old), leaves(new));
    let mut out: Vec<_> = new
        .iter()
        .filter(|(p, v)| old.get(*p).is_none_or(|ov| !values_equal(ov, v)))
        .map(|(p, v)| FieldPatch::set(p.clone(), v.clone(), hlc))
        .collect();
    out.extend(
        old.keys()
            .filter(|p| !new.contains_key(*p))
            .map(|p| FieldPatch {
                path: p.clone(),
                value: Value::Null,
                removed: true,
                hlc,
            }),
    );
    out
}

/// An ancestor written later than `hlc` replaces everything below it.
fn shadowed(fields: &Fields, path: &[String], hlc: Hlc) -> bool {
    (0..path.len()).any(|i| fields.get(&path[..i]).is_some_and(|a| a.hlc > hlc))
}

fn object_mut(v: &mut Value) -> &mut Map<String, Value> {
    if !v.is_object() {
        *v = Value::Object(Map::new());
    }
    match v {
        Value::Object(m) => m,
        _ => unreachable!(),
    }
}

/// Deterministic payload bytes for a register set, ignoring liveness.
pub fn materialize(fields: &Fields) -> Vec<u8> {
    let mut root = Value::Object(Map::new());
    for (path, f) in fields {
        if f.removed || is_meta(path) || shadowed(fields, path, f.hlc) {
            continue;
        }
        let Some((last, parents)) = path.split_last() else {
            root = f.value.clone();
            continue;
        };
        let mut cur = &mut root;
        for seg in parents {
            cur = object_mut(cur)
                .entry(seg.clone())
                .or_insert_with(|| Value::Object(Map::new()));
        }
        object_mut(cur).insert(last.clone(), f.value.clone());
    }
    match root {
        Value::String(s) => BASE64_STANDARD.decode(s).unwrap_or_default(),
        v => serde_json::to_vec(&v).unwrap_or_default(),
    }
}

fn layer_patch(layer: i32, hlc: Hlc) -> FieldPatch {
    FieldPatch::meta(LAYER_KEY, Value::from(layer), hlc)
}

fn deleted_patch(deleted: bool, hlc: Hlc) -> FieldPatch {
    FieldPatch::meta(DELETED_KEY, Value::Bool(deleted), hlc)
}

pub fn insert_patches(payload: &[u8], layer: i32, hlc: Hlc) -> Vec<FieldPatch> {
    let mut p = set_all(payload, hlc);
    p.push(layer_patch(layer, hlc));
    p.push(deleted_patch(false, hlc));
    p
}

/// Restore revives at `hlc`; its payload only fills registers nobody has written.
pub fn restore_patches(payload: &[u8], layer: i32, hlc: Hlc) -> Vec<FieldPatch> {
    let mut p = set_all(payload, ZERO_HLC);
    p.push(layer_patch(layer, ZERO_HLC));
    p.push(deleted_patch(false, hlc));
    p
}

pub fn delete_patches(hlc: Hlc) -> Vec<FieldPatch> {
    vec![deleted_patch(true, hlc)]
}

/// Patch of the leaf and layer changes `(base, base_layer) -> (payload, layer)`.
pub fn update_patches(
    base: &[u8],
    base_layer: i32,
    payload: &[u8],
    layer: i32,
    hlc: Hlc,
) -> Vec<FieldPatch> {
    let mut p = diff(base, payload, hlc);
    if layer != base_layer {
        p.push(layer_patch(layer, hlc));
    }
    p
}

/// A whole-state update where every leaf is written at `hlc`.
pub fn full_update(id: CollabStrokeId, payload: &[u8], layer: i32, hlc: Hlc) -> CollabOp {
    let mut fields = set_all(payload, hlc);
    fields.push(layer_patch(layer, hlc));
    CollabOp::Update { id, fields, hlc }
}

pub fn fields_to_patches(fields: &Fields) -> Vec<FieldPatch> {
    fields.values().cloned().collect()
}

pub mod fields_serde {
    use super::{FieldPatch, Fields, insert_field};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(fields: &Fields, s: S) -> Result<S::Ok, S::Error> {
        fields.values().collect::<Vec<_>>().serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Fields, D::Error> {
        let mut fields = Fields::new();
        for p in Vec::<FieldPatch>::deserialize(d)? {
            insert_field(&mut fields, p);
        }
        Ok(fields)
    }
}

impl StrokeRecord {
    /// A record with no registers; invisible until a write makes it live.
    pub fn blank(id: CollabStrokeId) -> Self {
        Self {
            id,
            payload: Vec::new(),
            layer: 0,
            deleted: true,
            last_hlc: ZERO_HLC,
            created_hlc: ZERO_HLC,
            fields: Fields::new(),
            translations: BTreeMap::new(),
            appended: BTreeMap::new(),
        }
    }

    fn meta_value(&self, key: &str) -> Option<&Value> {
        let f = self.fields.get([key.to_owned()].as_slice())?;
        (!f.removed).then_some(&f.value)
    }

    /// Payload and layer from the registers, whether or not the stroke is deleted.
    pub fn data(&self) -> (Vec<u8>, i32) {
        let layer = self
            .meta_value(LAYER_KEY)
            .and_then(Value::as_i64)
            .and_then(|n| i32::try_from(n).ok())
            .unwrap_or(0);
        (materialize(&self.fields), layer)
    }

    /// Recomputes the derived view (`payload`, `layer`, `deleted`, stamps) from the registers.
    pub fn refresh(&mut self) {
        self.deleted = self
            .meta_value(DELETED_KEY)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        (self.payload, self.layer) = if self.deleted {
            (Vec::new(), 0)
        } else {
            self.data()
        };
        self.last_hlc = self
            .fields
            .values()
            .map(|f| f.hlc)
            .chain(self.translations.keys().copied())
            .chain(self.appended.values().map(|(h, _)| *h))
            .max()
            .unwrap_or(ZERO_HLC);
        self.created_hlc = self
            .fields
            .get([CREATED_KEY.to_owned()].as_slice())
            .map_or(self.last_hlc, |f| f.hlc);
    }

    /// Joins `patches` (an op stamped `op_hlc`) and reports the visible change.
    /// Returns the patches that changed a register.
    pub fn apply(
        &mut self,
        op_hlc: Hlc,
        patches: impl IntoIterator<Item = FieldPatch>,
    ) -> (ApplyOutcome, Vec<FieldPatch>) {
        let before = (!self.deleted).then(|| (self.payload.clone(), self.layer));
        let created = FieldPatch::meta(CREATED_KEY, Value::Null, op_hlc);
        let won: Vec<_> = std::iter::once(created)
            .chain(patches)
            .filter(|p| insert_field(&mut self.fields, p.clone()))
            .collect();
        self.refresh();
        let after = (self.payload.clone(), self.layer);
        let outcome = match (before, self.deleted) {
            (None, false) => ApplyOutcome::Insert {
                id: self.id,
                payload: after.0,
                layer: after.1,
                appended: self.ordered_segments(),
                translation: self.total_translation(),
            },
            (Some(_), true) => ApplyOutcome::Delete { id: self.id },
            (Some(b), false) if b != after => ApplyOutcome::Update {
                id: self.id,
                payload: after.0,
                layer: after.1,
                appended: self.ordered_segments(),
                translation: self.total_translation(),
            },
            _ => ApplyOutcome::Ignored,
        };
        (outcome, won)
    }

    /// Serialized registers, identical on every converged peer.
    pub fn fields_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&self.fields.values().collect::<Vec<_>>()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(t: u64, p: u64) -> Hlc {
        Hlc::new(t, 0, PeerId(p))
    }

    fn rec_with(patches: Vec<FieldPatch>, hlc: Hlc) -> StrokeRecord {
        let mut r = StrokeRecord::blank(CollabStrokeId::new(PeerId(1), 1));
        r.apply(hlc, patches);
        r
    }

    fn json(r: &StrokeRecord) -> Value {
        serde_json::from_slice(&r.payload).unwrap()
    }

    #[test]
    fn diff_emits_only_changed_leaves_and_removals() {
        let old = br#"{"a":{"x":1,"y":2},"pts":[1,2],"gone":true}"#;
        let new = br#"{"a":{"x":1,"y":3},"pts":[1,2,3]}"#;
        let mut paths: Vec<_> = diff(old, new, h(1, 1))
            .into_iter()
            .map(|p| (p.path.join("/"), p.removed))
            .collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                ("a/y".into(), false),
                ("gone".into(), true),
                ("pts".into(), false)
            ]
        );
    }

    #[test]
    fn disjoint_fields_both_survive_in_either_order() {
        let base = br#"{"pos":[0,0],"color":"red","label":"a"}"#;
        let mv = diff(base, br#"{"pos":[5,5],"color":"red","label":"a"}"#, h(2, 1));
        let col = diff(
            base,
            br#"{"pos":[0,0],"color":"blue","label":"a"}"#,
            h(2, 2),
        );
        let mut a = rec_with(insert_patches(base, 0, h(1, 1)), h(1, 1));
        let mut b = a.clone();
        a.apply(h(2, 1), mv.clone());
        a.apply(h(2, 2), col.clone());
        b.apply(h(2, 2), col);
        b.apply(h(2, 1), mv);
        assert_eq!(a.fields, b.fields);
        assert_eq!(
            json(&a),
            serde_json::json!({"pos":[5,5],"color":"blue","label":"a"})
        );
    }

    #[test]
    fn same_field_highest_hlc_then_peer_wins() {
        let base = br#"{"c":"red"}"#;
        let mut a = rec_with(insert_patches(base, 0, h(1, 1)), h(1, 1));
        a.apply(h(2, 1), diff(base, br#"{"c":"x"}"#, h(2, 1)));
        a.apply(h(2, 2), diff(base, br#"{"c":"y"}"#, h(2, 2)));
        assert_eq!(json(&a)["c"], "y");
    }

    #[test]
    fn delete_wins_over_later_edit_until_restore() {
        let base = br#"{"c":"red"}"#;
        let mut r = rec_with(insert_patches(base, 0, h(1, 1)), h(1, 1));
        r.apply(h(2, 1), delete_patches(h(2, 1)));
        let (out, _) = r.apply(h(3, 2), diff(base, br#"{"c":"blue"}"#, h(3, 2)));
        assert!(r.deleted && out == ApplyOutcome::Ignored && r.payload.is_empty());
        let (out, _) = r.apply(h(4, 1), restore_patches(base, 0, h(4, 1)));
        assert!(matches!(out, ApplyOutcome::Insert { .. }));
        assert_eq!(json(&r)["c"], "blue");
    }

    #[test]
    fn newer_ancestor_shadows_stale_descendants() {
        let mut r = rec_with(set_all(br#"{"a":{"x":1,"y":2}}"#, h(1, 1)), h(1, 1));
        r.apply(
            h(2, 2),
            diff(br#"{"a":{"x":1,"y":2}}"#, br#"{"a":5}"#, h(2, 2)),
        );
        assert_eq!(json(&r), serde_json::json!({"a":5}));
        r.apply(h(3, 1), set_all(br#"{"a":{"x":9}}"#, h(3, 1)));
        assert_eq!(json(&r), serde_json::json!({"a":{"x":9}}));
    }

    #[test]
    fn opaque_payload_round_trips() {
        let r = rec_with(insert_patches(b"\xff not json", 4, h(1, 1)), h(1, 1));
        assert_eq!(r.payload, b"\xff not json");
        assert_eq!(r.layer, 4);
    }

    #[test]
    fn untrusted_meta_paths_are_rejected() {
        let mut f = Fields::new();
        let bad = FieldPatch::set(vec!["\0evil".into()], Value::Null, h(1, 1));
        assert!(!insert_field(&mut f, bad));
        assert!(f.is_empty());
    }
}
