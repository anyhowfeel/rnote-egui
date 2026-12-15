use kurbo::{Affine, Circle, Point, Rect};
use piet::{
    Color, FontFamily, ImageFormat, InterpolationMode, RenderContext, StrokeStyle, Text,
    TextAttribute, TextLayout, TextLayoutBuilder,
};
use rnote_render::{
    PdfPage, Pixels, parse_svg, rasterize_svg, rasterize_svg_tree_region, render_raster,
    render_svg, svg_pages_to_pdf,
};

fn pixel(pixels: &Pixels, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * pixels.width + x) * 4) as usize;
    pixels.data[i..i + 4].try_into().unwrap()
}

fn painted_count(pixels: &Pixels, region: Rect) -> usize {
    let mut count = 0;
    for y in region.y0 as u32..region.y1 as u32 {
        for x in region.x0 as u32..region.x1 as u32 {
            if pixel(pixels, x, y)[3] > 0 {
                count += 1;
            }
        }
    }
    count
}

fn wrap_document(fragment: &str, width: f64, height: f64) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">{fragment}</svg>"#
    )
}

#[test]
fn raster_fill_stroke_transform() {
    let pixels = render_raster(40, 40, Affine::scale(2.0), |cx| {
        cx.fill(Rect::new(0.0, 0.0, 5.0, 5.0), &Color::RED);
        cx.save().unwrap();
        cx.transform(Affine::translate((10.0, 0.0)));
        cx.stroke_styled(
            Rect::new(0.0, 0.0, 5.0, 5.0),
            &Color::BLUE,
            1.0,
            &StrokeStyle::new().dash_pattern(&[1.0, 1.0]),
        );
        cx.restore().unwrap();
        cx.fill(
            Circle::new((10.0, 15.0), 2.0),
            &Color::rgba8(0, 255, 0, 128),
        );
        Ok(())
    })
    .unwrap();

    assert_eq!((pixels.width, pixels.height), (40, 40));
    assert_eq!(pixel(&pixels, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, 12, 12), [0, 0, 0, 0]);
    assert_eq!(pixel(&pixels, 20, 0)[2], 255);
    assert_eq!(pixel(&pixels, 30, 5), [0, 0, 0, 0]);
    let premultiplied_green = pixel(&pixels, 20, 30);
    assert_eq!(premultiplied_green[3], 128);
    assert!(premultiplied_green[1] <= 128);
}

#[test]
fn raster_svg_tree_region_crops_without_reparsing() {
    let tree = parse_svg(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20" viewBox="0 0 30 20"><rect x="8" y="4" width="8" height="8" fill="red"/></svg>"#,
    )
    .unwrap();
    let crop = rasterize_svg_tree_region(&tree, 1.0, 10.0, 5.0, 10.0, 10.0).unwrap();

    assert_eq!((crop.width, crop.height), (10, 10));
    assert_eq!(pixel(&crop, 0, 0), [255, 0, 0, 255]);
    assert_eq!(pixel(&crop, 5, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&crop, 8, 5), [0, 0, 0, 0]);
}

