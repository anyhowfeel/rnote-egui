//! Icon grids for picking one of a set of [`Choice`] values that have icons.

use super::choice::Choice;
use super::icons;
use eframe::egui::{self, Response, Ui};

const COLUMNS: usize = 6;

/// A grid of icons, followed by the label of the picked value when `show_label` is set.
pub fn icon_picker<T: Choice>(
    ui: &mut Ui,
    value: &mut T,
    variants: &[T],
    show_label: bool,
) -> Response {
    let mut response = icon_grid(ui, value, variants);
    if show_label {
        response |= ui.label(value.label());
    }
    response
}

/// Icon grids under group headings, followed by the label of the picked value.
pub fn grouped_icon_picker<T: Choice>(
    ui: &mut Ui,
    value: &mut T,
    groups: &[(String, &[T])],
) -> Response {
    let mut response = ui.label(value.label());
    for (name, variants) in groups {
        ui.add_space(4.0);
        ui.strong(name);
        response |= icon_grid(ui, value, variants);
    }
    response
}

fn icon_grid<T: Choice>(ui: &mut Ui, value: &mut T, variants: &[T]) -> Response {
    let mut changed = false;
    let mut response = ui
        .vertical(|ui| {
            for row in variants.chunks(COLUMNS) {
                ui.horizontal(|ui| {
                    for variant in row {
                        let icon = variant.icon().unwrap_or("dot-symbolic");
                        changed |= icons::selectable(ui, value, *variant, icon, &variant.label())
                            .changed();
                    }
                });
            }
        })
        .response;
    if changed {
        response.mark_changed();
    }
    response
}

/// A button showing the picked icon that opens `picker` in a popup, closed once a value is picked.
pub fn icon_menu_button<T: Choice>(
    ui: &mut Ui,
    value: &mut T,
    tooltip: &str,
    picker: impl FnOnce(&mut Ui, &mut T) -> Response,
) -> Response {
    let icon = value.icon().unwrap_or("dot-symbolic");
    let button = ui
        .add(egui::Button::image(icons::icon(
            ui,
            icon,
            icons::SIZE_LARGE,
        )))
        .on_hover_text(tooltip);
    let mut changed = false;
    egui::Popup::from_toggle_button_response(&button)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            if picker(ui, value).changed() {
                changed = true;
                egui::Popup::close_all(ui.ctx());
            }
        });
    let mut response = button;
    if changed {
        response.mark_changed();
    }
    response
}
