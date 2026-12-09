// Imports
use super::change::StrokeChange;
use super::chrono_comp::StrokeLayer;
use super::{StrokeKey, StrokeStore};
use crate::WidgetFlags;
use crate::strokes::{BrushStroke, ShapeStroke, Stroke};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use rnote_compose::PenPath;
use rnote_compose::penpath::Segment;
use rnote_compose::shapes::Shapeable;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default, rename = "trash_component")]
pub struct TrashComponent {
    #[serde(rename = "trashed")]
    pub trashed: bool,
}

impl Default for TrashComponent {
    fn default() -> Self {
        Self { trashed: false }
    }
}

/// Systems that are related to trashing.
impl StrokeStore {
    /// Rebuild the slotmap with empty trash components with the keys returned from the stroke components.
    pub(crate) fn rebuild_trash_components_slotmap(&mut self) {
        self.trash_components = Arc::new(slotmap::SecondaryMap::new());
        self.stroke_components.keys().for_each(|key| {
            Arc::make_mut(&mut self.trash_components)
                .insert(key, Arc::new(TrashComponent::default()));
        });
    }

    /// Ability if trashing is supported.
    #[allow(unused)]
    pub(crate) fn can_trash(&self, key: StrokeKey) -> bool {
        self.trash_components.get(key).is_some()
    }

    pub(crate) fn trashed(&self, key: StrokeKey) -> Option<bool> {
        self.trash_components.get(key).map(|t| t.trashed)
    }

    pub(crate) fn set_trashed(&mut self, key: StrokeKey, trash: bool) {
        let mut changed = false;
        if let Some(trash_comp) = Arc::make_mut(&mut self.trash_components)
            .get_mut(key)
            .map(Arc::make_mut)
        {
            if trash_comp.trashed != trash {
                trash_comp.trashed = trash;
                changed = true;
            }
            self.update_chrono_to_last(key);
        }
        if changed {
            self.push_change(if trash {
                StrokeChange::Removed { key }
            } else {
                StrokeChange::Restored { key }
            });
        }
    }

    pub(crate) fn set_trashed_keys(&mut self, keys: &[StrokeKey], trash: bool) {
        keys.iter().for_each(|&key| {
            self.set_selected(key, false);
            self.set_trashed(key, trash);
            self.update_chrono_to_last(key);
        });
    }

    pub(crate) fn trashed_keys_unordered(&self) -> Vec<StrokeKey> {
        self.stroke_components
            .keys()
            .filter(|&key| self.trashed(key).unwrap_or(false))
            .collect()
    }

    /// Removes all trashed strokes permanently from the store.
    #[allow(unused)]
    pub(crate) fn remove_trashed_strokes(&mut self) -> Vec<Stroke> {
        self.trashed_keys_unordered()
            .into_iter()
            .filter_map(|k| self.remove_stroke(k))
            .collect()
    }

    /// Trash strokes that collide with the given bounds.
    pub(crate) fn trash_colliding_strokes(
        &mut self,
        eraser_bounds: Aabb,
        viewport: Aabb,
    ) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();

        self.stroke_keys_as_rendered_intersecting_bounds(viewport)
            .into_iter()
            .for_each(|key| {
                let mut trash_current_stroke = false;

                if let Some(stroke) = self.stroke_components.get(key) {
                    trash_current_stroke = stroke.is_erasable() && touches(stroke, eraser_bounds);
                }

                if trash_current_stroke {
                    self.set_trashed(key, true);
                    widget_flags.store_modified = true;
                    widget_flags.resize = true;
                }
            });

        widget_flags
    }

    /// Remove colliding stroke segments with the given bounds.
    /// The stroke is then split. Strokes that don't have segments are trashed completely.
    ///
    /// Returns the keys of all created or modified strokes.
    ///
    /// The returned strokes need to update their rendering.
    pub(crate) fn split_colliding_strokes(
        &mut self,
        eraser_bounds: Aabb,
        viewport: Aabb,
    ) -> (Vec<StrokeKey>, WidgetFlags) {
        let mut widget_flags = WidgetFlags::default();
        let mut modified_keys = vec![];

        let new_strokes = self
            .stroke_keys_as_rendered_intersecting_bounds(viewport)
            .into_iter()
            .flat_map(|key| {
                let Some(stroke) = Arc::make_mut(&mut self.stroke_components)
                    .get_mut(key)
                    .map(Arc::make_mut)
                else {
                    return vec![];
                };

                let Some(chrono_comp) = self.chrono_components.get(key) else {
                    return vec![];
                };

                let mut new_strokes = vec![];
                let mut trash_current_stroke = false;
                let mut edited_current_stroke = false;
                let stroke_bounds = stroke.bounds();

                match stroke {
                    Stroke::BrushStroke(brushstroke) => {
                        if eraser_bounds.intersects(&stroke_bounds)
                            && let Some(remains) = erase_path(&brushstroke.path, eraser_bounds)
                        {
                            new_strokes.extend(remains.detached.into_iter().map(|path| {
                                let piece =
                                    BrushStroke::from_penpath(path, brushstroke.style.clone());
                                (Stroke::BrushStroke(piece), chrono_comp.layer)
                            }));
                            // Modify the original stroke at the end.
                            match remains.leading {
                                Some(path) => {
                                    brushstroke.replace_path(path);
                                    edited_current_stroke = true;
                                }
                                None => trash_current_stroke = true,
                            }
                            modified_keys.push(key);
                        }
                    }
                    Stroke::ShapeStroke(shapestroke) => {
                        if eraser_bounds.intersects(&stroke_bounds)
                            && let Some(pieces) = erase_shape(shapestroke, eraser_bounds)
                        {
                            new_strokes.extend(
                                pieces
                                    .into_iter()
                                    .map(|piece| (Stroke::BrushStroke(piece), chrono_comp.layer)),
                            );
                            trash_current_stroke = true;
                            modified_keys.push(key);
                        }
                    }
                    // What can't be split is erased as a whole
                    other => {
                        if other.is_erasable() && touches(other, eraser_bounds) {
                            trash_current_stroke = true;
                            modified_keys.push(key);
                        }
                    }
                }

                if trash_current_stroke {
                    self.set_trashed(key, true);
                    widget_flags.store_modified = true;
                    widget_flags.resize = true;
                } else if edited_current_stroke {
                    self.push_change(StrokeChange::Edited { key });
                }

                new_strokes
            })
            .collect::<Vec<(Stroke, StrokeLayer)>>();

        modified_keys.append(
            &mut new_strokes
                .into_iter()
                .map(|(new_stroke, layer)| self.insert_stroke(new_stroke, Some(layer)))
                .collect(),
        );

        if !modified_keys.is_empty() {
            widget_flags.store_modified = true;
            widget_flags.resize = true;
        }

        (modified_keys, widget_flags)
    }
}

