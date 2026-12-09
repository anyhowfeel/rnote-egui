//! Synthetic document exercising every renderer feature without the engine (`rnote --demo`).

use crate::canvas::Navigation;
use kurbo::{Affine, Rect, Size, Vec2};
use rnote_frame::{Blend, Command, Frame, Rgba, Texture};
use std::sync::Arc;

const PAGE: Rect = Rect::new(0.0, 0.0, 600.0, 800.0);

pub struct DemoScene {
    /// `surface = doc * zoom - offset`
    offset: Vec2,
    zoom: f64,
    text: Texture,
    highlighter: Texture,
    checker: Texture,
}

impl DemoScene {
    pub fn new() -> Self {
        Self {
            offset: Vec2::new(-40.0, -40.0),
            zoom: 1.0,
            text: texture(512, 256, text_like),
            highlighter: texture(64, 16, |_, y| {
                let alpha = if (2..14).contains(&y) { 255 } else { 128 };
                premultiply([255, 230, 50], alpha)
            }),
            checker: texture(128, 128, |x, y| {
                if ((x / 16) + (y / 16)).is_multiple_of(2) {
                    premultiply([40, 110, 220], 200)
                } else {
                    premultiply([255, 255, 255], 60)
                }
            }),
        }
    }

    pub fn navigate(&mut self, navigation: Navigation) {
        (self.offset, self.zoom) = navigation.apply(self.offset, self.zoom, 0.1..=8.0);
    }

    pub fn render(&self, surface: Size) -> Frame {
        let view = Affine::translate(-self.offset) * Affine::scale(self.zoom);
        let mut frame = Frame::default();
        frame.push(Command::Fill {
            rect: surface.to_rect(),
            transform: Affine::IDENTITY,
            color: Rgba([0.85, 0.85, 0.87, 1.0]),
        });
        frame.push(Command::Fill {
            rect: PAGE,
            transform: view,
            color: Rgba([1.0, 1.0, 1.0, 1.0]),
        });
        frame.push(self.draw(
            &self.text,
            Rect::new(44.0, 60.0, 556.0, 316.0),
            view,
            Blend::SourceOver,
        ));
        for row in [0.0, 3.0] {
            let y = 60.0 + row * 32.0;
            frame.push(self.draw(
                &self.highlighter,
                Rect::new(40.0, y, 420.0, y + 32.0),
                view,
                Blend::Multiply,
            ));
        }

        frame.push(Command::PushClip(view.transform_rect_bbox(PAGE)));
        let around_corner = Affine::translate((600.0, 800.0)) * Affine::rotate(0.4);
        frame.push(self.draw(
            &self.checker,
            Rect::new(-150.0, -150.0, 150.0, 150.0),
            view * around_corner,
            Blend::SourceOver,
        ));
        frame.push(Command::PushClip(
            view.transform_rect_bbox(Rect::new(100.0, 400.0, 500.0, 700.0)),
        ));
        frame.push(Command::Fill {
            rect: Rect::new(-100.0, -100.0, 100.0, 100.0),
            transform: view * Affine::translate((300.0, 550.0)) * Affine::rotate(0.8),
            color: Rgba([0.0, 0.4, 0.0, 0.5]),
        });
        frame.push(self.draw(
            &self.text,
            Rect::new(0.0, 500.0, 600.0, 800.0),
            view,
            Blend::SourceOver,
        ));
        frame.push(Command::PopClip);
        frame.push(Command::PopClip);
        frame
    }

    fn draw(&self, texture: &Texture, rect: Rect, transform: Affine, blend: Blend) -> Command {
        Command::Texture {
            texture: texture.clone(),
            rect,
            transform,
            blend,
        }
    }
}

fn premultiply([r, g, b]: [u8; 3], a: u8) -> [u8; 4] {
    let scale = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
    [scale(r), scale(g), scale(b), a]
}

/// Rows of glyph-sized checker blocks separated by word gaps, on a transparent background.
fn text_like(x: u32, y: u32) -> [u8; 4] {
    let (line, row_y) = (y / 32, y % 32);
    let (glyph, glyph_x) = (x / 12, x % 12);
    let in_glyph = (8..26).contains(&row_y) && (1..10).contains(&glyph_x);
    let word_gap = (glyph * 7 + line * 3).is_multiple_of(6);
    let ink = ((x / 3) + (y / 3)).is_multiple_of(2);
    if in_glyph && !word_gap && ink {
        premultiply([20, 20, 30], 255)
    } else {
        [0; 4]
    }
}

fn texture(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Texture {
    let pixels: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .flat_map(|(x, y)| pixel(x, y))
        .collect();
    Texture::new(width, height, Arc::from(pixels))
}
