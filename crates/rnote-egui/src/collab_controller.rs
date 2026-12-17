//! Bridges `rnote-collab` P2P sessions with `rnote-engine::Engine` and `panels::collab::CollabUiState`.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use eframe::egui::{self, Pos2, Rect};
use parry2d_f64::bounding_volume::Aabb;
use parry2d_f64::math::Vector2;
use rnote_collab::guard::MAX_POINTS_PER_OP;
use rnote_collab::secure::Identity;
use rnote_collab::{
    ApplyOutcome, CollabDocState, CollabOp, CollabStrokeId, DEFAULT_LAN_DISCOVERY_PORT, HostConfig,
    InvitePolicy, JoinConfig, JoinDecision, LanDiscovery, P2pSession, PeerId, PeerPresence,
    SessionEvent, ShareCode, WireElement, WireSegment,
};
use rnote_compose::Transformable;
use rnote_compose::penpath::{Element, Segment};
use rnote_compose::shapes::Shapeable;
use rnote_engine::document::DocumentConfig;
use rnote_engine::store::chrono_comp::StrokeLayer;
use rnote_engine::store::{StrokeChange, StrokeKey, TransformKind};
use rnote_engine::strokes::{Content, Stroke};
use rnote_engine::{Engine, WidgetFlags};

use crate::panels::collab::{
    ApprovalChoice, CollabConnectionStatus, CollabUiAction, CollabUiState, DiscoveredLanSession,
    RemotePeerView,
};

const PRESENCE_INTERVAL: Duration = Duration::from_millis(16);
const LASER_FADE: Duration = Duration::from_secs(1);
const MAX_EPHEMERAL_LASERS: usize = 64;
const MAX_LASER_POINTS: usize = 20_000;
const CURSOR_EASE: f64 = 0.4;
const CURSOR_SNAP_DISTANCE: f64 = 2000.0;
const MAX_REMOTE_STROKES: usize = 50_000;
const MAX_REMOTE_BYTES: usize = 512 << 20;
const MAX_FOLLOW_COORD: f64 = 1.0e6;
const MAX_USER_LAYER: u32 = 255;
const MAX_PEER_VIEWS: usize = 64;
const MAX_PEER_SELECTION: usize = 256;
const MAX_PEER_NAME_CHARS: usize = 48;
const MAX_PEER_TOOL_CHARS: usize = 24;
const MAX_DISCOVERED_SESSIONS: usize = 32;

fn warn_on_err<E: std::fmt::Display>(what: &str, result: Result<(), E>) {
    if let Err(e) = result {
        tracing::warn!("collab {what} failed: {e}");
    }
}

struct PendingJoin {
    result: mpsc::Receiver<Result<P2pSession, String>>,
    sas: mpsc::Receiver<String>,
    host_label: String,
}

struct Resume {
    host_key: String,
    identity: Identity,
    peer_id: PeerId,
}

#[derive(Debug)]
struct EphemeralLaser {
    points: Vec<(f64, f64)>,
    color: [u8; 4],
    width: f32,
    received: Instant,
}

pub struct CollabController {
    device_job: Option<crate::job::Job<Option<Identity>>>,
    device: Option<Identity>,
    pub ui: CollabUiState,
    session: Option<P2pSession>,
    pending_join: Option<PendingJoin>,
    resume: Option<Resume>,
    key_to_collab: HashMap<StrokeKey, CollabStrokeId>,
    collab_to_key: HashMap<CollabStrokeId, StrokeKey>,
    tracked_doc_meta_hash: u64,
    remote_stroke_bytes: HashMap<CollabStrokeId, usize>,
    remote_total_bytes: usize,
    warned_invalid: bool,
    last_presence_sent: Instant,
    shown_cursors: HashMap<PeerId, [f64; 2]>,
    local_cursor_doc: Option<[f64; 2]>,
    local_is_drawing: bool,
    /// Camera offset and zoom as left by the last follow step; any other value means the user moved the view.
    follow_camera: Option<(Vector2, f64)>,
    active_laser: Option<(CollabStrokeId, u32)>,
    ephemeral_lasers: HashMap<CollabStrokeId, EphemeralLaser>,
}

impl Default for CollabController {
    fn default() -> Self {
        Self {
            ui: CollabUiState::default(),
            device_job: None,
            device: None,
            session: None,
            pending_join: None,
            resume: None,
            key_to_collab: HashMap::new(),
            collab_to_key: HashMap::new(),
            tracked_doc_meta_hash: 0,
            remote_stroke_bytes: HashMap::new(),
            remote_total_bytes: 0,
            warned_invalid: false,
            last_presence_sent: Instant::now() - PRESENCE_INTERVAL,
            shown_cursors: HashMap::new(),
            local_cursor_doc: None,
            local_is_drawing: false,
            follow_camera: None,
            active_laser: None,
            ephemeral_lasers: HashMap::new(),
        }
    }
}

impl CollabController {
    pub fn is_active(&self) -> bool {
        self.session.is_some() || self.pending_join.is_some()
    }

    pub fn update_local_pointer(&mut self, doc_pos: Option<[f64; 2]>, is_drawing: bool) {
        self.local_cursor_doc = doc_pos;
        self.local_is_drawing = is_drawing;
    }

    pub fn handle_actions(
        &mut self,
        ctx: &egui::Context,
        actions: Vec<CollabUiAction>,
        engine: Option<&mut Engine>,
    ) -> WidgetFlags {
        let mut flags = WidgetFlags::default();
        let mut engine = engine;
        for action in actions {
            if self.device_job.is_some() {
                continue;
            }
            match action {
                CollabUiAction::ResetAccess => {
                    if self.ui.is_hosting()
                        && let Some(eng) = engine.as_deref_mut()
                    {
                        self.device = None;
                        self.ui.device = None;
                        self.ui.advertise_lan = false;
                        self.ui.single_use = true;
                        self.ui.invite_ttl = Default::default();
                        eng.set_collab_change_feed(false);
                        self.start_host(
                            eng,
                            self.ui.display_name.clone(),
                            self.ui.color,
                            0,
                            self.ui.read_only,
                        );
                    }
                }
                CollabUiAction::LoadDevice
                | CollabUiAction::ForgetDevice
                | CollabUiAction::UseTemporaryKey => {
                    if self.session.is_some() || self.pending_join.is_some() {
                        continue;
                    }
                    self.ui.device_busy = true;
                    self.device_job = Some(crate::job::spawn(ctx, move || match action {
                        CollabUiAction::UseTemporaryKey => Ok(None),
                        _ => saved_device(matches!(action, CollabUiAction::ForgetDevice)),
                    }));
                }
                CollabUiAction::StartHost {
                    display_name,
                    color,
                    port,
                    read_only,
                } => {
                    if let Some(eng) = engine.as_deref_mut() {
                        self.start_host(eng, display_name, color, port, read_only);
                    }
                }
                CollabUiAction::JoinSession {
                    share_code,
                    display_name,
                    color,
                } => {
                    if engine.is_some() {
                        flags |= self.join_session(&share_code, display_name, color);
                    }
                }
                CollabUiAction::StopSession => {
                    self.stop_session();
                    if let Some(eng) = engine.as_deref_mut() {
                        eng.set_collab_change_feed(false);
                    }
                }
                CollabUiAction::KickPeer(peer_id) => {
                    if let Some(session) = &self.session {
                        warn_on_err("kick peer", session.kick_peer(peer_id, "Removed by host"));
                    }
                }
                CollabUiAction::ResolveJoin { id, choice } => {
                    if let Some(session) = &self.session {
                        let decision = match choice {
                            ApprovalChoice::Allow => JoinDecision::Allow,
                            ApprovalChoice::AllowReadOnly => JoinDecision::AllowReadOnly,
                            ApprovalChoice::Deny => JoinDecision::Deny,
                        };
                        warn_on_err("resolve join", session.resolve_join(id, decision));
                    }
                }
                CollabUiAction::NewInvite => {
                    let policy = self.invite_policy();
                    if let Some(session) = &self.session
                        && let Ok(code) = session.new_invite(policy)
                        && let CollabConnectionStatus::Hosting { share_code, .. } =
                            &mut self.ui.status
                    {
                        *share_code = code.encode();
                    }
                }
                CollabUiAction::RevokeInvites => {
                    if let Some(session) = &self.session {
                        warn_on_err("revoke invites", session.revoke_invites());
                    }
                    self.ui.approvals.clear();
                }
                CollabUiAction::CopyShareCode(code) => {
                    ctx.copy_text(code);
                    self.ui.mark_copied();
                }
                CollabUiAction::RefreshLanDiscovery => {
                    self.refresh_lan_sessions();
                }
                CollabUiAction::JumpToPeer(peer_id) => {
                    if let Some(eng) = engine.as_deref_mut() {
                        flags |= self.jump_to_peer(eng, peer_id);
                    }
                }
                CollabUiAction::ToggleFollowPeer(peer_id) => {
                    if self.ui.following_peer_id == Some(peer_id) {
                        self.ui.following_peer_id = None;
                    } else {
                        self.ui.following_peer_id = Some(peer_id);
                        if let Some(eng) = engine.as_deref_mut() {
                            flags |= self.jump_to_peer(eng, peer_id);
                        }
                    }
                }
            }
        }
        flags
    }

