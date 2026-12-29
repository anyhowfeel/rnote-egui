use crate::canvas::{Navigation, PointerSample};
use crate::job::{self, Job};
use anyhow::Context as _;
use eframe::egui;
use futures::executor::block_on;
use parry2d_f64::bounding_volume::{Aabb, BoundingVolume};
use parry2d_f64::math::Vector2;
use rnote_compose::PenEvent;
use rnote_compose::ext::{AabbExt, Vector2Ext};
use rnote_compose::penevent::{PenState, ShortcutKey};
use rnote_compose::penpath::Element;
use rnote_engine::engine::export::{DocExportPrefs, DocPagesExportPrefs, SelectionExportPrefs};
use rnote_engine::engine::{EngineConfigShared, EngineSnapshot, EngineTask};
use rnote_engine::store::chrono_comp::StrokeLayer;
use rnote_engine::store::render_comp::VIEWPORT_EXTENTS_MARGIN_FACTOR;
use rnote_engine::strokes::Stroke;
use rnote_engine::{Camera, Engine, WidgetFlags};
use rnote_frame::Frame;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// File content turned into strokes on a background thread, see [`EngineDocument::generate_import`].
pub enum Import {
    VectorImage(Vec<u8>),
    BitmapImage(Vec<u8>),
    Pdf {
        bytes: Vec<u8>,
        pages: Range<usize>,
        password: Option<String>,
    },
}

pub struct ImportedStrokes {
    strokes: Vec<(Stroke, Option<StrokeLayer>)>,
    adjust_document: bool,
}

/// Owns one [`Engine`] and drives it from the egui frame loop.
pub struct EngineDocument {
    engine: Engine,
    config: EngineConfigShared,
    tasks: mpsc::Receiver<EngineTask>,
    ctx: egui::Context,
    /// Viewport the content was last rendered for, re-rendered once the camera leaves it.
    rendered_viewport: Aabb,
    pub unsaved_changes: bool,
    /// Flags for the UI around the canvas, collected until taken with [`Self::take_ui_flags`].
    ui_flags: WidgetFlags,
    /// Counts store modifications, so a finished save only clears `unsaved_changes` when nothing
    /// changed while it was running.
    revision: u64,
    created: SystemTime,
}

impl EngineDocument {
    pub fn new(ctx: &egui::Context) -> Self {
        let mut engine = Engine::default();
        let tasks = forward_engine_tasks(&mut engine, ctx);
        let config = EngineConfigShared::default();
        let _ = engine.install_config(&config, None);
        let mut document = Self {
            engine,
            config,
            tasks,
            ctx: ctx.clone(),
            rendered_viewport: Aabb::new_invalid(),
            unsaved_changes: false,
            ui_flags: WidgetFlags::default(),
            revision: 0,
            created: SystemTime::now(),
        };
        document.set_active(true);
        document
    }

    pub fn from_snapshot(ctx: &egui::Context, snapshot: EngineSnapshot) -> Self {
        let mut document = Self::new(ctx);
        document.load_snapshot(snapshot);
        document
    }

    pub fn config(&self) -> &EngineConfigShared {
        &self.config
    }

    pub fn install_config(&mut self, config: &EngineConfigShared) {
        self.config = config.clone();
        let widget_flags = self.engine.install_config(config, None);
        self.handle_widget_flags(widget_flags);
    }

    /// Whether the content was never modified, so opening a file may replace it.
    pub fn is_pristine(&self) -> bool {
        self.revision == 0
    }

    /// Replaces the content, leaving it unmodified.
    pub fn load_snapshot(&mut self, snapshot: EngineSnapshot) {
        let widget_flags = self.engine.load_snapshot(snapshot);
        self.rendered_viewport = Aabb::new_invalid();
        self.handle_widget_flags(widget_flags);
        self.revision = self.revision.wrapping_add(1).max(1);
        self.unsaved_changes = false;
    }

    /// The file name autosave uses while the document has no file.
    pub fn draft_file_name(&self) -> String {
        let nanos = self
            .created
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        format!("draft-{nanos}.rnote")
    }

