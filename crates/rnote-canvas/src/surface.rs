use crate::canvas::{self, CanvasInput, Navigation, PenRouter};
use crate::engine_document::EngineDocument;
use crate::input::StylusSample;
use eframe::egui;
use rnote_engine::engine::EngineConfigShared;

/// An Rnote engine to write on, shown in a [`Ui`](egui::Ui) and fed by the pen, finger or mouse.
///
/// It keeps what [`EngineDocument`] does not: how the pointer samples of a frame become pen events,
/// shortcuts and navigation of the page.
pub struct Surface {
    engine: EngineDocument,
    router: PenRouter,
    /// Whether the page stays where it is, whatever pans or zooms it.
    navigation_locked: bool,
}

impl Surface {
    /// A blank page sharing the engine `config`, which holds the pens.
    pub fn new(ctx: &egui::Context, config: &EngineConfigShared) -> Self {
        let mut engine = EngineDocument::new(ctx);
        engine.install_config(config);
        engine.unsaved_changes = false;
        Self::from_engine(engine)
    }

    pub fn from_engine(engine: EngineDocument) -> Self {
        Self {
            engine,
            router: PenRouter::default(),
            navigation_locked: false,
        }
    }

    pub fn engine(&self) -> &EngineDocument {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut EngineDocument {
        &mut self.engine
    }

    pub fn into_engine(self) -> EngineDocument {
        self.engine
    }

    /// Keeps the page from being panned or zoomed, as in a fixed writing area.
    pub fn lock_navigation(&mut self) {
        self.navigation_locked = true;
    }

    /// Whether a single finger draws, instead of panning the page.
    pub fn set_touch_drawing(&mut self, enabled: bool) {
        self.router.touch_drawing = enabled;
    }

    /// Whether a stroke is being drawn.
    pub fn is_drawing(&self) -> bool {
        self.router.is_drawing()
    }

    /// Fills the remaining space of `ui` with the page, feeding it the stylus `samples` of the
    /// frame, and returns the response of that space.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        samples: &[StylusSample],
        pen_recently_active: bool,
    ) -> egui::Response {
        let Self {
            engine,
            router,
            navigation_locked,
        } = self;
        let locked = *navigation_locked;
        router.pen_recently_active = pen_recently_active;
        canvas::show(ui, |response| {
            let navigation =
                Navigation::from_input(response, !pen_recently_active).filter(|_| !locked);
            let size = response.rect.size();
            let started = std::time::Instant::now();
            engine.update();
            engine.set_viewport(size, response.ctx.pixels_per_point());
            crate::keyboard::forward(response, engine);
            if let Some(navigation) = navigation {
                engine.navigate(navigation);
            }
            let modifiers = response.ctx.input(|input| input.modifiers);
            let layer_id = response.layer_id;
            let ctx = &response.ctx;
            for input in router.route(
                samples,
                response.rect,
                |pos| ctx.layer_id_at(pos).is_none_or(|layer| layer == layer_id),
                modifiers,
            ) {
                match input {
                    CanvasInput::Pen(sample) => engine.handle_pointer(sample),
                    CanvasInput::Shortcut(key) => engine.handle_shortcut(key),
                    CanvasInput::Navigate(navigation) if !locked => engine.navigate(navigation),
                    CanvasInput::Navigate(_) => {}
                }
            }
            let frame = engine.render(size);
            let spent = started.elapsed();
            if spent.as_micros() > 4000 {
                tracing::debug!(
                    target: "rnote::perf",
                    samples = samples.len(),
                    total_us = spent.as_micros() as u64,
                    "slow canvas frame"
                );
            }
            frame
        })
    }
}
