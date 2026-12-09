use crate::RenderCx;
use kurbo::{Affine, BezPath, Point, Rect, Size};
use parley::fontique::{Blob, Collection, CollectionOptions, SourceCache};
use parley::{
    Affinity, Alignment, AlignmentOptions, Cursor, FontContext, FontFamilyName, GenericFamily,
    GlyphRun, LayoutContext, PositionedLayoutItem, StyleProperty,
};
use piet::util::LayoutDefaults;
use piet::{
    Color, Error, FontFamily, FontStyle, HitTestPoint, HitTestPosition, LineMetric, RenderContext,
    TextAlignment, TextAttribute, TextStorage,
};
use skrifa::instance::{LocationRef, NormalizedCoord};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::string::StringId;
use skrifa::{MetadataProvider, Tag};
use std::borrow::Cow;
use std::cell::RefCell;
use std::ops::{Range, RangeBounds};
use std::sync::{Arc, LazyLock, Mutex};

type TextBrush = [u8; 4];

/// The font collection is shared (registered fonts are visible everywhere), layout contexts are per thread.
static SHARED_FONTS: LazyLock<Mutex<FontContext>> = LazyLock::new(|| {
    Mutex::new(FontContext {
        collection: Collection::new(CollectionOptions {
            shared: true,
            system_fonts: true,
        }),
        source_cache: SourceCache::new_shared(),
    })
});

struct Contexts {
    fonts: FontContext,
    layout: LayoutContext<TextBrush>,
}

thread_local! {
    static CONTEXTS: RefCell<Contexts> = RefCell::new(Contexts {
        fonts: SHARED_FONTS.lock().unwrap().clone(),
        layout: LayoutContext::new(),
    });
}

/// Registers font data (a font file or collection) for text layout on all threads and for SVG parsing.
/// Returns the names of the registered families.
pub fn register_font(data: Vec<u8>) -> Vec<String> {
    let data = Arc::new(data);
    crate::register_usvg_font(Arc::clone(&data));
    let mut fonts = SHARED_FONTS.lock().unwrap();
    let families = fonts.collection.register_fonts(Blob::new(data), None);
    families
        .into_iter()
        .filter_map(|(id, _)| fonts.collection.family_name(id).map(str::to_owned))
        .collect()
}

/// Names of all font families available for text layout (system and registered fonts), sorted.
pub fn font_families() -> Vec<String> {
    let mut families: Vec<String> = SHARED_FONTS
        .lock()
        .unwrap()
        .collection
        .family_names()
        .map(str::to_owned)
        .collect();
    families.sort_unstable_by_key(|name| name.to_lowercase());
    families.dedup();
    families
}

/// The piet text factory. Cheap to create, usable without a render context.
#[derive(Debug, Clone, Default)]
pub struct Text;

impl Text {
    pub fn new() -> Self {
        Self
    }
}

impl piet::Text for Text {
    type TextLayoutBuilder = TextLayoutBuilder;
    type TextLayout = TextLayout;

    fn font_family(&mut self, family_name: &str) -> Option<FontFamily> {
        match FontFamilyName::parse(family_name)? {
            FontFamilyName::Generic(GenericFamily::Serif) => Some(FontFamily::SERIF),
            FontFamilyName::Generic(GenericFamily::SansSerif) => Some(FontFamily::SANS_SERIF),
            FontFamilyName::Generic(GenericFamily::Monospace) => Some(FontFamily::MONOSPACE),
            FontFamilyName::Generic(GenericFamily::SystemUi) => Some(FontFamily::SYSTEM_UI),
            FontFamilyName::Generic(_) => None,
            FontFamilyName::Named(name) => CONTEXTS.with_borrow_mut(|cx| {
                cx.fonts
                    .collection
                    .family_by_name(&name)
                    .map(|family| FontFamily::new_unchecked(family.name()))
            }),
        }
    }

    fn load_font(&mut self, data: &[u8]) -> Result<FontFamily, Error> {
        register_font(data.to_vec())
            .into_iter()
            .next()
            .map(FontFamily::new_unchecked)
            .ok_or(Error::FontLoadingFailed)
    }

    fn new_text_layout(&mut self, text: impl TextStorage) -> TextLayoutBuilder {
        TextLayoutBuilder {
            text: Arc::from(text.as_str()),
            defaults: LayoutDefaults::default(),
            ranges: Vec::new(),
            max_width: f64::INFINITY,
            alignment: TextAlignment::Start,
        }
    }
}

pub struct TextLayoutBuilder {
    text: Arc<str>,
    defaults: LayoutDefaults,
    ranges: Vec<(Range<usize>, TextAttribute)>,
    max_width: f64,
    alignment: TextAlignment,
}

