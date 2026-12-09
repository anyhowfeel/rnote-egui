//! System clipboard for copy, cut and paste, mirroring the GTK clipboard actions.
//!
//! arboard offers text, images and file lists but no custom formats. The Rnote stroke content
//! of the last copy is therefore kept here, and pasted as long as the system clipboard still
//! holds what was copied along with it.

use crate::engine_document::EngineDocument;
use anyhow::Context as _;
use futures::executor::block_on;
use parry2d_f64::math::Vector2;
use rnote_engine::engine::StrokeContent;
use rnote_engine::strokes::resize::ImageSizeOption;
use rnote_engine::strokes::{Resize, Stroke};
use rnote_engine::{Engine, Svg, WidgetFlags};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;

/// Clipboard content as `(data, MIME type)` pairs, as the engine produces it.
type MimeContent = Vec<(Vec<u8>, String)>;

#[derive(Default)]
pub struct Clipboard {
    system: Option<arboard::Clipboard>,
    copied_strokes: Option<CopiedStrokes>,
}

struct CopiedStrokes {
    json: String,
    /// The system clipboard right after the copy.
    fingerprint: Option<u64>,
}

/// Pasteable content, in the order of preference of the GTK app.
#[derive(Debug, PartialEq)]
enum Paste {
    Files(Vec<PathBuf>),
    Strokes(String),
    Svg(String),
    Png(Vec<u8>),
    Text(String),
}

impl Clipboard {
    pub fn copy(&mut self, document: &mut EngineDocument) -> anyhow::Result<()> {
        let (content, widget_flags) = block_on(document.engine().fetch_clipboard_content())??;
        document.handle_widget_flags(widget_flags);
        self.offer(content)
    }

    pub fn cut(&mut self, document: &mut EngineDocument) -> anyhow::Result<()> {
        let (content, widget_flags) = block_on(document.engine_mut().cut_clipboard_content())??;
        document.handle_widget_flags(widget_flags);
        self.offer(content)
    }

    /// Pastes at `target_pos` in document coordinates, or the default import position.
    /// Returns the pasted files, which are opened like dropped files.
    pub fn paste(
        &mut self,
        document: &mut EngineDocument,
        target_pos: Option<Vector2>,
        respect_borders: bool,
    ) -> anyhow::Result<Vec<PathBuf>> {
        let Some(paste) = self.read()? else {
            return Ok(Vec::new());
        };
        if let Paste::Files(files) = paste {
            return Ok(files);
        }
        let widget_flags = insert(document.engine_mut(), paste, target_pos, respect_borders)?;
        document.handle_widget_flags(widget_flags);
        Ok(Vec::new())
    }

    fn system(&mut self) -> anyhow::Result<&mut arboard::Clipboard> {
        if self.system.is_none() {
            self.system = Some(arboard::Clipboard::new().context("opening the system clipboard")?);
        }
        Ok(self.system.as_mut().expect("initialized above"))
    }

    fn offer(&mut self, content: MimeContent) -> anyhow::Result<()> {
        if content.is_empty() {
            return Ok(());
        }
        let find = |mime: &str| {
            content
                .iter()
                .find(|(_, content_mime)| content_mime.starts_with(mime))
                .map(|(data, _)| data.as_slice())
        };
        let mut fingerprint_val = None;
        match self.system() {
            Ok(system) => {
                let set_res = if let Some(png) = find("image/png") {
                    decode_png(png).and_then(|img| {
                        system
                            .set_image(img)
                            .context("writing image to system clipboard")
                    })
                } else if let Some(text) = find("text/plain") {
                    system
                        .set_text(String::from_utf8_lossy(text))
                        .context("writing text to system clipboard")
                } else if let Some(svg) = find(Svg::MIME_TYPE) {
                    system
                        .set_text(String::from_utf8_lossy(svg))
                        .context("writing svg to system clipboard")
                } else {
                    Ok(())
                };
                if let Err(e) = set_res {
                    tracing::warn!(
                        "system clipboard write failed (in-app paste still works): {e:#}"
                    );
                }
                fingerprint_val = fingerprint(system);
            }
            Err(e) => {
                tracing::warn!("opening system clipboard failed (in-app paste still works): {e:#}");
            }
        }
        self.copied_strokes = find(StrokeContent::MIME_TYPE)
            .map(|json| {
                anyhow::Ok(CopiedStrokes {
                    json: String::from_utf8(json.to_vec())?,
                    fingerprint: fingerprint_val,
                })
            })
            .transpose()?;
        Ok(())
    }

