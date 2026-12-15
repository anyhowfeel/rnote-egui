use super::export::{DocExportFormat, DocExportPrefs};
use super::{Engine, EngineSnapshot};
use crate::strokes::content::{Content, GeneratedContentImages};
use crate::strokes::resize::ImageSizeOption;
use crate::strokes::{BrushStroke, Stroke, VectorImage};
use crate::typeset;
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rnote_compose::Color;
use rnote_compose::penpath::Element;
use rnote_compose::shapes::Shapeable;
use rnote_compose::{PenPath, Style};
use rnote_frame::Command;
use std::path::PathBuf;

#[test]
fn dash_settings_round_trip_and_load_older_documents() {
    use rnote_compose::style::smooth::{LineStyle, SmoothOptions};
    let mut options = SmoothOptions::default();
    options.update_line_style(LineStyle::DashedEquidistant);
    let default = options.piet_stroke_style.dash_pattern.clone();
    options.dash_length = 2.;
    options.dash_gap = 0.5;
    let mut json = serde_json::to_value(&options).unwrap();
    let restored: SmoothOptions = serde_json::from_value(json.clone()).unwrap();
    let pattern = &restored.piet_stroke_style.dash_pattern;
    assert_eq!(pattern[0], default[0] * 2.);
    assert_eq!(pattern[1], default[1] / 2.);
    json.as_object_mut().unwrap().remove("dash_length");
    json.as_object_mut().unwrap().remove("dash_gap");
    let legacy: SmoothOptions = serde_json::from_value(json).unwrap();
    assert_eq!(legacy.piet_stroke_style.dash_pattern, default);
}

#[test]
fn patterned_pen_keeps_pressure_and_gaps_across_input_samples() {
    use rnote_compose::style::{
        Composer, PressureCurve,
        smooth::{LineCap, LineStyle, SmoothOptions},
    };
    let path = PenPath::try_from_elements((0..=180).map(|i| {
        Element::new(
            Vector2::new(8. + i as f64, 16.),
            if i < 80 { 0.25 } else { 1. },
        )
    }))
    .unwrap();
    for style in [
        LineStyle::Solid,
        LineStyle::DashedEquidistant,
        LineStyle::Dotted,
    ] {
        let mut options = SmoothOptions::default();
        options.pressure_curve = PressureCurve::Linear;
        options.stroke_width = 8.;
        options.update_line_cap(LineCap::Rounded);
        options.update_line_style(style);
        let pixels = rnote_render::render_raster(200, 32, kurbo::Affine::IDENTITY, |cx| {
            path.draw_composed(cx, &options);
            Ok(())
        })
        .unwrap();
        let coverage = |x: usize| {
            (0..32)
                .filter(|y| pixels.data[(y * 200 + x) * 4 + 3] > 100)
                .count()
        };
        assert_eq!((8..80).map(coverage).max(), Some(2), "{style:?}");
        assert_eq!((105..188).map(coverage).max(), Some(8), "{style:?}");
        assert_eq!((8..80).any(|x| coverage(x) == 0), style != LineStyle::Solid);
    }
}

#[test]
fn merged_highlights_have_one_opacity_even_in_reverse() {
    use rnote_compose::style::PressureCurve;
    use rnote_compose::style::smooth::SmoothOptions;
    use std::sync::Arc;
    let marker = |start, end| {
        let mut options = SmoothOptions::default();
        options.merge_highlights = true;
        options.pressure_curve = PressureCurve::Const;
        options.stroke_width = 8.;
        options.stroke_color = Some(Color::new(1., 1., 0., 0.4));
        let path = PenPath::try_from_elements(
            [start, end].map(|x| Element::new(Vector2::new(x, 10.), 0.5)),
        )
        .unwrap();
        let stroke = Stroke::BrushStroke(BrushStroke::from_penpath(path, Style::Smooth(options)));
        Arc::new(serde_json::from_slice::<Stroke>(&serde_json::to_vec(&stroke).unwrap()).unwrap())
    };
    let a = marker(5., 40.);
    let b = marker(55., 20.);
    let sample = |merge| {
        let pixels = rnote_render::render_raster(60, 20, kurbo::Affine::IDENTITY, |cx| {
            if merge {
                super::highlights::draw(cx, &[a.clone(), b.clone()]);
            } else {
                super::highlights::draw(cx, std::slice::from_ref(&a));
                super::highlights::draw(cx, std::slice::from_ref(&b));
            }
            Ok(())
        })
        .unwrap();
        [10usize, 30, 50].map(|x| pixels.data[(10 * 60 + x) * 4 + 3])
    };
    let merged = sample(true);
    assert!((101..=103).contains(&merged[0]));
    assert_eq!(merged, [merged[0]; 3]);
    assert!(sample(false)[1] > merged[1]);
}

