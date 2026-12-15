// Modules
pub mod animation;
pub mod config;
pub mod export;
pub mod formula;
pub(crate) mod frame;
mod highlights;
pub mod import;
pub mod ink;
pub mod rendering;
pub mod snapshot;
pub mod strokecontent;
pub mod visual_debug;

#[cfg(test)]
mod tests;

// Re-exports
pub use animation::Animation;
pub use config::EngineConfig;
pub use config::EngineConfigShared;
pub use export::ExportPrefs;
pub use import::ImportPrefs;
pub use snapshot::EngineSnapshot;
pub use strokecontent::{LayeredStroke, StrokeContent};

// Imports
use crate::document::Layout;
use crate::pens::PenMode;
use crate::pens::{Pen, PenStyle};
use crate::store::StrokeKey;
use crate::store::render_comp::{self, RenderCompState};
use crate::strokes::Stroke;
use crate::strokes::content::GeneratedContentImages;
use crate::strokes::textstroke::{TextAttribute, TextStyle};
use crate::utils::Snapshotable;
use crate::{Camera, Document, PenHolder, StrokeStore};
use crate::{SelectionCollision, WidgetFlags};
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use futures::channel::{mpsc, oneshot};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::eventresult::EventPropagation;
use rnote_compose::ext::AabbExt;
use rnote_compose::penevent::{PenEvent, ShortcutKey};
use rnote_compose::shapes::Shapeable;
use rnote_compose::{Color, SplitOrder};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Instant;
use tracing::error;

/// An immutable view into the engine, excluding the penholder.
#[derive(Debug)]
pub struct EngineView<'a> {
    pub tasks_tx: EngineTaskSender,
    pub config: &'a EngineConfig,
    pub document: &'a Document,
    pub store: &'a StrokeStore,
    pub camera: &'a Camera,
    pub audioplayer: &'a Option<crate::AudioPlayer>,
    pub animation: &'a Animation,
}

/// Constructs an `EngineView` from an identifier containing an `Engine` instance.
#[macro_export]
macro_rules! engine_view {
    ($engine:ident) => {
        $crate::engine::EngineView {
            tasks_tx: $engine.tasks_tx.clone(),
            config: &$engine.config.read(),
            document: &$engine.document,
            store: &$engine.store,
            camera: &$engine.camera,
            audioplayer: &$engine.audioplayer,
            animation: &$engine.animation,
        }
    };
}

/// A mutable view into the engine, excluding the penholder.
#[derive(Debug)]
pub struct EngineViewMut<'a> {
    pub tasks_tx: EngineTaskSender,
    pub config: &'a mut EngineConfig,
    pub document: &'a mut Document,
    pub store: &'a mut StrokeStore,
    pub camera: &'a mut Camera,
    pub audioplayer: &'a mut Option<crate::AudioPlayer>,
    pub animation: &'a mut Animation,
}

/// Constructs an `EngineViewMut` from an identifier containing an `Engine` instance.
#[macro_export]
macro_rules! engine_view_mut {
    ($engine:ident) => {
        $crate::engine::EngineViewMut {
            tasks_tx: $engine.tasks_tx.clone(),
            config: &mut $engine.config.write(),
            document: &mut $engine.document,
            store: &mut $engine.store,
            camera: &mut $engine.camera,
            audioplayer: &mut $engine.audioplayer,
            animation: &mut $engine.animation,
        }
    };
}

impl EngineViewMut<'_> {
    // Converts itself to the immutable view.
    pub(crate) fn as_im<'m>(&'m self) -> EngineView<'m> {
        EngineView::<'m> {
            tasks_tx: self.tasks_tx.clone(),
            config: self.config,
            document: self.document,
            store: self.store,
            camera: self.camera,
            audioplayer: self.audioplayer,
            animation: self.animation,
        }
    }
}

#[derive(Debug, Clone)]
/// An engine task, usually coming from a spawned thread and to be processed with [Engine::handle_engine_task].
pub enum EngineTask {
    /// Replace the images for rendering of the given stroke.
    ///
    /// The state of the render component should be set **before** spawning a thread, generating images and sending this task,
    /// to avoid spawning large amounts of already outdated rendering tasks when checking the render component's state on resize/zooming, etc. .
    UpdateStrokeWithImages {
        /// The stroke key.
        key: StrokeKey,
        /// The generated images.
        images: GeneratedContentImages,
        /// The image scale-factor the render task was using while generating the images.
        image_scale: f64,
        /// The render generation the task was started for, results of older generations are discarded.
        generation: u64,
    },
    /// Appends the images to the rendering of the given stroke.
    ///
    /// The state of the render component should be set **before** spawning a thread, generating images and sending this task,
    /// to avoid spawning large amounts of already outdated rendering tasks when checking the render component's state on resize/zooming, etc. .
    AppendImagesToStroke {
        /// The stroke key
        key: StrokeKey,
        /// The generated images
        images: GeneratedContentImages,
    },
    /// Requests that the typewriter cursor should be blinked/toggled
    BlinkTypewriterCursor,
    /// Change the permanent zoom to the given value
    Zoom(f64),
    /// Indicates that the application is quitting. Sent to quit the handler which receives the tasks.
    Quit,
}

#[derive(Debug, Clone)]
pub struct EngineTaskSender(mpsc::UnboundedSender<EngineTask>);

impl EngineTaskSender {
    pub fn send(&self, task: EngineTask) {
        if let Err(e) = self.0.unbounded_send(task) {
            let err = format!("{e:?}");
            error!(
                "Failed to send engine task {:?}, Err: {err}",
                e.into_inner()
            );
        }
    }
}

#[derive(Debug)]
pub struct EngineTaskReceiver(mpsc::UnboundedReceiver<EngineTask>);

impl EngineTaskReceiver {
    pub fn recv(&mut self) -> futures::stream::Next<'_, UnboundedReceiver<EngineTask>> {
        self.0.next()
    }
}

/// The engine.
#[derive(Debug, Serialize, Deserialize)]
#[serde(default, rename = "engine")]
pub struct Engine {
    #[serde(rename = "config")]
    pub(crate) config: EngineConfigShared,
    #[serde(rename = "document")]
    pub document: Document,
    #[serde(rename = "store")]
    pub store: StrokeStore,
    #[serde(rename = "camera")]
    pub camera: Camera,
    #[serde(rename = "penholder")]
    pub penholder: PenHolder,

    #[serde(skip)]
    audioplayer: Option<crate::AudioPlayer>,
    #[serde(skip)]
    pub animation: Animation,
    // the task sender. Must not be modified, only cloned.
    #[serde(skip)]
    tasks_tx: EngineTaskSender,
    #[serde(skip)]
    tasks_rx: Option<EngineTaskReceiver>,
    #[serde(skip)]
    background_tile_texture: Option<rnote_frame::Texture>,
    #[serde(skip)]
    origin_indicator_texture: Option<rnote_frame::Texture>,
    #[serde(skip)]
    highlight_cache: std::sync::Mutex<Option<highlights::Cache>>,
}

/// Registers the fonts bundled with Rnote for text layout, once per process.
fn register_bundled_fonts() {
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        for font in [
            &include_bytes!("../../data/fonts/GrapeNuts-Regular.ttf")[..],
            &include_bytes!("../../data/fonts/OpenDyslexic-Regular.ttf")[..],
            &include_bytes!("../../data/fonts/TT2020Base-Regular.ttf")[..],
            &include_bytes!("../../data/fonts/Virgil.ttf")[..],
        ] {
            rnote_render::register_font(font.to_vec());
        }
    });
}

impl Default for Engine {
    fn default() -> Self {
        register_bundled_fonts();
        let (tasks_tx, tasks_rx) = futures::channel::mpsc::unbounded::<EngineTask>();

        Self {
            config: EngineConfigShared(Arc::new(RwLock::new(EngineConfig::default()))),
            document: Document::default(),
            store: StrokeStore::default(),
            camera: Camera::default(),
            penholder: PenHolder::default(),

            audioplayer: None,
            animation: Animation::default(),
            tasks_tx: EngineTaskSender(tasks_tx),
            tasks_rx: Some(EngineTaskReceiver(tasks_rx)),
            background_tile_texture: None,
            origin_indicator_texture: None,
            highlight_cache: Default::default(),
        }
    }
}

impl Engine {
    pub(crate) const STROKE_BOUNDS_INTERSECTION_TOLERANCE: f64 = 1e-3;

