use std::collections::HashSet;
use std::time::Instant;

use eframe::egui::{self, Event, PointerButton, TouchPhase};

use super::{Buttons, DEFAULT_PRESSURE, Phase, StylusSample, Tool};

const MOUSE_ID: u64 = u64::MAX;

/// Turns egui mouse and touch events into samples.
///
/// egui-winit follows every touch event with emulated pointer events; those are skipped,
/// so a touch never shows up a second time as mouse.
#[derive(Debug, Default)]
pub(super) struct EguiSource {
    mouse: Buttons,
    mouse_pos: egui::Pos2,
    /// Touch ids currently in contact.
    contacts: HashSet<u64>,
    /// Touch ids identified as pen. Pen ids are stable per device, so this stays small.
    pens: HashSet<u64>,
}

impl EguiSource {
    pub(super) fn process(
        &mut self,
        events: &[Event],
        timestamp: Instant,
        ignored_touch_ids: &HashSet<u64>,
        out: &mut Vec<StylusSample>,
    ) {
        let mut after_touch = false;
        for event in events {
            match event {
                Event::Touch {
                    id,
                    phase,
                    pos,
                    force,
                    ..
                } => {
                    after_touch = true;
                    if !ignored_touch_ids.contains(&id.0) {
                        let (tool, phase) = self.classify_touch(id.0, *phase, *force);
                        out.push(StylusSample {
                            id: id.0,
                            pos: *pos,
                            pressure: force.unwrap_or(DEFAULT_PRESSURE),
                            tilt: None,
                            tool,
                            buttons: Buttons::default(),
                            phase,
                            timestamp,
                        });
                    }
                }
                Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone
                    if after_touch => {}
                Event::PointerMoved(pos) => {
                    self.mouse_pos = *pos;
                    let phase = if self.mouse.any_mouse() {
                        Phase::Move
                    } else {
                        Phase::Hover
                    };
                    out.push(self.mouse_sample(phase, timestamp));
                }
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    let was_down = self.mouse.any_mouse();
                    self.mouse_pos = *pos;
                    match button {
                        PointerButton::Primary => self.mouse.primary = *pressed,
                        PointerButton::Secondary => self.mouse.secondary = *pressed,
                        PointerButton::Middle => self.mouse.middle = *pressed,
                        PointerButton::Extra1 | PointerButton::Extra2 => continue,
                    }
                    let phase = match (was_down, self.mouse.any_mouse()) {
                        (false, true) => Phase::Down,
                        (true, false) => Phase::Up,
                        _ => Phase::Move,
                    };
                    out.push(self.mouse_sample(phase, timestamp));
                }
                Event::PointerGone => {
                    if self.mouse.any_mouse() {
                        self.mouse = Buttons::default();
                        out.push(self.mouse_sample(Phase::Cancel, timestamp));
                    }
                }
                _ => after_touch = false,
            }
        }
    }

    /// winit reports a pen without a native source as touch. Unlike a finger it moves without
    /// a start while hovering and reports pressure, so those ids are treated as pen
    /// (without tilt, eraser or barrel button).
    fn classify_touch(&mut self, id: u64, phase: TouchPhase, force: Option<f32>) -> (Tool, Phase) {
        let phase = match phase {
            TouchPhase::Start => {
                self.contacts.insert(id);
                if force.is_some() {
                    self.pens.insert(id);
                }
                Phase::Down
            }
            TouchPhase::Move if !self.contacts.contains(&id) => {
                self.pens.insert(id);
                Phase::Hover
            }
            TouchPhase::Move => Phase::Move,
            TouchPhase::End | TouchPhase::Cancel => {
                self.contacts.remove(&id);
                if phase == TouchPhase::End {
                    Phase::Up
                } else {
                    Phase::Cancel
                }
            }
        };
        let tool = if self.pens.contains(&id) {
            Tool::Pen
        } else {
            Tool::Touch
        };
        (tool, phase)
    }

    fn mouse_sample(&self, phase: Phase, timestamp: Instant) -> StylusSample {
        StylusSample {
            id: MOUSE_ID,
            pos: self.mouse_pos,
            pressure: DEFAULT_PRESSURE,
            tilt: None,
            tool: Tool::Mouse,
            buttons: self.mouse,
            phase,
            timestamp,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, Pos2, TouchDeviceId, TouchId, pos2};

    fn button(button: PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos: pos2(1.0, 2.0),
            button,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn touch(id: u64, phase: TouchPhase, force: Option<f32>) -> Event {
        Event::Touch {
            device_id: TouchDeviceId(0),
            id: TouchId(id),
            phase,
            pos: pos2(3.0, 4.0),
            force,
        }
    }

    fn run(source: &mut EguiSource, events: &[Event], ignored: &[u64]) -> Vec<StylusSample> {
        let mut out = Vec::new();
        let ignored = ignored.iter().copied().collect();
        source.process(events, Instant::now(), &ignored, &mut out);
        out
    }

    fn phases(samples: &[StylusSample]) -> Vec<Phase> {
        samples.iter().map(|s| s.phase).collect()
    }

    #[test]
    fn mouse_phases_follow_buttons() {
        let mut source = EguiSource::default();
        let samples = run(
            &mut source,
            &[
                Event::PointerMoved(pos2(0.0, 0.0)),
                button(PointerButton::Primary, true),
                Event::PointerMoved(pos2(5.0, 5.0)),
                button(PointerButton::Secondary, true),
                button(PointerButton::Primary, false),
                button(PointerButton::Secondary, false),
            ],
            &[],
        );
        assert_eq!(
            phases(&samples),
            [
                Phase::Hover,
                Phase::Down,
                Phase::Move,
                Phase::Move,
                Phase::Move,
                Phase::Up
            ]
        );
        assert!(samples[3].buttons.primary && samples[3].buttons.secondary);
        assert_eq!(samples[2].pos, Pos2::new(5.0, 5.0));
        assert!(samples.iter().all(|s| s.tool == Tool::Mouse));
    }

    #[test]
    fn mouse_state_persists_across_frames() {
        let mut source = EguiSource::default();
        run(&mut source, &[button(PointerButton::Primary, true)], &[]);
        let samples = run(&mut source, &[Event::PointerMoved(pos2(1.0, 1.0))], &[]);
        assert_eq!(phases(&samples), [Phase::Move]);
    }

    #[test]
    fn pointer_gone_cancels_drag_only() {
        let mut source = EguiSource::default();
        assert!(run(&mut source, &[Event::PointerGone], &[]).is_empty());
        let samples = run(
            &mut source,
            &[button(PointerButton::Primary, true), Event::PointerGone],
            &[],
        );
        assert_eq!(phases(&samples), [Phase::Down, Phase::Cancel]);
        assert!(!samples[1].buttons.any_mouse());
    }

    #[test]
    fn touch_emulated_pointer_events_are_skipped() {
        let mut source = EguiSource::default();
        let samples = run(
            &mut source,
            &[
                touch(7, TouchPhase::Start, None),
                Event::PointerMoved(pos2(3.0, 4.0)),
                button(PointerButton::Primary, true),
                touch(7, TouchPhase::End, None),
                button(PointerButton::Primary, false),
                Event::PointerGone,
            ],
            &[],
        );
        assert_eq!(phases(&samples), [Phase::Down, Phase::Up]);
        assert!(samples.iter().all(|s| s.tool == Tool::Touch && s.id == 7));
        assert!(!source.mouse.any_mouse());
    }

    #[test]
    fn hovering_or_pressure_reporting_touches_are_pens() {
        let mut source = EguiSource::default();
        let samples = run(
            &mut source,
            &[
                touch(2, TouchPhase::Move, None),
                touch(2, TouchPhase::Start, None),
                touch(2, TouchPhase::Move, Some(0.3)),
                touch(2, TouchPhase::End, None),
                touch(2, TouchPhase::Move, None),
                touch(5, TouchPhase::Start, Some(0.7)),
                touch(6, TouchPhase::Start, None),
            ],
            &[],
        );
        let tools: Vec<_> = samples.iter().map(|s| (s.tool, s.phase)).collect();
        assert_eq!(
            tools,
            [
                (Tool::Pen, Phase::Hover),
                (Tool::Pen, Phase::Down),
                (Tool::Pen, Phase::Move),
                (Tool::Pen, Phase::Up),
                (Tool::Pen, Phase::Hover),
                (Tool::Pen, Phase::Down),
                (Tool::Touch, Phase::Down),
            ]
        );
        assert_eq!(samples[2].pressure, 0.3);
    }

    #[test]
    fn mouse_after_unrelated_event_is_not_emulated() {
        let mut source = EguiSource::default();
        let samples = run(
            &mut source,
            &[
                touch(1, TouchPhase::Move, None),
                Event::WindowFocused(true),
                Event::PointerMoved(pos2(0.0, 0.0)),
            ],
            &[],
        );
        assert_eq!(samples.last().map(|s| s.tool), Some(Tool::Mouse));
    }

    #[test]
    fn ignored_touch_ids_are_dropped_with_their_emulation() {
        let mut source = EguiSource::default();
        let samples = run(
            &mut source,
            &[
                touch(3, TouchPhase::Start, Some(0.5)),
                Event::PointerMoved(pos2(3.0, 4.0)),
                button(PointerButton::Primary, true),
            ],
            &[3],
        );
        assert!(samples.is_empty());
    }
}
