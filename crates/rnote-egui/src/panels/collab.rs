//! P2P Collaboration UI & Canvas Presence Overlay.
//!
//! Provides the headerbar live-session pill, the Share / Join / Active Session modal dialog,
//! and the Figma-style remote cursor canvas overlay using Rnote's Studio Neutral design language.

use super::form;
use crate::theme;
use eframe::egui::{
    self, Align, Color32, Context, CornerRadius, FontId, Frame, Id, Layout, Margin, Modal, Pos2,
    Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui, epaint::PathShape, pos2, vec2,
};
use rnote_collab::PeerId;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Eight high-contrast, tasteful peer cursor colors designed to read clearly on both
/// light and dark Studio Neutral canvases.
pub const PEER_COLOR_SWATCHES: [[u8; 4]; 8] = [
    [0x0D, 0x99, 0xFF, 0xFF], // Studio Blue
    [0x10, 0xB9, 0x81, 0xFF], // Emerald
    [0x8B, 0x5C, 0xF6, 0xFF], // Violet
    [0xF4, 0x3F, 0x5E, 0xFF], // Rose
    [0xF5, 0x9E, 0x0B, 0xFF], // Amber
    [0x14, 0xB8, 0xA6, 0xFF], // Teal
    [0x63, 0x66, 0xF1, 0xFF], // Indigo
    [0xF9, 0x73, 0x16, 0xFF], // Orange
];

const DEFAULT_CUSTOM_PORT: u16 = 48210;
const COPY_FEEDBACK_DURATION: Duration = Duration::from_secs(2);
const EMERALD_LIGHT: Color32 = Color32::from_rgb(0x10, 0xB9, 0x81);
const EMERALD_DARK: Color32 = Color32::from_rgb(0x34, 0xD3, 0x99);
const AMBER_ACCENT: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);

/// Current P2P collaboration connection state shown by the UI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CollabConnectionStatus {
    #[default]
    Disconnected,
    Hosting {
        share_code: String,
        listen_addr: String,
        peer_count: usize,
        read_only: bool,
    },
    Connecting {
        target: String,
    },
    Connected {
        peer_count: usize,
        host_label: String,
    },
    Error(String),
}

/// View-model for a remote peer in the session list and on the canvas overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct RemotePeerView {
    pub id: PeerId,
    pub name: String,
    pub color: [u8; 4],
    pub cursor_doc_pos: Option<[f64; 2]>,
    /// Friend's visible document viewport `[min_x, min_y, max_x, max_y]` in document coordinates.
    pub viewport_doc_bounds: Option<[f64; 4]>,
    /// Bounding boxes `[min_x, min_y, max_x, max_y]` of strokes/nodes the friend currently has selected.
    pub selected_doc_bounds: Vec<[f64; 4]>,
    pub active_tool: String,
    pub is_drawing: bool,
    pub is_host: bool,
    pub latency_ms: Option<u32>,
}

/// A live collaboration session discovered automatically on the local network.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredLanSession {
    pub name: String,
    pub host_name: String,
    /// `host:port` only; joining still needs the secret share code from the host.
    pub address: String,
    pub peer_count: usize,
}

/// How long a freshly created invite code stays valid.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InviteTtl {
    Min5,
    #[default]
    Min10,
    Hour1,
    Session,
}

impl InviteTtl {
    const ALL: [Self; 4] = [Self::Min5, Self::Min10, Self::Hour1, Self::Session];

    pub fn duration(self) -> Option<Duration> {
        match self {
            Self::Min5 => Some(Duration::from_secs(5 * 60)),
            Self::Min10 => Some(Duration::from_secs(10 * 60)),
            Self::Hour1 => Some(Duration::from_secs(60 * 60)),
            Self::Session => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Min5 => "5 min",
            Self::Min10 => "10 min",
            Self::Hour1 => "1 hour",
            Self::Session => "Session",
        }
    }
}

/// Host's answer to a joiner waiting for approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalChoice {
    Allow,
    AllowReadOnly,
    Deny,
}

/// A guest that holds a valid invite and waits for the host's decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    pub device: String,
    pub id: u64,
    pub name: String,
    pub sas: String,
}

const MAX_PENDING_APPROVALS: usize = 8;
const MAX_APPROVAL_NAME_CHARS: usize = 32;

/// Joiners awaiting the host's decision; only the oldest is prompted at a time.
#[derive(Debug, Clone, Default)]
pub struct ApprovalQueue {
    pending: VecDeque<PendingApproval>,
}

impl ApprovalQueue {
    /// Queues a request with a display-safe name. Returns `false` (and drops it) when the queue
    /// is full or the id is already queued.
    #[cfg(test)]
    pub fn push(&mut self, id: u64, name: &str, sas: String) -> bool {
        self.push_device(id, name, sas, String::new())
    }

    pub fn push_device(&mut self, id: u64, name: &str, sas: String, device: String) -> bool {
        if self.pending.len() >= MAX_PENDING_APPROVALS || self.pending.iter().any(|r| r.id == id) {
            return false;
        }
        let name: String = name
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .take(MAX_APPROVAL_NAME_CHARS)
            .collect();
        let name = if name.trim().is_empty() {
            "Unnamed guest".to_owned()
        } else {
            name
        };
        self.pending.push_back(PendingApproval {
            id,
            name,
            sas,
            device,
        });
        true
    }

    /// Drops a request whose guest left or timed out.
    pub fn cancel(&mut self, id: u64) {
        self.pending.retain(|r| r.id != id);
    }

    pub fn current(&self) -> Option<&PendingApproval> {
        self.pending.front()
    }

    /// Answers the request being prompted and returns the action to execute.
    pub fn resolve(&mut self, choice: ApprovalChoice) -> Option<CollabUiAction> {
        let request = self.pending.pop_front()?;
        Some(CollabUiAction::ResolveJoin {
            id: request.id,
            choice,
        })
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

/// Active tab inside the collaboration dialog when disconnected.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CollabTab {
    #[default]
    Share,
    Join,
}

/// Complete UI state for the collaboration headerbar button, modal dialog, and presence overlay.
#[derive(Debug, Clone)]
pub struct CollabUiState {
    pub advertise_lan: bool,
    pub device: Option<String>,
    pub device_busy: bool,
    pub host_pin: String,
    pub approved_devices: Vec<(PeerId, String)>,
    pub open: bool,
    pub active_tab: CollabTab,
    pub status: CollabConnectionStatus,
    pub display_name: String,
    pub color: [u8; 4],
    pub use_custom_port: bool,
    pub custom_port: u16,
    pub read_only: bool,
    pub join_share_code: String,
    pub copy_feedback_until: Option<Instant>,
    pub discovered_sessions: Vec<DiscoveredLanSession>,
    pub peers: Vec<RemotePeerView>,
    pub local_peer_id: Option<PeerId>,
    /// Peer whose viewport the local camera is currently following, if any.
    pub following_peer_id: Option<PeerId>,
    /// Lifetime applied to the next invite the host creates.
    pub invite_ttl: InviteTtl,
    /// Whether the next invite is burned by the first successful join.
    pub single_use: bool,
    /// Whether the host currently accepts an invite (not used up, expired or revoked).
    pub invite_live: bool,
    /// Seconds until the active invite expires; `None` when it lasts for the session.
    pub invite_remaining_secs: Option<u64>,
    pub approvals: ApprovalQueue,
    /// Short authentication string of the guest's own connection, to read out to the host.
    pub join_sas: Option<String>,
}

impl Default for CollabUiState {
    fn default() -> Self {
        Self {
            open: false,
            advertise_lan: false,
            device: None,
            device_busy: false,
            host_pin: String::new(),
            approved_devices: Vec::new(),
            active_tab: CollabTab::Share,
            status: CollabConnectionStatus::Disconnected,
            display_name: random_display_name(),
            color: PEER_COLOR_SWATCHES[0],
            use_custom_port: false,
            custom_port: DEFAULT_CUSTOM_PORT,
            read_only: false,
            join_share_code: String::new(),
            copy_feedback_until: None,
            discovered_sessions: Vec::new(),
            peers: Vec::new(),
            local_peer_id: None,
            following_peer_id: None,
            invite_ttl: InviteTtl::default(),
            single_use: true,
            invite_live: false,
            invite_remaining_secs: None,
            approvals: ApprovalQueue::default(),
            join_sas: None,
        }
    }
}

impl CollabUiState {
    /// Returns `0` when using automatic OS port assignment, or the configured custom port.
    pub fn effective_port(&self) -> u16 {
        if self.use_custom_port {
            self.custom_port
        } else {
            0
        }
    }

    /// Triggers the "Copied!" confirmation state for [`COPY_FEEDBACK_DURATION`].
    pub fn mark_copied(&mut self) {
        self.copy_feedback_until = Some(Instant::now() + COPY_FEEDBACK_DURATION);
    }

    /// Whether the temporary "Copied!" confirmation badge is currently active.
    pub fn is_copy_feedback_active(&self) -> bool {
        self.copy_feedback_until
            .is_some_and(|until| Instant::now() < until)
    }

    /// Whether a live collaboration session is currently active (hosting or connected).
    pub fn is_active(&self) -> bool {
        matches!(
            self.status,
            CollabConnectionStatus::Hosting { .. } | CollabConnectionStatus::Connected { .. }
        )
    }

    /// Whether the local user is hosting the active session.
    pub fn is_hosting(&self) -> bool {
        matches!(self.status, CollabConnectionStatus::Hosting { .. })
    }

