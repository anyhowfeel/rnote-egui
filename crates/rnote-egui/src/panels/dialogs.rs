//! Modal dialogs. Each is shown every frame while open and reports a [`DialogResult`].

use super::form;
use super::model::*;
use super::workspace::{WorkspaceIcon, WorkspaceListEntry};
use crate::theme;
use crate::widgets::choice::Choice;
use crate::widgets::i18n::tr;
use crate::widgets::iconpicker;
use crate::widgets::icons;
use eframe::egui::{self, Context, Id, Modal, RichText, Ui, color_picker};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub enum DialogResult<T> {
    Open,
    Cancelled,
    Confirmed(T),
}

impl<T> DialogResult<T> {
    pub fn map<U>(self, f: impl FnOnce(T) -> U) -> DialogResult<U> {
        match self {
            Self::Open => DialogResult::Open,
            Self::Cancelled => DialogResult::Cancelled,
            Self::Confirmed(t) => DialogResult::Confirmed(f(t)),
        }
    }
}

/// Shows a modal with a heading above `content`, which returns `Some` to close the dialog.
/// Escape or a click outside cancels.
fn modal<T>(
    ctx: &Context,
    title: &str,
    content: impl FnOnce(&mut Ui) -> Option<DialogResult<T>>,
) -> DialogResult<T> {
    let response = Modal::new(Id::unique(("dialog", title))).show(ctx, |ui| {
        ui.set_width(480.0);
        ui.heading(RichText::new(title).strong());
        ui.add_space(6.0);
        content(ui)
    });
    match response.inner {
        Some(result) => result,
        None if response.should_close() => DialogResult::Cancelled,
        None => DialogResult::Open,
    }
}

/// The right-aligned button row at the bottom of a dialog, with Cancel leftmost and the
/// suggested `confirm` button rightmost.
fn buttons<T>(
    ui: &mut Ui,
    confirm: &str,
    enabled: bool,
    confirmed: impl FnOnce() -> T,
    extra: impl FnOnce(&mut Ui) -> Option<DialogResult<T>>,
) -> Option<DialogResult<T>> {
    ui.add_space(8.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let confirm = theme::suggested_button(ui, confirm);
        if ui.add_enabled(enabled, confirm).clicked() {
            return Some(DialogResult::Confirmed(confirmed()));
        }
        let extra = extra(ui);
        if ui.button(tr("Cancel")).clicked() {
            return Some(DialogResult::Cancelled);
        }
        extra
    })
    .inner
}

fn no_extra<T>(_: &mut Ui) -> Option<DialogResult<T>> {
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsavedChoice {
    Discard,
    Save,
}

fn unsaved_changes_dialog(ctx: &Context, title: &str, body: &str) -> DialogResult<UnsavedChoice> {
    modal(ctx, title, |ui| {
        ui.label(body);
        buttons(
            ui,
            &tr("Save"),
            true,
            || UnsavedChoice::Save,
            |ui| {
                ui.button(tr("Discard"))
                    .clicked()
                    .then_some(DialogResult::Confirmed(UnsavedChoice::Discard))
            },
        )
    })
}

pub fn close_tab_dialog(ctx: &Context) -> DialogResult<UnsavedChoice> {
    unsaved_changes_dialog(
        ctx,
        &tr("Close Tab"),
        &tr("This tab contains unsaved changes."),
    )
}

fn confirm_dialog(ctx: &Context, title: &str, body: &str, confirm: &str) -> DialogResult<()> {
    modal(ctx, title, |ui| {
        ui.label(body);
        buttons(ui, confirm, true, || (), no_extra)
    })
}

pub fn clear_doc_dialog(ctx: &Context) -> DialogResult<()> {
    confirm_dialog(
        ctx,
        &tr("Clear Document"),
        &tr("This clears the entire document. Please confirm."),
        &tr("Clear"),
    )
}

pub fn trash_file_dialog(ctx: &Context, path: &Path) -> DialogResult<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    confirm_dialog(
        ctx,
        &tr("Trash File"),
        &format!(
            "{}\n\n{name}",
            tr("Are you sure you want to move this file to the trash?")
        ),
        &tr("Trash"),
    )
}

