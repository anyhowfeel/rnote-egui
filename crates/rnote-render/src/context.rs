use crate::text::{Text, TextLayout, TextRun};
use kurbo::{Affine, BezPath, Point, Rect, Shape, Size};
use piet::{Color, Error, FixedGradient, ImageFormat, InterpolationMode, IntoBrush, StrokeStyle};
use std::borrow::Cow;
use std::sync::Arc;

/// Flattening tolerance when converting non-path shapes, in user space units.
const SHAPE_TOLERANCE: f64 = 0.01;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FillRule {
    NonZero,
    EvenOdd,
}

/// The drawing target behind a [RenderCx]. Transforms are always given explicitly;
/// `save`/`restore` only need to track the clip.
pub(crate) trait Backend {
    fn save(&mut self);
    fn restore(&mut self);
    fn clip(&mut self, path: &BezPath, transform: Affine);
    fn fill(&mut self, path: &BezPath, color: Color, rule: FillRule, transform: Affine);
    fn stroke(
        &mut self,
        path: &BezPath,
        color: Color,
        width: f64,
        style: &StrokeStyle,
        transform: Affine,
    );
    fn draw_image(
        &mut self,
        image: &Image,
        src: Rect,
        dst: Rect,
        interp: InterpolationMode,
        transform: Affine,
    );
    /// Draws a complete SVG document scaled into `dst`.
    fn draw_svg(&mut self, svg: &str, dst: Rect, transform: Affine) -> anyhow::Result<()>;
    /// Whether text arrives as [TextRun]s through [Backend::draw_text_run] instead of glyph outlines.
    fn emits_text(&self) -> bool {
        false
    }
    fn draw_text_run(&mut self, _run: &TextRun, _transform: Affine) {}
    /// `region` is in device space; ignores clip and transform.
    fn clear(&mut self, region: Option<Rect>, color: Color);
}

/// The piet render context of Rnote, drawing either into pixels ([crate::render_raster])
/// or into SVG ([crate::render_svg]).
pub struct RenderCx<'a> {
    backend: &'a mut dyn Backend,
    text: Text,
    transform: Affine,
    saved: Vec<Affine>,
}

impl<'a> RenderCx<'a> {
    pub(crate) fn new(backend: &'a mut dyn Backend, transform: Affine) -> Self {
        Self {
            backend,
            text: Text::new(),
            transform,
            saved: Vec::new(),
        }
    }

    /// Draws a complete SVG document (with xml header and root element) scaled into `dst`.
    pub fn draw_svg(&mut self, svg: &str, dst: Rect) -> anyhow::Result<()> {
        self.backend.draw_svg(svg, dst, self.transform)
    }

    pub(crate) fn emits_text(&self) -> bool {
        self.backend.emits_text()
    }

    pub(crate) fn draw_text_run(&mut self, run: &TextRun) {
        self.backend.draw_text_run(run, self.transform);
    }

    fn fill_impl(&mut self, shape: impl Shape, brush: &impl IntoBrush<Self>, rule: FillRule) {
        let color = brush.make_brush(self, || shape.bounding_box()).0;
        self.backend.fill(
            &shape.into_path(SHAPE_TOLERANCE),
            color,
            rule,
            self.transform,
        );
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Brush(Color);

impl<'a> IntoBrush<RenderCx<'a>> for Brush {
    fn make_brush<'b>(
        &'b self,
        _piet: &mut RenderCx<'a>,
        _bbox: impl FnOnce() -> Rect,
    ) -> Cow<'b, Brush> {
        Cow::Borrowed(self)
    }
}

/// RGBA8 premultiplied image.
#[derive(Debug, Clone)]
pub struct Image(pub(crate) Arc<tiny_skia::Pixmap>);

impl piet::Image for Image {
    fn size(&self) -> Size {
        Size::new(self.0.width() as f64, self.0.height() as f64)
    }
}