    fn spawn<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
    ) -> Job<T> {
        job::spawn(&self.ctx, work)
    }

    /// Writes the document as `.rnote` file. The job returns the saved revision for
    /// [`Self::mark_saved`].
    pub fn save(&self, path: PathBuf) -> Job<u64> {
        let file_name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bytes = self.engine.save_as_rnote_bytes(file_name);
        let revision = self.revision;
        self.spawn(move || {
            rnote_engine::utils::atomic_save_to_file(&path, block_on(bytes)??)?;
            Ok(revision)
        })
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn mark_saved(&mut self, revision: u64) {
        if revision == self.revision {
            self.unsaved_changes = false;
        }
    }

    pub fn export_doc(&self, path: PathBuf, prefs: DocExportPrefs) -> Job<()> {
        let title = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bytes = self.engine.export_doc(title, Some(prefs));
        self.spawn(move || rnote_engine::utils::atomic_save_to_file(&path, block_on(bytes)??))
    }

    /// Writes one file per page into `dir`, named like [`rnote_engine::utils::doc_pages_files_names`].
    pub fn export_doc_pages(
        &self,
        dir: PathBuf,
        stem: String,
        prefs: DocPagesExportPrefs,
    ) -> Job<()> {
        let pages = self.engine.export_doc_pages(Some(prefs));
        let extension = prefs.export_format.file_ext();
        self.spawn(move || {
            anyhow::ensure!(dir.is_dir(), "{} is not a directory", dir.display());
            for (i, bytes) in block_on(pages)??.into_iter().enumerate() {
                let name = rnote_engine::utils::doc_pages_files_names(stem.clone(), i + 1);
                let path = dir.join(format!("{name}.{extension}"));
                rnote_engine::utils::atomic_save_to_file(&path, bytes)?;
            }
            Ok(())
        })
    }

    pub fn has_selection(&self) -> bool {
        self.engine.extract_selection_content().is_some()
    }

    pub fn export_selection(&self, path: PathBuf, prefs: SelectionExportPrefs) -> Job<()> {
        let bytes = self.engine.export_selection(Some(prefs));
        self.spawn(move || {
            let bytes = block_on(bytes)??.context("nothing is selected")?;
            rnote_engine::utils::atomic_save_to_file(&path, bytes)
        })
    }

    /// Turns the file content into strokes next to the top left corner of the viewport. Pdfs use
    /// the import preferences of [`Self::config`].
    pub fn generate_import(&self, import: Import, respect_borders: bool) -> Job<ImportedStrokes> {
        let pos = self.import_pos();
        let images = |strokes| ImportedStrokes {
            strokes,
            adjust_document: false,
        };
        match import {
            Import::VectorImage(bytes) => {
                let image =
                    self.engine
                        .generate_vectorimage_from_bytes(pos, bytes, respect_borders);
                self.spawn(move || Ok(images(vec![(Stroke::VectorImage(block_on(image)??), None)])))
            }
            Import::BitmapImage(bytes) => {
                let image =
                    self.engine
                        .generate_bitmapimage_from_bytes(pos, bytes, respect_borders);
                self.spawn(move || Ok(images(vec![(Stroke::BitmapImage(block_on(image)??), None)])))
            }
            Import::Pdf {
                bytes,
                pages,
                password,
            } => {
                let adjust_document = self
                    .config
                    .read()
                    .import_prefs
                    .pdf_import_prefs
                    .adjust_document;
                let strokes =
                    self.engine
                        .generate_pdf_pages_from_bytes(bytes, pos, Some(pages), password);
                self.spawn(move || {
                    Ok(ImportedStrokes {
                        strokes: block_on(strokes)??,
                        adjust_document,
                    })
                })
            }
        }
    }

    pub fn insert_imported(&mut self, imported: ImportedStrokes) {
        let widget_flags = self
            .engine
            .import_generated_content(imported.strokes, imported.adjust_document);
        self.handle_widget_flags(widget_flags);
    }

    pub fn insert_text(&mut self, text: String) {
        let widget_flags = self.engine.insert_text(text, Some(self.import_pos()));
        self.handle_widget_flags(widget_flags);
    }

    fn import_pos(&self) -> Vector2 {
        let document = &self.engine.document;
        self.engine
            .camera
            .transform()
            .inverse()
            .transform_point2(Stroke::IMPORT_OFFSET_DEFAULT)
            .maxs(&Vector2::new(document.x, document.y))
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Runs an engine operation and handles the flags it returns.
    pub fn apply(&mut self, operation: impl FnOnce(&mut Engine) -> WidgetFlags) {
        let widget_flags = operation(&mut self.engine);
        self.handle_widget_flags(widget_flags);
    }

    pub fn take_ui_flags(&mut self) -> WidgetFlags {
        std::mem::take(&mut self.ui_flags)
    }

    /// Integrates results of background work and advances animations. Call once per frame.
    pub fn update(&mut self) {
        while let Ok(task) = self.tasks.try_recv() {
            let (widget_flags, _quit) = self.engine.handle_engine_task(task);
            self.handle_widget_flags(widget_flags);
        }
        if self
            .engine
            .watercolor_frame_delay()
            .is_some_and(|delay| delay.is_zero())
        {
            self.engine.animation.claim_frame();
        }
        if self.engine.animation.process_frame() {
            self.engine.handle_animation_frame();
            self.ctx.request_repaint();
        }
    }

    /// Keeps the camera in sync with the canvas size and display scale.
    pub fn set_viewport(&mut self, size: egui::Vec2, pixels_per_point: f32) {
        let mut widget_flags = WidgetFlags::default();
        let scale_factor = f64::from(pixels_per_point);
        if self.engine.camera.scale_factor() != scale_factor {
            widget_flags |= self.engine.set_scale_factor(scale_factor);
        }
        let size = Vector2::new(size.x.into(), size.y.into());
        if self.engine.camera.size() != size {
            let offset = self.engine.camera.offset();
            widget_flags |=
                self.engine.camera_set_size(size) | self.engine.camera_set_offset(offset);
        }
        widget_flags |= self.render_viewport_if_left();
        self.handle_widget_flags(widget_flags);
    }

    /// Inactive documents release their renderings and deinit the current pen.
    pub fn set_active(&mut self, active: bool) {
        let widget_flags = self.engine.set_active(active);
        self.rendered_viewport = Aabb::new_invalid();
        self.handle_widget_flags(widget_flags);
    }

    pub fn navigate(&mut self, navigation: Navigation) {
        let camera = &self.engine.camera;
        let zoom = camera.total_zoom();
        let offset = camera.offset();
        let (offset, new_zoom) = navigation.apply(
            kurbo::Vec2::new(offset.x, offset.y),
            zoom,
            Camera::ZOOM_MIN..=Camera::ZOOM_MAX,
        );
        let mut widget_flags = WidgetFlags::default();
        if new_zoom != zoom {
            widget_flags |= self.engine.zoom_w_timeout(new_zoom);
        }
        widget_flags |= self
            .engine
            .camera_set_offset_expand(Vector2::new(offset.x, offset.y));
        self.handle_widget_flags(widget_flags);
    }

    pub fn handle_pointer(&mut self, sample: PointerSample) {
        let surface_pos = Vector2::new(sample.pos.x.into(), sample.pos.y.into());
        let element = Element::new(
            self.engine
                .camera
                .transform()
                .inverse()
                .transform_point2(surface_pos),
            sample.pressure,
        );
        let modifier_keys = sample.modifier_keys;
        let event = match sample.state {
            PenState::Up => PenEvent::Up {
                element,
                modifier_keys,
            },
            PenState::Proximity => PenEvent::Proximity {
                element,
                modifier_keys,
            },
            PenState::Down => PenEvent::Down {
                element,
                modifier_keys,
            },
        };
        let (_propagation, widget_flags) =
            self.engine
                .handle_pen_event(event, sample.pen_mode, sample.time);
        self.handle_widget_flags(widget_flags);
    }

    /// Writes strokes with the pen, as if a hand drew them, starting at `origin` on the page. A
    /// stroke is `[x, y, pressure]` points; the engine makes of them what the current pen makes
    /// of what it is given, so they look like anything drawn with it.
    pub fn write_strokes(
        &mut self,
        strokes: &[Vec<[f32; 3]>],
        origin: [f32; 2],
        pen_mode: Option<rnote_engine::pens::PenMode>,
    ) {
        let camera = self.engine.camera.transform();
        let mut time = Instant::now();
        for stroke in strokes.iter().filter(|s| !s.is_empty()) {
            // The pen takes positions as shown, so a place on the page is mapped through the camera.
            let sample = |p: &[f32; 3], state, time| {
                let shown = camera.transform_point2(Vector2::new(
                    f64::from(origin[0] + p[0]),
                    f64::from(origin[1] + p[1]),
                ));
                PointerSample {
                    pos: egui::pos2(shown.x as f32, shown.y as f32),
                    pressure: f64::from(p[2]),
                    state,
                    pen_mode,
                    modifier_keys: std::collections::HashSet::new(),
                    time,
                }
            };
            for point in stroke {
                self.handle_pointer(sample(point, PenState::Down, time));
                time += std::time::Duration::from_millis(8);
            }
            let last = stroke[stroke.len() - 1];
            self.handle_pointer(sample(&last, PenState::Up, time));
            time += std::time::Duration::from_millis(8);
        }
    }

    /// Pass the widget flags of changes to [`Self::handle_widget_flags`].
    pub fn engine_mut(&mut self) -> &mut Engine {
        &mut self.engine
    }

    pub fn handle_shortcut(&mut self, shortcut_key: ShortcutKey) {
        let (_propagation, widget_flags) = self
            .engine
            .handle_pressed_shortcut_key(shortcut_key, Instant::now());
        self.handle_widget_flags(widget_flags);
    }

    pub fn render(&self, size: egui::Vec2) -> Frame {
        let frame = self.engine.render_frame(Aabb::new(
            Vector2::ZERO,
            Vector2::new(size.x.into(), size.y.into()),
        ));
        if let Some(delay) = self.engine.watercolor_frame_delay() {
            self.ctx.request_repaint_after(delay);
        }
        frame
    }

    /// Only re-renders content once the viewport leaves the rendered area, which includes a
    /// margin, so content coming into view has a head start without re-rendering every frame.
    fn render_viewport_if_left(&mut self) -> WidgetFlags {
        let viewport = self.engine.camera.viewport();
        let rendered = self.rendered_viewport;
        let still_covered = rendered
            .extend_by(rendered.extents() * VIEWPORT_EXTENTS_MARGIN_FACTOR * 0.8)
            .contains(&viewport);
        if still_covered {
            return WidgetFlags::default();
        }
        self.rendered_viewport = viewport;
        self.engine.update_content_rendering_current_viewport()
    }

    pub fn handle_widget_flags(&mut self, widget_flags: WidgetFlags) {
        if widget_flags.store_modified {
            self.unsaved_changes = true;
            self.revision += 1;
        }
        if widget_flags.zoomed {
            self.rendered_viewport = self.engine.camera.viewport();
        }
        if widget_flags.redraw
            || widget_flags.resize
            || widget_flags.view_modified
            || widget_flags.zoomed
            || widget_flags.zoomed_temporarily
        {
            self.ctx.request_repaint();
        }
        self.ui_flags |= widget_flags;
    }
}

impl Drop for EngineDocument {
    fn drop(&mut self) {
        self.engine.engine_tasks_tx().send(EngineTask::Quit);
    }
}

/// Engine tasks arrive from worker threads. A forwarding thread wakes egui for each,
/// they are then handled on the UI thread in [`EngineDocument::update`].
fn forward_engine_tasks(engine: &mut Engine, ctx: &egui::Context) -> mpsc::Receiver<EngineTask> {
    let (sender, receiver) = mpsc::channel();
    let mut engine_tasks = engine
        .take_engine_tasks_rx()
        .expect("a new engine owns its task receiver");
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        block_on(async {
            while let Some(task) = engine_tasks.recv().await {
                let quit = matches!(task, EngineTask::Quit);
                if sender.send(task).is_err() || quit {
                    break;
                }
                ctx.request_repaint();
            }
        });
    });
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;
    use rnote_compose::penevent::PenState;
    use std::collections::HashSet;

    fn document() -> EngineDocument {
        let mut document = EngineDocument::new(&egui::Context::default());
        document.set_viewport(egui::vec2(800.0, 600.0), 1.0);
        document
    }

    #[test]
    fn written_strokes_come_back_with_their_pressure_and_where_they_were_put() {
        let mut document = document();
        let stroke: Vec<[f32; 3]> = (0..16)
            .map(|i| {
                [
                    i as f32 * 8.0,
                    (i as f32 * 0.6).sin() * 12.0,
                    0.2 + i as f32 * 0.04,
                ]
            })
            .collect();
        document.write_strokes(&[stroke.clone(), stroke], [100.0, 200.0], None);
        let written = document.engine().written_pen_points();
        assert_eq!(written.len(), 2, "one stroke for each");
        let first = &written[0];
        assert!(first.len() >= 2);
        // The pen smooths its input but keeps the pressure, which rises along the stroke.
        assert!(first[0][2] < first[first.len() - 1][2], "{first:?}");
        let (min_x, max_x) = first.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            (lo.min(p[0]), hi.max(p[0]))
        });
        assert!(
            (min_x - 100.0).abs() < 2.0 && (max_x - 220.0).abs() < 2.0,
            "{min_x} {max_x}"
        );
        assert!(
            first.iter().all(|p| (p[1] - 200.0).abs() < 14.0),
            "{first:?}"
        );
    }

    fn draw_stroke(document: &mut EngineDocument) {
        let points = [
            (100.0, 100.0),
            (150.0, 130.0),
            (220.0, 180.0),
            (300.0, 200.0),
        ];
        let last = points.len() - 1;
        for (i, (x, y)) in points.into_iter().enumerate() {
            document.handle_pointer(PointerSample {
                pos: egui::pos2(x, y),
                pressure: 0.5,
                state: if i == last {
                    PenState::Up
                } else {
                    PenState::Down
                },
                pen_mode: None,
                modifier_keys: HashSet::new(),
                time: Instant::now(),
            });
        }
    }

    #[test]
    fn drawing_a_stroke_marks_the_document_modified() {
        let mut document = document();
        assert!(!document.unsaved_changes);
        draw_stroke(&mut document);
        assert!(document.unsaved_changes);
        assert!(
            !document
                .render(egui::vec2(800.0, 600.0))
                .commands
                .is_empty()
        );
    }

    #[test]
    fn saved_strokes_survive_a_load() {
        let dir = tempfile::tempdir().unwrap();
        let (empty_path, stroke_path, resaved_path) = (
            dir.path().join("empty.rnote"),
            dir.path().join("stroke.rnote"),
            dir.path().join("resaved.rnote"),
        );
        document().save(empty_path.clone()).wait().unwrap();
        let mut drawn = document();
        draw_stroke(&mut drawn);
        let revision = drawn.save(stroke_path.clone()).wait().unwrap();
        assert!(drawn.unsaved_changes);
        drawn.mark_saved(revision);
        assert!(!drawn.unsaved_changes);

        let ctx = egui::Context::default();
        let bytes = std::fs::read(&stroke_path).unwrap();
        let snapshot = block_on(EngineSnapshot::load_from_rnote_bytes(bytes)).unwrap();
        let loaded = EngineDocument::from_snapshot(&ctx, snapshot);
        assert!(!loaded.unsaved_changes);
        assert!(!loaded.is_pristine());
        loaded.save(resaved_path.clone()).wait().unwrap();
        let size = |path: &std::path::Path| std::fs::metadata(path).unwrap().len();
        assert!(size(&resaved_path) > size(&empty_path));
    }

    #[test]
    fn changes_during_a_save_stay_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let mut drawn = document();
        draw_stroke(&mut drawn);
        let job = drawn.save(dir.path().join("doc.rnote"));
        draw_stroke(&mut drawn);
        drawn.mark_saved(job.wait().unwrap());
        assert!(drawn.unsaved_changes);
    }

    fn assert_pdf(bytes: Vec<u8>) {
        assert!(bytes.starts_with(b"%PDF"));
        let pdf = hayro_syntax::Pdf::new(bytes).unwrap();
        assert!(!pdf.pages().is_empty());
    }

    fn assert_svg(bytes: &[u8]) {
        usvg::Tree::from_data(bytes, &usvg::Options::default()).unwrap();
    }

    fn assert_image(bytes: &[u8], format: image::ImageFormat) {
        let image = image::load_from_memory_with_format(bytes, format).unwrap();
        assert!(image.width() > 0 && image.height() > 0);
    }

    #[test]
    fn exports_every_format() {
        use rnote_engine::engine::export::{
            DocExportFormat, DocPagesExportFormat, SelectionExportFormat,
        };
        let dir = tempfile::tempdir().unwrap();
        let mut drawn = document();
        draw_stroke(&mut drawn);
        let read = |name: &str| std::fs::read(dir.path().join(name)).unwrap();

        for (format, name) in [
            (DocExportFormat::Svg, "doc.svg"),
            (DocExportFormat::Pdf, "doc.pdf"),
            (DocExportFormat::Xopp, "doc.xopp"),
        ] {
            let prefs = DocExportPrefs {
                export_format: format,
                ..Default::default()
            };
            drawn
                .export_doc(dir.path().join(name), prefs)
                .wait()
                .unwrap();
        }
        assert_svg(&read("doc.svg"));
        assert_pdf(read("doc.pdf"));
        let xopp = block_on(EngineSnapshot::load_from_xopp_bytes(
            read("doc.xopp"),
            Default::default(),
        ));
        assert!(xopp.is_ok());

        for format in [
            DocPagesExportFormat::Svg,
            DocPagesExportFormat::Png,
            DocPagesExportFormat::Jpeg,
        ] {
            let prefs = DocPagesExportPrefs {
                export_format: format,
                ..Default::default()
            };
            drawn
                .export_doc_pages(dir.path().to_owned(), "pages".to_owned(), prefs)
                .wait()
                .unwrap();
        }
        assert_svg(&read("pages - Page 01.svg"));
        assert_image(&read("pages - Page 01.png"), image::ImageFormat::Png);
        assert_image(&read("pages - Page 01.jpg"), image::ImageFormat::Jpeg);

        assert!(!drawn.has_selection());
        let prefs = SelectionExportPrefs::default();
        assert!(
            drawn
                .export_selection(dir.path().join("none.svg"), prefs)
                .wait()
                .is_err()
        );
        let widget_flags = drawn.engine.select_all_strokes();
        drawn.handle_widget_flags(widget_flags);
        assert!(drawn.has_selection());
        for (format, name) in [
            (SelectionExportFormat::Svg, "selection.svg"),
            (SelectionExportFormat::Png, "selection.png"),
            (SelectionExportFormat::Jpeg, "selection.jpg"),
        ] {
            let prefs = SelectionExportPrefs {
                export_format: format,
                ..Default::default()
            };
            drawn
                .export_selection(dir.path().join(name), prefs)
                .wait()
                .unwrap();
        }
        assert_svg(&read("selection.svg"));
        assert_image(&read("selection.png"), image::ImageFormat::Png);
        assert_image(&read("selection.jpg"), image::ImageFormat::Jpeg);
    }

    #[test]
    fn imports_images_and_text() {
        let ctx = egui::Context::default();
        let mut document = document();
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="red"/></svg>"#;
        let imported = document
            .generate_import(Import::VectorImage(svg.to_vec()), false)
            .wait()
            .unwrap();
        document.insert_imported(imported);
        assert!(document.unsaved_changes);

        let mut png = Vec::new();
        image::RgbaImage::new(8, 8)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let imported = document
            .generate_import(Import::BitmapImage(png), false)
            .wait()
            .unwrap();
        document.insert_imported(imported);
        document.insert_text("hello".to_owned());

        let dir = tempfile::tempdir().unwrap();
        let pdf_path = dir.path().join("doc.pdf");
        document
            .export_doc(pdf_path.clone(), DocExportPrefs::default())
            .wait()
            .unwrap();
        let mut target = EngineDocument::new(&ctx);
        let import = Import::Pdf {
            bytes: std::fs::read(pdf_path).unwrap(),
            pages: 0..1,
            password: None,
        };
        let imported = target.generate_import(import, false).wait().unwrap();
        assert!(!imported.strokes.is_empty());
        target.insert_imported(imported);
        assert!(target.unsaved_changes);
    }
}
