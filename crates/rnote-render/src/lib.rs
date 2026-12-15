//! Pure-Rust rendering backend for Rnote: piet render context, SVG and PDF generation, SVG rasterization.

mod context;
mod limits;
mod pdf;
mod raster;
mod svg;
mod text;

pub use context::{Brush, Image, RenderCx};
pub use limits::{RENDER_LIMITS, SYNC_LIMITS, SvgLimits, check_svg_limits};
pub use pdf::{PdfPage, svg_pages_to_pdf};
pub use raster::{rasterize_svg, rasterize_svg_tree_region, render_raster};
use std::sync::{Arc, LazyLock, RwLock};
pub use svg::{render_svg, with_svg_text};
pub use text::{Text, TextLayout, TextLayoutBuilder, font_families, register_font};

/// RGBA8 premultiplied pixel buffer, rows tightly packed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

static FONTDB: LazyLock<RwLock<Arc<usvg::fontdb::Database>>> = LazyLock::new(|| {
    let mut db = usvg::fontdb::Database::new();
    db.load_system_fonts();
    RwLock::new(Arc::new(db))
});

/// Font database with the system fonts and the fonts from [register_font], shared by every SVG parse.
pub fn usvg_fontdb() -> Arc<usvg::fontdb::Database> {
    Arc::clone(&FONTDB.read().unwrap())
}

fn register_usvg_font(data: Arc<Vec<u8>>) {
    let mut db = FONTDB.write().unwrap();
    Arc::make_mut(&mut db).load_font_source(usvg::fontdb::Source::Binary(data));
}

/// Parse options for untrusted SVG: embedded `data:` images only, never local files.
pub fn usvg_options() -> usvg::Options<'static> {
    usvg::Options {
        fontdb: usvg_fontdb(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Parses an SVG that may come from an untrusted source, refusing documents that exceed [RENDER_LIMITS].
pub fn parse_svg(svg: &str) -> anyhow::Result<usvg::Tree> {
    check_svg_limits(svg, RENDER_LIMITS)?;
    Ok(usvg::Tree::from_str(svg, &usvg_options())?)
}