/// Crops of clipped layers are rendered on canvas-sized buffers; they must match stock resvg.
#[test]
fn raster_svg_tree_region_clipped_layers_match_resvg() {
    use base64::Engine;
    let mut texel = tiny_skia::Pixmap::new(4, 4).unwrap();
    texel.fill(tiny_skia::Color::from_rgba8(0, 128, 255, 255));
    let png = base64::engine::general_purpose::STANDARD.encode(texel.encode_png().unwrap());
    let tree = parse_svg(&wrap_document(
        &format!(
            r##"<defs>
                <clipPath id="page"><rect x="2" y="2" width="96" height="76"/></clipPath>
                <clipPath id="crop"><rect x="20.3" y="10.7" width="30" height="25"/></clipPath>
                <clipPath id="nested" clip-path="url(#crop)"><rect x="35" y="0" width="40" height="80"/></clipPath>
                <clipPath id="away"><rect x="80" y="60" width="5" height="5"/></clipPath>
            </defs>
            <rect width="100%" height="100%" fill="white"/>
            <g clip-path="url(#page)">
                <path d="M4,50 L94,50" transform="translate(1 0)" stroke="black" stroke-width="0.6"/>
                <g clip-path="url(#crop)">
                    <image x="10" y="5" width="60" height="40" preserveAspectRatio="none"
                        style="image-rendering: pixelated" href="data:image/png;base64,{png}"/>
                </g>
                <g clip-path="url(#nested)"><rect x="0" y="0" width="100" height="80" fill="red" fill-opacity="0.5"/></g>
                <g clip-path="url(#away)"><rect x="10" y="60" width="20" height="10" fill="lime"/></g>
                <g opacity="0.5"><circle cx="70" cy="65" r="8" fill="purple"/></g>
            </g>"##
        ),
        100.0,
        80.0,
    ))
    .unwrap();
    let mut worst = 0;
    for (scale, x, y, w, h) in [
        (1.0, 0.0, 0.0, 100.0, 80.0),
        (4.0, 21.3, 11.1, 20.0, 15.0),
        (8.0, 30.0, 30.0, 12.0, 10.0),
        (16.0, 44.7, 25.2, 6.0, 5.0),
        (3.0, 0.0, 45.0, 100.0, 35.0),
    ] {
        let crop = rasterize_svg_tree_region(&tree, scale, x, y, w, h).unwrap();
        let mut reference = tiny_skia::Pixmap::new(crop.width, crop.height).unwrap();
        let s = scale as f32;
        let ts =
            tiny_skia::Transform::from_scale(s, s).post_translate(-x as f32 * s, -y as f32 * s);
        resvg::render(&tree, ts, &mut reference.as_mut());
        for (a, b) in crop.data.iter().zip(reference.data()) {
            worst = worst.max(a.abs_diff(*b));
        }
    }
    // One anti-aliasing step at most, from float rounding of the layer offset.
    assert!(worst <= 16, "worst channel difference {worst}");

    let full = rasterize_svg_tree_region(&tree, 1.0, 0.0, 0.0, 100.0, 80.0).unwrap();
    // Image inside its crop, and cut where the crop ends.
    assert_eq!(pixel(&full, 25, 15), [0, 128, 255, 255]);
    assert_eq!(pixel(&full, 15, 15), [255, 255, 255, 255]);
    // The nested clip only paints where both rectangles overlap.
    assert_ne!(pixel(&full, 40, 20), pixel(&full, 25, 20));
    assert_eq!(pixel(&full, 40, 40), [255, 255, 255, 255]);
    // Content clipped away entirely stays hidden.
    assert_eq!(pixel(&full, 15, 65), [255, 255, 255, 255]);
    // A horizontal stroke has no fill bounds but must still be drawn.
    assert!(pixel(&full, 50, 50)[0] < 200);
}

#[test]
fn raster_clip_and_restore() {
    let pixels = render_raster(20, 20, Affine::IDENTITY, |cx| {
        cx.save().unwrap();
        cx.clip(Rect::new(0.0, 0.0, 10.0, 20.0));
        cx.fill(Rect::new(0.0, 0.0, 20.0, 10.0), &Color::BLACK);
        cx.restore().unwrap();
        cx.fill(Rect::new(0.0, 10.0, 20.0, 20.0), &Color::BLACK);
        Ok(())
    })
    .unwrap();

    assert_eq!(pixel(&pixels, 5, 5)[3], 255);
    assert_eq!(pixel(&pixels, 15, 5)[3], 0);
    assert_eq!(pixel(&pixels, 15, 15)[3], 255);
}

#[test]
fn raster_image() {
    let rgba = [255, 0, 0, 255, 0, 0, 255, 255];
    let pixels = render_raster(20, 10, Affine::IDENTITY, |cx| {
        let image = cx
            .make_image(2, 1, &rgba, ImageFormat::RgbaSeparate)
            .unwrap();
        cx.draw_image(
            &image,
            Rect::new(0.0, 0.0, 20.0, 10.0),
            InterpolationMode::NearestNeighbor,
        );
        Ok(())
    })
    .unwrap();

    assert_eq!(pixel(&pixels, 2, 5), [255, 0, 0, 255]);
    assert_eq!(pixel(&pixels, 17, 5), [0, 0, 255, 255]);
}

