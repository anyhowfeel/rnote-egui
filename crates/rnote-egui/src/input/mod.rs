//! Platform independent stylus, touch and mouse samples.
//!
//! [`StylusInput`] merges the egui event stream (mouse, touch) with native pen sources
//! (Windows Ink) into a single ordered list of [`StylusSample`]s per frame.

mod egui_source;
#[cfg(windows)]
mod windows_ink;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use eframe::egui;

use egui_source::EguiSource;

/// Window during which mouse events synthesized from native pen input are suppressed on the canvas.
const NATIVE_PEN_MOUSE_COOLDOWN: Duration = Duration::from_millis(150);

/// Used for devices that do not report pressure.
pub const DEFAULT_PRESSURE: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Pen,
    /// The eraser tip of the pen, or an inverted pen.
    Eraser,
    Touch,
    Mouse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
    /// In range but not in contact (pen hover, mouse move without buttons).
    Hover,
    Cancel,
}

/// `primary`, `secondary` and `middle` are mouse buttons, `barrel` and `barrel_secondary` are pen side buttons.
/// Pen and touch contact is expressed by [`Phase`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buttons {
    pub primary: bool,
    pub secondary: bool,
    pub middle: bool,
    pub barrel: bool,
    pub barrel_secondary: bool,
}

impl Buttons {
    pub fn any_mouse(self) -> bool {
        self.primary || self.secondary || self.middle
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StylusSample {
    /// Pointer id, stable from down to up. Distinguishes multiple touches.
    pub id: u64,
    /// Logical egui points, relative to the window content area.
    pub pos: egui::Pos2,
    /// `0.0..=1.0`, [`DEFAULT_PRESSURE`] when the device has no pressure sensor.
    pub pressure: f32,
    /// Degrees in `-90.0..=90.0`, positive x tilts to the right, positive y towards the user.
    pub tilt: Option<egui::Vec2>,
    pub tool: Tool,
    pub buttons: Buttons,
    pub phase: Phase,
    pub timestamp: Instant,
}

/// Owns all input sources of one window. Call [`StylusInput::poll`] once per frame.
pub struct StylusInput {
    egui: EguiSource,
    /// Pointer ids delivered by a native source, their egui touch duplicates are dropped.
    native_pen_ids: HashSet<u64>,
    last_native_pen: Option<Instant>,
    #[cfg(windows)]
    ink: Option<windows_ink::InkSource>,
}

impl StylusInput {
    #[cfg_attr(not(windows), allow(unused_variables))]
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            egui: EguiSource::default(),
            native_pen_ids: HashSet::new(),
            last_native_pen: None,
            #[cfg(windows)]
            ink: windows_ink::InkSource::attach(cc)
                .inspect_err(|e| tracing::warn!("Windows Ink pen input unavailable: {e:?}"))
                .ok(),
        }
    }

    /// Whether pen samples come from a native source with tilt, eraser and barrel button,
    /// instead of egui touch events.
    pub fn has_native_pen(&self) -> bool {
        #[cfg(windows)]
        return self.ink.is_some();
        #[cfg(not(windows))]
        false
    }

    /// Whether a native pen sample was received recently (used to distinguish a stylus
    /// side button mapped to middle-click from a physical mouse middle-click).
    pub fn pen_recently_active(&self) -> bool {
        self.last_native_pen
            .is_some_and(|t| t.elapsed() < Duration::from_millis(600))
    }

    /// Native pen samples come first since they carry exact timestamps,
    /// egui samples are stamped with the poll time.
    pub fn poll(&mut self, ctx: &egui::Context) -> Vec<StylusSample> {
        let mut samples: Vec<StylusSample> = Vec::new();
        #[cfg(windows)]
        if let Some(ink) = &self.ink {
            ink.drain(ctx.pixels_per_point(), &mut samples);
        }
        let now = Instant::now();
        let middle_down = ctx.input(|i| i.pointer.button_down(egui::PointerButton::Middle));
        if !samples.is_empty() {
            if middle_down {
                for sample in &mut samples {
                    sample.buttons.middle = true;
                }
            }
            self.native_pen_ids.extend(samples.iter().map(|s| s.id));
            self.last_native_pen = Some(now);
        }
        let native_count = samples.len();
        ctx.input(|i| {
            self.egui
                .process(&i.events, now, &self.native_pen_ids, &mut samples)
        });
        if self
            .last_native_pen
            .is_some_and(|t| now.saturating_duration_since(t) < NATIVE_PEN_MOUSE_COOLDOWN)
        {
            let mut idx = 0;
            samples.retain(|s| {
                let keep = idx < native_count
                    || s.tool != Tool::Mouse
                    || s.buttons.middle
                    || matches!(s.phase, Phase::Up | Phase::Cancel);
                idx += 1;
                keep
            });
        }
        samples
    }
}
