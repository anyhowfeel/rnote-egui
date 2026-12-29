use crate::canvas::CanvasResources;
use crate::clipboard::Clipboard;
use crate::collab_controller::CollabController;
use crate::diagram_controller::DiagramController;
use crate::document::Document;
use crate::engine_actions;
use crate::enrollment::{Enrollment, Handwriting};
use crate::input::StylusInput;
use crate::io::{self, Effect, Io, Request};
use crate::models::ModelId;
use crate::panels::actions::Action;
use crate::panels::artistmode::ArtistMode;
use crate::panels::documentpresets;
use crate::panels::layers::{self, LayersPanel};
use crate::panels::menus::{self, MainHeader, Side};
use crate::panels::model::{
    self, DocumentConfig, EngineConfig, PenStyle, from_color32, to_color32,
};
use crate::panels::overlays::{Progress, TEXT_TOAST_TIMEOUT_DEFAULT, Toasts};
use crate::panels::penssidebar::{self, PensSidebar, selection_bar};
use crate::panels::settings::{
    AppSettings as GeneralSettings, RecognizerSettings, SettingsPanel, SettingsTarget,
};
use crate::panels::sidebar::{Sidebar, SidebarPage};
use crate::panels::workspace::WorkspaceListEntry;
use crate::panels::workspacebrowser::{WorkspaceBrowser, Workspaces};
use crate::panels::{dialogs, shortcuts};
use crate::recognition::{Recognition, Sample, Source};
use crate::theme;
use crate::widgets::colorpicker::ColorPicker;
use crate::widgets::i18n::tr;
use crate::widgets::pipette::{Picked, Pipette};
use crate::widgets::{icons, penpicker};
use anyhow::Context as _;
use eframe::egui::{self, Align2, Color32, Rect, vec2};
use parry2d_f64::math::Vector2;
use rnote_engine::document::Layout;
use rnote_engine::engine::EngineConfigShared;
use rnote_engine::engine::ink::Ink;
use rnote_engine::strokes::textstroke::{FontStyle, TextAttribute};
use rnote_engine::{Camera, Engine, WidgetFlags};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const DONATE_URL: &str = "https://rnote.flxzt.net/#support";
const WEBSITE_URL: &str = "https://github.com/anyhowfeel/rnote-egui";
const UPSTREAM_URL: &str = "https://github.com/flxzt/rnote";

/// The sidebar overlays the content below this window width.
const SIDEBAR_BREAKPOINT: f32 = 900.0;
const SIDEBAR_WIDTH_FRACTION: f32 = 0.3;
const SIDEBAR_MIN_WIDTH: f32 = 340.0;
const SIDEBAR_MAX_WIDTH: f32 = 550.0;
const ZOOM_STEP: f64 = 0.1;

const SETTINGS_KEY: &str = "settings";
const ENGINE_CONFIG_KEY: &str = "engine-config";
const WORKSPACES_KEY: &str = "workspaces";
const COLOR_SETTERS_KEY: &str = "color-setters";
const HANDWRITING_KEY: &str = "handwriting";
const COLLAB_PROFILE_KEY: &str = "collab-profile";

/// Window state persisted across sessions, as the GTK app keeps it in GSettings.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    sidebar_shown: bool,
    sidebar_page: SidebarPage,
    app_menu: menus::AppMenuState,
    canvas_menu: menus::CanvasMenuState,
    general: GeneralSettings,
    document_config_preset: DocumentConfig,
    document_presets: Vec<documentpresets::DocumentPreset>,
    formula: RecognizerSettings,
    text: RecognizerSettings,
    artist_mode: ArtistMode,
    /// Whether the presets were saved by a version that has the one with paper.
    #[serde(default)]
    has_paper_preset: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sidebar_shown: true,
            sidebar_page: SidebarPage::default(),
            app_menu: menus::AppMenuState::default(),
            canvas_menu: menus::CanvasMenuState::default(),
            general: GeneralSettings::default(),
            document_config_preset: DocumentConfig::default(),
            document_presets: documentpresets::defaults(),
            formula: RecognizerSettings::default(),
            text: RecognizerSettings::default(),
            artist_mode: ArtistMode::default(),
            has_paper_preset: true,
        }
    }
}

fn load<T: serde::de::DeserializeOwned>(
    storage: Option<&dyn eframe::Storage>,
    key: &str,
) -> Option<T> {
    let json = storage?.get_string(key)?;
    serde_json::from_str(&json)
        .inspect_err(|e| tracing::warn!("restoring the setting `{key}` failed: {e}"))
        .ok()
}

fn store(storage: &mut dyn eframe::Storage, key: &str, value: &impl Serialize) {
    match serde_json::to_string(value) {
        Ok(json) => storage.set_string(key, json),
        Err(e) => tracing::error!("saving the setting `{key}` failed: {e}"),
    }
}

/// Renders a screenshot to the png file in `RNOTE_SCREENSHOT` after a few frames, then quits.
struct Screenshot {
    path: String,
    frame: u64,
}

impl Screenshot {
    const FRAME: u64 = 10;

    fn from_env() -> Option<Self> {
        std::env::var("RNOTE_SCREENSHOT")
            .ok()
            .map(|path| Self { path, frame: 0 })
    }

    fn tick(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        ctx.request_repaint();
        if self.frame != Self::FRAME {
            return;
        }
        let path = self.path.clone();
        let close_ctx = ctx.clone();
        ctx.request_screenshot(move |image| {
            if let Err(e) = save_png(&path, &image) {
                tracing::error!("saving the screenshot to {path} failed: {e:#}");
            }
            close_ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        });
    }
}

fn save_png(path: &str, image: &egui::ColorImage) -> anyhow::Result<()> {
    let [width, height] = image.resolution().map(|s| s as u32);
    let rgba = image
        .pixels()
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect::<Vec<_>>();
    image::save_buffer(path, &rgba, width, height, image::ColorType::Rgba8)
        .with_context(|| format!("writing {path}"))
}

pub struct RnoteApp {
    input: StylusInput,
    documents: Vec<Document>,
    active: usize,
    engine_config: EngineConfigShared,
    settings: Settings,
    workspaces: Workspaces,
    pens_sidebar: PensSidebar,
    layers_panel: LayersPanel,
    recognition: Recognition,
    enrollment: Enrollment,
    color_picker: ColorPicker,
    pipette: Option<Pipette>,
    /// The colors shown in the color picker, kept while a pen without colors is active.
    colors: (Color32, Color32),
    settings_panel: SettingsPanel,
    browser: WorkspaceBrowser,
    toasts: Toasts,
    progress: Progress,
    io: Io,
    clipboard: Clipboard,
    focus_mode: bool,
    shortcuts_open: bool,
    about_open: bool,
    clear_doc_dialog: bool,
    /// Last pointer position and whether it came from a stylus (rather than mouse).
    last_pointer: Option<(egui::Pos2, bool)>,
    /// The last pen which was not the selector.
    last_drawing_pen: Option<PenStyle>,
    /// The pen to go back to once the converted text is deselected, and whether it was selected yet.
    return_to_pen: Option<(PenStyle, bool)>,
    screenshot: Option<Screenshot>,
    collab: CollabController,
    workspace: crate::workspace::Workspace,
    diagram: DiagramController,
    pending_diagram_actions: Vec<crate::panels::diagram::DiagramUiAction>,
}

