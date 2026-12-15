//! Window overlays: toasts at the bottom and the progress bar at the top.

use super::actions::Action;
use crate::widgets::i18n::tr;
use crate::widgets::icons;
use eframe::egui::{self, Context};
use std::time::{Duration, Instant};

pub const TEXT_TOAST_TIMEOUT_DEFAULT: Option<Duration> = Some(Duration::from_secs(5));

#[derive(Debug, Clone, PartialEq)]
struct Toast {
    id: u64,
    text: String,
    button: Option<(String, Action)>,
    expires: Option<Instant>,
}

/// Identifies a dispatched toast, e.g. to replace it with a newer one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToastId(u64);

#[derive(Debug, Default)]
pub struct Toasts {
    toasts: Vec<Toast>,
    next_id: u64,
}

impl Toasts {
    fn push(
        &mut self,
        text: &str,
        button: Option<(String, Action)>,
        timeout: Option<Duration>,
    ) -> ToastId {
        let id = self.next_id;
        self.next_id += 1;
        self.toasts.push(Toast {
            id,
            text: text.to_owned(),
            button,
            expires: timeout.map(|t| Instant::now() + t),
        });
        ToastId(id)
    }

    /// A toast without timeout stays until dismissed.
    pub fn dispatch_text(&mut self, text: &str, timeout: Option<Duration>) -> ToastId {
        self.push(text, None, timeout)
    }

    pub fn dispatch_error(&mut self, err: &str) -> ToastId {
        self.push(err, None, None)
    }

    /// A toast whose button emits `action`.
    pub fn dispatch_with_button(
        &mut self,
        text: &str,
        button_label: &str,
        action: Action,
        timeout: Option<Duration>,
    ) -> ToastId {
        self.push(text, Some((button_label.to_owned(), action)), timeout)
    }

    pub fn dismiss(&mut self, id: ToastId) {
        self.toasts.retain(|t| t.id != id.0);
    }

    pub fn show(&mut self, ctx: &Context, actions: &mut Vec<Action>) {
        let now = Instant::now();
        self.toasts.retain(|t| t.expires.is_none_or(|e| e > now));
        if let Some(next) = self.toasts.iter().filter_map(|t| t.expires).min() {
            ctx.request_repaint_after(next - now);
        }
        let mut dismissed = Vec::new();
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -78.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                for toast in &self.toasts {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            // The close button is taller than a text row: size the row first so the label centers on it.
                            ui.set_min_height(icons::BUTTON_SIZE);
                            ui.label(&toast.text);
                            if let Some((label, action)) = &toast.button
                                && ui.button(label).clicked()
                            {
                                actions.push(action.clone());
                                dismissed.push(toast.id);
                            }
                            if icons::button(ui, "window-close-symbolic", &tr("Dismiss")).clicked()
                            {
                                dismissed.push(toast.id);
                            }
                        });
                    });
                }
            });
        self.toasts.retain(|t| !dismissed.contains(&t.id));
    }
}

/// Progress of a long running task, shown as a bar at the top of the canvas.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Progress {
    #[default]
    Idle,
    Pulsing,
    Finished(Instant),
}

impl Progress {
    const FINISH_TIMEOUT: Duration = Duration::from_millis(300);

    pub fn start_pulsing(&mut self) {
        *self = Self::Pulsing;
    }

    pub fn finish(&mut self) {
        *self = Self::Finished(Instant::now());
    }

    pub fn abort(&mut self) {
        *self = Self::Idle;
    }

    pub fn show(&mut self, ui: &mut egui::Ui) {
        let bar = |progress| egui::ProgressBar::new(progress).desired_height(3.0);
        match *self {
            Self::Idle => {}
            Self::Pulsing => {
                ui.add(bar(0.3).animate(true));
            }
            Self::Finished(at) if at.elapsed() < Self::FINISH_TIMEOUT => {
                ui.add(bar(1.0));
                ui.ctx()
                    .request_repaint_after(Self::FINISH_TIMEOUT - at.elapsed());
            }
            Self::Finished(_) => *self = Self::Idle,
        }
    }
}