    /// Total number of participants in the session, including the local user.
    pub fn total_peer_count(&self) -> usize {
        match &self.status {
            CollabConnectionStatus::Hosting { peer_count, .. }
            | CollabConnectionStatus::Connected { peer_count, .. } => {
                (*peer_count).max(self.peers.len() + 1)
            }
            _ => 0,
        }
    }
}

/// Actions emitted by [`draw_collab_dialog`] for the application controller to execute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollabUiAction {
    ResetAccess,
    LoadDevice,
    ForgetDevice,
    UseTemporaryKey,
    StartHost {
        display_name: String,
        color: [u8; 4],
        port: u16,
        read_only: bool,
    },
    StopSession,
    JoinSession {
        share_code: String,
        display_name: String,
        color: [u8; 4],
    },
    KickPeer(PeerId),
    /// Answer a joiner waiting for approval.
    ResolveJoin {
        id: u64,
        choice: ApprovalChoice,
    },
    /// Replace the active invite with a fresh one using the selected lifetime and reuse rule.
    NewInvite,
    /// Invalidate the active invite and deny every waiting joiner.
    RevokeInvites,
    CopyShareCode(String),
    RefreshLanDiscovery,
    /// Pan/center the local camera onto the given peer's current location.
    JumpToPeer(PeerId),
    /// Start or stop continuously following the given peer's viewport.
    ToggleFollowPeer(PeerId),
}

/// Checks whether a user-entered share code matches the expected `RNOTE-...` format.
pub fn is_valid_share_code(code: &str) -> bool {
    let trimmed = code.trim();
    let Some(rest) = trimmed
        .strip_prefix("RNOTE-")
        .or_else(|| trimmed.strip_prefix("rnote-"))
    else {
        return false;
    };
    let payload_len = rest.chars().filter(|c| c.is_ascii_alphanumeric()).count();
    payload_len >= 4
}

/// Draws the collaboration status button / live pill inside the headerbar.
///
/// - When disconnected: subtle "Share" button with a custom-painted P2P/people icon.
/// - When connecting: compact pill with pulsing amber indicator.
/// - When hosting or connected: crisp live pill with emerald pulsing dot, up to 3 overlapping
///   colored peer avatar circles (+ `+N` overflow badge), and live participant count.
pub fn draw_collab_header_button(ui: &mut Ui, state: &mut CollabUiState) -> Response {
    let p = theme::palette(ui);
    let dark = ui.visuals().dark_mode;
    let emerald = if dark { EMERALD_DARK } else { EMERALD_LIGHT };

    match &state.status {
        CollabConnectionStatus::Disconnected | CollabConnectionStatus::Error(_) => {
            let has_error = matches!(state.status, CollabConnectionStatus::Error(_));
            let height = 30.0;
            let text_galley = ui.painter().layout_no_wrap(
                String::from("Share"),
                FontId::proportional(13.5),
                p.fg,
            );
            let icon_w = 18.0;
            let pad_x = 10.0;
            let gap = 6.0;
            let width = pad_x + icon_w + gap + text_galley.size().x + pad_x;

            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
            if ui.is_rect_visible(rect) {
                let bg = if state.open || response.is_pointer_button_down_on() {
                    p.fg.gamma_multiply(0.14)
                } else if response.hovered() {
                    p.fg.gamma_multiply(0.09)
                } else {
                    p.fg.gamma_multiply(0.04)
                };
                let border_color = if state.open {
                    p.accent
                } else if has_error {
                    p.destructive.gamma_multiply(0.7)
                } else {
                    p.borders
                };

                let painter = ui.painter();
                painter.rect(
                    rect,
                    CornerRadius::same(15),
                    bg,
                    Stroke::new(1.0, border_color),
                    StrokeKind::Inside,
                );

                let icon_center = pos2(rect.left() + pad_x + icon_w * 0.5, rect.center().y);
                paint_collab_icon(painter, icon_center, 15.0, p.fg);

                if has_error {
                    painter.circle_filled(
                        pos2(icon_center.x + 6.5, icon_center.y - 5.5),
                        3.0,
                        p.destructive,
                    );
                }

                let text_pos = pos2(
                    rect.left() + pad_x + icon_w + gap,
                    rect.center().y - text_galley.size().y * 0.5,
                );
                painter.galley(text_pos, text_galley, p.fg);
            }

            if response.clicked() {
                state.open = !state.open;
            }
            response.on_hover_text(if has_error {
                "Collaboration error — click to inspect"
            } else {
                "Share or join a live P2P session"
            })
        }
        CollabConnectionStatus::Connecting { target } => {
            let height = 30.0;
            let label = String::from("Connecting…");
            let text_galley = ui
                .painter()
                .layout_no_wrap(label, FontId::proportional(13.0), p.fg);
            let pad_x = 10.0;
            let dot_w = 10.0;
            let gap = 6.0;
            let width = pad_x + dot_w + gap + text_galley.size().x + pad_x;

            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
            if ui.is_rect_visible(rect) {
                let bg = if response.hovered() {
                    p.fg.gamma_multiply(0.10)
                } else {
                    p.fg.gamma_multiply(0.05)
                };
                let painter = ui.painter();
                painter.rect(
                    rect,
                    CornerRadius::same(15),
                    bg,
                    Stroke::new(1.0, AMBER_ACCENT.gamma_multiply(0.65)),
                    StrokeKind::Inside,
                );
                let time = ui.ctx().input(|i| i.time);
                let dot_center = pos2(rect.left() + pad_x + 4.5, rect.center().y);
                paint_pulsing_dot(painter, dot_center, 3.5, AMBER_ACCENT, time);
                ui.ctx().request_repaint_after(Duration::from_millis(50));

                let text_pos = pos2(
                    rect.left() + pad_x + dot_w + gap,
                    rect.center().y - text_galley.size().y * 0.5,
                );
                painter.galley(text_pos, text_galley, p.fg);
            }
            let tooltip = format!("Connecting to {target}");
            if response.clicked() {
                state.open = !state.open;
            }
            response.on_hover_text(tooltip)
        }
        CollabConnectionStatus::Hosting { .. } | CollabConnectionStatus::Connected { .. } => {
            let total_count = state.total_peer_count().max(1);
            let tooltip = match &state.status {
                CollabConnectionStatus::Hosting { read_only, .. } => {
                    let mode = if *read_only { "view-only" } else { "editable" };
                    format!("Hosting live session ({mode}) · {total_count} online")
                }
                CollabConnectionStatus::Connected { host_label, .. } => {
                    format!("Connected to {host_label} · {total_count} online")
                }
                _ => String::new(),
            };

            // Collect avatars to display: remote peers first, falling back to local user if alone.
            let mut avatars: Vec<(String, Color32)> = state
                .peers
                .iter()
                .map(|peer| (peer.name.clone(), rgba_to_color32(peer.color)))
                .collect();
            if avatars.is_empty() {
                avatars.push((state.display_name.clone(), rgba_to_color32(state.color)));
            }
            let visible_avatars = avatars.len().min(3);
            let overflow = avatars.len().saturating_sub(3);

            let height = 30.0;
            let pad_x = 9.0;
            let dot_slot = 12.0;
            let avatar_d = 20.0;
            let avatar_step = 14.0;
            let avatars_w = if visible_avatars > 0 {
                avatar_d + (visible_avatars - 1) as f32 * avatar_step
            } else {
                0.0
            };
            let overflow_w = if overflow > 0 { avatar_step + 4.0 } else { 0.0 };

            let count_galley = ui.painter().layout_no_wrap(
                total_count.to_string(),
                FontId::proportional(13.0),
                p.fg,
            );

            let width = pad_x
                + dot_slot
                + 4.0
                + avatars_w
                + overflow_w
                + 6.0
                + count_galley.size().x
                + pad_x;

            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
            if ui.is_rect_visible(rect) {
                let bg = if state.open || response.is_pointer_button_down_on() {
                    emerald.gamma_multiply(if dark { 0.22 } else { 0.16 })
                } else if response.hovered() {
                    emerald.gamma_multiply(if dark { 0.16 } else { 0.11 })
                } else {
                    emerald.gamma_multiply(if dark { 0.11 } else { 0.07 })
                };
                let border = if state.open {
                    emerald
                } else {
                    emerald.gamma_multiply(if dark { 0.55 } else { 0.45 })
                };

                let painter = ui.painter();
                painter.rect(
                    rect,
                    CornerRadius::same(15),
                    bg,
                    Stroke::new(1.0, border),
                    StrokeKind::Inside,
                );

                // Pulsing emerald status dot
                let time = ui.ctx().input(|i| i.time);
                let dot_center = pos2(rect.left() + pad_x + 5.0, rect.center().y);
                paint_pulsing_dot(painter, dot_center, 3.5, emerald, time);
                ui.ctx().request_repaint_after(Duration::from_millis(50));

                // Overlapping colored peer avatar circles
                let mut x = rect.left() + pad_x + dot_slot + 4.0 + avatar_d * 0.5;
                for (name, color) in avatars.iter().take(visible_avatars) {
                    paint_avatar_circle(
                        painter,
                        pos2(x, rect.center().y),
                        avatar_d * 0.5,
                        *color,
                        p.headerbar_bg,
                        name,
                        10.5,
                    );
                    x += avatar_step;
                }

                // "+N" overflow badge
                if overflow > 0 {
                    let badge_center = pos2(x + 2.0, rect.center().y);
                    painter.circle_filled(badge_center, avatar_d * 0.5, p.card_bg);
                    painter.circle_stroke(
                        badge_center,
                        avatar_d * 0.5,
                        Stroke::new(1.5, p.headerbar_bg),
                    );
                    let plus_galley = painter.layout_no_wrap(
                        format!("+{overflow}"),
                        FontId::proportional(9.5),
                        p.fg_muted,
                    );
                    painter.galley(
                        badge_center - plus_galley.size() * 0.5,
                        plus_galley,
                        p.fg_muted,
                    );
                    x += avatar_step + 4.0;
                }

                let count_x = x - avatar_step + avatar_d * 0.5 + 6.0;
                let count_pos = pos2(count_x, rect.center().y - count_galley.size().y * 0.5);
                painter.galley(count_pos, count_galley, p.fg);
            }

            if response.clicked() {
                state.open = !state.open;
            }
            response.on_hover_text(tooltip)
        }
    }
}

