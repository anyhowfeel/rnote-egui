// Imports
use crate::engine::EngineView;
use crate::engine::frame::push_rasterized;
use p2d::bounding_volume::Aabb;
use piet::RenderContext;
use rnote_compose::ext::{AabbExt, DAffine2Ext};
use rnote_frame::Frame;
use rnote_render::RenderCx;

/// Trait for types that can draw themselves on a [piet::RenderContext].
pub trait Drawable {
    /// Draw itself.
    ///
    /// The implementers are expected to save/restore the drawing context.
    ///
    /// `image_scale` is the scale-factor of generated images within the type.
    /// The content should not be zoomed by it!
    fn draw(&self, cx: &mut impl piet::RenderContext, image_scale: f64) -> anyhow::Result<()>;
}

/// Trait for types that can draw themselves on the document.
///
/// In the coordinate space of the document.
pub trait DrawableOnDoc {
    /// Bounds on the document.
    fn bounds_on_doc(&self, engine_view: &EngineView) -> Option<Aabb>;

    /// Draw itself on the document.
    ///
    /// The implementers are expected to save/restore the drawing context.
    fn draw_on_doc(&self, cx: &mut RenderCx, engine_view: &EngineView) -> anyhow::Result<()>;

    /// Rasterize itself into a texture on the frame, which is in surface coordinates.
    fn draw_on_doc_to_frame(
        &self,
        frame: &mut Frame,
        engine_view: &EngineView,
    ) -> anyhow::Result<()> {
        let Some(bounds) = self.bounds_on_doc(engine_view) else {
            return Ok(());
        };
        let camera = engine_view.camera;
        // Restrict to the viewport, rasterizing very large bounds is expensive
        let mut bounds_on_surface =
            camera.transform_bounds(bounds.clamp(None, Some(camera.viewport())));
        bounds_on_surface.ensure_positive();
        bounds_on_surface.assert_valid()?;

        push_rasterized(frame, bounds_on_surface, camera.scale_factor(), |cx| {
            cx.transform(camera.transform().to_kurbo());
            self.draw_on_doc(cx, engine_view)
        })
    }
}