#[test]
fn dense_pdf_page_falls_back_without_rasterizing_its_neighbor() {
    let mut engine = Engine::default();
    let _ = engine.camera_set_size(Vector2::new(2200., 900.));
    let mut dense =
        String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300">"#);
    for row in 1..=35 {
        dense.push_str(&format!(
            r#"<text x="5" y="{}" font-family="Grape Nuts, sans-serif" font-size="7">{}</text>"#,
            row * 8,
            "a".repeat(350)
        ));
    }
    dense.push_str("</svg>");
    let simple = r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300"><rect width="30" height="30"/></svg>"#;
    let pdf = rnote_render::svg_pages_to_pdf(
        [simple, &dense].map(|svg| rnote_render::PdfPage {
            svg,
            size: kurbo::Size::new(300., 300.),
        }),
        None,
    )
    .unwrap();
    engine
        .config
        .write()
        .import_prefs
        .pdf_import_prefs
        .adjust_document = true;
    let pages = futures::executor::block_on(engine.generate_pdf_pages_from_bytes(
        pdf,
        Vector2::ZERO,
        None,
        None,
    ))
    .unwrap()
    .unwrap();
    assert_eq!(pages.len(), 2);
    assert!(matches!(pages[0].0, Stroke::VectorImage(_)));
    assert!(matches!(pages[1].0, Stroke::BitmapImage(_)));
    assert!((pages[0].0.bounds().maxs.y - pages[1].0.bounds().mins.y).abs() < 0.01);
    let _ = engine.import_generated_content(pages, true);
    assert!((engine.camera.viewport_center().x - engine.document.width / 2.).abs() < 0.01);
}

#[test]
fn fixed_pages_keep_backgrounds_and_blank_pages_through_undo() {
    use crate::store::chrono_comp::StrokeLayer;
    let mut engine = Engine::default();
    let _ = engine.set_doc_layout(crate::document::Layout::FixedSize);
    let h = engine.document.config.format.height();
    engine.document.height = h;
    let path = PenPath::try_from_elements(
        [(10., 10.), (80., 40.)].map(|(x, y)| Element::new(Vector2::new(x, y), 0.5)),
    )
    .unwrap();
    let key = engine.store.insert_stroke(
        Stroke::BrushStroke(BrushStroke::from_penpath(path, Style::default())),
        Some(StrokeLayer::Document),
    );
    let _ = engine.record(std::time::Instant::now());
    let _ = engine.insert_fixed_page(true);
    assert_eq!(engine.store.stroke_keys_as_rendered().len(), 2);
    let _ = engine.select_all_strokes();
    assert!(engine.store.selection_keys_as_rendered().is_empty());
    let _ = engine.insert_fixed_page(false);
    assert_eq!(engine.extract_pages_content(Default::default()).len(), 3);
    assert!(
        engine
            .store
            .get_stroke_ref(key)
            .unwrap()
            .bounds()
            .center()
            .y
            > h
    );
    let _ = engine.undo(std::time::Instant::now());
    assert_eq!(engine.document.height, 2. * h);
    let _ = engine.redo(std::time::Instant::now());
    assert_eq!(engine.document.height, 3. * h);
}

fn fixtures() -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../misc/file-tests");
    let mut paths = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "rnote"))
        .collect::<Vec<_>>();
    paths.sort();
    assert!(!paths.is_empty());
    paths
}