impl RnoteApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> anyhow::Result<Self> {
        let render_state = cc
            .wgpu_render_state
            .as_ref()
            .context("the canvas requires the wgpu renderer")?;
        CanvasResources::install(render_state);
        cc.egui_ctx
            .options_mut(|options| options.zoom_with_keyboard = false);
        icons::install(&cc.egui_ctx);
        let mut settings: Settings = load(cc.storage, SETTINGS_KEY).unwrap_or_default();
        if !std::mem::replace(&mut settings.has_paper_preset, true) {
            settings
                .document_presets
                .push(documentpresets::illustration());
        }
        theme::install(&cc.egui_ctx, settings.app_menu.color_scheme);
        let engine_config = EngineConfigShared::from(
            load::<EngineConfig>(cc.storage, ENGINE_CONFIG_KEY).unwrap_or_default(),
        );
        settings
            .artist_mode
            .start(&mut engine_config.write().pens_config.brush_config);
        let workspaces = load::<(Vec<WorkspaceListEntry>, usize)>(cc.storage, WORKSPACES_KEY)
            .map(|(entries, selected)| Workspaces::new(entries, selected))
            .unwrap_or_default();
        let mut color_picker = ColorPicker {
            vertical: false,
            ..ColorPicker::default()
        };
        if let Some(setters) = load::<Vec<egui::Color32>>(cc.storage, COLOR_SETTERS_KEY)
            && !setters.is_empty()
        {
            color_picker.setters = setters;
        }
        let input = StylusInput::new(cc);
        tracing::info!("native pen input: {}", input.has_native_pen());
        let mut app = Self {
            input,
            documents: Vec::new(),
            active: 0,
            engine_config,
            settings,
            workspaces,
            pens_sidebar: load(cc.storage, "pen-width-presets").unwrap_or_default(),
            layers_panel: LayersPanel::default(),
            recognition: Recognition::default(),
            enrollment: Enrollment::new(load(cc.storage, HANDWRITING_KEY).unwrap_or_default()),
            color_picker,
            pipette: None,
            colors: (Color32::BLACK, Color32::TRANSPARENT),
            settings_panel: SettingsPanel::default(),
            browser: WorkspaceBrowser::default(),
            toasts: Toasts::default(),
            progress: Progress::default(),
            io: Io::new(&cc.egui_ctx),
            clipboard: Clipboard::default(),
            focus_mode: false,
            shortcuts_open: false,
            about_open: false,
            clear_doc_dialog: false,
            last_pointer: None,
            last_drawing_pen: None,
            return_to_pen: None,
            screenshot: Screenshot::from_env(),
            workspace: Default::default(),
            collab: {
                let mut collab = CollabController::default();
                collab.ui.host_pin = load(cc.storage, "collab-host-pin").unwrap_or_default();
                if let Some((name, color)) =
                    load::<(String, [u8; 4])>(cc.storage, COLLAB_PROFILE_KEY)
                {
                    collab.ui.display_name = name;
                    collab.ui.color = color;
                }
                collab
            },
            diagram: DiagramController::default(),
            pending_diagram_actions: Vec::new(),
        };
        let document = if std::env::args().any(|arg| arg == "--demo") {
            Document::demo()
        } else {
            app.new_document(&cc.egui_ctx)
        };
        app.documents.push(document);
        app.refresh_settings_panel();
        if let Some(path) = std::env::args_os().skip(1).find(|arg| arg != "--demo") {
            app.request_io(Request::OpenPath(path.into()));
        }
        Ok(app)
    }

    fn window(&mut self) -> (&mut Io, io::Window<'_>) {
        (
            &mut self.io,
            io::Window {
                documents: &mut self.documents,
                active: self.active,
                toasts: &mut self.toasts,
                progress: &mut self.progress,
            },
        )
    }

    fn request_io(&mut self, request: Request) {
        let (io, mut window) = self.window();
        io.request(request, &mut window);
    }

    fn apply_io(&mut self, ctx: &egui::Context, effect: Effect) {
        match effect {
            Effect::AddTab(mut document) => {
                if let Some(engine) = document.engine_mut() {
                    engine.install_config(&self.engine_config);
                    engine.unsaved_changes = false;
                }
                self.add_document(document);
            }
            Effect::Activate(id) => {
                if let Some(index) = self.documents.iter().position(|d| d.id() == id) {
                    self.activate(index);
                }
            }
            Effect::CloseTab(id) => {
                if let Some(index) = self.documents.iter().position(|d| d.id() == id) {
                    self.close(ctx, index);
                }
            }
            Effect::SelectWorkspaceDir(dir) => {
                self.io.workspace_dir = Some(dir);
            }
        }
    }

    fn active(&self) -> &Document {
        &self.documents[self.active]
    }

    /// Runs an engine operation on the active document.
    fn apply(&mut self, operation: impl FnOnce(&mut Engine) -> WidgetFlags) {
        if let Some(engine) = self.documents[self.active].engine_mut() {
            engine.apply(operation);
        }
    }

    fn engine(&self) -> Option<&Engine> {
        self.active().engine().map(|document| document.engine())
    }

    /// A new document with the document config preset.
    fn new_document(&self, ctx: &egui::Context) -> Document {
        let mut document = Document::new(ctx, &self.engine_config);
        if let Some(engine) = document.engine_mut() {
            let preset = self.settings.document_config_preset.clone();
            engine.apply(|engine| {
                engine.document.config = preset;
                engine.doc_resize_to_fit_content() | engine.background_rendering_regenerate()
            });
            engine.unsaved_changes = false;
        }
        document
    }

    fn add_document(&mut self, document: Document) {
        self.documents[self.active].set_active(false);
        self.documents.push(document);
        self.active = self.documents.len() - 1;
        self.refresh_settings_panel();
    }

    fn activate(&mut self, index: usize) {
        if index != self.active {
            self.documents[self.active].set_active(false);
            self.active = index;
            self.documents[index].set_active(true);
            self.refresh_settings_panel();
        }
    }

    fn close(&mut self, ctx: &egui::Context, index: usize) {
        self.documents.remove(index);
        if self.documents.is_empty() {
            let document = self.new_document(ctx);
            self.documents.push(document);
        }
        let closed_active = index == self.active;
        if self.active > index || self.active >= self.documents.len() {
            self.active -= 1;
        }
        if closed_active {
            self.documents[self.active].set_active(true);
            self.refresh_settings_panel();
        }
    }

    /// Stages the active document's format in the settings panel, as GTK's `refresh_ui` does.
    fn refresh_settings_panel(&mut self) {
        if let Some(format) = self.engine().map(|engine| engine.document.config.format) {
            self.settings_panel.format_editor.revert(format);
        }
    }

    /// The single place where actions of panels, menus and shortcuts are executed.
    fn perform(&mut self, ctx: &egui::Context, action: Action) {
        if let Some(request) = Io::request_for(&action, self.active) {
            self.request_io(request);
            return;
        }
        let now = Instant::now();
        match action {
            Action::NewTab => {
                let document = self.new_document(ctx);
                self.add_document(document);
            }
            Action::ActivateNextTab => {
                let next = (self.active + 1) % self.documents.len();
                self.activate(next);
            }
            Action::ActivatePrevTab => {
                let count = self.documents.len();
                self.activate((self.active + count - 1) % count);
            }
            Action::ActivateTab(index) if index < self.documents.len() => self.activate(index),
            Action::ActivateTab(_) => {}
            Action::CloseTab(index) if index < self.documents.len() => {
                self.request_io(Request::CloseTab(index));
            }
            Action::CloseTab(_) => {}
            Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::CloseActiveTab
            | Action::OpenDoc
            | Action::OpenFile(_)
            | Action::SaveDoc
            | Action::SaveDocAs
            | Action::ImportFile
            | Action::ExportDoc
            | Action::ExportDocPages
            | Action::ExportSelection
            | Action::PrintDoc
            | Action::ReloadDoc(_)
            | Action::ShowInFileManager(_) => {}
            Action::OpenSettings => {
                self.settings.sidebar_shown = true;
                self.settings.sidebar_page = SidebarPage::Settings;
            }
            Action::KeyboardShortcuts => self.shortcuts_open = true,
            Action::About => self.about_open = true,
            Action::Donate => {
                if let Err(e) = open::that_detached(DONATE_URL) {
                    tracing::error!("opening the donate page failed: {e}");
                }
            }
            Action::ToggleFullscreen => {
                let fullscreen = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
            }
            Action::ToggleArtistMode => {
                self.set_artist_mode(ctx, !self.is_artist_mode_shown());
            }
            Action::ToggleFocusMode => self.focus_mode = !self.focus_mode,
            Action::ToggleSnapPositions => {
                let mut config = self.engine_config.write();
                config.snap_positions = !config.snap_positions;
            }
            Action::ReturnOriginPage => self.apply(|engine| {
                let width = engine.camera.size().x;
                engine.return_to_origin(Some(width))
            }),
            Action::ClearDoc => self.clear_doc_dialog = true,
            Action::ZoomIn => self.zoom(|engine| engine.camera.total_zoom() * (1.0 + ZOOM_STEP)),
            Action::ZoomOut => {
                self.zoom(|engine| engine.camera.total_zoom() / (1.0 + ZOOM_STEP));
            }
            Action::ZoomReset => self.zoom(|_| Camera::ZOOM_DEFAULT),
            Action::ZoomFitWidth => self.zoom(|engine| {
                engine.camera.size().x
                    / (engine.document.config.format.width() + 2.0 * Camera::OVERSHOOT_HORIZONTAL)
            }),
            Action::ZoomRealSize => {
                self.zoom(|engine| REFERENCE_DPI / engine.document.config.format.dpi());
            }
            Action::SharedWorkspace => self.workspace.open = true,
            Action::InsertPage => self.apply(|e| e.insert_fixed_page(false)),
            Action::DuplicatePage => self.apply(|e| e.insert_fixed_page(true)),
            Action::AddPage => self.apply(Engine::doc_add_page_fixed_size),
            Action::RemovePage => self.apply(Engine::doc_remove_page_fixed_size),
            Action::ResizeToFitContent => self.apply(Engine::doc_resize_to_fit_content),
            Action::Undo => self.apply(|engine| engine.undo(now)),
            Action::Redo => self.apply(|engine| engine.redo(now)),
            Action::SelectPenStyle(style) => {
                if style != PenStyle::Selector {
                    self.diagram.set_mode_active(false);
                }
                self.apply(|engine| {
                    if engine.current_pen_style_w_override() == style {
                        return WidgetFlags::default();
                    }
                    engine.change_pen_style(style) | engine.change_pen_style_override(None)
                })
            }
            Action::PickColor => self.pipette = Some(Pipette::default()),
            Action::SelectColorSetter(index) => {
                let (stroke, fill) = &mut self.colors;
                if self.color_picker.select_setter(index, stroke, fill) {
                    self.apply_colors();
                }
            }
            Action::SelectionSelectAll => self.apply(Engine::select_all_strokes),
            Action::SelectionDeselectAll => self.apply(Engine::deselect_all_strokes),
            Action::SelectionInvertColor => self.apply(Engine::invert_selection_colors),
            Action::SelectionDuplicate => self.apply(Engine::duplicate_selection),
            Action::SelectionTrash => self.apply(Engine::trash_selection),
            Action::SelectionRecognizeFormula => self.recognize(ctx, Source::Math),
            Action::SelectionRecognizeText => self.recognize(ctx, Source::Writing),
            Action::SelectionEditFormula => self.edit_formula(),
            Action::TextInsertFormula => self.recognition.create(self.active().id()),
            Action::TeachHandwriting => self.teach_handwriting(ctx),
            Action::ExportHandwriting => self.export_json(
                "handwriting.json",
                serde_json::to_string(&self.enrollment.handwriting),
            ),
            Action::ImportHandwriting => self.import_handwriting(ctx),
            Action::ClearHandwriting => self.clear_handwriting(),
            Action::DownloadModel(model) => crate::models::download(model, ctx),
            Action::TextResetAttributes => self.apply(Engine::text_selection_remove_attributes),
            Action::TextApplyFont => self.apply(Engine::text_apply_config_font),
            Action::TextToggleBold => self.toggle_text_attribute(TextAttribute::FontWeight(700)),
            Action::TextToggleItalic => {
                self.toggle_text_attribute(TextAttribute::Style(FontStyle::Italic));
            }
            Action::TextToggleUnderline => {
                self.toggle_text_attribute(TextAttribute::Underline(true));
            }
            Action::TextToggleStrikethrough => {
                self.toggle_text_attribute(TextAttribute::Strikethrough(true));
            }
            Action::FormatSavePreset => {
                self.settings.document_config_preset.format =
                    self.settings_panel.format_editor.format;
            }
            Action::FormatRestorePreset => {
                let format = self.settings.document_config_preset.format;
                self.settings_panel.format_editor.revert(format);
            }
            Action::DocSavePreset => {
                if let Some(config) = self.engine().map(|engine| engine.document.config.clone()) {
                    self.settings.document_config_preset = DocumentConfig {
                        format: self.settings.document_config_preset.format,
                        ..config
                    };
                }
            }
            Action::DocRestorePreset => {
                let preset = self.settings.document_config_preset.clone();
                self.apply(|engine| {
                    let config = DocumentConfig {
                        format: engine.document.config.format,
                        ..preset
                    };
                    apply_document_config(engine, config)
                });
            }
            Action::InvertBackgroundColors => self.apply(|engine| {
                let mut config = engine.document.config.clone();
                let background = &mut config.background;
                background.color = background.color.to_inverted_brightness_color();
                background.pattern_color = background.pattern_color.to_inverted_brightness_color();
                config.format.border_color =
                    config.format.border_color.to_inverted_brightness_color();
                apply_document_config(engine, config)
            }),
            Action::DebugExportEngineConfig => {
                let json = serde_json::to_string_pretty(&*self.engine_config.read());
                self.export_json("engine-config.json", json);
            }
            Action::DebugExportEngineState => {
                if let Some(engine) = self.engine() {
                    let json = serde_json::to_string_pretty(engine);
                    self.export_json("engine-state.json", json);
                }
            }
            Action::ClipboardCopy
            | Action::ClipboardCut
            | Action::ClipboardPaste
            | Action::EmojiInsert(_) => {
                let follow_ups = self.documents[self.active]
                    .engine_mut()
                    .and_then(|document| {
                        engine_actions::perform(
                            document,
                            &action,
                            &mut self.clipboard,
                            ctx,
                            self.settings.canvas_menu.respect_borders,
                        )
                    })
                    .unwrap_or_default();
                for follow_up in follow_ups {
                    self.perform(ctx, follow_up);
                }
            }
            Action::NewWindow
            | Action::ToggleTabsOverview
            | Action::OpenAppMenu
            | Action::OpenCanvasMenu => {
                self.toasts.dispatch_text(
                    &format!("{} ({action:?})", tr("Not available yet")),
                    TEXT_TOAST_TIMEOUT_DEFAULT,
                );
            }
        }
    }

    fn edit_formula(&mut self) {
        if let Some(formula) = self.engine().and_then(Engine::selected_formula) {
            let document = self.active().id();
            self.recognition.edit(document, formula);
        }
    }

    /// Editing the selected formula, or else the ways the selected handwriting can be converted.
    fn selection_conversions(&self) -> Vec<Action> {
        let Some(engine) = self.engine() else {
            return vec![];
        };
        if engine.selected_formula().is_some() {
            return vec![Action::SelectionEditFormula];
        }
        if !engine.has_selected_ink() {
            return vec![];
        }
        [
            (
                &self.settings.formula,
                ModelId::Formula,
                Action::SelectionRecognizeFormula,
            ),
            (
                &self.settings.text,
                ModelId::Text,
                Action::SelectionRecognizeText,
            ),
        ]
        .into_iter()
        .filter(|(recognizer, model, _)| recognizer.available(*model))
        .map(|(.., action)| action)
        .collect()
    }

    fn recognize(&mut self, ctx: &egui::Context, source: fn(Ink) -> Source) {
        match self.engine().and_then(Engine::selected_ink) {
            Some(ink) => {
                let document = self.active().id();
                let source = source(ink);
                let recognizer = match source {
                    Source::Writing(_) => &self.settings.text,
                    _ => &self.settings.formula,
                };
                self.recognition.start(ctx, recognizer, document, source);
            }
            None => {
                self.toasts.dispatch_text(
                    &tr("Select handwritten strokes first"),
                    TEXT_TOAST_TIMEOUT_DEFAULT,
                );
            }
        }
    }

    fn below_selection(&self, canvas: Rect) -> Option<egui::Pos2> {
        const GAP: f32 = 16.0;
        let engine = self.engine()?;
        let bounds = engine.selection_bounds()?;
        let point = engine
            .camera
            .transform()
            .transform_point2(Vector2::new(bounds.center().x, bounds.maxs.y));
        let below = canvas.min + vec2(point.x as f32, point.y as f32 + GAP);
        canvas.contains(below).then_some(below)
    }

    /// The bar of actions below the selection, and the recognition it can open.
    fn selection_overlays(&mut self, ctx: &egui::Context, canvas: Rect, actions: &mut Vec<Action>) {
        let below = self.below_selection(canvas);
        if let Some(position) = below
            && !self.recognition.is_open()
        {
            let conversions = self.selection_conversions();
            overlay(
                ctx,
                "selection-bar",
                canvas,
                Align2::CENTER_TOP,
                position,
                |ui| selection_bar(ui, &conversions, actions),
            );
        }
        let Some(insertion) = self.recognition.show(ctx, below) else {
            return;
        };
        let Some(index) = self
            .documents
            .iter()
            .position(|d| d.id() == insertion.document)
        else {
            return;
        };
        self.activate(index);
        let mut inserted = Ok(());
        self.apply(|engine| {
            let text = &insertion.text;
            match &insertion.source {
                Source::Math(ink) => engine.replace_ink_with_formula(ink, text),
                Source::Writing(ink) => engine.replace_ink_with_text(ink, text),
                Source::Formula(formula) => engine.edit_formula(formula, text),
                Source::NewFormula => engine.insert_formula(text),
            }
            .unwrap_or_else(|e| {
                inserted = Err(e);
                WidgetFlags::default()
            })
        });
        match inserted {
            Ok(()) => {
                if let Source::Writing(ink) = &insertion.source {
                    self.recognition
                        .teach(ctx, &self.settings.text, ink, &insertion.text);
                    self.enrollment
                        .handwriting
                        .add(Sample::from_ink(&insertion.text, ink));
                }
                self.return_to_pen = self.last_drawing_pen.map(|pen| (pen, false));
                self.recognition.close();
            }
            Err(e) => {
                self.toasts
                    .dispatch_error(&format!("{}: {e:#}", tr("Inserting failed")));
            }
        }
    }

    fn teach_handwriting(&mut self, ctx: &egui::Context) {
        if !self.settings.text.available(ModelId::Text) {
            self.toasts.dispatch_error(&tr(
                "Enable the text recognizer and choose its program first",
            ));
            return;
        }
        self.enrollment.open(
            ctx,
            &mut self.recognition,
            &self.settings.text,
            &self.engine_config,
        );
    }

    fn import_handwriting(&mut self, ctx: &egui::Context) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        let imported = std::fs::read_to_string(&path)
            .map_err(anyhow::Error::from)
            .and_then(|json| Ok(serde_json::from_str::<Handwriting>(&json)?));
        match imported {
            Ok(imported) => {
                let new = self.enrollment.handwriting.merge(imported);
                for sample in &new {
                    self.recognition
                        .teach_sample(ctx, &self.settings.text, sample);
                }
                self.toasts.dispatch_text(
                    &format!("{} {}", new.len(), tr("samples imported")),
                    TEXT_TOAST_TIMEOUT_DEFAULT,
                );
            }
            Err(e) => {
                self.toasts
                    .dispatch_error(&format!("{}: {e:#}", tr("Import failed")));
            }
        }
    }

    fn clear_handwriting(&mut self) {
        let confirmed = rfd::MessageDialog::new()
            .set_title(tr("Delete your handwriting samples?"))
            .set_description(tr(
                "The recognizer keeps what it has already learned from them.",
            ))
            .set_buttons(rfd::MessageButtons::YesNo)
            .show()
            == rfd::MessageDialogResult::Yes;
        if confirmed {
            self.enrollment.handwriting.clear();
        }
    }

    fn zoom(&mut self, new_zoom: impl FnOnce(&Engine) -> f64) {
        self.apply(|engine| {
            let center = engine.camera.viewport_center();
            let zoom = new_zoom(engine).clamp(Camera::ZOOM_MIN, Camera::ZOOM_MAX);
            let flags = engine.zoom_w_timeout(zoom);
            flags
                | engine.camera_set_offset(
                    center * engine.camera.total_zoom() - engine.camera.size() * 0.5,
                )
        });
    }

    fn toggle_text_attribute(&mut self, attribute: TextAttribute) {
        self.apply(|engine| engine.text_selection_toggle_attribute(attribute));
    }

    fn export_json(&mut self, file_name: &str, json: serde_json::Result<String>) {
        let Some(path) = rfd::FileDialog::new().set_file_name(file_name).save_file() else {
            return;
        };
        let result = json
            .map_err(anyhow::Error::from)
            .and_then(|json| Ok(std::fs::write(&path, json)?));
        if let Err(e) = result {
            self.toasts.dispatch_error(&format!(
                "{} {}: {e:#}",
                tr("Export failed"),
                path.display()
            ));
        }
    }

    /// Diagrams are drawn without any of the brushes.
    fn is_artist_mode_shown(&self) -> bool {
        self.settings.artist_mode.is_active() && !self.diagram.is_mode_active()
    }

    fn set_artist_mode(&mut self, ctx: &egui::Context, active: bool) {
        self.settings.artist_mode.set_active(
            active,
            &mut self.engine_config.write().pens_config.brush_config,
        );
        self.apply(Engine::reinstall_pen_current_style);
        if active {
            self.perform(ctx, Action::SelectPenStyle(PenStyle::Brush));
        }
    }

    /// Keep each drawing tool's colors independent, including while editing a selection.
    fn apply_colors(&mut self) {
        let (stroke, fill) = (from_color32(self.colors.0), from_color32(self.colors.1));
        let Some(pen) = self.engine().map(Engine::current_pen_style_w_override) else {
            return;
        };
        self.engine_config
            .write()
            .pens_config
            .set_pen_colors(pen, stroke, fill);
        self.apply(|engine| match engine.current_pen_style_w_override() {
            PenStyle::Typewriter => engine.text_change_color(stroke),
            PenStyle::Selector => {
                engine.change_selection_stroke_colors(stroke)
                    | engine.change_selection_fill_colors(fill)
            }
            PenStyle::Brush | PenStyle::Shaper | PenStyle::Eraser | PenStyle::Tools => {
                WidgetFlags::default()
            }
        });
    }

    /// Integrates background work of all documents and reacts to the UI flags of the active one.
    fn update_documents(&mut self) {
        for (index, document) in self.documents.iter_mut().enumerate() {
            let Some(engine) = document.engine_mut() else {
                continue;
            };
            engine.update();
            let flags = engine.take_ui_flags();
            if index == self.active && flags.deselect_color_setters {
                self.color_picker.active_setter = None;
            }
            if index == self.active && flags.fill_open {
                self.toasts.dispatch_text(
                    &tr("This area isn't closed on this layer. Close its outline, or zoom out to see all of it."),
                    TEXT_TOAST_TIMEOUT_DEFAULT,
                );
            }
            if index == self.active && flags.layer_closed {
                self.toasts
                    .dispatch_once(&layers::closed_message(engine.engine()));
            }
            if index == self.active && flags.refresh_ui {
                let format = engine.engine().document.config.format;
                self.settings_panel.format_editor.revert(format);
            }
        }
        let pen = self.engine().map(Engine::current_pen_style_w_override);
        if let Some(colors) =
            pen.and_then(|pen| model::pen_colors(&self.engine_config.read().pens_config, pen))
        {
            let next = (to_color32(colors.0), to_color32(colors.1));
            if next != self.colors {
                self.colors = next;
                self.color_picker.sync_active_swatch(next.0, next.1);
            }
        }
    }

    fn sidebar_width(window_width: f32) -> f32 {
        (window_width * SIDEBAR_WIDTH_FRACTION)
            .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
            .min(window_width)
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, collapsed: bool, actions: &mut Vec<Action>) {
        let Self {
            settings,
            workspaces,
            browser,
            settings_panel,
            color_picker,
            engine_config: shared_config,
            documents,
            active,
            enrollment,
            ..
        } = self;
        Sidebar {
            page: &mut settings.sidebar_page,
            shown: &mut settings.sidebar_shown,
            collapsed,
            window_controls: false,
            app_menu: &mut settings.app_menu,
        }
        .show(ui, actions, |ui, page, actions| match page {
            SidebarPage::Workspace => browser.show(ui, workspaces, actions),
            SidebarPage::Settings => {
                let mut engine_config = shared_config.read().clone();
                let mut engine = documents[*active].engine_mut();
                let mut document_config = engine
                    .as_ref()
                    .map(|engine| engine.engine().document.config.clone())
                    .unwrap_or_default();
                let engine_before = model::snapshot(&engine_config);
                let document_before = model::snapshot(&document_config);
                settings_panel.show(
                    ui,
                    SettingsTarget {
                        app: &mut settings.general,
                        artist_mode: &mut settings.artist_mode,
                        engine: &mut engine_config,
                        document: &mut document_config,
                        document_presets: &mut settings.document_presets,
                        palette: &mut color_picker.setters,
                        formula: &mut settings.formula,
                        text: &mut settings.text,
                        handwriting_samples: enrollment.handwriting.count(),
                    },
                    actions,
                );
                let Some(engine) = engine.as_mut() else {
                    return;
                };
                if model::snapshot(&document_config) != document_before {
                    engine.apply(|engine| apply_document_config(engine, document_config));
                }
                if model::snapshot(&engine_config) != engine_before {
                    *shared_config.write() = engine_config;
                    engine.apply(Engine::reinstall_pen_current_style);
                }
            }
        });
    }

    fn main_header(&mut self, ui: &mut egui::Ui, sidebar_pinned: bool, actions: &mut Vec<Action>) {
        let document = &self.documents[self.active];
        let engine = document.engine().map(|document| document.engine());
        let was_artist = self.is_artist_mode_shown();
        let canvas_menu = &mut self.settings.canvas_menu;
        let app_menu = &mut self.settings.app_menu;
        {
            let config = self.engine_config.read();
            canvas_menu.zoom = engine.map_or(1.0, |engine| engine.camera.total_zoom());
            canvas_menu.pdf_page_mode =
                engine.is_some_and(|engine| engine.document.config.layout == Layout::FixedSize);
            canvas_menu.snap_positions = config.snap_positions;
            canvas_menu.pen_sounds = config.pen_sounds;
            app_menu.visual_debug = config.visual_debug;
        }
        let visual_debug = app_menu.visual_debug;
        let (snap_positions, pen_sounds) = (canvas_menu.snap_positions, canvas_menu.pen_sounds);
        let pdf_page_mode_before = canvas_menu.pdf_page_mode;
        let was_diagram = self.diagram.is_mode_active();
        let mut diagram_mode = was_diagram;
        let mut artist_mode = was_artist;
        let mut layer_actions = Vec::new();
        MainHeader {
            title: &document.name(),
            subtitle: &document.location(),
            unsaved_changes: document.unsaved_changes(),
            sidebar_shown: &mut self.settings.sidebar_shown,
            show_app_menu: !sidebar_pinned,
            focus_mode: self.focus_mode,
            window_controls: false,
            app_menu,
            canvas_menu,
            collab: &mut self.collab.ui,
            diagram_mode: &mut diagram_mode,
            artist_mode: &mut artist_mode,
            layers: &mut |ui| {
                if let Some(engine) = engine {
                    layer_actions = self.layers_panel.show(ui, engine);
                }
            },
        }
        .show(ui, actions);
        for action in layer_actions {
            self.diagram.finish_label();
            self.apply(|engine| engine.apply_layer_action(action));
        }
        let canvas_menu = &self.settings.canvas_menu;
        if canvas_menu.pdf_page_mode != pdf_page_mode_before {
            let layout = if canvas_menu.pdf_page_mode {
                Layout::FixedSize
            } else {
                Layout::ContinuousVertical
            };
            self.apply(|engine| engine.set_doc_layout(layout));
        }
        if diagram_mode != was_diagram {
            self.diagram.set_mode_active(diagram_mode);
        }
        if artist_mode != was_artist {
            actions.push(Action::ToggleArtistMode);
        }
        let canvas_menu = &self.settings.canvas_menu;
        let edited = (snap_positions, pen_sounds, visual_debug)
            != (
                canvas_menu.snap_positions,
                canvas_menu.pen_sounds,
                self.settings.app_menu.visual_debug,
            );
        if edited {
            let mut config = self.engine_config.write();
            config.snap_positions = canvas_menu.snap_positions;
            config.pen_sounds = canvas_menu.pen_sounds;
            config.visual_debug = self.settings.app_menu.visual_debug;
        }
    }

    /// `AdwTabBar`: equally wide tabs, hidden while only one document is open.
    fn tab_bar(&self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let count = self.documents.len();
        if count == 0 {
            return;
        }
        let spacing = ui.spacing().item_spacing.x;
        let tab_height = 28.0;
        let (bar_rect, _) =
            ui.allocate_exact_size(vec2(ui.available_width(), tab_height), egui::Sense::hover());
        let width = ((bar_rect.width() - spacing * (count - 1) as f32) / count as f32).max(60.0);
        for (index, document) in self.documents.iter().enumerate() {
            let selected = index == self.active;
            let title = if document.unsaved_changes() {
                format!("•  {}", document.name())
            } else {
                document.name()
            };
            let rect = Rect::from_min_size(
                bar_rect.min + vec2(index as f32 * (width + spacing), 0.0),
                vec2(width, tab_height),
            );
            let close_rect = Rect::from_center_size(
                rect.right_center() - vec2(tab_height / 2.0, 0.0),
                egui::Vec2::splat(20.0),
            );
            let response = ui.interact(
                rect,
                ui.scope_id().with(("tab", index)),
                egui::Sense::click(),
            );
            let hovered = response.hovered()
                || ui
                    .ctx()
                    .pointer_hover_pos()
                    .is_some_and(|p| rect.contains(p));
            let visuals = ui.style().interact_selectable(&response, selected);
            if selected || hovered {
                ui.painter()
                    .rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
            }
            let text_rect = rect.shrink2(vec2(icons::BUTTON_SIZE, 0.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(text_rect), |ui| {
                ui.centered_and_justified(|ui| {
                    ui.add(egui::Label::new(title).truncate().selectable(false));
                });
            });
            if selected || hovered {
                let close = ui
                    .interact(
                        close_rect,
                        ui.scope_id().with(("tab-close", index)),
                        egui::Sense::click(),
                    )
                    .on_hover_text(tr("Close Tab"));
                if close.hovered() {
                    ui.painter().rect_filled(
                        close_rect,
                        4.0,
                        ui.visuals().widgets.hovered.weak_bg_fill,
                    );
                }
                icons::icon(ui, "window-close-symbolic", icons::SIZE_SMALL).paint_at(
                    ui,
                    Rect::from_center_size(
                        close_rect.center(),
                        egui::Vec2::splat(icons::SIZE_SMALL),
                    ),
                );
                if close.clicked() {
                    actions.push(Action::CloseTab(index));
                    continue;
                }
            }
            if response.clicked() {
                actions.push(Action::ActivateTab(index));
            }
            if response.middle_clicked() {
                actions.push(Action::CloseTab(index));
            }
            response.context_menu(|ui| {
                if ui.button(tr("Close")).clicked() {
                    actions.push(Action::CloseTab(index));
                }
            });
        }
    }

    /// The canvas overlays of `overlays.ui`: color picker at the top, pen picker at the bottom
    /// and the pens sidebar on the sidebar side.
    fn overlays(&mut self, ctx: &egui::Context, canvas: Rect, actions: &mut Vec<Action>) {
        const MARGIN: f32 = 18.0;
        let Some(pen) = self.engine().map(Engine::current_pen_style_w_override) else {
            return;
        };
        let (can_undo, can_redo) = self.engine().map_or((false, false), |engine| {
            (engine.can_undo(), engine.can_redo())
        });

        if !self.diagram.is_mode_active() {
            let (stroke, fill) = &mut self.colors;
            let picked = overlay(
                ctx,
                "colorpicker",
                canvas,
                Align2::CENTER_TOP,
                canvas.center_top() + vec2(0.0, MARGIN),
                |ui| self.color_picker.show(ui, stroke, fill).changed(),
            );
            if picked {
                self.apply_colors();
            }
            if std::mem::take(&mut self.color_picker.pick_from_canvas) {
                actions.push(Action::PickColor);
            }
        }

        let picker = overlay(
            ctx,
            "penpicker",
            canvas,
            Align2::CENTER_BOTTOM,
            canvas.center_bottom() - vec2(0.0, MARGIN),
            |ui| {
                let mut picked = pen;
                let response = penpicker::pen_picker(ui, &mut picked, can_undo, can_redo);
                (
                    picked,
                    response.undo,
                    response.redo,
                    response.clicked_current,
                )
            },
        );
        if picker.0 != pen || (picker.3 && self.diagram.is_mode_active()) {
            actions.push(Action::SelectPenStyle(picker.0));
        }
        if picker.1 {
            actions.push(Action::Undo);
        }
        if picker.2 {
            actions.push(Action::Redo);
        }

        if !self.diagram.is_mode_active() {
            let (pivot, pos) = match menus::sidebar_side(&self.settings.app_menu) {
                Side::Left => (
                    Align2::LEFT_CENTER,
                    canvas.left_center() + vec2(MARGIN, 0.0),
                ),
                Side::Right => (
                    Align2::RIGHT_CENTER,
                    canvas.right_center() - vec2(MARGIN, 0.0),
                ),
            };
            self.selection_overlays(ctx, canvas, actions);
            let mut pens_config = self.engine_config.read().pens_config.clone();
            let mut edited = overlay(ctx, "penssidebar", canvas, pivot, pos, |ui| {
                let artist_mode = &self.settings.artist_mode;
                self.pens_sidebar
                    .show(ui, pen, &mut pens_config, artist_mode, actions)
            });
            let shown = |id| ctx.memory(|m| m.area_rect(overlay_id(id)));
            if let Some(bar) = shown("penssidebar")
                && penssidebar::has_options(pen, &pens_config)
            {
                // The wet tools have their own measured height. Never reuse it for a single button.
                let (id, initial_height) = if pens_config.brush_config.style.paint()
                    == crate::panels::model::BrushStyle::Watercolor
                {
                    ("penssidebar-wet", 158.0)
                } else {
                    ("penssidebar-options", 48.0)
                };
                let height = shown(id).map_or(initial_height, |rect| rect.height());
                let (pivot, pos) = option_anchor(
                    canvas,
                    bar,
                    height,
                    matches!(menus::sidebar_side(&self.settings.app_menu), Side::Right),
                );
                edited |= overlay(ctx, id, canvas, pivot, pos, |ui| {
                    penssidebar::show_options(ui, &mut pens_config)
                });
            }
            if edited {
                if let rnote_compose::Style::Textured(pencil) = pens_config
                    .brush_config
                    .style_for(crate::panels::model::BrushStyle::Pencil)
                {
                    pens_config.shaper_config.pencil = pencil;
                }
                self.engine_config.write().pens_config = pens_config;
                if pen != PenStyle::Typewriter {
                    self.apply(Engine::reinstall_pen_current_style);
                }
            }
        }
    }

    fn pick_color(&mut self, ctx: &egui::Context, canvas: Rect) {
        let Some(mut pipette) = self.pipette.take() else {
            return;
        };
        let engine = self.engine();
        let picked = pipette.show(ctx, canvas, |pos| {
            let engine = engine?;
            let pos = pos - canvas.min;
            let pos = Vector2::new(pos.x.into(), pos.y.into());
            let doc_pos = engine.camera.transform().inverse().transform_point2(pos);
            engine.ink_color_at(doc_pos).map(to_color32)
        });
        match picked {
            None => self.pipette = Some(pipette),
            Some(Picked::Nothing) => {}
            Some(Picked::Color(color)) => {
                let (stroke, fill) = &mut self.colors;
                self.color_picker.set_color(color, stroke, fill);
                self.apply_colors();
            }
        }
    }

    /// Remembers the pen in use, and goes back to it once converted text, which stays selected, is
    /// deselected.
    fn return_to_drawing_pen(&mut self) {
        let Some(engine) = self.engine() else {
            return;
        };
        let current = engine.current_pen_style_w_override();
        let selected = engine.selection_bounds().is_some();
        if current != PenStyle::Selector {
            self.last_drawing_pen = Some(current);
        }
        match &mut self.return_to_pen {
            Some((_, seen)) if selected => *seen = true,
            Some((pen, true)) => {
                let pen = *pen;
                self.return_to_pen = None;
                self.apply(|engine| {
                    engine.change_pen_style(pen) | engine.change_pen_style_override(None)
                });
            }
            _ => {}
        }
    }

    /// Renders the configured Rnote SVG cursor for stylus input over the canvas.
    fn draw_canvas_cursor(
        &mut self,
        ctx: &egui::Context,
        canvas: Rect,
        canvas_layer: egui::LayerId,
        samples: &[crate::input::StylusSample],
    ) {
        let pointer_gone_or_unfocused = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::PointerGone | egui::Event::WindowFocused(false)
                )
            })
        });
        if pointer_gone_or_unfocused {
            self.last_pointer = None;
        }
        for sample in samples {
            if sample.phase == crate::input::Phase::Cancel {
                self.last_pointer = None;
                continue;
            }
            match sample.tool {
                crate::input::Tool::Pen | crate::input::Tool::Eraser => {
                    self.last_pointer = Some((sample.pos, true));
                }
                // The tail of a pen contact reaches egui as mouse events too; with a real pen
                // around they must not bring the system cursor back for a few frames.
                crate::input::Tool::Mouse => {
                    if !self.input.pen_recently_active() {
                        self.last_pointer = Some((sample.pos, false));
                    }
                }
                crate::input::Tool::Touch => {
                    self.last_pointer = None;
                }
            }
        }
        let Some((pos, true)) = self.last_pointer else {
            return;
        };
        let writing = self.enrollment.writing_area();
        let over = |area: Rect, layer: egui::LayerId| {
            area.contains(pos) && ctx.layer_id_at(pos).is_none_or(|l| l == layer)
        };
        let on_writing = writing.is_some_and(|(area, layer, _)| over(area, layer));
        if !(over(canvas, canvas_layer) || on_writing) {
            return;
        }
        ctx.set_cursor_icon(egui::CursorIcon::None);
        if !on_writing
            && self
                .engine()
                .is_some_and(|e| e.current_pen_style_w_override() == PenStyle::Eraser)
        {
            return;
        }
        let drawing = if on_writing {
            writing.is_some_and(|(_, _, drawing)| drawing)
        } else {
            self.documents[self.active].is_drawing()
        };
        let cursor = if drawing {
            if !self.settings.general.show_drawing_cursor {
                return;
            }
            self.settings.general.drawing_cursor
        } else {
            self.settings.general.regular_cursor
        };
        let invert = self.settings.general.invert_cursor_colors;
        let rect = Rect::from_center_size(pos, vec2(24.0, 24.0));
        egui::Area::new(egui::Id::NULL.with("canvas-cursor"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .fixed_pos(rect.min)
            .show(ctx, |ui| {
                if invert {
                    let size_px = (24.0 * ctx.pixels_per_point()).round().max(1.0) as u32;
                    if let Some(tex) = icons::mask_texture(cursor.name(), size_px) {
                        crate::canvas::paint_inverted(ui, rect, tex);
                    }
                } else {
                    icons::icon(ui, cursor.name(), 24.0).paint_at(ui, rect);
                }
            });
    }

    fn windows(&mut self, ctx: &egui::Context) {
        if let Some((snapshot, link)) = self.workspace.show(ctx, &mut self.documents, self.active) {
            let mut doc = self.new_document(ctx);
            doc.engine_mut().unwrap().load_snapshot(snapshot);
            doc.shared = Some(link);
            self.add_document(doc);
        }
        shortcuts::shortcuts_window(ctx, &mut self.shortcuts_open);
        egui::Window::new(tr("About Rnote"))
            .open(&mut self.about_open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add(icons::icon(ui, theme::logo_icon(ui), 128.0));
                    ui.heading("Rnote");
                    ui.label(env!("CARGO_PKG_VERSION"));
                    ui.label(tr("Sketch and take handwritten notes"));
                    ui.hyperlink(WEBSITE_URL);
                    ui.add_space(8.0);
                    ui.label(tr("An unofficial fork of Rnote by flxzt."));
                    ui.hyperlink_to(tr("Original project"), UPSTREAM_URL);
                });
            });
        if self.clear_doc_dialog {
            match dialogs::clear_doc_dialog(ctx) {
                dialogs::DialogResult::Open => {}
                dialogs::DialogResult::Cancelled => self.clear_doc_dialog = false,
                dialogs::DialogResult::Confirmed(()) => {
                    self.clear_doc_dialog = false;
                    self.apply(Engine::clear);
                }
            }
        }
    }
}