/// Warns before a program or script is opened with its default app. Cancel is the focused default.
pub fn run_program_dialog(ctx: &Context, path: &Path) -> DialogResult<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    modal(ctx, &tr("Run Program"), |ui| {
        ui.label(format!(
            "{}\n\n{name}",
            tr("This file can run code on your computer. Only open it if you trust it.")
        ));
        ui.add_space(8.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tr("Run")).clicked() {
                return Some(DialogResult::Confirmed(()));
            }
            let cancel = ui.button(tr("Cancel"));
            cancel.request_focus();
            cancel.clicked().then_some(DialogResult::Cancelled)
        })
        .inner
    })
}

/// A dialog asking for a name, used for renaming files and creating folders.
pub fn name_dialog(
    ctx: &Context,
    title: &str,
    name: &mut String,
    valid: bool,
) -> DialogResult<String> {
    modal(ctx, title, |ui| {
        ui.text_edit_singleline(name).request_focus();
        buttons(ui, &tr("Apply"), valid, || name.clone(), no_extra)
    })
}

/// One document listed in the close-window and recover-drafts dialogs.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentChoice {
    pub title: String,
    pub path: Option<PathBuf>,
    pub selected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkChoice {
    DiscardAll,
    /// Save or recover the selected documents.
    Selected,
}

fn documents_dialog(
    ctx: &Context,
    title: &str,
    body: &str,
    confirm: &str,
    documents: &mut [DocumentChoice],
) -> DialogResult<BulkChoice> {
    modal(ctx, title, |ui| {
        ui.label(body);
        egui::ScrollArea::vertical()
            .max_height(240.0)
            .show(ui, |ui| {
                for doc in documents.iter_mut() {
                    ui.checkbox(&mut doc.selected, &doc.title);
                    if let Some(path) = &doc.path {
                        ui.label(RichText::new(path.display().to_string()).small().weak());
                    }
                }
            });
        buttons(
            ui,
            confirm,
            true,
            || BulkChoice::Selected,
            |ui| {
                ui.button(tr("Discard All"))
                    .clicked()
                    .then_some(DialogResult::Confirmed(BulkChoice::DiscardAll))
            },
        )
    })
}

pub fn close_window_dialog(
    ctx: &Context,
    unsaved: &mut [DocumentChoice],
) -> DialogResult<BulkChoice> {
    documents_dialog(
        ctx,
        &tr("Close Window"),
        &tr("Some opened files contain unsaved changes."),
        &tr("Save"),
        unsaved,
    )
}

pub fn recover_drafts_dialog(
    ctx: &Context,
    drafts: &mut [DocumentChoice],
) -> DialogResult<BulkChoice> {
    documents_dialog(
        ctx,
        &tr("Recover Drafts"),
        &tr("Unsaved drafts were found."),
        &tr("Recover"),
        drafts,
    )
}

pub struct EditWorkspaceDialog {
    entry: WorkspaceListEntry,
}

impl EditWorkspaceDialog {
    pub fn new(entry: WorkspaceListEntry) -> Self {
        Self { entry }
    }

