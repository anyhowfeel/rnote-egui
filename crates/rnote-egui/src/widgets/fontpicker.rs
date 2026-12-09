//! Searchable list of the font families available for text: the generic families, the system
//! fonts and the fonts bundled with Rnote.

use crate::widgets::i18n::tr;
use eframe::egui::{self, Ui};

const GENERIC_FAMILIES: [&str; 4] = ["serif", "sans-serif", "monospace", "cursive"];
const LIST_HEIGHT: f32 = 300.0;

/// Returns whether `family` changed.
pub fn font_picker(ui: &mut Ui, family: &mut String) -> bool {
    let query_id = ui.scope_id().with("font-picker-query");
    let mut query: String = ui.data_mut(|d| d.get_temp(query_id)).unwrap_or_default();
    ui.add(egui::TextEdit::singleline(&mut query).hint_text(tr("Search Fonts")));

    let needle = query.to_lowercase();
    let matches: Vec<String> = GENERIC_FAMILIES
        .into_iter()
        .map(str::to_owned)
        .chain(rnote_render::font_families())
        .filter(|name| name.to_lowercase().contains(&needle))
        .collect();
    ui.data_mut(|d| d.insert_temp(query_id, query));

    let mut changed = false;
    let row_height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .max_height(LIST_HEIGHT)
        .auto_shrink([false, true])
        .show_rows(ui, row_height, matches.len(), |ui, rows| {
            for name in &matches[rows] {
                if ui.selectable_label(*family == *name, name).clicked() && *family != *name {
                    family.clone_from(name);
                    changed = true;
                }
            }
        });
    changed
}
