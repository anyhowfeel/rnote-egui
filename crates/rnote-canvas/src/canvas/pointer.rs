use super::navigation::{Navigation, TouchGestures};
use crate::input::{Phase, StylusSample, Tool};
use eframe::egui;
use rnote_compose::penevent::{ModifierKey, PenState, ShortcutKey};
use rnote_engine::pens::PenMode;
use std::collections::HashSet;
use std::time::Instant;

/// A pen position in surface coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct PointerSample {
    pub pos: egui::Pos2,
    pub pressure: f64,
    pub state: PenState,
    /// `None` keeps the current pen mode, as for a mouse.
    pub pen_mode: Option<PenMode>,
    pub modifier_keys: HashSet<ModifierKey>,
    pub time: Instant,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CanvasInput {
    Pen(PointerSample),
    Shortcut(ShortcutKey),
    Navigate(Navigation),
}

/// Routes window-wide stylus samples to one canvas. A contact starting on the canvas
/// keeps drawing until it ends, even outside the canvas.
///
/// Fingers pan and pinch-zoom. With `touch_drawing` a single finger draws instead,
/// a second finger ends that stroke and starts a pinch.
#[derive(Debug, Default)]
pub struct PenRouter {
    pub touch_drawing: bool,
    pub pen_recently_active: bool,
    /// Last sample of the drawing contact.
    contact: Option<StylusSample>,
    /// Last position while hover-panning with the secondary stylus button.
    hover_pan: Option<egui::Pos2>,
    buttons_down: HashSet<ShortcutKey>,
    touch: TouchGestures,
}

impl PenRouter {
    pub fn is_drawing(&self) -> bool {
        self.contact.is_some()
    }
    pub fn route(
        &mut self,
        samples: &[StylusSample],
        rect: egui::Rect,
        unobstructed: impl Fn(egui::Pos2) -> bool,
        modifiers: egui::Modifiers,
    ) -> Vec<CanvasInput> {
        let modifier_keys = modifier_keys(modifiers);
        let to_input = |sample: &StylusSample, state| {
            CanvasInput::Pen(PointerSample {
                pos: (sample.pos - rect.min).to_pos2(),
                pressure: sample.pressure.into(),
                state,
                pen_mode: pen_mode(sample.tool),
                modifier_keys: modifier_keys.clone(),
                time: sample.timestamp,
            })
        };
        let mut inputs = Vec::new();
        self.touch.begin_frame();
        for sample in samples {
            let inside = rect.contains(sample.pos) && unobstructed(sample.pos);
            if sample.tool == Tool::Touch {
                self.touch.track(sample, inside);
                if let Some(drawing) = self
                    .contact
                    .take_if(|c| c.tool == Tool::Touch && self.touch.fingers() > 1)
                {
                    tracing::debug!("touch stroke ended by a second finger");
                    inputs.push(to_input(&drawing, PenState::Up));
                }
            }
            if self.route_hover_pan(sample, rect, inside, &mut inputs) {
                continue;
            }
            if matches!(sample.tool, Tool::Pen | Tool::Eraser)
                && sample.phase == Phase::Down
                && let Some(stale) = self.contact.take_if(|c| c.id != sample.id)
            {
                inputs.push(to_input(&stale, PenState::Up));
            }
            self.route_shortcuts(sample, inside, &mut inputs);
            if let Some(state) = self.pen_state(sample, inside) {
                inputs.push(to_input(sample, state));
            }
        }
        // Resting the palm while writing must not move the canvas.
        let writing = self.contact.is_some_and(|c| c.tool != Tool::Touch);
        let min_fingers = if self.touch_drawing { 2 } else { 1 };
        if let Some(navigation) = self.touch.navigation(rect.min, min_fingers)
            && !writing
        {
            inputs.push(CanvasInput::Navigate(navigation));
        }
        inputs
    }

