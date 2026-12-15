//! Bridges `panels::diagram` Lucidchart UI with `rnote-engine::diagram` strokes and operations.

use eframe::egui::{self, Color32, Pos2, Rect};
use parry2d_f64::bounding_volume::Aabb;
use parry2d_f64::math::Vector2;
use rnote_compose::Color;
use rnote_compose::shapes::Shapeable;
use std::time::Instant;

use rnote_engine::diagram::node::NodeTextStyle;
use rnote_engine::diagram::{
    AlignMode, ArrowheadStyle, ConnectorEndpoint, ConnectorRouting, ConnectorStyle,
    DiagramConnector, DiagramId, DiagramNode, DiagramShapeKind as EngShapeKind,
    DiagramThemePreset as EngThemePreset, DistributeAxis, LabelPlacement, LabelStyle, NodeStyle,
    PortId, SnapAxis, SnapGuideKind, routing,
};
use rnote_engine::pens::PenStyle;
use rnote_engine::store::StrokeKey;
use rnote_engine::strokes::Stroke;
use rnote_engine::{Engine, WidgetFlags};

use crate::panels::diagram::{
    CanvasDiagramOverlayState, ConnectorPreview, DiagramAlignOp, DiagramArrowhead,
    DiagramConnectorStyle, DiagramDistributeOp, DiagramNodeStyle, DiagramPortSide,
    DiagramResizeHandle, DiagramRoutingMode, DiagramTemplateKind,
    DiagramThemePreset as UiThemePreset, DiagramUiAction, DiagramUiState, DiagramZOrderOp,
    InlineTextEditState, OverlayNodeInfo, SmartGuideKind, SmartGuideLine,
};
use crate::panels::model::{from_color32, to_color32};

/// Active interactive gesture on the diagram canvas overlay.
#[derive(Debug, Clone)]
enum ActiveDrag {
    ConnectFromPort {
        source_node_id: DiagramId,
        source_port: PortId,
    },
    ResizeNode {
        node_key: StrokeKey,
        handle: DiagramResizeHandle,
        orig_bounds: Aabb,
        start_doc: Vector2,
    },
    ResizeText {
        stroke_key: StrokeKey,
        handle: DiagramResizeHandle,
        orig_bounds: Aabb,
        orig_font_size: f64,
        start_doc: Vector2,
    },
    MoveNode {
        node_keys: Vec<StrokeKey>,
        start_doc: Vector2,
        orig_primary_bounds: Option<Aabb>,
        applied_delta: Vector2,
    },
    Marquee {
        start_doc: Vector2,
        current_doc: Vector2,
    },
    MoveConnectorEndpoint {
        conn_key: StrokeKey,
        is_start: bool,
    },
    BendConnectorMidpoint {
        conn_key: StrokeKey,
    },
    MoveConnectorLabel {
        conn_key: StrokeKey,
        slot: LabelPlacement,
    },
    MoveConnectorSegment {
        conn_key: StrokeKey,
        points: Vec<Vector2>,
        index: usize,
    },
}

const GRID_SNAP_STEP: f64 = 24.0;

#[derive(Default)]
pub struct DiagramController {
    /// The item whose label is being typed.
    editing: Option<StrokeKey>,
    /// Edits not yet in the undo history.
    unrecorded: bool,
    pub ui: DiagramUiState,
    pub overlay: CanvasDiagramOverlayState,
    cached_nodes: Vec<(StrokeKey, DiagramId, Rect, bool, String)>,
    last_selection_keys: Vec<StrokeKey>,
    /// The style chosen for new shapes, if any.
    new_shape_style: Option<DiagramNodeStyle>,
    pending_label: Option<(DiagramId, bool, LabelPlacement, String)>,
    /// What the style menus showed before the edit being applied.
    shown_node_style: DiagramNodeStyle,
    shown_connector_style: DiagramConnectorStyle,
    active_drag: Option<ActiveDrag>,
}

impl DiagramController {
    pub fn is_mode_active(&self) -> bool {
        self.ui.diagram_mode
    }

    pub fn set_mode_active(&mut self, active: bool) {
        self.ui.diagram_mode = active;
        if active {
            self.ui.inspector_visible = true;
        }
    }

    /// Returns `true` when diagramming owns pointer input on `canvas` so ink drawing must be suppressed.
    pub fn wants_pointer_input(&self, ctx: &egui::Context, canvas: Rect) -> bool {
        if self.active_drag.is_some()
            || self.overlay.inline_edit.is_some()
            || self.ui.dragging_shape.is_some()
        {
            return true;
        }

        let pointer_pos = ctx
            .pointer_hover_pos()
            .or_else(|| ctx.pointer_interact_pos());

        let Some(pos) = pointer_pos else {
            return false;
        };

        if self.ui.diagram_mode && canvas.contains(pos) {
            return true;
        }

        // Even outside diagram mode, hovering a resize handle, port, or quick-add button
        // of a selected/hovered diagram node claims pointer input.
        self.is_over_overlay_control(pos)
    }

    fn is_over_overlay_control(&self, pos: Pos2) -> bool {
        // 1. Resize handles on selection bounding box
        if let Some(bounds) = self.overlay.selection_bounds {
            for handle in DiagramResizeHandle::ALL
                .into_iter()
                .filter(|h| h.is_corner(bounds))
            {
                let hit = Rect::from_center_size(handle.pos(bounds), egui::Vec2::splat(14.0));
                if hit.contains(pos) {
                    return true;
                }
            }
        }

        // 2. Anchor port dots on selected & hovered nodes
        for node in &self.overlay.selected_nodes {
            for side in DiagramPortSide::ALL {
                let hit = Rect::from_center_size(side.dot_pos(node.rect), egui::Vec2::splat(18.0));
                if hit.contains(pos) {
                    return true;
                }
            }
        }
        if let Some(hovered) = self.overlay.hovered_node {
            for side in DiagramPortSide::ALL {
                let hit =
                    Rect::from_center_size(side.dot_pos(hovered.rect), egui::Vec2::splat(18.0));
                if hit.contains(pos) {
                    return true;
                }
            }
        }

        false
    }

    /// Refresh overlay state (ports, selection bounds, resize handles, inspector flags) from the engine.
    pub fn sync_overlay_from_engine(&mut self, engine: &Engine, canvas: Rect) {
        let transform = engine.camera.transform();
        let doc_to_screen = |pt: Vector2| -> Pos2 {
            let p = transform.transform_point2(pt);
            Pos2::new(canvas.min.x + p.x as f32, canvas.min.y + p.y as f32)
        };

        let (snapshot, selected_conn_count) = engine.diagram_nodes_snapshot();
        self.cached_nodes.clear();
        let mut selected_nodes = Vec::new();
        let mut union_screen: Option<Rect> = None;

        for (key, id, b, selected, label) in snapshot {
            let min_s = doc_to_screen(Vector2::new(b.mins.x, b.mins.y));
            let max_s = doc_to_screen(Vector2::new(b.maxs.x, b.maxs.y));
            let rect = Rect::from_two_pos(min_s, max_s);
            if selected {
                selected_nodes.push(OverlayNodeInfo { id, rect });
                union_screen = Some(match union_screen {
                    Some(u) => u.union(rect),
                    None => rect,
                });
            }
            self.cached_nodes.push((key, id, rect, selected, label));
        }

        let selected_node_count = selected_nodes.len();
        self.overlay.selected_nodes = selected_nodes;
        // Resize handles act on one shape.
        self.overlay.selection_bounds = union_screen.filter(|_| selected_node_count == 1);
        self.overlay.show_quick_add = selected_node_count == 1;
        self.ui.inspector.has_node_selection = selected_node_count > 0;
        self.ui.inspector.has_connector_selection = selected_conn_count > 0;
        self.overlay.selected_ink = engine
            .diagram_selected_ink_bounds()
            .into_iter()
            .map(|b| Rect::from_two_pos(doc_to_screen(b.mins), doc_to_screen(b.maxs)))
            .collect();
        // Also expose corner resize handles when a single standalone TextStroke is selected.
        if selected_node_count == 0
            && selected_conn_count == 0
            && self.overlay.selected_ink.len() == 1
        {
            let movable = engine.diagram_selected_movable_keys();
            if movable.len() == 1
                && matches!(
                    engine.collab_get_stroke(movable[0]),
                    Some(Stroke::TextStroke(_))
                )
            {
                self.overlay.selection_bounds = Some(self.overlay.selected_ink[0]);
            }
        }
        self.ui.inspector.selection_count =
            selected_node_count + selected_conn_count + self.overlay.selected_ink.len();

        // Keep the active inline text editor glued to the zoomed/panned shape or connector.
        if let Some(edit) = &mut self.overlay.inline_edit {
            if !edit.is_connector {
                if let Some((_, _, rect, _, _)) = self
                    .cached_nodes
                    .iter()
                    .find(|(_, id, _, _, _)| *id == edit.target_id)
                {
                    edit.screen_rect = *rect;
                }
            } else {
                for (ckey, cid, pts, _) in engine.diagram_selected_connectors_snapshot() {
                    if cid == edit.target_id
                        && pts.len() >= 2
                        && let Some(Stroke::DiagramConnector(c)) = engine.collab_get_stroke(ckey)
                        && let Some(at) = c.label_point_at(edit.slot)
                    {
                        let half = c.label_half_size(edit.slot);
                        let min_rect =
                            Rect::from_center_size(doc_to_screen(at), egui::vec2(140.0, 32.0));
                        let s0 = doc_to_screen(at - half);
                        let s1 = doc_to_screen(at + half);
                        edit.screen_rect = Rect::from_two_pos(s0, s1).expand(14.0).union(min_rect);
                        break;
                    }
                }
            }
        }

        // Sync inspector style from the newly selected diagram node/connector.
        // Runs before the menus can change it.
        self.shown_node_style = self.ui.inspector.node_style;
        self.shown_connector_style = self.ui.inspector.connector_style;
        let cur_sel = engine.collab_selection_keys();
        if cur_sel != self.last_selection_keys {
            self.last_selection_keys = cur_sel;
            if let Some((node_opt, conn_opt)) = engine.diagram_selected_style_snapshot() {
                if let Some(node) = node_opt {
                    self.ui.inspector.node_style = node_style_to_ui(&node);
                }
                if let Some(conn) = conn_opt {
                    self.ui.inspector.connector_style = connector_style_to_ui(&conn);
                }
            }
            self.shown_node_style = self.ui.inspector.node_style;
            self.shown_connector_style = self.ui.inspector.connector_style;
        }
    }