    fn invite_policy(&self) -> InvitePolicy {
        InvitePolicy {
            ttl: self.ui.invite_ttl.duration(),
            single_use: self.ui.single_use,
        }
    }

    fn start_host(
        &mut self,
        engine: &mut Engine,
        display_name: String,
        color: [u8; 4],
        port: u16,
        read_only: bool,
    ) {
        self.stop_session();

        let peer_id = PeerId::random();
        let mut doc_state = CollabDocState::new(peer_id);

        self.key_to_collab.clear();
        self.collab_to_key.clear();

        for key in engine.collab_stroke_keys() {
            if let Some(stroke) = engine.collab_get_stroke(key) {
                let payload = serde_json::to_vec(stroke).expect("strokes serialize to JSON");
                let layer = encode_layer(stroke.extract_default_layer());
                let op = doc_state.local_insert(payload, layer);
                if let CollabOp::Insert { id, .. } = op {
                    self.key_to_collab.insert(key, id);
                    self.collab_to_key.insert(id, key);
                }
            }
        }
        let meta = serde_json::to_vec(&engine.document.config)
            .expect("the document config serializes to JSON");
        self.tracked_doc_meta_hash = fnv_hash(&meta);
        let _ = doc_state.local_update_doc_meta(meta);

        let cfg = HostConfig {
            bind_addr: format!("0.0.0.0:{port}"),
            peer_name: display_name,
            peer_color: color,
            allow_guests_edit: !read_only,
            enable_lan_discovery: self.ui.advertise_lan,
            invite: self.invite_policy(),
            require_approval: true,
            ..HostConfig::default()
        };
        self.resume = None;

        let hosted = match self.device.clone() {
            Some(key) => P2pSession::host_with_identity(cfg, doc_state, key),
            None => P2pSession::host(cfg, doc_state),
        };
        match hosted {
            Ok((session, share_code)) => {
                let code_str = share_code.encode();
                let addr_str = session.local_addr().to_string();
                self.ui.local_peer_id = Some(session.local_peer().peer_id);
                self.ui.invite_live = true;
                self.ui.status = CollabConnectionStatus::Hosting {
                    share_code: code_str,
                    listen_addr: addr_str,
                    peer_count: 1,
                    read_only,
                };
                self.session = Some(session);
                engine.set_collab_change_feed(true);
                let _ = engine.drain_stroke_changes();
                self.refresh_peers_ui(engine);
            }
            Err(e) => {
                self.ui.status = CollabConnectionStatus::Error(format!("Failed to host: {e}"));
            }
        }
    }