    /// Pans the canvas when moving a hovering stylus with its secondary barrel button held.
    fn route_hover_pan(
        &mut self,
        sample: &StylusSample,
        rect: egui::Rect,
        inside: bool,
        inputs: &mut Vec<CanvasInput>,
    ) -> bool {
        let is_pen = matches!(sample.tool, Tool::Pen | Tool::Eraser);
        if !is_pen {
            return false;
        }
        if sample.phase == Phase::Hover && sample.buttons.barrel_secondary {
            if let Some(prev) = self.hover_pan {
                let delta = sample.pos - prev;
                if delta != egui::Vec2::ZERO {
                    inputs.push(CanvasInput::Navigate(Navigation {
                        pan: delta,
                        zoom_factor: 1.0,
                        zoom_anchor: (sample.pos - rect.min).to_pos2(),
                    }));
                }
                self.hover_pan = Some(sample.pos);
                return true;
            }
            if inside {
                self.hover_pan = Some(sample.pos);
                return true;
            }
        } else {
            self.hover_pan = None;
        }
        false
    }

    fn route_shortcuts(
        &mut self,
        sample: &StylusSample,
        inside: bool,
        inputs: &mut Vec<CanvasInput>,
    ) {
        let middle_is_stylus = sample.buttons.middle
            && (matches!(sample.tool, Tool::Pen | Tool::Eraser) || self.pen_recently_active);
        let buttons = [
            (sample.buttons.barrel, ShortcutKey::StylusPrimaryButton),
            (
                sample.buttons.barrel_secondary || middle_is_stylus,
                ShortcutKey::StylusSecondaryButton,
            ),
            (
                sample.tool == Tool::Mouse && sample.buttons.secondary,
                ShortcutKey::MouseSecondaryButton,
            ),
        ];
        for (pressed, key) in buttons {
            if !pressed {
                self.buttons_down.remove(&key);
            } else if self.buttons_down.insert(key) && inside {
                tracing::debug!("shortcut {key:?}");
                inputs.push(CanvasInput::Shortcut(key));
            }
        }
    }

    fn pen_state(&mut self, sample: &StylusSample, inside: bool) -> Option<PenState> {
        let held = match sample.tool {
            Tool::Mouse => sample.buttons.primary && sample.phase != Phase::Cancel,
            Tool::Pen | Tool::Eraser => matches!(sample.phase, Phase::Down | Phase::Move),
            Tool::Touch => self.touch_drawing && matches!(sample.phase, Phase::Down | Phase::Move),
        };
        if let Some(contact) = self.contact.as_mut().filter(|c| c.id == sample.id) {
            if held {
                *contact = *sample;
                return Some(PenState::Down);
            }
            self.contact = None;
            tracing::debug!(tool = ?sample.tool, phase = ?sample.phase, "contact ended");
            return Some(PenState::Up);
        }
        let single_finger = sample.tool != Tool::Touch || self.touch.fingers() == 1;
        if sample.phase == Phase::Down
            && held
            && !(inside && single_finger && self.contact.is_none())
        {
            tracing::debug!(
                tool = ?sample.tool, pos = ?sample.pos, inside, single_finger,
                other_contact = ?self.contact.map(|c| c.id), "contact ignored"
            );
        }
        if self.contact.is_some() || !inside {
            return None;
        }
        match sample.phase {
            Phase::Down if held && single_finger => {
                self.contact = Some(*sample);
                tracing::debug!(tool = ?sample.tool, pos = ?sample.pos, "contact started");
                Some(PenState::Down)
            }
            Phase::Hover => Some(PenState::Proximity),
            _ => None,
        }
    }
}

fn pen_mode(tool: Tool) -> Option<PenMode> {
    match tool {
        Tool::Pen => Some(PenMode::Pen),
        Tool::Eraser => Some(PenMode::Eraser),
        Tool::Mouse | Tool::Touch => None,
    }
}

