// Imports
use super::StrokeContent;
use super::ink::Ink;
use crate::document::Layout;
use crate::engine_view_mut;
use crate::pens::{Pen, PenStyle};
use crate::store::StrokeKey;
use crate::store::chrono_comp::StrokeLayer;
use crate::strokes::{BitmapImage, Stroke, TextStroke, VectorImage};
use crate::strokes::{Resize, resize::ImageSizeOption, resize::calculate_resize_ratio};
use crate::typeset::Formula;
use crate::{Engine, WidgetFlags};
use anyhow::Context;
use futures::channel::oneshot;
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rnote_compose::Color;
use rnote_compose::Transformable;
use rnote_compose::ext::Vector2Ext;
use rnote_compose::shapes::Shapeable;
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::time::Instant;
use tracing::error;

/// The font size of new emoji stickers on screen, whatever the zoom.
const STICKER_SCREEN_FONT_SIZE: f64 = 36.0;
/// The font size formulas are typeset in before they are fitted to the handwriting.

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    num_derive::FromPrimitive,
    num_derive::ToPrimitive,
)]
#[serde(rename = "pdf_import_pages_type")]
pub enum PdfImportPagesType {
    #[serde(rename = "bitmap")]
    Bitmap = 0,
    #[serde(rename = "vector")]
    Vector,
}

impl Default for PdfImportPagesType {
    fn default() -> Self {
        Self::Vector
    }
}

impl TryFrom<u32> for PdfImportPagesType {
    type Error = anyhow::Error;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        num_traits::FromPrimitive::from_u32(value).ok_or_else(|| {
            anyhow::anyhow!(
                "PdfImportPagesType try_from::<u32>() for value {} failed",
                value
            )
        })
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    num_derive::FromPrimitive,
    num_derive::ToPrimitive,
)]
#[serde(rename = "pdf_import_page_spacing")]
pub enum PdfImportPageSpacing {
    #[serde(rename = "continuous")]
    Continuous = 0,
    #[serde(rename = "one_per_document_page")]
    OnePerDocumentPage,
}

impl Default for PdfImportPageSpacing {
    fn default() -> Self {
        Self::Continuous
    }
}

impl TryFrom<u32> for PdfImportPageSpacing {
    type Error = anyhow::Error;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        num_traits::FromPrimitive::from_u32(value).ok_or_else(|| {
            anyhow::anyhow!(
                "PdfImportPageSpacing try_from::<u32>() for value {} failed",
                value
            )
        })
    }
}

/// Pdf import preferences.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default, rename = "pdf_import_prefs")]
pub struct PdfImportPrefs {
    /// Pdf page width in percentage to the format width.
    #[serde(rename = "page_width_perc")]
    pub page_width_perc: f64,
    /// Pdf page spacing.
    #[serde(rename = "page_spacing")]
    pub page_spacing: PdfImportPageSpacing,
    /// Pdf pages import type.
    #[serde(rename = "pages_type")]
    pub pages_type: PdfImportPagesType,
    /// The scalefactor when importing as bitmap image
    #[serde(rename = "bitmap_scalefactor")]
    pub bitmap_scalefactor: f64,
    /// Whether the document layout should be adjusted to the Pdf
    #[serde(rename = "adjust_document")]
    pub adjust_document: bool,
}

impl Default for PdfImportPrefs {
    fn default() -> Self {
        Self {
            pages_type: PdfImportPagesType::default(),
            page_width_perc: 50.0,
            page_spacing: PdfImportPageSpacing::default(),
            bitmap_scalefactor: 1.8,
            adjust_document: false,
        }
    }
}

/// Xournal++ `.xopp` file import preferences.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename = "xopp_import_prefs")]
pub struct XoppImportPrefs {
    /// Import DPI.
    #[serde(rename = "pages_type")]
    pub dpi: f64,
}

impl Default for XoppImportPrefs {
    fn default() -> Self {
        Self { dpi: 96.0 }
    }
}

/// Import preferences.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default, rename = "import_prefs")]
pub struct ImportPrefs {
    /// Pdf import preferences
    #[serde(rename = "pdf_import_prefs")]
    pub pdf_import_prefs: PdfImportPrefs,
    /// Xournal++ `.xopp` file import preferences
    #[serde(rename = "xopp_import_prefs")]
    pub xopp_import_prefs: XoppImportPrefs,
}

