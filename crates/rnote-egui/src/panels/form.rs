//! Preference-row building blocks shared by panels and dialogs: a title with optional subtitle on
//! the left, the editing widget on the right.

use super::model::{self, Color};
use crate::theme;
use crate::widgets::choice::{self, Choice};
use crate::widgets::colorpicker;
use eframe::egui::{self, Color32, Response, RichText, Sense, Stroke, Ui, vec2};
use std::ops::RangeInclusive;

fn group_divider_key() -> egui::Id {
    egui::Id::NULL.with("form-group-first-row")
}

pub fn group(ui: &mut Ui, title: &str, add_contents: impl FnOnce(&mut Ui)) {
    group_with_header(ui, title, |_| {}, add_contents);
}

pub fn group_with_header(
    ui: &mut Ui,
    title: &str,
    add_header: impl FnOnce(&mut Ui),
    add_contents: impl FnOnce(&mut Ui),
) {
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .strong()
                .color(theme::palette(ui).fg_muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), add_header);
    });
    ui.add_space(5.0);
    let key = group_divider_key();
    let prev = ui.ctx().data(|d| d.get_temp::<Option<bool>>(key)).flatten();
    ui.ctx().data_mut(|d| d.insert_temp(key, Some(true)));
    theme::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        add_contents(ui);
    });
    ui.ctx().data_mut(|d| d.insert_temp(key, prev));
}

/// The widget keeps its left-to-right order and is right-aligned flush against the card edge,
/// while the left label column wraps cleanly without expanding the parent container.
pub fn row<R>(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    add_widget: impl FnOnce(&mut Ui) -> R,
) -> R {
    let key = group_divider_key();
    let state = ui.ctx().data(|d| d.get_temp::<Option<bool>>(key)).flatten();
    if state == Some(false) {
        ui.add_space(2.0);
        theme::paint_card_divider(ui);
        ui.add_space(4.0);
    } else if state == Some(true) {
        ui.ctx().data_mut(|d| d.insert_temp(key, Some(false)));
    }

    let total_width = ui.available_width();
    let spacing_x = 12.0;
    let width_id = ui.scope_id().with(("form-row", title));
    let known_width = ui.data(|d| d.get_temp::<f32>(width_id));
    let reserved_right = known_width
        .unwrap_or(64.0)
        .min((total_width - 100.0).max(40.0));
    let label_width = (total_width - reserved_right - spacing_x).max(80.0);

    ui.horizontal(|ui| {
        ui.set_width(total_width);
        ui.allocate_ui_with_layout(
            vec2(label_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_max_width(label_width);
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(egui::Label::new(title).wrap());
                if !subtitle.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(subtitle)
                                .small()
                                .color(theme::palette(ui).fg_muted),
                        )
                        .wrap(),
                    );
                }
            },
        );
        let pad = known_width.map_or(0.0, |w| {
            (ui.available_width() - w - ui.spacing().item_spacing.x).max(0.0)
        });
        if pad > 0.0 {
            ui.add_space(pad);
        }
        let widget = ui.horizontal(add_widget);
        let width = widget.response.rect.width();
        if known_width.is_none_or(|known| (known - width).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(width_id, width));
            ui.ctx().request_discard("form row widget width changed");
        }
        widget.inner
    })
    .inner
}

