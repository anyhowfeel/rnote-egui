use crate::input::{Phase, StylusSample};
use eframe::egui;
use kurbo::Vec2;
use std::collections::BTreeMap;
use std::ops::RangeInclusive;

/// Pan and zoom requested on the canvas this frame, in surface coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Navigation {
    pub pan: egui::Vec2,
    pub zoom_factor: f32,
    pub zoom_anchor: egui::Pos2,
}

impl Navigation {
    /// Middle mouse drag (when `allow_middle_pan`) and scroll pan, ctrl+scroll zoom around the pointer.
    pub fn from_input(response: &egui::Response, allow_middle_pan: bool) -> Option<Self> {
        let mut pan = if allow_middle_pan && response.dragged_by(egui::PointerButton::Middle) {
            response.drag_delta()
        } else {
            egui::Vec2::ZERO
        };
        let mut zoom_factor = 1.0;
        let mut zoom_anchor = response.rect.center();
        if response.hovered() {
            response.ctx.input(|input| {
                pan += input.smooth_scroll_delta;
                // Pinch gestures are handled by `TouchGestures`.
                if input.multi_touch().is_none() {
                    zoom_factor = input.zoom_delta();
                }
                if let Some(pos) = input.pointer.hover_pos() {
                    zoom_anchor = pos;
                }
            });
        }
        (pan != egui::Vec2::ZERO || zoom_factor != 1.0).then(|| Self {
            pan,
            zoom_factor,
            zoom_anchor: (zoom_anchor - response.rect.min).to_pos2(),
        })
    }

    /// Applies the navigation to a camera with `surface = doc * zoom - offset`,
    /// keeping the document point under the zoom anchor fixed. Returns the new offset and zoom.
    pub fn apply(&self, offset: Vec2, zoom: f64, zoom_range: RangeInclusive<f64>) -> (Vec2, f64) {
        let offset = offset - Vec2::new(self.pan.x.into(), self.pan.y.into());
        let anchor = Vec2::new(self.zoom_anchor.x.into(), self.zoom_anchor.y.into());
        let new_zoom =
            (zoom * f64::from(self.zoom_factor)).clamp(*zoom_range.start(), *zoom_range.end());
        ((offset + anchor) / zoom * new_zoom - anchor, new_zoom)
    }
}

/// Finger pan and pinch zoom, like the GTK canvas drag and zoom gestures.
#[derive(Debug, Default)]
pub struct TouchGestures {
    /// Fingers that went down on the canvas, in window points.
    fingers: BTreeMap<u64, egui::Pos2>,
    frame_start: BTreeMap<u64, egui::Pos2>,
}

impl TouchGestures {
    pub fn begin_frame(&mut self) {
        self.frame_start.clone_from(&self.fingers);
    }

    pub fn track(&mut self, sample: &StylusSample, inside: bool) {
        match sample.phase {
            Phase::Down if inside => {
                self.fingers.insert(sample.id, sample.pos);
            }
            Phase::Move => {
                if let Some(pos) = self.fingers.get_mut(&sample.id) {
                    *pos = sample.pos;
                }
            }
            Phase::Up | Phase::Cancel => {
                self.fingers.remove(&sample.id);
            }
            Phase::Down | Phase::Hover => {}
        }
    }

    pub fn fingers(&self) -> usize {
        self.fingers.len()
    }

    /// The movement of the fingers present for the whole frame, relative to the canvas origin.
    /// Returns `None` with fewer than `min_fingers` fingers.
    pub fn navigation(&self, canvas_origin: egui::Pos2, min_fingers: usize) -> Option<Navigation> {
        if self.fingers.len() < min_fingers {
            return None;
        }
        let (before, after): (Vec<_>, Vec<_>) = self
            .frame_start
            .iter()
            .filter_map(|(id, start)| self.fingers.get(id).map(|end| (*start, *end)))
            .unzip();
        let (center_before, spread_before) = centroid_and_spread(&before)?;
        let (center_after, spread_after) = centroid_and_spread(&after)?;
        let zoom_factor = if spread_before > 0.0 {
            spread_after / spread_before
        } else {
            1.0
        };
        let pan = center_after - center_before;
        (pan != egui::Vec2::ZERO || zoom_factor != 1.0).then(|| Navigation {
            pan,
            zoom_factor,
            zoom_anchor: (center_after - canvas_origin).to_pos2(),
        })
    }
}

/// Mean position and mean distance to it, `None` without points.
fn centroid_and_spread(points: &[egui::Pos2]) -> Option<(egui::Pos2, f32)> {
    let count = points.len() as f32;
    let sum = points
        .iter()
        .fold(egui::Vec2::ZERO, |sum, p| sum + p.to_vec2());
    let center = (sum / count).to_pos2();
    let spread = points.iter().map(|p| p.distance(center)).sum::<f32>() / count;
    (!points.is_empty()).then_some((center, spread))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to_doc(surface: Vec2, offset: Vec2, zoom: f64) -> Vec2 {
        (surface + offset) / zoom
    }

    #[test]
    fn zoom_keeps_anchor_fixed() {
        let navigation = Navigation {
            pan: egui::Vec2::ZERO,
            zoom_factor: 2.0,
            zoom_anchor: egui::pos2(120.0, 80.0),
        };
        let (offset, zoom) = (Vec2::new(30.0, -10.0), 1.5);
        let (new_offset, new_zoom) = navigation.apply(offset, zoom, 0.1..=8.0);
        assert!((new_zoom - 3.0).abs() < 1e-9);
        let anchor = Vec2::new(120.0, 80.0);
        let drift = to_doc(anchor, offset, zoom) - to_doc(anchor, new_offset, new_zoom);
        assert!(drift.hypot() < 1e-9);
    }

    #[test]
    fn zoom_is_clamped() {
        let navigation = Navigation {
            pan: egui::Vec2::ZERO,
            zoom_factor: 100.0,
            zoom_anchor: egui::Pos2::ZERO,
        };
        assert_eq!(navigation.apply(Vec2::ZERO, 1.0, 0.1..=8.0).1, 8.0);
    }

    #[test]
    fn pan_moves_content_with_pointer() {
        let navigation = Navigation {
            pan: egui::vec2(5.0, -3.0),
            zoom_factor: 1.0,
            zoom_anchor: egui::Pos2::ZERO,
        };
        let (offset, _) = navigation.apply(Vec2::new(1.0, 1.0), 2.0, 0.1..=8.0);
        assert_eq!(offset, Vec2::new(-4.0, 4.0));
    }
}