impl Engine {
    /// The document position imported content is placed at: `target_pos` if given,
    /// otherwise near the top left corner of the viewport, but not outside of the document.
    pub fn stroke_import_pos(&self, target_pos: Option<Vector2>) -> Vector2 {
        target_pos.unwrap_or_else(|| {
            self.camera
                .transform()
                .inverse()
                .transform_point2(Stroke::IMPORT_OFFSET_DEFAULT)
                .maxs(&Vector2::new(self.document.x, self.document.y))
        })
    }

    /// Generate a vectorimage from the bytes.
    ///
    /// The bytes are expected to be from a valid UTF-8 encoded Svg string.
    pub fn generate_vectorimage_from_bytes(
        &self,
        pos: Vector2,
        bytes: Vec<u8>,
        respect_borders: bool,
    ) -> oneshot::Receiver<anyhow::Result<VectorImage>> {
        let (oneshot_sender, oneshot_receiver) = oneshot::channel::<anyhow::Result<VectorImage>>();

        let resize_struct = Resize {
            width: self.document.config.format.width(),
            height: self.document.config.format.height(),
            layout_fixed_width: self.document.config.layout.is_fixed_width(),
            max_viewpoint: Some(self.camera.viewport().maxs),
            restrain_to_viewport: true,
            respect_borders,
        };
        rayon::spawn(move || {
            let result = || -> anyhow::Result<VectorImage> {
                let svg_str = String::from_utf8(bytes)?;

                VectorImage::from_svg_str(
                    &svg_str,
                    pos,
                    ImageSizeOption::ResizeImage(resize_struct),
                )
            };

            if oneshot_sender.send(result()).is_err() {
                error!(
                    "Sending result to receiver while generating VectorImage from bytes failed. Receiver already dropped."
                );
            }
        });

        oneshot_receiver
    }

    /// Generate a bitmapimage for the bytes.
    ///
    /// The bytes are expected to be from a valid bitmap image (Png/Jpeg).
    pub fn generate_bitmapimage_from_bytes(
        &self,
        pos: Vector2,
        bytes: Vec<u8>,
        respect_borders: bool,
    ) -> oneshot::Receiver<anyhow::Result<BitmapImage>> {
        let (oneshot_sender, oneshot_receiver) = oneshot::channel::<anyhow::Result<BitmapImage>>();

        let resize_struct = Resize {
            width: self.document.config.format.width(),
            height: self.document.config.format.height(),
            layout_fixed_width: self.document.config.layout.is_fixed_width(),
            max_viewpoint: Some(self.camera.viewport().maxs),
            restrain_to_viewport: true,
            respect_borders,
        };
        rayon::spawn(move || {
            let result = || -> anyhow::Result<BitmapImage> {
                BitmapImage::from_image_bytes(
                    &bytes,
                    pos,
                    ImageSizeOption::ResizeImage(resize_struct),
                )
            };

            if oneshot_sender.send(result()).is_err() {
                error!(
                    "Sending result to receiver while generating BitmapImage from bytes failed. Receiver already dropped."
                );
            }
        });

        oneshot_receiver
    }

