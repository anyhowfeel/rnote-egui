//! High-level diagram operations that coordinate [`DiagramNode`]s and [`DiagramConnector`]s
//! inside a [`crate::StrokeStore`].

use super::*;
use crate::store::{StrokeKey, StrokeStore};
use crate::strokes::Stroke;
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rnote_compose::Transformable;
use std::collections::{HashMap, HashSet};

/// Collects a snapshot map of all non-trashed [`DiagramNode`]s in `store`, keyed by [`DiagramId`].
pub fn collect_diagram_nodes(store: &StrokeStore) -> HashMap<DiagramId, DiagramNode> {
    let mut map = HashMap::new();
    for key in store.stroke_keys_unordered() {
        if let Some(Stroke::DiagramNode(node)) = store.get_stroke_ref(key) {
            map.insert(node.id, node.clone());
        }
    }
    map
}

/// Finds the [`StrokeKey`] and reference to a [`DiagramNode`] by its stable [`DiagramId`].
pub fn find_node_by_diagram_id(
    store: &StrokeStore,
    id: DiagramId,
) -> Option<(StrokeKey, &DiagramNode)> {
    for key in store.stroke_keys_unordered() {
        if let Some(Stroke::DiagramNode(node)) = store.get_stroke_ref(key) {
            if node.id == id {
                return Some((key, node));
            }
        }
    }
    None
}

/// Reroutes every [`DiagramConnector`] in `store` attached to any node in `moved_diagram_ids`,
/// updating its geometry, spatial tree entry, and marking its rendering dirty.
///
/// Returns the list of updated connector [`StrokeKey`]s.
pub fn reroute_connectors_for_nodes(
    store: &mut StrokeStore,
    moved_diagram_ids: &[DiagramId],
) -> Vec<StrokeKey> {
    if moved_diagram_ids.is_empty() {
        return Vec::new();
    }
    let moved_set: HashSet<DiagramId> = moved_diagram_ids.iter().copied().collect();
    let nodes_map = collect_diagram_nodes(store);

    let connector_keys: Vec<StrokeKey> = store
        .stroke_keys_unordered()
        .into_iter()
        .filter(|&key| {
            matches!(
                store.get_stroke_ref(key),
                Some(Stroke::DiagramConnector(conn))
                    if conn.start.attached_node_id().is_some_and(|id| moved_set.contains(&id))
                    || conn.end.attached_node_id().is_some_and(|id| moved_set.contains(&id))
            )
        })
        .collect();

    for &key in &connector_keys {
        if let Some(Stroke::DiagramConnector(conn)) = store.get_stroke_mut(key) {
            conn.recompute_route_from_map(&nodes_map);
        }
        store.update_geometry_for_stroke(key);
    }

    connector_keys
}

/// Reroutes every [`DiagramConnector`] in `store` (useful after bulk loads or undo/redo).
pub fn reroute_all_connectors(store: &mut StrokeStore) -> Vec<StrokeKey> {
    let nodes_map = collect_diagram_nodes(store);
    let connector_keys: Vec<StrokeKey> = store
        .stroke_keys_unordered()
        .into_iter()
        .filter(|&key| matches!(store.get_stroke_ref(key), Some(Stroke::DiagramConnector(_))))
        .collect();

    for &key in &connector_keys {
        if let Some(Stroke::DiagramConnector(conn)) = store.get_stroke_mut(key) {
            conn.recompute_route_from_map(&nodes_map);
        }
        store.update_geometry_for_stroke(key);
    }

    connector_keys
}

/// Translates the given node keys by `delta` and automatically reroutes all attached connectors.
/// Returns all affected connector keys.
pub fn move_nodes_and_reroute(
    store: &mut StrokeStore,
    node_keys: &[StrokeKey],
    delta: Vector2,
) -> Vec<StrokeKey> {
    let mut moved_ids = Vec::new();
    for &key in node_keys {
        if let Some(Stroke::DiagramNode(node)) = store.get_stroke_mut(key) {
            node.translate(delta);
            moved_ids.push(node.id);
        }
        store.update_geometry_for_stroke(key);
    }
    reroute_connectors_for_nodes(store, &moved_ids)
}