    fn join_session(
        &mut self,
        share_code_str: &str,
        display_name: String,
        color: [u8; 4],
    ) -> WidgetFlags {
        self.stop_session();

        let share_code = match ShareCode::decode(share_code_str.trim()) {
            Ok(c) => c,
            Err(e) => {
                self.ui.status = CollabConnectionStatus::Error(format!("Invalid share code: {e}"));
                return WidgetFlags::default();
            }
        };

        if !self.ui.host_pin.trim().is_empty() && self.ui.host_pin.trim() != share_code.host_key {
            self.ui.status = CollabConnectionStatus::Error("Host key differs from the saved pin. Verify the key with the host before connecting.".into());
            return WidgetFlags::default();
        }
        let host_label = format!("{}:{}", share_code.host, share_code.port);
        let resume = self
            .resume
            .as_ref()
            .filter(|r| r.host_key == share_code.host_key);
        let (sas_tx, sas) = mpsc::channel();
        let cfg = JoinConfig {
            peer_name: display_name,
            peer_color: color,
            peer_id: resume.map(|r| r.peer_id).or_else(|| {
                Some(
                    self.device
                        .as_ref()?
                        .peer_id_for(&share_code.host_key_bytes().ok()?),
                )
            }),
            identity: resume
                .map(|r| r.identity.clone())
                .or_else(|| self.device.clone()),
            sas_tx: Some(sas_tx),
            ..JoinConfig::default()
        };
        self.ui.status = CollabConnectionStatus::Connecting {
            target: host_label.clone(),
        };
        let (sender, result) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(P2pSession::join(&share_code, cfg).map_err(|e| e.to_string()));
        });
        self.pending_join = Some(PendingJoin {
            result,
            sas,
            host_label,
        });
        WidgetFlags::default()
    }

    fn finish_join(&mut self, engine: &mut Engine) -> WidgetFlags {
        let Some(pending) = self.pending_join.take() else {
            return WidgetFlags::default();
        };
        if let Ok(sas) = pending.sas.try_recv() {
            self.ui.join_sas = Some(sas);
        }
        match pending.result.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                self.pending_join = Some(pending);
                WidgetFlags::default()
            }
            Ok(Ok(session)) => {
                if let Some(identity) = session.identity() {
                    self.resume = Some(Resume {
                        host_key: session.share_code().host_key.clone(),
                        identity: identity.clone(),
                        peer_id: session.local_peer().peer_id,
                    });
                }
                self.ui.local_peer_id = Some(session.local_peer().peer_id);
                self.ui.status = CollabConnectionStatus::Connected {
                    peer_count: session.connected_peers().len() + 1,
                    host_label: pending.host_label,
                };
                let snapshot = session.doc_state().export_snapshot();
                self.session = Some(session);
                engine.set_collab_change_feed(true);
                let flags = self.hydrate_engine_from_snapshot(engine, &snapshot);
                let _ = engine.drain_stroke_changes();
                self.refresh_peers_ui(engine);
                flags
            }
            Ok(Err(e)) => {
                self.ui.status = CollabConnectionStatus::Error(format!("Connection failed: {e}"));
                WidgetFlags::default()
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.ui.status =
                    CollabConnectionStatus::Error("Connection failed: join stopped".into());
                WidgetFlags::default()
            }
        }
    }

    pub fn stop_session(&mut self) {
        self.pending_join = None;
        if let Some(session) = self.session.take() {
            session.stop();
        }
        self.key_to_collab.clear();
        self.collab_to_key.clear();
        self.remote_stroke_bytes.clear();
        self.remote_total_bytes = 0;
        self.warned_invalid = false;
        self.active_laser = None;
        self.ephemeral_lasers.clear();
        self.ui.status = CollabConnectionStatus::Disconnected;
        self.ui.peers.clear();
        self.ui.approved_devices.clear();
        self.ui.local_peer_id = None;
        self.ui.following_peer_id = None;
        self.ui.approvals.clear();
        self.ui.join_sas = None;
        self.ui.invite_live = false;
    }

    pub fn tick(&mut self, engine: &mut Engine) -> WidgetFlags {
        if let Some(result) = self.device_job.as_ref().and_then(|job| job.poll()) {
            self.device_job = None;
            self.ui.device_busy = false;
            match result {
                Ok(device) => {
                    self.resume = None;
                    self.ui.device = device
                        .as_ref()
                        .map(|d| rnote_collab::secure::device_code(&d.public));
                    self.device = device;
                    self.ui.status = CollabConnectionStatus::Disconnected;
                }
                Err(e) => {
                    self.ui.status =
                        CollabConnectionStatus::Error(format!("Device key unavailable: {e}"))
                }
            }
        }
        let mut flags = self.finish_join(engine);

        let Some(session) = self.session.as_ref() else {
            engine.set_collab_change_feed(false);
            return flags;
        };

        let events = session.try_recv_events();
        let mut peer_list_dirty = false;
        let mut disconnected_reason: Option<String> = None;

        for event in events {
            match event {
                SessionEvent::RemoteOpsApplied(pairs) => {
                    flags |= self.apply_remote_outcomes(engine, pairs);
                }
                SessionEvent::SnapshotMerged(ops) => {
                    flags |= self.apply_snapshot_delta(engine, &ops);
                }
                SessionEvent::PeerJoined(_)
                | SessionEvent::PeerLeft(_)
                | SessionEvent::PresenceUpdated(_) => {
                    peer_list_dirty = true;
                }
                SessionEvent::JoinRequested(request) => {
                    if !self.ui.approvals.push_device(
                        request.id,
                        &request.name,
                        request.sas,
                        request.device,
                    ) {
                        if let Some(session) = &self.session {
                            warn_on_err(
                                "deny join",
                                session.resolve_join(request.id, JoinDecision::Deny),
                            );
                        }
                    }
                }
                SessionEvent::JoinCancelled(id) => self.ui.approvals.cancel(id),
                SessionEvent::Kicked(reason) => {
                    self.resume = None;
                    disconnected_reason = Some(format!("Kicked: {reason}"));
                }
                SessionEvent::Disconnected(reason) => {
                    disconnected_reason = Some(reason);
                }
                SessionEvent::Error(_) => {}
            }
        }

        if self.ui.is_hosting()
            && let Some(session) = &self.session
        {
            let status = session.invite_status();
            if self.ui.open {
                self.ui.approved_devices = session.approved_devices().unwrap_or_default();
            }
            self.ui.invite_live = status.is_some();
            self.ui.invite_remaining_secs = status.and_then(|s| s.remaining).map(|d| d.as_secs());
        }

        if let Some(reason) = disconnected_reason {
            self.stop_session();
            engine.set_collab_change_feed(false);
            self.ui.status = CollabConnectionStatus::Error(reason);
            return flags;
        }

        self.flush_local_changes(engine);

        if self.last_presence_sent.elapsed() >= PRESENCE_INTERVAL {
            self.last_presence_sent = Instant::now();
            self.broadcast_presence(engine);
        }

        if !self.ephemeral_lasers.is_empty() {
            self.ephemeral_lasers
                .retain(|_, l| l.received.elapsed() < LASER_FADE);
            flags.redraw = true;
        }

        if peer_list_dirty || self.ui.open || !self.ui.peers.is_empty() {
            self.refresh_peers_ui(engine);
        }

        if let Some(follow_id) = self.ui.following_peer_id {
            let view = (engine.camera.offset(), engine.camera.total_zoom());
            let moved_by_user = self.follow_camera.is_some_and(|(offset, zoom)| {
                (view.0 - offset).length() > 0.5 || (view.1 - zoom).abs() > 1e-6
            });
            if self.local_is_drawing || moved_by_user {
                self.ui.following_peer_id = None;
                self.follow_camera = None;
            } else {
                flags |= self.follow_peer_view(engine, follow_id);
                self.follow_camera = Some((engine.camera.offset(), engine.camera.total_zoom()));
            }
        } else {
            self.follow_camera = None;
        }

        flags
    }

    fn accept_remote_stroke(&mut self, id: CollabStrokeId, payload: &[u8]) -> Option<Stroke> {
        let known_size = self.remote_stroke_bytes.get(&id).copied();
        let result = if payload.len() > MAX_REMOTE_BYTES
            || (known_size.is_none() && self.remote_stroke_bytes.len() >= MAX_REMOTE_STROKES)
        {
            Err(anyhow::anyhow!("remote stroke budget exceeded"))
        } else {
            Stroke::from_remote_payload(payload).and_then(|stroke| {
                let cost = payload.len() + usize::try_from(stroke.decoded_bytes())?;
                let projected = self.remote_total_bytes - known_size.unwrap_or(0) + cost;
                anyhow::ensure!(
                    projected <= MAX_REMOTE_BYTES,
                    "remote stroke budget exceeded"
                );
                Ok((stroke, cost, projected))
            })
        };
        match result {
            Ok((stroke, cost, projected)) => {
                self.remote_total_bytes = projected;
                self.remote_stroke_bytes.insert(id, cost);
                Some(stroke)
            }
            Err(e) => {
                if !std::mem::replace(&mut self.warned_invalid, true) {
                    tracing::warn!("rejected stroke from peer: {e}");
                }
                None
            }
        }
    }

    fn hydrate_engine_from_snapshot(
        &mut self,
        engine: &mut Engine,
        snapshot: &rnote_collab::DocSnapshot,
    ) -> WidgetFlags {
        let mut flags = engine.collab_clear();
        self.key_to_collab.clear();
        self.collab_to_key.clear();
        self.remote_stroke_bytes.clear();
        self.remote_total_bytes = 0;

        let mut records: Vec<_> = snapshot.strokes.values().filter(|r| !r.deleted).collect();
        records.sort_by_key(|r| r.created_hlc);

        for rec in records {
            if let Some(mut stroke) = self.accept_remote_stroke(rec.id, &rec.payload) {
                apply_record_deltas(
                    &mut stroke,
                    &rec.ordered_segments(),
                    rec.total_translation(),
                );
                let layer = Some(decode_layer(rec.layer));
                let key = engine.collab_insert_stroke(stroke, layer);
                self.key_to_collab.insert(key, rec.id);
                self.collab_to_key.insert(rec.id, key);
            }
        }

        if let Some(meta) = &snapshot.doc_meta {
            if let Ok(cfg) = DocumentConfig::from_remote_payload(&meta.payload) {
                self.tracked_doc_meta_hash = fnv_hash(&meta.payload);
                engine.document.config = cfg;
                flags |= engine.background_rendering_regenerate();
            }
        }

        engine.collab_regenerate_viewport();
        flags.redraw = true;
        flags.store_modified = true;
        flags
    }

    fn apply_remote_outcomes(
        &mut self,
        engine: &mut Engine,
        pairs: Vec<(CollabOp, ApplyOutcome)>,
    ) -> WidgetFlags {
        let mut flags = WidgetFlags::default();
        let mut touched_keys = Vec::new();

        for (_op, outcome) in pairs {
            match outcome {
                ApplyOutcome::Ignored => {}
                ApplyOutcome::Translate { id, dx, dy } => {
                    if let Some(&key) = self.collab_to_key.get(&id)
                        && engine.collab_translate_stroke(key, Vector2::new(dx, dy))
                    {
                        flags.redraw = true;
                        flags.store_modified = true;
                    }
                }
                ApplyOutcome::AppendPoints { id, segments, .. } => {
                    if let Some(&key) = self.collab_to_key.get(&id) {
                        let segs: Vec<Segment> =
                            segments.into_iter().map(from_wire_segment).collect();
                        if engine.collab_append_brush_segments(key, segs) {
                            flags.redraw = true;
                            flags.store_modified = true;
                        }
                    }
                }
                ApplyOutcome::Insert {
                    id,
                    payload,
                    layer,
                    appended,
                    translation,
                } => {
                    if let Some(mut stroke) = self.accept_remote_stroke(id, &payload) {
                        apply_record_deltas(&mut stroke, &appended, translation);
                        let key = match self
                            .collab_to_key
                            .get(&id)
                            .copied()
                            .filter(|&k| engine.collab_get_stroke(k).is_some())
                        {
                            Some(existing) => {
                                engine.collab_replace_stroke(existing, stroke);
                                existing
                            }
                            None => {
                                let k =
                                    engine.collab_insert_stroke(stroke, Some(decode_layer(layer)));
                                self.key_to_collab.insert(k, id);
                                self.collab_to_key.insert(id, k);
                                k
                            }
                        };
                        touched_keys.push(key);
                    }
                }
                ApplyOutcome::Update {
                    id,
                    payload,
                    layer,
                    appended,
                    translation,
                } => {
                    if let Some(mut stroke) = self.accept_remote_stroke(id, &payload) {
                        apply_record_deltas(&mut stroke, &appended, translation);
                        match self
                            .collab_to_key
                            .get(&id)
                            .copied()
                            .filter(|&k| engine.collab_get_stroke(k).is_some())
                        {
                            Some(key) => {
                                let moved = engine.collab_replace_stroke(key, stroke);
                                if moved {
                                    flags.redraw = true;
                                    flags.store_modified = true;
                                } else {
                                    touched_keys.push(key);
                                }
                            }
                            None => {
                                let k =
                                    engine.collab_insert_stroke(stroke, Some(decode_layer(layer)));
                                self.key_to_collab.insert(k, id);
                                self.collab_to_key.insert(id, k);
                                touched_keys.push(k);
                            }
                        }
                    }
                }
                ApplyOutcome::Delete { id } => {
                    if let Some(size) = self.remote_stroke_bytes.remove(&id) {
                        self.remote_total_bytes -= size;
                    }
                    if let Some(key) = self.collab_to_key.remove(&id) {
                        self.key_to_collab.remove(&key);
                        engine.collab_remove_stroke(key);
                        flags.redraw = true;
                        flags.store_modified = true;
                    }
                }
                ApplyOutcome::UpdateDocMeta { payload } => {
                    if let Ok(cfg) = DocumentConfig::from_remote_payload(&payload) {
                        self.tracked_doc_meta_hash = fnv_hash(&payload);
                        engine.document.config = cfg;
                        flags |= engine.background_rendering_regenerate();
                    }
                }
                ApplyOutcome::EphemeralInsert {
                    id,
                    start,
                    color,
                    width,
                } => {
                    if self.ephemeral_lasers.contains_key(&id)
                        || self.ephemeral_lasers.len() < MAX_EPHEMERAL_LASERS
                    {
                        self.ephemeral_lasers.insert(
                            id,
                            EphemeralLaser {
                                points: vec![(start.x, start.y)],
                                color,
                                width: width.clamp(0.1, 500.0),
                                received: Instant::now(),
                            },
                        );
                        flags.redraw = true;
                    }
                }
                ApplyOutcome::EphemeralAppendPoints { id, segments, .. } => {
                    if let Some(laser) = self.ephemeral_lasers.get_mut(&id) {
                        for seg in segments {
                            if laser.points.len() >= MAX_LASER_POINTS {
                                break;
                            }
                            let end = wire_segment_end(&seg);
                            laser.points.push((end.x, end.y));
                        }
                        laser.received = Instant::now();
                        flags.redraw = true;
                    }
                }
            }
        }

        if !touched_keys.is_empty() {
            engine.collab_regenerate_strokes(touched_keys);
            flags.redraw = true;
            flags.store_modified = true;
        }
        flags
    }

    fn apply_snapshot_delta(&mut self, engine: &mut Engine, ops: &[CollabOp]) -> WidgetFlags {
        let mut flags = WidgetFlags::default();
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        for op in ops {
            if let CollabOp::UpdateDocMeta { payload, .. } = op {
                if let Ok(cfg) = DocumentConfig::from_remote_payload(payload) {
                    self.tracked_doc_meta_hash = fnv_hash(payload);
                    engine.document.config = cfg;
                    flags |= engine.background_rendering_regenerate();
                }
            } else if let Some(id) = op.stroke_id().filter(|id| seen.insert(*id)) {
                ids.push(id);
            }
        }
        let Some(session) = self.session.as_ref() else {
            return flags;
        };
        let merged: Vec<_> = session.with_doc_state(|s| {
            ids.iter()
                .filter_map(|id| s.get_stroke(id))
                .map(|r| {
                    (
                        r.id,
                        r.deleted,
                        r.payload.clone(),
                        r.layer,
                        r.ordered_segments(),
                        r.total_translation(),
                    )
                })
                .collect()
        });

        let mut touched_keys = Vec::new();
        for (id, deleted, payload, layer, appended, translation) in merged {
            if deleted {
                if let Some(size) = self.remote_stroke_bytes.remove(&id) {
                    self.remote_total_bytes -= size;
                }
                if let Some(key) = self.collab_to_key.remove(&id) {
                    self.key_to_collab.remove(&key);
                    engine.collab_remove_stroke(key);
                    flags.redraw = true;
                }
                continue;
            }
            let Some(mut stroke) = self.accept_remote_stroke(id, &payload) else {
                continue;
            };
            apply_record_deltas(&mut stroke, &appended, translation);
            let existing = self
                .collab_to_key
                .get(&id)
                .copied()
                .filter(|&k| engine.collab_get_stroke(k).is_some());
            match existing {
                Some(key) => {
                    let moved = engine.collab_replace_stroke(key, stroke);
                    if moved {
                        flags.redraw = true;
                        flags.store_modified = true;
                    } else {
                        touched_keys.push(key);
                    }
                }
                None => {
                    let key = engine.collab_insert_stroke(stroke, Some(decode_layer(layer)));
                    self.key_to_collab.insert(key, id);
                    self.collab_to_key.insert(id, key);
                    touched_keys.push(key);
                }
            }
        }

        if !touched_keys.is_empty() {
            engine.collab_regenerate_strokes(touched_keys);
            flags.redraw = true;
            flags.store_modified = true;
        }
        flags
    }

    /// Drains the engine store's event-sourced change feed and broadcasts typed ops.
    fn flush_local_changes(&mut self, engine: &mut Engine) {
        let Some(session) = self.session.as_ref() else {
            return;
        };

        let changes = engine.drain_stroke_changes();
        let mut ops = Vec::new();
        let mut edited_keys: Vec<StrokeKey> = Vec::new();
        let mut edited_set: HashSet<StrokeKey> = HashSet::new();
        let mut pending_translates: HashMap<CollabStrokeId, [f64; 2]> = HashMap::new();
        let mut translate_order: Vec<CollabStrokeId> = Vec::new();

        let flush_translates = |pending: &mut HashMap<CollabStrokeId, [f64; 2]>,
                                order: &mut Vec<CollabStrokeId>,
                                ops: &mut Vec<CollabOp>| {
            for cid in order.drain(..) {
                if let Some([dx, dy]) = pending.remove(&cid)
                    && (dx != 0.0 || dy != 0.0)
                {
                    let op = session.with_doc_state(|s| s.local_translate(cid, dx, dy));
                    ops.push(op);
                }
            }
        };

        for change in changes {
            match change {
                StrokeChange::Inserted { key } => {
                    if self.key_to_collab.contains_key(&key) {
                        continue;
                    }
                    let Some(stroke) = engine.collab_get_stroke(key) else {
                        continue;
                    };
                    let payload = serde_json::to_vec(stroke).expect("strokes serialize to JSON");
                    let layer = encode_layer(stroke.extract_default_layer());
                    let op = session.with_doc_state(|s| s.local_insert(payload, layer));
                    if let CollabOp::Insert { id, .. } = &op {
                        self.key_to_collab.insert(key, *id);
                        self.collab_to_key.insert(*id, key);
                    }
                    ops.push(op);
                }
                StrokeChange::Removed { key } => {
                    flush_translates(&mut pending_translates, &mut translate_order, &mut ops);
                    if let Some(&cid) = self.key_to_collab.get(&key) {
                        let op = session.with_doc_state(|s| s.local_delete(cid));
                        ops.push(op);
                    }
                }
                StrokeChange::Restored { key } => {
                    let Some(stroke) = engine.collab_get_stroke(key) else {
                        continue;
                    };
                    let payload = serde_json::to_vec(stroke).expect("strokes serialize to JSON");
                    let layer = encode_layer(stroke.extract_default_layer());
                    if let Some(&cid) = self.key_to_collab.get(&key) {
                        let op = session.with_doc_state(|s| s.local_restore(cid, payload, layer));
                        ops.push(op);
                    } else {
                        let op = session.with_doc_state(|s| s.local_insert(payload, layer));
                        if let CollabOp::Insert { id, .. } = &op {
                            self.key_to_collab.insert(key, *id);
                            self.collab_to_key.insert(*id, key);
                        }
                        ops.push(op);
                    }
                }
                StrokeChange::Transformed {
                    keys,
                    kind: TransformKind::Translate(offset),
                } => {
                    for key in keys {
                        if let Some(&cid) = self.key_to_collab.get(&key) {
                            let entry = pending_translates.entry(cid).or_insert_with(|| {
                                translate_order.push(cid);
                                [0.0, 0.0]
                            });
                            entry[0] += offset.x;
                            entry[1] += offset.y;
                        }
                    }
                }
                StrokeChange::Transformed { keys, .. } => {
                    flush_translates(&mut pending_translates, &mut translate_order, &mut ops);
                    for key in keys {
                        if edited_set.insert(key) {
                            edited_keys.push(key);
                        }
                    }
                }
                StrokeChange::PointsAppended {
                    key,
                    from_index,
                    segments,
                } => {
                    if let Some(&cid) = self.key_to_collab.get(&key) {
                        let wire_segs: Vec<WireSegment> =
                            segments.into_iter().map(to_wire_segment).collect();
                        for (chunk_i, chunk) in wire_segs.chunks(MAX_POINTS_PER_OP).enumerate() {
                            let idx = (from_index + chunk_i * MAX_POINTS_PER_OP) as u32;
                            let op = session.with_doc_state(|s| {
                                s.local_append_points(cid, idx, chunk.to_vec())
                            });
                            ops.push(op);
                        }
                    }
                }
                StrokeChange::Edited { key } => {
                    if edited_set.insert(key) {
                        edited_keys.push(key);
                    }
                }
                StrokeChange::LaserStarted {
                    start,
                    color,
                    width,
                } => {
                    let op = session.with_doc_state(|s| {
                        s.local_laser_start(to_wire_element(start), color, width)
                    });
                    if let Some(cid) = op.stroke_id() {
                        self.active_laser = Some((cid, 0));
                    }
                    ops.push(op);
                }
                StrokeChange::LaserAppended { segments } => {
                    if let Some((cid, next_idx)) = &mut self.active_laser {
                        let wire_segs: Vec<WireSegment> =
                            segments.into_iter().map(to_wire_segment).collect();
                        for chunk in wire_segs.chunks(MAX_POINTS_PER_OP) {
                            let idx = *next_idx;
                            *next_idx = next_idx.saturating_add(chunk.len() as u32);
                            let op = session.with_doc_state(|s| {
                                s.local_laser_append(*cid, idx, chunk.to_vec())
                            });
                            ops.push(op);
                        }
                    }
                }
            }
        }

        flush_translates(&mut pending_translates, &mut translate_order, &mut ops);

        for key in edited_keys {
            let Some(&cid) = self.key_to_collab.get(&key) else {
                continue;
            };
            let Some(stroke) = engine.collab_get_stroke(key) else {
                continue;
            };
            let layer = encode_layer(stroke.extract_default_layer());
            let op = session.with_doc_state(|s| {
                let Some(rec) = s.get_stroke(&cid) else {
                    return None;
                };
                let (base_payload, base_layer) = rec.data();
                let mut normalized = stroke.clone();
                let [tx, ty] = rec.total_translation();
                if tx != 0.0 || ty != 0.0 {
                    normalized.translate(Vector2::new(-tx, -ty));
                }
                // Strip segments already tracked in `rec.appended` so style-only edits emit a tiny patch.
                let appended = rec.ordered_segments();
                if !appended.is_empty()
                    && let Stroke::BrushStroke(ref mut brush) = normalized
                    && brush.path.segments.len() == appended.len()
                {
                    let matches_appended = brush
                        .path
                        .segments
                        .iter()
                        .zip(&appended)
                        .all(|(a, b)| segments_close(a, b));
                    if matches_appended {
                        brush.path.segments.clear();
                    }
                }
                let payload = serde_json::to_vec(&normalized).expect("strokes serialize to JSON");
                let op = s.local_update_from(cid, &base_payload, base_layer, &payload, layer);
                match &op {
                    CollabOp::Update { fields, .. } if fields.is_empty() => None,
                    _ => Some(op),
                }
            });
            if let Some(op) = op {
                ops.push(op);
            }
        }

        let meta = serde_json::to_vec(&engine.document.config)
            .expect("the document config serializes to JSON");
        let hash = fnv_hash(&meta);
        if hash != self.tracked_doc_meta_hash {
            self.tracked_doc_meta_hash = hash;
            let op = session.with_doc_state(|s| s.local_update_doc_meta(meta));
            ops.push(op);
        }

        if !ops.is_empty() {
            warn_on_err("send local ops", session.send_local_ops(ops));
        }
    }

    fn broadcast_presence(&mut self, engine: &Engine) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let vp = engine.camera.viewport();
        let viewport_bounds = Some([vp.mins.x, vp.mins.y, vp.maxs.x, vp.maxs.y]);
        let selected_strokes: Vec<CollabStrokeId> = engine
            .collab_selection_keys()
            .into_iter()
            .filter_map(|k| self.key_to_collab.get(&k).copied())
            .collect();

        let [cx, cy] = self
            .local_cursor_doc
            .unwrap_or([vp.center().x, vp.center().y]);
        let local = session.local_peer();
        let now_ms = rnote_collab::current_time_ms();
        let presence = PeerPresence {
            peer_id: local.peer_id,
            name: local.name.clone(),
            color: local.color,
            cursor_x: cx,
            cursor_y: cy,
            active_tool: format!("{:?}", engine.current_pen_style_w_override()),
            is_drawing: self.local_is_drawing,
            following: self.ui.following_peer_id.is_some(),
            last_seen_ms: now_ms,
            viewport_bounds,
            selected_strokes,
        };
        warn_on_err("send presence", session.send_presence(presence));
    }

    fn ease_cursor(&mut self, peer: PeerId, target: [f64; 2]) -> [f64; 2] {
        let shown = self.shown_cursors.entry(peer).or_insert(target);
        let far = (target[0] - shown[0]).hypot(target[1] - shown[1]) > CURSOR_SNAP_DISTANCE;
        for (s, t) in shown.iter_mut().zip(target) {
            *s = if far { t } else { *s + (t - *s) * CURSOR_EASE };
        }
        *shown
    }

    fn refresh_peers_ui(&mut self, engine: &Engine) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let presences_map: HashMap<PeerId, PeerPresence> = session
            .peer_presences()
            .into_iter()
            .map(|p| (p.peer_id, p))
            .collect();
        let peers_info = session.connected_peers();
        let local_id = session.local_peer().peer_id;

        let mut views = Vec::new();
        for info in peers_info.iter().take(MAX_PEER_VIEWS) {
            let pres = presences_map.get(&info.peer_id);
            let cursor_doc_pos = pres
                .filter(|p| !p.following)
                .map(|p| [p.cursor_x, p.cursor_y])
                .filter(|c| c.iter().copied().all(sane_coord))
                .map(|target| self.ease_cursor(info.peer_id, target));
            let selected_doc_bounds = pres
                .map(|p| {
                    p.selected_strokes
                        .iter()
                        .take(MAX_PEER_SELECTION)
                        .filter_map(|cid| self.collab_to_key.get(cid).copied())
                        .filter_map(|k| engine.collab_get_stroke(k).map(|s| s.bounds()))
                        .map(|b: Aabb| [b.mins.x, b.mins.y, b.maxs.x, b.maxs.y])
                        .collect()
                })
                .unwrap_or_default();

            views.push(RemotePeerView {
                id: info.peer_id,
                name: sanitize_peer_text(&info.name, MAX_PEER_NAME_CHARS, "Peer"),
                color: [info.color[0], info.color[1], info.color[2], u8::MAX],
                cursor_doc_pos,
                active_tool: pres.map_or_else(
                    || "Idle".to_string(),
                    |p| sanitize_peer_text(&p.active_tool, MAX_PEER_TOOL_CHARS, "Unknown"),
                ),
                is_drawing: pres.is_some_and(|p| p.is_drawing),
                is_host: info.peer_id == local_id && self.ui.is_hosting(),
                latency_ms: None,
                viewport_doc_bounds: pres
                    .and_then(|p| p.viewport_bounds)
                    .filter(|b| b.iter().copied().all(sane_coord)),
                selected_doc_bounds,
            });
        }

        let total = views.len().max(1);
        match &mut self.ui.status {
            CollabConnectionStatus::Hosting { peer_count, .. } => *peer_count = total,
            CollabConnectionStatus::Connected { peer_count, .. } => *peer_count = total,
            _ => {}
        }
        self.ui.peers = views;
    }

    fn refresh_lan_sessions(&mut self) {
        if let Ok(found) =
            LanDiscovery::listen(DEFAULT_LAN_DISCOVERY_PORT, Duration::from_millis(120))
        {
            self.ui.discovered_sessions = found
                .into_iter()
                .take(MAX_DISCOVERED_SESSIONS)
                .map(|a| DiscoveredLanSession {
                    name: sanitize_peer_text(
                        &a.session_name,
                        MAX_PEER_NAME_CHARS,
                        "Shared Rnote Document",
                    ),
                    host_name: sanitize_peer_text(&a.host_name, MAX_PEER_NAME_CHARS, "Unknown"),
                    address: format!("{}:{}", a.host, a.port),
                    peer_count: a.peer_count.min(MAX_PEER_VIEWS),
                })
                .collect();
        }
    }

    /// Keeps the camera on the peer's view centre, ignoring their cursor so the canvas does not shake.
    fn follow_peer_view(&self, engine: &mut Engine, peer_id: PeerId) -> WidgetFlags {
        let center = self
            .ui
            .peers
            .iter()
            .find(|p| p.id == peer_id)
            .and_then(|p| p.viewport_doc_bounds)
            .map(|[x0, y0, x1, y1]| [(x0 + x1) * 0.5, (y0 + y1) * 0.5]);
        center.map_or_else(WidgetFlags::default, |c| self.center_camera_on(engine, c))
    }

    fn jump_to_peer(&self, engine: &mut Engine, peer_id: PeerId) -> WidgetFlags {
        let Some(peer) = self.ui.peers.iter().find(|p| p.id == peer_id) else {
            return WidgetFlags::default();
        };
        let target_doc = peer.cursor_doc_pos.or_else(|| {
            peer.viewport_doc_bounds
                .map(|[x0, y0, x1, y1]| [(x0 + x1) * 0.5, (y0 + y1) * 0.5])
        });
        target_doc.map_or_else(WidgetFlags::default, |c| self.center_camera_on(engine, c))
    }

    fn center_camera_on(&self, engine: &mut Engine, [tx, ty]: [f64; 2]) -> WidgetFlags {
        let vp_size = engine.camera.size();
        let zoom = engine.camera.total_zoom();
        let new_offset = Vector2::new(tx * zoom - vp_size.x * 0.5, ty * zoom - vp_size.y * 0.5);
        if !(sane_coord(tx) && sane_coord(ty) && new_offset.is_finite()) {
            return WidgetFlags::default();
        }
        engine.camera_set_offset(new_offset)
    }

    fn draw_ephemeral_lasers(&self, ui: &egui::Ui, canvas: Rect, engine: &Engine) {
        if self.ephemeral_lasers.is_empty() {
            return;
        }
        let transform = engine.camera.transform();
        let zoom = engine.camera.total_zoom() as f32;
        let painter = ui.painter_at(canvas);
        for laser in self
            .ephemeral_lasers
            .values()
            .filter(|l| l.points.len() > 1)
        {
            let [r, g, b, a] = laser.color;
            let fade = 1.0 - laser.received.elapsed().as_secs_f32() / LASER_FADE.as_secs_f32();
            let alpha = (f32::from(a) * fade.clamp(0.0, 1.0)) as u8;
            if alpha == 0 {
                continue;
            }
            let points: Vec<Pos2> = laser
                .points
                .iter()
                .map(|&(x, y)| {
                    let pt = transform.transform_point2(Vector2::new(x, y));
                    Pos2::new(canvas.min.x + pt.x as f32, canvas.min.y + pt.y as f32)
                })
                .collect();
            painter.add(egui::Shape::line(
                points.clone(),
                egui::Stroke::new(
                    laser.width * zoom,
                    egui::Color32::from_rgba_unmultiplied(r, g, b, alpha),
                ),
            ));
            painter.add(egui::Shape::line(
                points,
                egui::Stroke::new(zoom.max(1.0), egui::Color32::from_white_alpha(alpha)),
            ));
        }
    }

    pub fn draw_presence_overlay(
        &self,
        ui: &mut egui::Ui,
        canvas: Rect,
        engine: &Engine,
    ) -> Vec<CollabUiAction> {
        self.draw_ephemeral_lasers(ui, canvas, engine);
        if self.ui.peers.is_empty() {
            return Vec::new();
        }
        let local_id = self.ui.local_peer_id;
        let remote_only: Vec<RemotePeerView> = self
            .ui
            .peers
            .iter()
            .filter(|p| Some(p.id) != local_id)
            .cloned()
            .collect();
        if remote_only.is_empty() {
            return Vec::new();
        }
        let transform = engine.camera.transform();
        crate::panels::collab::draw_remote_presence_overlay(
            ui,
            canvas,
            &remote_only,
            move |[dx, dy]| {
                let pt = transform.transform_point2(Vector2::new(dx, dy));
                Pos2::new(canvas.min.x + pt.x as f32, canvas.min.y + pt.y as f32)
            },
        )
    }
}