    pub fn show(&mut self, ctx: &Context) -> DialogResult<WorkspaceListEntry> {
        let entry = &mut self.entry;
        modal(ctx, &tr("Edit Workspace"), |ui| {
            form::row(ui, &tr("Workspace Name"), "", |ui| {
                ui.text_edit_singleline(&mut entry.name)
            });
            form::row(ui, &tr("Icon"), &tr("Change the workspace icon"), |ui| {
                iconpicker::icon_menu_button(ui, &mut entry.icon, &tr("Icon"), |ui, icon| {
                    iconpicker::icon_picker(ui, icon, WorkspaceIcon::ALL, true)
                })
            });
            form::row(ui, &tr("Color"), &tr("Change the workspace color"), |ui| {
                color_picker::color_edit_button_srgba(
                    ui,
                    &mut entry.color,
                    color_picker::Alpha::Opaque,
                )
            });
            form::row(
                ui,
                &tr("Directory"),
                &tr("Change the workspace directory"),
                |ui| {
                    let change = icons::button(
                        ui,
                        "workspacelistentryicon-folder-symbolic",
                        &tr("Change the directory"),
                    );
                    if change.clicked()
                        && let Some(dir) = rfd::FileDialog::new()
                            .set_directory(&entry.dir)
                            .pick_folder()
                    {
                        entry.dir = dir;
                    }
                    ui.label(entry.dir.display().to_string());
                },
            );
            buttons(ui, &tr("Apply"), true, || entry.clone(), no_extra)
        })
    }
}

/// A row showing the chosen path and a button choosing it with the native file dialog.
fn path_row(
    ui: &mut Ui,
    title: &str,
    subtitle: &str,
    placeholder: &str,
    path: &mut Option<PathBuf>,
    choose: impl FnOnce() -> Option<PathBuf>,
) {
    form::row(ui, title, subtitle, |ui| {
        let label = match path.as_ref() {
            Some(p) => RichText::new(
                p.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.display().to_string()),
            ),
            None => RichText::new(placeholder).weak(),
        };
        let label_resp = ui.add(egui::Label::new(label).truncate());
        if let Some(p) = path.as_ref() {
            label_resp.on_hover_text(p.display().to_string());
        }
        if ui.button(tr("Browse…")).clicked()
            && let Some(chosen) = choose()
        {
            *path = Some(chosen);
        }
    });
}

fn background_rows(
    ui: &mut Ui,
    with_background: &mut bool,
    with_pattern: &mut bool,
    optimize_printing: &mut bool,
) {
    form::switch_row(
        ui,
        &tr("With Background"),
        &tr("Set whether the background should be exported"),
        with_background,
    );
    ui.add_enabled_ui(*with_background, |ui| {
        form::switch_row(
            ui,
            &tr("With Pattern"),
            &tr("Set whether the background pattern should be exported"),
            with_pattern,
        );
    });
    form::switch_row(
        ui,
        &tr("Optimize for Printing"),
        &tr("Set whether the content should be optimized for printing"),
        optimize_printing,
    );
}

fn page_order_row(ui: &mut Ui, page_order: &mut SplitOrder) {
    form::combo_row(
        ui,
        &tr("Page Order"),
        &tr(
            "The page order when documents with layouts that expand in horizontal and vertical directions are cut into pages.",
        ),
        page_order,
    );
}

fn bitmap_scalefactor_row(ui: &mut Ui, enabled: bool, scalefactor: &mut f64) {
    ui.add_enabled_ui(enabled, |ui| {
        form::spin_row(
            ui,
            &tr("Bitmap Scale-Factor"),
            &tr("Set the bitmap scale factor in relation to the actual size on the document"),
            scalefactor,
            0.1..=10.0,
            0.1,
            1,
        );
    });
}

fn jpeg_quality_row(ui: &mut Ui, enabled: bool, jpeg_quality: &mut u8) {
    ui.add_enabled_ui(enabled, |ui| {
        form::spin_row(
            ui,
            &tr("Jpeg Quality"),
            &tr("Set the quality of the Jpeg image (1 - 100)"),
            jpeg_quality,
            1..=100,
            1.0,
            0,
        );
    });
}

fn save_file_dialog(directory: Option<&Path>, extension: &str, file_name: &str) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new()
        .add_filter(extension, &[extension])
        .set_file_name(file_name);
    match directory {
        Some(directory) => dialog.set_directory(directory),
        None => dialog,
    }
    .save_file()
}

fn export_format_row<T: Choice>(ui: &mut Ui, subtitle: &str, format: &mut T) -> bool {
    form::combo_row(ui, &tr("Export Format"), subtitle, format).changed()
}