/// Draws the Collaboration modal dialog (Share / Join tabs when disconnected, live session
/// management when hosting or connected).
///
/// Returns any [`CollabUiAction`]s triggered by user interaction this frame.
pub fn draw_collab_dialog(ctx: &Context, state: &mut CollabUiState) -> Vec<CollabUiAction> {
    let mut actions = draw_collab_dialog_with_rect(ctx, state).0;
    actions.extend(draw_join_approval(ctx, state));
    actions
}

/// Prompts for the oldest waiting joiner, even while the collaboration dialog is closed. The
/// host reads the security code aloud to the guest so nobody joins through a stolen invite.
fn draw_join_approval(ctx: &Context, state: &mut CollabUiState) -> Option<CollabUiAction> {
    let request = state.approvals.current()?.clone();
    let mut choice = None;
    Modal::new(Id::unique("collab-join-approval")).show(ctx, |ui| {
        ui.set_width(380.0);
        let p = theme::palette(ui);
        ui.heading(RichText::new("Allow to join?").strong());
        ui.add_space(6.0);
        ui.label(RichText::new(&request.name).strong().size(16.0));
        ui.label("Guest public key");
        ui.monospace(&request.device);
        ui.label(
            RichText::new("has a valid invite and wants to join this document.").color(p.fg_muted),
        );
        ui.add_space(10.0);
        theme::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("Security code")
                        .small()
                        .strong()
                        .color(p.fg_muted),
                );
                ui.label(
                    RichText::new(&request.sas)
                        .monospace()
                        .strong()
                        .size(30.0)
                        .color(p.fg),
                );
                ui.label(
                    RichText::new("Ask them to read the code on their screen. Deny if it differs.")
                        .small()
                        .color(p.fg_muted),
                );
            });
        });
        let queued = state.approvals.pending.len() - 1;
        if queued > 0 {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("{queued} more waiting"))
                    .small()
                    .color(p.fg_muted),
            );
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("Deny").color(p.destructive))
                        .min_size(vec2(84.0, 30.0)),
                )
                .clicked()
            {
                choice = Some(ApprovalChoice::Deny);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(theme::suggested_button(ui, "Allow").min_size(vec2(84.0, 30.0)))
                    .clicked()
                {
                    choice = Some(ApprovalChoice::Allow);
                }
                if ui
                    .add(egui::Button::new("Allow read-only").min_size(vec2(120.0, 30.0)))
                    .clicked()
                {
                    choice = Some(ApprovalChoice::AllowReadOnly);
                }
            });
        });
    });
    state.approvals.resolve(choice?)
}

fn draw_collab_dialog_with_rect(
    ctx: &Context,
    state: &mut CollabUiState,
) -> (Vec<CollabUiAction>, Option<Rect>) {
    let mut actions = Vec::new();
    if !state.open {
        return (actions, None);
    }

    if let Some(until) = state.copy_feedback_until {
        let now = Instant::now();
        if now < until {
            ctx.request_repaint_after(until - now);
        } else {
            state.copy_feedback_until = None;
        }
    }

    let mut close_requested = false;
    let modal_response = Modal::new(Id::unique("collab-dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.set_max_width(420.0);
        let p = theme::palette(ui);

        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
            paint_collab_icon(ui.painter(), icon_rect.center(), 17.0, p.accent);
            ui.add_space(2.0);
            let title = if state.is_active() {
                "Live Collaboration"
            } else {
                "Collaborate"
            };
            ui.heading(RichText::new(title).strong());

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if close_icon_button(ui).on_hover_text("Close").clicked() {
                    close_requested = true;
                }
            });
        });

        ui.add_space(8.0);

        match state.status.clone() {
            CollabConnectionStatus::Disconnected => {
                draw_disconnected_view(ui, state, &mut actions);
            }
            CollabConnectionStatus::Error(err) => {
                draw_error_banner(ui, &err);
                ui.add_space(8.0);
                draw_disconnected_view(ui, state, &mut actions);
            }
            CollabConnectionStatus::Connecting { target } => {
                draw_connecting_view(ui, &target, state.join_sas.as_deref(), &mut actions);
            }
            CollabConnectionStatus::Hosting {
                share_code,
                listen_addr,
                read_only,
                ..
            } => {
                draw_active_session_view(
                    ui,
                    state,
                    Some((&share_code, &listen_addr)),
                    None,
                    read_only,
                    &mut actions,
                );
            }
            CollabConnectionStatus::Connected { host_label, .. } => {
                draw_active_session_view(ui, state, None, Some(&host_label), false, &mut actions);
            }
        }
    });

    let modal_rect = modal_response.response.rect;
    if close_requested || modal_response.should_close() {
        state.open = false;
    }

    (actions, Some(modal_rect))
}

fn draw_error_banner(ui: &mut Ui, message: &str) {
    let p = theme::palette(ui);
    let dark = ui.visuals().dark_mode;
    Frame::new()
        .fill(p.destructive.gamma_multiply(if dark { 0.16 } else { 0.09 }))
        .stroke(Stroke::new(1.0, p.destructive.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Connection failed:")
                        .strong()
                        .color(p.destructive),
                );
                ui.label(RichText::new(message).color(p.fg));
            });
        });
}

fn draw_disconnected_view(
    ui: &mut Ui,
    state: &mut CollabUiState,
    actions: &mut Vec<CollabUiAction>,
) {
    if state.device_busy {
        ui.spinner();
        ui.label("Waiting for the system credential store…");
        return;
    }
    draw_segmented_tabs(ui, &mut state.active_tab);
    if state.active_tab == CollabTab::Join && !state.host_pin.trim().is_empty() {
        ui.small("Host key required · change under Device identity and privacy");
    }
    ui.add_space(10.0);

    ui.collapsing("Device identity and privacy", |ui| {
        if let Some(code) = &state.device {
            ui.label("My public key · compare privately with your peer");
            ui.monospace(code);
            ui.horizontal(|ui| {
                if ui.button("Copy public key").clicked() { ui.ctx().copy_text(code.clone()); }
                if ui.button("Use temporary keys").clicked() { actions.push(CollabUiAction::UseTemporaryKey); }
            });
            ui.collapsing("Show public QR code", |ui| draw_device_qr(ui, code));
            ui.collapsing("Remove saved identity", |ui| {
                ui.label("Deleting this device key is permanent. Share your new public key with your contacts.");
                if ui.button("Delete key from credential store").clicked() { actions.push(CollabUiAction::ForgetDevice); }
            });
        } else {
            ui.label("Temporary keys by default. A saved key lets others recognize this device across sessions.");
            if ui.button("Load or create key in system credential store").clicked() {
                actions.push(CollabUiAction::LoadDevice);
            }
        }
        if state.active_tab == CollabTab::Share {
            ui.checkbox(&mut state.advertise_lan, "Advertise this session on the local network");
            if state.advertise_lan { ui.small("Local devices can see your name, session, port and participant count."); }
        } else {
            ui.label("Require this host public key across sessions");
            ui.add(egui::TextEdit::singleline(&mut state.host_pin).hint_text("Optional · paste a separately verified public key"));
            ui.small("Check this with the host outside Rnote. Clear to allow other hosts.");
        }
    });
    match state.active_tab {
        CollabTab::Share => draw_share_tab(ui, state, actions),
        CollabTab::Join => draw_join_tab(ui, state, actions),
    }
}

fn draw_device_qr(ui: &mut Ui, code: &str) {
    let Ok(qr) = qrcode::QrCode::new(code) else {
        return;
    };
    let step = 4.0;
    let size = (qr.width() + 8) as f32 * step;
    let (area, _) = ui.allocate_exact_size(vec2(size, size), egui::Sense::hover());
    ui.painter().rect_filled(area, 0.0, Color32::WHITE);
    for y in 0..qr.width() {
        for x in 0..qr.width() {
            if qr[(x, y)] == qrcode::Color::Dark {
                let min = area.min + vec2((x + 4) as f32, (y + 4) as f32) * step;
                ui.painter().rect_filled(
                    Rect::from_min_size(min, vec2(step, step)),
                    0.0,
                    Color32::BLACK,
                );
            }
        }
    }
}

fn draw_segmented_tabs(ui: &mut Ui, active: &mut CollabTab) {
    let p = theme::palette(ui);
    let total_w = ui.available_width();
    let track_h = 34.0;

    Frame::new()
        .fill(p.window_bg)
        .stroke(Stroke::new(1.0, p.borders_subtle))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            ui.set_width((total_w - 8.0).max(120.0));
            ui.spacing_mut().item_spacing.x = 4.0;
            let seg_w = ((ui.available_width() - 4.0) * 0.5).max(60.0);
            let seg_h = track_h - 6.0;

            ui.horizontal(|ui| {
                for (tab, label) in [
                    (CollabTab::Share, "Share Document"),
                    (CollabTab::Join, "Join Session"),
                ] {
                    let selected = *active == tab;
                    let (rect, resp) = ui.allocate_exact_size(vec2(seg_w, seg_h), Sense::click());
                    if ui.is_rect_visible(rect) {
                        let fill = if selected {
                            p.card_bg
                        } else if resp.hovered() {
                            p.fg.gamma_multiply(0.05)
                        } else {
                            Color32::TRANSPARENT
                        };
                        let stroke = if selected {
                            Stroke::new(1.0, p.borders)
                        } else {
                            Stroke::NONE
                        };
                        ui.painter().rect(
                            rect,
                            CornerRadius::same(6),
                            fill,
                            stroke,
                            StrokeKind::Inside,
                        );

                        let text_color = if selected { p.fg } else { p.fg_muted };
                        let galley = ui.painter().layout_no_wrap(
                            label.to_owned(),
                            FontId::proportional(13.5),
                            text_color,
                        );
                        ui.painter().galley(
                            rect.center() - galley.size() * 0.5,
                            galley,
                            text_color,
                        );
                    }
                    if resp.clicked() {
                        *active = tab;
                    }
                }
            });
        });
}