/// Updates a node's bounding box (resize) and automatically reroutes all attached connectors.
pub fn resize_node_and_reroute(
    store: &mut StrokeStore,
    node_key: StrokeKey,
    new_bounds: Aabb,
) -> Vec<StrokeKey> {
    let mut moved_id = None;
    if let Some(Stroke::DiagramNode(node)) = store.get_stroke_mut(node_key) {
        node.bounds = new_bounds;
        moved_id = Some(node.id);
    }
    store.update_geometry_for_stroke(node_key);
    if let Some(id) = moved_id {
        reroute_connectors_for_nodes(store, &[id])
    } else {
        Vec::new()
    }
}

/// Hit-tests all non-trashed [`DiagramNode`] ports in `store` within `radius` of `point`.
/// Returns the closest `(DiagramId, PortId, PortAnchor)` if within `radius`.
pub fn hit_test_port(
    store: &StrokeStore,
    point: Vector2,
    radius: f64,
) -> Option<(DiagramId, PortId, PortAnchor)> {
    let mut best: Option<(DiagramId, PortId, PortAnchor, f64)> = None;
    for key in store.stroke_keys_unordered() {
        if let Some(Stroke::DiagramNode(node)) = store.get_stroke_ref(key) {
            let (port_id, anchor, dist) = node.nearest_port(point);
            if dist <= radius && best.as_ref().is_none_or(|b| dist < b.3) {
                best = Some((node.id, port_id, anchor, dist));
            }
        }
    }
    best.map(|(id, pid, anchor, _)| (id, pid, anchor))
}

/// Hit-tests non-trashed [`DiagramNode`]s at `point`, preferring higher `z_index` / topmost rendered order.
pub fn hit_test_node(store: &StrokeStore, point: Vector2) -> Option<(StrokeKey, DiagramId)> {
    let keys = store.stroke_keys_as_rendered();
    let mut best: Option<(StrokeKey, DiagramId, i32)> = None;
    for key in keys.into_iter().rev() {
        if let Some(Stroke::DiagramNode(node)) = store.get_stroke_ref(key) {
            if node.contains_point(point) {
                if best.as_ref().is_none_or(|b| node.z_index >= b.2) {
                    best = Some((key, node.id, node.z_index));
                }
            }
        }
    }
    best.map(|(k, id, _)| (k, id))
}

/// Computes smart alignment & equal-spacing snap guides for `moving_bounds` against all other
/// non-trashed [`DiagramNode`]s in `store` (excluding `ignore_keys`).
pub fn compute_store_snap_guides(
    store: &StrokeStore,
    moving_bounds: Aabb,
    ignore_keys: &[StrokeKey],
    threshold: f64,
) -> SnapResult {
    let ignore: HashSet<StrokeKey> = ignore_keys.iter().copied().collect();
    let others: Vec<Aabb> = store
        .stroke_keys_unordered()
        .into_iter()
        .filter(|k| !ignore.contains(k))
        .filter_map(|k| match store.get_stroke_ref(k) {
            Some(Stroke::DiagramNode(node)) => Some(node.bounds),
            _ => None,
        })
        .collect();
    compute_snap_guides(moving_bounds, &others, threshold)
}