#[test]
fn text_layout_metrics_and_hit_testing() {
    let mut text = rnote_render::Text::new();
    let family = text.font_family("serif").unwrap();
    let layout = text
        .new_text_layout("Hello world\nsecond line")
        .font(family, 20.0)
        .range_attribute(0..5, TextAttribute::Weight(piet::FontWeight::BOLD))
        .range_attribute(6..11, TextAttribute::Underline(true))
        .build()
        .unwrap();

    assert_eq!(layout.line_count(), 2);
    let first = layout.line_metric(0).unwrap();
    let second = layout.line_metric(1).unwrap();
    assert_eq!((first.start_offset, first.end_offset), (0, 12));
    assert_eq!((second.start_offset, second.end_offset), (12, 23));
    assert!(first.height > 15.0 && first.baseline > 10.0 && first.baseline < first.height);
    assert!((second.y_offset - first.height).abs() < 1e-3);

    let size = layout.size();
    assert!(size.width > 50.0 && size.width < 200.0);
    assert!((size.height - (first.height + second.height)).abs() < 1e-3);

    let start = layout.hit_test_text_position(0);
    let end_of_hello = layout.hit_test_text_position(5);
    assert_eq!(start.line, 0);
    assert!(start.point.x.abs() < 1e-3);
    assert!(end_of_hello.point.x > 20.0);
    assert_eq!(layout.hit_test_text_position(14).line, 1);

    let hit = layout.hit_test_point(Point::new(end_of_hello.point.x + 0.5, first.baseline));
    assert_eq!(hit.idx, 5);
    assert!(hit.is_inside);
    let hit = layout.hit_test_point(Point::new(1.0, second.y_offset + 2.0));
    assert_eq!(hit.idx, 12);

    let rects = layout.rects_for_range(3..15);
    assert_eq!(rects.len(), 2);
}

#[test]
fn text_layout_empty_and_trailing_newline() {
    let mut text = rnote_render::Text::new();
    let empty = text
        .new_text_layout("")
        .font(FontFamily::SANS_SERIF, 16.0)
        .build()
        .unwrap();
    assert_eq!(empty.line_count(), 1);
    assert!(empty.size().height > 10.0);
    assert_eq!(empty.hit_test_text_position(0).line, 0);

    let trailing = text
        .new_text_layout("a\n")
        .font(FontFamily::SANS_SERIF, 16.0)
        .build()
        .unwrap();
    assert_eq!(trailing.line_count(), 2);
    let last = trailing.line_metric(1).unwrap();
    assert_eq!((last.start_offset, last.end_offset), (2, 2));
    assert_eq!(trailing.hit_test_text_position(2).line, 1);
    assert!(trailing.hit_test_text_position(2).point.x.abs() < 1e-3);
}

#[test]
fn text_layout_wraps_and_aligns() {
    let mut text = rnote_render::Text::new();
    let layout = text
        .new_text_layout("aaa bbb ccc ddd eee")
        .font(FontFamily::MONOSPACE, 20.0)
        .max_width(70.0)
        .alignment(piet::TextAlignment::Center)
        .build()
        .unwrap();
    assert!(layout.line_count() > 1);
    assert!(layout.size().width <= 70.0);
    assert!(layout.hit_test_text_position(0).point.x >= 0.0);
}

#[test]
fn text_draws_pixels() {
    let pixels = render_raster(120, 40, Affine::IDENTITY, |cx| {
        let layout = cx
            .text()
            .new_text_layout("Rnote")
            .font(FontFamily::SANS_SERIF, 24.0)
            .text_color(Color::BLACK)
            .build()
            .unwrap();
        cx.draw_text(&layout, (0.0, 0.0));
        Ok(())
    })
    .unwrap();
    let painted = painted_count(&pixels, Rect::new(0.0, 0.0, 120.0, 40.0));
    assert!(painted > 100, "painted {painted} pixels");
}

