use crate::canvas::{self, CanvasInput, Navigation, PenRouter};
use crate::demo::DemoScene;
use crate::engine_document::EngineDocument;
use crate::input::StylusSample;
use crate::panels::menus;
use eframe::egui;
use kurbo::Size;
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
    pen_router: PenRouter,
}

enum Content {
    Engine(Box<EngineDocument>),
    Demo(DemoScene),
}

impl Document {
    /// A new document sharing the application wide engine `config`.
    pub fn new(ctx: &egui::Context, config: &EngineConfigShared) -> Self {
        Self::with_engine(None, EngineDocument::new(ctx), config)
    }

    pub fn demo() -> Self {
        Self::with_content(None, Content::Demo(DemoScene::new()))
    }

    pub fn from_engine(path: Option<PathBuf>, engine: EngineDocument) -> Self {
        Self::with_content(path, Content::Engine(Box::new(engine)))
    }

    fn with_engine(
        path: Option<PathBuf>,
        mut engine: EngineDocument,
        config: &EngineConfigShared,
    ) -> Self {
        engine.install_config(config);
        engine.unsaved_changes = false;
        Self::with_content(path, Content::Engine(Box::new(engine)))
    }

    fn with_content(path: Option<PathBuf>, content: Content) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        Self {
            id: DocumentId(NEXT_ID.fetch_add(1, Ordering::Relaxed)),
            path,
            shared: None,
            content,
            pen_router: PenRouter::default(),
        }
    }

    pub fn id(&self) -> DocumentId {
        self.id
    }

    pub fn engine(&self) -> Option<&EngineDocument> {
        match &self.content {
            Content::Engine(engine) => Some(engine),
            Content::Demo(_) => None,
        }
    }

    pub fn engine_mut(&mut self) -> Option<&mut EngineDocument> {
        match &mut self.content {
            Content::Engine(engine) => Some(engine),
            Content::Demo(_) => None,
        }
    }

    pub fn set_touch_drawing(&mut self, enabled: bool) {
        self.pen_router.touch_drawing = enabled;
    }

    pub fn is_drawing(&self) -> bool {
        self.pen_router.is_drawing()
    }

    pub fn set_active(&mut self, active: bool) {
        if let Content::Engine(engine) = &mut self.content {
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
        let Self {
            content,
            pen_router,
            ..
        } = self;
        pen_router.pen_recently_active = pen_recently_active;
        canvas::show(ui, |response| {
            let navigation = Navigation::from_input(response, !pen_recently_active);
            let size = response.rect.size();
            match content {
                Content::Engine(engine) => {
                    engine.update();
                    engine.set_viewport(size, response.ctx.pixels_per_point());
                    crate::keyboard::forward(response, engine);
                    if let Some(navigation) = navigation {
                        engine.navigate(navigation);
                    }
                    let modifiers = response.ctx.input(|input| input.modifiers);
                    let layer_id = response.layer_id;
                    let ctx = &response.ctx;
                    for input in pen_router.route(
                        samples,
                        response.rect,
                        |pos| ctx.layer_id_at(pos).is_none_or(|layer| layer == layer_id),
                        modifiers,
                    ) {
                        match input {
                            CanvasInput::Pen(sample) => engine.handle_pointer(sample),
                            CanvasInput::Shortcut(key) => engine.handle_shortcut(key),
                            CanvasInput::Navigate(navigation) => engine.navigate(navigation),
                        }
                    }
                    engine.render(size)
                }
                Content::Demo(demo) => {
                    if let Some(navigation) = navigation {
                        demo.navigate(navigation);
                    }
                    demo.render(Size::new(size.x.into(), size.y.into()))
                }
            }
        })
    }
}