fn load(path: &PathBuf) -> Engine {
    let bytes = std::fs::read(path).unwrap();
    let snapshot = futures::executor::block_on(EngineSnapshot::load_from_rnote_bytes(bytes))
        .unwrap_or_else(|e| panic!("loading {path:?} failed, Err: {e:?}"));
    let mut engine = Engine::default();
    let _ = engine.load_snapshot(snapshot);
    engine
}

#[test]
fn render_frame_of_fixtures() {
    let surface_size = Vector2::new(800.0, 600.0);
    for path in fixtures() {
        let mut engine = load(&path);
        let _ = engine.camera_set_size(surface_size);
        let keys = engine.store.stroke_keys_as_rendered();
        engine.store.regenerate_rendering_for_strokes(
            &keys,
            engine.camera.viewport(),
            engine.camera.image_scale(),
        );

        let frame = engine.render_frame(Aabb::new(Vector2::ZERO, surface_size));

        let count = |f: fn(&Command) -> bool| frame.commands.iter().filter(|c| f(c)).count();
        assert_eq!(
            count(|c| matches!(c, Command::PushClip(_))),
            count(|c| matches!(c, Command::PopClip)),
            "{path:?}"
        );
        assert!(
            count(|c| matches!(c, Command::Texture { .. })) > 0,
            "{path:?}"
        );
    }
}

#[test]
fn export_fixtures_as_svg_and_pdf() {
    for path in fixtures() {
        let engine = load(&path);
        let export = |export_format| {
            futures::executor::block_on(engine.export_doc(
                String::from("test"),
                Some(DocExportPrefs {
                    export_format,
                    ..Default::default()
                }),
            ))
            .unwrap()
            .unwrap_or_else(|e| panic!("exporting {path:?} failed, Err: {e:?}"))
        };

        let svg = String::from_utf8(export(DocExportFormat::Svg)).unwrap();
        assert!(svg.contains("<svg"), "{path:?}");
        assert!(
            export(DocExportFormat::Pdf).starts_with(b"%PDF"),
            "{path:?}"
        );
    }
}

#[test]
fn pdf_export_keeps_text_as_text() {
    let mut engine = Engine::default();
    let _ = engine.insert_text(
        String::from("Selectable text"),
        Some(Vector2::new(50.0, 50.0)),
    );
    let export = |export_format| {
        futures::executor::block_on(engine.export_doc(
            String::from("test"),
            Some(DocExportPrefs {
                export_format,
                ..Default::default()
            }),
        ))
        .unwrap()
        .unwrap()
    };
    let contains = |data: &[u8], needle: &[u8]| data.windows(needle.len()).any(|w| w == needle);

    let pdf = export(DocExportFormat::Pdf);
    assert!(contains(&pdf, b"/ToUnicode") && contains(&pdf, b"/FontFile"));
    assert!(!contains(&export(DocExportFormat::Svg), b"<text"));
}

#[test]
fn formulas_replace_the_selected_handwriting() {
    let mut engine = fixtures()
        .iter()
        .map(load)
        .find(|engine| {
            let keys = engine.store.stroke_keys_as_rendered();
            engine
                .store
                .get_strokes_ref(&keys)
                .iter()
                .any(|stroke| matches!(stroke, Stroke::BrushStroke(_)))
        })
        .unwrap();
    assert!(engine.selected_ink().is_none());
    let keys = engine.store.stroke_keys_as_rendered();
    engine.store.set_selected_keys(&keys, true);
    let ink = engine.selected_ink().unwrap();
    let area = engine.store.bounds_for_strokes(&ink.keys).unwrap();

    let _ = engine.replace_ink_with_formula(&ink, "x^2").unwrap();

    let remaining = engine.store.stroke_keys_as_rendered();
    assert_eq!(remaining.len(), keys.len() - ink.keys.len() + 1);
    let formula = engine.store.selection_keys_as_rendered();
    let bounds = engine.store.bounds_for_strokes(&formula).unwrap();
    let fill = bounds.extents() / area.extents();
    assert!((fill.max_element() - 1.0).abs() < 0.01, "{fill:?}");
    assert!((bounds.center() - area.center()).length() < 1.0);

    let _ = engine.change_selection_stroke_colors(Color::new(0.0, 1.0, 0.0, 1.0));
    let selected = engine.selected_formula().unwrap();
    assert_eq!(selected.latex, "x^2");
    let _ = engine.edit_formula(&selected, "x^2+y^2+z^2").unwrap();

    let edited = engine.store.bounds_for_strokes(&formula).unwrap();
    assert!(edited.extents().x > bounds.extents().x * 2.0);
    assert!((edited.center() - bounds.center()).length() < 1.0);
    let Some(Stroke::VectorImage(image)) = engine.store.get_stroke_ref(formula[0]) else {
        panic!("the formula is no vector image anymore");
    };
    assert!(image.svg_data.contains("#00ff00"), "{}", image.svg_data);
    let saved = serde_json::to_string(image).unwrap();
    let loaded: VectorImage = serde_json::from_str(&saved).unwrap();
    assert_eq!(loaded.formula, image.formula);
}

