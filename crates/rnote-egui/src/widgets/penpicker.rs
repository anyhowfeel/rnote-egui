//! Tool bar for switching the active pen, with undo and redo buttons (`penpicker.ui`).

use super::choice::Choice;
use super::i18n::tr;
use super::icons;
use eframe::egui::{Ui, vec2};

pub struct PenPickerResponse {
    /// The already selected pen was clicked again.
    pub clicked_current: bool,
    pub undo: bool,
    pub redo: bool,
}

/// The pen toggles share a fixed width homogeneously, like the GTK tool box.
const TOOLBOX_WIDTH: f32 = 350.0;

/// Lays out horizontally in `ui`.
pub fn pen_picker<T: Choice>(
    ui: &mut Ui,
    pen: &mut T,
    can_undo: bool,
    can_redo: bool,
) -> PenPickerResponse {
    let mut clicked_current = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().button_padding = eframe::egui::Vec2::ZERO;
        let spacing = ui.spacing().item_spacing.x;
        let count = T::ALL.len() as f32;
        let width = (TOOLBOX_WIDTH - spacing * (count - 1.0)) / count;
        for variant in T::ALL {
            let image = icons::icon(
                ui,
                variant.icon().unwrap_or("dot-symbolic"),
                icons::SIZE_SMALL,
            );
            let selected = pen == variant;
            let response = ui
                .add(
                    eframe::egui::Button::image(image)
                        .frame_when_inactive(selected)
                        .selected(selected)
                        .min_size(vec2(width, icons::BUTTON_SIZE)),
                )
                .on_hover_text(variant.label());
            clicked_current |= response.clicked() && selected;
            if response.clicked() && !selected {
                *pen = *variant;
            }
        }
        ui.separator();
        ui.spacing_mut().item_spacing.x = 2.0;
        let undo = ui
            .add_enabled_ui(can_undo, |ui| {
                icons::button(ui, "edit-undo-symbolic", &tr("Undo"))
            })
            .inner
            .clicked();
        let redo = ui
            .add_enabled_ui(can_redo, |ui| {
                icons::button(ui, "edit-redo-symbolic", &tr("Redo"))
            })
            .inner
            .clicked();
        PenPickerResponse {
            clicked_current,
            undo,
            redo,
        }
    })
    .inner
}