fn to_wire_element(e: Element) -> WireElement {
    WireElement {
        x: e.pos.x,
        y: e.pos.y,
        pressure: e.pressure,
    }
}

fn from_wire_element(e: WireElement) -> Element {
    Element::new(Vector2::new(e.x, e.y), e.pressure)
}

fn to_wire_segment(seg: Segment) -> WireSegment {
    match seg {
        Segment::LineTo { end } => WireSegment::LineTo {
            end: to_wire_element(end),
        },
        Segment::QuadBezTo { cp, end } => WireSegment::QuadBezTo {
            cp: [cp.x, cp.y],
            end: to_wire_element(end),
        },
        Segment::CubBezTo { cp1, cp2, end } => WireSegment::CubBezTo {
            cp1: [cp1.x, cp1.y],
            cp2: [cp2.x, cp2.y],
            end: to_wire_element(end),
        },
    }
}

fn from_wire_segment(seg: WireSegment) -> Segment {
    match seg {
        WireSegment::LineTo { end } => Segment::LineTo {
            end: from_wire_element(end),
        },
        WireSegment::QuadBezTo { cp, end } => Segment::QuadBezTo {
            cp: Vector2::new(cp[0], cp[1]),
            end: from_wire_element(end),
        },
        WireSegment::CubBezTo { cp1, cp2, end } => Segment::CubBezTo {
            cp1: Vector2::new(cp1[0], cp1[1]),
            cp2: Vector2::new(cp2[0], cp2[1]),
            end: from_wire_element(end),
        },
    }
}