    pub fn install_config(
        &mut self,
        config: &EngineConfigShared,
        data_dir: Option<PathBuf>,
    ) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();

        let pen_sounds = config.read().pen_sounds;

        self.config = config.clone();
        self.set_pen_sounds(pen_sounds, data_dir);

        widget_flags |= self
            .penholder
            .reinstall_pen_current_style(&mut engine_view_mut!(self));
        if self.document.config.layout != Layout::FixedSize {
            widget_flags |= self.doc_resize_to_fit_content();
        }
        widget_flags.redraw = true;
        widget_flags.refresh_ui = true;
        widget_flags
    }

    pub fn engine_tasks_tx(&self) -> EngineTaskSender {
        self.tasks_tx.clone()
    }

    pub fn take_engine_tasks_rx(&mut self) -> Option<EngineTaskReceiver> {
        self.tasks_rx.take()
    }

    /// Whether pen sounds are enabled.
    pub fn pen_sounds(&self) -> bool {
        self.config.read().pen_sounds
    }

    /// Enables/disables the pen sounds.
    ///
    /// If pen sound should be enabled, the pkg data dir must be provided.
    pub fn set_pen_sounds(&mut self, pen_sounds: bool, pkg_data_dir: Option<PathBuf>) {
        self.config.write().pen_sounds = pen_sounds;

        if pen_sounds {
            if let Some(pkg_data_dir) = pkg_data_dir {
                // Only create and init a new audioplayer if it does not already exist
                if self.audioplayer.is_none() {
                    self.audioplayer = match crate::AudioPlayer::new_init(pkg_data_dir) {
                        Ok(audioplayer) => Some(audioplayer),
                        Err(e) => {
                            error!(
                                "Creating a new audioplayer failed while enabling pen sounds, Err: {e:?}"
                            );
                            None
                        }
                    }
                }
            }
        } else {
            self.audioplayer.take();
        }
    }

    pub fn optimize_epd(&self) -> bool {
        self.config.read().optimize_epd
    }

    /// Takes a snapshot of the current state.
    pub fn take_snapshot(&self) -> EngineSnapshot {
        let mut store_history_entry = self.store.create_history_entry();

        // Remove all trashed strokes
        let trashed_keys = store_history_entry
            .trash_components
            .iter()
            .filter_map(|(key, trash_comp)| if trash_comp.trashed { Some(key) } else { None })
            .collect::<Vec<StrokeKey>>();

        for key in trashed_keys {
            Arc::make_mut(&mut store_history_entry.stroke_components).remove(key);
        }

        EngineSnapshot {
            document: self.document.extract_snapshot_data(),
            camera: self.camera.extract_snapshot_data(),
            stroke_components: Arc::clone(&store_history_entry.stroke_components),
            chrono_components: Arc::clone(&store_history_entry.chrono_components),
            chrono_counter: store_history_entry.chrono_counter,
        }
    }

    /// Imports an engine snapshot. A save file should always be loaded with this method.
    pub fn load_snapshot(&mut self, snapshot: EngineSnapshot) -> WidgetFlags {
        self.document = snapshot.document.extract_snapshot_data();
        self.camera = snapshot.camera.extract_snapshot_data();
        let mut widget_flags = self.store.import_from_snapshot(&snapshot)
            | self.doc_resize_autoexpand()
            | self.current_pen_update_state()
            | self.background_rendering_regenerate()
            | self.update_content_rendering_current_viewport();
        widget_flags.refresh_ui = true;
        widget_flags.view_modified = true;
        widget_flags
    }

    /// Records the current store state and saves it as a history entry.
    pub fn record(&mut self, now: Instant) -> WidgetFlags {
        self.store.record(now)
    }

    /// Update the state of the latest history entry with the current document state.
    pub fn update_latest_history_entry(&mut self, now: Instant) -> WidgetFlags {
        self.store.update_latest_history_entry(now)
    }

    /// Undo the latest changes.
    pub fn undo(&mut self, now: Instant) -> WidgetFlags {
        self.restore_page_height(false)
            | self.store.undo(now)
            | self.doc_resize_autoexpand()
            | self.current_pen_update_state()
            | self.update_rendering_current_viewport()
    }

    /// Redo the latest changes.
    pub fn redo(&mut self, now: Instant) -> WidgetFlags {
        self.restore_page_height(true)
            | self.store.redo(now)
            | self.doc_resize_autoexpand()
            | self.current_pen_update_state()
            | self.update_rendering_current_viewport()
    }

    fn restore_page_height(&mut self, redo: bool) -> WidgetFlags {
        let mut flags = WidgetFlags::default();
        if self.document.config.layout == Layout::FixedSize
            && let Some(h) = self.store.page_height_for_history(redo)
        {
            self.document.height = h;
            flags.resize = true;
        }
        flags
    }

    pub fn can_undo(&self) -> bool {
        self.store.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.store.can_redo()
    }

    // Clears the entire engine.
    pub fn clear(&mut self) -> WidgetFlags {
        self.store.clear() | self.current_pen_update_state() | self.return_to_origin(None)
    }

    /// Handle a received task from tasks_rx.
    /// Returns [WidgetFlags] to indicate what needs to be updated in the UI.
    ///
    /// The receiver from [Engine::take_engine_tasks_rx] can be awaited on a separate thread
    /// which forwards the tasks to the UI thread, where they are handled:
    /// ```rust, ignore
    /// let mut tasks_rx = engine.take_engine_tasks_rx().unwrap();
    /// std::thread::spawn(move || {
    ///     while let Some(task) = futures::executor::block_on(tasks_rx.recv()) {
    ///         ui_tx.send(task);
    ///         request_repaint();
    ///     }
    /// });
    /// // on the UI thread:
    /// while let Ok(task) = ui_rx.try_recv() {
    ///     let (widget_flags, quit) = engine.handle_engine_task(task);
    /// }
    /// ```
    pub fn handle_engine_task(&mut self, task: EngineTask) -> (WidgetFlags, bool) {
        let mut widget_flags = WidgetFlags::default();
        let mut quit = false;

        match task {
            EngineTask::UpdateStrokeWithImages {
                key,
                images,
                image_scale,
                generation,
            } => {
                if let Some(state) = self.store.render_comp_state(key) {
                    match state {
                        RenderCompState::Complete | RenderCompState::ForViewport(_) => {
                            // The rendering was already regenerated in the meantime,
                            // so we just discard the render task result
                        }
                        RenderCompState::BusyRenderingInTask => {
                            if self.store.render_generation(key) == Some(generation)
                                && (self.camera.image_scale()
                                    - render_comp::RENDER_IMAGE_SCALE_TOLERANCE
                                    ..self.camera.image_scale()
                                        + render_comp::RENDER_IMAGE_SCALE_TOLERANCE)
                                    .contains(&image_scale)
                            {
                                // Only when the image scale is roughly the same as when the render task was started,
                                // the new images are considered valid and can replace the old.
                                // The camera can outrun a crop while its task is busy.
                                // Request the missing area even if the user stopped panning.
                                let current = self.camera.viewport();
                                let needs_crop = matches!(&images, GeneratedContentImages::Partial { viewport, .. }
                                    if !viewport.contains(&current))
                                    && matches!(self.store.get_stroke_ref(key), Some(Stroke::VectorImage(v)) if v.bounds().intersects(&current));
                                self.store.replace_rendering_with_images(key, images);
                                if needs_crop {
                                    self.store.regenerate_rendering_for_stroke_threaded(
                                        self.engine_tasks_tx(),
                                        key,
                                        current,
                                        image_scale,
                                    );
                                }
                            }
                            widget_flags.redraw = true;
                        }
                        RenderCompState::Dirty => {
                            // If the state was flagged dirty in the meantime,
                            // it is expected that retriggering rendering will be handled elsewhere
                        }
                    }
                }
            }
            EngineTask::AppendImagesToStroke { key, images } => {
                self.store.append_rendering_images(key, images);
                widget_flags.redraw = true;
            }
            EngineTask::BlinkTypewriterCursor => {
                if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
                    typewriter.toggle_cursor_visibility();
                    widget_flags.redraw = true;
                }
            }
            EngineTask::Zoom(zoom) => {
                widget_flags |= self.camera.zoom_temporarily_to(1.0) | self.camera.zoom_to(zoom);

                let all_strokes = self.store.stroke_keys_unordered();
                self.store.set_rendering_dirty_for_strokes(&all_strokes);
                widget_flags |= self.doc_resize_autoexpand()
                    | self.background_rendering_regenerate()
                    | self.update_rendering_current_viewport();
            }
            EngineTask::Quit => {
                widget_flags |= self.set_active(false);
                quit = true;
            }
        }

        (widget_flags, quit)
    }

    /// Handle a pen event.
    pub fn handle_pen_event(
        &mut self,
        event: PenEvent,
        pen_mode: Option<PenMode>,
        now: Instant,
    ) -> (EventPropagation, WidgetFlags) {
        self.penholder
            .handle_pen_event(event, pen_mode, now, &mut engine_view_mut!(self))
    }

    /// Handle a pressed shortcut key.
    pub fn handle_pressed_shortcut_key(
        &mut self,
        shortcut_key: ShortcutKey,
        now: Instant,
    ) -> (EventPropagation, WidgetFlags) {
        self.penholder
            .handle_pressed_shortcut_key(shortcut_key, now, &mut engine_view_mut!(self))
    }

    /// Change the pen style.
    pub fn change_pen_style(&mut self, new_style: PenStyle) -> WidgetFlags {
        self.penholder
            .change_style(new_style, &mut engine_view_mut!(self))
    }

    /// Change the pen style (temporary) override.
    pub fn change_pen_style_override(
        &mut self,
        new_style_override: Option<PenStyle>,
    ) -> WidgetFlags {
        self.penholder
            .change_style_override(new_style_override, &mut engine_view_mut!(self))
    }

    /// Change the pen mode. Relevant for stylus input.
    pub fn change_pen_mode(&mut self, pen_mode: PenMode) -> WidgetFlags {
        self.penholder
            .change_pen_mode(pen_mode, &mut engine_view_mut!(self))
    }

    /// Reinstall the pen in the current style.
    pub fn reinstall_pen_current_style(&mut self) -> WidgetFlags {
        self.penholder
            .reinstall_pen_current_style(&mut engine_view_mut!(self))
    }

    /// Set the engine active or inactive.
    pub fn set_active(&mut self, active: bool) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if active {
            widget_flags |= self.reinstall_pen_current_style()
                | self.background_rendering_regenerate()
                | self.update_content_rendering_current_viewport();
            widget_flags.view_modified = true;
        } else {
            widget_flags |= self.clear_rendering() | self.penholder.deinit_current_pen();
        }
        widget_flags
    }

    /// Generate bounds for each page on the document which contains content.
    pub fn pages_bounds_w_content(&self, split_order: SplitOrder) -> Vec<Aabb> {
        if self.document.config.layout == Layout::FixedSize {
            return self.document.pages_bounds(split_order);
        }
        let doc_bounds = self.document.bounds();
        let keys = self.store.stroke_keys_as_rendered();

        let strokes_bounds = self.store.strokes_bounds(&keys);

        let pages_bounds = doc_bounds
            .split_extended_origin_aligned(self.document.config.format.size(), split_order)
            .into_iter()
            .filter(|page_bounds| {
                // Filter the pages out that don't intersect with any stroke
                strokes_bounds.iter().any(|stroke_bounds| {
                    stroke_bounds.intersects_w_tolerance(
                        page_bounds,
                        Self::STROKE_BOUNDS_INTERSECTION_TOLERANCE,
                    )
                })
            })
            .collect::<Vec<Aabb>>();

        if pages_bounds.is_empty() {
            // If no page has content, return the origin page
            vec![Aabb::new(Vector2::ZERO, self.document.config.format.size())]
        } else {
            pages_bounds
        }
    }

    /// Generates bounds which contain all pages on the doc with content, extended to fit the current format.
    pub fn bounds_w_content_extended(&self) -> Option<Aabb> {
        let pages_bounds = self.pages_bounds_w_content(SplitOrder::default());

        if pages_bounds.is_empty() {
            return None;
        }

        Some(
            pages_bounds
                .into_iter()
                .fold(Aabb::new_invalid(), |prev, next| prev.merged(&next)),
        )
    }

    /// First zoom temporarily and then permanently after a timeout.
    ///
    /// Repeated calls to this function reset the timeout.
    pub fn zoom_w_timeout(&mut self, zoom: f64) -> WidgetFlags {
        let widget_flags =
            self.camera
                .zoom_w_timeout(zoom, self.tasks_tx.clone(), self.document.config.layout);
        self.rerender_diagram_for_zoom();
        widget_flags
    }

    fn rerender_diagram_for_zoom(&mut self) {
        // shortcut: rendered on the UI thread, which a diagram of hundreds of items would feel.
        const MAX_ITEMS: usize = 200;
        let keys: Vec<StrokeKey> = self
            .store
            .stroke_keys_as_rendered_intersecting_bounds(self.camera.viewport())
            .into_iter()
            .filter(|&key| {
                matches!(
                    self.store.get_stroke_ref(key),
                    Some(Stroke::DiagramNode(_) | Stroke::DiagramConnector(_))
                )
            })
            .collect();
        if keys.len() <= MAX_ITEMS {
            self.store.regenerate_rendering_for_strokes(
                &keys,
                self.camera.viewport(),
                self.camera.total_zoom() * self.camera.scale_factor(),
            );
        }
    }

    pub fn set_scale_factor(&mut self, scale_factor: f64) -> WidgetFlags {
        self.store
            .set_rendering_dirty_for_strokes(&self.store.stroke_keys_as_rendered());
        self.camera.set_scale_factor(scale_factor)
            | self.background_rendering_regenerate()
            | self.update_content_rendering_current_viewport()
    }

    /// Resizes the doc to the format and to fit all strokes.
    ///
    /// Background rendering then needs to be updated.
    pub fn doc_resize_to_fit_content(&mut self) -> WidgetFlags {
        let widget_flags = self
            .document
            .resize_to_fit_content(&self.store, &self.camera);
        widget_flags | self.update_rendering_current_viewport()
    }

    pub fn return_to_origin(&mut self, parent_width: Option<f64>) -> WidgetFlags {
        let zoom = self.camera.zoom();
        let new_offset = if let Some(parent_width) = parent_width {
            if self.document.config.format.width() * zoom <= parent_width {
                Vector2::new(
                    (self.document.config.format.width() * 0.5 * zoom) - parent_width * 0.5,
                    -Document::SHADOW_WIDTH * zoom,
                )
            } else {
                // If the zoomed format width is larger than the displayed surface, we zoom to a fixed origin
                Vector2::new(
                    -Document::SHADOW_WIDTH * zoom,
                    -Document::SHADOW_WIDTH * zoom,
                )
            }
        } else {
            Vector2::new(
                -Document::SHADOW_WIDTH * zoom,
                -Document::SHADOW_WIDTH * zoom,
            )
        };
        self.camera_set_offset_expand(new_offset)
    }

    /// Resize the doc when in autoexpanding layouts. called e.g. when finishing a new stroke.
    ///
    /// Background rendering then needs to be updated.
    pub fn doc_resize_autoexpand(&mut self) -> WidgetFlags {
        let widget_flags = self.document.resize_autoexpand(&self.store, &self.camera);
        widget_flags | self.update_rendering_current_viewport()
    }

    /// Expand the doc to the camera when in autoexpanding layouts. called e.g. when dragging with touch.
    ///
    /// Background and content rendering then need to be updated.
    pub fn doc_expand_autoexpand(&mut self) -> WidgetFlags {
        self.document.expand_autoexpand(&self.camera, &self.store)
    }

    /// Page ownership follows the stroke center so crossing ink stays intact.
    pub fn insert_fixed_page(&mut self, duplicate: bool) -> WidgetFlags {
        let h = self.document.config.format.height();
        if self.document.config.layout != Layout::FixedSize || h <= 0. {
            return WidgetFlags::default();
        }
        let current = (self.camera.viewport().center().y / h)
            .floor()
            .max(0.)
            .min((self.document.height / h).round() - 1.);
        let keys = self.store.stroke_keys_as_rendered();
        self.store.set_selected_keys(&keys, false);
        let mut moved = Vec::new();
        let mut copies = Vec::new();
        for key in keys {
            let Some(stroke) = self.store.get_stroke_ref(key) else {
                continue;
            };
            let page = (stroke.bounds().center().y / h).floor();
            if page > current || (!duplicate && page == current) {
                moved.push(key);
            } else if duplicate && page == current {
                let layer = self.store.layer(key);
                copies.push(self.store.insert_stroke(stroke.clone(), layer));
            }
        }
        if !copies.is_empty() {
            self.remap_duplicate_ids(&copies);
            moved.extend(copies);
        }
        let delta = Vector2::new(0., h);
        self.store.translate_strokes(&moved, delta);
        self.store.translate_strokes_images(&moved, delta);
        let mut flags = self.doc_add_page_fixed_size() | self.current_pen_update_state();
        flags.store_modified = true;
        flags
    }

    /// Add a page to the document when in fixed size layout.
    ///
    /// Document layout must be set to fixed-size.
    pub fn doc_add_page_fixed_size(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        let before = self.document.height;
        if self.document.add_page_fixed_size() {
            widget_flags |= self.store.record_page_resize(before, self.document.height);
            widget_flags |= self.update_rendering_current_viewport();
            widget_flags.resize = true;
        }
        widget_flags
    }

    /// Remove a page from the document when in fixed size layout.
    ///
    /// Document layout must be set to fixed-size.
    pub fn doc_remove_page_fixed_size(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        let page_height = self.document.config.format.height();
        if self.document.config.layout != Layout::FixedSize
            || page_height <= 0.
            || self.document.height <= page_height
        {
            return widget_flags;
        }
        let current_page = (self.camera.viewport().center().y / page_height)
            .floor()
            .max(0.)
            .min((self.document.height / page_height).ceil() - 1.);
        let keys = self.store.stroke_keys_as_rendered();
        let mut removed = Vec::new();
        let mut shifted = Vec::new();
        for key in keys {
            let Some(stroke) = self.store.get_stroke_ref(key) else {
                continue;
            };
            let page = (stroke.bounds().center().y / page_height).floor();
            if page == current_page {
                removed.push(key);
            } else if page > current_page {
                shifted.push(key);
            }
        }
        self.store.set_trashed_keys(&removed, true);
        let delta = Vector2::new(0., -page_height);
        self.store.translate_strokes(&shifted, delta);
        self.store.translate_strokes_images(&shifted, delta);
        let before = self.document.height;
        if self.document.remove_page_fixed_size() {
            widget_flags |= self.store.record_page_resize(before, self.document.height)
                | self.camera_set_offset(self.camera.offset())
                | self.current_pen_update_state()
                | self.update_rendering_current_viewport();
            widget_flags.resize = true;
            widget_flags.store_modified = true;
        }
        widget_flags
    }

    /// Update the viewport offset of the camera, clamped to mins and maxs values depending on the document layout.
    ///
    /// Background and content rendering then need to be updated.
    pub fn camera_set_offset(&mut self, offset: Vector2) -> WidgetFlags {
        self.camera.set_offset(offset, &self.document)
    }

    /// Update the viewport offset of the camera, clamped to mins and maxs values depending on the document layout.
    ///
    /// Expands the document when in autoexpanding layouts.
    ///
    /// Background and content rendering then need to be updated.
    pub fn camera_set_offset_expand(&mut self, offset: Vector2) -> WidgetFlags {
        let widget_flags = self.camera.set_offset(offset, &self.document);
        widget_flags | self.doc_expand_autoexpand()
    }

    /// Update the viewport size of the camera.
    ///
    /// Background and content rendering then need to be updated.
    pub fn camera_set_size(&mut self, size: Vector2) -> WidgetFlags {
        self.camera.set_size(size)
    }

    /// The minimum and maximum surface bounds (document including overshoot) in surface coordinate space.
    pub fn camera_surface_mins_maxs(&self) -> (Vector2, Vector2) {
        self.camera.surface_mins_maxs(&self.document)
    }

    /// Update the current pen with the current engine state.
    ///
    /// Needs to be called when the engine state was changed outside of pen events.
    /// ( e.g. trash all strokes, set strokes selected, etc. )
    pub fn current_pen_update_state(&mut self) -> WidgetFlags {
        self.penholder
            .current_pen_update_state(&mut engine_view_mut!(self))
    }

    /// Fetch clipboard content from the current pen.
    #[allow(clippy::type_complexity)]
    pub fn fetch_clipboard_content(
        &self,
    ) -> oneshot::Receiver<anyhow::Result<(Vec<(Vec<u8>, String)>, WidgetFlags)>> {
        let selection = self.store.selection_keys_w_connectors();
        if !selection.is_empty() {
            let stroke_content = self.store.fetch_stroke_content(&selection);
            return spawn_stroke_content_clipboard(stroke_content, WidgetFlags::default());
        }
        self.penholder.fetch_clipboard_content(&engine_view!(self))
    }

    /// Cut clipboard content from the current pen, or from any selected strokes in the store.
    #[allow(clippy::type_complexity)]
    pub fn cut_clipboard_content(
        &mut self,
    ) -> oneshot::Receiver<anyhow::Result<(Vec<(Vec<u8>, String)>, WidgetFlags)>> {
        let selection = self.store.selection_keys_w_connectors();
        if !selection.is_empty() {
            let stroke_content = self.store.cut_stroke_content(&selection);
            let mut widget_flags = self.current_pen_update_state()
                | self.finish_temporary_selector()
                | self.store.record(Instant::now())
                | self.update_rendering_current_viewport();
            widget_flags.store_modified = true;
            widget_flags.redraw = true;
            return spawn_stroke_content_clipboard(stroke_content, widget_flags);
        }
        self.penholder
            .cut_clipboard_content(&mut engine_view_mut!(self))
    }

    pub fn set_doc_layout(&mut self, layout: Layout) -> WidgetFlags {
        if self.document.config.layout != layout {
            self.document.config.layout = layout;
            self.doc_resize_to_fit_content()
        } else {
            self.doc_resize_autoexpand()
        }
    }

    pub fn select_all_strokes(&mut self) -> WidgetFlags {
        let widget_flags = self.change_pen_style(PenStyle::Selector);
        self.store
            .set_selected_keys(&self.store.stroke_keys_as_rendered(), true);
        widget_flags
            | self.current_pen_update_state()
            | self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    /// Clears a temporary selector override once no strokes remain selected.
    fn finish_temporary_selector(&mut self) -> WidgetFlags {
        let base_style = self.penholder.current_pen_style(&engine_view!(self));
        if self.current_pen_style_w_override() == PenStyle::Selector
            && base_style != PenStyle::Selector
            && self.nothing_selected()
        {
            self.change_pen_style_override(None)
        } else {
            WidgetFlags::default()
        }
    }

    pub fn deselect_all_strokes(&mut self) -> WidgetFlags {
        self.store
            .set_selected_keys(&self.store.selection_keys_as_rendered(), false);
        self.current_pen_update_state()
            | self.finish_temporary_selector()
            | self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    pub fn select_with_bounds(
        &mut self,
        bounds: Aabb,
        collision: SelectionCollision,
    ) -> WidgetFlags {
        let select = match collision {
            SelectionCollision::Contains => self.store.stroke_keys_as_rendered_in_bounds(bounds),
            SelectionCollision::Intersects => self
                .store
                .stroke_keys_as_rendered_intersecting_bounds(bounds),
        };
        self.store.set_selected_keys(&select, true);
        self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    pub fn duplicate_selection(&mut self) -> WidgetFlags {
        let new_selected = self.store.duplicate_selection();
        self.remap_duplicate_ids(&new_selected);
        self.store.update_geometry_for_strokes(&new_selected);
        self.current_pen_update_state()
            | self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    fn remap_duplicate_ids(&mut self, new_selected: &[StrokeKey]) {
        // Remap DiagramIds on duplicated DiagramNodes & DiagramConnectors so duplicates are independent
        // and never collide in widget IDs or connector lookups.
        let mut id_map = std::collections::HashMap::new();
        for &key in new_selected {
            if let Some(Stroke::DiagramNode(node)) = self.store.get_stroke_mut(key) {
                let new_id = crate::diagram::DiagramId::new();
                id_map.insert(node.id, new_id);
                node.id = new_id;
            }
        }
        if !id_map.is_empty()
            || new_selected.iter().any(|&k| {
                matches!(
                    self.store.get_stroke_ref(k),
                    Some(Stroke::DiagramConnector(_))
                )
            })
        {
            let lookup = crate::diagram::ops::collect_diagram_nodes(&self.store);
            for &key in new_selected {
                if let Some(Stroke::DiagramConnector(conn)) = self.store.get_stroke_mut(key) {
                    conn.id = crate::diagram::DiagramId::new();
                    if let crate::diagram::ConnectorEndpoint::Attached { node_id, .. } =
                        &mut conn.start
                    {
                        if let Some(&mapped) = id_map.get(node_id) {
                            *node_id = mapped;
                        }
                    }
                    if let crate::diagram::ConnectorEndpoint::Attached { node_id, .. } =
                        &mut conn.end
                    {
                        if let Some(&mapped) = id_map.get(node_id) {
                            *node_id = mapped;
                        }
                    }
                    conn.recompute_route(|id| lookup.get(&id));
                }
            }
            crate::diagram::ops::reroute_all_connectors(&mut self.store);
        }
    }

    pub fn trash_selection(&mut self) -> WidgetFlags {
        let selection_keys = self.store.selection_keys_as_rendered();
        self.store.set_trashed_keys(&selection_keys, true);
        self.current_pen_update_state()
            | self.finish_temporary_selector()
            | self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    pub fn nothing_selected(&self) -> bool {
        self.store.selection_keys_unordered().is_empty()
    }

    pub fn change_selection_stroke_colors(&mut self, stroke_color: Color) -> WidgetFlags {
        self.store
            .change_stroke_colors(&self.store.selection_keys_as_rendered(), stroke_color)
            | self.record(Instant::now())
            | self.update_content_rendering_current_viewport()
    }

    pub fn change_selection_fill_colors(&mut self, fill_color: Color) -> WidgetFlags {
        self.store
            .change_fill_colors(&self.store.selection_keys_as_rendered(), fill_color)
            | self.record(Instant::now())
            | self.update_content_rendering_current_viewport()
    }

    pub fn invert_selection_colors(&mut self) -> WidgetFlags {
        self.store
            .invert_color_brightness(&self.store.selection_keys_as_rendered())
            | self.record(Instant::now())
            | self.update_content_rendering_current_viewport()
    }

    pub fn text_selection_change_style<F>(&mut self, modify_func: F) -> WidgetFlags
    where
        F: FnOnce(&mut TextStyle),
    {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            widget_flags |= typewriter
                .change_text_style_in_modifying_stroke(modify_func, &mut engine_view_mut!(self))
        }
        widget_flags
    }

    pub fn text_selection_remove_attributes(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            widget_flags |=
                typewriter.remove_text_attributes_current_selection(&mut engine_view_mut!(self))
        }
        widget_flags
    }

    pub fn text_select_closest_word(&mut self) {
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            typewriter.select_closest_word(&mut engine_view_mut!(self))
        }
    }

    pub fn text_select_closest_line(&mut self) {
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            typewriter.select_closest_line(&mut engine_view_mut!(self))
        }
    }

    pub fn text_selection_toggle_attribute(
        &mut self,
        text_attribute: TextAttribute,
    ) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            widget_flags |= typewriter.toggle_text_attribute_current_selection(
                text_attribute,
                &mut engine_view_mut!(self),
            )
        }
        widget_flags
    }

    pub fn text_selection_add_attribute(&mut self, text_attribute: TextAttribute) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            widget_flags |= typewriter
                .add_text_attribute_current_selection(text_attribute, &mut engine_view_mut!(self))
        }
        widget_flags
    }

    pub fn text_change_color(&mut self, color: Color) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            if typewriter.selection_range().is_some() {
                widget_flags |= typewriter.replace_text_attribute_current_selection(
                    TextAttribute::TextColor(color),
                    &mut engine_view_mut!(self),
                )
            } else {
                widget_flags |= typewriter.change_text_style_in_modifying_stroke(
                    |style| style.color = color,
                    &mut engine_view_mut!(self),
                )
            }
        }
        widget_flags
    }

    /// Switches to the text tool, ready to type at `pos`.
    pub fn start_text_at(&mut self, pos: Vector2) -> WidgetFlags {
        let widget_flags =
            self.change_pen_style(PenStyle::Typewriter) | self.change_pen_style_override(None);
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            typewriter.start_at(pos);
        }
        widget_flags
    }

    /// Applies the configured font to the text box being edited.
    pub fn text_apply_config_font(&mut self) -> WidgetFlags {
        let font = self
            .config
            .read()
            .pens_config
            .typewriter_config
            .text_style
            .clone();
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            widget_flags |= typewriter.change_text_style_in_modifying_stroke(
                |style| {
                    style.font_size = font.font_size;
                    style.font_family = font.font_family;
                },
                &mut engine_view_mut!(self),
            );
        }
        widget_flags
    }

    /// Handle a requested animation frame.
    ///
    /// Can request another frame using `EngineViewMut#animation.claim_frame()`.
    pub fn handle_animation_frame(&mut self) {
        self.penholder
            .handle_animation_frame(&mut engine_view_mut!(self));
    }

    pub fn current_pen_style_w_override(&self) -> PenStyle {
        self.penholder
            .current_pen_style_w_override(&engine_view!(self))
    }

    // ---- P2P Collaboration & Diagram Facade ----

    pub fn set_collab_change_feed(&mut self, enabled: bool) {
        self.store.set_change_feed_enabled(enabled);
    }

    pub fn drain_stroke_changes(&mut self) -> Vec<crate::store::StrokeChange> {
        self.store.drain_changes()
    }

    pub fn collab_stroke_keys(&self) -> Vec<StrokeKey> {
        self.store.stroke_keys_as_rendered()
    }

    pub fn collab_selection_keys(&self) -> Vec<StrokeKey> {
        self.store.selection_keys_unordered()
    }

    pub fn collab_get_stroke(&self, key: StrokeKey) -> Option<&Stroke> {
        self.store.get_stroke_ref(key)
    }

    pub fn collab_insert_stroke(
        &mut self,
        stroke: Stroke,
        layer: Option<crate::store::chrono_comp::StrokeLayer>,
    ) -> StrokeKey {
        self.store
            .with_suppressed_changes(|s| s.insert_stroke(stroke, layer))
    }

    /// Translates a remote stroke in place and shifts its rendered images without re-rendering.
    pub fn collab_translate_stroke(&mut self, key: StrokeKey, offset: Vector2) -> bool {
        self.store.with_suppressed_changes(|s| {
            let Some(stroke) = s.get_stroke_mut(key) else {
                return false;
            };
            rnote_compose::Transformable::translate(stroke, offset);
            s.update_geometry_for_stroke_keep_rendering(key);
            s.translate_strokes_images(&[key], offset);
            true
        })
    }

    /// Appends segments to a remote brush stroke and renders only the new segments.
    pub fn collab_append_brush_segments(
        &mut self,
        key: StrokeKey,
        segments: Vec<rnote_compose::penpath::Segment>,
    ) -> bool {
        if segments.is_empty() {
            return false;
        }
        let n_segments = segments.len();
        let viewport = self.camera.viewport();
        let image_scale = self.camera.image_scale();
        let tasks_tx = self.tasks_tx.clone();
        self.store.with_suppressed_changes(|s| {
            if !s.append_brush_segments(key, segments) {
                return false;
            }
            s.append_rendering_last_segments(tasks_tx, key, n_segments, viewport, image_scale);
            true
        })
    }

    /// Replaces the stroke. Returns true if it only moved, in which case the existing rendering was
    /// translated along and needs no regeneration.
    pub fn collab_replace_stroke(&mut self, key: StrokeKey, stroke: Stroke) -> bool {
        self.store.with_suppressed_changes(|s| {
            let Some(slot) = s.get_stroke_mut(key) else {
                return false;
            };
            let offset = stroke.bounds().mins - slot.bounds().mins;
            let moved = offset != Vector2::ZERO && {
                let mut probe = slot.clone();
                rnote_compose::Transformable::translate(&mut probe, offset);
                matches!(
                    (serde_json::to_vec(&probe), serde_json::to_vec(&stroke)),
                    (Ok(a), Ok(b)) if a == b
                )
            };
            *slot = stroke;
            if moved {
                s.update_geometry_for_stroke_keep_rendering(key);
                s.translate_strokes_images(&[key], offset);
            } else {
                s.update_geometry_for_stroke(key);
            }
            moved
        })
    }

    pub fn collab_remove_stroke(&mut self, key: StrokeKey) {
        self.store.with_suppressed_changes(|s| {
            let _ = s.remove_stroke(key);
        });
    }

    pub fn collab_clear(&mut self) -> WidgetFlags {
        let prev = self.store.set_suppress_changes(true);
        let flags = self.clear();
        self.store.set_suppress_changes(prev);
        flags
    }

    pub fn collab_regenerate_strokes(&mut self, keys: Vec<StrokeKey>) {
        // Supersedes renders already in flight, whose results are then discarded as stale.
        self.store.set_rendering_dirty_for_strokes(&keys);
        self.store.regenerate_rendering_for_strokes_threaded(
            self.tasks_tx.clone(),
            &keys,
            self.camera.viewport(),
            self.camera.image_scale(),
        );
    }

    pub fn collab_regenerate_viewport(&mut self) {
        self.store.regenerate_rendering_in_viewport_threaded(
            self.tasks_tx.clone(),
            false,
            self.camera.viewport(),
            self.camera.image_scale(),
        );
    }

    /// Snapshot of all diagram nodes (key, id, bounds, selected, label) in render order.
    pub fn diagram_nodes_snapshot(
        &self,
    ) -> (
        Vec<(StrokeKey, crate::diagram::DiagramId, Aabb, bool, String)>,
        usize,
    ) {
        let mut nodes = Vec::new();
        let mut selected_connectors = 0usize;
        let mut diagram_keys = self.store.stroke_keys_unordered();
        diagram_keys.retain(|&key| {
            matches!(
                self.store.get_stroke_ref(key),
                Some(Stroke::DiagramNode(_) | Stroke::DiagramConnector(_))
            )
        });
        self.store.sort_keys_chrono(&mut diagram_keys);
        for key in diagram_keys {
            let selected = self.store.selected(key).unwrap_or(false);
            let Some(stroke) = self.store.get_stroke_ref(key) else {
                continue;
            };
            match stroke {
                Stroke::DiagramNode(node) => {
                    nodes.push((key, node.id, node.bounds, selected, node.label.clone()));
                }
                Stroke::DiagramConnector(_) => {
                    if selected {
                        selected_connectors += 1;
                    }
                }
                _ => {}
            }
        }
        (nodes, selected_connectors)
    }

    pub fn diagram_insert_node(&mut self, node: crate::diagram::DiagramNode) -> StrokeKey {
        let prev = self.store.selection_keys_unordered();
        self.store.set_selected_keys(&prev, false);
        let key = self.store.insert_stroke(Stroke::DiagramNode(node), None);
        self.store.set_selected(key, true);
        self.diagram_refresh_keys(vec![key]);
        key
    }

    pub fn diagram_insert_connector(
        &mut self,
        mut conn: crate::diagram::DiagramConnector,
    ) -> StrokeKey {
        let nodes = crate::diagram::ops::collect_diagram_nodes(&self.store);
        conn.recompute_route(|id| nodes.get(&id));
        let key = self
            .store
            .insert_stroke(Stroke::DiagramConnector(conn), None);
        self.diagram_refresh_keys(vec![key]);
        key
    }

    pub fn diagram_insert_batch(
        &mut self,
        nodes: Vec<crate::diagram::DiagramNode>,
        connectors: Vec<crate::diagram::DiagramConnector>,
    ) {
        for n in nodes {
            self.store.insert_stroke(Stroke::DiagramNode(n), None);
        }
        let lookup = crate::diagram::ops::collect_diagram_nodes(&self.store);
        for mut c in connectors {
            c.recompute_route(|id| lookup.get(&id));
            self.store.insert_stroke(Stroke::DiagramConnector(c), None);
        }
        self.collab_regenerate_viewport();
    }

    fn diagram_refresh_keys(&mut self, keys: Vec<StrokeKey>) {
        if keys.is_empty() {
            return;
        }
        self.store.update_geometry_for_strokes(&keys);
        // Not threaded: during drags an older render could finish last and stay on screen.
        // Use total_zoom so edits right after a scroll-zoom stay crisp at the active zoom level.
        self.store.regenerate_rendering_for_strokes(
            &keys,
            self.camera.viewport(),
            self.camera.total_zoom() * self.camera.scale_factor(),
        );
    }

    pub fn diagram_mutate_selected_nodes(
        &mut self,
        mut f: impl FnMut(&mut crate::diagram::DiagramNode),
    ) {
        let sel = self.store.selection_keys_unordered();
        let mut mutated = Vec::new();
        for key in sel {
            if let Some(Stroke::DiagramNode(node)) = self.store.get_stroke_mut(key) {
                f(node);
                mutated.push(key);
            }
        }
        for &key in &mutated {
            self.diagram_grow_to_fit(key);
        }
        self.diagram_refresh_keys(mutated);
    }

    pub fn diagram_mutate_selected_connectors(
        &mut self,
        mut f: impl FnMut(&mut crate::diagram::DiagramConnector),
    ) {
        let sel = self.store.selection_keys_unordered();
        let lookup = crate::diagram::ops::collect_diagram_nodes(&self.store);
        let mut mutated = Vec::new();
        for key in sel {
            if let Some(Stroke::DiagramConnector(conn)) = self.store.get_stroke_mut(key) {
                f(conn);
                conn.recompute_route(|id| lookup.get(&id));
                mutated.push(key);
            }
        }
        self.diagram_refresh_keys(mutated);
    }

    pub fn diagram_align_selected(&mut self, mode: crate::diagram::AlignMode) {
        let sel = self.store.selection_keys_unordered();
        let mut keys = crate::diagram::ops::align_store_nodes(&mut self.store, &sel, mode);
        keys.extend(sel);
        self.diagram_refresh_keys(keys);
    }

    pub fn diagram_distribute_selected(&mut self, axis: crate::diagram::DistributeAxis) {
        let sel = self.store.selection_keys_unordered();
        let mut keys = crate::diagram::ops::distribute_store_nodes(&mut self.store, &sel, axis);
        keys.extend(sel);
        self.diagram_refresh_keys(keys);
    }

    pub fn diagram_quick_add(
        &mut self,
        source_id: crate::diagram::DiagramId,
        port: crate::diagram::PortId,
        kind: crate::diagram::DiagramShapeKind,
        gap: f64,
    ) -> bool {
        let added = crate::diagram::ops::quick_add_connected_node(
            &mut self.store,
            source_id,
            port,
            kind,
            gap,
        );
        let Some((node_key, ..)) = added else {
            return false;
        };
        // Selected, so the next click on a dot continues from here.
        self.diagram_select_single(node_key);
        self.collab_regenerate_viewport();
        true
    }

    pub fn diagram_resize_node(&mut self, key: StrokeKey, new_bounds: Aabb) {
        let rerouted =
            crate::diagram::ops::resize_node_and_reroute(&mut self.store, key, new_bounds);
        let mut keys = vec![key];
        keys.extend(rerouted);
        self.diagram_refresh_keys(keys);
    }

    /// Resizes a standalone `TextStroke` from Diagram/Chart mode by scaling its font size
    /// proportionally to the dragged height and updating its wrap width and origin.
    pub fn diagram_resize_text(
        &mut self,
        key: StrokeKey,
        new_bounds: Aabb,
        orig_bounds: Aabb,
        orig_font_size: f64,
    ) {
        if let Some(Stroke::TextStroke(textstroke)) = self.store.get_stroke_mut(key) {
            let orig_h = orig_bounds.extents().y.max(1.0);
            let scale = (new_bounds.extents().y / orig_h).clamp(0.2, 8.0);
            let new_font_size = (orig_font_size * scale).clamp(8.0, 256.0);
            textstroke.text_style.font_size = new_font_size;
            textstroke
                .text_style
                .set_max_width(Some(new_bounds.extents().x.max(24.0)));
            textstroke.affine.translation = new_bounds.mins;
            self.diagram_refresh_keys(vec![key]);
        }
    }

    pub fn diagram_move_nodes(&mut self, keys: &[StrokeKey], delta: Vector2) {
        let mut touched = keys.to_vec();
        touched.extend(crate::diagram::ops::move_nodes_and_reroute(
            &mut self.store,
            keys,
            delta,
        ));
        let ink: Vec<StrokeKey> = keys
            .iter()
            .copied()
            .filter(|&k| !matches!(self.store.get_stroke_ref(k), Some(Stroke::DiagramNode(_))))
            .collect();
        if !ink.is_empty() {
            self.store.translate_strokes(&ink, delta);
            self.store.translate_strokes_images(&ink, delta);
        }
        // Arrows inside the selection move along, bends and free ends included.
        let nodes = crate::diagram::ops::collect_diagram_nodes(&self.store);
        for key in self.store.selection_keys_w_connectors() {
            if let Some(Stroke::DiagramConnector(conn)) = self.store.get_stroke_mut(key) {
                rnote_compose::Transformable::translate(conn, delta);
                conn.recompute_route(|id| nodes.get(&id));
                touched.push(key);
            }
        }
        self.diagram_refresh_keys(touched);
    }

    pub fn diagram_snap_guides(
        &self,
        moving_keys: &[StrokeKey],
        candidate_bounds: Aabb,
        threshold: f64,
    ) -> crate::diagram::SnapResult {
        crate::diagram::ops::compute_store_snap_guides(
            &self.store,
            candidate_bounds,
            moving_keys,
            threshold,
        )
    }

    /// ID, whether it is a connector, and the editable text of a diagram item.
    pub fn diagram_label(
        &self,
        key: StrokeKey,
        slot: crate::diagram::LabelPlacement,
    ) -> Option<(crate::diagram::DiagramId, bool, String)> {
        match self.store.get_stroke_ref(key)? {
            Stroke::DiagramNode(n) if !n.secondary_label.is_empty() => {
                Some((n.id, false, format!("{}\n{}", n.label, n.secondary_label)))
            }
            Stroke::DiagramNode(n) => Some((n.id, false, n.label.clone())),
            Stroke::DiagramConnector(c) => Some((c.id, true, c.label_at(slot).to_string())),
            _ => None,
        }
    }

    /// Caret and selection of `cursor` (`[caret, anchor]` character indices) in the drawn label.
    pub fn diagram_label_caret(
        &self,
        key: StrokeKey,
        slot: crate::diagram::LabelPlacement,
        cursor: [usize; 2],
    ) -> Option<crate::diagram::render::LabelCaret> {
        crate::diagram::render::label_caret(self.store.get_stroke_ref(key)?, slot, cursor)
    }

    /// Character index of the drawn label closest to `pos`.
    pub fn diagram_label_hit(
        &self,
        key: StrokeKey,
        slot: crate::diagram::LabelPlacement,
        pos: Vector2,
    ) -> Option<usize> {
        crate::diagram::render::label_hit(self.store.get_stroke_ref(key)?, slot, pos)
    }

    pub fn diagram_set_label(
        &mut self,
        id: crate::diagram::DiagramId,
        is_connector: bool,
        slot: crate::diagram::LabelPlacement,
        text: String,
    ) {
        let mut mutated = Vec::new();
        for key in self.store.stroke_keys_as_rendered() {
            let is_target = match self.store.get_stroke_ref(key) {
                Some(Stroke::DiagramNode(n)) => !is_connector && n.id == id,
                Some(Stroke::DiagramConnector(c)) => is_connector && c.id == id,
                _ => false,
            };
            if is_target && let Some(stroke) = self.store.get_stroke_mut(key) {
                match stroke {
                    Stroke::DiagramNode(n) if !is_connector && n.id == id => {
                        if n.shape == crate::diagram::DiagramShapeKind::UmlClass {
                            if let Some((head, body)) = text.split_once('\n') {
                                n.label = head.to_string();
                                n.secondary_label = body.to_string();
                            } else {
                                n.label = text.clone();
                                n.secondary_label.clear();
                            }
                        } else {
                            n.label = text.clone();
                        }
                        mutated.push(key);
                    }
                    Stroke::DiagramConnector(c) if is_connector && c.id == id => {
                        *c.label_at_mut(slot) = text.clone();
                        mutated.push(key);
                    }
                    _ => {}
                }
            }
        }
        for &key in &mutated {
            self.diagram_grow_to_fit(key);
        }
        self.diagram_refresh_keys(mutated);
    }

    /// Grows a shape around its center until its text fits; circles stay round.
    fn diagram_grow_to_fit(&mut self, key: StrokeKey) {
        let Some(Stroke::DiagramNode(node)) = self.store.get_stroke_ref(key) else {
            return;
        };
        let mut extra = crate::diagram::render::label_overflow(node);
        if node.shape == crate::diagram::DiagramShapeKind::Circle {
            extra = Vector2::splat(extra.max_element());
        }
        if extra != Vector2::ZERO {
            let bounds = Aabb::new(
                node.bounds.mins - extra * 0.5,
                node.bounds.maxs + extra * 0.5,
            );
            self.diagram_resize_node(key, bounds);
        }
    }

    /// Returns `(key, id, cached_points)` for every currently selected `DiagramConnector`.
    pub fn diagram_selected_connectors_snapshot(
        &self,
    ) -> Vec<(
        StrokeKey,
        crate::diagram::DiagramId,
        Vec<Vector2>,
        crate::diagram::ConnectorRouting,
    )> {
        let mut out = Vec::new();
        for key in self.store.stroke_keys_as_rendered() {
            if !self.store.selected(key).unwrap_or(false) {
                continue;
            }
            if let Some(Stroke::DiagramConnector(c)) = self.store.get_stroke_ref(key) {
                out.push((key, c.id, c.cached_points.clone(), c.routing));
            }
        }
        out
    }

    /// Detach, re-attach, or move either endpoint of a `DiagramConnector` and immediately re-render it.
    pub fn diagram_update_connector_endpoint(
        &mut self,
        key: StrokeKey,
        is_start: bool,
        endpoint: crate::diagram::ConnectorEndpoint,
    ) {
        let lookup = crate::diagram::ops::collect_diagram_nodes(&self.store);
        if let Some(Stroke::DiagramConnector(conn)) = self.store.get_stroke_mut(key) {
            if is_start {
                conn.start = endpoint;
            } else {
                conn.end = endpoint;
            }
            conn.recompute_route(|id| lookup.get(&id));
            self.diagram_refresh_keys(vec![key]);
        }
    }

    /// Drag segment `index` of an orthogonal connector whose route was `points`.
    pub fn diagram_move_connector_segment(
        &mut self,
        key: StrokeKey,
        points: &[Vector2],
        index: usize,
        to: Vector2,
    ) {
        let lookup = crate::diagram::ops::collect_diagram_nodes(&self.store);
        if let Some(Stroke::DiagramConnector(conn)) = self.store.get_stroke_mut(key) {
            conn.waypoints = crate::diagram::routing::move_segment(points, index, to);
            conn.recompute_route(|id| lookup.get(&id));
            self.diagram_refresh_keys(vec![key]);
        }
    }

    /// Brings the selection to the front, or sends it behind everything else.
    pub fn diagram_z_order(&mut self, to_front: bool) {
        for key in self.store.stroke_keys_as_rendered() {
            if self.store.selected(key) == Some(to_front) {
                self.store.update_chrono_to_last(key);
            }
        }
    }

    /// Moves a connector's `from` label to the start, middle or end slot nearest `point`,
    /// swapping with the label there, and returns the slot it landed in.
    pub fn diagram_move_connector_label(
        &mut self,
        key: StrokeKey,
        from: crate::diagram::LabelPlacement,
        point: Vector2,
    ) -> crate::diagram::LabelPlacement {
        let Some(Stroke::DiagramConnector(conn)) = self.store.get_stroke_mut(key) else {
            return from;
        };
        let to = conn.nearest_label_placement(point);
        if to != from {
            let moved = std::mem::take(conn.label_at_mut(from));
            let displaced = std::mem::replace(conn.label_at_mut(to), moved);
            *conn.label_at_mut(from) = displaced;
            self.diagram_refresh_keys(vec![key]);
        }
        to
    }

    /// Set or clear the single manual bend waypoint on a `DiagramConnector` and immediately re-render it.
    pub fn diagram_set_connector_waypoint(&mut self, key: StrokeKey, waypoint: Option<Vector2>) {
        let lookup = crate::diagram::ops::collect_diagram_nodes(&self.store);
        if let Some(Stroke::DiagramConnector(conn)) = self.store.get_stroke_mut(key) {
            conn.waypoints = waypoint.into_iter().collect();
            conn.recompute_route(|id| lookup.get(&id));
            self.diagram_refresh_keys(vec![key]);
        }
    }

    pub fn diagram_select_single(&mut self, key: StrokeKey) {
        let prev = self.store.selection_keys_unordered();
        if !prev.is_empty() {
            self.store.set_selected_keys(&prev, false);
        }
        self.store.set_selected(key, true);
    }

    pub fn diagram_toggle_select(&mut self, key: StrokeKey) {
        let currently_selected = self.store.selected(key).unwrap_or(false);
        self.store.set_selected(key, !currently_selected);
    }

    pub fn diagram_deselect_all(&mut self) {
        let prev = self.store.selection_keys_unordered();
        if !prev.is_empty() {
            self.store.set_selected_keys(&prev, false);
        }
    }

    pub fn diagram_select_in_rect(&mut self, rect: Aabb) {
        let prev = self.store.selection_keys_unordered();
        if !prev.is_empty() {
            self.store.set_selected_keys(&prev, false);
        }
        let mut to_select = Vec::new();
        for key in self.store.stroke_keys_as_rendered() {
            if !self.store.can_select(key) {
                continue;
            }
            let Some(stroke) = self.store.get_stroke_ref(key) else {
                continue;
            };
            match stroke {
                Stroke::DiagramNode(node) => {
                    if node.bounds().intersects(&rect) {
                        to_select.push(key);
                    }
                }
                Stroke::DiagramConnector(conn) => {
                    let hitboxes = conn.hitboxes();
                    let intersects = if hitboxes.is_empty() {
                        conn.bounds().intersects(&rect)
                    } else {
                        hitboxes.iter().any(|hb| hb.intersects(&rect))
                    };
                    if intersects {
                        to_select.push(key);
                    }
                }
                ink => {
                    if ink.hitboxes().iter().any(|hb| hb.intersects(&rect)) {
                        to_select.push(key);
                    }
                }
            }
        }
        if !to_select.is_empty() {
            self.store.set_selected_keys(&to_select, true);
        }
    }

    /// Hit-tests diagram elements at `doc_pos` returning `(key, is_connector)`.
    /// Checks `DiagramNode`s in reverse render order first, then `DiagramConnector`s by distance.
    pub fn diagram_hit_test(&self, doc_pos: Vector2, tolerance: f64) -> Option<(StrokeKey, bool)> {
        // A locked PDF covers the whole page. It must leave the press free for a marquee.
        let mut rendered = self.store.stroke_keys_as_rendered();
        rendered.retain(|&key| self.store.can_select(key));

        // 1. Check diagram nodes in reverse render order (topmost first).
        for &key in rendered.iter().rev() {
            if let Some(Stroke::DiagramNode(node)) = self.store.get_stroke_ref(key) {
                if node.contains_point(doc_pos) {
                    return Some((key, false));
                }
            }
        }

        // 2. Check diagram connectors in reverse render order, picking closest within tolerance.
        let tol = tolerance.max(0.0);
        let mut best_conn: Option<(StrokeKey, f64)> = None;
        for &key in rendered.iter().rev() {
            if let Some(Stroke::DiagramConnector(conn)) = self.store.get_stroke_ref(key) {
                let threshold = tol + conn.stroke_width * 0.5;
                let dist = conn.distance_to_point(doc_pos);
                if dist <= threshold && best_conn.is_none_or(|(_, best_d)| dist < best_d) {
                    best_conn = Some((key, dist));
                }
            }
        }
        if let Some((key, _)) = best_conn {
            return Some((key, true));
        }

        // 3. Ink and text, topmost first. They move like shapes, so they are not arrows.
        rendered.iter().rev().find_map(|&key| {
            let stroke = self.store.get_stroke_ref(key)?;
            let is_ink = !matches!(stroke, Stroke::DiagramNode(_) | Stroke::DiagramConnector(_));
            (is_ink
                && stroke
                    .hitboxes()
                    .iter()
                    .any(|hb| hb.loosened(tol).contains_local_point(doc_pos)))
            .then_some((key, false))
        })
    }

    /// The selected items that move with a drag: shapes, text and ink, not arrows.
    pub fn diagram_selected_movable_keys(&self) -> Vec<StrokeKey> {
        self.store
            .selection_keys_as_rendered()
            .into_iter()
            .filter(|&k| {
                !matches!(
                    self.store.get_stroke_ref(k),
                    Some(Stroke::DiagramConnector(_))
                )
            })
            .collect()
    }

    /// Bounds of the selected text and ink.
    pub fn diagram_selected_ink_bounds(&self) -> Vec<Aabb> {
        self.store
            .selection_keys_as_rendered()
            .into_iter()
            .filter_map(|k| self.store.get_stroke_ref(k))
            .filter(|s| !matches!(s, Stroke::DiagramNode(_) | Stroke::DiagramConnector(_)))
            .map(|s| s.bounds())
            .collect()
    }

    pub fn diagram_selected_node_keys(&self) -> Vec<StrokeKey> {
        self.store
            .selection_keys_as_rendered()
            .into_iter()
            .filter(|&k| matches!(self.store.get_stroke_ref(k), Some(Stroke::DiagramNode(_))))
            .collect()
    }

    pub fn diagram_selected_style_snapshot(
        &self,
    ) -> Option<(
        Option<crate::diagram::DiagramNode>,
        Option<crate::diagram::DiagramConnector>,
    )> {
        let mut first_node = None;
        let mut first_conn = None;
        for key in self.store.selection_keys_as_rendered() {
            match self.store.get_stroke_ref(key) {
                Some(Stroke::DiagramNode(node)) if first_node.is_none() => {
                    first_node = Some(node.clone());
                }
                Some(Stroke::DiagramConnector(conn)) if first_conn.is_none() => {
                    first_conn = Some(conn.clone());
                }
                _ => {}
            }
            if first_node.is_some() && first_conn.is_some() {
                break;
            }
        }
        if first_node.is_none() && first_conn.is_none() {
            None
        } else {
            Some((first_node, first_conn))
        }
    }

    pub fn diagram_delete_selection_and_orphans(&mut self) -> WidgetFlags {
        let selection_keys = self.store.selection_keys_as_rendered();
        if selection_keys.is_empty() {
            return WidgetFlags::default();
        }

        let mut deleted_node_ids = std::collections::HashSet::new();
        let mut to_trash = std::collections::HashSet::new();
        for &key in &selection_keys {
            to_trash.insert(key);
            if let Some(Stroke::DiagramNode(node)) = self.store.get_stroke_ref(key) {
                deleted_node_ids.insert(node.id);
            }
        }

        if !deleted_node_ids.is_empty() {
            for key in self.store.stroke_keys_as_rendered() {
                if let Some(Stroke::DiagramConnector(conn)) = self.store.get_stroke_ref(key) {
                    let start_orphan = conn
                        .start
                        .attached_node_id()
                        .is_some_and(|id| deleted_node_ids.contains(&id));
                    let end_orphan = conn
                        .end
                        .attached_node_id()
                        .is_some_and(|id| deleted_node_ids.contains(&id));
                    if start_orphan || end_orphan {
                        to_trash.insert(key);
                    }
                }
            }
        }

        let trash_keys: Vec<StrokeKey> = to_trash.into_iter().collect();
        self.store.set_selected_keys(&trash_keys, false);
        self.store.set_trashed_keys(&trash_keys, true);

        let mut flags = self.current_pen_update_state()
            | self.finish_temporary_selector()
            | self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport();
        flags.redraw = true;
        flags.store_modified = true;
        flags
    }
}