#[test]
fn emoji_stickers_look_equally_large_at_any_zoom() {
    let height_on_screen = |zoom| {
        let mut engine = Engine::default();
        let _ = engine.camera.zoom_to(zoom);
        let _ = engine.insert_emoji("\u{1f600}".into());
        let keys = engine.store.selection_keys_as_rendered();
        engine.store.bounds_for_strokes(&keys).unwrap().extents().y * engine.camera.total_zoom()
    };

    let (normal, zoomed) = (height_on_screen(1.0), height_on_screen(3.0));

    assert!((normal - zoomed).abs() < 1.0, "{normal} {zoomed}");
    assert!((30.0..60.0).contains(&normal), "{normal}");
}

#[test]
fn formulas_are_rasterized_with_crisp_edges() {
    let svg = typeset::latex_to_svg("f(x)=3y-1", 32.0, Color::BLACK).unwrap();
    let formula = VectorImage::from_svg_str(
        &svg,
        Vector2::new(10.37, 20.61),
        ImageSizeOption::ImposeSize(Vector2::new(333.3, 77.7)),
    )
    .unwrap();

    let GeneratedContentImages::Full(images) = formula
        .gen_images(Aabb::new(Vector2::ZERO, Vector2::splat(1000.0)), 3.0)
        .unwrap()
    else {
        panic!("a viewport containing the formula should get full rendering");
    };

    let covered = images[0].data.chunks_exact(4).filter(|p| p[3] > 0);
    let soft = covered.clone().filter(|p| p[3] < 255).count();
    assert!(soft * 5 < covered.count(), "{soft} soft pixels");

    let GeneratedContentImages::Partial { images, .. } = formula
        .gen_images(Aabb::new(Vector2::ZERO, Vector2::new(200.0, 40.0)), 3.0)
        .unwrap()
    else {
        panic!("a partially visible formula should be cropped");
    };
    assert_eq!(
        images.len(),
        1,
        "transparent glyphs must not be painted twice"
    );
    let page = VectorImage::from_svg_str(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300"><rect width="300" height="300" fill="white"/></svg>"#,
        Vector2::ZERO, ImageSizeOption::RespectOriginalSize,
    ).unwrap();
    let GeneratedContentImages::Partial { images, .. } = page
        .gen_images(Aabb::new(Vector2::ZERO, Vector2::splat(100.)), 3.)
        .unwrap()
    else {
        panic!("expected crop")
    };
    assert_eq!(images.len(), 2);
    assert_eq!(
        images[0].rectangle.bounds().extents(),
        page.bounds().extents()
    );
}

#[test]
fn the_eraser_removes_formulas_but_no_other_images() {
    let formula = VectorImage::from_formula(typeset::Formula {
        latex: "x^2".to_owned(),
        color: Color::BLACK,
    })
    .unwrap();
    let picture = VectorImage {
        formula: None,
        ..formula.clone()
    };
    let eraser = Aabb::new(Vector2::splat(-100.0), Vector2::splat(100.0));

    for (image, left) in [(formula, 0), (picture, 1)] {
        let mut engine = Engine::default();
        engine.store.insert_stroke(Stroke::VectorImage(image), None);
        let _ = engine.store.trash_colliding_strokes(eraser, eraser);
        assert_eq!(engine.store.stroke_keys_as_rendered().len(), left);
    }
}

