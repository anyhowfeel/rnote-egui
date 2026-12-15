//! Document I/O like the GTK app: opening and importing files, saving, autosaving drafts,
//! exporting, watching opened files for outside changes and asking before unsaved changes are
//! lost. File work runs on background threads, [`Io::update`] integrates the results.

use crate::document::{Document, DocumentId};
use crate::engine_document::{EngineDocument, Import};
use crate::job::{Job, spawn};
use crate::panels::actions::Action;
use crate::panels::dialogs::{
    self, BulkChoice, DialogResult, DocumentChoice, ExportDocDialog, ExportDocPagesDialog,
    ExportSelectionDialog, ImportPdfDialog, UnsavedChoice,
};
use crate::panels::overlays::{Progress, TEXT_TOAST_TIMEOUT_DEFAULT, ToastId, Toasts};
use crate::widgets::i18n::tr;
use anyhow::Context as _;
use eframe::egui;
use futures::executor::block_on;
use hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use notify_debouncer_full::notify::event::{ModifyKind, RenameMode};
use notify_debouncer_full::notify::{EventKind, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, DebouncedEvent, Debouncer, RecommendedCache};
use rnote_engine::engine::EngineSnapshot;
use rnote_engine::engine::export::DocExportFormat;
use rnote_engine::engine::import::XoppImportPrefs;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime};

/// Largest file read into memory for opening or importing.
const MAX_INPUT_FILE_SIZE: u64 = 1024 * 1024 * 1024;

fn read_capped(path: &Path) -> anyhow::Result<Vec<u8>> {
    let size = std::fs::metadata(path)
        .with_context(|| format!("reading {}", path.display()))?
        .len();
    anyhow::ensure!(
        size <= MAX_INPUT_FILE_SIZE,
        "{} is too large to open",
        path.display()
    );
    std::fs::read(path).with_context(|| format!("reading {}", path.display()))
}

fn read_file(ctx: &egui::Context, path: PathBuf) -> Job<Vec<u8>> {
    spawn(ctx, move || read_capped(&path))
}

pub fn load_rnote(ctx: &egui::Context, path: PathBuf) -> Job<EngineSnapshot> {
    spawn(ctx, move || {
        let bytes = read_capped(&path)?;
        block_on(EngineSnapshot::load_from_rnote_bytes(bytes))
    })
}

fn load_xopp(ctx: &egui::Context, path: PathBuf, prefs: XoppImportPrefs) -> Job<EngineSnapshot> {
    spawn(ctx, move || {
        let bytes = read_capped(&path)?;
        block_on(EngineSnapshot::load_from_xopp_bytes(bytes, prefs))
    })
}

/// The page count, `None` when the password is missing or wrong.
fn pdf_page_count(bytes: Arc<Vec<u8>>, password: Option<&str>) -> anyhow::Result<Option<usize>> {
    match Pdf::new_with_password(bytes, password.unwrap_or_default()) {
        Ok(pdf) => Ok(Some(pdf.pages().len())),
        Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected)) => Ok(None),
        Err(err) => Err(anyhow::anyhow!("loading the pdf failed: {err:?}")),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    Rnote,
    VectorImage,
    BitmapImage,
    Xopp,
    Pdf,
    Text,
    Folder,
    Unsupported,
}

impl FileType {
    const IMPORT_EXTENSIONS: &[&str] = &["pdf", "xopp", "svg", "png", "jpg", "jpeg", "txt"];

    pub fn of(path: &Path) -> Self {
        if path.is_dir() {
            return Self::Folder;
        }
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match extension.as_str() {
            "rnote" => Self::Rnote,
            "svg" => Self::VectorImage,
            "png" | "jpg" | "jpeg" => Self::BitmapImage,
            "xopp" => Self::Xopp,
            "pdf" => Self::Pdf,
            "txt" => Self::Text,
            _ => Self::Unsupported,
        }
    }
}

/// Where autosave keeps documents that have no file yet, like the GTK app's cache directory.
fn drafts_dir() -> Option<PathBuf> {
    let env_dir = |var| std::env::var_os(var).map(PathBuf::from);
    let cache = if cfg!(windows) {
        env_dir("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        env_dir("HOME").map(|home| home.join("Library").join("Caches"))
    } else {
        env_dir("XDG_CACHE_HOME").or_else(|| env_dir("HOME").map(|home| home.join(".cache")))
    }?;
    Some(cache.join("rnote").join("drafts"))
}

fn find_drafts() -> Vec<PathBuf> {
    let Some(entries) = drafts_dir().and_then(|dir| std::fs::read_dir(dir).ok()) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| FileType::of(path) == FileType::Rnote)
        .collect()
}

fn remove_draft(path: &Path) {
    if let Err(err) = std::fs::remove_file(path)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::error!("removing draft {} failed: {err}", path.display());
    }
}

fn discard_draft(engine: &EngineDocument) {
    if let Some(dir) = drafts_dir() {
        remove_draft(&dir.join(engine.draft_file_name()));
    }
}

fn modified_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// Pick an `.rnote` file to open.
    Open,
    /// Pick any supported file to open or import.
    Import,
    /// Open or import a file, e.g. dropped onto the window.
    OpenPath(PathBuf),
    Save,
    SaveAs,
    ExportDoc,
    ExportDocPages,
    ExportSelection,
    /// Opens the document as Pdf in the default viewer, which prints it.
    Print,
    Reload(DocumentId),
    ShowInFileManager(PathBuf),
    /// Close the tab at the index, asking about unsaved changes.
    CloseTab(usize),
}

