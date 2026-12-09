//! A length entry: a value spinner plus a unit selector. The bound value is always in pixels,
//! the unit only changes how it is displayed and edited.

use super::choice::{self, Choice};
use super::i18n::tr;
use eframe::egui::{self, Response, Ui};

pub use rnote_engine::document::format::MeasureUnit;

impl Choice for MeasureUnit {
    const ALL: &'static [Self] = &[Self::Px, Self::Mm, Self::Cm];

    fn label(&self) -> String {
        match self {
            Self::Px => tr("px"),
            Self::Mm => tr("mm"),
            Self::Cm => tr("cm"),
        }
    }
}

const MIN_VAL_IN_PX: f64 = 1.0;
const MAX_VAL_IN_PX: f64 = 100_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
struct SpinConfig {
    min: f64,
    max: f64,
    step: f64,
    digits: usize,
}

fn spin_config(unit: MeasureUnit, dpi: f64) -> SpinConfig {
    let from_px = |v| MeasureUnit::convert_measurement(v, MeasureUnit::Px, dpi, unit, dpi);
    let (step, digits) = match unit {
        MeasureUnit::Px => (1.0, 0),
        MeasureUnit::Mm => (1.0, 1),
        MeasureUnit::Cm => (0.1, 2),
    };
    SpinConfig {
        min: from_px(MIN_VAL_IN_PX),
        max: from_px(MAX_VAL_IN_PX),
        step,
        digits,
    }
}

/// Edits the pixel length `value_px` at `dpi`, displayed and entered in `unit`.
pub fn unit_entry(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value_px: &mut f64,
    unit: &mut MeasureUnit,
    dpi: f64,
) -> Response {
    let config = spin_config(*unit, dpi);
    let shown = MeasureUnit::convert_measurement(*value_px, MeasureUnit::Px, dpi, *unit, dpi);
    let mut edited = shown;
    let mut response = ui
        .horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut edited)
                    .range(config.min..=config.max)
                    .speed(config.step)
                    .fixed_decimals(config.digits),
            ) | choice::combo(ui, id_salt, unit)
        })
        .inner;
    if edited != shown {
        *value_px = MeasureUnit::convert_measurement(edited, *unit, dpi, MeasureUnit::Px, dpi);
        response.mark_changed();
    }
    response
}

/// The pixel length that keeps the value displayed in `unit` when the dpi changes, as the GTK
/// unit entry does.
pub fn rescale_for_dpi(value_px: f64, unit: MeasureUnit, old_dpi: f64, new_dpi: f64) -> f64 {
    let shown = MeasureUnit::convert_measurement(value_px, MeasureUnit::Px, old_dpi, unit, old_dpi);
    MeasureUnit::convert_measurement(shown, unit, new_dpi, MeasureUnit::Px, new_dpi)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f64 = 1e-9;

    #[test]
    fn converts_between_units_at_96_dpi() {
        let px =
            MeasureUnit::convert_measurement(25.4, MeasureUnit::Mm, 96.0, MeasureUnit::Px, 96.0);
        assert!((px - 96.0).abs() < EPS);
        let cm =
            MeasureUnit::convert_measurement(96.0, MeasureUnit::Px, 96.0, MeasureUnit::Cm, 96.0);
        assert!((cm - 2.54).abs() < EPS);
        let mm =
            MeasureUnit::convert_measurement(2.0, MeasureUnit::Cm, 96.0, MeasureUnit::Mm, 96.0);
        assert!((mm - 20.0).abs() < EPS);
    }

    #[test]
    fn conversion_respects_both_dpis() {
        let px =
            MeasureUnit::convert_measurement(1.0, MeasureUnit::Px, 96.0, MeasureUnit::Px, 300.0);
        assert!((px - 1.0).abs() < EPS);
        let px =
            MeasureUnit::convert_measurement(25.4, MeasureUnit::Mm, 300.0, MeasureUnit::Px, 96.0);
        assert!((px - 300.0).abs() < EPS);
        let mm =
            MeasureUnit::convert_measurement(300.0, MeasureUnit::Px, 96.0, MeasureUnit::Mm, 300.0);
        assert!((mm - 25.4).abs() < EPS);
    }

    #[test]
    fn roundtrip_is_lossless() {
        for unit in MeasureUnit::ALL {
            let there =
                MeasureUnit::convert_measurement(1123.0, MeasureUnit::Px, 72.0, *unit, 72.0);
            let back = MeasureUnit::convert_measurement(there, *unit, 72.0, MeasureUnit::Px, 72.0);
            assert!((back - 1123.0).abs() < 1e-6);
        }
    }

    #[test]
    fn rescale_keeps_displayed_value() {
        let px = rescale_for_dpi(96.0, MeasureUnit::Mm, 96.0, 192.0);
        assert!((px - 192.0).abs() < EPS);
        assert_eq!(rescale_for_dpi(50.0, MeasureUnit::Px, 96.0, 300.0), 50.0);
    }

    #[test]
    fn spin_config_matches_gtk() {
        let px = spin_config(MeasureUnit::Px, 96.0);
        assert_eq!(
            (px.min, px.max, px.step, px.digits),
            (1.0, 100_000.0, 1.0, 0)
        );
        let mm = spin_config(MeasureUnit::Mm, 96.0);
        assert!((mm.min - 25.4 / 96.0).abs() < EPS);
        assert_eq!((mm.step, mm.digits), (1.0, 1));
        let cm = spin_config(MeasureUnit::Cm, 96.0);
        assert!((cm.max - 100_000.0 / 96.0 * 2.54).abs() < 1e-6);
        assert_eq!((cm.step, cm.digits), (0.1, 2));
    }
}