fn wire_segment_end(seg: &WireSegment) -> WireElement {
    match seg {
        WireSegment::LineTo { end }
        | WireSegment::QuadBezTo { end, .. }
        | WireSegment::CubBezTo { end, .. } => *end,
    }
}

fn segments_close(a: &Segment, b: &WireSegment) -> bool {
    let close_el = |e: Element, w: WireElement| {
        (e.pos.x - w.x).abs() < 1e-2
            && (e.pos.y - w.y).abs() < 1e-2
            && (e.pressure - w.pressure).abs() < 1e-2
    };
    match (a, b) {
        (Segment::LineTo { end: ea }, WireSegment::LineTo { end: eb }) => close_el(*ea, *eb),
        (Segment::QuadBezTo { cp: ca, end: ea }, WireSegment::QuadBezTo { cp: cb, end: eb }) => {
            (ca.x - cb[0]).abs() < 1e-2 && (ca.y - cb[1]).abs() < 1e-2 && close_el(*ea, *eb)
        }
        (
            Segment::CubBezTo {
                cp1: c1a,
                cp2: c2a,
                end: ea,
            },
            WireSegment::CubBezTo {
                cp1: c1b,
                cp2: c2b,
                end: eb,
            },
        ) => {
            (c1a.x - c1b[0]).abs() < 1e-2
                && (c1a.y - c1b[1]).abs() < 1e-2
                && (c2a.x - c2b[0]).abs() < 1e-2
                && (c2a.y - c2b[1]).abs() < 1e-2
                && close_el(*ea, *eb)
        }
        _ => false,
    }
}

