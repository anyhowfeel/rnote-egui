//! Changing formulas which already are part of the document.

use crate::store::StrokeKey;
use crate::strokes::Stroke;
use crate::typeset::Formula;
use crate::{Engine, WidgetFlags};
use anyhow::Context;
use std::time::Instant;

/// A formula of the document which is selected on its own.
#[derive(Debug, Clone)]
pub struct SelectedFormula {
    /// Its LaTeX source.
    pub latex: String,
    key: StrokeKey,
}

impl Engine {
    /// The selected formula, if exactly that is selected.
    pub fn selected_formula(&self) -> Option<SelectedFormula> {
        let [key] = self.store.selection_keys_as_rendered()[..] else {
            return None;
        };
        let Some(Stroke::VectorImage(image)) = self.store.get_stroke_ref(key) else {
            return None;
        };
        let latex = image.formula.as_ref()?.latex.clone();
        Some(SelectedFormula { latex, key })
    }

    /// Typeset the formula anew from other LaTeX.
    pub fn edit_formula(
        &mut self,
        formula: &SelectedFormula,
        latex: &str,
    ) -> anyhow::Result<WidgetFlags> {
        let Some(Stroke::VectorImage(image)) = self.store.get_stroke_mut(formula.key) else {
            anyhow::bail!("the formula is gone");
        };
        let color = image.formula.as_ref().context("not a formula")?.color;
        image.set_formula(Formula {
            latex: latex.to_owned(),
            color,
        })?;
        self.store.update_geometry_for_stroke(formula.key);
        let mut widget_flags = self.doc_resize_autoexpand() | self.record(Instant::now());
        widget_flags.redraw = true;
        widget_flags.store_modified = true;
        Ok(widget_flags)
    }
}