pub fn modifier_keys(modifiers: egui::Modifiers) -> HashSet<ModifierKey> {
    [
        (modifiers.shift, ModifierKey::KeyboardShift),
        (modifiers.command, ModifierKey::KeyboardCtrl),
        (modifiers.alt, ModifierKey::KeyboardAlt),
    ]
    .into_iter()
    .filter_map(|(active, key)| active.then_some(key))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Buttons;

    fn rect() -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(100.0, 100.0))
    }

    fn sample(tool: Tool, phase: Phase, x: f32, buttons: Buttons) -> StylusSample {
        StylusSample {
            id: 1,
            pos: egui::pos2(x, 50.0),
            pressure: 0.8,
            tilt: None,
            tool,
            buttons,
            phase,
            timestamp: Instant::now(),
        }
    }

    fn primary() -> Buttons {
        Buttons {
            primary: true,
            ..Buttons::default()
        }
    }

    fn route(router: &mut PenRouter, samples: &[StylusSample]) -> Vec<CanvasInput> {
        router.route(samples, rect(), |_| true, egui::Modifiers::NONE)
    }

    fn states(inputs: &[CanvasInput]) -> Vec<PenState> {
        inputs
            .iter()
            .filter_map(|input| match input {
                CanvasInput::Pen(sample) => Some(sample.state),
                CanvasInput::Shortcut(_) | CanvasInput::Navigate(_) => None,
            })
            .collect()
    }

    #[test]
    fn pen_stroke_continues_outside_until_lifted() {
        let mut router = PenRouter::default();
        let none = Buttons::default();
        let inputs = route(
            &mut router,
            &[
                sample(Tool::Pen, Phase::Hover, 50.0, none),
                sample(Tool::Pen, Phase::Down, 50.0, none),
                sample(Tool::Pen, Phase::Move, 500.0, none),
                sample(Tool::Pen, Phase::Up, 500.0, none),
                sample(Tool::Pen, Phase::Hover, 500.0, none),
            ],
        );
        assert_eq!(
            states(&inputs),
            vec![
                PenState::Proximity,
                PenState::Down,
                PenState::Down,
                PenState::Up
            ]
        );
    }

    #[test]
    fn mouse_draws_with_primary_only() {
        let mut router = PenRouter::default();
        let middle = Buttons {
            middle: true,
            ..Buttons::default()
        };
        assert!(
            states(&route(
                &mut router,
                &[sample(Tool::Mouse, Phase::Down, 50.0, middle)]
            ))
            .is_empty()
        );
        let mut router = PenRouter::default();
        let inputs = route(
            &mut router,
            &[
                sample(Tool::Mouse, Phase::Down, 50.0, primary()),
                sample(Tool::Mouse, Phase::Move, 60.0, Buttons::default()),
            ],
        );
        assert_eq!(states(&inputs), vec![PenState::Down, PenState::Up]);
    }

    #[test]
    fn contacts_starting_outside_or_unhovered_are_ignored() {
        let mut router = PenRouter::default();
        assert!(
            route(
                &mut router,
                &[sample(Tool::Mouse, Phase::Down, 500.0, primary())]
            )
            .is_empty()
        );
        let inside = [sample(Tool::Mouse, Phase::Down, 50.0, primary())];
        assert!(
            router
                .route(&inside, rect(), |_| false, egui::Modifiers::NONE)
                .is_empty()
        );
    }

    #[test]
    fn touch_does_not_draw() {
        let mut router = PenRouter::default();
        let touch = sample(Tool::Touch, Phase::Down, 50.0, Buttons::default());
        assert!(route(&mut router, &[touch]).is_empty());
    }

    #[test]
    fn eraser_tool_selects_eraser_mode_and_maps_to_surface() {
        let mut router = PenRouter::default();
        let inputs = route(
            &mut router,
            &[sample(Tool::Eraser, Phase::Down, 15.0, Buttons::default())],
        );
        let CanvasInput::Pen(pen) = &inputs[0] else {
            panic!("expected a pen sample");
        };
        assert_eq!(pen.pen_mode, Some(PenMode::Eraser));
        assert_eq!(pen.pos, egui::pos2(5.0, 30.0));
    }

    #[test]
    fn buttons_emit_one_shortcut_per_press() {
        let mut router = PenRouter::default();
        let barrel = Buttons {
            barrel: true,
            ..Buttons::default()
        };
        let inputs = route(
            &mut router,
            &[
                sample(Tool::Pen, Phase::Hover, 50.0, barrel),
                sample(Tool::Pen, Phase::Hover, 51.0, barrel),
                sample(Tool::Pen, Phase::Hover, 52.0, Buttons::default()),
                sample(Tool::Pen, Phase::Hover, 53.0, barrel),
            ],
        );
        let shortcuts = inputs
            .iter()
            .filter(|input| **input == CanvasInput::Shortcut(ShortcutKey::StylusPrimaryButton))
            .count();
        assert_eq!(shortcuts, 2);
    }

    fn finger(id: u64, phase: Phase, x: f32, y: f32) -> StylusSample {
        StylusSample {
            id,
            pos: egui::pos2(x, y),
            ..sample(Tool::Touch, phase, 0.0, Buttons::default())
        }
    }

    fn navigations(inputs: &[CanvasInput]) -> Vec<Navigation> {
        inputs
            .iter()
            .filter_map(|input| match input {
                CanvasInput::Navigate(navigation) => Some(*navigation),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn single_finger_pans_without_touch_drawing() {
        let mut router = PenRouter::default();
        assert!(route(&mut router, &[finger(1, Phase::Down, 50.0, 50.0)]).is_empty());
        let inputs = route(&mut router, &[finger(1, Phase::Move, 60.0, 45.0)]);
        assert_eq!(
            navigations(&inputs),
            [Navigation {
                pan: egui::vec2(10.0, -5.0),
                zoom_factor: 1.0,
                zoom_anchor: egui::pos2(50.0, 25.0),
            }]
        );
    }

    #[test]
    fn two_fingers_pinch_zoom() {
        let mut router = PenRouter::default();
        route(
            &mut router,
            &[
                finger(1, Phase::Down, 40.0, 50.0),
                finger(2, Phase::Down, 60.0, 50.0),
            ],
        );
        let inputs = route(
            &mut router,
            &[
                finger(1, Phase::Move, 30.0, 50.0),
                finger(2, Phase::Move, 70.0, 50.0),
            ],
        );
        let [navigation] = navigations(&inputs)[..] else {
            panic!("expected one navigation");
        };
        assert_eq!(navigation.pan, egui::Vec2::ZERO);
        assert_eq!(navigation.zoom_factor, 2.0);
        assert_eq!(navigation.zoom_anchor, egui::pos2(40.0, 30.0));
    }

    #[test]
    fn touch_drawing_draws_with_one_finger_until_a_second_lands() {
        let mut router = PenRouter {
            touch_drawing: true,
            ..PenRouter::default()
        };
        let inputs = route(
            &mut router,
            &[
                finger(1, Phase::Down, 40.0, 50.0),
                finger(1, Phase::Move, 45.0, 50.0),
            ],
        );
        assert_eq!(states(&inputs), [PenState::Down, PenState::Down]);
        assert!(navigations(&inputs).is_empty());
        let inputs = route(
            &mut router,
            &[
                finger(2, Phase::Down, 80.0, 50.0),
                finger(1, Phase::Move, 40.0, 50.0),
                finger(2, Phase::Move, 90.0, 50.0),
            ],
        );
        let CanvasInput::Pen(up) = &inputs[0] else {
            panic!("expected the touch stroke to end");
        };
        assert_eq!((up.state, up.pos), (PenState::Up, egui::pos2(35.0, 30.0)));
        assert_eq!(states(&inputs).len(), 1);
    }

    #[test]
    fn palm_does_not_pan_while_writing() {
        let mut router = PenRouter::default();
        let none = Buttons::default();
        route(
            &mut router,
            &[
                sample(Tool::Pen, Phase::Down, 50.0, none),
                finger(9, Phase::Down, 80.0, 80.0),
            ],
        );
        let inputs = route(&mut router, &[finger(9, Phase::Move, 90.0, 90.0)]);
        assert!(inputs.is_empty());
    }
}
