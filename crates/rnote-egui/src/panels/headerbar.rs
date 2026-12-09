//! Client side decorations like `AdwHeaderBar`: start and end boxes, a centered title widget,
//! window dragging and the window controls.

use crate::theme;
use crate::widgets::i18n::tr;
use eframe::egui::{
    self, Align, Context, Layout, Rect, Sense, Stroke, Ui, UiBuilder, ViewportCommand, vec2,
};

pub struct HeaderBar {
    pub id: &'static str,
    /// Shown in the header bar at the right window edge.
    pub window_controls: bool,
}

impl HeaderBar {
    pub fn show(
        self,
        ui: &mut Ui,
        start: impl FnOnce(&mut Ui),
        title: impl FnOnce(&mut Ui),
        end: impl FnOnce(&mut Ui),
    ) {
        let rect = ui.max_rect();
        let drag = ui.interact(rect, ui.scope_id().with(self.id), Sense::click_and_drag());
        if drag.drag_started_by(egui::PointerButton::Primary) {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }
        if drag.double_clicked() {
            toggle_maximized(ui.ctx());
        }
        let bar = |ui: &mut Ui, layout: Layout, add: &mut dyn FnMut(&mut Ui)| {
            ui.scope_builder(UiBuilder::new().max_rect(rect).layout(layout), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                add(ui);
            })
            .response
            .rect
        };
        let mut start = Some(start);
        let start_rect = bar(ui, Layout::left_to_right(Align::Center), &mut |ui| {
            if let Some(start) = start.take() {
                start(ui);
            }
        });
        let mut end = Some(end);
        let end_rect = bar(ui, Layout::right_to_left(Align::Center), &mut |ui| {
            if self.window_controls {
                window_controls(ui);
                ui.add_space(6.0);
            }
            if let Some(end) = end.take() {
                end(ui);
            }
        });
        let free = Rect::from_x_y_ranges(
            (start_rect.right() + 6.0)..=(end_rect.left() - 6.0).max(start_rect.right() + 6.0),
            rect.y_range(),
        );
        centered(
            ui,
            free,
            rect.center().x,
            ui.scope_id().with((self.id, "title")),
            title,
        );
    }
}

/// Lays out `add` horizontally centered on `center_x` while it fits into `free`, using its width
/// from the previous pass, like the loose centering policy of `AdwHeaderBar`.
fn centered(ui: &mut Ui, free: Rect, center_x: f32, id: egui::Id, add: impl FnOnce(&mut Ui)) {
    let known = ui.data(|d| d.get_temp::<f32>(id));
    let width = known.unwrap_or(0.0).min(free.width());
    let left = (center_x - width / 2.0).clamp(free.left(), free.right() - width);
    let rect = Rect::from_x_y_ranges(left..=free.right(), free.y_range());
    let response = ui.scope_builder(
        UiBuilder::new()
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
        add,
    );
    let measured = response.response.rect.width();
    if known.is_none_or(|known| (known - measured).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, measured));
    }
}

/// `AdwWindowTitle`: a title with a dimmed subtitle below.
pub fn window_title(ui: &mut Ui, title: &str, subtitle: &str, unsaved: bool) {
    let p = theme::palette(ui);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let display = if unsaved {
            format!("• {title}")
        } else {
            title.to_owned()
        };
        let mut rich = egui::RichText::new(display).strong();
        if unsaved {
            rich = rich.italics();
        }
        ui.add(egui::Label::new(rich).truncate().selectable(false));
        if !subtitle.is_empty() {
            ui.add(
                egui::Label::new(egui::RichText::new(subtitle).small().color(p.fg_muted))
                    .truncate()
                    .selectable(false),
            );
        }
    });
}

fn toggle_maximized(ctx: &Context) {
    let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
}

#[derive(Clone, Copy)]
enum Control {
    Minimize,
    Maximize,
    Close,
}

fn window_controls(ui: &mut Ui) {
    ui.spacing_mut().item_spacing.x = 8.0;
    for control in [Control::Close, Control::Maximize, Control::Minimize] {
        let tooltip = match control {
            Control::Minimize => tr("Minimize"),
            Control::Maximize => tr("Maximize"),
            Control::Close => tr("Close"),
        };
        if control_button(ui, control).on_hover_text(tooltip).clicked() {
            let ctx = ui.ctx();
            match control {
                Control::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                Control::Maximize => toggle_maximized(ctx),
                Control::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
    }
}

/// The round window buttons of Adwaita, with their glyphs painted.
fn control_button(ui: &mut Ui, control: Control) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let fg = theme::palette(ui).fg;
    let alpha = if response.is_pointer_button_down_on() {
        0.3
    } else if response.hovered() {
        0.15
    } else {
        0.1
    };
    let painter = ui.painter();
    painter.circle_filled(rect.center(), 12.0, fg.gamma_multiply(alpha));
    let stroke = Stroke::new(1.5, fg);
    let c = rect.center();
    match control {
        Control::Minimize => {
            painter.hline((c.x - 4.0)..=(c.x + 4.0), c.y + 2.5, stroke);
        }
        Control::Maximize => {
            let square = Rect::from_center_size(c, vec2(8.0, 8.0));
            painter.rect_stroke(square, 1.0, stroke, egui::StrokeKind::Middle);
        }
        Control::Close => {
            let d = 3.5;
            painter.line_segment([c + vec2(-d, -d), c + vec2(d, d)], stroke);
            painter.line_segment([c + vec2(-d, d), c + vec2(d, -d)], stroke);
        }
    }
    response
}
