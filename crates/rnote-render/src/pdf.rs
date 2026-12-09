use krilla::Document;
use krilla::geom::Size;
use krilla::metadata::Metadata;
use krilla::page::PageSettings;
use krilla_svg::{SurfaceExt, SvgSettings};

/// One PDF page: a complete SVG document scaled to fill the page.
#[derive(Debug, Clone, Copy)]
pub struct PdfPage<'a> {
    pub svg: &'a str,
    /// Page size in points (1/72 inch).
    pub size: kurbo::Size,
}

/// Creates a PDF with one page per entry. Text inside the SVGs is embedded as selectable text.
pub fn svg_pages_to_pdf<'a>(
    pages: impl IntoIterator<Item = PdfPage<'a>>,
    title: Option<&str>,
) -> anyhow::Result<Vec<u8>> {
    let mut document = Document::new();
    for (i, page) in pages.into_iter().enumerate() {
        let tree = crate::parse_svg(page.svg)?;
        let (width, height) = (page.size.width as f32, page.size.height as f32);
        let settings = PageSettings::from_wh(width, height)
            .ok_or_else(|| anyhow::anyhow!("invalid size of pdf page {i}: {:?}", page.size))?;
        let mut pdf_page = document.start_page_with(settings);
        let mut surface = pdf_page.surface();
        surface
            .draw_svg(
                &tree,
                Size::from_wh(width, height).expect("validated by page settings"),
                SvgSettings::default(),
            )
            .ok_or_else(|| anyhow::anyhow!("drawing svg on pdf page {i} failed"))?;
        surface.finish();
        pdf_page.finish();
    }
    if let Some(title) = title {
        document.set_metadata(Metadata::new().title(title.to_owned()));
    }
    document
        .finish()
        .map_err(|e| anyhow::anyhow!("finishing pdf document failed: {e:?}"))
}
