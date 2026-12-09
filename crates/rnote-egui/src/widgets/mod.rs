pub mod choice;
pub mod colorpicker;
pub mod emoji;
pub mod fontpicker;
pub mod i18n;
pub mod iconpicker;
pub mod icons;
pub mod penpicker;
pub mod strokewidthpicker;
pub mod unitentry;

use eframe::egui;

/// Lays out `add_contents` along a vertical bar (centered) or a horizontal bar.
pub fn bar<R>(
    ui: &mut egui::Ui,
    vertical: bool,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    if vertical {
        ui.vertical_centered(add_contents)
    } else {
        ui.horizontal(add_contents)
    }
}
