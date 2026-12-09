//! Widgets for picking one variant of a closed set of values (enums).

use super::icons;
use eframe::egui::{self, Response, Ui};

pub trait Choice: Copy + PartialEq + 'static {
    const ALL: &'static [Self];

    fn label(&self) -> String;

    fn icon(&self) -> Option<&'static str> {
        None
    }
}

const DEFAULT_COMBO_WIDTH: f32 = 128.0;

/// A drop-down listing all variants by label with a consistent width.
pub fn combo<T: Choice>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut T,
) -> Response {
    combo_width(ui, id_salt, value, DEFAULT_COMBO_WIDTH)
}

/// A drop-down listing all variants by label with an explicit width.
pub fn combo_width<T: Choice>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut T,
    width: f32,
) -> Response {
    let mut changed = false;
    let mut response = egui::ComboBox::from_id_salt(id_salt)
        .width(width)
        .selected_text(value.label())
        .show_ui(ui, |ui| {
            for variant in T::ALL {
                changed |= ui
                    .selectable_value(value, *variant, variant.label())
                    .changed();
            }
        })
        .response;
    if changed {
        response.mark_changed();
    }
    response
}

/// One toggle button per variant, showing the icon if there is one, laid out in the current
/// direction of `ui`.
pub fn segmented<T: Choice>(ui: &mut Ui, value: &mut T) -> Response {
    segmented_of(ui, value, T::ALL)
}

/// Like [`segmented`], restricted to the given variants.
pub fn segmented_of<T: Choice>(ui: &mut Ui, value: &mut T, variants: &[T]) -> Response {
    variants
        .iter()
        .map(|variant| match variant.icon() {
            Some(icon) => icons::selectable(ui, value, *variant, icon, &variant.label()),
            None => ui.selectable_value(value, *variant, variant.label()),
        })
        .reduce(|a, b| a | b)
        .expect("a choice has at least one variant")
}
