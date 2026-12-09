// Imports
use crate::image::Image;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::ext::AabbExt;
use rnote_render::RenderCx;

/// A Svg image.
#[derive(Debug, Clone)]
pub struct Svg {
    /// Svg data String.
    pub svg_data: String,
    /// Bounds of the Svg.
    pub bounds: Aabb,
}

impl Svg {
    pub const MIME_TYPE: &'static str = "image/svg+xml";

    pub fn merge<T>(&mut self, other: T)
    where
        T: IntoIterator<Item = Self>,
    {
        for svg in other {
            self.svg_data += format!("\n{}", svg.svg_data).as_str();
            self.bounds.merge(&svg.bounds);
        }
    }

    /// Returns [Svg::svg_data] as a complete document, including xml headers and a svg
    /// root element that uses the current bounds for both the viewport and the viewbox.
    pub fn to_document(&self) -> String {
        rnote_compose::utils::add_xml_header(&rnote_compose::utils::wrap_svg_root(
            self.svg_data.as_str(),
            Some(self.bounds),
            Some(self.bounds),
            false,
        ))
    }

    /// Simplify the Svg by passing it through [usvg].
    ///
    /// Also moves the bounds to mins: [0., 0.], maxs: extents
    pub fn simplify(&mut self) -> anyhow::Result<()> {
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
        let bounds_simplified = Aabb::new(Vector2::ZERO, self.bounds.extents());
        let svg_data_wrapped = rnote_compose::utils::wrap_svg_root(
            &rnote_compose::utils::remove_xml_header(&self.svg_data),
            Some(bounds_simplified),
            Some(self.bounds),
            false,
        );

        let usvg_tree = rnote_render::parse_svg(&svg_data_wrapped)?;

        // usvg writes a complete document, but Svg.svg_data is a fragment
        self.svg_data = rnote_compose::utils::remove_svg_root(&usvg_tree.to_string(&xml_options));
        self.bounds = bounds_simplified;

        Ok(())
    }

    /// Generate an Svg with a provided closure that draws onto a [RenderCx].
    pub fn gen_with_piet<F>(draw_func: F, mut bounds: Aabb) -> anyhow::Result<Self>
    where
        F: FnOnce(&mut RenderCx) -> anyhow::Result<()>,
    {
        bounds.ensure_positive();
        bounds.assert_valid()?;

        Ok(Self {
            svg_data: rnote_render::render_svg(draw_func)?,
            bounds,
        })
    }

    /// Clips the content to the given bounds.
    pub fn clipped(self, clip_bounds: Aabb) -> anyhow::Result<Self> {
        let id = format!("clip-{}", rnote_compose::utils::svg_random_id_prefix());
        let clip_path = svg::node::element::ClipPath::new()
            .set("id", id.as_str())
            .add(
                svg::node::element::Rectangle::new()
                    .set("x", clip_bounds.mins[0])
                    .set("y", clip_bounds.mins[1])
                    .set("width", clip_bounds.extents()[0])
                    .set("height", clip_bounds.extents()[1]),
            );
        let group = svg::node::element::Group::new()
            .set("clip-path", format!("url(#{id})"))
            .add(svg::node::Blob::new(self.svg_data));

        Ok(Self {
            svg_data: rnote_compose::utils::svg_node_to_string(&clip_path)?
                + &rnote_compose::utils::svg_node_to_string(&group)?,
            bounds: self
                .bounds
                .intersection(&clip_bounds)
                .unwrap_or(clip_bounds),
        })
    }

    /// Generate an image from an Svg.
    pub fn gen_image(&self, image_scale: f64) -> Result<Image, anyhow::Error> {
        let pixels = rnote_render::rasterize_svg(&self.to_document(), image_scale)?;
        Ok(Image::from_pixels(pixels, self.bounds))
    }
}
