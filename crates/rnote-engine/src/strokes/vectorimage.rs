// Imports
use super::content::GeneratedContentImages;
use super::resize::{ImageSizeOption, calculate_resize_ratio};
use super::{Content, Stroke};
use crate::document::Format;
use crate::engine::import::{PdfImportPageSpacing, PdfImportPrefs};
use crate::typeset::{self, Formula};
use crate::{Drawable, Image, Svg};
use anyhow::anyhow;
use hayro::{hayro_interpret, hayro_syntax};
use kurbo::Shape;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::glamx::DAffine2;
use p2d::math::Vector2;
use rayon::iter::{IntoParallelIterator, ParallelIterator};
use rnote_compose::Color;
use rnote_compose::Transformable;
use rnote_compose::ext::{AabbExt, DAffine2Ext};
use rnote_compose::shapes::Rectangle;
use rnote_compose::shapes::Shapeable;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Instant;

/// The size formulas are typeset at, before any scaling.
const FORMULA_FONT_SIZE: f64 = 32.0;
const SVG_TREE_CACHE_CAPACITY: usize = 2;
const SVG_PREVIEW_SCALE: f64 = 0.5;
const SVG_PREVIEW_MAX_PIXELS: f64 = 4_000_000.0;

struct SvgRenderCacheEntry {
    source: VectorImage,
    tree: usvg::Tree,
    document_scale: f64,
    preview: OnceLock<Option<Image>>,
}

static SVG_TREE_CACHE: LazyLock<Mutex<VecDeque<Arc<SvgRenderCacheEntry>>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

fn remove_redundant_page_clips(svg: &mut String, tree: &usvg::Tree) {
    // Hayro wraps individual runs in the PDF's page clip. resvg allocates
    // an isolated layer per clipped group, including page-sized backgrounds.
    // Only drop a clip if every reference is a top-level group fully inside
    // the same plain rectangle. Leave nested clips and real crops intact.
    let mut redundant = std::collections::HashMap::new();
    let children = match tree.root().children() {
        [usvg::Node::Group(wrapper)] if wrapper.clip_path().is_none() => wrapper.children(),
        children => children,
    };
    for node in children {
        let usvg::Node::Group(group) = node else {
            continue;
        };
        let Some(clip) = group.clip_path() else {
            continue;
        };
        if clip.clip_path().is_some()
            || !clip.transform().is_identity()
            || !group.transform().is_identity()
        {
            continue;
        }
        let [usvg::Node::Path(path)] = clip.root().children() else {
            continue;
        };
        let rect = path.data().bounds();
        let bounds = group.layer_bounding_box();
        if path.abs_transform().is_identity()
            && path.is_visible()
            && path.fill().is_some()
            && path.data() == &usvg::tiny_skia_path::PathBuilder::from_rect(rect)
            && bounds.left() > rect.left()
            && bounds.top() > rect.top()
            && bounds.right() < rect.right()
            && bounds.bottom() < rect.bottom()
        {
            *redundant.entry(clip.id()).or_insert(0usize) += 1;
        }
    }
    for (id, count) in redundant {
        let attr = format!(" clip-path=\"url(#{id})\"");
        if svg.matches(&attr).count() == count {
            *svg = svg.replace(&attr, "");
        }
    }
}

fn cached_svg_assets(image: &VectorImage) -> anyhow::Result<Arc<SvgRenderCacheEntry>> {
    let matches = |entry: &SvgRenderCacheEntry| {
        let source = &entry.source;
        source.rectangle.affine == image.rectangle.affine
            && source.rectangle.cuboid.half_extents == image.rectangle.cuboid.half_extents
            && source.intrinsic_size == image.intrinsic_size
            && source.svg_data == image.svg_data
    };
    {
        let mut cache = SVG_TREE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = cache.iter().position(|entry| matches(entry)) {
            let entry = cache.remove(index).expect("located SVG tree cache entry");
            cache.push_back(entry.clone());
            return Ok(entry);
        }
    }

    // Nesting an SVG inside another SVG makes usvg introduce viewport clips.
    // resvg then allocates and masks page-sized layers even for a small crop.
    // For ordinary unrotated pages the output pixmap already clips the page.
    let scale = image.bounds().extents() / image.intrinsic_size;
    let (tree, document_scale) = if image.rectangle.affine.matrix2 == DAffine2::IDENTITY.matrix2
        && scale.x.is_finite()
        && scale.x > 0.0
        && (scale.x - scale.y).abs() <= scale.x * 1e-6
    {
        (rnote_render::parse_svg(&image.svg_data)?, scale.x)
    } else {
        (
            rnote_render::parse_svg(&image.gen_svg()?.to_document())?,
            1.0,
        )
    };
    let entry = Arc::new(SvgRenderCacheEntry {
        tree,
        document_scale,
        source: image.clone(),
        preview: OnceLock::new(),
    });
    let mut cache = SVG_TREE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(cached) = cache.iter().find(|entry| matches(entry)) {
        return Ok(cached.clone());
    }
    cache.push_back(entry.clone());
    while cache.len() > SVG_TREE_CACHE_CAPACITY {
        cache.pop_front();
    }
    Ok(entry)
}