/// Changes to the tabs for the application to apply.
pub enum Effect {
    AddTab(Document),
    Activate(DocumentId),
    CloseTab(DocumentId),
    SelectWorkspaceDir(PathBuf),
}

/// The window state I/O works on.
pub struct Window<'a> {
    pub documents: &'a mut [Document],
    pub active: usize,
    pub toasts: &'a mut Toasts,
    pub progress: &'a mut Progress,
}

impl Window<'_> {
    fn document(&mut self, id: DocumentId) -> Option<&mut Document> {
        self.documents.iter_mut().find(|d| d.id() == id)
    }

    fn engine(&mut self, id: DocumentId) -> Option<&mut EngineDocument> {
        self.document(id)?.engine_mut()
    }

    fn active_id(&self) -> Option<DocumentId> {
        let document = self.documents.get(self.active)?;
        document.engine().map(|_| document.id())
    }
}

type Done = Box<dyn FnOnce(&mut Io, &mut Window<'_>) -> anyhow::Result<()>>;

struct Task {
    poll: Box<dyn FnMut() -> Option<Done>>,
    /// The toast shown when the task fails, failures are only logged without.
    failure: Option<String>,
    /// The document saved by the task.
    saves: Option<DocumentId>,
    /// Background saves show no progress.
    quiet: bool,
}

impl Task {
    fn new<T: 'static>(
        failure: &str,
        job: Job<T>,
        done: impl FnOnce(&mut Io, &mut Window<'_>, T) -> anyhow::Result<()> + 'static,
    ) -> Self {
        let mut done = Some(done);
        Self {
            poll: Box::new(move || {
                let result = job.poll()?;
                let done = done.take()?;
                Some(Box::new(move |io: &mut Io, window: &mut Window<'_>| {
                    done(io, window, result?)
                }))
            }),
            failure: Some(tr(failure)),
            saves: None,
            quiet: false,
        }
    }

    fn saving(mut self, id: DocumentId) -> Self {
        self.saves = Some(id);
        self
    }

    fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AfterSave {
    Nothing,
    CloseTab,
    CloseWindow,
}

enum Dialog {
    CloseTab(DocumentId),
    CloseWindow {
        ids: Vec<DocumentId>,
        choices: Vec<DocumentChoice>,
    },
    RecoverDrafts(Vec<DocumentChoice>),
    ImportXopp {
        path: PathBuf,
        prefs: XoppImportPrefs,
    },
    PdfPassword {
        pdf: PdfFile,
        password: String,
    },
    ImportPdf {
        pdf: PdfFile,
        password: Option<String>,
        dialog: ImportPdfDialog,
    },
    ExportDoc(DocumentId, ExportDocDialog),
    ExportDocPages(DocumentId, ExportDocPagesDialog),
    ExportSelection(DocumentId, ExportSelectionDialog),
}

/// A Pdf being imported into a document.
#[derive(Clone)]
struct PdfFile {
    doc: DocumentId,
    path: PathBuf,
    bytes: Arc<Vec<u8>>,
}

impl PdfFile {
    fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

struct FileWatch {
    path: PathBuf,
    /// The modification time last seen, changes to others are made outside the app.
    known: Option<SystemTime>,
    _debouncer: Debouncer<RecommendedWatcher, RecommendedCache>,
}

pub struct Io {
    ctx: egui::Context,
    /// `None` disables autosave.
    pub autosave_interval: Option<Duration>,
    pub respect_borders: bool,
    /// Where the open and import file dialogs start.
    pub workspace_dir: Option<PathBuf>,
    tasks: Vec<Task>,
    dialog: Option<Dialog>,
    effects: Vec<Effect>,
    last_autosave: Instant,
    last_export_dir: Option<PathBuf>,
    watches: HashMap<DocumentId, FileWatch>,
    file_events: (
        mpsc::Sender<(DocumentId, DebouncedEvent)>,
        mpsc::Receiver<(DocumentId, DebouncedEvent)>,
    ),
    modified_toast: Option<ToastId>,
    /// Documents that are saved before the window closes.
    closing: HashSet<DocumentId>,
    close_confirmed: bool,
    /// Private folders holding documents sent to the printer; removed when `Io` is dropped.
    print_dirs: Vec<tempfile::TempDir>,
}

impl Io {
    const AUTOSAVE_INTERVAL_DEFAULT: Duration = Duration::from_secs(120);
    const FILE_EVENTS_DEBOUNCE: Duration = Duration::from_millis(500);

    /// Offers to recover drafts left behind by a previous session.
    pub fn new(ctx: &egui::Context) -> Self {
        let drafts = find_drafts()
            .into_iter()
            .map(|path| DocumentChoice {
                title: path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: Some(path),
                selected: true,
            })
            .collect::<Vec<_>>();
        Self {
            ctx: ctx.clone(),
            autosave_interval: Some(Self::AUTOSAVE_INTERVAL_DEFAULT),
            respect_borders: false,
            workspace_dir: None,
            tasks: Vec::new(),
            dialog: (!drafts.is_empty()).then_some(Dialog::RecoverDrafts(drafts)),
            effects: Vec::new(),
            last_autosave: Instant::now(),
            last_export_dir: None,
            watches: HashMap::new(),
            file_events: mpsc::channel(),
            modified_toast: None,
            closing: HashSet::new(),
            close_confirmed: false,
            print_dirs: Vec::new(),
        }
    }

    /// The action a panel or toast emitted, if it is an I/O request.
    pub fn request_for(action: &Action, active: usize) -> Option<Request> {
        Some(match action {
            Action::OpenDoc => Request::Open,
            Action::ImportFile => Request::Import,
            Action::OpenFile(path) => Request::OpenPath(path.clone()),
            Action::SaveDoc => Request::Save,
            Action::SaveDocAs => Request::SaveAs,
            Action::ExportDoc => Request::ExportDoc,
            Action::ExportDocPages => Request::ExportDocPages,
            Action::ExportSelection => Request::ExportSelection,
            Action::PrintDoc => Request::Print,
            Action::ReloadDoc(id) => Request::Reload(*id),
            Action::ShowInFileManager(path) => Request::ShowInFileManager(path.clone()),
            Action::CloseActiveTab => Request::CloseTab(active),
            _ => return None,
        })
    }

    pub fn request(&mut self, request: Request, window: &mut Window<'_>) {
        let active = window.active;
        match request {
            Request::Open => {
                if let Some(path) = self
                    .file_dialog(&tr("Open File"))
                    .add_filter(tr(".rnote"), &["rnote"])
                    .pick_file()
                {
                    self.open_path(path, window);
                }
            }
            Request::Import => {
                if let Some(path) = self
                    .file_dialog(&tr("Import File"))
                    .add_filter(
                        tr("Jpg, Pdf, Png, Svg, Xopp, Txt"),
                        FileType::IMPORT_EXTENSIONS,
                    )
                    .pick_file()
                {
                    self.open_path(path, window);
                }
            }
            Request::OpenPath(path) => self.open_path(path, window),
            Request::Save => self.save_tab(active, AfterSave::Nothing, window),
            Request::SaveAs => self.save_tab_as(active, AfterSave::Nothing, window),
            Request::ExportDoc => self.open_export_dialog(active, window, |engine, directory| {
                let prefs = engine.config().read().export_prefs.doc_export_prefs;
                let dialog = ExportDocDialog {
                    directory,
                    path: None,
                    prefs,
                };
                |id| Dialog::ExportDoc(id, dialog)
            }),
            Request::ExportDocPages => {
                let stem = window.documents.get(active).map(Document::name);
                self.open_export_dialog(active, window, |engine, dir| {
                    let prefs = engine.config().read().export_prefs.doc_pages_export_prefs;
                    let dialog = ExportDocPagesDialog {
                        dir,
                        stem: stem.unwrap_or_default(),
                        prefs,
                    };
                    |id| Dialog::ExportDocPages(id, dialog)
                })
            }
            Request::ExportSelection => {
                let has_selection = window
                    .documents
                    .get(active)
                    .and_then(Document::engine)
                    .is_some_and(EngineDocument::has_selection);
                if !has_selection {
                    window
                        .toasts
                        .dispatch_error(&tr("Exporting selection failed, nothing selected"));
                    return;
                }
                self.open_export_dialog(active, window, |engine, directory| {
                    let prefs = engine.config().read().export_prefs.selection_export_prefs;
                    let dialog = ExportSelectionDialog {
                        directory,
                        path: None,
                        prefs,
                    };
                    |id| Dialog::ExportSelection(id, dialog)
                })
            }
            Request::Print => self.print(active, window),
            Request::Reload(id) => self.reload(id, window),
            Request::ShowInFileManager(path) => {
                if let Err(err) = open::that_detached(&path) {
                    tracing::error!("showing {} failed: {err}", path.display());
                    window
                        .toasts
                        .dispatch_error(&tr("Failed to view the file in the file manager"));
                }
            }
            Request::CloseTab(index) => self.close_tab_request(index, window),
        }
    }

    /// Integrates finished background work, shows the dialogs, autosaves, handles file changes,
    /// dropped files and window close requests. Call once per frame.
    pub fn update(&mut self, window: &mut Window<'_>) -> Vec<Effect> {
        self.poll_tasks(window);
        self.sync_watches(window);
        while let Ok((id, event)) = self.file_events.1.try_recv() {
            self.file_event(id, &event, window);
        }
        self.autosave(window);
        self.show_dialog(window);
        let dropped = self.ctx.input(|input| {
            input
                .raw
                .dropped_files
                .iter()
                .map(|file| file.path().to_owned())
                .collect::<Vec<_>>()
        });
        for path in dropped {
            self.open_path(path, window);
        }
        self.handle_close_request(window);
        std::mem::take(&mut self.effects)
    }

    fn file_dialog(&self, title: &str) -> rfd::FileDialog {
        let dialog = rfd::FileDialog::new().set_title(title);
        match &self.workspace_dir {
            Some(dir) => dialog.set_directory(dir),
            None => dialog,
        }
    }

    fn push(&mut self, task: Task) {
        self.tasks.push(task);
    }

    fn poll_tasks(&mut self, window: &mut Window<'_>) {
        let mut failed = false;
        let mut finished = false;
        for mut task in std::mem::take(&mut self.tasks) {
            let Some(done) = (task.poll)() else {
                self.tasks.push(task);
                continue;
            };
            finished |= !task.quiet;
            if let Err(err) = done(self, window) {
                tracing::error!(
                    "{}: {err:?}",
                    task.failure.as_deref().unwrap_or("I/O failed")
                );
                if let Some(failure) = &task.failure {
                    if failure == "Importing file failed" {
                        let reason: String = err.to_string().chars().take(180).collect();
                        window
                            .toasts
                            .dispatch_error(&format!("{failure} — {reason}"));
                    } else {
                        window.toasts.dispatch_error(failure);
                    }
                    failed = true;
                }
            }
        }
        let busy = self.tasks.iter().any(|task| !task.quiet);
        if busy {
            if *window.progress != Progress::Pulsing {
                window.progress.start_pulsing();
            }
        } else if failed {
            window.progress.abort();
        } else if finished {
            window.progress.finish();
        }
        let saving_for_close = self
            .tasks
            .iter()
            .any(|task| task.saves.is_some_and(|id| self.closing.contains(&id)));
        if !self.closing.is_empty() && !saving_for_close {
            self.closing.clear();
        }
    }

    fn saving(&self, id: DocumentId) -> bool {
        self.tasks.iter().any(|task| task.saves == Some(id))
    }

    fn open_path(&mut self, path: PathBuf, window: &mut Window<'_>) {
        let file_type = FileType::of(&path);
        match file_type {
            FileType::Rnote => {
                let opened = window
                    .documents
                    .iter()
                    .find(|d| d.path.as_deref().is_some_and(|p| same_file(p, &path)));
                match opened {
                    Some(document) => self.effects.push(Effect::Activate(document.id())),
                    None => {
                        let job = load_rnote(&self.ctx, path.clone());
                        self.push(Task::new(
                            "Opening file failed",
                            job,
                            |io, window, snapshot| {
                                io.show_opened(window, Some(path), snapshot, false);
                                Ok(())
                            },
                        ));
                    }
                }
            }
            FileType::Xopp => {
                let prefs = window
                    .active_id()
                    .and_then(|id| window.engine(id))
                    .map(|engine| engine.config().read().import_prefs.xopp_import_prefs)
                    .unwrap_or_default();
                self.dialog = Some(Dialog::ImportXopp { path, prefs });
            }
            FileType::VectorImage | FileType::BitmapImage | FileType::Pdf | FileType::Text => {
                let Some(doc) = window.active_id() else {
                    return;
                };
                let job = read_file(&self.ctx, path.clone());
                self.push(Task::new(
                    "Opening file failed",
                    job,
                    move |io, window, bytes| io.import_bytes(doc, path, file_type, bytes, window),
                ));
            }
            FileType::Folder => self.effects.push(Effect::SelectWorkspaceDir(path)),
            FileType::Unsupported => {
                tracing::warn!("opening unsupported file {}", path.display());
                window.toasts.dispatch_error(&tr("Opening file failed"));
            }
        }
    }

    /// Loads the opened content into the active tab when it was never touched, else into a new tab.
    fn show_opened(
        &mut self,
        window: &mut Window<'_>,
        path: Option<PathBuf>,
        snapshot: EngineSnapshot,
        unsaved_changes: bool,
    ) {
        let reusable = window
            .documents
            .get_mut(window.active)
            .filter(|d| d.path.is_none() && d.engine().is_some_and(EngineDocument::is_pristine));
        if let Some(document) = reusable
            && let Some(engine) = document.engine_mut()
        {
            engine.load_snapshot(snapshot);
            engine.unsaved_changes = unsaved_changes;
            document.path = path;
            return;
        }
        let mut engine = EngineDocument::from_snapshot(&self.ctx, snapshot);
        engine.unsaved_changes = unsaved_changes;
        self.effects
            .push(Effect::AddTab(Document::from_engine(path, engine)));
    }

    fn import_bytes(
        &mut self,
        doc: DocumentId,
        path: PathBuf,
        file_type: FileType,
        bytes: Vec<u8>,
        window: &mut Window<'_>,
    ) -> anyhow::Result<()> {
        let Some(engine) = window.engine(doc) else {
            return Ok(());
        };
        let import = match file_type {
            FileType::VectorImage => Import::VectorImage(bytes),
            FileType::BitmapImage => Import::BitmapImage(bytes),
            FileType::Text => {
                engine.insert_text(String::from_utf8(bytes)?);
                return Ok(());
            }
            _ => {
                self.inspect_pdf(
                    PdfFile {
                        doc,
                        path,
                        bytes: Arc::new(bytes),
                    },
                    None,
                );
                return Ok(());
            }
        };
        let job = engine.generate_import(import, self.respect_borders);
        self.push(Self::insert_imported(doc, job));
        Ok(())
    }

    fn insert_imported(doc: DocumentId, job: Job<crate::engine_document::ImportedStrokes>) -> Task {
        Task::new("Importing file failed", job, move |_, window, imported| {
            if let Some(engine) = window.engine(doc) {
                engine.insert_imported(imported);
            }
            Ok(())
        })
    }

    fn inspect_pdf(&mut self, pdf: PdfFile, password: Option<String>) {
        let job = {
            let bytes = Arc::clone(&pdf.bytes);
            let password = password.clone();
            spawn(&self.ctx, move || {
                pdf_page_count(bytes, password.as_deref())
            })
        };
        self.push(Task::new(
            "Opening file failed",
            job,
            move |io, window, pages| {
                io.dialog = Some(match pages {
                    None => Dialog::PdfPassword {
                        pdf,
                        password: String::new(),
                    },
                    Some(page_count) => {
                        let Some(engine) = window.engine(pdf.doc) else {
                            return Ok(());
                        };
                        let prefs = engine.config().read().import_prefs.pdf_import_prefs;
                        Dialog::ImportPdf {
                            pdf,
                            password,
                            dialog: ImportPdfDialog::new(page_count, prefs),
                        }
                    }
                });
                Ok(())
            },
        ));
    }

    fn reload(&mut self, id: DocumentId, window: &mut Window<'_>) {
        let Some(path) = window.document(id).and_then(|d| d.path.clone()) else {
            return;
        };
        let job = load_rnote(&self.ctx, path);
        self.push(Task::new(
            "Reloading .rnote file from disk failed",
            job,
            move |io, window, snapshot| {
                if let Some(document) = window.document(id)
                    && let Some(engine) = document.engine_mut()
                {
                    engine.load_snapshot(snapshot);
                    if let Some(watch) = io.watches.get_mut(&id) {
                        watch.known = modified_time(&watch.path);
                    }
                }
                Ok(())
            },
        ));
    }

    fn save_tab(&mut self, index: usize, then: AfterSave, window: &mut Window<'_>) {
        let Some(document) = window.documents.get(index) else {
            return;
        };
        match document.path.clone() {
            Some(path) => self.save(document, path, then),
            None => self.save_tab_as(index, then, window),
        }
    }

    fn save_tab_as(&mut self, index: usize, then: AfterSave, window: &mut Window<'_>) {
        let Some(document) = window.documents.get(index) else {
            return;
        };
        if document.engine().is_none() {
            return;
        }
        let dialog = rfd::FileDialog::new()
            .set_title(tr("Save Document As"))
            .add_filter(tr(".rnote"), &["rnote"])
            .set_file_name(format!("{}.rnote", document.name()));
        let dialog = match document
            .path
            .as_deref()
            .and_then(Path::parent)
            .or(self.workspace_dir.as_deref())
        {
            Some(dir) => dialog.set_directory(dir),
            None => dialog,
        };
        if let Some(path) = dialog.save_file() {
            let path = match path.extension() {
                Some(_) => path,
                None => path.with_extension("rnote"),
            };
            self.save(document, path, then);
        }
    }

    fn save(&mut self, document: &Document, path: PathBuf, then: AfterSave) {
        let Some(engine) = document.engine() else {
            return;
        };
        let id = document.id();
        if then == AfterSave::CloseWindow {
            self.closing.insert(id);
        }
        let job = engine.save(path.clone());
        let task = Task::new(
            "Saving document failed",
            job,
            move |io, window, revision| {
                if let Some(document) = window.document(id)
                    && let Some(engine) = document.engine_mut()
                {
                    engine.mark_saved(revision);
                    discard_draft(engine);
                    document.path = Some(path.clone());
                }
                if let Some(watch) = io.watches.get_mut(&id)
                    && watch.path == path
                {
                    watch.known = modified_time(&path);
                }
                match then {
                    AfterSave::Nothing => window.toasts.dispatch_text(
                        &tr("Saved document successfully"),
                        TEXT_TOAST_TIMEOUT_DEFAULT,
                    ),
                    AfterSave::CloseTab => {
                        io.effects.push(Effect::CloseTab(id));
                        return Ok(());
                    }
                    AfterSave::CloseWindow => {
                        io.closing.remove(&id);
                        if io.closing.is_empty() {
                            io.close_window(window);
                        }
                        return Ok(());
                    }
                };
                Ok(())
            },
        );
        self.push(task.saving(id));
    }

    /// Saves documents with unsaved changes to their file, or as draft when they have none.
    fn autosave(&mut self, window: &mut Window<'_>) {
        let Some(interval) = self.autosave_interval else {
            return;
        };
        let elapsed = self.last_autosave.elapsed();
        if elapsed < interval {
            self.ctx.request_repaint_after(interval - elapsed);
            return;
        }
        self.last_autosave = Instant::now();
        for document in window.documents.iter() {
            let id = document.id();
            let Some(engine) = document.engine() else {
                continue;
            };
            if !engine.unsaved_changes || self.saving(id) {
                continue;
            }
            let (path, draft) = match (&document.path, drafts_dir()) {
                (Some(path), _) => (path.clone(), false),
                (None, Some(dir)) => {
                    if let Err(err) = std::fs::create_dir_all(&dir) {
                        tracing::error!("creating drafts directory failed: {err}");
                        continue;
                    }
                    (dir.join(engine.draft_file_name()), true)
                }
                (None, None) => continue,
            };
            let job = engine.save(path.clone());
            let task = Task::new(
                "Saving document failed",
                job,
                move |io, window, revision| {
                    if !draft && let Some(engine) = window.engine(id) {
                        engine.mark_saved(revision);
                        if let Some(watch) = io.watches.get_mut(&id) {
                            watch.known = modified_time(&path);
                        }
                    }
                    Ok(())
                },
            );
            let task = task.saving(id).quiet();
            self.push(if draft {
                Task {
                    failure: None,
                    ..task
                }
            } else {
                task
            });
        }
    }

    fn open_export_dialog<D: FnOnce(DocumentId) -> Dialog>(
        &mut self,
        index: usize,
        window: &mut Window<'_>,
        dialog: impl FnOnce(&EngineDocument, Option<PathBuf>) -> D,
    ) {
        let Some(document) = window.documents.get(index) else {
            return;
        };
        let Some(engine) = document.engine() else {
            return;
        };
        let directory = self.last_export_dir.clone().or_else(|| {
            document
                .path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_owned)
                .or_else(|| self.workspace_dir.clone())
        });
        self.dialog = Some(dialog(engine, directory)(document.id()));
    }

    fn export(&mut self, job: Job<()>, path: PathBuf, failure: &str, success: &str) {
        let folder = if path.is_dir() {
            path
        } else {
            path.parent().map(Path::to_owned).unwrap_or_default()
        };
        let success = tr(success);
        self.push(Task::new(failure, job, move |io, window, ()| {
            window.toasts.dispatch_with_button(
                &success,
                &tr("View in file manager"),
                Action::ShowInFileManager(folder.clone()),
                TEXT_TOAST_TIMEOUT_DEFAULT,
            );
            io.last_export_dir = Some(folder);
            Ok(())
        }));
    }

    fn print(&mut self, index: usize, window: &mut Window<'_>) {
        let Some(document) = window.documents.get(index) else {
            return;
        };
        let Some(engine) = document.engine() else {
            return;
        };
        let dir = match print_dir() {
            Ok(dir) => dir,
            Err(err) => {
                tracing::error!("creating print directory failed: {err}");
                window
                    .toasts
                    .dispatch_error(&tr("Printing document failed"));
                return;
            }
        };
        let path = dir
            .path()
            .join(format!("{}.pdf", file_stem_safe(&document.name())));
        self.print_dirs.push(dir);
        let prefs = engine.config().read().export_prefs.doc_export_prefs;
        let prefs = rnote_engine::engine::export::DocExportPrefs {
            export_format: DocExportFormat::Pdf,
            ..prefs
        };
        let job = engine.export_doc(path.clone(), prefs);
        self.push(Task::new(
            "Printing document failed",
            job,
            move |_, _, ()| {
                open::that_detached(&path)
                    .with_context(|| format!("opening {} for printing", path.display()))
            },
        ));
    }

    fn close_tab_request(&mut self, index: usize, window: &mut Window<'_>) {
        let Some(document) = window.documents.get(index) else {
            return;
        };
        let id = document.id();
        match document.engine() {
            Some(engine) if engine.unsaved_changes => self.dialog = Some(Dialog::CloseTab(id)),
            Some(engine) => {
                discard_draft(engine);
                self.effects.push(Effect::CloseTab(id));
            }
            None => self.effects.push(Effect::CloseTab(id)),
        }
    }

    fn handle_close_request(&mut self, window: &mut Window<'_>) {
        if self.close_confirmed || !self.ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let (ids, choices): (Vec<_>, Vec<_>) = window
            .documents
            .iter()
            .filter(|d| d.engine().is_some_and(|engine| engine.unsaved_changes))
            .map(|d| {
                let choice = DocumentChoice {
                    title: d.name(),
                    path: d.path.clone(),
                    selected: true,
                };
                (d.id(), choice)
            })
            .unzip();
        if ids.is_empty() {
            self.discard_drafts(window);
            return;
        }
        self.ctx
            .send_viewport_cmd(egui::ViewportCommand::CancelClose);
        if !matches!(self.dialog, Some(Dialog::CloseWindow { .. })) {
            self.dialog = Some(Dialog::CloseWindow { ids, choices });
        }
    }

    fn discard_drafts(&self, window: &Window<'_>) {
        for engine in window.documents.iter().filter_map(Document::engine) {
            discard_draft(engine);
        }
    }

    fn close_window(&mut self, window: &Window<'_>) {
        self.discard_drafts(window);
        self.close_confirmed = true;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn show_dialog(&mut self, window: &mut Window<'_>) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let ctx = self.ctx.clone();
        let keep = match &mut dialog {
            Dialog::CloseTab(id) => {
                let id = *id;
                on_confirm(dialogs::close_tab_dialog(&ctx), |choice| {
                    let Some(index) = window.documents.iter().position(|d| d.id() == id) else {
                        return;
                    };
                    match choice {
                        UnsavedChoice::Save => self.save_tab(index, AfterSave::CloseTab, window),
                        UnsavedChoice::Discard => {
                            if let Some(engine) = window.documents[index].engine() {
                                discard_draft(engine);
                            }
                            self.effects.push(Effect::CloseTab(id));
                        }
                    }
                })
            }
            Dialog::CloseWindow { ids, choices } => {
                let ids = ids.clone();
                let selected = choices.iter().map(|c| c.selected).collect::<Vec<_>>();
                on_confirm(dialogs::close_window_dialog(&ctx, choices), |choice| {
                    if choice == BulkChoice::DiscardAll {
                        self.close_window(window);
                        return;
                    }
                    let to_save = ids
                        .iter()
                        .zip(selected)
                        .filter_map(|(id, selected)| selected.then_some(*id))
                        .filter_map(|id| window.documents.iter().position(|d| d.id() == id))
                        .collect::<Vec<_>>();
                    if to_save.is_empty() {
                        self.close_window(window);
                    }
                    for index in to_save {
                        self.save_tab(index, AfterSave::CloseWindow, window);
                    }
                })
            }
            Dialog::RecoverDrafts(drafts) => {
                let paths = drafts
                    .iter()
                    .filter_map(|d| Some((d.path.clone()?, d.selected)))
                    .collect::<Vec<_>>();
                on_confirm(dialogs::recover_drafts_dialog(&ctx, drafts), |choice| {
                    for (path, selected) in paths {
                        if choice == BulkChoice::Selected && selected {
                            self.recover_draft(path);
                        } else {
                            remove_draft(&path);
                        }
                    }
                })
            }
            Dialog::ImportXopp { path, prefs } => {
                let path = path.clone();
                on_confirm(dialogs::import_xopp_dialog(&ctx, prefs), |prefs| {
                    if let Some(engine) = window.active_id().and_then(|id| window.engine(id)) {
                        engine.config().write().import_prefs.xopp_import_prefs = prefs;
                    }
                    let job = load_xopp(&self.ctx, path, prefs);
                    self.push(Task::new(
                        "Opening file failed",
                        job,
                        |io, window, snapshot| {
                            io.show_opened(window, None, snapshot, true);
                            Ok(())
                        },
                    ));
                })
            }
            Dialog::PdfPassword { pdf, password } => {
                let pdf = pdf.clone();
                let file_name = pdf.file_name();
                on_confirm(
                    dialogs::pdf_password_dialog(&ctx, &file_name, password),
                    |password| self.inspect_pdf(pdf, Some(password)),
                )
            }
            Dialog::ImportPdf {
                pdf,
                password,
                dialog,
            } => {
                let (pdf, password) = (pdf.clone(), password.clone());
                let file_name = pdf.file_name();
                on_confirm(dialog.show(&ctx, &file_name), |(pages, prefs)| {
                    let Some(engine) = window.engine(pdf.doc) else {
                        return;
                    };
                    engine.config().write().import_prefs.pdf_import_prefs = prefs;
                    let import = Import::Pdf {
                        bytes: Arc::unwrap_or_clone(pdf.bytes),
                        pages,
                        password,
                    };
                    let job = engine.generate_import(import, self.respect_borders);
                    self.push(Self::insert_imported(pdf.doc, job));
                })
            }
            Dialog::ExportDoc(id, dialog) => {
                let id = *id;
                let title = document_name(window, id);
                on_confirm(dialog.show(&ctx, &title), |(path, prefs)| {
                    let Some(engine) = window.engine(id) else {
                        return;
                    };
                    engine.config().write().export_prefs.doc_export_prefs = prefs;
                    let job = engine.export_doc(path.clone(), prefs);
                    self.export(
                        job,
                        path,
                        "Exporting document failed",
                        "Exported document successfully",
                    );
                })
            }
            Dialog::ExportDocPages(id, dialog) => {
                let id = *id;
                on_confirm(dialog.show(&ctx), |(dir, stem, prefs)| {
                    let Some(engine) = window.engine(id) else {
                        return;
                    };
                    engine.config().write().export_prefs.doc_pages_export_prefs = prefs;
                    let job = engine.export_doc_pages(dir.clone(), stem, prefs);
                    self.export(
                        job,
                        dir,
                        "Exporting document pages failed",
                        "Exported document pages successfully",
                    );
                })
            }
            Dialog::ExportSelection(id, dialog) => {
                let id = *id;
                let title = document_name(window, id);
                on_confirm(dialog.show(&ctx, &title), |(path, prefs)| {
                    let Some(engine) = window.engine(id) else {
                        return;
                    };
                    engine.config().write().export_prefs.selection_export_prefs = prefs;
                    let job = engine.export_selection(path.clone(), prefs);
                    self.export(
                        job,
                        path,
                        "Exporting selection failed",
                        "Exported selection successfully",
                    );
                })
            }
        };
        if keep && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
    }

    fn recover_draft(&mut self, path: PathBuf) {
        let job = load_rnote(&self.ctx, path.clone());
        self.push(Task::new(
            "Opening file failed",
            job,
            move |io, window, snapshot| {
                io.show_opened(window, None, snapshot, true);
                remove_draft(&path);
                Ok(())
            },
        ));
    }

    /// Keeps one watcher per document file, on its parent directory to also see atomic replaces.
    fn sync_watches(&mut self, window: &Window<'_>) {
        let files = window
            .documents
            .iter()
            .filter_map(|d| Some((d.id(), d.path.clone()?)))
            .collect::<HashMap<_, _>>();
        self.watches
            .retain(|id, watch| files.get(id) == Some(&watch.path));
        for (id, path) in files {
            if self.watches.contains_key(&id) {
                continue;
            }
            match self.watch(id, path) {
                Ok(watch) => {
                    self.watches.insert(id, watch);
                }
                Err(err) => tracing::warn!("watching the document file failed: {err:?}"),
            }
        }
    }

    fn watch(&self, id: DocumentId, path: PathBuf) -> anyhow::Result<FileWatch> {
        let sender = self.file_events.0.clone();
        let ctx = self.ctx.clone();
        let mut debouncer = notify_debouncer_full::new_debouncer(
            Self::FILE_EVENTS_DEBOUNCE,
            None,
            move |result: DebounceEventResult| {
                match result {
                    Ok(events) => {
                        for event in events {
                            // Only fails once the app dropped the receiver while shutting down.
                            let _ = sender.send((id, event));
                        }
                        ctx.request_repaint();
                    }
                    Err(errors) => tracing::warn!("file watcher errors: {errors:?}"),
                }
            },
        )?;
        let dir = path.parent().context("the file has no parent directory")?;
        debouncer.watch(dir, RecursiveMode::NonRecursive)?;
        Ok(FileWatch {
            known: modified_time(&path),
            path,
            _debouncer: debouncer,
        })
    }

    fn file_event(&mut self, id: DocumentId, event: &DebouncedEvent, window: &mut Window<'_>) {
        if self.saving(id) {
            return;
        }
        let Some(watch) = self.watches.get_mut(&id) else {
            return;
        };
        let Some(document) = window.documents.iter_mut().find(|d| d.id() == id) else {
            return;
        };
        let renamed = matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)));
        if let EventKind::Modify(ModifyKind::Name(RenameMode::Both)) = event.kind
            && event.paths.first() == Some(&watch.path)
            && let Some(to) = event.paths.get(1)
        {
            document.path = Some(to.clone());
            return;
        }
        if !event.paths.contains(&watch.path) {
            return;
        }
        let Some(engine) = document.engine_mut() else {
            return;
        };
        match modified_time(&watch.path) {
            None => {
                engine.unsaved_changes = true;
                document.path = None;
                let text = if renamed {
                    tr("Opened file was renamed or moved.")
                } else {
                    tr("Opened file was removed.")
                };
                window
                    .toasts
                    .dispatch_text(&text, TEXT_TOAST_TIMEOUT_DEFAULT);
            }
            Some(modified) if Some(modified) != watch.known => {
                watch.known = Some(modified);
                engine.unsaved_changes = true;
                if let Some(previous) = self.modified_toast.take() {
                    window.toasts.dismiss(previous);
                }
                self.modified_toast = Some(window.toasts.dispatch_with_button(
                    &tr("Opened file was modified on disk"),
                    &tr("Reload"),
                    Action::ReloadDoc(id),
                    None,
                ));
            }
            Some(_) => {}
        }
    }
}