impl piet::TextLayoutBuilder for TextLayoutBuilder {
    type Out = TextLayout;

    fn max_width(mut self, width: f64) -> Self {
        self.max_width = width;
        self
    }

    fn alignment(mut self, alignment: TextAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    fn default_attribute(mut self, attribute: impl Into<TextAttribute>) -> Self {
        self.defaults.set(attribute);
        self
    }

    fn range_attribute(
        mut self,
        range: impl RangeBounds<usize>,
        attribute: impl Into<TextAttribute>,
    ) -> Self {
        let range = piet::util::resolve_range(range, self.text.len());
        self.ranges.push((range, attribute.into()));
        self
    }

    fn build(self) -> Result<TextLayout, Error> {
        let layout = CONTEXTS.with_borrow_mut(|Contexts { fonts, layout }| {
            let mut builder = layout.ranged_builder(fonts, &self.text, 1.0, false);
            let d = &self.defaults;
            for attribute in [
                TextAttribute::FontFamily(d.font.clone()),
                TextAttribute::FontSize(d.font_size),
                TextAttribute::Weight(d.weight),
                TextAttribute::TextColor(d.fg_color),
                TextAttribute::Style(d.style),
                TextAttribute::Underline(d.underline),
                TextAttribute::Strikethrough(d.strikethrough),
            ] {
                builder.push_default(style_property(attribute));
            }
            for (range, attribute) in self.ranges {
                builder.push(style_property(attribute), range);
            }
            let mut layout = builder.build(&self.text);
            let alignment = match self.alignment {
                TextAlignment::Start => Alignment::Start,
                TextAlignment::End => Alignment::End,
                TextAlignment::Center => Alignment::Center,
                TextAlignment::Justified => Alignment::Justify,
            };
            layout.set_alignment(alignment, AlignmentOptions::default());
            layout.break_all_lines(self.max_width.is_finite().then_some(self.max_width as f32));
            layout
        });
        Ok(TextLayout::new(self.text, layout))
    }
}

fn style_property(attribute: TextAttribute) -> StyleProperty<'static, TextBrush> {
    match attribute {
        TextAttribute::FontFamily(family) => StyleProperty::FontFamily(parley_family(&family)),
        TextAttribute::FontSize(size) => StyleProperty::FontSize(size as f32),
        TextAttribute::Weight(weight) => {
            StyleProperty::FontWeight(parley::FontWeight::new(weight.to_raw() as f32))
        }
        TextAttribute::TextColor(color) => StyleProperty::Brush(text_brush(color)),
        TextAttribute::Style(FontStyle::Regular) => {
            StyleProperty::FontStyle(parley::FontStyle::Normal)
        }
        TextAttribute::Style(FontStyle::Italic) => {
            StyleProperty::FontStyle(parley::FontStyle::Italic)
        }
        TextAttribute::Underline(underline) => StyleProperty::Underline(underline),
        TextAttribute::Strikethrough(strikethrough) => StyleProperty::Strikethrough(strikethrough),
    }
}

fn parley_family(family: &FontFamily) -> parley::FontFamily<'static> {
    let name = if family.is_generic() {
        FontFamilyName::parse(family.name())
            .unwrap_or(FontFamilyName::Generic(GenericFamily::SansSerif))
            .into_owned()
    } else {
        FontFamilyName::Named(Cow::Owned(family.name().to_owned()))
    };
    // Generic fallbacks keep text visible when the family is missing.
    parley::FontFamily::List(Cow::Owned(vec![
        name,
        FontFamilyName::Generic(GenericFamily::SansSerif),
    ]))
}

fn text_brush(color: Color) -> TextBrush {
    let (r, g, b, a) = color.as_rgba8();
    [r, g, b, a]
}

#[derive(Clone)]
pub struct TextLayout {
    text: Arc<str>,
    layout: Arc<parley::Layout<TextBrush>>,
    lines: Arc<[LineMetric]>,
    /// Horizontal shift so the leftmost line starts at x = 0, like pango's logical origin.
    x_offset: f64,
    size: Size,
    trailing_whitespace_width: f64,
}

