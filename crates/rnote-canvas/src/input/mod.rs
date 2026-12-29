//! Platform independent stylus, touch and mouse samples.
//!
//! [`StylusInput`] merges the egui event stream (mouse, touch) with native pen sources
//! (Windows Ink) into a single ordered list of [`StylusSample`]s per frame.

mod egui_source;
#[cfg(target_os = "linux")]
mod linux_tablet;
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
    /// Frame statistics logged once per second at debug level.
    stats: (Instant, u32, u32),
    #[cfg(windows)]
    ink: Option<windows_ink::InkSource>,
    #[cfg(target_os = "linux")]
    tablet: Option<linux_tablet::TabletSource>,
}

impl StylusInput {
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(unused_variables))]
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self {
            egui: EguiSource::default(),
            native_pen_ids: HashSet::new(),
            last_native_pen: None,
            stats: (Instant::now(), 0, 0),
            #[cfg(windows)]
            ink: windows_ink::InkSource::attach(cc)
                .inspect_err(|e| tracing::warn!("Windows Ink pen input unavailable: {e:?}"))
                .ok(),
            #[cfg(target_os = "linux")]
            tablet: linux_tablet::TabletSource::attach(cc)
                .inspect_err(|e| tracing::info!("Wayland tablet input unavailable: {e:#}"))
                .ok(),
        }
    }

    /// Pointer events that stand in for the pen on egui widgets when the compositor delivers
    /// the pen only through the tablet protocol. Skipped when real pointer events arrive anyway.
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    pub fn inject_ui_events(&self, raw_input: &mut egui::RawInput) {
        #[cfg(target_os = "linux")]
        if let Some(tablet) = &self.tablet {
            let pending = tablet.ui_events();
            let real_pointer = raw_input.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::Touch { .. }
                )
            });
            if !real_pointer {
                raw_input.events.extend(pending);
            }
        }
    }

    /// Whether pen samples come from a native source with tilt, eraser and barrel button,
    /// instead of egui touch events.
    pub fn has_native_pen(&self) -> bool {
        #[cfg(windows)]
        return self.ink.is_some();
        #[cfg(target_os = "linux")]
        return self.tablet.is_some();
        #[cfg(not(any(windows, target_os = "linux")))]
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
        #[cfg(target_os = "linux")]
        if let Some(tablet) = &mut self.tablet {
            tablet.drain(ctx, &mut samples);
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
        self.stats.1 += 1;
        self.stats.2 += native_count as u32;
        if self.stats.0.elapsed() >= Duration::from_secs(1) {
            tracing::debug!(
                target: "rnote::input::stats",
                frames = self.stats.1,
                native_samples = self.stats.2,
                "per second"
            );
            self.stats = (Instant::now(), 0, 0);
        }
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
                    // Whatever egui derived from the same pen (emulated mouse, or emulated touch
                    // read as a pen) duplicates the native samples and fights them for the contact.
                    || !matches!(s.tool, Tool::Mouse | Tool::Pen | Tool::Eraser)
                    || s.buttons.middle
                    || matches!(s.phase, Phase::Up | Phase::Cancel);
                idx += 1;
                keep
            });
        }
        samples
    }
}