/// The real size zoom assumes the platform's logical 96 dpi per point.
const REFERENCE_DPI: f64 = 96.0;

/// Applies an edited document config to the engine, re-rendering what depends on it.
fn apply_document_config(engine: &mut Engine, config: DocumentConfig) -> WidgetFlags {
    let layout = config.layout;
    let format_changed =
        model::snapshot(&config.format) != model::snapshot(&engine.document.config.format);
    engine.document.config = DocumentConfig {
        layout: engine.document.config.layout,
        ..config
    };
    let mut widget_flags = engine.set_doc_layout(layout);
    if format_changed {
        widget_flags |= engine.doc_resize_to_fit_content();
    }
    widget_flags |= engine.background_rendering_regenerate();
    widget_flags.store_modified = true;
    widget_flags.redraw = true;
    widget_flags
}

pub(crate) fn option_anchor(
    canvas: Rect,
    bar: Rect,
    height: f32,
    right: bool,
) -> (Align2, egui::Pos2) {
    const GAP: f32 = 8.0;
    let room = bar.top() - canvas.top() - height;
    if room >= 2.0 {
        (
            Align2::CENTER_BOTTOM,
            bar.center_top() - vec2(0.0, room.min(GAP)),
        )
    } else if right {
        (Align2::RIGHT_TOP, bar.left_top() - vec2(GAP, 0.0))
    } else {
        (Align2::LEFT_TOP, bar.right_top() + vec2(GAP, 0.0))
    }
}