/// `directory` is where the file dialog starts.
#[derive(Debug, Clone, Default)]
pub struct ExportDocDialog {
    pub directory: Option<PathBuf>,
    pub path: Option<PathBuf>,
    pub prefs: DocExportPrefs,
}

impl ExportDocDialog {
    pub fn show(
        &mut self,
        ctx: &Context,
        doc_title: &str,
    ) -> DialogResult<(PathBuf, DocExportPrefs)> {
        let Self {
            directory,
            path,
            prefs,
        } = self;
        let extension = prefs.export_format.file_ext();
        let default_name = format!("{doc_title}.{extension}");
        modal(ctx, &tr("Export Document"), |ui| {
            path_row(
                ui,
                &tr("Export File"),
                &tr("Choose a destination or click Export to pick one"),
                &default_name,
                path,
                || save_file_dialog(directory.as_deref(), &extension, &default_name),
            );
            form::group(ui, &tr("Export Preferences"), |ui| {
                background_rows(
                    ui,
                    &mut prefs.with_background,
                    &mut prefs.with_pattern,
                    &mut prefs.optimize_printing,
                );
                if export_format_row(ui, &tr("The export format"), &mut prefs.export_format)
                    && let Some(p) = path
                {
                    p.set_extension(prefs.export_format.file_ext());
                }
                page_order_row(ui, &mut prefs.page_order);
            });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let confirm = theme::suggested_button(ui, &tr("Export"));
                if ui.add(confirm).clicked() {
                    let ext = prefs.export_format.file_ext();
                    let chosen = path.clone().or_else(|| {
                        save_file_dialog(directory.as_deref(), &ext, &format!("{doc_title}.{ext}"))
                    });
                    if let Some(chosen) = chosen {
                        *path = Some(chosen.clone());
                        return Some(DialogResult::Confirmed((chosen, *prefs)));
                    }
                }
                if ui.button(tr("Cancel")).clicked() {
                    return Some(DialogResult::Cancelled);
                }
                None
            })
            .inner
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExportDocPagesDialog {
    pub dir: Option<PathBuf>,
    pub stem: String,
    pub prefs: DocPagesExportPrefs,
}

impl ExportDocPagesDialog {
    /// The file name of the one-based `page`, as written by the export.
    pub fn page_file_name(&self, page: usize) -> String {
        let name = rnote_engine::utils::doc_pages_files_names(self.stem.clone(), page);
        format!("{name}.{}", self.prefs.export_format.file_ext())
    }

    pub fn show(&mut self, ctx: &Context) -> DialogResult<(PathBuf, String, DocPagesExportPrefs)> {
        let naming = format!("{} {}", tr("Page Files Naming:"), self.page_file_name(1));
        let Self { dir, stem, prefs } = self;
        modal(ctx, &tr("Export Document Pages"), |ui| {
            let start = dir.clone();
            path_row(
                ui,
                &tr("Export Directory"),
                &tr("Choose a folder or click Export to pick one"),
                &tr("Choose on Export…"),
                dir,
                || {
                    let dialog = rfd::FileDialog::new();
                    match start.as_ref() {
                        Some(start) => dialog.set_directory(start),
                        None => dialog,
                    }
                    .pick_folder()
                },
            );
            form::row(ui, &tr("Export Files Stem Name"), "", |ui| {
                ui.text_edit_singleline(stem)
            });
            ui.label(RichText::new(naming).small().weak());
            form::group(ui, &tr("Export Preferences"), |ui| {
                background_rows(
                    ui,
                    &mut prefs.with_background,
                    &mut prefs.with_pattern,
                    &mut prefs.optimize_printing,
                );
                export_format_row(ui, &tr("The export format"), &mut prefs.export_format);
                page_order_row(ui, &mut prefs.page_order);
                let format = prefs.export_format;
                bitmap_scalefactor_row(
                    ui,
                    format != DocPagesExportFormat::Svg,
                    &mut prefs.bitmap_scalefactor,
                );
                jpeg_quality_row(
                    ui,
                    format == DocPagesExportFormat::Jpeg,
                    &mut prefs.jpeg_quality,
                );
            });
            ui.add_space(6.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let text = RichText::new(tr("Export")).color(ui.visuals().strong_text_color());
                let confirm = egui::Button::new(text).fill(ui.visuals().selection.bg_fill);
                if ui.add_enabled(!stem.is_empty(), confirm).clicked() {
                    let chosen = dir.clone().or_else(|| {
                        let dialog = rfd::FileDialog::new();
                        match start.as_ref() {
                            Some(start) => dialog.set_directory(start),
                            None => dialog,
                        }
                        .pick_folder()
                    });
                    if let Some(chosen) = chosen {
                        *dir = Some(chosen.clone());
                        return Some(DialogResult::Confirmed((chosen, stem.clone(), *prefs)));
                    }
                }
                if ui.button(tr("Cancel")).clicked() {
                    return Some(DialogResult::Cancelled);
                }
                None
            })
            .inner
        })
    }
}

/// `directory` is where the file dialog starts.
#[derive(Debug, Clone, Default)]
pub struct ExportSelectionDialog {
    pub directory: Option<PathBuf>,
    pub path: Option<PathBuf>,
    pub prefs: SelectionExportPrefs,
}

impl ExportSelectionDialog {
    pub fn show(
        &mut self,
        ctx: &Context,
        doc_title: &str,
    ) -> DialogResult<(PathBuf, SelectionExportPrefs)> {
        let Self {
            directory,
            path,
            prefs,
        } = self;
        let extension = prefs.export_format.file_ext();
        let default_name = format!("{doc_title} - Selection.{extension}");
        modal(ctx, &tr("Export Selection"), |ui| {
            path_row(
                ui,
                &tr("Export File"),
                &tr("Choose a destination or click Export to pick one"),
                &default_name,
                path,
                || save_file_dialog(directory.as_deref(), &extension, &default_name),
            );
            form::group(ui, &tr("Export Preferences"), |ui| {
                background_rows(
                    ui,
                    &mut prefs.with_background,
                    &mut prefs.with_pattern,
                    &mut prefs.optimize_printing,
                );
                if export_format_row(ui, &tr("The export image format"), &mut prefs.export_format)
                    && let Some(p) = path
                {
                    p.set_extension(prefs.export_format.file_ext());
                }
                let format = prefs.export_format;
                bitmap_scalefactor_row(
                    ui,
                    format != SelectionExportFormat::Svg,
                    &mut prefs.bitmap_scalefactor,
                );
                jpeg_quality_row(
                    ui,
                    format == SelectionExportFormat::Jpeg,
                    &mut prefs.jpeg_quality,
                );
                form::spin_row(
                    ui,
                    &tr("Margin"),
                    &tr("Set the margin around the selected area"),
                    &mut prefs.margin,
                    0.0..=1000.0,
                    1.0,
                    0,
                );
            });
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let confirm = theme::suggested_button(ui, &tr("Export"));
                if ui.add(confirm).clicked() {
                    let ext = prefs.export_format.file_ext();
                    let chosen = path.clone().or_else(|| {
                        save_file_dialog(
                            directory.as_deref(),
                            &ext,
                            &format!("{doc_title} - Selection.{ext}"),
                        )
                    });
                    if let Some(chosen) = chosen {
                        *path = Some(chosen.clone());
                        return Some(DialogResult::Confirmed((chosen, *prefs)));
                    }
                }
                if ui.button(tr("Cancel")).clicked() {
                    return Some(DialogResult::Cancelled);
                }
                None
            })
            .inner
        })
    }
}