fn apply_record_deltas(stroke: &mut Stroke, appended: &[WireSegment], translation: [f64; 2]) {
    if !appended.is_empty()
        && let Stroke::BrushStroke(brush) = stroke
    {
        brush.extend_w_segments(appended.iter().copied().map(from_wire_segment));
        brush.update_geometry();
    }
    if translation[0] != 0.0 || translation[1] != 0.0 {
        stroke.translate(Vector2::new(translation[0], translation[1]));
        stroke.update_geometry();
    }
}

fn fnv_hash(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

fn encode_layer(layer: StrokeLayer) -> i32 {
    match layer {
        StrokeLayer::UserLayer(n) => n as i32,
        StrokeLayer::Document => -1,
        StrokeLayer::Highlighter => -2,
        StrokeLayer::Image => -3,
    }
}

fn decode_layer(code: i32) -> StrokeLayer {
    match code {
        -1 => StrokeLayer::Document,
        -2 => StrokeLayer::Highlighter,
        -3 => StrokeLayer::Image,
        n if n >= 0 => StrokeLayer::UserLayer((n as u32).min(MAX_USER_LAYER)),
        _ => StrokeLayer::UserLayer(0),
    }
}

fn sane_coord(v: f64) -> bool {
    v.is_finite() && v.abs() <= MAX_FOLLOW_COORD
}

fn sanitize_peer_text(text: &str, max_chars: usize, fallback: &str) -> String {
    let cleaned: String = text
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{061C}'
                        | '\u{200B}'..='\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2060}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
        .take(max_chars)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mismatched_pin_blocks_before_connect() {
        let mut controller = CollabController::default();
        assert!(!controller.ui.advertise_lan);
        assert!(controller.device.is_none());
        controller.ui.host_pin = rnote_collab::secure::device_code(&[2; 32]);
        let code = ShareCode::new(
            "127.0.0.1",
            48210,
            "ABCDEFGHIJKLMNOPQRSTUVWXY2",
            [1; 32],
            None,
        );
        let _ = controller.join_session(&code.encode(), "Guest".into(), [1; 4]);
        assert!(controller.pending_join.is_none());
        assert!(
            matches!(controller.ui.status, CollabConnectionStatus::Error(ref reason) if reason.contains("saved pin"))
        );
    }

    #[test]
    fn reset_replaces_key_and_invite() {
        let mut controller = CollabController::default();
        let mut engine = Engine::default();
        controller.device = Some(Identity::generate().unwrap());
        controller.start_host(&mut engine, "host".into(), [1; 4], 0, false);
        let old = controller.session.as_ref().unwrap().share_code().clone();
        let _ = controller.handle_actions(
            &egui::Context::default(),
            vec![CollabUiAction::ResetAccess],
            Some(&mut engine),
        );
        let session = controller.session.as_ref().unwrap();
        assert_ne!(session.share_code().host_key, old.host_key);
        assert_ne!(session.share_code().token, old.token);
        assert!(session.approved_devices().unwrap().is_empty());
        assert!(controller.device.is_none());
        controller.stop_session();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "uses a disposable Windows Credential Manager entry"]
    fn windows_device_store_round_trip() {
        let entry = keyring::Entry::new("rnote-egui.test", &PeerId::random().to_string()).unwrap();
        assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));
        let created = access_device(&entry, false).unwrap().unwrap();
        let restored = access_device(&entry, false).unwrap().unwrap();
        access_device(&entry, true).unwrap();
        assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));
        assert_eq!(created.public, restored.public);
    }

    fn id(seq: u64) -> CollabStrokeId {
        CollabStrokeId {
            origin: PeerId(1),
            seq,
        }
    }

    #[test]
    fn peer_text_is_sanitized() {
        let hostile = "\u{202E}evil\u{0000}\n%s{}\u{200B}name";
        assert_eq!(sanitize_peer_text(hostile, 48, "Peer"), "evil%s{}name");
        assert_eq!(
            sanitize_peer_text(&"a".repeat(10_000), 48, "Peer")
                .chars()
                .count(),
            48
        );
        assert_eq!(sanitize_peer_text("\u{202E}\u{0007}", 48, "Peer"), "Peer");
    }

    #[test]
    fn coords_must_be_sane() {
        assert!(sane_coord(10.0));
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1.0e300] {
            assert!(!sane_coord(bad));
        }
    }

    #[test]
    fn hostile_strokes_are_rejected_without_state_change() {
        let mut c = CollabController::default();
        for payload in [
            &b"{"[..],
            br#"{"bitmapimage":{"image":{"pixel_width":4294967295,"pixel_height":4294967295,"data":""}}}"#,
            br#"{"diagramnode":{"bounds":{"mins":[0,0],"maxs":[1e300,1]}}}"#,
        ] {
            assert!(c.accept_remote_stroke(id(1), payload).is_none());
        }
        assert!(c.warned_invalid);
        assert_eq!(c.remote_total_bytes, 0);
        assert!(c.remote_stroke_bytes.is_empty());
    }

    #[test]
    fn stroke_count_budget_is_enforced() {
        let mut c = CollabController::default();
        let payload = br#"{"diagramnode":{}}"#;
        for seq in 0..MAX_REMOTE_STROKES as u64 {
            assert!(c.accept_remote_stroke(id(seq), payload).is_some());
        }
        assert!(c.accept_remote_stroke(id(u64::MAX), payload).is_none());
        assert!(c.accept_remote_stroke(id(0), payload).is_some());
    }

    #[test]
    fn concurrent_diagram_edits_merge_per_field() {
        use rnote_engine::diagram::{DiagramConnector, DiagramNode, DiagramShapeKind};

        let ser = |s: Stroke| serde_json::to_vec(&s).unwrap();
        let node = DiagramNode::with_default_size(DiagramShapeKind::RoundedRect, Vector2::ZERO);
        let conn = DiagramConnector::default();
        let mut a = CollabDocState::new(PeerId(1));
        let mut b = CollabDocState::new(PeerId(2));
        let ins_n = a.local_insert(ser(Stroke::DiagramNode(node.clone())), 0);
        let ins_c = a.local_insert(ser(Stroke::DiagramConnector(conn.clone())), 0);
        let (nid, cid) = (ins_n.stroke_id().unwrap(), ins_c.stroke_id().unwrap());
        for op in [&ins_n, &ins_c] {
            b.apply_op(op);
        }

        let mut moved = node.clone();
        moved.bounds = Aabb::new(Vector2::new(50.0, 50.0), Vector2::new(150.0, 100.0));
        let mut renamed = node.clone();
        renamed.label = "Renamed".into();
        let mut start_label = conn.clone();
        start_label.label_start = "1..*".into();
        let mut end_label = conn.clone();
        end_label.label_end = "0..1".into();
        let ops_a = [
            a.local_update(nid, ser(Stroke::DiagramNode(moved.clone())), 0),
            a.local_update(cid, ser(Stroke::DiagramConnector(start_label)), 0),
        ];
        let ops_b = [
            b.local_update(nid, ser(Stroke::DiagramNode(renamed)), 0),
            b.local_update(cid, ser(Stroke::DiagramConnector(end_label)), 0),
        ];
        for (x, y) in ops_b.iter().zip(&ops_a) {
            a.apply_op(x);
            b.apply_op(y);
        }
        assert_eq!(a.canonical_hash(), b.canonical_hash());

        let Ok(Stroke::DiagramNode(n)) =
            Stroke::from_remote_payload(&a.get_stroke(&nid).unwrap().payload)
        else {
            panic!("merged node must stay a diagram node");
        };
        assert_eq!(n.label, "Renamed");
        assert_eq!(n.bounds.mins, moved.bounds.mins);
        let Ok(Stroke::DiagramConnector(c)) =
            Stroke::from_remote_payload(&b.get_stroke(&cid).unwrap().payload)
        else {
            panic!("merged connector must stay a diagram connector");
        };
        assert_eq!(
            (c.label_start.as_str(), c.label_end.as_str()),
            ("1..*", "0..1")
        );
    }

    #[test]
    fn ephemeral_laser_trails_accumulate_and_bound_points() {
        let mut c = CollabController::default();
        let mut engine = Engine::default();
        let cid = id(7);
        let start = WireElement {
            x: 1.0,
            y: 2.0,
            pressure: 0.5,
        };
        let segs = vec![
            WireSegment::LineTo {
                end: WireElement {
                    x: 3.0,
                    y: 4.0,
                    pressure: 0.5,
                },
            },
            WireSegment::LineTo {
                end: WireElement {
                    x: 5.0,
                    y: 6.0,
                    pressure: 0.5,
                },
            },
        ];
        let dummy_op = CollabOp::LaserStart {
            id: cid,
            start,
            color: [255, 0, 0, 255],
            width: 6.0,
            hlc: rnote_collab::Hlc::new(1, 0, PeerId(1)),
        };
        c.apply_remote_outcomes(
            &mut engine,
            vec![
                (
                    dummy_op.clone(),
                    ApplyOutcome::EphemeralInsert {
                        id: cid,
                        start,
                        color: [255, 0, 0, 255],
                        width: 6.0,
                    },
                ),
                (
                    dummy_op,
                    ApplyOutcome::EphemeralAppendPoints {
                        id: cid,
                        from_index: 0,
                        segments: segs,
                    },
                ),
            ],
        );
        assert_eq!(c.ephemeral_lasers[&cid].points.len(), 3);
        assert!(engine.collab_stroke_keys().is_empty());
    }

    #[test]
    fn user_layer_is_clamped() {
        assert!(matches!(
            decode_layer(i32::MAX),
            StrokeLayer::UserLayer(MAX_USER_LAYER)
        ));
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn saved_device(delete: bool) -> anyhow::Result<Option<Identity>> {
    let entry = keyring::Entry::new("rnote-egui.collaboration", "device-v1")?;
    access_device(&entry, delete)
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn access_device(entry: &keyring::Entry, delete: bool) -> anyhow::Result<Option<Identity>> {
    if delete {
        entry.delete_credential()?;
        return Ok(None);
    }
    let bytes = match entry.get_secret() {
        Ok(bytes) => bytes,
        Err(keyring::Error::NoEntry) => {
            let device = Identity::generate()?;
            entry.set_secret(device.secret_for_storage())?;
            entry.get_secret()?
        }
        Err(e) => return Err(e.into()),
    };
    Ok(Some(Identity::restore(bytes.into())?))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn saved_device(_: bool) -> anyhow::Result<Option<Identity>> {
    anyhow::bail!("System credential storage unavailable on this platform")
}
