//! Application menu, canvas menu and the main header bar.

use super::actions::Action;
use super::collab::{CollabUiState, draw_collab_header_button};
use super::headerbar::{self, HeaderBar};
use crate::theme::ColorScheme;
use crate::widgets::choice::Choice;
use crate::widgets::i18n::tr;
use crate::widgets::icons;
use eframe::egui::Ui;
use serde::{Deserialize, Serialize};

impl Choice for ColorScheme {
    const ALL: &'static [Self] = &[Self::System, Self::Light, Self::Dark];

    fn label(&self) -> String {
        match self {
            Self::System => tr("Use System Colors"),
            Self::Light => tr("Use Light Colors"),
            Self::Dark => tr("Use Dark Colors"),
        }
    }
}

/// Toggles shown as check items in the app menu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppMenuState {
    pub color_scheme: ColorScheme,
    pub sidebar_right_side: bool,
    pub devel_mode: bool,
    #[serde(skip)]
    pub visual_debug: bool,
}

/// Toggles shown as check items in the canvas menu, plus the displayed zoom.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CanvasMenuState {
    #[serde(skip)]
    pub zoom: f64,
    #[serde(skip)]
    pub snap_positions: bool,
    pub respect_borders: bool,
    #[serde(skip)]
    pub pen_sounds: bool,
    pub touch_drawing: bool,
    pub block_pinch_zoom: bool,
    #[serde(skip)]
    pub pdf_page_mode: bool,
}

impl Default for CanvasMenuState {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            snap_positions: false,
            respect_borders: false,
            pen_sounds: false,
            touch_drawing: false,
            block_pinch_zoom: false,
            pdf_page_mode: false,
        }
    }
}

fn item(ui: &mut Ui, label: &str, action: Action, actions: &mut Vec<Action>) {
    if ui.button(label).clicked() {
        actions.push(action);
    }
}

fn icon_item(ui: &mut Ui, icon: &str, tooltip: &str, action: Action, actions: &mut Vec<Action>) {
    if icons::button(ui, icon, tooltip).clicked() {
        actions.push(action);
    }
}

pub fn app_menu_contents(ui: &mut Ui, state: &mut AppMenuState, actions: &mut Vec<Action>) {
    let mut left = !state.sidebar_right_side;
    let mut side_changed = false;
    ui.columns(3, |cols| {
        cols[0].vertical_centered(|ui| {
            side_changed |= icons::selectable(
                ui,
                &mut left,
                true,
                "dock-left-symbolic",
                &tr("Sidebar on the Left Side"),
            )
            .clicked();
        });
        cols[1].vertical_centered(|ui| {
            side_changed |= icons::selectable(
                ui,
                &mut left,
                false,
                "dock-right-symbolic",
                &tr("Sidebar on the Right Side"),
            )
            .clicked();
        });
        cols[2].vertical_centered(|ui| {
            icon_item(
                ui,
                "appwindow-fullscreen-symbolic",
                &tr("Toggle Fullscreen"),
                Action::ToggleFullscreen,
                actions,
            );
        });
    });
    if side_changed {
        state.sidebar_right_side = !left;
    }
    ui.menu_button(tr("Color Scheme"), |ui| {
        for scheme in ColorScheme::ALL {
            ui.radio_value(&mut state.color_scheme, *scheme, scheme.label());
        }
    });
    ui.separator();
    item(ui, &tr("New Window"), Action::NewWindow, actions);
    item(ui, &tr("New"), Action::NewTab, actions);
    item(ui, &tr("Open"), Action::OpenDoc, actions);
    item(
        ui,
        &tr("Shared Workspace…"),
        Action::SharedWorkspace,
        actions,
    );
    item(ui, &tr("Save"), Action::SaveDoc, actions);
    item(ui, &tr("Save As"), Action::SaveDocAs, actions);
    item(ui, &tr("Print"), Action::PrintDoc, actions);
    ui.separator();
    item(ui, &tr("Import File"), Action::ImportFile, actions);
    ui.menu_button(tr("Clipboard"), |ui| {
        item(ui, &tr("Copy"), Action::ClipboardCopy, actions);
        item(ui, &tr("Cut"), Action::ClipboardCut, actions);
        item(ui, &tr("Paste"), Action::ClipboardPaste, actions);
    });
    ui.menu_button(tr("Export…"), |ui| {
        item(ui, &tr("Export Document"), Action::ExportDoc, actions);
        item(
            ui,
            &tr("Export Document Pages"),
            Action::ExportDocPages,
            actions,
        );
        item(
            ui,
            &tr("Export Selection"),
            Action::ExportSelection,
            actions,
        );
    });
    ui.separator();
    item(ui, &tr("Settings"), Action::OpenSettings, actions);
    item(
        ui,
        &tr("Keyboard Shortcuts"),
        Action::KeyboardShortcuts,
        actions,
    );
    ui.checkbox(&mut state.devel_mode, tr("Developer Mode"));
    if state.devel_mode {
        ui.menu_button(tr("Developer Menu"), |ui| {
            ui.checkbox(&mut state.visual_debug, tr("Visual Debugging"));
            item(
                ui,
                &tr("Export Engine State"),
                Action::DebugExportEngineState,
                actions,
            );
            item(
                ui,
                &tr("Export Engine Config"),
                Action::DebugExportEngineConfig,
                actions,
            );
        });
    }
    ui.separator();
    item(ui, &tr("Donate"), Action::Donate, actions);
    item(ui, &tr("About Rnote"), Action::About, actions);
}

