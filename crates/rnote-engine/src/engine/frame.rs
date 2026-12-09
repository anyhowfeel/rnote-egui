// Imports
use crate::Image;
use kurbo::{Affine, Rect};
use p2d::bounding_volume::Aabb;
use rnote_compose::Color;
use rnote_compose::ext::{AabbExt, DAffine2Ext, Vector2Ext};
use rnote_frame::{Blend, Command, Frame, Rgba, Texture};
use rnote_render::RenderCx;

pub(crate) fn rgba(color: Color) -> Rgba {
    let a = color.a as f32;
    Rgba([
        color.r as f32 * a,
        color.g as f32 * a,
        color.b as f32 * a,
        a,
    ])
}

pub(crate) fn push_fill(frame: &mut Frame, bounds: Aabb, transform: Affine, color: Color) {
    frame.push(Command::Fill {
        rect: bounds.to_kurbo_rect(),
        transform,
        color: rgba(color),
    });
}

/// Pushes a border of the given width, lying inside the bounds.
pub(crate) fn push_border(
    frame: &mut Frame,
    bounds: Aabb,
    width: f64,
    transform: Affine,
    color: Color,
) {
    let Rect { x0, y0, x1, y1 } = bounds.to_kurbo_rect();
    let w = width.min((x1 - x0) * 0.5).min((y1 - y0) * 0.5);
    for edge in [
        Rect::new(x0, y0, x1, y0 + w),
        Rect::new(x0, y1 - w, x1, y1),
        Rect::new(x0, y0 + w, x0 + w, y1 - w),
        Rect::new(x1 - w, y0 + w, x1, y1 - w),
    ] {
        frame.push(Command::Fill {
            rect: edge,
            transform,
            color: rgba(color),
        });
    }
}

/// Pushes the texture of an image, placed by the image rectangle and mapped with `transform`.
pub(crate) fn push_image(
    frame: &mut Frame,
    image: &Image,
    texture: &Texture,
    transform: Affine,
    blend: Blend,
) {
    frame.push(Command::Texture {
        texture: texture.clone(),
        rect: image.rectangle.cuboid.local_aabb().to_kurbo_rect(),
        transform: transform * image.rectangle.affine.to_kurbo(),
        blend,
    });
}

/// Rasterizes `draw_func`, which draws in surface coordinates, into a texture covering `surface_bounds`.
///
/// The texture has the resolution of the physical pixels given by `scale_factor`.
pub(crate) fn push_rasterized<F>(
    frame: &mut Frame,
    surface_bounds: Aabb,
    scale_factor: f64,
    draw_func: F,
) -> anyhow::Result<()>
where
    F: FnOnce(&mut RenderCx) -> anyhow::Result<()>,
{
    let bounds = surface_bounds.ceil();
    let width = (bounds.extents()[0] * scale_factor).ceil() as u32;
    let height = (bounds.extents()[1] * scale_factor).ceil() as u32;
    if width == 0 || height == 0 {
        return Ok(());
    }
    let transform = Affine::scale(scale_factor) * Affine::translate(-bounds.mins.to_kurbo_vec());
    let pixels = rnote_render::render_raster(width, height, transform, draw_func)?;

    frame.push(Command::Texture {
        texture: Texture::new(pixels.width, pixels.height, pixels.data.into()),
        rect: bounds.to_kurbo_rect(),
        transform: Affine::IDENTITY,
        blend: Blend::SourceOver,
    });
    Ok(())
}
