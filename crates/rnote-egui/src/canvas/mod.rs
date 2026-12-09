mod batch;
mod geometry;
mod navigation;
mod pointer;
mod renderer;
mod texture_cache;

pub use navigation::Navigation;
pub use pointer::{CanvasInput, PenRouter, PointerSample, modifier_keys};
pub use renderer::CanvasResources;

use eframe::egui;
use eframe::egui_wgpu;
use rnote_frame::Frame;

/// Allocates the remaining space of `ui` as canvas and paints the frame returned by `render`,
/// which receives the canvas response so input can be handled before rendering.
pub fn show(ui: &mut egui::Ui, render: impl FnOnce(&egui::Response) -> Frame) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    let frame = render(&response);
    let callback =
        renderer::CanvasCallback::new(frame, rect, ui.clip_rect(), ui.ctx().cumulative_frame_nr());
    ui.painter()
        .add(egui_wgpu::Callback::new_paint_callback(rect, callback));
    response
}

/// Paints a premultiplied white alpha mask at `rect` using destination-inversion (`1 - dst`),
/// so the shape always contrasts with whatever pixels are underneath it.
pub fn paint_inverted(ui: &mut egui::Ui, rect: egui::Rect, texture: rnote_frame::Texture) {
    let mut frame = Frame::default();
    frame.push(rnote_frame::Command::Texture {
        texture,
        rect: kurbo::Rect::from_origin_size(
            (0.0, 0.0),
            (rect.width().into(), rect.height().into()),
        ),
        transform: kurbo::Affine::IDENTITY,
        blend: rnote_frame::Blend::Invert,
    });
    let callback =
        renderer::CanvasCallback::new(frame, rect, ui.clip_rect(), ui.ctx().cumulative_frame_nr());
    ui.painter()
        .add(egui_wgpu::Callback::new_paint_callback(rect, callback));
}