/// Whether the circular eraser within the bounds reaches the stroke.
fn touches(stroke: &Stroke, eraser_bounds: Aabb) -> bool {
    // First check if the bounds intersect at all, avoiding unnecessary work
    if !eraser_bounds.intersects(&stroke.bounds()) {
        return false;
    }
    let center = eraser_bounds.center();
    let radius = eraser_bounds.extents().min_element() * 0.5;
    stroke
        .hitboxes()
        .into_iter()
        .any(|hitbox| center.distance(center.clamp(hitbox.mins, hitbox.maxs)) <= radius)
}

/// What is left of a pen path after erasing a part of it.
struct Remains {
    /// The part which still begins where the path did.
    leading: Option<PenPath>,
    detached: Vec<PenPath>,
}

/// Removes the segments within the eraser. Returns [None] if the path is not touched.
fn erase_path(path: &PenPath, eraser_bounds: Aabb) -> Option<Remains> {
    let radius = eraser_bounds.extents().min_element() * 0.5;
    let mut hits = path
        .hittest_circle(eraser_bounds.center(), radius, 0.0)
        .into_iter();
    let first_hit = hits.next()?;

    // The first segment of a detached part only provides its start, so it needs at least two
    let detach = |segments: &[Segment]| match segments {
        [first, rest @ ..] if !rest.is_empty() => {
            Some(PenPath::new_w_segments(first.end(), rest.to_vec()))
        }
        _ => None,
    };
    let mut detached = Vec::new();
    let mut previous = first_hit;
    for hit in hits {
        detached.extend(detach(&path.segments[previous..hit]));
        previous = hit;
    }
    detached.extend(detach(&path.segments[previous..]));

    // The leading part keeps the start, so a single segment suffices
    let leading = (first_hit > 0)
        .then(|| PenPath::new_w_segments(path.start, path.segments[..first_hit].to_vec()));
    Some(Remains { leading, detached })
}

/// Shapes can't have gaps, so an erased shape turns into the pen strokes left of its outline.
/// Returns [None] if the shape is not touched.
fn erase_shape(shapestroke: &ShapeStroke, eraser_bounds: Aabb) -> Option<Vec<BrushStroke>> {
    let outlines = shapestroke.outline_brushstrokes();
    let remains = outlines
        .iter()
        .map(|outline| erase_path(&outline.path, eraser_bounds))
        .collect::<Vec<_>>();
    if remains.iter().all(Option::is_none) {
        return None;
    }
    let pieces = outlines
        .into_iter()
        .zip(remains)
        .flat_map(|(outline, remains)| match remains {
            Some(remains) => remains
                .leading
                .into_iter()
                .chain(remains.detached)
                .map(|path| BrushStroke::from_penpath(path, outline.style.clone()))
                .collect(),
            None => vec![outline],
        })
        .collect();
    Some(pieces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strokes::shapestroke::ShapeStroke;
    use p2d::math::Vector2;
    use rnote_compose::Style;
    use rnote_compose::shapes::{Line, Shape};

    #[test]
    fn splitting_a_shape_only_erases_what_the_eraser_covers() {
        let mut store = StrokeStore::default();
        let line = Shape::Line(Line {
            start: Vector2::new(0.0, 0.0),
            end: Vector2::new(100.0, 0.0),
        });
        store.insert_stroke(
            Stroke::ShapeStroke(ShapeStroke::new(line, Style::default())),
            None,
        );
        let eraser = |x| Aabb::new(Vector2::new(x - 5.0, -5.0), Vector2::new(x + 5.0, 5.0));
        let viewport = Aabb::new(Vector2::splat(-500.0), Vector2::splat(500.0));

        let (untouched, _) = store.split_colliding_strokes(eraser(500.0), viewport);
        assert!(untouched.is_empty());
        let _ = store.split_colliding_strokes(eraser(50.0), viewport);

        let keys = store.stroke_keys_as_rendered();
        let mut spans = store
            .get_strokes_ref(&keys)
            .iter()
            .map(|stroke| match stroke {
                Stroke::BrushStroke(brush) => brush.path.bounds(),
                other => panic!("unexpected {other:?}"),
            })
            .map(|bounds| (bounds.mins.x, bounds.maxs.x))
            .collect::<Vec<_>>();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let [left, right] = spans[..] else {
            panic!("expected two pieces, got {spans:?}");
        };
        assert!(left.0 < 1.0 && left.1 < 50.0 && right.0 > 50.0 && right.1 > 99.0);
    }
}