fn on_confirm<T>(result: DialogResult<T>, confirmed: impl FnOnce(T)) -> bool {
    match result {
        DialogResult::Open => true,
        DialogResult::Cancelled => false,
        DialogResult::Confirmed(value) => {
            confirmed(value);
            false
        }
    }
}

fn document_name(window: &mut Window<'_>, id: DocumentId) -> String {
    window.document(id).map(|d| d.name()).unwrap_or_default()
}

/// A freshly created, randomly named directory that only this user can enter.
fn print_dir() -> std::io::Result<tempfile::TempDir> {
    tempfile::Builder::new().prefix("rnote-print-").tempdir()
}

/// A document name that cannot escape its folder or hold characters invalid in file names.
fn file_stem_safe(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    match safe.trim_matches(|c| c == '.' || c == ' ') {
        "" => "document".to_string(),
        s => s.to_string(),
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn print_dirs_are_unique_and_names_cannot_escape() {
        let (a, b) = (print_dir().unwrap(), print_dir().unwrap());
        assert_ne!(a.path(), b.path());
        let path = a.path().to_owned();
        drop(a);
        assert!(!path.exists());
        assert_eq!(file_stem_safe("../..\\evil:name"), "_.._evil_name");
        assert_eq!(file_stem_safe(".."), "document");
        assert_eq!(file_stem_safe("Notes 1"), "Notes 1");
    }

    #[test]
    fn file_types_by_extension() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(FileType::of(dir.path()), FileType::Folder);
        for (name, file_type) in [
            ("a.rnote", FileType::Rnote),
            ("a.SVG", FileType::VectorImage),
            ("a.jpeg", FileType::BitmapImage),
            ("a.xopp", FileType::Xopp),
            ("a.pdf", FileType::Pdf),
            ("a.txt", FileType::Text),
            ("a.exe", FileType::Unsupported),
        ] {
            assert_eq!(FileType::of(Path::new(name)), file_type, "{name}");
        }
    }

    #[test]
    fn invalid_pdf_is_an_error() {
        assert!(pdf_page_count(Arc::new(b"no pdf".to_vec()), None).is_err());
    }

    #[test]
    fn closing_asks_only_with_unsaved_changes() {
        let ctx = egui::Context::default();
        let mut io = Io::new(&ctx);
        io.dialog = None;
        let mut documents = vec![
            Document::from_engine(None, EngineDocument::new(&ctx)),
            Document::from_engine(None, EngineDocument::new(&ctx)),
        ];
        let modified = documents[1].id();
        documents[1].engine_mut().unwrap().unsaved_changes = true;
        let (mut toasts, mut progress) = (Toasts::default(), Progress::default());
        let mut window = Window {
            documents: &mut documents,
            active: 0,
            toasts: &mut toasts,
            progress: &mut progress,
        };

        io.request(Request::CloseTab(1), &mut window);
        assert!(matches!(io.dialog, Some(Dialog::CloseTab(id)) if id == modified));
        assert!(io.effects.is_empty());

        io.request(Request::CloseTab(0), &mut window);
        assert!(
            matches!(io.effects.as_slice(), [Effect::CloseTab(id)] if *id == window.documents[0].id())
        );
    }
}