impl std::fmt::Debug for TextLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextLayout")
            .field("text", &self.text)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl TextLayout {
    fn new(text: Arc<str>, layout: parley::Layout<TextBrush>) -> Self {
        let mut lines = Vec::with_capacity(layout.len() + 1);
        let mut x_offset = f64::INFINITY;
        for line in layout.lines() {
            let m = line.metrics();
            let start_offset = line.text_range().start;
            let mut end_offset = line.text_range().end;
            end_offset += match text.as_bytes()[end_offset..] {
                [b'\r', b'\n', ..] => 2,
                [b'\r' | b'\n', ..] => 1,
                _ => 0,
            };
            let line_text = &text[start_offset..end_offset];
            lines.push(LineMetric {
                start_offset,
                end_offset,
                trailing_whitespace: line_text.len() - line_text.trim_end().len(),
                baseline: (m.baseline - m.block_min_coord) as f64,
                height: (m.block_max_coord - m.block_min_coord) as f64,
                y_offset: m.block_min_coord as f64,
            });
            x_offset = x_offset.min(m.offset as f64);
        }
        if lines.is_empty() {
            lines.push(empty_line_metric(&layout));
        }
        let height = lines.last().map_or(0.0, |l| l.y_offset + l.height);
        Self {
            size: Size::new(layout.width() as f64, height),
            trailing_whitespace_width: layout.full_width() as f64,
            x_offset: if x_offset.is_finite() { x_offset } else { 0.0 },
            lines: lines.into(),
            layout: Arc::new(layout),
            text,
        }
    }

    pub(crate) fn draw(&self, cx: &mut RenderCx, origin: Point) {
        let origin = origin - kurbo::Vec2::new(self.x_offset, 0.0);
        let emits_text = cx.emits_text();
        for text_run in self.text_runs(origin) {
            if emits_text {
                cx.draw_text_run(&text_run);
            } else if text_run.color_font {
                draw_color_glyphs(cx, &text_run);
            }
        }
        for line in self.layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                if !emits_text {
                    draw_glyph_outlines(cx, &glyph_run, origin);
                }
                draw_decorations(cx, &glyph_run, origin);
            }
        }
    }

    /// The text as runs of one font and color, positioned per cluster.
    fn text_runs(&self, origin: Point) -> Vec<TextRun<'_>> {
        let mut text_runs = Vec::new();
        for line in self.layout.lines() {
            let m = line.metrics();
            let mut x = origin.x + (m.offset + m.inline_min_coord) as f64;
            let baseline = origin.y + m.baseline as f64;
            for run in line.runs() {
                let font = run.font();
                let Ok(font_ref) = skrifa::FontRef::from_index(font.data.as_ref(), font.index)
                else {
                    x += run.advance() as f64;
                    continue;
                };
                let mut text_run: Option<TextRun> = None;
                for cluster in run.visual_clusters() {
                    let [r, g, b, a] = cluster.style().brush;
                    let color = Color::rgba8(r, g, b, a);
                    text_runs.extend(text_run.take_if(|t| t.color != color));
                    let text_run = text_run.get_or_insert_with(|| TextRun {
                        text: &self.text,
                        family: family_name(&font_ref),
                        size: run.font_size() as f64,
                        weight: run.font_attrs().weight.value(),
                        italic: run.font_attrs().style != parley::fontique::FontStyle::Normal,
                        variations: variations(&font_ref, &skrifa_coords(&run)),
                        color,
                        skew: synthesized_skew(&run),
                        embolden: run.synthesis().embolden(),
                        baseline,
                        color_font: is_color_font(&font_ref),
                        clusters: Vec::new(),
                    });
                    let range = cluster.text_range();
                    match text_run.clusters.last_mut() {
                        Some((_, last)) if cluster.is_ligature_continuation() => {
                            *last = last.start.min(range.start)..last.end.max(range.end);
                        }
                        _ if cluster.is_hard_line_break() => {}
                        _ => text_run.clusters.push((x, range)),
                    }
                    x += cluster.advance() as f64;
                }
                text_runs.extend(text_run);
            }
        }
        text_runs
    }

    fn line_for_index(&self, idx: usize) -> usize {
        self.lines
            .iter()
            .position(|l| l.start_offset <= idx && idx < l.end_offset)
            .unwrap_or(self.lines.len() - 1)
    }
}

