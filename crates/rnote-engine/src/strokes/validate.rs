//! Validation of strokes received from untrusted collaboration peers.
use super::Stroke;
use crate::diagram::DiagramId;
use anyhow::{bail, ensure};
use p2d::bounding_volume::Aabb;
use rnote_compose::shapes::Shapeable;
use serde_json::Value;

pub const MAX_PAYLOAD_BYTES: usize = 24 << 20;
const MAX_COORD: f64 = 1.0e7;
const MAX_ARRAY_LEN: usize = 200_000;
const MAX_VALUE_NODES: usize = 2_000_000;
const MAX_TEXT_BYTES: usize = 100_000;
const MAX_LABEL_BYTES: usize = 10_000;
const MAX_SVG_BYTES: usize = 4 << 20;
const MAX_FONT_SIZE: f64 = 4096.0;
const MAX_IMAGE_SIDE: u32 = 8192;
const MAX_IMAGE_BYTES: u64 = 16 << 20;
const MAX_SVG_IMAGES: usize = 16;
const MAX_SVG_IMAGE_BYTES: usize = 3 << 20;
const MAX_SVG_IMAGE_PIXELS: u64 = 16 << 20;
const MAX_ROUTE_POINTS: usize = 1000;
const MAX_TEXT_ATTRIBUTES: usize = 4096;
/// Keys holding identifiers and random seeds, which are legitimately larger than any coordinate.
const ID_KEYS: [&str; 3] = ["id", "node_id", "seed"];

impl Stroke {
    /// Parses and validates a stroke payload received from a peer. Never panics on hostile input.
    pub fn from_remote_payload(payload: &[u8]) -> anyhow::Result<Self> {
        ensure!(payload.len() <= MAX_PAYLOAD_BYTES, "payload too large");
        let value: Value = serde_json::from_slice(payload)?;
        check_value(&value, &mut 0)?;
        let stroke: Stroke = serde_json::from_value(value)?;
        stroke.validate_remote()?;
        Ok(stroke)
    }

    /// Memory the stroke holds once its images are decoded, beyond the payload it arrived in.
    /// Only meaningful for strokes that passed [`Self::validate_remote`].
    pub fn decoded_bytes(&self) -> u64 {
        match self {
            Stroke::VectorImage(v) => 4 * check_inert_svg(&v.svg_data).unwrap_or(0),
            Stroke::BitmapImage(i) => {
                4 * u64::from(i.image.pixel_width) * u64::from(i.image.pixel_height)
            }
            _ => 0,
        }
    }