#[test]
fn typed_text_replaces_the_selected_handwriting() {
    let mut engine = Engine::default();
    let path = PenPath::try_from_elements(
        [(100.0, 100.0), (400.0, 160.0)].map(|(x, y)| Element::new(Vector2::new(x, y), 0.5)),
    )
    .unwrap();
    let key = engine.store.insert_stroke(
        Stroke::BrushStroke(BrushStroke::from_penpath(path, Style::default())),
        None,
    );
    engine.store.set_selected_keys(&[key], true);
    let ink = engine.selected_ink().unwrap();
    let area = engine.store.bounds_for_strokes(&ink.keys).unwrap();

    let _ = engine
        .replace_ink_with_text(&ink, "Bonjour à tous")
        .unwrap();

    let typed = engine.store.selection_keys_as_rendered();
    assert_eq!(engine.store.stroke_keys_as_rendered(), typed);
    let Some(Stroke::TextStroke(text)) = engine.store.get_stroke_ref(typed[0]) else {
        panic!("no text");
    };
    let bounds = text.bounds();
    // Type is narrower than handwriting and never wider than what it replaces
    assert!(
        bounds.extents().x <= area.extents().x * 1.01,
        "{bounds:?} {area:?}"
    );
    assert!(
        bounds.extents().y <= area.extents().y * 1.6,
        "{bounds:?} {area:?}"
    );
    assert!((bounds.center() - area.center()).length() < 1.0);
}

#[test]
fn typed_text_is_as_tall_as_the_handwriting_it_replaces() {
    let mut engine = Engine::default();
    let path = PenPath::try_from_elements(
        [(100.0, 100.0), (1600.0, 160.0)].map(|(x, y)| Element::new(Vector2::new(x, y), 0.5)),
    )
    .unwrap();
    let key = engine.store.insert_stroke(
        Stroke::BrushStroke(BrushStroke::from_penpath(path, Style::default())),
        None,
    );
    engine.store.set_selected_keys(&[key], true);
    let ink = engine.selected_ink().unwrap();
    let area = engine.store.bounds_for_strokes(&ink.keys).unwrap();

    let _ = engine.replace_ink_with_text(&ink, "Bonjour").unwrap();

    let typed = engine.store.selection_keys_as_rendered();
    let Some(Stroke::TextStroke(text)) = engine.store.get_stroke_ref(typed[0]) else {
        panic!("no text");
    };
    // The box of a line of type is taller than its ink, and the handwriting is much wider
    let height = text.bounds().extents().y / area.extents().y;
    assert!((1.0..1.6).contains(&height), "{height}");
    assert!(text.bounds().extents().x < area.extents().x * 0.6);
}