    /// Generate image strokes for each page for the bytes.
    ///
    /// The bytes are expected to be from a valid Pdf.
    ///
    /// Note: `insert_pos` does not have an effect when the `adjust_document` import pref is set true.
    #[allow(clippy::type_complexity)]
    pub fn generate_pdf_pages_from_bytes(
        &self,
        bytes: Vec<u8>,
        insert_pos: Vector2,
        page_range: Option<Range<usize>>,
        password: Option<String>,
    ) -> oneshot::Receiver<anyhow::Result<Vec<(Stroke, Option<StrokeLayer>)>>> {
        let (oneshot_sender, oneshot_receiver) =
            oneshot::channel::<anyhow::Result<Vec<(Stroke, Option<StrokeLayer>)>>>();
        let mut pdf_import_prefs = self.config.read().import_prefs.pdf_import_prefs;
        let layer = if pdf_import_prefs.adjust_document {
            pdf_import_prefs.page_spacing = PdfImportPageSpacing::OnePerDocumentPage;
            StrokeLayer::Document
        } else {
            StrokeLayer::Image
        };
        let format = self.document.config.format;
        let insert_pos = if self
            .config
            .read()
            .import_prefs
            .pdf_import_prefs
            .adjust_document
        {
            Vector2::ZERO
        } else {
            insert_pos
        };

        rayon::spawn(move || {
            let result = || -> anyhow::Result<Vec<(Stroke, Option<StrokeLayer>)>> {
                match pdf_import_prefs.pages_type {
                    PdfImportPagesType::Bitmap => {
                        let bitmapimages = BitmapImage::from_pdf_bytes(
                            &bytes,
                            pdf_import_prefs,
                            insert_pos,
                            page_range,
                            &format,
                            password,
                        )?
                        .into_iter()
                        .map(|s| (Stroke::BitmapImage(s), Some(layer)))
                        .collect::<Vec<(Stroke, Option<StrokeLayer>)>>();
                        Ok(bitmapimages)
                    }
                    PdfImportPagesType::Vector => {
                        let vectorimages = VectorImage::from_pdf_bytes(
                            &bytes,
                            pdf_import_prefs,
                            insert_pos,
                            page_range,
                            &format,
                            password,
                        )?
                        .into_iter()
                        .map(|s| (s, Some(layer)))
                        .collect::<Vec<(Stroke, Option<StrokeLayer>)>>();
                        Ok(vectorimages)
                    }
                }
            };

            if oneshot_sender.send(result()).is_err() {
                error!(
                    "Sending result to receiver while importing Pdf bytes failed. Receiver already dropped"
                );
            }
        });

        oneshot_receiver
    }

    /// Import the generated strokes into the store.
    pub fn import_generated_content(
        &mut self,
        strokes: Vec<(Stroke, Option<StrokeLayer>)>,
        adjust_document: bool,
    ) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if strokes.is_empty() {
            return widget_flags;
        }
        let select = !adjust_document;

        // we need to always deselect all strokes. Even tough changing the pen style deselects too, it does only when
        // the pen is actually different.
        let all_strokes = self.store.stroke_keys_as_rendered();
        self.store.set_selected_keys(&all_strokes, false);

        if select {
            widget_flags |= self.change_pen_style(PenStyle::Selector);
        }

        if adjust_document {
            // PDF pages are composited on white. Match blank inserts and the
            // automatic diagram label contrast to the actual paper.
            self.document.config.background.color = rnote_compose::Color::WHITE;
            self.document.config.background.pattern =
                crate::document::background::PatternStyle::None;
            let max_size = strokes
                .iter()
                .map(|(stroke, _)| stroke.bounds().extents())
                .fold(Vector2::ZERO, |acc, x| acc.maxs(&x));
            self.document.config.format.set_width(max_size[0]);
            self.document.config.format.set_height(max_size[1]);
            widget_flags |= self.set_doc_layout(Layout::FixedSize) | self.doc_resize_autoexpand()
        }

        let inserted = strokes
            .into_iter()
            .map(|(stroke, layer)| self.store.insert_stroke(stroke, layer))
            .collect::<Vec<StrokeKey>>();

        // resize after the strokes are inserted, but before they are set selected
        widget_flags |= self.doc_resize_to_fit_content();
        if adjust_document {
            let x = (self.document.x + self.document.width * 0.5) * self.camera.total_zoom()
                - self.camera.size().x * 0.5;
            widget_flags |=
                self.camera_set_offset(Vector2::new(x, -crate::Camera::OVERSHOOT_VERTICAL));
            widget_flags |= self.update_content_rendering_current_viewport();
        }
        if select {
            self.store.set_selected_keys(&inserted, true);
        }
        widget_flags |= self.current_pen_update_state();
        widget_flags |= self.store.record(Instant::now());
        widget_flags.resize = true;
        widget_flags.store_modified = true;
        widget_flags.refresh_ui = true;