pub fn canvas_menu_contents(ui: &mut Ui, state: &mut CanvasMenuState, actions: &mut Vec<Action>) {
    ui.checkbox(&mut state.pdf_page_mode, tr("PDF Page Mode"));
    ui.separator();
    ui.columns(5, |cols| {
        cols[0].vertical_centered(|ui| {
            icon_item(
                ui,
                "zoom-out-symbolic",
                &tr("Zoom out"),
                Action::ZoomOut,
                actions,
            );
        });
        cols[1].vertical_centered(|ui| {
            if ui
                .add(
                    eframe::egui::Button::new(format!("{:.0}%", state.zoom * 100.0))
                        .frame_when_inactive(false)
                        .min_size(eframe::egui::vec2(48.0, icons::BUTTON_SIZE)),
                )
                .on_hover_text(tr("Reset Zoom"))
                .clicked()
            {
                actions.push(Action::ZoomReset);
            }
        });
        cols[2].vertical_centered(|ui| {
            icon_item(
                ui,
                "zoom-in-symbolic",
                &tr("Zoom in"),
                Action::ZoomIn,
                actions,
            );
        });
        cols[3].vertical_centered(|ui| {
            icon_item(
                ui,
                "zoom-fit-width-symbolic",
                &tr("Zoom to Page Width"),
                Action::ZoomFitWidth,
                actions,
            );
        });
        cols[4].vertical_centered(|ui| {
            icon_item(
                ui,
                "zoom-real-width-symbolic",
                &tr("Zoom to Real Size"),
                Action::ZoomRealSize,
                actions,
            );
        });
    });
    ui.add_space(4.0);
    ui.columns(3, |cols| {
        cols[0].vertical_centered(|ui| {
            icon_item(
                ui,
                "remove-page-symbolic",
                &tr("Remove Page."),
                Action::RemovePage,
                actions,
            );
        });
        cols[1].vertical_centered(|ui| {
            icon_item(
                ui,
                "add-page-symbolic",
                &tr("Add Page."),
                Action::AddPage,
                actions,
            );
        });
        cols[2].vertical_centered(|ui| {
            icon_item(
                ui,
                "resize-to-fit-content-symbolic",
                &tr("Resize Document to Fit Content."),
                Action::ResizeToFitContent,
                actions,
            );
        });
    });
    ui.separator();
    item(
        ui,
        &tr("Insert Blank Page Before Current"),
        Action::InsertPage,
        actions,
    );
    item(
        ui,
        &tr("Duplicate Current Page"),
        Action::DuplicatePage,
        actions,
    );
    ui.checkbox(&mut state.snap_positions, tr("Snap Positions"));
    ui.checkbox(
        &mut state.respect_borders,
        tr("Respect Borders When Pasting"),
    );
    ui.checkbox(&mut state.pen_sounds, tr("Pen Sounds"));
    ui.checkbox(&mut state.touch_drawing, tr("Draw With Touch Input"));
    ui.checkbox(&mut state.block_pinch_zoom, tr("Block Pinch to Zoom"));
    ui.separator();
    item(
        ui,
        &tr("Return to Origin Page"),
        Action::ReturnOriginPage,
        actions,
    );
    item(ui, &tr("Clear Document"), Action::ClearDoc, actions);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Which side of the window the sidebar is on, from the app menu's handedness toggle.
pub fn sidebar_side(app_menu: &AppMenuState) -> Side {
    if app_menu.sidebar_right_side {
        Side::Right
    } else {
        Side::Left
    }
}

/// The main header bar (`mainheader.ui`).
pub struct MainHeader<'a> {
    pub title: &'a str,
    pub subtitle: &'a str,
    pub unsaved_changes: bool,
    pub sidebar_shown: &'a mut bool,
    /// The sidebar shows the app menu itself while pinned.
    pub show_app_menu: bool,
    pub focus_mode: bool,
    pub window_controls: bool,
    pub app_menu: &'a mut AppMenuState,
    pub canvas_menu: &'a mut CanvasMenuState,
    pub collab: &'a mut CollabUiState,
    pub diagram_mode: &'a mut bool,
}