mod hostile_input {
    use crate::fileformats::{
        FileFormatLoader, decompress_gzip_capped, rnoteformat::RnoteFile, xoppformat::XoppFile,
    };
    use crate::image::Image;
    use crate::strokes::VectorImage;
    use crate::strokes::resize::ImageSizeOption;
    use p2d::math::Vector2;
    use std::io::Write;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend(width.to_be_bytes());
        ihdr.extend(height.to_be_bytes());
        ihdr.extend([8, 6, 0, 0, 0]);
        let mut crc = flate2::Crc::new();
        crc.update(&ihdr);
        let mut png = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10];
        png.extend(13u32.to_be_bytes());
        png.extend(&ihdr);
        png.extend(crc.sum().to_be_bytes());
        png
    }

    #[test]
    fn decompression_bomb_is_rejected() {
        let bomb = gzip(&vec![0u8; 4 << 20]);
        assert!(bomb.len() < 1 << 20);
        assert!(decompress_gzip_capped(&bomb, 1 << 20).is_err());
        assert_eq!(
            decompress_gzip_capped(&bomb, 4 << 20).unwrap().len(),
            4 << 20
        );
    }

    #[test]
    fn garbage_files_fail_without_panicking() {
        let mut forged_size = gzip(b"{}");
        let n = forged_size.len();
        forged_size[n - 4..].copy_from_slice(&u32::MAX.to_le_bytes());
        let valid = gzip(br#"{"version":"0.15.0","data":{}}"#);
        let inputs = [
            vec![],
            vec![0x1f, 0x8b],
            b"not gzip at all".to_vec(),
            forged_size,
            valid[..valid.len() / 2].to_vec(),
            valid,
            gzip(br#"{"version":"99.0.0","data":null}"#),
            gzip(
                b"<?xml version=\"1.0\"?><!DOCTYPE x [<!ENTITY a \"aaaa\">\
                  <!ENTITY b \"&a;&a;&a;&a;\">]><xournal>&b;</xournal>",
            ),
        ];
        for bytes in &inputs {
            assert!(RnoteFile::load_from_bytes(bytes).is_err());
            assert!(XoppFile::load_from_bytes(bytes).is_err());
        }
    }

    #[test]
    fn oversized_image_header_is_rejected() {
        assert!(Image::try_from_encoded_bytes(&png_header(100_000, 100_000)).is_err());
    }

    #[test]
    fn svg_never_reads_local_files_or_the_network() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.png");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&path, png.into_inner()).unwrap();
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10">
                <image width="10" height="10" xlink:href="{}"/>
                <image width="10" height="10" href="file:///{}"/>
                <image width="10" height="10" href="http://127.0.0.1:1/x.png"/>
            </svg>"#,
            path.display(),
            path.display().to_string().replace('\\', "/"),
        );
        let image =
            VectorImage::from_svg_str(&svg, Vector2::ZERO, ImageSizeOption::RespectOriginalSize)
                .unwrap();
        assert!(!image.svg_data.contains("base64"));
    }

    #[test]
    fn huge_svg_size_fails_instead_of_allocating() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000000" height="1000000"/>"#;
        assert!(rnote_render::rasterize_svg(svg, 1.0).is_err());
    }
}

