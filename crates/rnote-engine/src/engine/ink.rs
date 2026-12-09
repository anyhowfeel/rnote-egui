use super::Engine;
use crate::store::StrokeKey;
use crate::strokes::Stroke;
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rnote_compose::ext::Vector2Ext;

/// The precision in document units to which curved pen paths are turned into points.
const FLATTEN_TOLERANCE: f64 = 0.1;

/// Handwriting in document coordinates.
#[derive(Debug, Clone)]
pub struct Ink {
    /// The points of every pen stroke, in the order the strokes were written.
    pub strokes: Vec<Vec<Vector2>>,
    pub(crate) keys: Vec<StrokeKey>,
}

impl Engine {
    /// The area covered by the selected strokes, if there are any.
    pub fn selection_bounds(&self) -> Option<Aabb> {
        self.store
            .bounds_for_strokes(&self.store.selection_keys_as_rendered())
    }

    pub fn has_selected_ink(&self) -> bool {
        !self.selected_pen_stroke_keys().is_empty()
    }

    fn selected_pen_stroke_keys(&self) -> Vec<StrokeKey> {
        let mut keys = self.store.selection_keys_as_rendered();
        keys.retain(|&key| matches!(self.store.get_stroke_ref(key), Some(Stroke::BrushStroke(_))));
        keys
    }

    /// The selected pen strokes, if there are any.
    pub fn selected_ink(&self) -> Option<Ink> {
        let (keys, strokes): (Vec<_>, Vec<_>) = self
            .selected_pen_stroke_keys()
            .into_iter()
            .filter_map(|key| match self.store.get_stroke_ref(key)? {
                Stroke::BrushStroke(brush) => {
                    let points = brush
                        .path
                        .to_kurbo_flattened(FLATTEN_TOLERANCE)
                        .elements()
                        .iter()
                        .filter_map(|element| element.end_point())
                        .map(Vector2::from_kurbo_point)
                        .collect::<Vec<_>>();
                    Some((key, points))
                }
                _ => None,
            })
            .unzip();
        (!keys.is_empty()).then_some(Ink { strokes, keys })
    }
}