impl SvgRenderCacheEntry {
    fn rasterize(
        &self,
        scale: f64,
        offset: Vector2,
        extent: Vector2,
    ) -> anyhow::Result<rnote_render::Pixels> {
        let offset = offset / self.document_scale;
        let extent = extent / self.document_scale;
        rnote_render::rasterize_svg_tree_region(
            &self.tree,
            scale * self.document_scale,
            offset.x,
            offset.y,
            extent.x,
            extent.y,
        )
    }
}

fn page_preview(assets: &SvgRenderCacheEntry, bounds: Aabb) -> Option<Image> {
    let extent = bounds.extents();
    let area = (extent.x * extent.y).max(1.0);
    let preview_scale = SVG_PREVIEW_SCALE.min((SVG_PREVIEW_MAX_PIXELS / area).sqrt());
    let preview_pixels = assets
        .rasterize(preview_scale, Vector2::ZERO, extent)
        .ok()?;
    // Never double-paint translucent artwork. Ignore edge rounding on opaque pages.
    preview_pixels
        .data
        .chunks_exact(4)
        .enumerate()
        .all(|(i, p)| {
            let w = preview_pixels.width as usize;
            p[3] == 255 || i % w == w - 1 || i / w == preview_pixels.height as usize - 1
        })
        .then(|| Image::from_pixels(preview_pixels, bounds))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename = "vectorimage")]
pub struct VectorImage {
    #[serde(rename = "svg_data")]
    pub svg_data: String,
    #[serde(
        rename = "intrinsic_size",
        with = "rnote_compose::serialize::glam_vector2_dp3"
    )]
    pub intrinsic_size: Vector2,
    #[serde(rename = "rectangle")]
    pub rectangle: Rectangle,
    /// Present if the image is a typeset formula.
    #[serde(rename = "formula", skip_serializing_if = "Option::is_none")]
    pub formula: Option<Formula>,
}

impl Default for VectorImage {
    fn default() -> Self {
        Self {
            svg_data: String::default(),
            intrinsic_size: Vector2::ZERO,
            rectangle: Rectangle::default(),
            formula: None,
        }
    }
}

impl Content for VectorImage {
    fn gen_svg(&self) -> Result<Svg, anyhow::Error> {
        let svg_root = svg::node::element::SVG::new()
            .set("x", -self.rectangle.cuboid.half_extents[0])
            .set("y", -self.rectangle.cuboid.half_extents[1])
            .set("width", 2.0 * self.rectangle.cuboid.half_extents[0])
            .set("height", 2.0 * self.rectangle.cuboid.half_extents[1])
            .set(
                "viewBox",
                format!(
                    "{:.3} {:.3} {:.3} {:.3}",
                    0.0, 0.0, self.intrinsic_size[0], self.intrinsic_size[1]
                ),
            )
            .set("preserveAspectRatio", "none")
            .add(svg::node::Blob::new(self.svg_data.clone()));
        let group = svg::node::element::Group::new()
            .set(
                "transform",
                self.rectangle.affine.to_svg_transform_attr_str(),
            )
            .add(svg_root);
        let svg_data = rnote_compose::utils::svg_node_to_string(&group)?;
        let svg = Svg {
            bounds: self.rectangle.bounds(),
            svg_data,
        };
        Ok(svg)
    }