/// Visible PDF pages must always end up with images after scrolling and zooming settle.
#[test]
fn visible_pdf_pages_never_stay_blank() {
    use super::EngineTask;
    use crate::store::render_comp::RenderCompState;
    let mut engine = Engine::default();
    let mut rx = engine.take_engine_tasks_rx().unwrap();
    let _ = engine.camera_set_size(Vector2::new(1600., 1100.));
    engine
        .config
        .write()
        .import_prefs
        .pdf_import_prefs
        .adjust_document = true;
    let bytes = std::fs::read("../../misc/screenshots-pages/example-lorem-ispum.pdf").unwrap();
    let pages = futures::executor::block_on(engine.generate_pdf_pages_from_bytes(
        bytes,
        Vector2::ZERO,
        None,
        None,
    ))
    .unwrap()
    .unwrap();
    let _ = engine.import_generated_content(pages, true);
    let settle = |engine: &mut Engine, rx: &mut super::EngineTaskReceiver, step: &str| {
        if !step.starts_with("app") {
            let _ = engine.update_rendering_current_viewport();
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            while let Ok(task) = rx.0.try_recv() {
                let _ = engine.handle_engine_task(task);
            }
            let viewport = engine.camera.viewport();
            let keys: Vec<_> = engine.store.stroke_keys_unordered();
            let busy = keys.iter().any(|k| {
                engine.store.render_comp_state(*k) == Some(RenderCompState::BusyRenderingInTask)
            });
            let blank: Vec<_> = keys
                .iter()
                .filter(|k| {
                    engine.store.get_stroke_ref(**k).is_some_and(|s| {
                        p2d::bounding_volume::BoundingVolume::intersects(&s.bounds(), &viewport)
                    })
                })
                .filter(|k| !engine.store.holds_images(**k))
                .map(|k| format!("{k:?} {:?}", engine.store.render_comp_state(*k)))
                .collect();
            if blank.is_empty() && !busy {
                let visible = keys
                    .iter()
                    .filter(|k| {
                        engine.store.get_stroke_ref(**k).is_some_and(|s| {
                            p2d::bounding_volume::BoundingVolume::intersects(&s.bounds(), &viewport)
                        })
                    })
                    .count();
                let frame = engine.render_frame(Aabb::new(Vector2::ZERO, engine.camera.size()));
                let textures = frame
                    .commands
                    .iter()
                    .filter(|c| matches!(c, Command::Texture { .. }))
                    .count();
                assert!(
                    textures >= visible,
                    "{step}: {visible} visible pages but {textures} textures in the frame"
                );
                return;
            }
            if std::time::Instant::now() > deadline {
                panic!("{step}: blank visible pages {blank:?} (busy {busy})");
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    settle(&mut engine, &mut rx, "import");
    let zoom_to = |engine: &mut Engine, zoom: f64| {
        let _ = engine.handle_engine_task(EngineTask::Zoom(zoom));
    };
    for (i, (zoom, y)) in [
        (1.0, 1500.),
        (1.0, 3500.),
        (0.5, 0.),
        (2.0, 2000.),
        (4.0, 6000.),
        (1.0, 0.),
        (0.3, 0.),
        (6.0, 9000.),
        (1.0, 1000.),
    ]
    .into_iter()
    .enumerate()
    {
        zoom_to(&mut engine, zoom);
        // Scroll in many small steps, letting some renders land in between, like a real drag.
        for s in 0..30 {
            let _ = engine.camera_set_offset(Vector2::new(0., y * zoom * s as f64 / 29.));
            let _ = engine.update_rendering_current_viewport();
            while let Ok(task) = rx.0.try_recv() {
                let _ = engine.handle_engine_task(task);
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        settle(&mut engine, &mut rx, &format!("step {i} zoom {zoom} y {y}"));
    }

    // The app's path: HiDPI, wheel zoom bursts through the zoom timeout at the end of the PDF.
    // Renders are only requested the way rnote-egui's EngineDocument does, once per frame.
    let _ = engine.set_scale_factor(1.5);
    let mut rendered = engine.camera.viewport();
    let mut frame =
        |engine: &mut Engine, rx: &mut super::EngineTaskReceiver, flags: super::WidgetFlags| {
            let mut flags = flags;
            while let Ok(task) = rx.0.try_recv() {
                flags |= engine.handle_engine_task(task).0;
            }
            if flags.zoomed {
                rendered = engine.camera.viewport();
            }
            let viewport = engine.camera.viewport();
            use p2d::bounding_volume::BoundingVolume;
            use rnote_compose::ext::AabbExt;
            let covered = rendered
                .extend_by(
                    rendered.extents()
                        * crate::store::render_comp::VIEWPORT_EXTENTS_MARGIN_FACTOR
                        * 0.8,
                )
                .contains(&viewport);
            if !covered {
                rendered = viewport;
                let _ = engine.update_content_rendering_current_viewport();
            }
        };
    let bottom = engine.document.bounds().maxs.y;
    for (burst, zooms) in [
        vec![1.2, 1.5, 2.0, 2.6, 3.4, 4.5, 6.0],
        vec![5.0, 3.0, 1.5, 0.8, 0.4, 0.2],
        vec![0.5, 1.5, 4.0, 6.0, 6.0, 6.0],
        vec![2.0, 0.37],
    ]
    .into_iter()
    .enumerate()
    {
        for zoom in zooms {
            let mut flags = engine.zoom_w_timeout(zoom);
            let total = engine.camera.total_zoom();
            flags |= engine.camera_set_offset_expand(Vector2::new(
                0.,
                bottom * total - engine.camera.size().y,
            ));
            for _ in 0..4 {
                frame(&mut engine, &mut rx, flags);
                flags = Default::default();
                std::thread::sleep(std::time::Duration::from_millis(8));
            }
        }
        let until = std::time::Instant::now()
            + super::Camera::ZOOM_TIMEOUT
            + std::time::Duration::from_millis(300);
        while std::time::Instant::now() < until {
            frame(&mut engine, &mut rx, Default::default());
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        settle(
            &mut engine,
            &mut rx,
            &format!("app burst {burst} at the bottom"),
        );
    }
    // Scroll back to the top zoomed out, frame by frame.
    let start = engine.camera.offset().y;
    for s in 0..=40 {
        let flags =
            engine.camera_set_offset_expand(Vector2::new(0., start * (1. - s as f64 / 40.)));
        frame(&mut engine, &mut rx, flags);
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    for _ in 0..200 {
        frame(&mut engine, &mut rx, Default::default());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    settle(&mut engine, &mut rx, "app back at the top, zoomed out");
}
