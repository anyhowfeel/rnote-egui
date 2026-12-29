use crate::canvas::{self, Navigation};
use crate::demo::DemoScene;
use crate::engine_document::EngineDocument;
use crate::input::StylusSample;
use crate::panels::menus;
use eframe::egui;
use kurbo::Size;
use rnote_canvas::Surface;
use rnote_engine::engine::EngineConfigShared;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub use crate::panels::actions::DocumentId;

/// One open tab: a canvas showing either an engine document or the renderer demo.
pub struct Document {
    pub shared: Option<crate::workspace::Link>,
    id: DocumentId,
    pub path: Option<PathBuf>,
    content: Content,
}

enum Content {
    Engine(Box<Surface>),
    Demo(DemoScene),
}

impl Document {
    /// A new document sharing the application wide engine `config`.
    pub fn new(ctx: &egui::Context, config: &EngineConfigShared) -> Self {
        Self::with_content(None, Content::Engine(Box::new(Surface::new(ctx, config))))
    }

    pub fn demo() -> Self {
        Self::with_content(None, Content::Demo(DemoScene::new()))
    }

    pub fn from_engine(path: Option<PathBuf>, engine: EngineDocument) -> Self {
        Self::with_content(
            path,
            Content::Engine(Box::new(Surface::from_engine(engine))),
        )
    }

    fn with_content(path: Option<PathBuf>, content: Content) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Self {
            id: DocumentId(NEXT_ID.fetch_add(1, Ordering::Relaxed)),
            path,
            shared: None,
            content,
        }
    }

    pub fn id(&self) -> DocumentId {
        self.id
    }

    pub fn engine(&self) -> Option<&EngineDocument> {
        match &self.content {
            Content::Engine(surface) => Some(surface.engine()),
            Content::Demo(_) => None,
        }
    }

    pub fn engine_mut(&mut self) -> Option<&mut EngineDocument> {
        match &mut self.content {
            Content::Engine(surface) => Some(surface.engine_mut()),
            Content::Demo(_) => None,
        }
    }

    pub fn set_touch_drawing(&mut self, enabled: bool) {
        if let Content::Engine(surface) = &mut self.content {
            surface.set_touch_drawing(enabled);
        }
    }

    pub fn is_drawing(&self) -> bool {
        matches!(&self.content, Content::Engine(surface) if surface.is_drawing())
    }

    /// Keeps the page from being panned or zoomed, as in a fixed writing area.
    pub fn lock_navigation(&mut self) {
        if let Content::Engine(surface) = &mut self.content {
            surface.lock_navigation();
        }
    }

    pub fn set_active(&mut self, active: bool) {
        if let Some(engine) = self.engine_mut() {
            engine.set_active(active);
        }
    }

    /// The file stem, as shown in the header bar and the tab.
    pub fn name(&self) -> String {
        if self.path.is_none()
            && let Some(link) = &self.shared
        {
            return link.name().to_owned();
        }
        self.path
            .as_deref()
            .and_then(Path::file_stem)
            .map_or_else(menus::untitled_title, |stem| {
                stem.to_string_lossy().into_owned()
            })
    }

    /// The containing folder, or that the document was never saved.
    pub fn location(&self) -> String {
        if self.path.is_none()
            && let Some(link) = &self.shared
        {
            return link.location();
        }
        self.path
            .as_deref()
            .and_then(Path::parent)
            .map_or_else(menus::draft_subtitle, |dir| dir.display().to_string())
    }

    pub fn unsaved_changes(&self) -> bool {
        self.engine().is_some_and(|engine| engine.unsaved_changes)
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        samples: &[StylusSample],
        pen_recently_active: bool,
    ) -> egui::Response {
        match &mut self.content {
            Content::Engine(surface) => surface.show(ui, samples, pen_recently_active),
            Content::Demo(demo) => canvas::show(ui, |response| {
                let size = response.rect.size();
                if let Some(navigation) = Navigation::from_input(response, !pen_recently_active) {
                    demo.navigate(navigation);
                }
                demo.render(Size::new(size.x.into(), size.y.into()))
            }),
        }
    }
}