impl Image {
    fn from_buffer(
        width: usize,
        height: usize,
        stride: usize,
        buf: &[u8],
        format: ImageFormat,
    ) -> Result<Self, Error> {
        let bpp = format.bytes_per_pixel();
        if stride < width * bpp
            || buf.len() < piet::util::expected_image_buffer_size(width * bpp, height, stride)
        {
            return Err(Error::InvalidInput);
        }
        let mut pixmap =
            tiny_skia::Pixmap::new(width as u32, height as u32).ok_or(Error::InvalidInput)?;
        let dst = pixmap.data_mut();
        for y in 0..height {
            let row = &buf[y * stride..y * stride + width * bpp];
            for (x, px) in row.chunks_exact(bpp).enumerate() {
                let [r, g, b, a] = match format {
                    ImageFormat::Grayscale => [px[0], px[0], px[0], 255],
                    ImageFormat::Rgb => [px[0], px[1], px[2], 255],
                    ImageFormat::RgbaPremul => [px[0], px[1], px[2], px[3]],
                    ImageFormat::RgbaSeparate => {
                        let a = px[3];
                        let premul = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
                        [premul(px[0]), premul(px[1]), premul(px[2]), a]
                    }
                    _ => return Err(Error::NotSupported),
                };
                let i = (y * width + x) * 4;
                dst[i..i + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
        Ok(Self(Arc::new(pixmap)))
    }
}

impl piet::RenderContext for RenderCx<'_> {
    type Brush = Brush;
    type Text = Text;
    type TextLayout = TextLayout;
    type Image = Image;

    fn status(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn solid_brush(&mut self, color: Color) -> Brush {
        Brush(color)
    }

    fn gradient(&mut self, _gradient: impl Into<FixedGradient>) -> Result<Brush, Error> {
        Err(Error::NotSupported)
    }

    fn clear(&mut self, region: impl Into<Option<Rect>>, color: Color) {
        self.backend.clear(region.into(), color);
    }

    fn stroke(&mut self, shape: impl Shape, brush: &impl IntoBrush<Self>, width: f64) {
        self.stroke_styled(shape, brush, width, &StrokeStyle::default());
    }

    fn stroke_styled(
        &mut self,
        shape: impl Shape,
        brush: &impl IntoBrush<Self>,
        width: f64,
        style: &StrokeStyle,
    ) {
        let color = brush.make_brush(self, || shape.bounding_box()).0;
        self.backend.stroke(
            &shape.into_path(SHAPE_TOLERANCE),
            color,
            width,
            style,
            self.transform,
        );
    }

    fn fill(&mut self, shape: impl Shape, brush: &impl IntoBrush<Self>) {
        self.fill_impl(shape, brush, FillRule::NonZero);
    }

    fn fill_even_odd(&mut self, shape: impl Shape, brush: &impl IntoBrush<Self>) {
        self.fill_impl(shape, brush, FillRule::EvenOdd);
    }

    fn clip(&mut self, shape: impl Shape) {
        self.backend
            .clip(&shape.into_path(SHAPE_TOLERANCE), self.transform);
    }

    fn text(&mut self) -> &mut Text {
        &mut self.text
    }

    fn draw_text(&mut self, layout: &TextLayout, pos: impl Into<Point>) {
        layout.draw(self, pos.into());
    }

    fn save(&mut self) -> Result<(), Error> {
        self.saved.push(self.transform);
        self.backend.save();
        Ok(())
    }

    fn restore(&mut self) -> Result<(), Error> {
        let transform = self.saved.pop().ok_or(Error::StackUnbalance)?;
        self.transform = transform;
        self.backend.restore();
        Ok(())
    }

    fn finish(&mut self) -> Result<(), Error> {
        Ok(())
    }

    fn transform(&mut self, transform: Affine) {
        self.transform *= transform;
    }

    fn make_image_with_stride(
        &mut self,
        width: usize,
        height: usize,
        stride: usize,
        buf: &[u8],
        format: ImageFormat,
    ) -> Result<Image, Error> {
        Image::from_buffer(width, height, stride, buf, format)
    }

    fn draw_image(&mut self, image: &Image, dst_rect: impl Into<Rect>, interp: InterpolationMode) {
        let src = piet::Image::size(image).to_rect();
        self.draw_image_area(image, src, dst_rect, interp);
    }

    fn draw_image_area(
        &mut self,
        image: &Image,
        src_rect: impl Into<Rect>,
        dst_rect: impl Into<Rect>,
        interp: InterpolationMode,
    ) {
        self.backend.draw_image(
            image,
            src_rect.into(),
            dst_rect.into(),
            interp,
            self.transform,
        );
    }

    fn capture_image_area(&mut self, _src_rect: impl Into<Rect>) -> Result<Image, Error> {
        Err(Error::NotSupported)
    }

    /// Draws an image of the blurred rect at device resolution, so the cost grows with its area.
    fn blurred_rect(&mut self, rect: Rect, blur_radius: f64, brush: &impl IntoBrush<Self>) {
        let color = brush.make_brush(self, || rect).0;
        let scale = self.transform.determinant().abs().sqrt();
        if blur_radius <= 0.0 || scale <= 0.0 {
            self.fill(rect, &Brush(color));
            return;
        }
        let device_rect = Affine::scale(scale).transform_rect_bbox(rect);
        let size = piet::util::size_for_blurred_rect(device_rect, blur_radius * scale);
        let (width, height) = (size.width as usize, size.height as usize);
        let mut mask = vec![0; width * height];
        let mask_rect =
            piet::util::compute_blurred_rect(device_rect, blur_radius * scale, width, &mut mask);
        let (r, g, b, a) = color.as_rgba8();
        let premul = |c: u8, m: u8| ((c as u32 * a as u32 * m as u32 + 32512) / 65025) as u8;
        let pixels: Vec<u8> = mask
            .into_iter()
            .flat_map(|m| [premul(r, m), premul(g, m), premul(b, m), premul(255, m)])
            .collect();
        if let Ok(image) =
            Image::from_buffer(width, height, width * 4, &pixels, ImageFormat::RgbaPremul)
        {
            let dst = Affine::scale(scale.recip()).transform_rect_bbox(mask_rect);
            self.draw_image(&image, dst, InterpolationMode::Bilinear);
        }
    }

    fn current_transform(&self) -> Affine {
        self.transform
    }
}
