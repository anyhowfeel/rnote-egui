//! Workspace browser: a bar of workspaces and the file list of the selected workspace directory.

use super::actions::Action;
use super::dialogs::{self, DialogResult};
use super::fileops::{self, DirEntry, EntryKind};
use super::workspace::WorkspaceListEntry;
use crate::widgets::i18n::tr;
use crate::widgets::icons;
use eframe::egui::{self, RichText, Ui};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The ordered workspaces with one of them selected. Never empty.
#[derive(Debug, Clone, PartialEq)]
pub struct Workspaces {
    entries: Vec<WorkspaceListEntry>,
    selected: usize,
}

impl Default for Workspaces {
    fn default() -> Self {
        Self {
            entries: vec![WorkspaceListEntry::default()],
            selected: 0,
        }
    }
}

impl Workspaces {
    pub fn new(entries: Vec<WorkspaceListEntry>, selected: usize) -> Self {
        if entries.is_empty() {
            return Self::default();
        }
        let selected = selected.min(entries.len() - 1);
        Self { entries, selected }
    }

    pub fn entries(&self) -> &[WorkspaceListEntry] {
        &self.entries
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn selected(&self) -> &WorkspaceListEntry {
        &self.entries[self.selected]
    }

    pub fn selected_mut(&mut self) -> &mut WorkspaceListEntry {
        &mut self.entries[self.selected]
    }

    pub fn select(&mut self, index: usize) {
        self.selected = index.min(self.entries.len() - 1);
    }

    /// Appends a copy of the selected workspace and selects it.
    pub fn add(&mut self) {
        self.entries.push(self.selected().clone());
        self.selected = self.entries.len() - 1;
    }

    pub fn remove_selected(&mut self) {
        if self.entries.len() > 1 {
            self.entries.remove(self.selected);
            self.selected = self.selected.min(self.entries.len() - 1);
        }
    }

    pub fn move_selected_up(&mut self) {
        if self.selected > 0 {
            self.entries.swap(self.selected, self.selected - 1);
            self.selected -= 1;
        }
    }

    pub fn move_selected_down(&mut self) {
        if self.selected + 1 < self.entries.len() {
            self.entries.swap(self.selected, self.selected + 1);
            self.selected += 1;
        }
    }
}

enum Pending {
    EditWorkspace(dialogs::EditWorkspaceDialog),
    Rename { path: PathBuf, name: String },
    CreateFolder { name: String },
    Trash(PathBuf),
    OpenProgram(PathBuf),
}

const REFRESH_INTERVAL: Duration = Duration::from_secs(2);

/// UI state of the workspace browser; the workspaces themselves are passed to [`WorkspaceBrowser::show`].
#[derive(Default)]
pub struct WorkspaceBrowser {
    listing: Option<(PathBuf, Instant, Vec<DirEntry>)>,
    pending: Option<Pending>,
    error: Option<String>,
}

impl WorkspaceBrowser {
    pub fn show(&mut self, ui: &mut Ui, workspaces: &mut Workspaces, actions: &mut Vec<Action>) {
        egui::Panel::left("workspaces-bar")
            .resizable(false)
            .exact_size(48.0)
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 6)))
            .show(ui, |ui| self.workspaces_bar(ui, workspaces));
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(10, 8)))
            .show(ui, |ui| self.files(ui, workspaces, actions));
        self.pending_dialog(ui.ctx(), workspaces);
    }

    fn workspaces_bar(&mut self, ui: &mut Ui, workspaces: &mut Workspaces) {
        let buttons_height = 5.0 * (icons::BUTTON_SIZE + ui.spacing().item_spacing.y) + 8.0;
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - buttons_height).max(0.0))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.spacing_mut().button_padding = egui::Vec2::ZERO;
                    let mut clicked = None;
                    for (i, entry) in workspaces.entries().iter().enumerate() {
                        let image =
                            icons::icon(ui, entry.icon.0, icons::SIZE_LARGE).tint(entry.color);
                        let selected = i == workspaces.selected_index();
                        if ui
                            .add(
                                egui::Button::image(image)
                                    .frame_when_inactive(false)
                                    .selected(selected)
                                    .min_size(egui::Vec2::splat(icons::BUTTON_SIZE)),
                            )
                            .on_hover_text(&entry.name)
                            .clicked()
                        {
                            clicked = Some(i);
                        }
                    }
                    if let Some(i) = clicked {
                        workspaces.select(i);
                        self.listing = None;
                    }
                });
            });
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            if icons::button(ui, "edit-symbolic", &tr("Edit Selected Workspace")).clicked() {
                self.pending = Some(Pending::EditWorkspace(dialogs::EditWorkspaceDialog::new(
                    workspaces.selected().clone(),
                )));
            }
            if icons::button(ui, "minus-symbolic", &tr("Remove Selected Workspace")).clicked() {
                workspaces.remove_selected();
                self.listing = None;
            }
            if icons::button(ui, "plus-symbolic", &tr("Add Workspace")).clicked() {
                workspaces.add();
                self.pending = Some(Pending::EditWorkspace(dialogs::EditWorkspaceDialog::new(
                    workspaces.selected().clone(),
                )));
            }
            if icons::button(ui, "dir-down-symbolic", &tr("Move Selected Workspace Down")).clicked()
            {
                workspaces.move_selected_down();
            }
            if icons::button(ui, "dir-up-symbolic", &tr("Move Selected Workspace Up")).clicked() {
                workspaces.move_selected_up();
            }
        });
    }

    fn entries(&mut self, dir: &Path) -> &[DirEntry] {
        let stale = self
            .listing
            .as_ref()
            .is_none_or(|(listed, at, _)| listed != dir || at.elapsed() > REFRESH_INTERVAL);
        if stale {
            let entries = fileops::list_dir(dir).unwrap_or_else(|e| {
                self.error = Some(format!("{}: {e}", dir.display()));
                Vec::new()
            });
            self.listing = Some((dir.to_owned(), Instant::now(), entries));
        }
        &self.listing.as_ref().expect("listing was just set").2
    }

    fn files(&mut self, ui: &mut Ui, workspaces: &mut Workspaces, actions: &mut Vec<Action>) {
        let dir = workspaces.selected().dir.clone();
        ui.horizontal(|ui| {
            let up = ui.add_enabled_ui(dir.parent().is_some(), |ui| {
                icons::button(ui, "dir-up-symbolic", &tr("Move Directory up"))
            });
            if up.inner.clicked()
                && let Some(parent) = dir.parent()
            {
                workspaces.selected_mut().dir = parent.to_owned();
            }
            ui.vertical(|ui| {
                ui.strong(&workspaces.selected().name);
                ui.label(RichText::new(dir.display().to_string()).small().weak());
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_image_button(
                    icons::icon(ui, "dir-actions-symbolic", icons::SIZE_SMALL),
                    |ui| {
                        if ui.button(tr("Create new Folder")).clicked() {
                            self.pending = Some(Pending::CreateFolder {
                                name: String::new(),
                            });
                        }
                        if ui.button(tr("Open Workspace Folder")).clicked() {
                            self.report(open::that_detached(&dir));
                        }
                    },
                )
                .response
                .on_hover_text(tr("Workspace Directory Actions"));
            });
        });
        if let Some(error) = &self.error {
            if ui
                .colored_label(ui.visuals().error_fg_color, error)
                .clicked()
            {
                self.error = None;
            }
        }
        ui.separator();

        let entries = self.entries(&dir).to_vec();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for entry in &entries {
                self.file_row(ui, entry, workspaces, actions);
            }
        });
    }

    fn file_row(
        &mut self,
        ui: &mut Ui,
        entry: &DirEntry,
        workspaces: &mut Workspaces,
        actions: &mut Vec<Action>,
    ) {
        let image = icons::icon(ui, entry.kind.icon(), icons::SIZE_SMALL);
        let response = ui.add(
            egui::Button::image_and_text(image, &entry.name)
                .frame(false)
                .min_size(egui::vec2(ui.available_width(), 0.0)),
        );
        if response.clicked() {
            match entry.kind {
                EntryKind::Folder => {
                    workspaces.selected_mut().dir = entry.path.clone();
                }
                EntryKind::Note | EntryKind::File => {
                    actions.push(Action::OpenFile(entry.path.clone()))
                }
            }
        }
        response.context_menu(|ui| {
            if ui.button(tr("Open")).clicked() {
                actions.push(Action::OpenFile(entry.path.clone()));
            }
            if ui.button(tr("Open in Default App")).clicked() {
                if fileops::opens_as_program(&entry.path) {
                    self.pending = Some(Pending::OpenProgram(entry.path.clone()));
                } else {
                    self.report(open::that_detached(&entry.path));
                }
            }
            if ui.button(tr("Rename")).clicked() {
                self.pending = Some(Pending::Rename {
                    path: entry.path.clone(),
                    name: entry.name.clone(),
                });
            }
            if ui.button(tr("Move to Trash")).clicked() {
                self.pending = Some(Pending::Trash(entry.path.clone()));
            }
            if ui.button(tr("Duplicate")).clicked() {
                let result = fileops::duplicate(&entry.path);
                self.report(result);
            }
        });
    }

    fn report<T, E: std::fmt::Display>(&mut self, result: Result<T, E>) {
        self.listing = None;
        if let Err(e) = result {
            self.error = Some(e.to_string());
        }
    }

    fn pending_dialog(&mut self, ctx: &egui::Context, workspaces: &mut Workspaces) {
        let Some(pending) = &mut self.pending else {
            return;
        };
        let dir = workspaces.selected().dir.clone();
        let result = match pending {
            Pending::EditWorkspace(dialog) => match dialog.show(ctx) {
                DialogResult::Confirmed(entry) => {
                    *workspaces.selected_mut() = entry;
                    DialogResult::Confirmed(Ok(()))
                }
                DialogResult::Cancelled => DialogResult::Cancelled,
                DialogResult::Open => DialogResult::Open,
            },
            Pending::Rename { path, name } => {
                let exists = path.with_file_name(name.as_str()).exists();
                dialogs::name_dialog(ctx, &tr("Rename"), name, !exists)
                    .map(|name| fileops::rename(path, &name).map(|_| ()))
            }
            Pending::CreateFolder { name } => {
                let valid = !name.is_empty() && !dir.join(name.as_str()).exists();
                dialogs::name_dialog(ctx, &tr("New Folder"), name, valid)
                    .map(|name| fileops::create_folder(&dir, &name).map(|_| ()))
            }
            Pending::Trash(path) => dialogs::trash_file_dialog(ctx, path).map(|()| {
                trash::delete(path.as_path()).map_err(|e| std::io::Error::other(e.to_string()))
            }),
            Pending::OpenProgram(path) => {
                dialogs::run_program_dialog(ctx, path).map(|()| open::that_detached(path.as_path()))
            }
        };
        match result {
            DialogResult::Open => {}
            DialogResult::Cancelled => self.pending = None,
            DialogResult::Confirmed(result) => {
                self.pending = None;
                self.report(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> WorkspaceListEntry {
        WorkspaceListEntry {
            name: name.to_owned(),
            ..Default::default()
        }
    }

    fn names(w: &Workspaces) -> Vec<&str> {
        w.entries().iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn workspaces_editing() {
        let mut w = Workspaces::new(vec![named("a"), named("b")], 5);
        assert_eq!(w.selected().name, "b");
        w.add();
        assert_eq!((names(&w), w.selected_index()), (vec!["a", "b", "b"], 2));
        w.move_selected_up();
        w.move_selected_up();
        w.move_selected_up();
        assert_eq!(w.selected_index(), 0);
        w.move_selected_down();
        assert_eq!((names(&w), w.selected_index()), (vec!["a", "b", "b"], 1));
        w.remove_selected();
        w.remove_selected();
        w.remove_selected();
        assert_eq!(names(&w), ["a"]);
    }
}