fn draw_glyph_outlines(cx: &mut RenderCx, glyph_run: &GlyphRun<'_, TextBrush>, origin: Point) {
    let run = glyph_run.run();
    let font = run.font();
    let Ok(font_ref) = skrifa::FontRef::from_index(font.data.as_ref(), font.index) else {
        return;
    };
    let font_size = run.font_size();
    if is_color_font(&font_ref) {
        return;
    }
    let [r, g, b, a] = glyph_run.style().brush;
    let brush = cx.solid_brush(Color::rgba8(r, g, b, a));
    let outlines = font_ref.outline_glyphs();
    let coords = skrifa_coords(run);
    let skew = synthesized_skew(run);
    let mut path = BezPath::new();
    for glyph in glyph_run.positioned_glyphs() {
        let Some(outline) = outlines.get(skrifa::GlyphId::new(glyph.id)) else {
            continue;
        };
        let transform = Affine::translate((origin.x + glyph.x as f64, origin.y + glyph.y as f64))
            * Affine::new([1.0, 0.0, skew, 1.0, 0.0, 0.0])
            * Affine::FLIP_Y;
        let settings = DrawSettings::unhinted(
            skrifa::instance::Size::new(font_size),
            LocationRef::new(&coords),
        );
        let _ = outline.draw(
            settings,
            &mut Pen {
                path: &mut path,
                transform,
            },
        );
    }
    cx.fill(&path, &brush);
    if run.synthesis().embolden() {
        cx.stroke(&path, &brush, embolden_width(font_size as f64));
    }
}

fn draw_decorations(cx: &mut RenderCx, glyph_run: &GlyphRun<'_, TextBrush>, origin: Point) {
    let style = glyph_run.style();
    let metrics = glyph_run.run().font_metrics();
    let decorations = [
        (
            &style.underline,
            metrics.underline_offset,
            metrics.underline_size,
        ),
        (
            &style.strikethrough,
            metrics.strikethrough_offset,
            metrics.strikethrough_size,
        ),
    ];
    for (decoration, default_offset, default_size) in decorations {
        let Some(decoration) = decoration else {
            continue;
        };
        let offset = decoration.offset.unwrap_or(default_offset) as f64;
        let size = decoration.size.unwrap_or(default_size) as f64;
        let x0 = origin.x + glyph_run.offset() as f64;
        let y0 = origin.y + glyph_run.baseline() as f64 - offset;
        let [r, g, b, a] = decoration.brush;
        cx.fill(
            Rect::new(x0, y0, x0 + glyph_run.advance() as f64, y0 + size),
            &Color::rgba8(r, g, b, a),
        );
    }
}

fn skrifa_coords(run: &parley::Run<'_, TextBrush>) -> Vec<NormalizedCoord> {
    run.normalized_coords()
        .iter()
        .map(|c| NormalizedCoord::from_bits(c.to_bits()))
        .collect()
}

/// Horizontal shear of a synthesized oblique, in y-down coordinates.
fn synthesized_skew(run: &parley::Run<'_, TextBrush>) -> f64 {
    run.synthesis()
        .skew()
        .map_or(0.0, |deg| -(deg as f64).to_radians().tan())
}

/// Stroke width that emulates a bold face for fonts without one.
pub(crate) fn embolden_width(font_size: f64) -> f64 {
    font_size / 24.0
}

/// A run of text in one font and color, for backends that keep text as text.
pub(crate) struct TextRun<'a> {
    pub(crate) text: &'a str,
    pub(crate) family: String,
    pub(crate) size: f64,
    pub(crate) weight: f32,
    pub(crate) italic: bool,
    /// Variation axis tags with their values in design units.
    pub(crate) variations: Vec<(String, f32)>,
    pub(crate) color: Color,
    /// Synthesized oblique, see [synthesized_skew]. Applied around the baseline.
    pub(crate) skew: f64,
    pub(crate) embolden: bool,
    pub(crate) baseline: f64,
    pub(crate) color_font: bool,
    /// Start x and byte range in `text` of each cluster (ligatures merged), in visual order.
    pub(crate) clusters: Vec<(f64, Range<usize>)>,
}

/// Whether the font carries colored glyphs, as the emoji fonts of the operating systems do.
pub(crate) fn xml_escape(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(['&', '<', '>', '"', '\'']) {
        return text.into();
    }
    let mut escaped = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            c => escaped.push(c),
        }
    }
    escaped.into()
}

fn is_color_font(font: &skrifa::FontRef) -> bool {
    [b"COLR", b"sbix", b"CBDT"]
        .into_iter()
        .any(|tag| font.table_data(Tag::new(tag)).is_some())
}

/// Color glyphs are layered or bitmap data which outlines can't express, so they are
/// drawn through the SVG renderer.
fn draw_color_glyphs(cx: &mut RenderCx, run: &TextRun) {
    // Generous room around each cluster, the surplus stays transparent
    let (width, height, ascent) = (run.size * 3.0, run.size * 2.0, run.size * 1.5);
    let (r, g, b, a) = run.color.as_rgba8();
    for (x, range) in &run.clusters {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"><text xml:space="preserve" y="{ascent}" font-family="'{}'" font-size="{}" fill="rgb({r},{g},{b})" fill-opacity="{}">{}</text></svg>"#,
            xml_escape(&run.family),
            run.size,
            f64::from(a) / 255.0,
            xml_escape(&run.text[range.clone()]),
        );
        let top_left = Point::new(*x, run.baseline - ascent);
        if let Err(e) = cx.draw_svg(&svg, Rect::from_origin_size(top_left, (width, height))) {
            tracing::error!("drawing a color glyph failed, Err: {e:?}");
        }
    }
}