    /// Rejects strokes that could panic, hang or exhaust memory when rendered.
    pub fn validate_remote(&self) -> anyhow::Result<()> {
        match self {
            Stroke::BrushStroke(_) | Stroke::ShapeStroke(_) => {}
            Stroke::TextStroke(t) => {
                ensure!(t.text.len() <= MAX_TEXT_BYTES, "text too long");
                check_font_size(t.text_style.font_size)?;
                ensure!(
                    t.text_style.ranged_text_attributes.len() <= MAX_TEXT_ATTRIBUTES,
                    "too many text attributes"
                );
                for attr in &t.text_style.ranged_text_attributes {
                    let r = &attr.range;
                    ensure!(
                        r.start <= r.end
                            && t.text.is_char_boundary(r.start.min(t.text.len()))
                            && r.end <= t.text.len()
                            && t.text.is_char_boundary(r.end),
                        "invalid text attribute range"
                    );
                    if let super::textstroke::TextAttribute::FontSize(size) = attr.attribute {
                        check_font_size(size)?;
                    }
                }
                if let Some(w) = t.text_style.max_width() {
                    ensure!(w.is_finite(), "invalid text width");
                }
            }
            Stroke::VectorImage(v) => {
                ensure!(v.svg_data.len() <= MAX_SVG_BYTES, "svg too large");
                check_inert_svg(&v.svg_data)?;
                if let Some(f) = &v.formula {
                    ensure!(f.latex.len() <= MAX_LABEL_BYTES, "formula too long");
                }
                check_positive_extent(self.bounds())?;
            }
            Stroke::BitmapImage(i) => {
                let img = &i.image;
                let (w, h) = (img.pixel_width, img.pixel_height);
                ensure!(
                    (1..=MAX_IMAGE_SIDE).contains(&w) && (1..=MAX_IMAGE_SIDE).contains(&h),
                    "invalid image dimensions"
                );
                let expected = 4 * u64::from(w) * u64::from(h);
                ensure!(
                    expected <= MAX_IMAGE_BYTES && img.data.len() as u64 == expected,
                    "image data does not match dimensions"
                );
                check_positive_extent(self.bounds())?;
            }
            Stroke::DiagramNode(n) => {
                ensure!(n.id.0 <= DiagramId::MAX, "diagram id out of range");
                ensure!(
                    n.label.len() <= MAX_LABEL_BYTES && n.secondary_label.len() <= MAX_LABEL_BYTES,
                    "label too long"
                );
                check_font_size(n.text_style.font_size)?;
                check_font_size(n.style.stroke_width)?;
            }
            Stroke::DiagramConnector(c) => {
                ensure!(c.id.0 <= DiagramId::MAX, "diagram id out of range");
                ensure!(
                    [&c.label, &c.label_start, &c.label_end]
                        .iter()
                        .all(|l| l.len() <= MAX_LABEL_BYTES),
                    "label too long"
                );
                ensure!(
                    c.waypoints.len() <= MAX_ROUTE_POINTS
                        && c.cached_points.len() <= MAX_ROUTE_POINTS,
                    "too many route points"
                );
                check_font_size(c.label_text.font_size)?;
            }
        }
        check_bounds(self.bounds())
    }
}