/// Lucidchart-style quick-add: spawns a new [`DiagramNode`] offset from `source_id`'s `port`
/// by `gap`, and creates an orthogonal [`DiagramConnector`] linking them.
///
/// Returns `Some((new_node_key, new_node_id, connector_key, connector_id))` if `source_id` exists.
pub fn quick_add_connected_node(
    store: &mut StrokeStore,
    source_id: DiagramId,
    port: PortId,
    new_shape: DiagramShapeKind,
    gap: f64,
) -> Option<(StrokeKey, DiagramId, StrokeKey, DiagramId)> {
    let (_, src_node) = find_node_by_diagram_id(store, source_id)?;
    let src_clone = src_node.clone();
    let anchor = src_clone.port_anchor(port);
    let new_size = new_shape.default_size();

    // Place new node center along anchor normal so its facing edge is `gap` away from `anchor.pos`
    let offset_dist = gap.max(24.0)
        + (anchor.normal.x.abs() * new_size.x * 0.5)
        + (anchor.normal.y.abs() * new_size.y * 0.5);
    let new_center = anchor.pos + anchor.normal * offset_dist;

    let mut new_node = DiagramNode::new(new_shape, new_center, new_size);
    // Inherit theme colors from source node for visual cohesion
    new_node.style.fill_color = src_clone.style.fill_color;
    new_node.style.stroke_color = src_clone.style.stroke_color;
    new_node.text_style.color = src_clone.text_style.color;

    let new_node_id = new_node.id;
    let target_port = port.opposite();
    let connector = DiagramConnector::between_node_ports(&src_clone, port, &new_node, target_port);
    let connector_id = connector.id;

    let new_node_key = store.insert_stroke(Stroke::DiagramNode(new_node), None);
    let connector_key = store.insert_stroke(Stroke::DiagramConnector(connector), None);

    Some((new_node_key, new_node_id, connector_key, connector_id))
}

/// Aligns the given [`DiagramNode`] keys in `store` and automatically reroutes attached connectors.
pub fn align_store_nodes(
    store: &mut StrokeStore,
    node_keys: &[StrokeKey],
    mode: AlignMode,
) -> Vec<StrokeKey> {
    let valid: Vec<(StrokeKey, Aabb)> = node_keys
        .iter()
        .filter_map(|&k| match store.get_stroke_ref(k) {
            Some(Stroke::DiagramNode(n)) => Some((k, n.bounds)),
            _ => None,
        })
        .collect();
    if valid.len() < 2 {
        return Vec::new();
    }
    let boxes: Vec<Aabb> = valid.iter().map(|(_, b)| *b).collect();
    let deltas = align_bounds(&boxes, mode);

    let mut moved_ids = Vec::new();
    for ((key, _), delta) in valid.into_iter().zip(deltas) {
        if delta.length() > 1e-9 {
            if let Some(Stroke::DiagramNode(node)) = store.get_stroke_mut(key) {
                node.translate(delta);
                moved_ids.push(node.id);
            }
            store.update_geometry_for_stroke(key);
        }
    }
    reroute_connectors_for_nodes(store, &moved_ids)
}

/// Distributes the given [`DiagramNode`] keys in `store` evenly along `axis` and reroutes connectors.
pub fn distribute_store_nodes(
    store: &mut StrokeStore,
    node_keys: &[StrokeKey],
    axis: DistributeAxis,
) -> Vec<StrokeKey> {
    let valid: Vec<(StrokeKey, Aabb)> = node_keys
        .iter()
        .filter_map(|&k| match store.get_stroke_ref(k) {
            Some(Stroke::DiagramNode(n)) => Some((k, n.bounds)),
            _ => None,
        })
        .collect();
    if valid.len() < 3 {
        return Vec::new();
    }
    let boxes: Vec<Aabb> = valid.iter().map(|(_, b)| *b).collect();
    let deltas = distribute_bounds(&boxes, axis);

    let mut moved_ids = Vec::new();
    for ((key, _), delta) in valid.into_iter().zip(deltas) {
        if delta.length() > 1e-9 {
            if let Some(Stroke::DiagramNode(node)) = store.get_stroke_mut(key) {
                node.translate(delta);
                moved_ids.push(node.id);
            }
            store.update_geometry_for_stroke(key);
        }
    }
    reroute_connectors_for_nodes(store, &moved_ids)
}