    fn gen_images(
        &self,
        viewport: Aabb,
        image_scale: f64,
    ) -> Result<GeneratedContentImages, anyhow::Error> {
        // PDF pages can be extremely large. Rasterize only the visible part so a
        // multi-page document does not allocate a full-resolution texture per page.
        let bounds = self.bounds();
        let Some(visible_bounds) = viewport.intersection(&bounds) else {
            return Ok(GeneratedContentImages::Partial {
                images: vec![],
                viewport,
            });
        };
        let assets = cached_svg_assets(self)?;
        let offset = visible_bounds.mins - bounds.mins;
        let extent = visible_bounds.extents();
        // During zoom-out the viewport can grow before the permanent scale
        // changes. Bound temporary allocations even with overscan on all sides.
        let scale = image_scale
            .min(8192. / extent.max_element())
            .min((16_777_216. / extent.element_product()).sqrt());
        let image = Image::from_pixels(assets.rasterize(scale, offset, extent)?, visible_bounds);
        if viewport.contains(&bounds) {
            return Ok(GeneratedContentImages::Full(vec![image]));
        }
        Ok(GeneratedContentImages::Partial {
            images: assets
                .preview
                .get_or_init(|| page_preview(&assets, bounds))
                .iter()
                .cloned()
                .chain([image])
                .collect(),
            viewport,
        })
    }

    fn update_geometry(&mut self) {}
}

// piet can not draw Svgs, so `draw()` rasterizes the Svg from the overridden `gen_svg()`,
// which keeps the actual vector data for exports.
impl Drawable for VectorImage {
    fn draw(&self, cx: &mut impl piet::RenderContext, image_scale: f64) -> anyhow::Result<()> {
        let image = self.gen_svg()?.gen_image(image_scale)?;
        // image_scale does not have a meaning here
        image.draw(cx, image_scale)
    }
}

impl Shapeable for VectorImage {
    fn bounds(&self) -> Aabb {
        self.rectangle.bounds()
    }

    fn hitboxes(&self) -> Vec<Aabb> {
        vec![self.bounds()]
    }

    fn outline_path(&self) -> kurbo::BezPath {
        self.bounds().to_kurbo_rect().to_path(0.25)
    }
}

impl Transformable for VectorImage {
    fn translate(&mut self, offset: Vector2) {
        self.rectangle.translate(offset);
    }

    fn rotate(&mut self, angle: f64, center: Vector2) {
        self.rectangle.rotate(angle, center);
    }

    fn scale(&mut self, scale: Vector2) {
        self.rectangle.scale(scale);
    }
}

impl VectorImage {
    pub fn from_svg_str(
        svg_data: &str,
        pos: Vector2,
        size_option: ImageSizeOption,
    ) -> Result<Self, anyhow::Error> {
        const COORDINATES_PREC: u8 = 3;
        const TRANSFORMS_PREC: u8 = 8;

        let xml_options = usvg::WriteOptions {
            id_prefix: Some(rnote_compose::utils::svg_random_id_prefix()),
            preserve_text: true,
            coordinates_precision: COORDINATES_PREC,
            transforms_precision: TRANSFORMS_PREC,
            use_single_quote: false,
            indent: xmlwriter::Indent::None,
            attributes_indent: xmlwriter::Indent::None,
        };
        let svg_tree = rnote_render::parse_svg(svg_data)?;

        let intrinsic_size = Vector2::new(
            svg_tree.size().width() as f64,
            svg_tree.size().height() as f64,
        );
        let svg_data = svg_tree.to_string(&xml_options);

        let mut affine = DAffine2::IDENTITY;
        let rectangle = match size_option {
            ImageSizeOption::RespectOriginalSize => {
                // Size not given : use the intrinsic size
                affine.append_translation_mut(pos + intrinsic_size * 0.5);
                Rectangle {
                    cuboid: p2d::shape::Cuboid::new(intrinsic_size * 0.5),
                    affine,
                }
            }
            ImageSizeOption::ImposeSize(given_size) => {
                // Size given : use the given size
                affine.append_translation_mut(pos + given_size * 0.5);
                Rectangle {
                    cuboid: p2d::shape::Cuboid::new(given_size * 0.5),
                    affine,
                }
            }
            ImageSizeOption::ResizeImage(resize_struct) => {
                // Resize : calculate the ratio
                let resize_ratio = calculate_resize_ratio(resize_struct, intrinsic_size, pos);
                affine.append_translation_mut(pos + intrinsic_size * resize_ratio * 0.5);
                Rectangle {
                    cuboid: p2d::shape::Cuboid::new(intrinsic_size * resize_ratio * 0.5),
                    affine,
                }
            }
        };

        Ok(Self {
            svg_data,
            intrinsic_size,
            rectangle,
            formula: None,
        })
    }

    /// The typeset formula at its original size.
    pub fn from_formula(formula: Formula) -> anyhow::Result<Self> {
        let svg = typeset::latex_to_svg(&formula.latex, FORMULA_FONT_SIZE, formula.color)?;
        let image = Self::from_svg_str(&svg, Vector2::ZERO, ImageSizeOption::RespectOriginalSize)?;
        Ok(Self {
            formula: Some(formula),
            ..image
        })
    }