pub struct ImportPdfDialog {
    pub page_count: usize,
    pub start_page: usize,
    pub end_page: usize,
    pub prefs: PdfImportPrefs,
}

impl ImportPdfDialog {
    pub fn new(page_count: usize, prefs: PdfImportPrefs) -> Self {
        Self {
            page_count,
            start_page: 1,
            end_page: page_count.max(1),
            prefs,
        }
    }

    /// Confirms with the zero based, exclusive page range and the preferences.
    pub fn show(
        &mut self,
        ctx: &Context,
        file_name: &str,
    ) -> DialogResult<(std::ops::Range<usize>, PdfImportPrefs)> {
        let Self {
            page_count,
            start_page,
            end_page,
            prefs,
        } = self;
        let last = (*page_count).max(1);
        modal(ctx, &tr("Import Pdf"), |ui| {
            ui.label(format!("{file_name} ({page_count})"));
            form::group(ui, &tr("Pdf Import Preferences"), |ui| {
                form::spin_row(ui, &tr("Start Page"), "", start_page, 1..=last, 1.0, 0);
                *end_page = (*end_page).max(*start_page);
                form::spin_row(
                    ui,
                    &tr("End Page"),
                    "",
                    end_page,
                    *start_page..=last,
                    1.0,
                    0,
                );
                form::switch_row(
                    ui,
                    &tr("PDF Editor Mode"),
                    &tr("Fixed pages with locked PDF backgrounds. Annotate and export as PDF."),
                    &mut prefs.adjust_document,
                );
                ui.add_enabled_ui(!prefs.adjust_document, |ui| {
                    form::spin_row(
                        ui,
                        &tr("Page Width (%)"),
                        &tr("Set the width of imported Pdf's in percentage to the format width"),
                        &mut prefs.page_width_perc,
                        1.0..=100.0,
                        1.0,
                        0,
                    );
                    form::combo_row(
                        ui,
                        &tr("Page Spacing"),
                        &tr("How Pdf pages are spaced"),
                        &mut prefs.page_spacing,
                    );
                });
                form::combo_row(
                    ui,
                    &tr("Pages Type"),
                    &tr("Set whether Pdf's should be imported as vector or bitmap images"),
                    &mut prefs.pages_type,
                );
                let bitmap = prefs.pages_type == PdfImportPagesType::Bitmap;
                bitmap_scalefactor_row(ui, bitmap, &mut prefs.bitmap_scalefactor);
            });
            let confirmed = || (*start_page - 1..*end_page, *prefs);
            buttons(ui, &tr("Import"), true, confirmed, no_extra)
        })
    }
}