fn check_value(value: &Value, nodes: &mut usize) -> anyhow::Result<()> {
    *nodes += 1;
    ensure!(*nodes <= MAX_VALUE_NODES, "too many values");
    match value {
        Value::Number(n) => {
            ensure!(
                n.as_f64()
                    .is_some_and(|f| f.is_finite() && f.abs() <= MAX_COORD),
                "number out of range"
            );
        }
        Value::Array(items) => {
            ensure!(items.len() <= MAX_ARRAY_LEN, "array too long");
            for item in items {
                check_value(item, nodes)?;
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                if matches!(item, Value::Number(_)) && ID_KEYS.contains(&key.as_str()) {
                    *nodes += 1;
                } else {
                    check_value(item, nodes)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_font_size(size: f64) -> anyhow::Result<()> {
    ensure!(
        size.is_finite() && (0.0..=MAX_FONT_SIZE).contains(&size),
        "invalid size"
    );
    Ok(())
}

fn check_bounds(b: Aabb) -> anyhow::Result<()> {
    let ok = [b.mins.x, b.mins.y, b.maxs.x, b.maxs.y]
        .iter()
        .all(|v| v.is_finite() && v.abs() <= MAX_COORD);
    if !ok {
        bail!("bounds out of range");
    }
    Ok(())
}

fn check_positive_extent(b: Aabb) -> anyhow::Result<()> {
    let e = b.extents();
    ensure!(e.x > 0.0 && e.y > 0.0, "zero-size image");
    Ok(())
}

/// Accepts an svg only if it holds no scripts, doctype/entities, or references outside the
/// document (embedded `data:` png/jpeg `<image>`s excepted), stays within the complexity limits,
/// so rendering it can never read files or the network or exhaust memory.
/// Returns the total pixel count of the embedded images.
fn check_inert_svg(svg: &str) -> anyhow::Result<u64> {
    let s = svg.to_ascii_lowercase();
    const BANNED: [&str; 7] = [
        "<script",
        "<!entity",
        "<foreignobject",
        "@import",
        "xml:base",
        "src=",
        "<iframe",
    ];
    ensure!(
        !BANNED.iter().any(|b| s.contains(b)),
        "svg has active content"
    );
    ensure!(refs_are_local(&s, "url("), "svg has external references");
    rnote_render::check_svg_limits(svg, rnote_render::SYNC_LIMITS)?;

    let doc = roxmltree::Document::parse(svg)?;
    let (mut images, mut pixels) = (0, 0);
    for node in doc.descendants().filter(|n| n.is_element()) {
        let is_image = node.tag_name().name() == "image";
        images += usize::from(is_image);
        ensure!(images <= MAX_SVG_IMAGES, "too many embedded images");
        for href in node.attributes().filter(|a| a.name() == "href") {
            if is_image {
                pixels += check_data_image(href.value())?;
                ensure!(pixels <= MAX_SVG_IMAGE_PIXELS, "embedded images too large");
            } else {
                ensure!(
                    href.value().trim_start().starts_with('#'),
                    "svg has external references"
                );
            }
        }
    }
    Ok(pixels)
}

/// Accepts only `data:image/png|jpeg;base64,` whose decoded bytes really are that format and
/// whose header-declared size is within bounds, without decoding any pixels.
fn check_data_image(href: &str) -> anyhow::Result<u64> {
    use base64::Engine;
    use image::ImageFormat;
    let rest = href.trim().strip_prefix("data:image/").unwrap_or_default();
    let (mime, b64) = rest.split_once(";base64,").unwrap_or_default();
    let format = match mime {
        "png" => ImageFormat::Png,
        "jpeg" => ImageFormat::Jpeg,
        _ => bail!("svg image is not an embedded png or jpeg"),
    };
    ensure!(
        b64.len() <= MAX_SVG_IMAGE_BYTES * 4 / 3 + 4,
        "svg image too large"
    );
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim())?;
    ensure!(bytes.len() <= MAX_SVG_IMAGE_BYTES, "svg image too large");
    ensure!(
        image::guess_format(&bytes)? == format,
        "svg image type mismatch"
    );
    let (w, h) =
        image::ImageReader::with_format(std::io::Cursor::new(&bytes), format).into_dimensions()?;
    let pixels = u64::from(w) * u64::from(h);
    ensure!(
        (1..=MAX_IMAGE_SIDE).contains(&w)
            && (1..=MAX_IMAGE_SIDE).contains(&h)
            && pixels <= MAX_SVG_IMAGE_PIXELS,
        "svg image dimensions out of range"
    );
    Ok(pixels)
}

/// Every `needle` occurrence must be followed (past `=`, quotes, whitespace) by a `#` fragment.
fn refs_are_local(s: &str, needle: &str) -> bool {
    s.match_indices(needle).all(|(i, _)| {
        s[i + needle.len()..]
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '=' | '"' | '\''))
            .starts_with('#')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagram::{DiagramNode, DiagramShapeKind};
    use serde_json::json;

    fn reject(v: Value) {
        let bytes = serde_json::to_vec(&v).unwrap();
        let e = Stroke::from_remote_payload(&bytes).expect_err("accepted hostile payload");
        eprintln!("{e}");
    }

    #[test]
    fn accepts_valid_strokes() {
        let node = Stroke::DiagramNode(DiagramNode::new(
            DiagramShapeKind::Circle,
            p2d::math::Vector2::new(10.0, 10.0),
            p2d::math::Vector2::new(50.0, 50.0),
        ));
        let bytes = serde_json::to_vec(&node).unwrap();
        assert!(Stroke::from_remote_payload(&bytes).is_ok());
        let brush = serde_json::to_vec(&Stroke::BrushStroke(crate::strokes::BrushStroke::new(
            Default::default(),
            Default::default(),
        )))
        .unwrap();
        assert!(Stroke::from_remote_payload(&brush).is_ok());
    }

    #[test]
    fn rejects_garbage_and_oversized() {
        assert!(Stroke::from_remote_payload(b"not json").is_err());
        assert!(Stroke::from_remote_payload(&vec![b' '; MAX_PAYLOAD_BYTES + 1]).is_err());
        let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
        assert!(Stroke::from_remote_payload(deep.as_bytes()).is_err());
        assert!(
            Stroke::from_remote_payload(
                br#"{"brushstroke":{"path":{"start":{"pos":[1e999,0],"pressure":1}}}}"#
            )
            .is_err()
        );
    }

    #[test]
    fn rejects_hostile_images() {
        reject(
            json!({"bitmapimage": {"image": {"pixel_width": 4294967295u32, "pixel_height": 4294967295u32, "data": ""}}}),
        );
        reject(
            json!({"bitmapimage": {"image": {"pixel_width": 0, "pixel_height": 0, "data": ""}}}),
        );
        reject(
            json!({"bitmapimage": {"image": {"pixel_width": 100, "pixel_height": 100, "data": "AAAA"}}}),
        );
    }

    #[test]
    fn rejects_hostile_numbers_and_text() {
        reject(json!({"textstroke": {"text": "x", "text_style": {"font_size": 1.0e6}}}));
        reject(json!({"textstroke": {"text": "x".repeat(MAX_TEXT_BYTES + 1)}}));
        reject(
            json!({"textstroke": {"text": "abc", "text_style": {"ranged_text_attributes": [{"range": {"start": 5, "end": 1}, "attribute": {"font_size": 1.0}}]}}}),
        );
        reject(
            json!({"textstroke": {"text": "abc", "text_style": {"ranged_text_attributes": [{"range": {"start": 0, "end": 99}, "attribute": {"font_size": 1.0}}]}}}),
        );
        reject(json!({"diagramnode": {"label": "x".repeat(MAX_LABEL_BYTES + 1)}}));
        reject(json!({"diagramnode": {"bounds": {"mins": [0, 0], "maxs": [1.0e300, 1]}}}));
        reject(json!({"diagramconnector": {"waypoints": vec![[0, 0]; MAX_ROUTE_POINTS + 1]}}));
    }

    fn svg(body: &str) -> String {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink">{body}</svg>"#
        )
    }

    fn png_data_uri(w: u32, h: u32) -> String {
        use base64::Engine;
        let mut bytes = Vec::new();
        image::DynamicImage::new_rgba8(w, h)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    }

    #[test]
    fn rejects_active_or_external_svg() {
        for body in [
            "<script>alert(1)</script>",
            r#"<image href="file:///etc/passwd"/>"#,
            r#"<image href="http://evil/x.png"/>"#,
            r#"<image xlink:href="data:image/svg+xml;base64,PHN2Zy8+"/>"#,
            r#"<image href="data:image/gif;base64,R0lGODlhAQABAAAAACw="/>"#,
            r#"<use xlink:href="http://evil/x.svg#a"/>"#,
            r#"<rect fill="url(http://evil/p)"/>"#,
            r#"<rect fill="url(data:image/png;base64,AAAA)"/>"#,
            r#"<use href="C:\secret.svg"/>"#,
        ] {
            assert!(check_inert_svg(&svg(body)).is_err(), "accepted {body}");
        }
        assert!(check_inert_svg("<!DOCTYPE svg [<!ENTITY a 'b'>]><svg/>").is_err());
        assert!(check_inert_svg(&svg(r##"<use href="#a"/><rect fill="url(#g)"/>"##)).is_ok());
    }

    #[test]
    fn embedded_raster_images_are_allowed_within_caps() {
        let ok = svg(&format!(r#"<image href="{}"/>"#, png_data_uri(4, 4)));
        assert!(check_inert_svg(&ok).is_ok());

        let mismatched = svg(&format!(
            r#"<image href="{}"/>"#,
            png_data_uri(4, 4).replace("image/png", "image/jpeg")
        ));
        assert!(check_inert_svg(&mismatched).is_err());

        let too_wide = svg(&format!(
            r#"<image href="{}"/>"#,
            png_data_uri(MAX_IMAGE_SIDE + 1, 1)
        ));
        assert!(check_inert_svg(&too_wide).is_err());

        let many =
            svg(&format!(r#"<image href="{}"/>"#, png_data_uri(1, 1)).repeat(MAX_SVG_IMAGES + 1));
        assert!(check_inert_svg(&many).is_err());
    }

    #[test]
    fn decoded_image_memory_is_accounted() {
        use crate::strokes::resize::ImageSizeOption;
        use crate::strokes::vectorimage::VectorImage;
        let doc = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><image width="64" height="64" href="{}"/></svg>"#,
            png_data_uri(64, 64)
        );
        let vector = VectorImage::from_svg_str(
            &doc,
            p2d::math::Vector2::ZERO,
            ImageSizeOption::RespectOriginalSize,
        )
        .unwrap();
        let bytes = serde_json::to_vec(&Stroke::VectorImage(vector)).unwrap();
        let stroke = Stroke::from_remote_payload(&bytes).unwrap();
        assert_eq!(stroke.decoded_bytes(), 4 * 64 * 64);
    }

    #[test]
    fn rejects_svg_amplification() {
        let mut body = String::from(r##"<g id="g0"><rect/><rect/></g>"##);
        for i in 1..30 {
            body += &format!(
                r##"<g id="g{i}"><use href="#g{}"/><use href="#g{}"/></g>"##,
                i - 1,
                i - 1
            );
        }
        assert!(check_inert_svg(&svg(&body)).is_err());
        assert!(
            check_inert_svg(&svg(
                r#"<filter><feGaussianBlur stdDeviation="1e9"/></filter>"#
            ))
            .is_err()
        );
    }

    #[test]
    fn accepts_textured_and_rough_strokes_with_random_seeds() {
        use rnote_compose::Style;
        use rnote_compose::penpath::Element;
        use rnote_compose::style::textured::TexturedOptions;
        let options = TexturedOptions {
            seed: Some(u64::MAX - 7),
            ..TexturedOptions::default()
        };
        let stroke = Stroke::BrushStroke(crate::strokes::BrushStroke::new(
            Element::new(p2d::math::Vector2::new(1.0, 2.0), 0.5),
            Style::Textured(options),
        ));
        let payload = serde_json::to_vec(&stroke).unwrap();
        assert!(Stroke::from_remote_payload(&payload).is_ok());
    }

    #[test]
    fn rejects_out_of_range_diagram_ids() {
        use crate::diagram::DiagramConnector;
        let mut node = DiagramNode::new(
            DiagramShapeKind::Circle,
            p2d::math::Vector2::new(10.0, 10.0),
            p2d::math::Vector2::new(50.0, 50.0),
        );
        node.id = DiagramId(DiagramId::MAX + 1);
        assert!(Stroke::DiagramNode(node).validate_remote().is_err());
        let mut conn = DiagramConnector::default();
        conn.id = DiagramId(u64::MAX);
        assert!(Stroke::DiagramConnector(conn).validate_remote().is_err());
        DiagramId::ensure_above(DiagramId(u64::MAX));
        assert!(DiagramId::new().0 < DiagramId::MAX);
    }

    #[test]
    fn connector_with_dangling_and_self_references_does_not_hang() {
        use crate::diagram::{ConnectorEndpoint, DiagramConnector, DiagramId, PortId};
        let mut c = DiagramConnector::default();
        c.start = ConnectorEndpoint::Attached {
            node_id: c.id,
            port: PortId::Top,
        };
        c.end = ConnectorEndpoint::Attached {
            node_id: DiagramId(DiagramId::MAX),
            port: PortId::Custom(1.0e6, -1.0e6),
        };
        let bytes = serde_json::to_vec(&Stroke::DiagramConnector(c)).unwrap();
        let mut stroke = Stroke::from_remote_payload(&bytes).unwrap();
        if let Stroke::DiagramConnector(c) = &mut stroke {
            c.recompute_route_from_map(&Default::default());
        }
        stroke.bounds();
    }
}
