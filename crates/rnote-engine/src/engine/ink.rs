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

    /// Whether there is any pen stroke on the page.
    pub fn has_ink(&self) -> bool {
        self.store
            .stroke_keys_unordered()
            .into_iter()
            .any(|key| matches!(self.store.get_stroke_ref(key), Some(Stroke::BrushStroke(_))))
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
        self.ink_of(self.selected_pen_stroke_keys())
    }

    /// Every pen stroke on the page, selected or not, which leaves the selection and the pen as
    /// they are.
    pub fn written_ink(&self) -> Option<Ink> {
        let mut keys = self.store.stroke_keys_as_rendered();
        keys.retain(|&key| matches!(self.store.get_stroke_ref(key), Some(Stroke::BrushStroke(_))));
        self.ink_of(keys)
    }

    /// Every pen stroke on the page as the points the pen passed through, in the order they were
    /// drawn, with the pressure of each: `[x, y, pressure]`.
    pub fn written_pen_points(&self) -> Vec<Vec<[f64; 3]>> {
        self.store
            .stroke_keys_as_rendered()
            .into_iter()
            .filter_map(|key| match self.store.get_stroke_ref(key)? {
                Stroke::BrushStroke(brush) => {
                    let path = &brush.path;
                    let start = path.start;
                    Some(
                        std::iter::once(start)
                            .chain(path.segments.iter().map(|segment| segment.end()))
                            .map(|e| [e.pos.x, e.pos.y, e.pressure])
                            .collect(),
                    )
                }
                _ => None,
            })
            .collect()
    }

    fn ink_of(&self, keys: Vec<StrokeKey>) -> Option<Ink> {
        let (keys, strokes): (Vec<_>, Vec<_>) = keys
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