/// Crisp pill toggle switch for preference rows.
pub fn toggle_switch(ui: &mut Ui, on: &mut bool) -> Response {
    let desired_size = vec2(38.0, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *on, ""));
    if ui.is_rect_visible(rect) {
        let p = theme::palette(ui);
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let off_track = if ui.visuals().dark_mode {
            Color32::from_rgb(0x4A, 0x4A, 0x4A)
        } else {
            Color32::from_rgb(0xC8, 0xC8, 0xC8)
        };
        let track_color = egui::Color32::from_rgba_unmultiplied(
            egui::lerp(off_track.r() as f32..=p.accent_bg.r() as f32, t).round() as u8,
            egui::lerp(off_track.g() as f32..=p.accent_bg.g() as f32, t).round() as u8,
            egui::lerp(off_track.b() as f32..=p.accent_bg.b() as f32, t).round() as u8,
            255,
        );
        let radius = rect.height() * 0.5;
        let painter = ui.painter();
        painter.rect_filled(rect, radius, track_color);
        if response.hovered() {
            painter.rect_stroke(
                rect,
                radius,
                Stroke::new(1.0, p.accent),
                egui::StrokeKind::Inside,
            );
        }
        let knob_r = radius - 3.0;
        let knob_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), t);
        painter.circle_filled(egui::pos2(knob_x, rect.center().y), knob_r, Color32::WHITE);
    }
    response
}

pub fn switch_row(ui: &mut Ui, title: &str, subtitle: &str, value: &mut bool) -> Response {
    row(ui, title, subtitle, |ui| toggle_switch(ui, value))
}

pub fn combo_row<T: Choice>(ui: &mut Ui, title: &str, subtitle: &str, value: &mut T) -> Response {
    row(ui, title, subtitle, |ui| choice::combo(ui, title, value))
}

pub fn spin_row<N: egui::emath::Numeric>(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    value: &mut N,
    range: RangeInclusive<N>,
    step: f64,
    decimals: usize,
) -> Response {
    row(ui, title, subtitle, |ui| {
        ui.add_sized(
            vec2(72.0, 26.0),
            egui::DragValue::new(value)
                .range(range)
                .speed(step)
                .fixed_decimals(decimals),
        )
    })
}

pub fn color_row(ui: &mut Ui, title: &str, subtitle: &str, value: &mut Color) -> Response {
    let mut color = model::to_color32(*value);
    let response = row(ui, title, subtitle, |ui| {
        colorpicker::color_swatch_button(ui, &mut color)
    });
    if response.changed() {
        *value = model::from_color32(color);
    }
    response
}

/// A settings button opening a floating configuration popover.
///
/// Uses an `egui::Area` instead of `egui::Popup` so nested `ComboBox` dropdowns do not
/// replace or close the popover when clicked.
pub fn popup_button(
    ui: &mut Ui,
    icon: &str,
    tooltip: &str,
    add_contents: impl FnOnce(&mut Ui),
) -> Response {
    let active_key = egui::Id::NULL.with("form-active-popover");
    let button = crate::widgets::icons::button(ui, icon, tooltip);
    let my_id = button.id;
    let ctx = ui.ctx().clone();

    let mut is_open = ctx
        .data(|d| d.get_temp::<Option<egui::Id>>(active_key))
        .flatten()
        == Some(my_id);
    if button.clicked() {
        is_open = !is_open;
        ctx.data_mut(|d| d.insert_temp(active_key, is_open.then_some(my_id)));
    }

    if is_open {
        let screen = ctx.content_rect();
        let width = 360.0_f32.min(screen.width() - 24.0);
        let default_x = if button.rect.right() + 8.0 + width <= screen.right() {
            button.rect.right() + 8.0
        } else {
            (button.rect.left() - 8.0 - width).max(screen.left() + 8.0)
        };
        let default_y = button
            .rect
            .top()
            .clamp(screen.top() + 8.0, screen.bottom() - 120.0);

        let area_resp = egui::Area::new(my_id.with("popover"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(default_x, default_y))
            .constrain_to(screen.shrink(8.0))
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_width(width);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(tooltip).strong().size(15.0));
                        });
                        ui.add_space(2.0);
                        add_contents(ui);
                    });
            });

        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
            && !egui::Popup::is_any_open(&ctx)
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|pos| {
                !area_resp.response.rect.contains(pos) && !button.rect.contains(pos)
            });
        if esc || clicked_outside {
            ctx.data_mut(|d| d.insert_temp::<Option<egui::Id>>(active_key, None));
        }
    }

    button
}