    /// Handle canvas pointer & keyboard interactions for diagram mode (click-to-select, Shift multi-select,
    /// drag-to-move with smart guides & grid snap, marquee selection, resize, drag-from-port with
    /// quick-create, double-click inline edit, Delete/Escape/Arrow keys).
    pub fn handle_canvas_pointer(
        &mut self,
        ui: &mut egui::Ui,
        canvas: Rect,
        engine: &mut Engine,
    ) -> WidgetFlags {
        let mut flags = WidgetFlags::default();
        let ctx = ui.ctx().clone();
        let pointer_pos = ctx
            .pointer_hover_pos()
            .or_else(|| ctx.pointer_interact_pos());
        let primary_pressed = ctx.input(|i| i.pointer.primary_pressed());
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        let primary_released = ctx.input(|i| i.pointer.primary_released());
        let double_clicked = ctx.input(|i| {
            i.pointer
                .button_double_clicked(egui::PointerButton::Primary)
        });
        let modifiers = ctx.input(|i| i.modifiers);

        let inv = engine.camera.transform().inverse();
        let screen_to_doc = |pos: Pos2| -> Vector2 {
            let local = Vector2::new((pos.x - canvas.min.x) as f64, (pos.y - canvas.min.y) as f64);
            inv.transform_point2(local)
        };
        let transform = engine.camera.transform();
        let doc_to_screen = |pt: Vector2| -> Pos2 {
            let p = transform.transform_point2(pt);
            Pos2::new(canvas.min.x + p.x as f32, canvas.min.y + p.y as f32)
        };
        let zoom = engine.camera.total_zoom().max(0.1);

        // Ignore pointer hits that land on a floating inspector/popup layer above the canvas.
        let pointer_blocked_by_popup = pointer_pos.is_some_and(|pos| {
            ctx.layer_id_at(pos)
                .is_some_and(|layer| layer != ui.layer_id() && layer.order >= egui::Order::Middle)
        });

        // Update hovered node for port reveal.
        // Connect dots would sit on top of a selected arrow's handles.
        let editing_arrow =
            self.ui.inspector.has_connector_selection && !self.ui.inspector.has_node_selection;
        // Outside diagram mode, hover dots would swallow ink near shapes.
        let editing_arrow = editing_arrow || !self.ui.diagram_mode;
        self.overlay.hovered_node = if pointer_blocked_by_popup || editing_arrow {
            None
        } else {
            pointer_pos.and_then(|pos| {
                if !canvas.contains(pos) {
                    return None;
                }
                self.cached_nodes
                    .iter()
                    .rev()
                    .find(|(_, _, rect, _, _)| rect.expand(26.0).contains(pos))
                    .map(|(_, id, rect, _, _)| OverlayNodeInfo {
                        id: *id,
                        rect: *rect,
                    })
            })
        };

        // The Selector pen keeps its own box, which would stay behind when shapes move here.
        if self.ui.diagram_mode && engine.current_pen_style_w_override() == PenStyle::Selector {
            let selection = engine.collab_selection_keys();
            flags |= engine.change_pen_style(PenStyle::Brush);
            for key in selection {
                engine.diagram_toggle_select(key);
            }
            flags.redraw = true;
        }

        // Right-drag pans.
        if self.ui.diagram_mode
            && ctx.input(|i| i.pointer.secondary_down())
            && let Some(pos) = pointer_pos.filter(|p| canvas.contains(*p))
        {
            ctx.set_cursor_icon(egui::CursorIcon::None);
            let hand = "icon://pan-grabbing";
            // The hot spot is the palm, in the middle of the image.
            egui::Area::new(egui::Id::NULL.with("pan_cursor"))
                .order(egui::Order::Tooltip)
                .interactable(false)
                .fixed_pos(pos - egui::Vec2::splat(12.0))
                .show(&ctx, |ui| {
                    ui.add(egui::Image::new(hand).fit_to_exact_size(egui::Vec2::splat(24.0)));
                });
        }
        let (secondary_down, press_origin, drag_delta) = ctx.input(|i| {
            (
                i.pointer.secondary_down(),
                i.pointer.press_origin(),
                i.pointer.delta(),
            )
        });
        if self.ui.diagram_mode
            && secondary_down
            && drag_delta != egui::Vec2::ZERO
            && press_origin.is_some_and(|p| canvas.contains(p))
        {
            let delta = Vector2::new(drag_delta.x.into(), drag_delta.y.into());
            flags |= engine.camera_set_offset_expand(engine.camera.offset() - delta);
            flags.redraw = true;
        }

        // While typing, show the cursor over the rendered label and let clicks place it.
        if let Some(edit) = self.overlay.inline_edit.clone()
            && let Some(key) = self.editing
        {
            let clicked_outside_edit = primary_pressed
                && !pointer_blocked_by_popup
                && pointer_pos.is_some_and(|pos| !edit.screen_rect.expand(8.0).contains(pos));
            if clicked_outside_edit {
                engine.diagram_set_label(edit.target_id, edit.is_connector, edit.slot, edit.text);
                self.overlay.inline_edit = None;
                self.editing = None;
                self.unrecorded = true;
                flags.store_modified = true;
                flags.redraw = true;
            } else {
                if primary_down
                    && let Some(pos) = pointer_pos.filter(|p| edit.screen_rect.contains(*p))
                    && let Some(index) =
                        engine.diagram_label_hit(key, edit.slot, screen_to_doc(pos))
                {
                    let anchor = if primary_pressed {
                        index
                    } else {
                        edit.cursor[1]
                    };
                    if let Some(active_edit) = &mut self.overlay.inline_edit {
                        active_edit.set_cursor = Some([index, anchor]);
                    }
                }
                if let Some(label) = engine.diagram_label_caret(key, edit.slot, edit.cursor) {
                    let accent = Color32::from_rgb(0x0D, 0x99, 0xFF);
                    let painter = ui.painter().with_clip_rect(canvas);
                    for r in label.selection {
                        let rect = Rect::from_two_pos(
                            doc_to_screen(Vector2::new(r.x0, r.y0)),
                            doc_to_screen(Vector2::new(r.x1, r.y1)),
                        );
                        painter.rect_filled(rect, 0, accent.gamma_multiply(0.3));
                    }
                    let [top, bottom] = label.caret.map(doc_to_screen);
                    painter.line_segment([top, bottom], egui::Stroke::new(1.5, accent));
                }
                return flags;
            }
        }

        // Keyboard shortcuts (when egui text fields don't own keyboard focus).
        if !crate::panels::shortcuts::text_field_focused(&ctx) {
            let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            if esc {
                if self.active_drag.is_some() {
                    self.active_drag = None;
                    self.overlay.active_connector_preview = None;
                    self.overlay.smart_guides.clear();
                    flags.redraw = true;
                } else if self.ui.inspector.selection_count > 0 {
                    engine.diagram_deselect_all();
                    flags.redraw = true;
                }
            }

            let dup = self.ui.diagram_mode
                && (self.ui.inspector.has_node_selection
                    || self.ui.inspector.has_connector_selection)
                && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::D));
            if dup {
                flags |= engine.duplicate_selection();
            }
        }

        // Double-click on a diagram node or connector opens inline text editing.
        if double_clicked && self.ui.diagram_mode && !pointer_blocked_by_popup {
            if let Some(pos) = pointer_pos {
                if canvas.contains(pos) && !self.is_over_overlay_control(pos) {
                    let doc_pos = screen_to_doc(pos);
                    if let Some((key, _)) = engine.diagram_hit_test(doc_pos, 10.0 / zoom) {
                        self.active_drag = None;
                        self.overlay.smart_guides.clear();
                        let slot = match engine.collab_get_stroke(key) {
                            Some(Stroke::DiagramConnector(c)) => c.nearest_label_placement(doc_pos),
                            _ => LabelPlacement::Middle,
                        };
                        if self.open_label_editor(engine, key, slot, None, canvas) {
                            flags.redraw = true;
                            return flags;
                        }
                    }
                }
            }
        }

        // Paint selection handles on any selected connectors (start, end, midpoint bend handle)
        // and check if the user grabs one of them on primary_pressed.
        let selected_connectors = engine.diagram_selected_connectors_snapshot();
        if !selected_connectors.is_empty() {
            let accent = Color32::from_rgb(0x0D, 0x99, 0xFF);
            let painter = ui.painter().with_clip_rect(canvas);
            for (ckey, _cid, pts, routing) in &selected_connectors {
                if pts.len() < 2 {
                    continue;
                }
                let screen_pts: Vec<Pos2> = pts.iter().map(|&p| doc_to_screen(p)).collect();
                let line = egui::Stroke::new(1.5, accent);
                if *routing == ConnectorRouting::Curved && screen_pts.len() == 4 {
                    painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
                        [screen_pts[0], screen_pts[1], screen_pts[2], screen_pts[3]],
                        false,
                        Color32::TRANSPARENT,
                        line,
                    ));
                } else if let Some(Stroke::DiagramConnector(conn)) = engine.collab_get_stroke(*ckey)
                {
                    let path = routing::build_rounded_polyline_path(pts, conn.corner_radius);
                    let mut drawn = Vec::new();
                    kurbo::flatten(path, 0.25 / zoom, |el| {
                        if let kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) = el {
                            drawn.push(doc_to_screen(Vector2::new(p.x, p.y)));
                        }
                    });
                    painter.add(egui::Shape::line(drawn, line));
                }
                let free = self.active_drag.is_none() && !pointer_blocked_by_popup;
                let mut grabbed = None;
                let mut handle = |rect: Rect, radius: u8, cursor, drag: ActiveDrag| {
                    let hovered = pointer_pos.is_some_and(|p| rect.expand(4.0).contains(p));
                    if hovered && free {
                        ctx.set_cursor_icon(cursor);
                        if primary_pressed {
                            grabbed = Some(drag);
                        }
                    }
                    painter.rect(
                        rect,
                        radius,
                        if hovered {
                            accent.gamma_multiply(0.3)
                        } else {
                            Color32::WHITE
                        },
                        line,
                        egui::StrokeKind::Middle,
                    );
                };

                if *routing == ConnectorRouting::Orthogonal {
                    for (index, seg) in screen_pts.windows(2).enumerate() {
                        let delta = seg[1] - seg[0];
                        if delta.length() < 32.0 {
                            continue;
                        }
                        let (size, cursor) = if delta.x.abs() > delta.y.abs() {
                            (egui::vec2(22.0, 8.0), egui::CursorIcon::ResizeVertical)
                        } else {
                            (egui::vec2(8.0, 22.0), egui::CursorIcon::ResizeHorizontal)
                        };
                        handle(
                            Rect::from_center_size(seg[0] + delta * 0.5, size),
                            4,
                            cursor,
                            ActiveDrag::MoveConnectorSegment {
                                conn_key: *ckey,
                                points: pts.clone(),
                                index,
                            },
                        );
                    }
                } else if let Some(Stroke::DiagramConnector(conn)) = engine.collab_get_stroke(*ckey)
                    && let Some(mid) = conn.midpoint()
                {
                    handle(
                        Rect::from_center_size(doc_to_screen(mid), egui::Vec2::splat(7.0)),
                        4,
                        egui::CursorIcon::Move,
                        ActiveDrag::BendConnectorMidpoint { conn_key: *ckey },
                    );
                }
                // Endpoints last, so they win over a segment handle.
                for (pt, is_start) in [
                    (screen_pts[0], true),
                    (screen_pts[screen_pts.len() - 1], false),
                ] {
                    handle(
                        Rect::from_center_size(pt, egui::Vec2::splat(9.0)),
                        1,
                        egui::CursorIcon::Grab,
                        ActiveDrag::MoveConnectorEndpoint {
                            conn_key: *ckey,
                            is_start,
                        },
                    );
                }
                // The label wins over the bend handles beneath it.
                if let Some(Stroke::DiagramConnector(conn)) = engine.collab_get_stroke(*ckey) {
                    for slot in LabelPlacement::ALL {
                        if conn.label_at(slot).is_empty() {
                            continue;
                        }
                        let Some(at) = conn.label_point_at(slot) else {
                            continue;
                        };
                        let half = conn.label_half_size(slot);
                        let size = egui::vec2(half.x as f32, half.y as f32) * (zoom as f32) * 1.2;
                        let rect = Rect::from_center_size(doc_to_screen(at), size);
                        if free && pointer_pos.is_some_and(|p| rect.contains(p)) {
                            ctx.set_cursor_icon(egui::CursorIcon::Grab);
                            if primary_pressed {
                                grabbed = Some(ActiveDrag::MoveConnectorLabel {
                                    conn_key: *ckey,
                                    slot,
                                });
                            }
                        }
                    }
                }
                if grabbed.is_some() {
                    self.active_drag = grabbed;
                }
            }
        }

        // Primary press inside canvas: select node/connector, start MoveNode or Marquee.
        if primary_pressed
            && self.active_drag.is_none()
            && !double_clicked
            && !pointer_blocked_by_popup
            && self.ui.diagram_mode
        {
            if let Some(pos) = pointer_pos {
                if canvas.contains(pos) && !self.is_over_overlay_control(pos) {
                    let doc_pos = screen_to_doc(pos);
                    match engine.diagram_hit_test(doc_pos, 10.0 / zoom) {
                        Some((key, false)) => {
                            if modifiers.shift {
                                engine.diagram_toggle_select(key);
                            } else if !engine.collab_selection_keys().contains(&key) {
                                engine.diagram_select_single(key);
                            }
                            let node_keys = engine.diagram_selected_movable_keys();
                            if !node_keys.is_empty() && !modifiers.shift {
                                let orig_primary_bounds =
                                    engine.collab_get_stroke(node_keys[0]).map(|s| match s {
                                        Stroke::DiagramNode(node) => node.bounds,
                                        other => other.bounds(),
                                    });
                                self.active_drag = Some(ActiveDrag::MoveNode {
                                    node_keys,
                                    start_doc: doc_pos,
                                    orig_primary_bounds,
                                    applied_delta: Vector2::ZERO,
                                });
                            }
                            self.sync_overlay_from_engine(engine, canvas);
                            flags.redraw = true;
                        }
                        Some((key, true)) => {
                            if modifiers.shift {
                                engine.diagram_toggle_select(key);
                            } else {
                                engine.diagram_select_single(key);
                            }
                            self.sync_overlay_from_engine(engine, canvas);
                            flags.redraw = true;
                        }
                        None => {
                            if !modifiers.shift {
                                engine.diagram_deselect_all();
                                self.sync_overlay_from_engine(engine, canvas);
                            }
                            self.active_drag = Some(ActiveDrag::Marquee {
                                start_doc: doc_pos,
                                current_doc: doc_pos,
                            });
                            flags.redraw = true;
                        }
                    }
                }
            }
        }

        // Show grab cursor when hovering a diagram node body in diagram mode.
        if self.ui.diagram_mode && self.active_drag.is_none() && !pointer_blocked_by_popup {
            if let Some(pos) = pointer_pos {
                if canvas.contains(pos) && !self.is_over_overlay_control(pos) {
                    if self
                        .cached_nodes
                        .iter()
                        .rev()
                        .any(|(_, _, rect, _, _)| rect.contains(pos))
                    {
                        ctx.set_cursor_icon(egui::CursorIcon::Grab);
                    }
                }
            }
        }

        // Continue / finish active drag gestures.
        if let Some(drag) = self.active_drag.clone() {
            match drag {
                ActiveDrag::ConnectFromPort {
                    source_node_id,
                    source_port,
                } => {
                    ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
                    if let Some(pos) = pointer_pos {
                        let start_pos = self
                            .cached_nodes
                            .iter()
                            .find(|(_, id, _, _, _)| *id == source_node_id)
                            .map(|(_, _, rect, _, _)| {
                                port_screen_pos(*rect, to_ui_port(source_port))
                            })
                            .unwrap_or(pos);

                        let mut snapped_target = None;
                        let mut target_attach: Option<(DiagramId, PortId)> = None;
                        for (_, id, rect, _, _) in self.cached_nodes.iter().rev() {
                            if rect.expand(28.0).contains(pos) {
                                let side = nearest_ui_port(*rect, pos);
                                // A loop back to the same shape needs a second port.
                                if *id == source_node_id && side == to_ui_port(source_port) {
                                    continue;
                                }
                                snapped_target = Some(port_screen_pos(*rect, side));
                                target_attach = Some((*id, from_ui_port(side)));
                                break;
                            }
                        }

                        self.overlay.active_connector_preview = Some(ConnectorPreview {
                            source_node_id,
                            source_port: to_ui_port(source_port),
                            start_pos,
                            end_pos: snapped_target.unwrap_or(pos),
                            routing_mode: self.ui.inspector.connector_style.routing_mode,
                            snapped_target,
                        });

                        if primary_released || !primary_down {
                            if let Some((tid, tport)) = target_attach {
                                flags |= self.create_connector(
                                    engine,
                                    ConnectorEndpoint::Attached {
                                        node_id: source_node_id,
                                        port: source_port,
                                    },
                                    ConnectorEndpoint::Attached {
                                        node_id: tid,
                                        port: tport,
                                    },
                                );
                            } else if start_pos.distance(pos) > 28.0 {
                                flags |= self.create_connector(
                                    engine,
                                    ConnectorEndpoint::Attached {
                                        node_id: source_node_id,
                                        port: source_port,
                                    },
                                    ConnectorEndpoint::Free(screen_to_doc(pos)),
                                );
                            }
                            self.overlay.active_connector_preview = None;
                            self.active_drag = None;
                        }
                    } else if primary_released || !primary_down {
                        self.overlay.active_connector_preview = None;
                        self.active_drag = None;
                    }
                }
                ActiveDrag::ResizeNode {
                    node_key,
                    handle,
                    orig_bounds,
                    start_doc,
                } => {
                    ctx.set_cursor_icon(handle.cursor_icon());
                    if let Some(pos) = pointer_pos {
                        let cur_doc = screen_to_doc(pos);
                        let mut delta = cur_doc - start_doc;
                        if self.ui.inspector.snap_to_grid {
                            delta.x = (delta.x / GRID_SNAP_STEP).round() * GRID_SNAP_STEP;
                            delta.y = (delta.y / GRID_SNAP_STEP).round() * GRID_SNAP_STEP;
                        }
                        let new_bounds = apply_resize_handle(orig_bounds, handle, delta);
                        engine.diagram_resize_node(node_key, new_bounds);
                        flags.redraw = true;
                        flags.store_modified = true;
                    }
                    if primary_released || !primary_down {
                        self.active_drag = None;
                    }
                }
                ActiveDrag::ResizeText {
                    stroke_key,
                    handle,
                    orig_bounds,
                    orig_font_size,
                    start_doc,
                } => {
                    ctx.set_cursor_icon(handle.cursor_icon());
                    if let Some(pos) = pointer_pos {
                        let cur_doc = screen_to_doc(pos);
                        let mut delta = cur_doc - start_doc;
                        if self.ui.inspector.snap_to_grid {
                            delta.x = (delta.x / GRID_SNAP_STEP).round() * GRID_SNAP_STEP;
                            delta.y = (delta.y / GRID_SNAP_STEP).round() * GRID_SNAP_STEP;
                        }
                        let new_bounds = apply_resize_handle(orig_bounds, handle, delta);
                        engine.diagram_resize_text(
                            stroke_key,
                            new_bounds,
                            orig_bounds,
                            orig_font_size,
                        );
                        flags.redraw = true;
                        flags.store_modified = true;
                    }
                    if primary_released || !primary_down {
                        self.active_drag = None;
                    }
                }
                ActiveDrag::MoveNode {
                    node_keys,
                    start_doc,
                    orig_primary_bounds,
                    mut applied_delta,
                } => {
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                    if let Some(pos) =
                        pointer_pos.filter(|_| ctx.input(|i| i.pointer.is_decidedly_dragging()))
                    {
                        let cur_doc = screen_to_doc(pos);
                        let mut target_total_delta = cur_doc - start_doc;
                        self.overlay.smart_guides.clear();

                        if let Some(orig_bounds) = orig_primary_bounds {
                            // Optional 24px grid snap
                            if self.ui.inspector.snap_to_grid {
                                let cand_min = orig_bounds.mins + target_total_delta;
                                let snapped_x =
                                    (cand_min.x / GRID_SNAP_STEP).round() * GRID_SNAP_STEP;
                                let snapped_y =
                                    (cand_min.y / GRID_SNAP_STEP).round() * GRID_SNAP_STEP;
                                target_total_delta = Vector2::new(
                                    snapped_x - orig_bounds.mins.x,
                                    snapped_y - orig_bounds.mins.y,
                                );
                            }

                            // Smart alignment & equal-spacing guides
                            if self.ui.inspector.snap_to_guides && !node_keys.is_empty() {
                                let candidate = Aabb::new(
                                    (orig_bounds.mins + target_total_delta).into(),
                                    (orig_bounds.maxs + target_total_delta).into(),
                                );
                                let snap = engine.diagram_snap_guides(
                                    &node_keys,
                                    candidate,
                                    8.0 / engine.camera.total_zoom().max(0.2),
                                );
                                target_total_delta += snap.delta;
                                for g in snap.guides {
                                    let p0 = match g.axis {
                                        SnapAxis::Vertical => {
                                            doc_to_screen(Vector2::new(g.coord, g.span_start))
                                        }
                                        SnapAxis::Horizontal => {
                                            doc_to_screen(Vector2::new(g.span_start, g.coord))
                                        }
                                    };
                                    let p1 = match g.axis {
                                        SnapAxis::Vertical => {
                                            doc_to_screen(Vector2::new(g.coord, g.span_end))
                                        }
                                        SnapAxis::Horizontal => {
                                            doc_to_screen(Vector2::new(g.span_end, g.coord))
                                        }
                                    };
                                    self.overlay.smart_guides.push(SmartGuideLine {
                                        kind: match g.kind {
                                            SnapGuideKind::Alignment => SmartGuideKind::Alignment,
                                            SnapGuideKind::EqualSpacing => SmartGuideKind::Spacing,
                                        },
                                        start: p0,
                                        end: p1,
                                        badge_text: g.label,
                                    });
                                }
                            }
                        }

                        let step_delta = target_total_delta - applied_delta;
                        if step_delta.length_squared() > 1e-6 {
                            engine.diagram_move_nodes(&node_keys, step_delta);
                            applied_delta = target_total_delta;
                            flags.redraw = true;
                            flags.store_modified = true;
                        }
                        self.active_drag = Some(ActiveDrag::MoveNode {
                            node_keys,
                            start_doc,
                            orig_primary_bounds,
                            applied_delta,
                        });
                    }
                    if primary_released || !primary_down {
                        self.overlay.smart_guides.clear();
                        self.active_drag = None;
                    }
                }
                ActiveDrag::Marquee {
                    start_doc,
                    mut current_doc,
                } => {
                    if let Some(pos) = pointer_pos {
                        current_doc = screen_to_doc(pos);
                    }
                    let p0 = doc_to_screen(start_doc);
                    let p1 = doc_to_screen(current_doc);
                    let marquee_rect = Rect::from_two_pos(p0, p1);
                    if marquee_rect.width() > 2.0 || marquee_rect.height() > 2.0 {
                        let accent = Color32::from_rgb(0x0D, 0x99, 0xFF);
                        let painter = ui.painter().with_clip_rect(canvas);
                        painter.rect(
                            marquee_rect,
                            egui::CornerRadius::same(2),
                            accent.gamma_multiply(0.12),
                            egui::Stroke::new(1.2, accent),
                            egui::StrokeKind::Inside,
                        );
                    }

                    if primary_released || !primary_down {
                        if (current_doc - start_doc).length() > 3.0 {
                            let sel_aabb = Aabb::new(
                                [
                                    start_doc.x.min(current_doc.x),
                                    start_doc.y.min(current_doc.y),
                                ]
                                .into(),
                                [
                                    start_doc.x.max(current_doc.x),
                                    start_doc.y.max(current_doc.y),
                                ]
                                .into(),
                            );
                            engine.diagram_select_in_rect(sel_aabb);
                            self.sync_overlay_from_engine(engine, canvas);
                            flags.redraw = true;
                        }
                        self.active_drag = None;
                    } else {
                        self.active_drag = Some(ActiveDrag::Marquee {
                            start_doc,
                            current_doc,
                        });
                    }
                }
                ActiveDrag::MoveConnectorEndpoint { conn_key, is_start } => {
                    if let Some(pos) = pointer_pos {
                        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                        // Snap to nearest node port if hovering near any node, else free doc position
                        let mut free = screen_to_doc(pos);
                        if self.ui.inspector.snap_to_guides
                            && let Some(Stroke::DiagramConnector(conn)) =
                                engine.collab_get_stroke(conn_key)
                        {
                            let other = if is_start {
                                conn.cached_points.last()
                            } else {
                                conn.cached_points.first()
                            };
                            let anchors: Vec<Vector2> =
                                other.into_iter().chain(&conn.waypoints).copied().collect();
                            free = routing::snap_to_anchors(free, &anchors, 8.0 / zoom);
                        }
                        let mut endpoint = ConnectorEndpoint::Free(free);
                        for (_, id, rect, _, _) in self.cached_nodes.iter().rev() {
                            if rect.expand(28.0).contains(pos) {
                                let side = nearest_ui_port(*rect, pos);
                                let snap_pt = port_screen_pos(*rect, side);
                                let accent = Color32::from_rgb(0x0D, 0x99, 0xFF);
                                ui.painter().circle_filled(
                                    snap_pt,
                                    10.0,
                                    accent.gamma_multiply(0.25),
                                );
                                ui.painter().circle(
                                    snap_pt,
                                    5.5,
                                    accent,
                                    egui::Stroke::new(2.0, Color32::WHITE),
                                );
                                endpoint = ConnectorEndpoint::Attached {
                                    node_id: *id,
                                    port: from_ui_port(side),
                                };
                                break;
                            }
                        }
                        engine.diagram_update_connector_endpoint(conn_key, is_start, endpoint);
                        flags.redraw = true;
                        flags.store_modified = true;
                    }
                    if primary_released || !primary_down {
                        self.active_drag = None;
                    }
                }
                ActiveDrag::MoveConnectorSegment {
                    conn_key,
                    points,
                    index,
                } => {
                    if let Some(pos) = pointer_pos
                        && ctx.input(|i| i.pointer.is_decidedly_dragging())
                    {
                        let mut to = screen_to_doc(pos);
                        if self.ui.inspector.snap_to_guides {
                            to = routing::snap_segment_target(&points, index, to, 8.0 / zoom);
                        }
                        engine.diagram_move_connector_segment(conn_key, &points, index, to);
                        flags.redraw = true;
                        flags.store_modified = true;
                    }
                    if primary_released || !primary_down {
                        self.active_drag = None;
                    }
                }
                ActiveDrag::MoveConnectorLabel { conn_key, slot } => {
                    if let Some(Stroke::DiagramConnector(conn)) = engine.collab_get_stroke(conn_key)
                    {
                        let accent = Color32::from_rgb(0x0D, 0x99, 0xFF).gamma_multiply(0.4);
                        for placement in LabelPlacement::ALL {
                            if let Some(at) = conn.label_point_at(placement) {
                                ui.painter().circle_filled(doc_to_screen(at), 5.0, accent);
                            }
                        }
                    }
                    if let Some(pos) = pointer_pos
                        && ctx.input(|i| i.pointer.is_decidedly_dragging())
                    {
                        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                        let slot =
                            engine.diagram_move_connector_label(conn_key, slot, screen_to_doc(pos));
                        self.active_drag = Some(ActiveDrag::MoveConnectorLabel { conn_key, slot });
                        flags.redraw = true;
                        flags.store_modified = true;
                    }
                    if primary_released || !primary_down {
                        self.active_drag = None;
                    }
                }
                ActiveDrag::BendConnectorMidpoint { conn_key } => {
                    if let Some(pos) = pointer_pos
                        && ctx.input(|i| i.pointer.is_decidedly_dragging())
                    {
                        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                        let mut doc_pt = screen_to_doc(pos);
                        if self.ui.inspector.snap_to_grid {
                            doc_pt.x = (doc_pt.x / GRID_SNAP_STEP).round() * GRID_SNAP_STEP;
                            doc_pt.y = (doc_pt.y / GRID_SNAP_STEP).round() * GRID_SNAP_STEP;
                        }
                        engine.diagram_set_connector_waypoint(conn_key, Some(doc_pt));
                        flags.redraw = true;
                        flags.store_modified = true;
                    }
                    if primary_released || !primary_down {
                        self.active_drag = None;
                    }
                }
            }
        }

        flags
    }

    /// Execute actions emitted by the Shape Library, Floating Inspector, or Canvas Overlay.
    pub fn handle_actions(
        &mut self,
        actions: Vec<DiagramUiAction>,
        canvas: Rect,
        engine: &mut Engine,
    ) -> WidgetFlags {
        let mut flags = WidgetFlags::default();
        let inv = engine.camera.transform().inverse();
        let screen_to_doc = |pos: Pos2| -> Vector2 {
            let local = Vector2::new((pos.x - canvas.min.x) as f64, (pos.y - canvas.min.y) as f64);
            inv.transform_point2(local)
        };

        for action in actions {
            match action {
                DiagramUiAction::SelectShape(kind) => {
                    let center = engine.camera.viewport().center();
                    flags |= self.insert_shape_at(engine, kind, Vector2::new(center.x, center.y));
                }
                DiagramUiAction::BeginDragShape(_) => {}
                DiagramUiAction::DropShapeAt { kind, screen_pos } => {
                    if canvas.contains(screen_pos) {
                        let doc_pos = screen_to_doc(screen_pos);
                        flags |= self.insert_shape_at(engine, kind, doc_pos);
                    }
                }
                DiagramUiAction::InsertTemplate(template) => {
                    let center = engine.camera.viewport().center();
                    flags |=
                        self.insert_template(engine, template, Vector2::new(center.x, center.y));
                }
                DiagramUiAction::ApplyThemePreset(preset) => {
                    let eng_preset = to_eng_preset(preset);
                    let stroke_col = eng_preset.to_node_style().stroke_color;
                    let text_col = from_color32(preset.colors().text);
                    if engine.collab_selection_keys().is_empty() {
                        let mut sample = DiagramNode::default();
                        sample.apply_preset(eng_preset);
                        self.new_shape_style = Some(node_style_to_ui(&sample));
                    }
                    engine.diagram_mutate_selected_nodes(|node| {
                        node.apply_preset(eng_preset);
                        node.text_style.color = text_col;
                    });
                    engine.diagram_mutate_selected_connectors(|conn| {
                        conn.stroke_color = stroke_col;
                    });
                    // Reload the inspector, or its next change would undo the preset.
                    self.last_selection_keys.clear();
                    flags.redraw = true;
                    flags.store_modified = true;
                }
                DiagramUiAction::UpdateNodeStyle(style) => {
                    if engine.collab_selection_keys().is_empty() {
                        self.new_shape_style = Some(style);
                    }
                    let shown = std::mem::replace(&mut self.shown_node_style, style);
                    engine.diagram_mutate_selected_nodes(|node| {
                        apply_ui_node_style(node, &changed_node_style(node, &shown, &style));
                    });
                    flags.redraw = true;
                    flags.store_modified = true;
                }
                DiagramUiAction::UpdateConnectorStyle(style) => {
                    let shown = std::mem::replace(&mut self.shown_connector_style, style);
                    let background = engine.document.config.background.color;
                    engine.diagram_mutate_selected_connectors(|conn| {
                        let merged = changed_connector_style(conn, &shown, &style);
                        let arrows = (conn.start_arrow, conn.end_arrow);
                        apply_ui_connector_style(conn, &merged);
                        // The menu has fewer arrowheads than the engine; keep untouched ones.
                        if shown.start_arrow == style.start_arrow {
                            conn.start_arrow = arrows.0;
                        }
                        if shown.end_arrow == style.end_arrow {
                            conn.end_arrow = arrows.1;
                        }
                        // Only re-adapt label bg/color when label_style itself changed; never wipe custom text color.
                        if shown.label_style != style.label_style {
                            let defaults = DiagramConnector::default();
                            let on_page = if background.luma() < 0.5 {
                                Color::WHITE
                            } else {
                                defaults.label_text.color
                            };
                            match conn.label_style {
                                LabelStyle::Pill => {
                                    conn.label_bg = defaults.label_bg;
                                    conn.label_text.color = defaults.label_text.color;
                                }
                                LabelStyle::Cut => {
                                    conn.label_bg = background;
                                    conn.label_text.color = on_page;
                                }
                                LabelStyle::Plain => conn.label_text.color = on_page,
                            }
                        }
                    });
                    flags.redraw = true;
                    flags.store_modified = true;
                }
                DiagramUiAction::Align(op) => {
                    engine.diagram_align_selected(to_eng_align(op));
                    flags.redraw = true;
                    flags.store_modified = true;
                }
                DiagramUiAction::Distribute(op) => {
                    engine.diagram_distribute_selected(to_eng_distribute(op));
                    flags.redraw = true;
                    flags.store_modified = true;
                }
                DiagramUiAction::ZOrder(op) => {
                    engine.diagram_z_order(matches!(op, DiagramZOrderOp::BringToFront));
                    flags.redraw = true;
                    flags.store_modified = true;
                }
                DiagramUiAction::DuplicateSelection => {
                    flags |= engine.duplicate_selection();
                }
                DiagramUiAction::DeleteSelection => {
                    flags |= engine.diagram_delete_selection_and_orphans();
                }
                DiagramUiAction::ToggleSnapToGuides(_) | DiagramUiAction::ToggleSnapToGrid(_) => {}
                DiagramUiAction::BeginConnectFromPort { node_id, port, .. } => {
                    self.active_drag = Some(ActiveDrag::ConnectFromPort {
                        source_node_id: node_id,
                        source_port: from_ui_port(port),
                    });
                }
                DiagramUiAction::QuickAddConnectedShape {
                    source_node_id,
                    side,
                } => {
                    let kind = self.ui.selected_shape.unwrap_or(EngShapeKind::RoundedRect);
                    if engine.diagram_quick_add(source_node_id, from_ui_port(side), kind, 80.0) {
                        flags.redraw = true;
                        flags.store_modified = true;
                    }
                }
                DiagramUiAction::BeginResizeHandle { handle, screen_pos } => {
                    if let Some(&key) = engine.diagram_selected_node_keys().first() {
                        if let Some(Stroke::DiagramNode(node)) = engine.collab_get_stroke(key) {
                            self.active_drag = Some(ActiveDrag::ResizeNode {
                                node_key: key,
                                handle,
                                orig_bounds: node.bounds,
                                start_doc: screen_to_doc(screen_pos),
                            });
                        }
                    } else {
                        let movable = engine.diagram_selected_movable_keys();
                        if movable.len() == 1
                            && let Some(Stroke::TextStroke(textstroke)) =
                                engine.collab_get_stroke(movable[0])
                        {
                            self.active_drag = Some(ActiveDrag::ResizeText {
                                stroke_key: movable[0],
                                handle,
                                orig_bounds: textstroke.bounds(),
                                orig_font_size: textstroke.text_style.font_size,
                                start_doc: screen_to_doc(screen_pos),
                            });
                        }
                    }
                }
                DiagramUiAction::InlineText {
                    target_id,
                    is_connector,
                    slot,
                    text,
                    done,
                } => {
                    engine.diagram_set_label(target_id, is_connector, slot, text);
                    if done {
                        self.overlay.inline_edit = None;
                    }
                    flags.store_modified = true;
                    flags.redraw = true;
                }
                DiagramUiAction::SwapArrowheads => {
                    engine.diagram_mutate_selected_connectors(|conn| {
                        std::mem::swap(&mut conn.start_arrow, &mut conn.end_arrow);
                    });
                    self.last_selection_keys.clear();
                    flags.redraw = true;
                    flags.store_modified = true;
                }
            }
        }
        flags
    }

    /// Records finished diagram edits for undo, once a drag or text edit has ended.
    pub fn record_history(
        &mut self,
        ctx: &egui::Context,
        engine: &mut Engine,
        edits: &WidgetFlags,
    ) -> WidgetFlags {
        self.unrecorded |= edits.store_modified;
        if !self.unrecorded
            || self.overlay.inline_edit.is_some()
            || ctx.input(|i| i.pointer.primary_down())
        {
            return WidgetFlags::default();
        }
        self.unrecorded = false;
        engine.doc_resize_autoexpand() | engine.record(Instant::now())
    }

    /// Delete removes the selected diagram items; Enter, F2 or typing edits a single one.
    /// The label style the text bar shows: that of the first selected shape.
    pub fn selected_text_style(&self, engine: &Engine) -> Option<NodeTextStyle> {
        if let Some(&key) = engine.diagram_selected_node_keys().first()
            && let Some(Stroke::DiagramNode(node)) = engine.collab_get_stroke(key)
        {
            return Some(node.text_style.clone());
        }
        let key = engine.diagram_selected_connectors_snapshot().first()?.0;
        match engine.collab_get_stroke(key) {
            Some(Stroke::DiagramConnector(conn)) => Some(conn.label_text.clone()),
            _ => None,
        }
    }

    /// Applies what the text bar changed to the selected shapes.
    pub fn apply_text_style(
        &mut self,
        engine: &mut Engine,
        shown: &NodeTextStyle,
        edited: &NodeTextStyle,
    ) -> WidgetFlags {
        let mut flags = WidgetFlags::default();
        if shown == edited {
            return flags;
        }
        engine.diagram_mutate_selected_nodes(|node| {
            merge_text_style(&mut node.text_style, shown, edited);
        });
        engine.diagram_mutate_selected_connectors(|conn| {
            merge_text_style(&mut conn.label_text, shown, edited);
        });
        // Reload the inspector, or its next change would undo this.
        self.last_selection_keys.clear();
        self.unrecorded = true;
        flags.redraw = true;
        flags.store_modified = true;
        flags
    }

    /// Types `text` into the label being edited, over its selection.
    pub fn insert_into_label(&mut self, text: &str) {
        let Some(edit) = &mut self.overlay.inline_edit else {
            return;
        };
        let [from, to] = {
            let mut range = edit.cursor;
            range.sort_unstable();
            range
        };
        let byte = |index| {
            edit.text
                .char_indices()
                .nth(index)
                .map_or(edit.text.len(), |(i, _)| i)
        };
        let range = byte(from)..byte(to);
        edit.text.replace_range(range, text);
        let caret = from + text.chars().count();
        edit.set_cursor = Some([caret, caret]);
        self.pending_label = Some((
            edit.target_id,
            edit.is_connector,
            edit.slot,
            edit.text.clone(),
        ));
    }

    /// The label change made by [`Self::insert_into_label`], as the editor would report it.
    pub fn take_label_change(&mut self) -> Option<DiagramUiAction> {
        self.pending_label
            .take()
            .map(
                |(target_id, is_connector, slot, text)| DiagramUiAction::InlineText {
                    target_id,
                    is_connector,
                    slot,
                    text,
                    done: false,
                },
            )
    }

    pub fn is_editing_label(&self) -> bool {
        self.overlay.inline_edit.is_some()
    }

    pub fn handle_edit_keys(
        &mut self,
        ctx: &egui::Context,
        canvas: Rect,
        engine: &mut Engine,
    ) -> WidgetFlags {
        let mut flags = WidgetFlags::default();
        let selection = engine.collab_selection_keys();
        if self.overlay.inline_edit.is_none()
            && selection.is_empty()
            && engine.current_pen_style_w_override() != PenStyle::Typewriter
            && take_text_box_key(ctx)
        {
            return self.add_text_box(ctx, canvas, engine);
        }
        if self.overlay.inline_edit.is_some() {
            let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, key));
            let (bold, italic, underline) = (
                pressed(egui::Key::B),
                pressed(egui::Key::I),
                pressed(egui::Key::U),
            );
            if bold || italic || underline {
                let toggle = |text: &mut NodeTextStyle| {
                    if bold {
                        text.font_weight = if text.font_weight >= BOLD_WEIGHT {
                            500
                        } else {
                            BOLD_WEIGHT
                        };
                    }
                    text.italic ^= italic;
                    text.underline ^= underline;
                };
                engine.diagram_mutate_selected_nodes(|node| toggle(&mut node.text_style));
                engine.diagram_mutate_selected_connectors(|conn| toggle(&mut conn.label_text));
                // Reload the inspector, or its next change would undo this.
                self.last_selection_keys.clear();
                self.unrecorded = true;
                flags.redraw = true;
                flags.store_modified = true;
                return flags;
            }
        }
        if self.ui.diagram_mode
            && self.overlay.inline_edit.is_none()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::A))
        {
            flags |= engine.select_all_strokes();
            self.sync_overlay_from_engine(engine, canvas);
            return flags;
        }
        let is_diagram = |&key: &StrokeKey| {
            matches!(
                engine.collab_get_stroke(key),
                Some(Stroke::DiagramNode(_) | Stroke::DiagramConnector(_))
            )
        };
        let owns_selection =
            selection.iter().any(is_diagram) || (self.ui.diagram_mode && !selection.is_empty());
        if self.overlay.inline_edit.is_some() || !owns_selection {
            return flags;
        }
        let nudge = take_nudge(ctx);
        let node_keys = engine.diagram_selected_movable_keys();
        if nudge != Vector2::ZERO && !node_keys.is_empty() {
            engine.diagram_move_nodes(&node_keys, nudge);
            flags.redraw = true;
            flags.store_modified = true;
            return flags;
        }
        let delete = ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
        });
        if delete {
            self.active_drag = None;
            self.overlay.active_connector_preview = None;
            self.overlay.smart_guides.clear();
            return engine.diagram_delete_selection_and_orphans();
        }
        let [key] = selection[..] else {
            return flags;
        };
        let typed = ctx.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                || i.consume_key(egui::Modifiers::NONE, egui::Key::F2)
            {
                return Some(None);
            }
            if i.modifiers.command {
                return None;
            }
            let text: String = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Text(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            i.events.retain(|e| !matches!(e, egui::Event::Text(_)));
            (!text.trim().is_empty()).then_some(Some(text))
        });
        if let Some(initial) = typed {
            flags.redraw =
                self.open_label_editor(engine, key, LabelPlacement::Middle, initial, canvas);
        }
        flags
    }

    /// The text tool, at the pointer.
    fn add_text_box(
        &mut self,
        ctx: &egui::Context,
        canvas: Rect,
        engine: &mut Engine,
    ) -> WidgetFlags {
        let screen = ctx
            .pointer_hover_pos()
            .filter(|p| canvas.contains(*p))
            .unwrap_or(canvas.center());
        let at = screen - canvas.min;
        let pos = engine
            .camera
            .transform()
            .inverse()
            .transform_point2(Vector2::new(at.x.into(), at.y.into()));
        self.set_mode_active(false);
        let mut flags = engine.start_text_at(pos);
        flags.redraw = true;
        flags
    }

    /// Opens the in-place editor; typed `initial` text replaces the label.
    fn open_label_editor(
        &mut self,
        engine: &mut Engine,
        key: StrokeKey,
        slot: LabelPlacement,
        initial: Option<String>,
        canvas: Rect,
    ) -> bool {
        let Some((id, is_connector, label)) = engine.diagram_label(key, slot) else {
            return false;
        };
        let screen_rect = if is_connector {
            let Some(Stroke::DiagramConnector(c)) = engine.collab_get_stroke(key) else {
                return false;
            };
            let Some(at) = c.label_point_at(slot) else {
                return false;
            };
            let p = engine.camera.transform().transform_point2(at);
            let center = canvas.min + egui::vec2(p.x as f32, p.y as f32);
            Rect::from_center_size(center, egui::vec2(140.0, 32.0))
        } else {
            let Some((_, _, rect, _, _)) = self.cached_nodes.iter().find(|(k, ..)| *k == key)
            else {
                return false;
            };
            *rect
        };
        let replace = initial.is_some();
        let text = initial.unwrap_or(label);
        let end = text.chars().count();
        if replace {
            engine.diagram_set_label(id, is_connector, slot, text.clone());
        }
        self.editing = Some(key);
        self.overlay.inline_edit = Some(InlineTextEditState {
            target_id: id,
            is_connector,
            slot,
            fresh: true,
            screen_rect,
            text,
            cursor: [end, if replace { end } else { 0 }],
            set_cursor: Some([end, if replace { end } else { 0 }]),
        });
        true
    }

    fn insert_shape_at(
        &mut self,
        engine: &mut Engine,
        eng_kind: EngShapeKind,
        center_doc: Vector2,
    ) -> WidgetFlags {
        let mut node = DiagramNode::new(eng_kind, center_doc, eng_kind.default_size());
        // The corner radius belongs to the shape kind, not to the last edited style.
        let corner_radius = node.style.corner_radius;
        if let Some(style) = &self.new_shape_style {
            apply_ui_node_style(&mut node, style);
            node.style.corner_radius = corner_radius;
        }
        engine.diagram_insert_node(node);
        let mut flags = WidgetFlags::default();
        flags.redraw = true;
        flags.store_modified = true;
        flags
    }

    fn create_connector(
        &mut self,
        engine: &mut Engine,
        start: ConnectorEndpoint,
        end: ConnectorEndpoint,
    ) -> WidgetFlags {
        let mut conn = DiagramConnector::new(start, end);
        apply_ui_connector_style(&mut conn, &self.ui.inspector.connector_style);
        let background = engine.document.config.background.color;
        let defaults = DiagramConnector::default();
        let on_page = if background.luma() < 0.5 {
            Color::WHITE
        } else {
            defaults.label_text.color
        };
        match conn.label_style {
            LabelStyle::Pill => {
                conn.label_bg = defaults.label_bg;
                conn.label_text.color = defaults.label_text.color;
            }
            LabelStyle::Cut => {
                conn.label_bg = background;
                conn.label_text.color = on_page;
            }
            LabelStyle::Plain => conn.label_text.color = on_page,
        }
        engine.diagram_insert_connector(conn);
        let mut flags = WidgetFlags::default();
        flags.redraw = true;
        flags.store_modified = true;
        flags
    }

    fn insert_template(
        &mut self,
        engine: &mut Engine,
        template: DiagramTemplateKind,
        origin: Vector2,
    ) -> WidgetFlags {
        let mut nodes: Vec<DiagramNode> = Vec::new();
        let mut conns: Vec<DiagramConnector> = Vec::new();

        match template {
            DiagramTemplateKind::BasicFlowchart => {
                let mut n1 = DiagramNode::new(
                    EngShapeKind::Stadium,
                    origin + Vector2::new(0.0, -160.0),
                    EngShapeKind::Stadium.default_size(),
                );
                n1.label = "Start".into();
                n1.style = EngThemePreset::Emerald.to_node_style();

                let mut n2 = DiagramNode::new(
                    EngShapeKind::RoundedRect,
                    origin + Vector2::new(0.0, -40.0),
                    EngShapeKind::RoundedRect.default_size(),
                );
                n2.label = "Process Input".into();
                n2.style = EngThemePreset::OceanBlue.to_node_style();

                let mut n3 = DiagramNode::new(
                    EngShapeKind::Diamond,
                    origin + Vector2::new(0.0, 95.0),
                    EngShapeKind::Diamond.default_size(),
                );
                n3.label = "Valid?".into();
                n3.style = EngThemePreset::Amber.to_node_style();

                let mut n4 = DiagramNode::new(
                    EngShapeKind::Stadium,
                    origin + Vector2::new(0.0, 230.0),
                    EngShapeKind::Stadium.default_size(),
                );
                n4.label = "Complete".into();
                n4.style = EngThemePreset::Emerald.to_node_style();

                let mut n5 = DiagramNode::new(
                    EngShapeKind::RoundedRect,
                    origin + Vector2::new(230.0, 95.0),
                    EngShapeKind::RoundedRect.default_size(),
                );
                n5.label = "Handle Error".into();
                n5.style = EngThemePreset::Rose.to_node_style();

                let c1 =
                    DiagramConnector::between_node_ports(&n1, PortId::Bottom, &n2, PortId::Top);
                let c2 =
                    DiagramConnector::between_node_ports(&n2, PortId::Bottom, &n3, PortId::Top);
                let mut c3 =
                    DiagramConnector::between_node_ports(&n3, PortId::Bottom, &n4, PortId::Top);
                c3.label = "Yes".into();
                let mut c4 =
                    DiagramConnector::between_node_ports(&n3, PortId::Right, &n5, PortId::Left);
                c4.label = "No".into();

                nodes.extend([n1, n2, n3, n4, n5]);
                conns.extend([c1, c2, c3, c4]);
            }
            DiagramTemplateKind::MicroserviceArchitecture => {
                let mut client = DiagramNode::new(
                    EngShapeKind::Actor,
                    origin + Vector2::new(-260.0, 0.0),
                    EngShapeKind::Actor.default_size(),
                );
                client.label = "User".into();
                client.style = EngThemePreset::Slate.to_node_style();

                let mut gw = DiagramNode::new(
                    EngShapeKind::Hexagon,
                    origin + Vector2::new(-70.0, 0.0),
                    EngShapeKind::Hexagon.default_size(),
                );
                gw.label = "API Gateway".into();
                gw.style = EngThemePreset::Violet.to_node_style();

                let mut auth = DiagramNode::new(
                    EngShapeKind::RoundedRect,
                    origin + Vector2::new(130.0, -90.0),
                    EngShapeKind::RoundedRect.default_size(),
                );
                auth.label = "Auth Service".into();
                auth.style = EngThemePreset::OceanBlue.to_node_style();

                let mut core = DiagramNode::new(
                    EngShapeKind::RoundedRect,
                    origin + Vector2::new(130.0, 90.0),
                    EngShapeKind::RoundedRect.default_size(),
                );
                core.label = "Core Engine".into();
                core.style = EngThemePreset::Emerald.to_node_style();

                let mut db = DiagramNode::new(
                    EngShapeKind::Cylinder,
                    origin + Vector2::new(330.0, 0.0),
                    EngShapeKind::Cylinder.default_size(),
                );
                db.label = "PostgreSQL".into();
                db.style = EngThemePreset::Amber.to_node_style();

                let mut c1 =
                    DiagramConnector::between_node_ports(&client, PortId::Right, &gw, PortId::Left);
                c1.label = "HTTPS".into();
                let c2 =
                    DiagramConnector::between_node_ports(&gw, PortId::Right, &auth, PortId::Left);
                let c3 =
                    DiagramConnector::between_node_ports(&gw, PortId::Right, &core, PortId::Left);
                let c4 =
                    DiagramConnector::between_node_ports(&auth, PortId::Right, &db, PortId::Top);
                let c5 =
                    DiagramConnector::between_node_ports(&core, PortId::Right, &db, PortId::Bottom);

                nodes.extend([client, gw, auth, core, db]);
                conns.extend([c1, c2, c3, c4, c5]);
            }
            DiagramTemplateKind::DecisionTree => {
                let mut root = DiagramNode::new(
                    EngShapeKind::Diamond,
                    origin + Vector2::new(0.0, -110.0),
                    EngShapeKind::Diamond.default_size(),
                );
                root.label = "Condition A?".into();
                root.style = EngThemePreset::Violet.to_node_style();

                let mut left = DiagramNode::new(
                    EngShapeKind::RoundedRect,
                    origin + Vector2::new(-160.0, 60.0),
                    EngShapeKind::RoundedRect.default_size(),
                );
                left.label = "Branch Left".into();
                left.style = EngThemePreset::Emerald.to_node_style();

                let mut right = DiagramNode::new(
                    EngShapeKind::RoundedRect,
                    origin + Vector2::new(160.0, 60.0),
                    EngShapeKind::RoundedRect.default_size(),
                );
                right.label = "Branch Right".into();
                right.style = EngThemePreset::OceanBlue.to_node_style();

                let mut c1 =
                    DiagramConnector::between_node_ports(&root, PortId::Left, &left, PortId::Top);
                c1.label = "True".into();
                let mut c2 =
                    DiagramConnector::between_node_ports(&root, PortId::Right, &right, PortId::Top);
                c2.label = "False".into();

                nodes.extend([root, left, right]);
                conns.extend([c1, c2]);
            }
            DiagramTemplateKind::UmlClassDiagram => {
                let mut base = DiagramNode::new(
                    EngShapeKind::UmlClass,
                    origin + Vector2::new(0.0, -110.0),
                    EngShapeKind::UmlClass.default_size(),
                );
                base.label = "Document".into();
                base.secondary_label = "+ id: Uuid\n+ save()".into();
                base.apply_preset(EngThemePreset::Slate);

                let mut child1 = DiagramNode::new(
                    EngShapeKind::UmlClass,
                    origin + Vector2::new(-160.0, 80.0),
                    EngShapeKind::UmlClass.default_size(),
                );
                child1.label = "NoteDoc".into();
                child1.secondary_label = "+ strokes: Vec".into();
                child1.apply_preset(EngThemePreset::OceanBlue);

                let mut child2 = DiagramNode::new(
                    EngShapeKind::UmlClass,
                    origin + Vector2::new(160.0, 80.0),
                    EngShapeKind::UmlClass.default_size(),
                );
                child2.label = "DiagramDoc".into();
                child2.secondary_label = "+ nodes: Map".into();
                child2.apply_preset(EngThemePreset::Violet);

                let mut c1 = DiagramConnector::between_node_ports(
                    &child1,
                    PortId::Top,
                    &base,
                    PortId::Bottom,
                );
                c1.end_arrow = ArrowheadStyle::HollowTriangle;
                let mut c2 = DiagramConnector::between_node_ports(
                    &child2,
                    PortId::Top,
                    &base,
                    PortId::Bottom,
                );
                c2.end_arrow = ArrowheadStyle::HollowTriangle;

                nodes.extend([base, child1, child2]);
                conns.extend([c1, c2]);
            }
        }

        engine.diagram_insert_batch(nodes, conns);
        let mut flags = WidgetFlags::default();
        flags.redraw = true;
        flags.store_modified = true;
        flags
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_key_removes_the_selected_shape() {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let key = engine.diagram_insert_node(DiagramNode::default());
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Delete,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut controller = DiagramController::default();
        let mut output = ctx.run_ui(input, |ui| {
            let _ = controller.handle_edit_keys(ui.ctx(), canvas, &mut engine);
        });
        output.textures_delta.clear();
        assert!(
            engine.diagram_nodes_snapshot().0.is_empty(),
            "{key:?} is left"
        );
    }

    #[test]
    fn marquee_drag_closes_inline_edit_and_selects_shapes() {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let _ = engine.camera_set_size(Vector2::new(900.0, 600.0));
        let key = engine.diagram_insert_node(DiagramNode::default());
        let (_, target_id, bounds, _, label) = engine
            .diagram_nodes_snapshot()
            .0
            .into_iter()
            .find(|row| row.0 == key)
            .unwrap();
        let center = engine.camera.transform().transform_point2(bounds.center());
        let start = Pos2::new((center.x - 250.0) as f32, (center.y - 180.0) as f32);
        let end = Pos2::new((center.x + 250.0) as f32, (center.y + 180.0) as f32);
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 600.0));
        let mut controller = DiagramController::default();
        controller.set_mode_active(true);
        controller.editing = Some(key);
        controller.overlay.inline_edit = Some(InlineTextEditState {
            target_id,
            is_connector: false,
            slot: LabelPlacement::Middle,
            fresh: false,
            screen_rect: Rect::from_min_size(Pos2::new(20.0, 20.0), egui::vec2(120.0, 40.0)),
            text: label,
            cursor: [0, 0],
            set_cursor: None,
        });
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(canvas),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                controller.handle_canvas_pointer(ui, canvas, &mut engine);
            });
            output.textures_delta.clear();
        };
        frame(vec![
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        frame(vec![egui::Event::PointerMoved(end)]);
        frame(vec![
            egui::Event::PointerMoved(end),
            egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);

        assert!(controller.overlay.inline_edit.is_none());
        assert!(engine.diagram_selected_node_keys().contains(&key));
    }

    #[test]
    fn typing_on_a_selected_shape_replaces_its_label() {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let key = engine.diagram_insert_node(DiagramNode::default());
        let mut controller = DiagramController::default();
        controller.set_mode_active(true);
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut frame = |events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(canvas),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                let _ = controller.handle_edit_keys(ui.ctx(), canvas, &mut engine);
                controller.sync_overlay_from_engine(&engine, canvas);
                controller.handle_canvas_pointer(ui, canvas, &mut engine);
                crate::panels::diagram::draw_diagram_canvas_overlay(
                    ui,
                    canvas,
                    &mut controller.overlay,
                    &mut actions,
                );
            });
            output.textures_delta.clear();
            controller.handle_actions(actions, canvas, &mut engine);
            engine.diagram_label(key, LabelPlacement::Middle).unwrap().2
        };
        let typed = |text: &str| vec![egui::Event::Text(text.to_string())];
        frame(Vec::new());
        for text in ["a", "b", "c", " ", "d"] {
            frame(typed(text));
            frame(Vec::new());
        }
        assert_eq!(frame(Vec::new()), "abc d");
    }

    #[test]
    fn t_opens_the_text_tool() {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        controller.set_mode_active(true);
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let input = egui::RawInput {
            events: vec![
                egui::Event::Key {
                    key: egui::Key::T,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Text("t".into()),
            ],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let _ = controller.handle_edit_keys(ui.ctx(), canvas, &mut engine);
        });
        output.textures_delta.clear();
        assert_eq!(engine.current_pen_style_w_override(), PenStyle::Typewriter);
        assert!(!controller.is_mode_active());
        assert!(engine.diagram_nodes_snapshot().0.is_empty());
    }

    #[test]
    fn ctrl_b_and_ctrl_i_style_the_label_being_typed() {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let key = engine.diagram_insert_node(DiagramNode::default());
        engine.diagram_select_single(key);
        controller.sync_overlay_from_engine(&mut engine, canvas);
        controller.open_label_editor(&mut engine, key, LabelPlacement::Middle, None, canvas);

        let press = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        let input = egui::RawInput {
            events: vec![press(egui::Key::B), press(egui::Key::I)],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let _ = controller.handle_edit_keys(ui.ctx(), canvas, &mut engine);
        });
        output.textures_delta.clear();
        let Some(Stroke::DiagramNode(node)) = engine.collab_get_stroke(key) else {
            panic!("node gone");
        };
        assert_eq!(node.text_style.font_weight, BOLD_WEIGHT);
        assert!(node.text_style.italic);
    }

    #[test]
    fn restyling_a_selection_changes_only_the_edited_property() {
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let sticky = DiagramNode::new(
            EngShapeKind::StickyNote,
            Vector2::new(100.0, 100.0),
            Vector2::new(120.0, 90.0),
        );
        let fill = sticky.style.fill_color;
        let key = engine.diagram_insert_node(sticky);
        engine.diagram_select_single(key);

        let mut style = controller.ui.inspector.node_style;
        controller.shown_node_style = style;
        style.border_width = 6.0;
        let update = DiagramUiAction::UpdateNodeStyle(style);
        controller.handle_actions(vec![update], canvas, &mut engine);

        let Some(Stroke::DiagramNode(node)) = engine.collab_get_stroke(key) else {
            panic!("node gone");
        };
        assert_eq!(node.style.stroke_width, 6.0);
        assert_eq!(node.style.fill_color, fill);
    }

    #[test]
    fn the_text_bar_styles_the_selected_shape() {
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        let key = engine.diagram_insert_node(DiagramNode::default());
        engine.diagram_select_single(key);

        let shown = controller.selected_text_style(&engine).expect("selected");
        let mut edited = shown.clone();
        edited.font_family = "monospace".into();
        edited.underline = true;
        controller.apply_text_style(&mut engine, &shown, &edited);
        assert_eq!(controller.selected_text_style(&engine), Some(edited));
    }

    #[test]
    fn double_clicking_an_arrow_opens_its_label_editor() {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        controller.set_mode_active(true);
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 600.0));
        let node = |x: f64| {
            DiagramNode::new(
                EngShapeKind::Rectangle,
                Vector2::new(x, 300.0),
                Vector2::new(120.0, 80.0),
            )
        };
        let (a, b) = (node(150.0), node(650.0));
        let (a_id, b_id) = (a.id, b.id);
        engine.diagram_insert_node(a);
        engine.diagram_insert_node(b);
        let arrow = DiagramConnector::new(
            ConnectorEndpoint::Attached {
                node_id: a_id,
                port: PortId::Right,
            },
            ConnectorEndpoint::Attached {
                node_id: b_id,
                port: PortId::Left,
            },
        );
        let key = engine.diagram_insert_connector(arrow);
        engine.diagram_select_single(key);

        let offset = -engine.camera.offset().x as f32;
        // Off the middle, where the editor does not open.
        let mid = Pos2::new(300.0 + offset, 300.0 + offset);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(canvas),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                let _ = controller.handle_edit_keys(ui.ctx(), canvas, &mut engine);
                controller.sync_overlay_from_engine(&engine, canvas);
                controller.handle_canvas_pointer(ui, canvas, &mut engine);
                crate::panels::diagram::draw_diagram_canvas_overlay(
                    ui,
                    canvas,
                    &mut controller.overlay,
                    &mut actions,
                );
            });
            output.textures_delta.clear();
            controller.handle_actions(actions, canvas, &mut engine);
            controller.overlay.inline_edit.is_some()
        };
        let button = |pressed| egui::Event::PointerButton {
            pos: mid,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(mid)]);
        for pressed in [true, false, true, false] {
            frame(vec![button(pressed)]);
        }
        assert!(frame(Vec::new()), "double click opens the editor");
    }

    #[test]
    fn typing_on_a_selected_arrow_labels_it() {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 600.0));
        let arrow = DiagramConnector::new(
            ConnectorEndpoint::Free(Vector2::new(100.0, 300.0)),
            ConnectorEndpoint::Free(Vector2::new(500.0, 300.0)),
        );
        let key = engine.diagram_insert_connector(arrow);
        engine.diagram_select_single(key);
        let input = egui::RawInput {
            events: vec![egui::Event::Text("1".into())],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let _ = controller.handle_edit_keys(ui.ctx(), canvas, &mut engine);
        });
        output.textures_delta.clear();
        assert!(controller.overlay.inline_edit.is_some());
    }

    #[test]
    fn dragging_an_arrow_label_snaps_it_to_the_end() {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        controller.set_mode_active(true);
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 600.0));
        let mut arrow = DiagramConnector::new(
            ConnectorEndpoint::Free(Vector2::new(100.0, 300.0)),
            ConnectorEndpoint::Free(Vector2::new(700.0, 300.0)),
        );
        arrow.label = "x".into();
        let key = engine.diagram_insert_connector(arrow);
        engine.diagram_select_single(key);

        let offset = -engine.camera.offset().x as f32;
        let at = |x: f32| Pos2::new(x + offset, 300.0 + offset);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(canvas),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                let _ = controller.handle_edit_keys(ui.ctx(), canvas, &mut engine);
                controller.sync_overlay_from_engine(&engine, canvas);
                controller.handle_canvas_pointer(ui, canvas, &mut engine);
                crate::panels::diagram::draw_diagram_canvas_overlay(
                    ui,
                    canvas,
                    &mut controller.overlay,
                    &mut actions,
                );
            });
            output.textures_delta.clear();
            controller.handle_actions(actions, canvas, &mut engine);
        };
        let button = |x: f32, pressed| egui::Event::PointerButton {
            pos: at(x),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(at(400.0))]);
        frame(vec![button(400.0, true)]);
        for x in [420.0, 500.0, 600.0, 680.0] {
            frame(vec![egui::Event::PointerMoved(at(x))]);
        }
        frame(vec![button(680.0, false)]);
        let Some(Stroke::DiagramConnector(arrow)) = engine.collab_get_stroke(key) else {
            panic!("the arrow is gone");
        };
        assert_eq!(arrow.label_end, "x");
        assert!(arrow.label.is_empty());
    }

    #[test]
    fn the_text_bar_styles_an_arrow_label() {
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        let key = engine.diagram_insert_connector(DiagramConnector::default());
        engine.diagram_select_single(key);
        let shown = controller.selected_text_style(&engine).expect("selected");
        let mut edited = shown.clone();
        edited.font_size = 30.0;
        edited.italic = true;
        controller.apply_text_style(&mut engine, &shown, &edited);
        assert_eq!(controller.selected_text_style(&engine), Some(edited));
    }

    #[test]
    fn double_clicking_arrow_takes_focus_from_canvas_and_enter_commits_while_shift_enter_adds_newline()
     {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        controller.set_mode_active(true);
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 600.0));
        let arrow = DiagramConnector::new(
            ConnectorEndpoint::Free(Vector2::new(150.0, 300.0)),
            ConnectorEndpoint::Free(Vector2::new(650.0, 300.0)),
        );
        let key = engine.diagram_insert_connector(arrow);
        engine.diagram_select_single(key);

        let offset = -engine.camera.offset().x as f32;
        let mid = Pos2::new(400.0 + offset, 300.0 + offset);
        let mut time = 0.0;
        let mut frame = |events: Vec<egui::Event>| {
            time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(canvas),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut actions = Vec::new();
            let mut output = ctx.run_ui(input, |ui| {
                // Simulate Document::show -> keyboard::forward keeping canvas focused on press.
                let canvas_resp =
                    ui.interact(canvas, egui::Id::NULL.with("canvas"), egui::Sense::click());
                if ui.memory(|m| m.focused()).is_none() || ui.input(|i| i.pointer.any_pressed()) {
                    canvas_resp.request_focus();
                }
                let _ = controller.handle_edit_keys(ui.ctx(), canvas, &mut engine);
                controller.sync_overlay_from_engine(&engine, canvas);
                controller.handle_canvas_pointer(ui, canvas, &mut engine);
                crate::panels::diagram::draw_diagram_canvas_overlay(
                    ui,
                    canvas,
                    &mut controller.overlay,
                    &mut actions,
                );
            });
            output.textures_delta.clear();
            controller.handle_actions(actions, canvas, &mut engine);
            controller.overlay.inline_edit.is_some()
        };

        let btn = |pressed| egui::Event::PointerButton {
            pos: mid,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(mid)]);
        let mut open = false;
        for p in [true, false, true, false] {
            open = frame(vec![btn(p)]);
        }
        assert!(open, "double click opens editor");

        // Immediately type without a second click; focus must have moved to the inline editor.
        frame(vec![egui::Event::Text("hi".into())]);
        // Shift+Enter inserts a newline and keeps editor open.
        let still_open = frame(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        }]);
        assert!(still_open, "Shift+Enter keeps editor open");
        frame(vec![egui::Event::Text("there".into())]);
        // Plain Enter commits and closes editor.
        let closed = !frame(vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(closed, "plain Enter commits and closes");
        let Some(Stroke::DiagramConnector(c)) = engine.collab_get_stroke(key) else {
            panic!("connector missing");
        };
        assert_eq!(c.label, "hi\nthere");
    }

    #[test]
    fn connector_defaults_to_cut_line_and_width_edit_preserves_custom_label_color() {
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        controller.create_connector(
            &mut engine,
            ConnectorEndpoint::Free(Vector2::new(100.0, 100.0)),
            ConnectorEndpoint::Free(Vector2::new(300.0, 100.0)),
        );
        let key = engine.collab_stroke_keys()[0];
        engine.diagram_select_single(key);
        controller.sync_overlay_from_engine(&engine, canvas);

        let Some(Stroke::DiagramConnector(c)) = engine.collab_get_stroke(key) else {
            panic!("connector missing");
        };
        assert_eq!(c.label_style, LabelStyle::Cut);

        // Set a custom red label color via the text bar.
        let shown = controller.selected_text_style(&engine).expect("text style");
        let mut edited = shown.clone();
        edited.color = from_color32(Color32::from_rgb(220, 38, 38));
        controller.apply_text_style(&mut engine, &shown, &edited);

        // Now change connector width in the Line popover -> custom red text color must survive.
        let mut next = controller.ui.inspector.connector_style;
        next.width = 4.0;
        let _ = controller.handle_actions(
            vec![DiagramUiAction::UpdateConnectorStyle(next)],
            canvas,
            &mut engine,
        );

        let Some(Stroke::DiagramConnector(c)) = engine.collab_get_stroke(key) else {
            panic!("connector missing");
        };
        assert!((c.stroke_width - 4.0).abs() < 1e-6);
        assert_eq!(
            to_color32(c.label_text.color),
            Color32::from_rgb(220, 38, 38)
        );
    }

    #[test]
    fn shift_arrow_nudges_by_16px() {
        let ctx = egui::Context::default();
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        controller.set_mode_active(true);
        let canvas = Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0));
        let node = DiagramNode::new(
            EngShapeKind::Rectangle,
            Vector2::new(200.0, 200.0),
            Vector2::new(100.0, 60.0),
        );
        let key = engine.diagram_insert_node(node);
        engine.diagram_select_single(key);
        let before = engine.collab_get_stroke(key).unwrap().bounds().mins.x;

        let input = egui::RawInput {
            screen_rect: Some(canvas),
            events: vec![egui::Event::Key {
                key: egui::Key::ArrowRight,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            }],
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let _ = controller.handle_edit_keys(ui.ctx(), canvas, &mut engine);
        });
        out.textures_delta.clear();

        let after = engine.collab_get_stroke(key).unwrap().bounds().mins.x;
        assert!(
            (after - before - 16.0).abs() < 1e-6,
            "expected 16px nudge, got {}",
            after - before
        );
    }

    #[test]
    fn uml_template_separates_class_name_and_members() {
        let mut engine = Engine::default();
        let mut controller = DiagramController::default();
        let _ = controller.insert_template(
            &mut engine,
            DiagramTemplateKind::UmlClassDiagram,
            Vector2::new(400.0, 400.0),
        );
        let nodes: Vec<_> = engine
            .collab_stroke_keys()
            .into_iter()
            .filter_map(|k| match engine.collab_get_stroke(k) {
                Some(Stroke::DiagramNode(n)) => Some(n.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(nodes.len(), 3);
        assert!(nodes.iter().all(|n| !n.label.contains('\n')));
        assert!(
            nodes
                .iter()
                .all(|n| !n.secondary_label.contains("+ field: Type"))
        );
    }
}

/// Takes the arrow key presses as a shape offset; Shift makes bigger steps.
fn take_nudge(ctx: &egui::Context) -> Vector2 {
    let mut nudge = Vector2::ZERO;
    ctx.input_mut(|i| {
        for (key, x, y) in [
            (egui::Key::ArrowLeft, -1.0, 0.0),
            (egui::Key::ArrowRight, 1.0, 0.0),
            (egui::Key::ArrowUp, 0.0, -1.0),
            (egui::Key::ArrowDown, 0.0, 1.0),
        ] {
            if i.consume_key(egui::Modifiers::SHIFT, key) {
                nudge += Vector2::new(x, y) * 16.0;
            } else if i.consume_key(egui::Modifiers::NONE, key) {
                nudge += Vector2::new(x, y) * 4.0;
            }
        }
    });
    nudge
}

/// Takes a plain `T` press, and the text it would type.
fn take_text_box_key(ctx: &egui::Context) -> bool {
    ctx.input_mut(|i| {
        let pressed = i.consume_key(egui::Modifiers::NONE, egui::Key::T);
        if pressed {
            i.events
                .retain(|e| !matches!(e, egui::Event::Text(t) if t.eq_ignore_ascii_case("t")));
        }
        pressed
    })
}

fn node_style_to_ui(node: &DiagramNode) -> DiagramNodeStyle {
    DiagramNodeStyle {
        fill_color: to_color32(node.style.fill_color),
        border_color: to_color32(node.style.stroke_color),
        border_width: node.style.stroke_width as f32,
        dash_style: node.style.border_style,
        corner_radius: node.style.corner_radius as f32,
        drop_shadow: node.style.shadow,
        opacity: node.style.opacity as f32,
    }
}

fn connector_style_to_ui(conn: &DiagramConnector) -> DiagramConnectorStyle {
    DiagramConnectorStyle {
        routing_mode: match conn.routing {
            ConnectorRouting::Straight => DiagramRoutingMode::Straight,
            ConnectorRouting::Orthogonal => DiagramRoutingMode::Elbow,
            ConnectorRouting::Curved => DiagramRoutingMode::Curved,
        },
        start_arrow: from_eng_arrow(conn.start_arrow),
        end_arrow: from_eng_arrow(conn.end_arrow),
        dash_style: conn.line_style,
        width: conn.stroke_width as f32,
        color: to_color32(conn.stroke_color),
        label_style: conn.label_style,
    }
}

fn from_eng_arrow(a: ArrowheadStyle) -> DiagramArrowhead {
    match a {
        ArrowheadStyle::None => DiagramArrowhead::None,
        ArrowheadStyle::OpenArrow => DiagramArrowhead::Open,
        ArrowheadStyle::FilledArrow | ArrowheadStyle::HollowTriangle => DiagramArrowhead::Filled,
        ArrowheadStyle::FilledDiamond | ArrowheadStyle::HollowDiamond => DiagramArrowhead::Diamond,
        ArrowheadStyle::Circle => DiagramArrowhead::Circle,
        ArrowheadStyle::ExactlyOne => DiagramArrowhead::ExactlyOne,
        ArrowheadStyle::ZeroOrOne => DiagramArrowhead::ZeroOrOne,
        ArrowheadStyle::Many => DiagramArrowhead::Many,
        ArrowheadStyle::OneOrMany => DiagramArrowhead::OneOrMany,
        ArrowheadStyle::ZeroOrMany => DiagramArrowhead::ZeroOrMany,
    }
}

fn apply_ui_node_style(node: &mut DiagramNode, style: &DiagramNodeStyle) {
    node.style = NodeStyle {
        fill_color: from_color32(style.fill_color),
        stroke_color: from_color32(style.border_color),
        stroke_width: f64::from(style.border_width),
        border_style: style.dash_style,
        corner_radius: f64::from(style.corner_radius),
        shadow: style.drop_shadow,
        opacity: f64::from(style.opacity),
        ..node.style
    };
}

const BOLD_WEIGHT: u16 = 700;

/// Takes the properties that differ between `shown` and `edited` into `style`.
fn merge_text_style(style: &mut NodeTextStyle, shown: &NodeTextStyle, edited: &NodeTextStyle) {
    macro_rules! take {
        ($($field:ident),*) => {
            $(if shown.$field != edited.$field {
                style.$field = edited.$field.clone();
            })*
        };
    }
    take!(
        font_family,
        font_size,
        font_weight,
        italic,
        underline,
        strikethrough,
        alignment,
        color
    );
}

/// The node's own style, with only the properties that differ between `shown` and `edited`.
fn changed_node_style(
    node: &DiagramNode,
    shown: &DiagramNodeStyle,
    edited: &DiagramNodeStyle,
) -> DiagramNodeStyle {
    let mut style = node_style_to_ui(node);
    macro_rules! take {
        ($($field:ident),*) => {
            $(if shown.$field != edited.$field {
                style.$field = edited.$field;
            })*
        };
    }
    take!(
        fill_color,
        border_color,
        border_width,
        dash_style,
        corner_radius
    );
    take!(drop_shadow, opacity);
    style
}

fn changed_connector_style(
    conn: &DiagramConnector,
    shown: &DiagramConnectorStyle,
    edited: &DiagramConnectorStyle,
) -> DiagramConnectorStyle {
    let mut style = connector_style_to_ui(conn);
    macro_rules! take {
        ($($field:ident),*) => {
            $(if shown.$field != edited.$field {
                style.$field = edited.$field;
            })*
        };
    }
    take!(
        routing_mode,
        start_arrow,
        end_arrow,
        dash_style,
        width,
        color,
        label_style
    );
    style
}

fn apply_ui_connector_style(conn: &mut DiagramConnector, style: &DiagramConnectorStyle) {
    conn.apply_style(ConnectorStyle {
        routing: match style.routing_mode {
            DiagramRoutingMode::Straight => ConnectorRouting::Straight,
            DiagramRoutingMode::Elbow => ConnectorRouting::Orthogonal,
            DiagramRoutingMode::Curved => ConnectorRouting::Curved,
        },
        start_arrow: to_eng_arrow(style.start_arrow),
        end_arrow: to_eng_arrow(style.end_arrow),
        line_style: style.dash_style,
        stroke_width: f64::from(style.width),
        stroke_color: from_color32(style.color),
        corner_radius: conn.corner_radius,
    });
    conn.label_style = style.label_style;
}

fn to_eng_arrow(a: DiagramArrowhead) -> ArrowheadStyle {
    match a {
        DiagramArrowhead::None => ArrowheadStyle::None,
        DiagramArrowhead::Open => ArrowheadStyle::OpenArrow,
        DiagramArrowhead::Filled => ArrowheadStyle::FilledArrow,
        DiagramArrowhead::Diamond => ArrowheadStyle::FilledDiamond,
        DiagramArrowhead::Circle => ArrowheadStyle::Circle,
        DiagramArrowhead::ExactlyOne => ArrowheadStyle::ExactlyOne,
        DiagramArrowhead::ZeroOrOne => ArrowheadStyle::ZeroOrOne,
        DiagramArrowhead::Many => ArrowheadStyle::Many,
        DiagramArrowhead::OneOrMany => ArrowheadStyle::OneOrMany,
        DiagramArrowhead::ZeroOrMany => ArrowheadStyle::ZeroOrMany,
    }
}

fn to_eng_preset(p: UiThemePreset) -> EngThemePreset {
    match p {
        UiThemePreset::Ocean => EngThemePreset::OceanBlue,
        UiThemePreset::Emerald => EngThemePreset::Emerald,
        UiThemePreset::Amber => EngThemePreset::Amber,
        UiThemePreset::Rose => EngThemePreset::Rose,
        UiThemePreset::Violet => EngThemePreset::Violet,
        UiThemePreset::Slate => EngThemePreset::Slate,
        UiThemePreset::Dark => EngThemePreset::DarkPro,
        UiThemePreset::Minimal => EngThemePreset::MinimalWhite,
    }
}

fn to_eng_align(op: DiagramAlignOp) -> AlignMode {
    match op {
        DiagramAlignOp::Left => AlignMode::Left,
        DiagramAlignOp::Center => AlignMode::CenterH,
        DiagramAlignOp::Right => AlignMode::Right,
        DiagramAlignOp::Top => AlignMode::Top,
        DiagramAlignOp::Middle => AlignMode::CenterV,
        DiagramAlignOp::Bottom => AlignMode::Bottom,
    }
}

fn to_eng_distribute(op: DiagramDistributeOp) -> DistributeAxis {
    match op {
        DiagramDistributeOp::Horizontal => DistributeAxis::Horizontal,
        DiagramDistributeOp::Vertical => DistributeAxis::Vertical,
    }
}

fn from_ui_port(p: DiagramPortSide) -> PortId {
    match p {
        DiagramPortSide::Top => PortId::Top,
        DiagramPortSide::Right => PortId::Right,
        DiagramPortSide::Bottom => PortId::Bottom,
        DiagramPortSide::Left => PortId::Left,
    }
}

fn to_ui_port(p: PortId) -> DiagramPortSide {
    match p {
        PortId::Top | PortId::TopLeft | PortId::TopRight => DiagramPortSide::Top,
        PortId::Right => DiagramPortSide::Right,
        PortId::Bottom | PortId::BottomLeft | PortId::BottomRight => DiagramPortSide::Bottom,
        PortId::Left | PortId::Center | PortId::Custom(_, _) => DiagramPortSide::Left,
    }
}

fn port_screen_pos(rect: Rect, side: DiagramPortSide) -> Pos2 {
    match side {
        DiagramPortSide::Top => Pos2::new(rect.center().x, rect.top()),
        DiagramPortSide::Right => Pos2::new(rect.right(), rect.center().y),
        DiagramPortSide::Bottom => Pos2::new(rect.center().x, rect.bottom()),
        DiagramPortSide::Left => Pos2::new(rect.left(), rect.center().y),
    }
}

fn nearest_ui_port(rect: Rect, pos: Pos2) -> DiagramPortSide {
    let candidates = [
        DiagramPortSide::Top,
        DiagramPortSide::Right,
        DiagramPortSide::Bottom,
        DiagramPortSide::Left,
    ];
    candidates
        .into_iter()
        .min_by(|a, b| {
            let da = port_screen_pos(rect, *a).distance_sq(pos);
            let db = port_screen_pos(rect, *b).distance_sq(pos);
            da.total_cmp(&db)
        })
        .unwrap_or(DiagramPortSide::Left)
}

fn apply_resize_handle(orig: Aabb, handle: DiagramResizeHandle, delta: Vector2) -> Aabb {
    let mut min_x = orig.mins.x;
    let mut min_y = orig.mins.y;
    let mut max_x = orig.maxs.x;
    let mut max_y = orig.maxs.y;
    let min_size = 32.0;

    match handle {
        DiagramResizeHandle::TopLeft => {
            min_x = (min_x + delta.x).min(max_x - min_size);
            min_y = (min_y + delta.y).min(max_y - min_size);
        }
        DiagramResizeHandle::Top => {
            min_y = (min_y + delta.y).min(max_y - min_size);
        }
        DiagramResizeHandle::TopRight => {
            max_x = (max_x + delta.x).max(min_x + min_size);
            min_y = (min_y + delta.y).min(max_y - min_size);
        }
        DiagramResizeHandle::Right => {
            max_x = (max_x + delta.x).max(min_x + min_size);
        }
        DiagramResizeHandle::BottomRight => {
            max_x = (max_x + delta.x).max(min_x + min_size);
            max_y = (max_y + delta.y).max(min_y + min_size);
        }
        DiagramResizeHandle::Bottom => {
            max_y = (max_y + delta.y).max(min_y + min_size);
        }
        DiagramResizeHandle::BottomLeft => {
            min_x = (min_x + delta.x).min(max_x - min_size);
            max_y = (max_y + delta.y).max(min_y + min_size);
        }
        DiagramResizeHandle::Left => {
            min_x = (min_x + delta.x).min(max_x - min_size);
        }
    }

    Aabb::new([min_x, min_y].into(), [max_x, max_y].into())
}