impl MainHeader<'_> {
    pub fn show(self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let right_side = self.app_menu.sidebar_right_side;
        let sidebar_toggle = |ui: &mut Ui, shown: &mut bool| {
            icons::toggle(
                ui,
                shown,
                "sidebar-reveal-symbolic",
                &tr("Show/Hide Sidebar"),
            );
        };
        let Self {
            title,
            subtitle,
            unsaved_changes,
            sidebar_shown,
            show_app_menu,
            focus_mode,
            window_controls,
            app_menu,
            canvas_menu,
            collab,
            diagram_mode,
        } = self;
        let mut start_actions = Vec::new();
        let mut shown = *sidebar_shown;
        HeaderBar {
            id: "main-header",
            window_controls,
        }
        .show(
            ui,
            |ui| {
                if !right_side {
                    sidebar_toggle(ui, &mut shown);
                }
                icon_item(
                    ui,
                    "tab-new-symbolic",
                    &tr("New Tab"),
                    Action::NewTab,
                    &mut start_actions,
                );
                let mut focus = focus_mode;
                if icons::toggle(ui, &mut focus, "focus-mode-symbolic", &tr("Focus Mode")).clicked()
                {
                    start_actions.push(Action::ToggleFocusMode);
                }
            },
            |ui| {
                headerbar::window_title(ui, title, subtitle, unsaved_changes);
            },
            |ui| {
                if show_app_menu {
                    icons::menu_button(ui, "misc-menu-symbolic", &tr("App Menu"), |ui| {
                        app_menu_contents(ui, app_menu, actions)
                    });
                }
                icons::menu_button(ui, "canvasmenu-symbolic", &tr("Canvas Menu"), |ui| {
                    canvas_menu_contents(ui, canvas_menu, actions)
                });
                if right_side {
                    sidebar_toggle(ui, sidebar_shown);
                }
                icon_item(
                    ui,
                    "save-symbolic",
                    &tr("Save Document"),
                    Action::SaveDoc,
                    actions,
                );
                ui.add_space(4.0);
                draw_collab_header_button(ui, collab);
                ui.add_space(4.0);
                icons::toggle(
                    ui,
                    diagram_mode,
                    "pen-shaper-symbolic",
                    &tr("Diagram Mode (Shapes & Smart Connectors)"),
                );
            },
        );
        if !right_side {
            *sidebar_shown = shown;
        }
        actions.extend(start_actions);
    }
}

/// The default header title of a document that was never saved.
pub fn untitled_title() -> String {
    tr("New Document")
}

pub fn draft_subtitle() -> String {
    tr("Draft")
}