#[test]
fn svg_matches_raster() {
    let draw = |cx: &mut rnote_render::RenderCx| {
        cx.save().unwrap();
        cx.clip(Rect::new(0.0, 0.0, 10.0, 20.0));
        cx.fill(Rect::new(0.0, 0.0, 20.0, 10.0), &Color::RED);
        cx.restore().unwrap();
        cx.transform(Affine::translate((0.0, 10.0)));
        cx.stroke(kurbo::Line::new((0.0, 5.0), (20.0, 5.0)), &Color::BLUE, 2.0);
        Ok(())
    };
    let fragment = render_svg(draw).unwrap();
    assert!(fragment.contains("clipPath"));
    let from_svg = rasterize_svg(&wrap_document(&fragment, 20.0, 20.0), 1.0).unwrap();
    let from_raster = render_raster(20, 20, Affine::IDENTITY, draw).unwrap();

    assert_eq!((from_svg.width, from_svg.height), (20, 20));
    for (x, y) in [(5, 5), (15, 5), (10, 15), (10, 18)] {
        assert_eq!(
            pixel(&from_svg, x, y),
            pixel(&from_raster, x, y),
            "pixel ({x}, {y})"
        );
    }
}

#[test]
fn rasterize_svg_scales() {
    let svg = wrap_document(
        r##"<rect x="5" y="0" width="5" height="10" fill="#00ff00"/>"##,
        10.0,
        10.0,
    );
    let pixels = rasterize_svg(&svg, 2.0).unwrap();
    assert_eq!((pixels.width, pixels.height), (20, 20));
    assert_eq!(pixel(&pixels, 5, 10), [0, 0, 0, 0]);
    assert_eq!(pixel(&pixels, 15, 10), [0, 255, 0, 255]);
}

