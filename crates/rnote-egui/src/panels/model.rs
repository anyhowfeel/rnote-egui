//! The engine configuration types edited by the panels, plus the glue egui needs to edit them.

use eframe::egui::Color32;
use serde::Serialize;

pub use rnote_compose::builders::{PenPathBuilderType, ShapeBuilderType};
pub use rnote_compose::constraints::ConstraintRatio;
pub use rnote_compose::penevent::ShortcutKey;
pub use rnote_compose::style::PressureCurve;
pub use rnote_compose::style::rough::roughoptions::FillStyle;
pub use rnote_compose::style::smooth::{LineCap, LineStyle};
pub use rnote_compose::style::textured::{TexturedDotsDistribution, TexturedOptions};
pub use rnote_compose::{Color, SplitOrder};
pub use rnote_engine::document::background::PatternStyle;
pub use rnote_engine::document::format::{MeasureUnit, Orientation, PredefinedFormat};
pub use rnote_engine::document::{DocumentConfig, Format, Layout};
pub use rnote_engine::engine::EngineConfig;
pub use rnote_engine::engine::export::{
    DocExportFormat, DocExportPrefs, DocPagesExportFormat, DocPagesExportPrefs,
    SelectionExportFormat, SelectionExportPrefs,
};
pub use rnote_engine::engine::import::{
    PdfImportPageSpacing, PdfImportPagesType, PdfImportPrefs, XoppImportPrefs,
};
pub use rnote_engine::pens::PenStyle;
pub use rnote_engine::pens::pensconfig::brushconfig::BrushStyle;
pub use rnote_engine::pens::pensconfig::eraserconfig::EraserStyle;
pub use rnote_engine::pens::pensconfig::selectorconfig::SelectorStyle;
pub use rnote_engine::pens::pensconfig::shaperconfig::ShaperStyle;
pub use rnote_engine::pens::pensconfig::toolsconfig::ToolStyle;
pub use rnote_engine::pens::pensconfig::{
    BrushConfig, EraserConfig, PensConfig, SelectorConfig, ShaperConfig, ToolsConfig,
    TypewriterConfig,
};
pub use rnote_engine::pens::shortcuts::{ShortcutAction, ShortcutMode};
pub use rnote_engine::strokes::textstroke::{TextAlignment, TextStyle};

/// The engine configs don't implement `PartialEq`, so edits are detected on their serialized form.
pub fn snapshot(config: &impl Serialize) -> serde_json::Value {
    serde_json::to_value(config).expect("engine configs serialize to JSON")
}

pub fn to_color32(color: Color) -> Color32 {
    let [r, g, b, a] = [color.r, color.g, color.b, color.a].map(|c| (c * 255.0).round() as u8);
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

pub fn from_color32(color: Color32) -> Color {
    let [r, g, b, a] = color.to_srgba_unmultiplied().map(|c| f64::from(c) / 255.0);
    Color::new(r, g, b, a)
}

pub fn pen_colors(config: &PensConfig, pen: PenStyle) -> Option<(Color, Color)> {
    match pen {
        PenStyle::Brush => {
            let (stroke, fill) = match config.brush_config.style {
                BrushStyle::Marker => (
                    config.brush_config.marker_options.stroke_color,
                    config.brush_config.marker_options.fill_color,
                ),
                BrushStyle::Solid => (
                    config.brush_config.solid_options.stroke_color,
                    config.brush_config.solid_options.fill_color,
                ),
                BrushStyle::Textured => (config.brush_config.textured_options.stroke_color, None),
            };
            Some((
                stroke.unwrap_or(Color::BLACK),
                fill.unwrap_or(Color::TRANSPARENT),
            ))
        }
        PenStyle::Shaper => {
            let (stroke, fill) = match config.shaper_config.style {
                ShaperStyle::Smooth | ShaperStyle::Textured => (
                    config.shaper_config.smooth_options.stroke_color,
                    config.shaper_config.smooth_options.fill_color,
                ),
                ShaperStyle::Rough => (
                    config.shaper_config.rough_options.stroke_color,
                    config.shaper_config.rough_options.fill_color,
                ),
            };
            Some((
                stroke.unwrap_or(Color::BLACK),
                fill.unwrap_or(Color::TRANSPARENT),
            ))
        }
        PenStyle::Typewriter => Some((
            config.typewriter_config.text_style.color,
            Color::TRANSPARENT,
        )),
        PenStyle::Eraser | PenStyle::Selector | PenStyle::Tools => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_survive_brush_switches_and_restart() {
        let mut config = PensConfig::default();
        let yellow = Color::new(1., 1., 0., 1.);
        for (style, color) in [
            (BrushStyle::Solid, Color::BLACK),
            (BrushStyle::Marker, yellow),
            (BrushStyle::Textured, Color::WHITE),
        ] {
            config.brush_config.style = style;
            config.set_pen_colors(PenStyle::Brush, color, Color::TRANSPARENT);
        }
        let mut restored: PensConfig = serde_json::from_value(snapshot(&config)).unwrap();
        for (style, color) in [
            (BrushStyle::Marker, yellow),
            (BrushStyle::Solid, Color::BLACK),
            (BrushStyle::Textured, Color::WHITE),
        ] {
            restored.brush_config.style = style;
            assert_eq!(pen_colors(&restored, PenStyle::Brush).unwrap().0, color);
        }
    }

    #[test]
    fn color_roundtrip() {
        let color = Color32::from_rgba_unmultiplied(0x62, 0xa0, 0xea, 0x80);
        assert_eq!(to_color32(from_color32(color)), color);
    }

    #[test]
    fn snapshot_detects_edits() {
        let mut config = PensConfig::default();
        let before = snapshot(&config);
        assert_eq!(snapshot(&config), before);
        config.eraser_config.width += 1.0;
        assert_ne!(snapshot(&config), before);
    }
}