        widget_flags
    }

    /// Replace handwriting with the typeset LaTeX formula, fitted into the area it covers and drawn
    /// in its color.
    pub fn replace_ink_with_formula(
        &mut self,
        ink: &Ink,
        latex: &str,
    ) -> anyhow::Result<WidgetFlags> {
        self.replace_ink(ink, |area, color| {
            let mut formula = VectorImage::from_formula(Formula {
                latex: latex.to_owned(),
                color,
            })?;
            let scale = (area.extents() / formula.bounds().extents()).min_element();
            formula.scale(Vector2::splat(scale));
            formula.translate(area.center() - formula.bounds().center());
            Ok(Stroke::VectorImage(formula))
        })
    }

    /// Typeset a new formula in the middle of the view, in the color text is typed in.
    pub fn insert_formula(&mut self, latex: &str) -> anyhow::Result<WidgetFlags> {
        let color = self
            .config
            .read()
            .pens_config
            .typewriter_config
            .text_style
            .color;
        let mut formula = VectorImage::from_formula(Formula {
            latex: latex.to_owned(),
            color,
        })?;
        formula.translate(self.camera.viewport_center() - formula.bounds().center());
        Ok(self.insert_selected(Stroke::VectorImage(formula)))
    }

    /// Replace handwriting with typed text of the same color, about as large and in its place.
    pub fn replace_ink_with_text(&mut self, ink: &Ink, text: &str) -> anyhow::Result<WidgetFlags> {
        anyhow::ensure!(!text.trim().is_empty(), "there is no text");
        let mut style = self
            .config
            .read()
            .pens_config
            .typewriter_config
            .text_style
            .clone();
        style.ranged_text_attributes.clear();
        style.set_max_width(None);
        self.replace_ink(ink, |area, color| {
            style.color = color;
            let natural = TextStroke::new(text.to_owned(), Vector2::ZERO, style.clone());
            // Handwriting is wider than type, so only its height says how large it was written, as
            // far as the letters of the text reach up and down. It must not outgrow its width.
            let ratio = area.extents() / natural.bounds().extents();
            let by_height = if text.lines().count() > 1 {
                style.font_size * ratio.y
            } else {
                area.extents().y / ink_height_in_ems(text)
            };
            style.font_size = by_height.min(style.font_size * ratio.x);
            let mut typed = TextStroke::new(text.to_owned(), Vector2::ZERO, style);
            let center = typed.bounds().center();
            typed.translate(area.center() - center);
            Ok(Stroke::TextStroke(typed))
        })
    }

    /// Swap handwriting for a selected stroke made for its area and color, as one history entry.
    fn replace_ink(
        &mut self,
        ink: &Ink,
        replacement: impl FnOnce(Aabb, Color) -> anyhow::Result<Stroke>,
    ) -> anyhow::Result<WidgetFlags> {
        let area = self
            .store
            .bounds_for_strokes(&ink.keys)
            .context("the handwriting is gone")?;
        let color = ink
            .keys
            .iter()
            .find_map(|&key| match self.store.get_stroke_ref(key)? {
                Stroke::BrushStroke(brush) => brush.style.stroke_color(),
                _ => None,
            })
            .unwrap_or(Color::BLACK);
        let stroke = replacement(area, color)?;
        self.store.set_trashed_keys(&ink.keys, true);
        Ok(self.insert_selected(stroke))
    }

    /// Insert an emoji into the text being edited, or else as a sticker in the middle of the view.
    pub fn insert_emoji(&mut self, emoji: String) -> WidgetFlags {
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_ref()
            && typewriter.is_handling_text_input()
        {
            return self.insert_text(emoji, None);
        }
        let mut style = self
            .config
            .read()
            .pens_config
            .typewriter_config
            .text_style
            .clone();
        style.ranged_text_attributes.clear();
        style.set_max_width(None);
        style.font_size = STICKER_SCREEN_FONT_SIZE / self.camera.total_zoom();
        let mut sticker = TextStroke::new(emoji, Vector2::ZERO, style);
        let bounds = sticker.bounds();
        sticker.translate(self.camera.viewport().center() - bounds.center());
        self.insert_selected(Stroke::TextStroke(sticker))
    }

    fn insert_selected(&mut self, stroke: Stroke) -> WidgetFlags {
        let widget_flags = self.import_generated_content(vec![(stroke, None)], false);
        widget_flags | self.update_rendering_current_viewport()
    }

    /// Insert text.
    pub fn insert_text(&mut self, text: String, pos: Option<Vector2>) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();

        // we need to always deselect all strokes. Even tough changing the pen style deselects too, but only when the pen is actually changed.
        let all_strokes = self.store.stroke_keys_as_rendered();
        self.store.set_selected_keys(&all_strokes, false);

        widget_flags |= self.change_pen_style(PenStyle::Typewriter);

        widget_flags |= self
            .penholder
            .insert_text(text, pos, &mut engine_view_mut!(self));

        widget_flags |= self.store.record(Instant::now());
        widget_flags.redraw = true;
        widget_flags
    }

    /// Insert the stroke content.
    ///
    /// The data usually comes from the clipboard, drag-and-drop, ..
    pub fn insert_stroke_content(
        &mut self,
        content: StrokeContent,
        pos: Vector2,
        resize: ImageSizeOption,
    ) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();

        // we need to always deselect all strokes
        // even though changing the pen style deselects too, but only when the pen is actually different.
        let all_strokes = self.store.stroke_keys_as_rendered();
        self.store.set_selected_keys(&all_strokes, false);
        widget_flags |= self.change_pen_style(PenStyle::Selector);

        // calculate ratio
        let ratio = match resize {
            ImageSizeOption::ResizeImage(resize) => {
                calculate_resize_ratio(resize, content.size().unwrap(), pos)
            }
            _ => 1.0f64,
        };
        let inserted_keys = self.store.insert_stroke_content(content, ratio, pos);

        // Remap DiagramIds on pasted DiagramNodes & DiagramConnectors so copies are independent
        // while preserving internal arrow links between the pasted nodes.
        let mut id_map = std::collections::HashMap::new();
        for &key in &inserted_keys {
            if let Some(crate::strokes::Stroke::DiagramNode(node)) = self.store.get_stroke_mut(key)
            {
                let new_id = crate::diagram::DiagramId::new();
                id_map.insert(node.id, new_id);
                node.id = new_id;
            }
        }
        if !id_map.is_empty()
            || inserted_keys.iter().any(|&k| {
                matches!(
                    self.store.get_stroke_ref(k),
                    Some(crate::strokes::Stroke::DiagramConnector(_))
                )
            })
        {
            let lookup = crate::diagram::ops::collect_diagram_nodes(&self.store);
            for &key in &inserted_keys {
                if let Some(crate::strokes::Stroke::DiagramConnector(conn)) =
                    self.store.get_stroke_mut(key)
                {
                    conn.id = crate::diagram::DiagramId::new();
                    if let crate::diagram::ConnectorEndpoint::Attached { node_id, .. } =
                        &mut conn.start
                    {
                        if let Some(&mapped) = id_map.get(node_id) {
                            *node_id = mapped;
                        }
                    }
                    if let crate::diagram::ConnectorEndpoint::Attached { node_id, .. } =
                        &mut conn.end
                    {
                        if let Some(&mapped) = id_map.get(node_id) {
                            *node_id = mapped;
                        }
                    }
                    conn.recompute_route(|id| lookup.get(&id));
                }
            }
            crate::diagram::ops::reroute_all_connectors(&mut self.store);
        }

        // re generate view
        self.store.update_geometry_for_strokes(&inserted_keys);
        self.store.regenerate_rendering_in_viewport_threaded(
            self.tasks_tx.clone(),
            false,
            self.camera.viewport(),
            self.camera.image_scale(),
        );

        widget_flags |= self
            .penholder
            .current_pen_update_state(&mut engine_view_mut!(self));

        widget_flags |= self.store.record(Instant::now());
        widget_flags.redraw = true;

        widget_flags
    }
}

/// How much of the font size a line of the text covers with ink, from its highest letter down to its
/// lowest, for a usual typeface.
fn ink_height_in_ems(text: &str) -> f64 {
    const X_HEIGHT: f64 = 0.5;
    const ASCENDER: f64 = 0.72;
    const DESCENDER: f64 = 0.2;
    let reaches_up = |c: char| {
        c.is_uppercase()
            || c.is_ascii_digit()
            || "bdfhijklt".contains(c)
            || (!c.is_ascii() && c.is_alphabetic())
    };
    let top = if text.chars().any(reaches_up) {
        ASCENDER
    } else {
        X_HEIGHT
    };
    let bottom = if text.chars().any(|c| "gjpqy".contains(c)) {
        DESCENDER
    } else {
        0.0
    };
    top + bottom
}