fn draw_share_tab(ui: &mut Ui, state: &mut CollabUiState, actions: &mut Vec<CollabUiAction>) {
    let p = theme::palette(ui);

    theme::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;

        labeled_field_row(ui, "Your Name", "Shown next to your cursor", |ui| {
            ui.add_sized(
                vec2(190.0, 28.0),
                egui::TextEdit::singleline(&mut state.display_name).hint_text("Display name"),
            );
        });

        theme::paint_card_divider(ui);

        // Cursor color swatches
        labeled_field_row(ui, "Cursor Color", "Identifies your strokes", |ui| {
            draw_color_swatches(ui, &mut state.color);
        });

        theme::paint_card_divider(ui);

        // Port selector (Auto / Custom)
        labeled_field_row(
            ui,
            "Network Port",
            "Automatic or fixed TCP/UDP port",
            |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if pill_choice(ui, "Auto", !state.use_custom_port).clicked() {
                        state.use_custom_port = false;
                    }
                    if pill_choice(ui, "Custom", state.use_custom_port).clicked() {
                        state.use_custom_port = true;
                    }
                    if state.use_custom_port {
                        ui.add_sized(
                            vec2(68.0, 26.0),
                            egui::DragValue::new(&mut state.custom_port)
                                .range(1024..=65535)
                                .speed(1.0),
                        );
                    }
                });
            },
        );

        theme::paint_card_divider(ui);

        // Permissions toggle ("Allow peers to edit" vs "View only")
        let mut allow_edit = !state.read_only;
        let subtitle = if allow_edit {
            "Connected peers can draw and edit"
        } else {
            "View only — peers can watch your canvas"
        };
        labeled_field_row(ui, "Allow Peers to Edit", subtitle, |ui| {
            if form::toggle_switch(ui, &mut allow_edit).changed() {
                state.read_only = !allow_edit;
            }
        });

        theme::paint_card_divider(ui);
        draw_invite_options(ui, state);
    });

    ui.add_space(12.0);

    let can_start = !state.display_name.trim().is_empty();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Direct P2P · No cloud server required")
                .small()
                .color(p.fg_muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let btn = theme::suggested_button(ui, "Start Sharing").min_size(vec2(132.0, 32.0));
            if ui.add_enabled(can_start, btn).clicked() {
                actions.push(CollabUiAction::StartHost {
                    display_name: state.display_name.trim().to_owned(),
                    color: state.color,
                    port: state.effective_port(),
                    read_only: state.read_only,
                });
            }
        });
    });
}

/// A friendly default name like "Swift Otter", used until the user picks their own.
pub fn random_display_name() -> String {
    const ADJECTIVES: [&str; 12] = [
        "Swift", "Calm", "Bright", "Bold", "Curious", "Gentle", "Lucky", "Mellow", "Nimble",
        "Quiet", "Sunny", "Witty",
    ];
    const ANIMALS: [&str; 12] = [
        "Otter", "Fox", "Heron", "Lynx", "Panda", "Falcon", "Gecko", "Koala", "Orca", "Robin",
        "Tiger", "Whale",
    ];
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() as usize);
    format!(
        "{} {}",
        ADJECTIVES[nanos % ADJECTIVES.len()],
        ANIMALS[nanos / ADJECTIVES.len() % ANIMALS.len()]
    )
}

fn invite_status_line(state: &CollabUiState) -> String {
    match (state.invite_live, state.invite_remaining_secs) {
        (false, _) => "Used up, expired or revoked. Create a new invite to add people.".to_owned(),
        (true, Some(secs)) => format!("Expires in {}:{:02}", secs / 60, secs % 60),
        (true, None) => "Valid until you stop sharing or revoke it.".to_owned(),
    }
}

/// Lifetime and single-use controls for the next invite.
fn draw_invite_options(ui: &mut Ui, state: &mut CollabUiState) {
    let muted = theme::palette(ui).fg_muted;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label("Invite Lifetime");
        ui.label(
            RichText::new("The code stops working after this")
                .small()
                .color(muted),
        );
    });
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for ttl in InviteTtl::ALL {
            if pill_choice(ui, ttl.label(), state.invite_ttl == ttl).clicked() {
                state.invite_ttl = ttl;
            }
        }
    });
    theme::paint_card_divider(ui);
    let subtitle = if state.single_use {
        "The first person to join uses it up"
    } else {
        "Anyone with the code can ask to join until it expires"
    };
    labeled_field_row(ui, "Single-use Code", subtitle, |ui| {
        form::toggle_switch(ui, &mut state.single_use);
    });
}

fn draw_join_tab(ui: &mut Ui, state: &mut CollabUiState, actions: &mut Vec<CollabUiAction>) {
    let p = theme::palette(ui);
    let dark = ui.visuals().dark_mode;
    let emerald = if dark { EMERALD_DARK } else { EMERALD_LIGHT };

    theme::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 8.0;

        // Share code header + inline validation badge
        let trimmed = state.join_share_code.trim();
        let valid_code = is_valid_share_code(trimmed);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Share Code").strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if trimmed.is_empty() {
                    ui.label(RichText::new("Paste host code").small().color(p.fg_muted));
                } else if valid_code {
                    draw_role_badge(ui, "Valid code", emerald, emerald.gamma_multiply(0.14));
                } else {
                    draw_role_badge(
                        ui,
                        "Expected RNOTE-…",
                        p.destructive,
                        p.destructive.gamma_multiply(0.14),
                    );
                }
            });
        });

        let code_edit = egui::TextEdit::singleline(&mut state.join_share_code)
            .font(egui::TextStyle::Monospace)
            .hint_text("RNOTE-XXXX-XXXX-XXXX")
            .desired_width(ui.available_width());
        ui.add(code_edit);

        theme::paint_card_divider(ui);

        labeled_field_row(ui, "Your Name", "Shown to other collaborators", |ui| {
            ui.add_sized(
                vec2(190.0, 28.0),
                egui::TextEdit::singleline(&mut state.display_name).hint_text("Display name"),
            );
        });

        theme::paint_card_divider(ui);

        labeled_field_row(ui, "Cursor Color", "Your live pointer color", |ui| {
            draw_color_swatches(ui, &mut state.color);
        });
    });

    ui.add_space(10.0);

    // Nearby on LAN discovery section
    ui.horizontal(|ui| {
        ui.label(RichText::new("Nearby on LAN").strong().color(p.fg_muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(egui::Button::new(RichText::new("Refresh").small()).min_size(vec2(64.0, 24.0)))
                .clicked()
            {
                actions.push(CollabUiAction::RefreshLanDiscovery);
            }
        });
    });
    ui.add_space(4.0);

    theme::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if state.discovered_sessions.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(4.0);
                ui.label(
                    RichText::new("No sessions found on your local network")
                        .small()
                        .color(p.fg_muted),
                );
                ui.add_space(4.0);
            });
        } else {
            egui::ScrollArea::vertical()
                .id_salt("collab-lan-sessions")
                .max_height(120.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (idx, session) in state.discovered_sessions.iter().enumerate() {
                        if idx > 0 {
                            ui.add_space(2.0);
                            theme::paint_card_divider(ui);
                            ui.add_space(4.0);
                        }
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(RichText::new(&session.name).strong());
                                let online = if session.peer_count == 1 {
                                    String::from("1 online")
                                } else {
                                    format!("{} online", session.peer_count)
                                };
                                ui.label(
                                    RichText::new(format!(
                                        "Hosted by {} · {online}",
                                        session.host_name
                                    ))
                                    .small()
                                    .color(p.fg_muted),
                                );
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(&session.address).small().color(p.fg_muted))
                                    .on_hover_text("Paste the host's share code below to join");
                            });
                        });
                    }
                });
        }
    });

    ui.add_space(12.0);

    // Footer row — must stay inside a height-bounded horizontal row so right_to_left(Center)
    // never stretches to the full viewport height.
    let can_join =
        is_valid_share_code(&state.join_share_code) && !state.display_name.trim().is_empty();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Direct P2P · LAN & Internet")
                .small()
                .color(p.fg_muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let btn = theme::suggested_button(ui, "Join Document").min_size(vec2(132.0, 32.0));
            if ui.add_enabled(can_join, btn).clicked() {
                actions.push(CollabUiAction::JoinSession {
                    share_code: state.join_share_code.trim().to_owned(),
                    display_name: state.display_name.trim().to_owned(),
                    color: state.color,
                });
            }
        });
    });
}

fn draw_connecting_view(
    ui: &mut Ui,
    target: &str,
    sas: Option<&str>,
    actions: &mut Vec<CollabUiAction>,
) {
    let p = theme::palette(ui);
    theme::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            ui.add_space(12.0);
            let (dot_rect, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
            let time = ui.ctx().input(|i| i.time);
            paint_pulsing_dot(ui.painter(), dot_rect.center(), 5.0, p.accent_bg, time);
            ui.ctx().request_repaint_after(Duration::from_millis(50));
            ui.add_space(6.0);
            ui.label(RichText::new("Connecting to session…").strong());
            ui.label(RichText::new(target).monospace().small().color(p.fg_muted));
            if let Some(sas) = sas {
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Read this code to the host")
                        .small()
                        .color(p.fg_muted),
                );
                ui.label(
                    RichText::new(sas)
                        .monospace()
                        .strong()
                        .size(30.0)
                        .color(p.fg),
                );
                ui.label(
                    RichText::new("Waiting for the host to approve…")
                        .small()
                        .color(p.fg_muted),
                );
            }
            ui.add_space(12.0);
        });
    });

    ui.add_space(10.0);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 32.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            if ui
                .add(egui::Button::new("Cancel").min_size(vec2(84.0, 30.0)))
                .clicked()
            {
                actions.push(CollabUiAction::StopSession);
            }
        },
    );
}

