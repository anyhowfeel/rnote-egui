//! Display list produced by the Rnote engine and consumed by a frontend.
//!
//! All geometry is in surface coordinates (logical pixels of the canvas widget).

use kurbo::{Affine, Rect};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Stable identity of a texture's pixel data, so frontends upload it only once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextureId(u64);

impl TextureId {
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Immutable RGBA8 premultiplied pixel buffer.
#[derive(Clone)]
pub struct Texture {
    pub id: TextureId,
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u8]>,
}

impl std::fmt::Debug for Texture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Texture")
            .field("id", &self.id)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl Texture {
    pub fn new(width: u32, height: u32, pixels: Arc<[u8]>) -> Self {
        debug_assert_eq!(pixels.len(), width as usize * height as usize * 4);
        Self {
            id: TextureId::next(),
            width,
            height,
            pixels,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blend {
    #[default]
    SourceOver,
    Multiply,
    /// Inverts destination RGB (`1 - dst`) where the source alpha mask is opaque.
    Invert,
}

/// Premultiplied sRGB RGBA, components in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba(pub [f32; 4]);

#[derive(Debug, Clone)]
pub enum Command {
    /// Draws `texture` stretched over `rect`, then maps it with `transform`.
    Texture {
        texture: Texture,
        rect: Rect,
        transform: Affine,
        blend: Blend,
    },
    Fill {
        rect: Rect,
        transform: Affine,
        color: Rgba,
    },
    /// Intersects the current clip with the axis-aligned `rect`.
    PushClip(Rect),
    PopClip,
}

#[derive(Debug, Clone, Default)]
pub struct Frame {
    pub commands: Vec<Command>,
}

impl Frame {
    pub fn push(&mut self, command: Command) {
        self.commands.push(command);
    }
}