#[test]
fn pdf_with_two_pages() {
    let page = |color: &str| {
        wrap_document(
            &format!(r#"<rect width="100" height="50" fill="{color}"/>"#),
            100.0,
            100.0,
        )
    };
    let (first, second) = (page("red"), page("blue"));
    let pdf = svg_pages_to_pdf(
        [
            PdfPage {
                svg: &first,
                size: kurbo::Size::new(595.0, 842.0),
            },
            PdfPage {
                svg: &second,
                size: kurbo::Size::new(595.0, 842.0),
            },
        ],
        Some("Test"),
    )
    .unwrap();

    assert!(pdf.starts_with(b"%PDF"));
    let parsed = hayro_syntax::Pdf::new(pdf).unwrap();
    assert_eq!(parsed.pages().len(), 2);
}

#[test]
fn draw_svg_on_both_targets() {
    let green = wrap_document(
        r##"<rect width="10" height="10" fill="#00ff00"/>"##,
        10.0,
        10.0,
    );
    let draw = |cx: &mut rnote_render::RenderCx| {
        cx.clip(Rect::new(0.0, 0.0, 10.0, 20.0));
        cx.draw_svg(&green, Rect::new(0.0, 0.0, 20.0, 20.0))
    };
    let from_raster = render_raster(20, 20, Affine::IDENTITY, draw).unwrap();
    let fragment = render_svg(draw).unwrap();
    let from_svg = rasterize_svg(&wrap_document(&fragment, 20.0, 20.0), 1.0).unwrap();

    for pixels in [&from_raster, &from_svg] {
        assert_eq!(pixel(pixels, 5, 15), [0, 255, 0, 255]);
        assert_eq!(pixel(pixels, 15, 5), [0, 0, 0, 0]);
    }
}

fn draw_bundled_font_text(cx: &mut rnote_render::RenderCx) -> anyhow::Result<()> {
    let family = rnote_render::register_font(
        include_bytes!("../../rnote-engine/data/fonts/Virgil.ttf").to_vec(),
    )
    .remove(0);
    let layout = cx
        .text()
        .new_text_layout("Hello & <PDF>\nline two")
        .font(FontFamily::new_unchecked(family), 20.0)
        .text_color(Color::rgb8(0, 0, 160))
        .build()
        .unwrap();
    cx.draw_text(&layout, (5.0, 5.0));
    Ok(())
}

#[test]
fn svg_text_matches_outlines() {
    let fragment = rnote_render::with_svg_text(|| render_svg(draw_bundled_font_text)).unwrap();
    assert!(
        fragment.contains("<text") && fragment.contains(">&amp;<") && fragment.contains(">&lt;<")
    );
    assert!(
        !render_svg(draw_bundled_font_text)
            .unwrap()
            .contains("<text")
    );

    let from_text = rasterize_svg(&wrap_document(&fragment, 200.0, 70.0), 1.0).unwrap();
    let from_raster = render_raster(200, 70, Affine::IDENTITY, draw_bundled_font_text).unwrap();
    let coverage = |pixels: &Pixels| painted_count(pixels, Rect::new(0.0, 0.0, 200.0, 70.0));
    let differing = (0..70)
        .flat_map(|y| (0..200).map(move |x| (x, y)))
        .filter(|&(x, y)| pixel(&from_text, x, y)[3].abs_diff(pixel(&from_raster, x, y)[3]) > 128)
        .count();
    assert!(coverage(&from_raster) > 300);
    assert!(
        differing * 20 < coverage(&from_raster),
        "{differing} of {} pixels differ",
        coverage(&from_raster)
    );
}

#[test]
fn pdf_text_is_selectable() {
    let fragment = rnote_render::with_svg_text(|| render_svg(draw_bundled_font_text)).unwrap();
    let svg = wrap_document(&fragment, 200.0, 70.0);
    let pdf = svg_pages_to_pdf(
        [PdfPage {
            svg: &svg,
            size: kurbo::Size::new(200.0, 70.0),
        }],
        None,
    )
    .unwrap();

    let parsed = hayro_syntax::Pdf::new(pdf).unwrap();
    let streams: Vec<Vec<u8>> = parsed
        .objects()
        .into_iter()
        .filter_map(|object| match object {
            hayro_syntax::object::Object::Stream(stream) => {
                stream.decoded().ok().map(|data| data.into_owned())
            }
            _ => None,
        })
        .collect();
    let contains = |data: &[u8], needle: &str| {
        data.windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
    };
    assert!(
        streams
            .iter()
            .any(|s| contains(s, "BT") && contains(s, "TJ")),
        "no text showing operators"
    );
    let to_unicode = streams
        .iter()
        .find(|s| contains(s, "beginbfchar") || contains(s, "beginbfrange"))
        .expect("no ToUnicode cmap");
    for c in "HPDF&<".chars() {
        assert!(
            contains(to_unicode, &format!("<{:04x}>", c as u32)),
            "{c} not mapped"
        );
    }
}

#[test]
fn blurred_rect_fades_out() {
    let pixels = render_raster(60, 60, Affine::scale(2.0), |cx| {
        cx.blurred_rect(Rect::new(10.0, 10.0, 20.0, 20.0), 3.0, &Color::BLACK);
        Ok(())
    })
    .unwrap();
    let alpha = |x, y| pixel(&pixels, x, y)[3];
    assert!(alpha(30, 30) > 240, "center {}", alpha(30, 30));
    assert!((60..200).contains(&alpha(20, 30)), "edge {}", alpha(20, 30));
    assert!(alpha(12, 30) > 0 && alpha(12, 30) < alpha(16, 30));
    assert_eq!(alpha(1, 1), 0);
}

#[test]
fn font_families_include_registered_fonts() {
    let registered = rnote_render::register_font(
        include_bytes!("../../rnote-engine/data/fonts/GrapeNuts-Regular.ttf").to_vec(),
    );
    let families = rnote_render::font_families();
    assert!(registered.iter().all(|family| families.contains(family)));
    assert!(families.is_sorted_by_key(|name| name.to_lowercase()));
}

#[test]
#[cfg_attr(
    not(windows),
    ignore = "needs a COLR color emoji font, which only Windows ships"
)]
fn emojis_use_the_color_font_of_the_system() {
    let pixels = render_raster(64, 64, Affine::IDENTITY, |cx| {
        let layout = cx
            .text()
            .new_text_layout("\u{1f600}")
            .default_attribute(TextAttribute::FontSize(40.0))
            .build()
            .unwrap();
        cx.draw_text(&layout, (4.0, 4.0));
        Ok(())
    })
    .unwrap();

    let colored = pixels
        .data
        .chunks_exact(4)
        .filter(|p| p[0].abs_diff(p[2]) > 64)
        .count();
    assert!(colored > 100, "only {colored} colored pixels");
}