fn draw_active_session_view(
    ui: &mut Ui,
    state: &mut CollabUiState,
    hosting_info: Option<(&str, &str)>,
    host_label: Option<&str>,
    read_only: bool,
    actions: &mut Vec<CollabUiAction>,
) {
    let p = theme::palette(ui);
    let dark = ui.visuals().dark_mode;
    let emerald = if dark { EMERALD_DARK } else { EMERALD_LIGHT };
    let is_host = hosting_info.is_some();

    // Sync status strip
    ui.horizontal(|ui| {
        let (dot_rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
        let time = ui.ctx().input(|i| i.time);
        paint_pulsing_dot(ui.painter(), dot_rect.center(), 3.5, emerald, time);
        ui.ctx().request_repaint_after(Duration::from_millis(50));

        ui.label(
            RichText::new("Synced • P2P Direct")
                .small()
                .strong()
                .color(emerald),
        );

        if read_only {
            draw_role_badge(ui, "View only", p.fg_muted, p.window_bg);
        }
        if let Some(following_id) = state.following_peer_id
            && let Some(peer) = state.peers.iter().find(|p| p.id == following_id)
        {
            let badge = format!("Following {}", peer.name);
            draw_role_badge(ui, &badge, p.accent, p.accent_bg.gamma_multiply(0.14));
        }
        if !read_only && let Some(host) = host_label {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    RichText::new(format!("Host: {host}"))
                        .small()
                        .color(p.fg_muted),
                );
            });
        }
    });

    if let Some(sas) = state.join_sas.as_deref()
        && !is_host
    {
        ui.label(
            RichText::new(format!("Security code {sas}"))
                .small()
                .color(p.fg_muted),
        );
    }

    ui.add_space(8.0);

    // Prominent invite card when hosting
    if let Some((share_code, listen_addr)) = hosting_info {
        theme::card_frame(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;

            ui.label(
                RichText::new("Invite Code")
                    .small()
                    .strong()
                    .color(p.fg_muted),
            );
            let live = state.invite_live;

            let copied = state.is_copy_feedback_active();
            ui.horizontal(|ui| {
                let copy_btn_w = 104.0;
                let code_box_w = (ui.available_width() - copy_btn_w - 8.0).max(120.0);

                Frame::new()
                    .fill(if dark { p.view_bg } else { p.window_bg })
                    .stroke(Stroke::new(1.0, p.borders_subtle))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(code_box_w - 22.0);
                        let text = if live {
                            RichText::new(share_code).monospace().strong().color(p.fg)
                        } else {
                            RichText::new("No active invite").color(p.fg_muted)
                        };
                        ui.add(egui::Label::new(text).truncate());
                    });

                let btn = if copied {
                    egui::Button::new(RichText::new("Copied!").strong().color(Color32::WHITE))
                        .fill(emerald)
                        .stroke(Stroke::NONE)
                        .min_size(vec2(copy_btn_w, 30.0))
                } else {
                    theme::suggested_button(ui, "Copy Code").min_size(vec2(copy_btn_w, 30.0))
                };

                if ui.add_enabled(live, btn).clicked() {
                    state.mark_copied();
                    actions.push(CollabUiAction::CopyShareCode(share_code.to_owned()));
                }
            });

            ui.label(
                RichText::new(invite_status_line(state))
                    .small()
                    .color(p.fg_muted),
            );
            ui.horizontal(|ui| {
                if ui.button("New invite").clicked() {
                    actions.push(CollabUiAction::NewInvite);
                }
                if ui
                    .add_enabled(live || state.approvals.current().is_some(), egui::Button::new("Revoke invite"))
                    .clicked()
                {
                    actions.push(CollabUiAction::RevokeInvites);
                }
            });
            ui.collapsing("Invite options", |ui| draw_invite_options(ui, state));
            ui.collapsing("Approved devices", |ui| {
                ui.label("Revoking an invite leaves approved devices connected. Remove a key to block reconnection for this session, even while offline.");
                egui::ScrollArea::vertical().id_salt("approved-devices").max_height(155.0).show(ui, |ui| {
                for (id, code) in &state.approved_devices {
                    ui.small(format!("Peer {id}"));
                    ui.monospace(code);
                    if ui.push_id(id.as_u64(), |ui| ui.button("Remove device")).inner.clicked() {
                        actions.push(CollabUiAction::KickPeer(*id));
                    }
                }
                });
                ui.separator();
                ui.label("Reset disconnects everyone and starts a private session with a fresh temporary host key. Recheck pins. The saved key remains in the credential store.");
                if ui.button("Reset access and start fresh").clicked() {
                    actions.push(CollabUiAction::ResetAccess);
                }
            });
            ui.label(
                RichText::new("Share only with people you trust. Anyone with this code can ask to join; you approve each guest.")
                    .small()
                    .color(AMBER_ACCENT),
            );

            if !listen_addr.is_empty() {
                ui.label(
                    RichText::new(format!("Listening on {listen_addr}"))
                        .small()
                        .color(p.fg_muted),
                );
            }
        });

        ui.add_space(10.0);
    }

    // Connected Peers list
    let total = state.total_peer_count().max(1);
    ui.label(
        RichText::new(format!("Connected Peers ({total})"))
            .strong()
            .color(p.fg_muted),
    );
    ui.add_space(4.0);

    theme::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;

        draw_local_peer_row(ui, state, is_host);

        // Remote peer rows (only allocate ScrollArea when remote peers exist, and always auto-shrink vertically)
        let has_remote_peers = state
            .peers
            .iter()
            .any(|peer| state.local_peer_id != Some(peer.id));
        if has_remote_peers {
            egui::ScrollArea::vertical()
                .id_salt("collab-remote-peers")
                .max_height(160.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for peer in &state.peers {
                        if state.local_peer_id == Some(peer.id) {
                            continue;
                        }
                        ui.add_space(2.0);
                        theme::paint_card_divider(ui);
                        ui.add_space(4.0);
                        draw_remote_peer_row(
                            ui,
                            peer,
                            is_host,
                            state.following_peer_id == Some(peer.id),
                            actions,
                        );
                    }
                });
        }
    });

    ui.add_space(12.0);

    // Footer destructive button — height-bounded so right_to_left(Center) never stretches vertically.
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 32.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            let label = if is_host {
                "Stop Sharing"
            } else {
                "Leave Session"
            };
            let btn = egui::Button::new(RichText::new(label).strong().color(p.destructive))
                .fill(p.destructive.gamma_multiply(if dark { 0.16 } else { 0.08 }))
                .stroke(Stroke::new(1.0, p.destructive.gamma_multiply(0.55)))
                .min_size(vec2(126.0, 32.0));
            if ui.add(btn).clicked() {
                actions.push(CollabUiAction::StopSession);
            }
        },
    );
}

fn draw_local_peer_row(ui: &mut Ui, state: &CollabUiState, is_host: bool) {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        let (av_rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
        paint_avatar_circle(
            ui.painter(),
            av_rect.center(),
            13.0,
            rgba_to_color32(state.color),
            p.card_bg,
            &state.display_name,
            11.5,
        );
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(&state.display_name).strong());
                draw_role_badge(ui, "You", p.accent, p.accent_bg.gamma_multiply(0.14));
                if is_host {
                    draw_role_badge(ui, "Host", p.fg_muted, p.window_bg);
                }
            });
            ui.label(RichText::new("Local device").small().color(p.fg_muted));
        });
    });
}

fn draw_remote_peer_row(
    ui: &mut Ui,
    peer: &RemotePeerView,
    local_is_host: bool,
    is_following: bool,
    actions: &mut Vec<CollabUiAction>,
) {
    let p = theme::palette(ui);
    let peer_color = rgba_to_color32(peer.color);

    ui.horizontal(|ui| {
        let (av_rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
        paint_avatar_circle(
            ui.painter(),
            av_rect.center(),
            13.0,
            peer_color,
            p.card_bg,
            &peer.name,
            11.5,
        );
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(&peer.name).strong());
                let role = if peer.is_host { "Host" } else { "Peer" };
                draw_role_badge(ui, role, p.fg_muted, p.window_bg);
            });

            let mut meta_parts = Vec::new();
            if !peer.active_tool.is_empty() {
                meta_parts.push(peer.active_tool.clone());
            }
            if peer.is_drawing {
                meta_parts.push(String::from("Drawing…"));
            }
            if let Some(ms) = peer.latency_ms {
                meta_parts.push(format!("{ms} ms"));
            }
            let meta = if meta_parts.is_empty() {
                String::from("Connected")
            } else {
                meta_parts.join(" · ")
            };
            ui.label(RichText::new(meta).small().color(p.fg_muted));
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if local_is_host && !peer.is_host {
                let kick = egui::Button::new(RichText::new("Kick").small().color(p.destructive))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, p.borders))
                    .min_size(vec2(44.0, 24.0));
                if ui
                    .add(kick)
                    .on_hover_text("Disconnect and block this device key for the session")
                    .clicked()
                {
                    actions.push(CollabUiAction::KickPeer(peer.id));
                }
            }

            let follow_btn = if is_following {
                egui::Button::new(
                    RichText::new("Following")
                        .small()
                        .strong()
                        .color(p.accent_fg),
                )
                .fill(p.accent_bg)
                .stroke(Stroke::NONE)
                .min_size(vec2(64.0, 24.0))
            } else {
                egui::Button::new(RichText::new("Follow").small().color(p.fg))
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0, p.borders))
                    .min_size(vec2(52.0, 24.0))
            };
            if ui
                .add(follow_btn)
                .on_hover_text(if is_following {
                    "Stop following this peer's view"
                } else {
                    "Follow this peer's viewport"
                })
                .clicked()
            {
                actions.push(CollabUiAction::ToggleFollowPeer(peer.id));
            }

            let locate_btn = egui::Button::new(RichText::new("Locate").small().color(p.fg))
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::new(1.0, p.borders))
                .min_size(vec2(52.0, 24.0));
            if ui
                .add(locate_btn)
                .on_hover_text("Jump to this peer's location on the canvas")
                .clicked()
            {
                actions.push(CollabUiAction::JumpToPeer(peer.id));
            }
        });
    });
}

