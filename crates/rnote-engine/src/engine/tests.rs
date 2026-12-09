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
        panic!("vector images are always rendered fully");
    };

    let covered = images[0].data.chunks_exact(4).filter(|p| p[3] > 0);
    let soft = covered.clone().filter(|p| p[3] < 255).count();
    assert!(soft * 5 < covered.count(), "{soft} soft pixels");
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
