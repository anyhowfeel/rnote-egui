//! Buttons showing emojis as the operating system draws them. egui's own text rendering has no
//! color fonts, so they are rendered like document text and shown as images.

use eframe::egui::{self, Color32, ColorImage, Response, TextureHandle, TextureOptions, Ui, Vec2};
use piet::{RenderContext, Text, TextAttribute, TextLayout, TextLayoutBuilder};

const SIZE: f32 = 30.0;
const COLUMNS: usize = 6;

/// Symbols which also have a text form carry the variation selector for their emoji form.
pub const EMOJIS: &[&str] = &[
    "😀",
    "😂",
    "😉",
    "😍",
    "🤔",
    "😎",
    "😢",
    "😡",
    "👍",
    "👎",
    "👏",
    "🙏",
    "💡",
    "⭐",
    "❤\u{fe0f}",
    "✅",
    "❌",
    "⚠\u{fe0f}",
    "❓",
    "❗",
    "➡\u{fe0f}",
    "⬅\u{fe0f}",
    "⬆\u{fe0f}",
    "⬇\u{fe0f}",
    "📌",
    "📎",
    "📝",
    "📅",
    "🔥",
    "🎉",
];

/// A grid of emoji buttons filling the available width. Returns the clicked emoji.
pub fn grid<'a>(ui: &mut Ui, emojis: &[&'a str]) -> Option<&'a str> {
    let spacing = ui.spacing().item_spacing.x;
    let width = (ui.available_width() - spacing * (COLUMNS - 1) as f32) / COLUMNS as f32;
    let mut clicked = None;
    for row in emojis.chunks(COLUMNS) {
        ui.horizontal(|ui| {
            for &emoji in row {
                if button(ui, emoji, Vec2::new(width, SIZE + 14.0)).clicked() {
                    clicked = Some(emoji);
                }
            }
        });
    }
    clicked
}

fn button(ui: &mut Ui, emoji: &str, min_size: Vec2) -> Response {
    let button = match texture(ui.ctx(), emoji) {
        Some(texture) => {
            egui::Button::image(egui::Image::new(&texture).fit_to_exact_size(Vec2::splat(SIZE)))
        }
        None => egui::Button::new(emoji),
    };
    ui.add(button.min_size(min_size)).on_hover_text(emoji)
}

fn texture(ctx: &egui::Context, emoji: &str) -> Option<TextureHandle> {
    let size = (SIZE * ctx.pixels_per_point()).round() as u32;
    let id = egui::Id::unique(("emoji", emoji, size));
    if let Some(texture) = ctx.data(|data| data.get_temp(id)) {
        return Some(texture);
    }
    let image = rasterize(emoji, size)
        .inspect_err(|e| tracing::error!("rendering emoji {emoji} failed, Err: {e:?}"))
        .ok()?;
    let texture = ctx.load_texture(emoji, image, TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    Some(texture)
}

fn rasterize(emoji: &str, size: u32) -> anyhow::Result<ColorImage> {
    let edge = f64::from(size);
    // Emojis are drawn about a third wider than the font size
    let font_size = edge * 0.78;
    let foreground = Color32::GRAY.to_array();
    let pixels = rnote_render::render_raster(size, size, kurbo::Affine::IDENTITY, |cx| {
        let layout = cx
            .text()
            .new_text_layout(emoji.to_owned())
            .default_attribute(TextAttribute::FontSize(font_size))
            .default_attribute(TextAttribute::TextColor(piet::Color::rgba8(
                foreground[0],
                foreground[1],
                foreground[2],
                foreground[3],
            )))
            .build()
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let free = kurbo::Size::new(edge, edge) - layout.size();
        cx.draw_text(&layout, (free.width * 0.5, free.height * 0.5));
        Ok(())
    })?;
    Ok(ColorImage::from_rgba_premultiplied(
        [pixels.width as usize, pixels.height as usize],
        &pixels.data,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_offered_emoji_is_drawn() {
        for emoji in EMOJIS {
            let image = rasterize(emoji, 40).unwrap();
            let painted = image.pixels().iter().filter(|p| p.a() > 0).count();
            assert!(painted > 40, "{emoji}: only {painted} pixels");
        }
    }
}