/// Draws the full interactive canvas presence overlay for all remote peers:
/// - **Remote Selection Highlights** (dashed colored outline + peer-name tag on selected objects)
/// - **Live Remote Cursors** (Figma-style colored arrow + rounded name pill)
/// - **Off-Screen Friend Locator Pills** (clickable edge pills with directional arrow, avatar,
///   and name; clicking emits [`CollabUiAction::JumpToPeer`])
pub fn draw_remote_presence_overlay(
    ui: &mut Ui,
    clip_rect: Rect,
    peers: &[RemotePeerView],
    doc_to_screen: impl Fn([f64; 2]) -> Pos2,
) -> Vec<CollabUiAction> {
    let mut actions = Vec::new();
    let painter = ui.painter().with_clip_rect(clip_rect);

    paint_remote_selections(&painter, clip_rect, peers, &doc_to_screen);
    paint_remote_cursors(&painter, clip_rect, peers, &doc_to_screen);
    paint_offscreen_locator_pills(ui, &painter, clip_rect, peers, &doc_to_screen, &mut actions);

    actions
}

fn paint_remote_selections(
    painter: &egui::Painter,
    clip_rect: Rect,
    peers: &[RemotePeerView],
    doc_to_screen: &impl Fn([f64; 2]) -> Pos2,
) {
    let cull_rect = clip_rect.expand(48.0);
    for peer in peers {
        if peer.selected_doc_bounds.is_empty() {
            continue;
        }
        let peer_color = rgba_to_color32(peer.color);
        let text_color = contrast_text_color(peer_color);
        let name = peer_display_name(peer);

        for &[min_x, min_y, max_x, max_y] in &peer.selected_doc_bounds {
            let p0 = doc_to_screen([min_x, min_y]);
            let p1 = doc_to_screen([max_x, max_y]);
            let sel_rect = Rect::from_two_pos(p0, p1);
            if !sel_rect.intersects(cull_rect) {
                continue;
            }

            // Subtle tinted fill + crisp dashed colored outline
            painter.rect_filled(
                sel_rect,
                CornerRadius::same(2),
                peer_color.gamma_multiply(0.08),
            );
            paint_dashed_rect(painter, sel_rect, 5.5, 3.5, Stroke::new(1.5, peer_color));

            // Small peer-name tag anchored at the top-left corner of the selection box
            let galley =
                painter.layout_no_wrap(name.to_owned(), FontId::proportional(10.0), text_color);
            let tag_size = vec2(galley.size().x + 10.0, galley.size().y + 4.0);
            let tag_top = (sel_rect.top() - tag_size.y - 2.0).max(clip_rect.top() + 2.0);
            let tag_left = sel_rect.left().clamp(
                clip_rect.left() + 2.0,
                (clip_rect.right() - tag_size.x - 2.0).max(clip_rect.left() + 2.0),
            );
            let tag_rect = Rect::from_min_size(pos2(tag_left, tag_top), tag_size);

            painter.rect_filled(tag_rect, CornerRadius::same(4), peer_color);
            painter.galley(tag_rect.center() - galley.size() * 0.5, galley, text_color);
        }
    }
}

fn paint_remote_cursors(
    painter: &egui::Painter,
    clip_rect: Rect,
    peers: &[RemotePeerView],
    doc_to_screen: &impl Fn([f64; 2]) -> Pos2,
) {
    let cull_rect = clip_rect.expand(160.0);

    for peer in peers {
        let Some(doc_pos) = peer.cursor_doc_pos else {
            continue;
        };
        let tip = doc_to_screen(doc_pos);
        if !cull_rect.contains(tip) {
            continue;
        }

        let peer_color = rgba_to_color32(peer.color);
        let text_color = contrast_text_color(peer_color);

        // Classic sharp Figma-style pointer polygon anchored at `tip` (0, 0).
        let offsets = [
            vec2(0.0, 0.0),
            vec2(1.8, 16.2),
            vec2(6.0, 11.6),
            vec2(13.0, 10.2),
        ];
        let arrow_pts: Vec<Pos2> = offsets.iter().map(|&o| tip + o).collect();
        let shadow_pts: Vec<Pos2> = offsets.iter().map(|&o| tip + o + vec2(0.9, 1.6)).collect();

        // Soft pointer shadow (split into two convex triangles sharing the tip-notch diagonal)
        let shadow_color = Color32::from_black_alpha(64);
        painter.add(Shape::convex_polygon(
            vec![shadow_pts[0], shadow_pts[1], shadow_pts[2]],
            shadow_color,
            Stroke::NONE,
        ));
        painter.add(Shape::convex_polygon(
            vec![shadow_pts[0], shadow_pts[2], shadow_pts[3]],
            shadow_color,
            Stroke::NONE,
        ));

        painter.add(Shape::convex_polygon(
            vec![arrow_pts[0], arrow_pts[1], arrow_pts[2]],
            peer_color,
            Stroke::NONE,
        ));
        painter.add(Shape::convex_polygon(
            vec![arrow_pts[0], arrow_pts[2], arrow_pts[3]],
            peer_color,
            Stroke::NONE,
        ));

        // Crisp white pointer outline
        painter.add(Shape::Path(PathShape::closed_line(
            arrow_pts,
            Stroke::new(1.5, Color32::WHITE),
        )));

        // Rounded name pill positioned below-right of the pointer
        let display_name = peer_display_name(peer);
        let galley = painter.layout_no_wrap(
            display_name.to_owned(),
            FontId::proportional(11.5),
            text_color,
        );

        let pad_x = 7.0;
        let pad_y = 3.0;
        let drawing_extra = if peer.is_drawing { 10.0 } else { 0.0 };
        let pill_size = vec2(
            pad_x + drawing_extra + galley.size().x + pad_x,
            galley.size().y + pad_y * 2.0,
        );
        let pill_min = tip + vec2(12.0, 14.0);
        let pill_rect = Rect::from_min_size(pill_min, pill_size);
        let pill_radius = CornerRadius::same((pill_size.y * 0.5).round() as u8);

        // Pill drop shadow
        painter.rect_filled(
            pill_rect.translate(vec2(0.0, 1.5)),
            pill_radius,
            Color32::from_black_alpha(52),
        );

        // Pill body + crisp white hairline border
        painter.rect(
            pill_rect,
            pill_radius,
            peer_color,
            Stroke::new(1.0, Color32::from_white_alpha(210)),
            StrokeKind::Inside,
        );

        // Optional drawing indicator dot inside the pill
        let text_x = if peer.is_drawing {
            let dot_center = pos2(pill_rect.left() + pad_x + 3.0, pill_rect.center().y);
            painter.circle_filled(dot_center, 2.7, text_color);
            pill_rect.left() + pad_x + drawing_extra
        } else {
            pill_rect.left() + pad_x
        };

        painter.galley(
            pos2(text_x, pill_rect.center().y - galley.size().y * 0.5),
            galley,
            text_color,
        );
    }
}

fn paint_offscreen_locator_pills(
    ui: &mut Ui,
    painter: &egui::Painter,
    clip_rect: Rect,
    peers: &[RemotePeerView],
    doc_to_screen: &impl Fn([f64; 2]) -> Pos2,
    actions: &mut Vec<CollabUiAction>,
) {
    let inset = clip_rect.shrink(28.0);
    if !inset.is_positive() {
        return;
    }
    let safe_bounds = clip_rect.shrink(10.0);
    let p = theme::palette(ui);

    for peer in peers {
        let Some(target_doc) = peer.cursor_doc_pos.or_else(|| {
            peer.viewport_doc_bounds
                .map(|[min_x, min_y, max_x, max_y]| [(min_x + max_x) * 0.5, (min_y + max_y) * 0.5])
        }) else {
            continue;
        };
        let target_screen = doc_to_screen(target_doc);
        if clip_rect.contains(target_screen) {
            continue;
        }

        let (anchor, dir) = clamp_to_edge_ray(inset, target_screen);
        let peer_color = rgba_to_color32(peer.color);
        let name = peer_display_name(peer);
        let galley = painter.layout_no_wrap(name.to_owned(), FontId::proportional(11.5), p.fg);

        let pill_h = 28.0;
        let pad_x = 8.0;
        let arrow_slot = 12.0;
        let avatar_d = 18.0;
        let gap = 5.0;
        let pill_w = pad_x + arrow_slot + gap + avatar_d + gap + galley.size().x + pad_x;

        let half_w = pill_w * 0.5;
        let half_h = pill_h * 0.5;
        let cx = anchor.x.clamp(
            safe_bounds.left() + half_w,
            (safe_bounds.right() - half_w).max(safe_bounds.left() + half_w),
        );
        let cy = anchor.y.clamp(
            safe_bounds.top() + half_h,
            (safe_bounds.bottom() - half_h).max(safe_bounds.top() + half_h),
        );
        let pill_rect = Rect::from_center_size(pos2(cx, cy), vec2(pill_w, pill_h));
        let radius = CornerRadius::same((pill_h * 0.5).round() as u8);

        let resp = ui.interact(
            pill_rect,
            ui.scope_id().with(("collab-offscreen-locator", peer.id)),
            Sense::click(),
        );
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        // Soft elevation shadow
        painter.rect_filled(
            pill_rect.translate(vec2(0.0, 2.0)),
            radius,
            Color32::from_black_alpha(55),
        );

        let bg = if resp.is_pointer_button_down_on() {
            peer_color.gamma_multiply(0.18)
        } else if resp.hovered() {
            p.popover_bg
        } else {
            p.card_bg
        };
        let border_w = if resp.hovered() { 2.0 } else { 1.5 };
        painter.rect(
            pill_rect,
            radius,
            bg,
            Stroke::new(border_w, peer_color),
            StrokeKind::Inside,
        );

        // Directional pointer triangle pointing toward the off-screen friend
        let arrow_center = pos2(
            pill_rect.left() + pad_x + arrow_slot * 0.5,
            pill_rect.center().y,
        );
        paint_directional_arrow(painter, arrow_center, dir, 5.0, peer_color);

        let avatar_center = pos2(
            pill_rect.left() + pad_x + arrow_slot + gap + avatar_d * 0.5,
            pill_rect.center().y,
        );
        paint_avatar_circle(
            painter,
            avatar_center,
            avatar_d * 0.5,
            peer_color,
            p.card_bg,
            name,
            9.5,
        );

        let text_x = pill_rect.left() + pad_x + arrow_slot + gap + avatar_d + gap;
        painter.galley(
            pos2(text_x, pill_rect.center().y - galley.size().y * 0.5),
            galley,
            p.fg,
        );

        let clicked = resp.on_hover_text(format!("Jump to {name}")).clicked();
        if clicked {
            actions.push(CollabUiAction::JumpToPeer(peer.id));
        }
    }
}