    fn read(&mut self) -> anyhow::Result<Option<Paste>> {
        let system = self.system()?;
        if let Ok(files) = system.get().file_list()
            && !files.is_empty()
        {
            return Ok(Some(Paste::Files(files)));
        }
        let fingerprint = fingerprint(system);
        if let Some(copied) = &self.copied_strokes
            && copied.fingerprint == fingerprint
        {
            return Ok(Some(Paste::Strokes(copied.json.clone())));
        }
        let system = self.system()?;
        let text = system.get_text().ok();
        if let Some(svg) = text.as_ref().filter(|text| is_svg(text)) {
            return Ok(Some(Paste::Svg(svg.clone())));
        }
        if let Ok(image) = system.get_image() {
            return Ok(Some(Paste::Png(encode_png(image)?)));
        }
        Ok(text.filter(|text| !text.is_empty()).map(Paste::Text))
    }
}

fn insert(
    engine: &mut Engine,
    paste: Paste,
    target_pos: Option<Vector2>,
    respect_borders: bool,
) -> anyhow::Result<WidgetFlags> {
    let pos = engine.stroke_import_pos(target_pos);
    Ok(match paste {
        Paste::Files(_) => WidgetFlags::default(),
        Paste::Strokes(json) => {
            let content: StrokeContent = serde_json::from_str(&json)?;
            let format = &engine.document.config.format;
            let resize = ImageSizeOption::ResizeImage(Resize {
                width: format.width(),
                height: format.height(),
                layout_fixed_width: engine.document.config.layout.is_fixed_width(),
                max_viewpoint: None,
                restrain_to_viewport: false,
                respect_borders,
            });
            engine.insert_stroke_content(content, pos, resize)
        }
        Paste::Svg(svg) => {
            let image = block_on(engine.generate_vectorimage_from_bytes(
                pos,
                svg.into_bytes(),
                respect_borders,
            ))??;
            engine.import_generated_content(vec![(Stroke::VectorImage(image), None)], false)
        }
        Paste::Png(png) => {
            let image =
                block_on(engine.generate_bitmapimage_from_bytes(pos, png, respect_borders))??;
            engine.import_generated_content(vec![(Stroke::BitmapImage(image), None)], false)
        }
        Paste::Text(text) => engine.insert_text(text, Some(pos)),
    })
}

/// Identifies the current system clipboard content, read back the way a later paste reads it.
fn fingerprint(system: &mut arboard::Clipboard) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    if let Ok(image) = system.get_image() {
        (image.width, image.height, &image.bytes).hash(&mut hasher);
    } else {
        system.get_text().ok()?.hash(&mut hasher);
    }
    Some(hasher.finish())
}

fn is_svg(text: &str) -> bool {
    let text = text.trim_start();
    (text.starts_with("<svg") || text.starts_with("<?xml")) && text.contains("<svg")
}

fn decode_png(png: &[u8]) -> anyhow::Result<arboard::ImageData<'static>> {
    let image = image::load_from_memory_with_format(png, image::ImageFormat::Png)?.into_rgba8();
    Ok(arboard::ImageData {
        width: image.width() as usize,
        height: image.height() as usize,
        bytes: image.into_raw().into(),
    })
}

fn encode_png(image: arboard::ImageData) -> anyhow::Result<Vec<u8>> {
    let rgba = image::RgbaImage::from_raw(
        u32::try_from(image.width)?,
        u32::try_from(image.height)?,
        image.bytes.into_owned(),
    )
    .context("clipboard image size does not match its data")?;
    let mut png = std::io::Cursor::new(Vec::new());
    rgba.write_to(&mut png, image::ImageFormat::Png)?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_svg_documents() {
        assert!(is_svg("<svg xmlns=\"http://www.w3.org/2000/svg\"/>"));
        assert!(is_svg("  <?xml version=\"1.0\"?>\n<svg></svg>"));
        assert!(!is_svg("<?xml version=\"1.0\"?><html/>"));
        assert!(!is_svg("an svg is <svg>"));
    }

    #[test]
    fn png_roundtrip() {
        let image = arboard::ImageData {
            width: 2,
            height: 1,
            bytes: vec![255, 0, 0, 255, 0, 0, 255, 128].into(),
        };
        let decoded = decode_png(&encode_png(image.clone()).unwrap()).unwrap();
        assert_eq!(
            (decoded.width, decoded.height, decoded.bytes),
            (image.width, image.height, image.bytes)
        );
    }

    #[test]
    fn pasted_text_lands_in_the_document() {
        let mut document = EngineDocument::new(&eframe::egui::Context::default());
        let widget_flags = insert(
            document.engine_mut(),
            Paste::Text("pasted".into()),
            None,
            false,
        )
        .unwrap();
        assert!(widget_flags.redraw);
        assert_eq!(document.engine().take_snapshot().stroke_components.len(), 1);
    }
}