#[test]
fn brush_options_stay_above_the_centered_bar_when_space_allows() {
    let canvas = Rect::from_min_size(egui::pos2(20., 60.), vec2(540., 520.));
    for right in [true, false] {
        let bar = Rect::from_center_size(
            egui::pos2(if right { 518. } else { 62. }, canvas.center().y),
            vec2(48., 412.),
        );
        assert_eq!(
            option_anchor(canvas, bar, 48., right),
            (Align2::CENTER_BOTTOM, bar.center_top() - vec2(0., 6.))
        );
        let (pivot, pos) = option_anchor(canvas, bar, 140., right);
        let wet = pivot.anchor_size(pos, vec2(48., 140.));
        assert!(!wet.intersects(bar) && canvas.contains_rect(wet));
        assert_eq!(wet.top(), bar.top());
    }
}

fn overlay_id(id: &str) -> egui::Id {
    egui::Id::NULL.with(("overlay", id))
}

/// A floating toolbar (`.overlay_toolbar`) above the canvas, which shields the canvas from input.
fn overlay<R>(
    ctx: &egui::Context,
    id: &str,
    canvas: Rect,
    pivot: Align2,
    pos: egui::Pos2,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Area::new(overlay_id(id))
        .order(egui::Order::Middle)
        .pivot(pivot)
        .fixed_pos(pos)
        .constrain_to(canvas)
        .sense(egui::Sense::click_and_drag())
        .show(ctx, |ui| {
            theme::overlay_toolbar_frame(ui)
                .show(ui, add_contents)
                .inner
        })
        .inner
}