fn peer_display_name(peer: &RemotePeerView) -> &str {
    let trimmed = peer.name.trim();
    if trimmed.is_empty() { "Peer" } else { trimmed }
}

/// Intersects the ray from `bounds.center()` toward `target` with `bounds`, returning
/// `(clamped_edge_point, normalized_direction)`.
fn clamp_to_edge_ray(bounds: Rect, target: Pos2) -> (Pos2, egui::Vec2) {
    let center = bounds.center();
    let delta = target - center;
    let len = delta.length();
    if len < 1e-4 {
        return (center, vec2(1.0, 0.0));
    }
    let dir = delta / len;
    let half_w = (bounds.width() * 0.5).max(1.0);
    let half_h = (bounds.height() * 0.5).max(1.0);
    let tx = if delta.x.abs() > 1e-4 {
        half_w / delta.x.abs()
    } else {
        f32::INFINITY
    };
    let ty = if delta.y.abs() > 1e-4 {
        half_h / delta.y.abs()
    } else {
        f32::INFINITY
    };
    let t = tx.min(ty).min(1.0);
    (center + delta * t, dir)
}

fn paint_directional_arrow(
    painter: &egui::Painter,
    center: Pos2,
    dir: egui::Vec2,
    radius: f32,
    color: Color32,
) {
    let len = dir.length();
    if len < 1e-4 {
        return;
    }
    let dir = dir / len;
    let perp = vec2(-dir.y, dir.x);
    let tip = center + dir * radius;
    let back_left = center - dir * (radius * 0.7) + perp * (radius * 0.72);
    let back_right = center - dir * (radius * 0.7) - perp * (radius * 0.72);
    painter.add(Shape::convex_polygon(
        vec![tip, back_left, back_right],
        color,
        Stroke::NONE,
    ));
}

fn paint_dashed_rect(
    painter: &egui::Painter,
    rect: Rect,
    dash_len: f32,
    gap_len: f32,
    stroke: Stroke,
) {
    let tl = rect.left_top();
    let tr = rect.right_top();
    let br = rect.right_bottom();
    let bl = rect.left_bottom();
    paint_dashed_segment(painter, tl, tr, dash_len, gap_len, stroke);
    paint_dashed_segment(painter, tr, br, dash_len, gap_len, stroke);
    paint_dashed_segment(painter, br, bl, dash_len, gap_len, stroke);
    paint_dashed_segment(painter, bl, tl, dash_len, gap_len, stroke);
}

fn paint_dashed_segment(
    painter: &egui::Painter,
    start: Pos2,
    end: Pos2,
    dash_len: f32,
    gap_len: f32,
    stroke: Stroke,
) {
    let delta = end - start;
    let total_len = delta.length();
    if total_len < 1e-3 {
        return;
    }
    let dir = delta / total_len;
    let step = (dash_len + gap_len).max(1.0);
    let mut dist = 0.0;
    while dist < total_len {
        let seg_end = (dist + dash_len).min(total_len);
        painter.line_segment([start + dir * dist, start + dir * seg_end], stroke);
        dist += step;
    }
}

// ---------------------------------------------------------------------------
// Internal UI helpers
// ---------------------------------------------------------------------------

fn labeled_field_row(ui: &mut Ui, title: &str, subtitle: &str, add_widget: impl FnOnce(&mut Ui)) {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(title);
            if !subtitle.is_empty() {
                ui.label(RichText::new(subtitle).small().color(p.fg_muted));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            add_widget(ui);
        });
    });
}

fn draw_color_swatches(ui: &mut Ui, selected: &mut [u8; 4]) {
    let p = theme::palette(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        for &swatch in &PEER_COLOR_SWATCHES {
            let color = rgba_to_color32(swatch);
            let is_selected = *selected == swatch;
            let (rect, resp) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
            if ui.is_rect_visible(rect) {
                let painter = ui.painter();
                let center = rect.center();
                if is_selected {
                    painter.circle_stroke(center, 9.5, Stroke::new(1.5, p.fg));
                    painter.circle_filled(center, 7.0, color);
                    painter.circle_filled(center, 2.2, contrast_text_color(color));
                } else {
                    let r = if resp.hovered() { 8.5 } else { 7.5 };
                    painter.circle_filled(center, r, color);
                }
            }
            if resp.clicked() {
                *selected = swatch;
            }
        }
    });
}

fn pill_choice(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let p = theme::palette(ui);
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(12.5),
        if selected { p.accent_fg } else { p.fg },
    );
    let size = vec2(galley.size().x + 16.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if selected {
            p.accent_bg
        } else if resp.hovered() {
            p.fg.gamma_multiply(0.10)
        } else {
            p.fg.gamma_multiply(0.05)
        };
        let stroke = if selected {
            Stroke::NONE
        } else {
            Stroke::new(1.0, p.borders)
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(6),
            fill,
            stroke,
            StrokeKind::Inside,
        );
        let color = if selected { p.accent_fg } else { p.fg };
        ui.painter()
            .galley(rect.center() - galley.size() * 0.5, galley, color);
    }
    resp
}

fn draw_role_badge(ui: &mut Ui, text: &str, text_color: Color32, fill: Color32) {
    Frame::new()
        .fill(fill)
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin::symmetric(6, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(text_color));
        });
}