/// Serializes `StrokeContent` to clipboard MIME payloads (`StrokeContent`, `image/svg+xml`, `image/png`)
/// on a background rayon thread so pasting into external chat apps gives a crisp PNG image while
/// pasting inside Rnote restores native editable strokes & diagram elements.
#[allow(clippy::type_complexity)]
fn spawn_stroke_content_clipboard(
    stroke_content: StrokeContent,
    widget_flags: WidgetFlags,
) -> oneshot::Receiver<anyhow::Result<(Vec<(Vec<u8>, String)>, WidgetFlags)>> {
    let (sender, receiver) =
        oneshot::channel::<anyhow::Result<(Vec<(Vec<u8>, String)>, WidgetFlags)>>();
    rayon::spawn(move || {
        let result = move || {
            let mut clipboard_content = Vec::with_capacity(3);
            let stroke_content_svg = stroke_content.gen_svg(
                false,
                false,
                false,
                StrokeContent::CLIPBOARD_EXPORT_MARGIN,
            )?;
            clipboard_content.push((
                serde_json::to_string(&stroke_content)?.into_bytes(),
                StrokeContent::MIME_TYPE.to_string(),
            ));
            if let Some(stroke_content_svg) = stroke_content_svg {
                let clipboard_svg = stroke_content_svg.to_document();
                clipboard_content.push((
                    clipboard_svg.into_bytes(),
                    crate::Svg::MIME_TYPE.to_string(),
                ));
                let image = stroke_content_svg
                    .gen_image(Engine::STROKE_EXPORT_IMAGE_SCALE)?
                    .into_encoded_bytes(image::ImageFormat::Png, None)?;
                clipboard_content.push((image, String::from("image/png")));
            }
            Ok((clipboard_content, widget_flags))
        };
        if sender.send(result()).is_err() {
            tracing::error!("Sending fetched clipboard content failed, receiver dropped.");
        }
    });
    receiver
}