impl eframe::App for RnoteApp {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.input.inject_ui_events(raw_input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        theme::sync(&ctx, self.settings.app_menu.color_scheme);
        let mut actions = shortcuts::consume(&ctx);
        self.update_documents();

        let window_width = ctx.content_rect().width();
        let collapsed = window_width < SIDEBAR_BREAKPOINT;
        let sidebar_pinned = self.settings.sidebar_shown && !collapsed;
        let sidebar_width = Self::sidebar_width(window_width);
        let side = menus::sidebar_side(&self.settings.app_menu);
        let sidebar_frame = egui::Frame::new().fill(theme::palette(ui).sidebar_bg);
        if sidebar_pinned {
            let max_width = (window_width - MainHeader::MIN_WIDTH).clamp(SIDEBAR_MIN_WIDTH, 640.0);
            let panel = match side {
                Side::Left => egui::Panel::left("sidebar"),
                Side::Right => egui::Panel::right("sidebar"),
            };
            panel
                .resizable(true)
                .default_size(sidebar_width)
                .size_range(280.0..=max_width)
                .frame(sidebar_frame)
                .show(ui, |ui| self.sidebar(ui, false, &mut actions));
        }
        egui::Panel::top("main-header")
            .exact_size(theme::HEADERBAR_HEIGHT)
            .frame(theme::headerbar_frame(ui))
            .show_separator_line(true)
            .show(ui, |ui| self.main_header(ui, sidebar_pinned, &mut actions));
        if self.documents.len() > 1 {
            egui::Panel::top("tab-bar")
                .exact_size(theme::TABBAR_HEIGHT)
                .frame(
                    egui::Frame::new()
                        .fill(theme::palette(ui).headerbar_bg)
                        .inner_margin(egui::Margin::symmetric(6, 4)),
                )
                .show_separator_line(true)
                .show(ui, |ui| self.tab_bar(ui, &mut actions));
        }
        self.clipboard.poll(&ctx);
        let samples = self.input.poll(&ctx);
        let pen_recently_active = self.input.pen_recently_active();
        let (canvas, canvas_layer) = egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::palette(ui).canvas_bg))
            .show(ui, |ui| {
                let canvas = ui.available_rect_before_wrap();
                // Before Document::show, which forwards the keys to the current pen.
                // The label editor is a text field too, and has its own style keys.
                if (!shortcuts::text_field_focused(&ctx) || self.diagram.is_editing_label())
                    && let Some(doc) = self.documents[self.active].engine_mut()
                {
                    let flags = self
                        .diagram
                        .handle_edit_keys(&ctx, canvas, doc.engine_mut());
                    if flags.redraw {
                        let history = self.diagram.record_history(&ctx, doc.engine_mut(), &flags);
                        doc.apply(|_| flags | history);
                    }
                }
                // Gate pen/brush ink input whenever Diagram Mode or a diagram drag/edit owns the pointer!
                let diagram_owns_pointer = self.diagram.wants_pointer_input(&ctx, canvas);
                let canvas_samples: &[crate::input::StylusSample] =
                    if diagram_owns_pointer { &[] } else { &samples };
                let response =
                    self.documents[self.active].show(ui, canvas_samples, pen_recently_active);

                // Update local pointer doc coordinates for P2P presence.
                let is_drawing = self.documents[self.active].is_drawing();
                let doc_cursor = ui.ctx().pointer_hover_pos().and_then(|pos| {
                    if !canvas.contains(pos) {
                        return None;
                    }
                    let eng = self.documents[self.active].engine()?.engine();
                    let inv = eng.camera.transform().inverse();
                    let pt = inv.transform_point2(Vector2::new(
                        (pos.x - canvas.min.x) as f64,
                        (pos.y - canvas.min.y) as f64,
                    ));
                    Some([pt.x, pt.y])
                });
                self.collab.update_local_pointer(doc_cursor, is_drawing);

                // Diagram interactive canvas overlay (ports, resize handles, smart guides, inline text).
                if let Some(doc) = self.documents[self.active].engine_mut() {
                    self.diagram.sync_overlay_from_engine(doc.engine(), canvas);
                    let diag_flags =
                        self.diagram
                            .handle_canvas_pointer(ui, canvas, doc.engine_mut());
                    let history = self
                        .diagram
                        .record_history(&ctx, doc.engine_mut(), &diag_flags);
                    if diag_flags.redraw || diag_flags.store_modified {
                        doc.apply(|_| diag_flags | history);
                    } else {
                        doc.apply(|_| history);
                    }
                }
                if self.diagram.is_mode_active()
                    || self.diagram.ui.inspector.has_node_selection
                    || self.diagram.ui.inspector.has_connector_selection
                    || self.diagram.overlay.inline_edit.is_some()
                {
                    crate::panels::diagram::draw_diagram_canvas_overlay(
                        ui,
                        canvas,
                        &mut self.diagram.overlay,
                        &mut self.pending_diagram_actions,
                    );
                }

                // P2P Remote Presence overlay (cursors, remote selections, viewports, off-screen locators).
                let presence_actions = if let Some(doc) = self.documents[self.active].engine() {
                    self.collab.draw_presence_overlay(ui, canvas, doc.engine())
                } else {
                    Vec::new()
                };
                if !presence_actions.is_empty() {
                    let mut flags = WidgetFlags::default();
                    if let Some(doc) = self.documents[self.active].engine_mut() {
                        flags |= self.collab.handle_actions(
                            &ctx,
                            presence_actions,
                            Some(doc.engine_mut()),
                        );
                        if flags.redraw || flags.store_modified {
                            doc.apply(|_| flags);
                        }
                    }
                }

                ui.scope_builder(egui::UiBuilder::new().max_rect(canvas), |ui| {
                    self.progress.show(ui);
                });
                (canvas, response.layer_id)
            })
            .inner;

        // Floating Lucidchart Diagram Inspector & Shape Library (hidden in Focus Mode).
        if !self.focus_mode && self.diagram.is_mode_active() {
            crate::panels::diagram::draw_floating_shape_library(
                &ctx,
                canvas,
                &mut self.diagram.ui,
                &mut self.pending_diagram_actions,
            );
        }

        // Keep the floating style bar visible while adding/editing text on a link or shape.
        if !self.focus_mode {
            crate::panels::diagram::draw_diagram_inspector(
                &ctx,
                &mut self.diagram.ui,
                &mut self.pending_diagram_actions,
            );
        }

        if !self.focus_mode
            && (self.diagram.is_mode_active()
                || self.diagram.ui.inspector.has_node_selection
                || self.diagram.ui.inspector.has_connector_selection)
            && let Some(doc) = self.documents[self.active].engine_mut()
            && let Some(shown) = self.diagram.selected_text_style(doc.engine_mut())
        {
            let (pivot, pos) = match menus::sidebar_side(&self.settings.app_menu) {
                Side::Left => (
                    Align2::LEFT_CENTER,
                    // Right of the shape library.
                    canvas.left_center() + vec2(264.0, 0.0),
                ),
                Side::Right => (
                    Align2::RIGHT_CENTER,
                    canvas.right_center() - vec2(12.0, 0.0),
                ),
            };
            let mut edited = shown.clone();
            let emoji = overlay(
                &ctx,
                crate::panels::diagram::TEXT_BAR_ID,
                canvas,
                pivot,
                pos,
                |ui| crate::panels::penssidebar::shape_text_bar(ui, &mut edited),
            );
            let flags = self
                .diagram
                .apply_text_style(doc.engine_mut(), &shown, &edited);
            if let Some(emoji) = emoji {
                self.diagram.insert_into_label(emoji);
                self.pending_diagram_actions
                    .extend(self.diagram.take_label_change());
            }
            if flags.redraw {
                let history = self.diagram.record_history(&ctx, doc.engine_mut(), &flags);
                doc.apply(|_| flags | history);
            }
        }

        // Execute queued diagram actions on the active engine.
        if !self.pending_diagram_actions.is_empty() {
            let diag_actions = std::mem::take(&mut self.pending_diagram_actions);
            if let Some(doc) = self.documents[self.active].engine_mut() {
                let flags = self
                    .diagram
                    .handle_actions(diag_actions, canvas, doc.engine_mut());
                let flags = self.diagram.record_history(&ctx, doc.engine_mut(), &flags) | flags;
                if flags.redraw || flags.store_modified {
                    doc.apply(|_| flags);
                }
            }
        }

        // P2P Collaboration Share / Join Modal & per-frame sync tick.
        let collab_actions = crate::panels::collab::draw_collab_dialog(&ctx, &mut self.collab.ui);
        if let Some(doc) = self.documents[self.active].engine_mut() {
            let mut flags = WidgetFlags::default();
            if !collab_actions.is_empty() {
                flags |= self
                    .collab
                    .handle_actions(&ctx, collab_actions, Some(doc.engine_mut()));
            }
            flags |= self.collab.tick(doc.engine_mut());
            if flags.redraw || flags.store_modified {
                doc.apply(|_| flags);
            }
            if self.collab.is_active() {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }
        self.draw_canvas_cursor(&ctx, canvas, canvas_layer, &samples);
        self.return_to_drawing_pen();
        self.enrollment.show(
            &ctx,
            &mut self.recognition,
            &self.settings.text,
            &samples,
            self.input.pen_recently_active(),
        );
        if !self.focus_mode {
            self.overlays(&ctx, canvas, &mut actions);
        }
        if self.settings.sidebar_shown && collapsed {
            let window = ctx.content_rect();
            let (pivot, pos) = match side {
                Side::Left => (Align2::LEFT_TOP, window.left_top()),
                Side::Right => (Align2::RIGHT_TOP, window.right_top()),
            };
            let area = egui::Area::new(egui::Id::NULL.with("sidebar-overlay"))
                .order(egui::Order::Foreground)
                .pivot(pivot)
                .fixed_pos(pos)
                .sense(egui::Sense::click_and_drag())
                .show(&ctx, |ui| {
                    ui.set_min_size(vec2(sidebar_width, window.height()));
                    ui.set_max_size(vec2(sidebar_width, window.height()));
                    sidebar_frame
                        .shadow(ui.visuals().window_shadow)
                        .show(ui, |ui| self.sidebar(ui, true, &mut actions));
                });
            let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
                && ctx
                    .pointer_interact_pos()
                    .is_some_and(|pos| !area.response.rect.contains(pos))
                && !egui::Popup::is_any_open(&ctx);
            if clicked_outside {
                self.settings.sidebar_shown = false;
            }
        }
        self.pick_color(&ctx, canvas);
        self.toasts.show(&ctx, &mut actions);
        self.windows(&ctx);

        self.io.autosave_interval =
            self.settings.general.autosave.then(|| {
                Duration::from_secs(u64::from(self.settings.general.autosave_interval_secs))
            });
        self.io.respect_borders = self.settings.canvas_menu.respect_borders;
        self.io.workspace_dir = Some(self.workspaces.selected().dir.clone());
        self.documents[self.active].set_touch_drawing(self.settings.canvas_menu.touch_drawing);

        for action in actions {
            self.perform(&ctx, action);
        }
        let effects = {
            let (io, mut window) = self.window();
            io.update(&mut window)
        };
        for effect in effects {
            self.apply_io(&ctx, effect);
        }
        if let Some(screenshot) = &mut self.screenshot {
            screenshot.tick(&ctx);
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        store(storage, SETTINGS_KEY, &self.settings);
        store(storage, HANDWRITING_KEY, &self.enrollment.handwriting);
        store(storage, ENGINE_CONFIG_KEY, &*self.engine_config.read());
        store(storage, "pen-width-presets", &self.pens_sidebar);
        store(
            storage,
            WORKSPACES_KEY,
            &(self.workspaces.entries(), self.workspaces.selected_index()),
        );
        store(storage, COLOR_SETTERS_KEY, &self.color_picker.setters);
        store(storage, "collab-host-pin", &self.collab.ui.host_pin);
        store(
            storage,
            COLLAB_PROFILE_KEY,
            &(&self.collab.ui.display_name, self.collab.ui.color),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_width_follows_gtk_split_view() {
        assert_eq!(RnoteApp::sidebar_width(1000.0), 340.0);
        assert!((RnoteApp::sidebar_width(1700.0) - 510.0).abs() < 1e-3);
        assert_eq!(RnoteApp::sidebar_width(3000.0), 550.0);
        assert_eq!(RnoteApp::sidebar_width(300.0), 300.0);
    }

    #[test]
    fn settings_roundtrip() {
        let mut settings = Settings::default();
        settings.app_menu.sidebar_right_side = true;
        settings.sidebar_page = SidebarPage::Settings;
        let json = serde_json::to_string(&settings).unwrap();
        let restored: Settings = serde_json::from_str(&json).unwrap();
        assert!(restored.app_menu.sidebar_right_side);
        assert_eq!(restored.sidebar_page, SidebarPage::Settings);
        let mut original = EngineConfig::default();
        original.snap_positions = true;
        original.pens_config.brush_config.solid_options.stroke_width = 3.1;
        let mut sidebar = PensSidebar::default();
        sidebar.brush_width.presets[0] = 3.1;
        let restored: PensSidebar =
            serde_json::from_str(&serde_json::to_string(&sidebar).unwrap()).unwrap();
        assert_eq!(restored.brush_width.presets[0], 3.1);
        let config: EngineConfig =
            serde_json::from_str(&serde_json::to_string(&original).unwrap()).unwrap();
        assert_eq!(config.snap_positions, original.snap_positions);
        assert_eq!(
            config.pens_config.brush_config.solid_options.stroke_width,
            3.1
        );
        assert_eq!(
            config.pens_config.brush_config.style,
            original.pens_config.brush_config.style
        );
    }
}