fn close_icon_button(ui: &mut Ui) -> Response {
    let p = theme::palette(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
    if ui.is_rect_visible(rect) {
        if resp.hovered() || resp.is_pointer_button_down_on() {
            let alpha = if resp.is_pointer_button_down_on() {
                0.18
            } else {
                0.10
            };
            ui.painter()
                .circle_filled(rect.center(), 12.0, p.fg.gamma_multiply(alpha));
        }
        let c = rect.center();
        let d = 4.0;
        let stroke = Stroke::new(1.5, p.fg_muted);
        ui.painter()
            .line_segment([c + vec2(-d, -d), c + vec2(d, d)], stroke);
        ui.painter()
            .line_segment([c + vec2(-d, d), c + vec2(d, -d)], stroke);
    }
    resp
}

/// Custom-painted crisp P2P / collaborators icon (two stylized people silhouettes).
fn paint_collab_icon(painter: &egui::Painter, center: Pos2, size: f32, color: Color32) {
    let s = size / 16.0;
    let stroke = Stroke::new(1.45 * s.max(0.85), color);

    // Primary person (front-left)
    let head1 = center + vec2(-2.2 * s, -2.8 * s);
    painter.circle_stroke(head1, 2.5 * s, stroke);
    paint_arc(
        painter,
        center + vec2(-2.2 * s, 5.2 * s),
        4.6 * s,
        std::f32::consts::PI * 1.15,
        std::f32::consts::PI * 1.85,
        stroke,
    );

    // Secondary peer (back-right)
    let muted = color.gamma_multiply(0.75);
    let stroke2 = Stroke::new(1.35 * s.max(0.8), muted);
    let head2 = center + vec2(3.6 * s, -2.0 * s);
    painter.circle_stroke(head2, 2.0 * s, stroke2);
    paint_arc(
        painter,
        center + vec2(3.6 * s, 4.8 * s),
        3.6 * s,
        std::f32::consts::PI * 1.35,
        std::f32::consts::PI * 1.92,
        stroke2,
    );
}

fn paint_arc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    start_angle: f32,
    end_angle: f32,
    stroke: Stroke,
) {
    const SEGMENTS: usize = 10;
    let points: Vec<Pos2> = (0..=SEGMENTS)
        .map(|i| {
            let t = i as f32 / SEGMENTS as f32;
            let a = start_angle + (end_angle - start_angle) * t;
            pos2(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect();
    painter.add(Shape::Path(PathShape::line(points, stroke)));
}

fn paint_pulsing_dot(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    color: Color32,
    time_secs: f64,
) {
    let phase = ((time_secs * 2.4).sin() * 0.5 + 0.5) as f32;
    let halo_r = radius + 1.5 + phase * 2.5;
    let halo_alpha = (1.0 - phase) * 0.42;
    painter.circle_filled(center, halo_r, color.gamma_multiply(halo_alpha));
    painter.circle_filled(center, radius, color);
}

fn paint_avatar_circle(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    fill: Color32,
    ring_color: Color32,
    name: &str,
    font_size: f32,
) {
    painter.circle_filled(center, radius, fill);
    painter.circle_stroke(center, radius, Stroke::new(1.5, ring_color));
    let initial = name
        .trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| String::from("?"));
    let text_color = contrast_text_color(fill);
    let galley = painter.layout_no_wrap(initial, FontId::proportional(font_size), text_color);
    painter.galley(center - galley.size() * 0.5, galley, text_color);
}

fn rgba_to_color32(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

/// Picks crisp white or dark charcoal text based on perceived sRGB luminance.
fn contrast_text_color(bg: Color32) -> Color32 {
    let luma = 0.299 * (bg.r() as f32) + 0.587 * (bg.g() as f32) + 0.114 * (bg.b() as f32);
    if luma > 165.0 {
        Color32::from_rgb(0x17, 0x17, 0x17)
    } else {
        Color32::WHITE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_code_validation() {
        assert!(is_valid_share_code("RNOTE-ABCD-1234"));
        assert!(is_valid_share_code("  rnote-9f2a  "));
        assert!(!is_valid_share_code(""));
        assert!(!is_valid_share_code("RNOTE-12"));
        assert!(!is_valid_share_code("INVALID-ABCD-1234"));
    }

    #[test]
    fn effective_port_switches_between_auto_and_custom() {
        let mut state = CollabUiState::default();
        assert_eq!(state.effective_port(), 0);
        state.use_custom_port = true;
        state.custom_port = 51234;
        assert_eq!(state.effective_port(), 51234);
    }

    #[test]
    fn copy_feedback_tracks_timer() {
        let mut state = CollabUiState::default();
        assert!(!state.is_copy_feedback_active());
        state.mark_copied();
        assert!(state.is_copy_feedback_active());
    }

    #[test]
    fn offscreen_ray_clamps_to_nearest_edge() {
        let bounds = Rect::from_min_max(pos2(100.0, 100.0), pos2(500.0, 400.0));
        let (pt, dir) = clamp_to_edge_ray(bounds, pos2(1000.0, 250.0));
        assert!((pt.x - 500.0).abs() < 1e-3);
        assert!((pt.y - 250.0).abs() < 1e-3);
        assert!((dir.x - 1.0).abs() < 1e-3);
        assert!(dir.y.abs() < 1e-3);

        let (pt_top, dir_top) = clamp_to_edge_ray(bounds, pos2(300.0, -200.0));
        assert!((pt_top.x - 300.0).abs() < 1e-3);
        assert!((pt_top.y - 100.0).abs() < 1e-3);
        assert!((dir_top.y + 1.0).abs() < 1e-3);
    }

    fn measure_dialog_height(state: &mut CollabUiState) -> f32 {
        let ctx = Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 960.0))),
            ..Default::default()
        };
        let mut last_height = 0.0;
        // Run two frames so egui settles auto-sized modal geometry.
        for _ in 0..2 {
            let mut output = ctx.run_ui(raw_input.clone(), |ui| {
                let (_, rect) = draw_collab_dialog_with_rect(ui.ctx(), state);
                if let Some(rect) = rect {
                    last_height = rect.height();
                }
            });
            output.textures_delta.clear();
        }
        last_height
    }

    #[test]
    fn collab_dialog_stays_compact_in_all_states() {
        // 1. Share tab
        let mut share_state = CollabUiState {
            open: true,
            active_tab: CollabTab::Share,
            ..Default::default()
        };
        let share_h = measure_dialog_height(&mut share_state);
        assert!(
            share_h > 100.0 && share_h < 500.0,
            "Share tab height should be compact, got {share_h}"
        );

        // 2. Join tab (empty LAN list)
        let mut join_empty = CollabUiState {
            open: true,
            active_tab: CollabTab::Join,
            ..Default::default()
        };
        let join_empty_h = measure_dialog_height(&mut join_empty);
        assert!(
            join_empty_h > 100.0 && join_empty_h < 500.0,
            "Join tab (empty) height should be compact, got {join_empty_h}"
        );

        // 3. Join tab (many LAN sessions — bounded by ScrollArea max_height)
        let mut join_many = CollabUiState {
            open: true,
            active_tab: CollabTab::Join,
            discovered_sessions: (0..6)
                .map(|i| DiscoveredLanSession {
                    name: format!("Notebook {i}"),
                    host_name: format!("Host {i}"),
                    address: format!("192.168.1.{i}:4000"),
                    peer_count: i + 1,
                })
                .collect(),
            ..Default::default()
        };
        let join_many_h = measure_dialog_height(&mut join_many);
        assert!(
            join_many_h > 100.0 && join_many_h < 560.0,
            "Join tab (many LAN sessions) height should be bounded, got {join_many_h}"
        );

        // 4. Connecting view
        let mut connecting = CollabUiState {
            open: true,
            status: CollabConnectionStatus::Connecting {
                target: String::from("RNOTE-ABCD-1234"),
            },
            ..Default::default()
        };
        let connecting_h = measure_dialog_height(&mut connecting);
        assert!(
            connecting_h > 100.0 && connecting_h < 420.0,
            "Connecting view height should be compact, got {connecting_h}"
        );

        // 5. Active Hosting view (0 remote peers)
        let mut active_solo = CollabUiState {
            open: true,
            status: CollabConnectionStatus::Hosting {
                share_code: String::from("RNOTE-ABCD-1234"),
                listen_addr: String::from("192.168.1.42:48210"),
                peer_count: 1,
                read_only: false,
            },
            ..Default::default()
        };
        let active_solo_h = measure_dialog_height(&mut active_solo);
        assert!(
            active_solo_h > 100.0 && active_solo_h < 500.0,
            "Active hosting (solo) height should be compact, got {active_solo_h}"
        );

        // 6. Active Hosting view (many remote peers)
        let mut active_many = CollabUiState {
            open: true,
            status: CollabConnectionStatus::Hosting {
                share_code: String::from("RNOTE-ABCD-1234"),
                listen_addr: String::from("192.168.1.42:48210"),
                peer_count: 7,
                read_only: false,
            },
            peers: (1..=6)
                .map(|id| RemotePeerView {
                    id: PeerId(id),
                    name: format!("Peer {id}"),
                    color: PEER_COLOR_SWATCHES[(id as usize) % PEER_COLOR_SWATCHES.len()],
                    cursor_doc_pos: None,
                    viewport_doc_bounds: None,
                    selected_doc_bounds: Vec::new(),
                    active_tool: String::from("Brush"),
                    is_drawing: false,
                    is_host: false,
                    latency_ms: Some(12),
                })
                .collect(),
            ..Default::default()
        };
        let active_many_h = measure_dialog_height(&mut active_many);
        assert!(
            active_many_h > 100.0 && active_many_h < 600.0,
            "Active hosting (many peers) height should be bounded, got {active_many_h}"
        );
    }

    fn sas(n: u32) -> String {
        format!("{n:03} {n:03}")
    }

    #[test]
    fn approval_queue_prompts_oldest_first_and_resolves_it() {
        let mut q = ApprovalQueue::default();
        assert!(q.current().is_none());
        assert!(q.resolve(ApprovalChoice::Allow).is_none());
        assert!(q.push(1, "Ann", sas(1)));
        assert!(q.push(2, "Bob", sas(2)));
        assert_eq!(q.current().unwrap().name, "Ann");
        assert_eq!(
            q.resolve(ApprovalChoice::AllowReadOnly),
            Some(CollabUiAction::ResolveJoin {
                id: 1,
                choice: ApprovalChoice::AllowReadOnly
            })
        );
        assert_eq!(q.current().unwrap().id, 2);
        assert_eq!(
            q.resolve(ApprovalChoice::Deny),
            Some(CollabUiAction::ResolveJoin {
                id: 2,
                choice: ApprovalChoice::Deny
            })
        );
        assert!(q.current().is_none());
    }

    #[test]
    fn approval_queue_drops_cancelled_duplicate_and_excess_requests() {
        let mut q = ApprovalQueue::default();
        assert!(q.push(1, "Ann", sas(1)));
        assert!(!q.push(1, "Ann", sas(1)), "duplicate id");
        q.cancel(1);
        assert!(q.current().is_none());
        for id in 0..MAX_PENDING_APPROVALS as u64 {
            assert!(q.push(id, "x", sas(1)));
        }
        assert!(!q.push(99, "overflow", sas(1)));
        q.clear();
        assert!(q.current().is_none());
    }

    #[test]
    fn approval_names_are_sanitized_for_display() {
        let mut q = ApprovalQueue::default();
        q.push(1, "Eve\u{202e}\ntxt.exe\u{0}", sas(1));
        assert_eq!(q.current().unwrap().name, "Evetxt.exe");
        q.cancel(1);
        q.push(2, " \u{7} ", sas(1));
        assert_eq!(q.current().unwrap().name, "Unnamed guest");
        q.cancel(2);
        q.push(3, &"a".repeat(500), sas(1));
        assert_eq!(
            q.current().unwrap().name.chars().count(),
            MAX_APPROVAL_NAME_CHARS
        );
    }

    #[test]
    fn invite_status_line_reflects_state() {
        let mut s = CollabUiState::default();
        assert!(invite_status_line(&s).contains("Create a new invite"));
        s.invite_live = true;
        s.invite_remaining_secs = Some(125);
        assert_eq!(invite_status_line(&s), "Expires in 2:05");
        s.invite_remaining_secs = None;
        assert!(invite_status_line(&s).contains("until you stop"));
    }
}