    /// Replaces the content with the formula, keeping the center, rotation and glyph size.
    pub fn set_formula(&mut self, formula: Formula) -> anyhow::Result<()> {
        let typeset = Self::from_formula(formula)?;
        let scale = self.rectangle.cuboid.half_extents / self.intrinsic_size;
        self.rectangle.cuboid = p2d::shape::Cuboid::new(typeset.intrinsic_size * scale);
        self.svg_data = typeset.svg_data;
        self.intrinsic_size = typeset.intrinsic_size;
        self.formula = typeset.formula;
        Ok(())
    }

    /// Changes the color of a formula, other images have fixed colors.
    ///
    /// Returns true if the image was modified.
    pub fn recolor_formula(&mut self, recolor: impl FnOnce(Color) -> Color) -> bool {
        let Some(mut formula) = self.formula.clone() else {
            return false;
        };
        formula.color = recolor(formula.color);
        self.set_formula(formula)
            .inspect_err(|e| tracing::error!("recoloring a formula failed, Err: {e:?}"))
            .is_ok()
    }

    pub fn from_pdf_bytes(
        to_be_read: &[u8],
        pdf_import_prefs: PdfImportPrefs,
        insert_pos: Vector2,
        page_range: Option<Range<usize>>,
        format: &Format,
        password: Option<String>,
    ) -> Result<Vec<Stroke>, anyhow::Error> {
        // TODO: how to avoid this allocation without lifetime issues?
        let data = Arc::new(to_be_read.to_vec());
        let pdf = if let Some(password) = password {
            hayro_syntax::Pdf::new_with_password(data, &password)
                .map_err(|err| anyhow!("Creating Pdf instance failed, Err: {err:?}"))?
        } else {
            hayro_syntax::Pdf::new(data)
                .map_err(|err| anyhow!("Creating Pdf instance failed, Err: {err:?}"))?
        };
        let interpreter_settings = hayro_interpret::InterpreterSettings::default();
        let render_settings = hayro_svg::SvgRenderSettings {
            bg_color: [255, 255, 255, 255],
        };
        let pages = pdf.pages();
        let page_range = page_range.unwrap_or(0..pages.len());
        let page_width = if pdf_import_prefs.adjust_document {
            format.width()
        } else {
            format.width() * (pdf_import_prefs.page_width_perc / 100.0)
        };

        // Uniform zoom based on the widest page, keeps relative page sizes.
        let selected_pages: Vec<_> = page_range
            .clone()
            .filter_map(|page_i| pages.get(page_i))
            .collect();
        if selected_pages.is_empty() {
            return Ok(vec![]);
        }
        let max_intrinsic_width = selected_pages
            .iter()
            .map(|page| page.render_dimensions().0 as f64)
            .fold(0.0f64, f64::max);
        if max_intrinsic_width <= 0.0 {
            return Err(anyhow!("PDF pages have zero intrinsic width"));
        }
        let page_zoom_fit = page_width / max_intrinsic_width;

        // Stride for OnePerDocumentPage: start each page on a document page boundary.
        let max_rendered_height = selected_pages
            .iter()
            .map(|page| page.render_dimensions().1 as f64 * page_zoom_fit)
            .fold(0.0f64, f64::max);

        let x = insert_pos[0];
        let mut y = insert_pos[1];
        let first_page = page_range.start;
        let page_jobs = page_range
            .filter_map(|page_i| {
                let page = pages.get(page_i)?;
                let (intrinsic_width, intrinsic_height) = {
                    let dimensions = page.render_dimensions();
                    (dimensions.0 as f64, dimensions.1 as f64)
                };
                let width = intrinsic_width * page_zoom_fit;
                let height = intrinsic_height * page_zoom_fit;
                // Center narrower pages within the import width when adjusting the document.
                let page_x = if pdf_import_prefs.adjust_document {
                    x + (page_width - width) * 0.5
                } else {
                    x
                };
                let bounds = Aabb::new(
                    Vector2::new(page_x, y),
                    Vector2::new(page_x + width, y + height),
                );

                y += match pdf_import_prefs.page_spacing {
                    PdfImportPageSpacing::Continuous => {
                        if pdf_import_prefs.adjust_document {
                            height
                        } else {
                            height + Stroke::IMPORT_OFFSET_DEFAULT[1] * 0.5
                        }
                    }
                    PdfImportPageSpacing::OnePerDocumentPage => {
                        if pdf_import_prefs.adjust_document {
                            max_rendered_height
                        } else {
                            format.height()
                        }
                    }
                };
                Some((page_i, page, bounds))
            })
            .collect::<Vec<_>>();

        // Convert pages concurrently. Each Rayon worker reuses its cache for the
        // pages it handles, avoiding both serial conversion and a shared lock.
        let convert_started = Instant::now();
        let converted: Vec<_> = page_jobs
            .into_par_iter()
            .map_init(
                hayro_svg::RenderCache::new,
                |render_cache, (_, page, bounds)| {
                    let svg_data = hayro_svg::convert(
                        page,
                        render_cache,
                        &interpreter_settings,
                        &render_settings,
                    );
                    // Keep Hayro's shared glyph definitions. Serializing the parsed
                    // tree would expand every glyph occurrence into a separate path.
                    // Namespace IDs as pages can share a single SVG on export.
                    let prefix = rnote_compose::utils::svg_random_id_prefix();
                    let mut svg_data = svg_data
                        .replace(" id=\"", &format!(" id=\"{prefix}"))
                        .replace("href=\"#", &format!("href=\"#{prefix}"))
                        .replace("url(#", &format!("url(#{prefix}"));
                    if pdf_import_prefs.adjust_document {
                        // usvg ignores the CSS background. Make the page opaque so
                        // the cached preview can safely sit under a sharp crop.
                        if let Some(end) = svg_data.find('>') {
                            svg_data.insert_str(
                                end + 1,
                                r#"<rect width="100%" height="100%" fill="white"/>"#,
                            );
                        }
                    }
                    // Only retain compact XML produced by Hayro. Arbitrary SVG
                    // imports still go through from_svg_str and its normalizer.
                    rnote_render::parse_svg(&svg_data)
                        .map(|tree| {
                            remove_redundant_page_clips(&mut svg_data, &tree);
                            let size = tree.size();
                            Stroke::VectorImage(Self {
                                svg_data,
                                intrinsic_size: Vector2::new(
                                    size.width() as f64,
                                    size.height() as f64,
                                ),
                                rectangle: Rectangle {
                                    cuboid: p2d::shape::Cuboid::new(bounds.extents() * 0.5),
                                    affine: DAffine2::from_translation(bounds.center()),
                                },
                                formula: None,
                            })
                        })
                        .map_err(|err| (bounds, err))
                },
            )
            .collect();
        let fallback_count = converted.iter().filter(|result| result.is_err()).count();
        tracing::info!(
            pages = converted.len(),
            fallback_pages = fallback_count,
            elapsed_ms = convert_started.elapsed().as_millis(),
            "converted and validated PDF page SVGs"
        );
        // Retry only failed pages directly from PDF, retaining their original layout.
        // The SVG parser's resource limits still apply to all vector imports.
        let cache = hayro::RenderCache::new();
        let fallback_started = Instant::now();
        let strokes = converted
            .into_iter()
            .enumerate()
            .map(|(index, result)| {
                let (bounds, err) = match result {
                    Ok(stroke) => return Ok(stroke),
                    Err(failure) => failure,
                };
                let page_i = first_page + index;
                tracing::warn!("Rendering PDF page {} as a bitmap: {err}", page_i + 1);
                let page = pages
                    .get(page_i)
                    .ok_or_else(|| anyhow!("Missing PDF page {}", page_i + 1))?;
                let size = bounds.extents();
                let scale = pdf_import_prefs.bitmap_scalefactor;
                let pixels = (size.x * scale).ceil() * (size.y * scale).ceil();
                anyhow::ensure!(
                    pixels > 0. && pixels <= super::BitmapImage::MAX_PDF_PAGE_PIXELS,
                    "PDF page {} exceeds the bitmap limit. Reduce the bitmap scale.",
                    page_i + 1
                );
                let zoom = (scale * page_zoom_fit) as f32;
                let settings = hayro::PixmapSettings {
                    x_scale: zoom,
                    y_scale: zoom,
                    bg_color: hayro::vello_cpu::color::AlphaColor::WHITE,
                };
                let png = hayro::render(
                    page,
                    &cache,
                    &interpreter_settings,
                    &Default::default(),
                    &settings,
                )
                .into_png()?;
                super::BitmapImage::from_image_bytes(
                    &png,
                    bounds.mins,
                    ImageSizeOption::ImposeSize(size),
                )
                .map(Stroke::BitmapImage)
            })
            .collect::<Result<Vec<_>, _>>()?;
        tracing::info!(
            pages = strokes.len(),
            fallback_pages = fallback_count,
            elapsed_ms = fallback_started.elapsed().as_millis(),
            "finished PDF page import"
        );
        Ok(strokes)
    }
}