/// The family name font databases match on: the typographic family if present.
fn family_name(font: &skrifa::FontRef) -> String {
    [StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME]
        .into_iter()
        .find_map(|id| font.localized_strings(id).english_or_first())
        .map(|name| name.chars().collect())
        .unwrap_or_default()
}

/// Maps normalized coordinates back to axis values, ignoring `avar` remapping.
fn variations(font: &skrifa::FontRef, coords: &[NormalizedCoord]) -> Vec<(String, f32)> {
    font.axes()
        .iter()
        .zip(coords)
        .filter(|(_, coord)| coord.to_bits() != 0)
        .map(|(axis, coord)| {
            let t = coord.to_f32();
            let (min, default, max) = (axis.min_value(), axis.default_value(), axis.max_value());
            let value = if t < 0.0 {
                default + t * (default - min)
            } else {
                default + t * (max - default)
            };
            (axis.tag().to_string(), value)
        })
        .collect()
}

fn empty_line_metric(layout: &parley::Layout<TextBrush>) -> LineMetric {
    let (ascent, descent) = layout
        .root_span_metrics()
        .map_or((0.0, 0.0), |m| (m.ascent as f64, m.descent as f64));
    LineMetric {
        baseline: ascent,
        height: ascent + descent,
        ..Default::default()
    }
}

impl piet::TextLayout for TextLayout {
    fn size(&self) -> Size {
        self.size
    }

    fn trailing_whitespace_width(&self) -> f64 {
        self.trailing_whitespace_width
    }

    /// Approximated by the logical bounds.
    fn image_bounds(&self) -> Rect {
        self.size.to_rect()
    }

    fn text(&self) -> &str {
        &self.text
    }

    fn line_text(&self, line_number: usize) -> Option<&str> {
        self.lines.get(line_number).map(|l| &self.text[l.range()])
    }

    fn line_metric(&self, line_number: usize) -> Option<LineMetric> {
        self.lines.get(line_number).cloned()
    }

    fn line_count(&self) -> usize {
        self.lines.len()
    }

    fn hit_test_point(&self, point: Point) -> HitTestPoint {
        let x = point.x + self.x_offset;
        let line_number = self
            .lines
            .iter()
            .position(|l| l.y_offset + l.height >= point.y)
            .unwrap_or(self.lines.len() - 1);
        let line = &self.lines[line_number];
        let y = point.y.clamp(line.y_offset, line.y_offset + line.height);
        let idx = Cursor::from_point(&self.layout, x as f32, y as f32).index();
        let is_inside_x = self.layout.get(line_number).is_some_and(|l| {
            let m = l.metrics();
            x >= m.offset as f64 && x <= (m.offset + m.advance) as f64
        });
        let is_inside_y = point.y >= 0.0 && point.y <= self.size.height;
        HitTestPoint::new(idx, is_inside_x && is_inside_y)
    }

    fn hit_test_text_position(&self, idx: usize) -> HitTestPosition {
        let mut idx = idx.min(self.text.len());
        while !self.text.is_char_boundary(idx) {
            idx -= 1;
        }
        let line_number = self.line_for_index(idx);
        let line = &self.lines[line_number];
        let x = if line_number < self.layout.len() {
            Cursor::from_byte_index(&self.layout, idx, Affinity::Downstream)
                .geometry(&self.layout, 0.0)
                .x0
        } else {
            self.x_offset
        };
        HitTestPosition::new(
            Point::new(x - self.x_offset, line.y_offset + line.baseline),
            line_number,
        )
    }
}

struct Pen<'p> {
    path: &'p mut BezPath,
    transform: Affine,
}

impl Pen<'_> {
    fn pt(&self, x: f32, y: f32) -> Point {
        self.transform * Point::new(x as f64, y as f64)
    }
}

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.pt(x, y);
        self.path.move_to(p);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.pt(x, y);
        self.path.line_to(p);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (c, p) = (self.pt(cx0, cy0), self.pt(x, y));
        self.path.quad_to(c, p);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (c0, c1, p) = (self.pt(cx0, cy0), self.pt(cx1, cy1), self.pt(x, y));
        self.path.curve_to(c0, c1, p);
    }

    fn close(&mut self) {
        self.path.close_path();
    }
}