pub fn import_xopp_dialog(
    ctx: &Context,
    prefs: &mut XoppImportPrefs,
) -> DialogResult<XoppImportPrefs> {
    modal(ctx, &tr("Import Xournal++ File"), |ui| {
        form::group(ui, &tr("Xournal++ File Import Preferences"), |ui| {
            form::spin_row(
                ui,
                &tr("DPI"),
                &tr("Set the preferred DPI for the Xournal++ file"),
                &mut prefs.dpi,
                1.0..=5000.0,
                1.0,
                0,
            );
        });
        buttons(ui, &tr("Import"), true, || *prefs, no_extra)
    })
}

pub fn pdf_password_dialog(
    ctx: &Context,
    file_name: &str,
    password: &mut String,
) -> DialogResult<String> {
    modal(ctx, &tr("Encrypted PDF"), |ui| {
        ui.label(format!("{file_name} {}", tr("is password protected")));
        ui.add(
            egui::TextEdit::singleline(password)
                .password(true)
                .hint_text(tr("Enter the PDF password")),
        );
        let ready = !password.is_empty();
        buttons(ui, &tr("Unlock"), ready, || password.clone(), no_extra)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_result_map() {
        assert_eq!(
            DialogResult::Confirmed(2).map(|v| v * 2),
            DialogResult::Confirmed(4)
        );
        assert_eq!(
            DialogResult::<i32>::Cancelled.map(|v| v * 2),
            DialogResult::Cancelled
        );
    }

    #[test]
    fn page_file_names_match_engine() {
        let dialog = ExportDocPagesDialog {
            stem: String::from("Notes"),
            ..Default::default()
        };
        assert_eq!(dialog.page_file_name(3), "Notes - Page 03.svg");
    }
}
