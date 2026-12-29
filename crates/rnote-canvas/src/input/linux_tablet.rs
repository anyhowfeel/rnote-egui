//! Wayland tablet input via `zwp_tablet_v2`.
//!
//! winit 0.30 has no tablet support: on Wayland a pen is either invisible to the app (when the
//! compositor only talks `zwp_tablet_v2`, as with OpenTabletDriver's artist mode) or shows up as
//! a plain mouse without pressure, tilt, eraser or barrel buttons. This source binds the tablet
//! protocol on winit's own `wl_display`, on a separate event queue which the UI thread dispatches
//! once per frame, and turns tool frames into the same [`StylusSample`]s the Windows Ink source
//! produces.
//!
//! A client that binds the tablet protocol usually stops getting emulated pointer events from
//! the compositor, so the UI (toolbars, menus) would not react to the pen. Pen motion and tip
//! contact are therefore also queued as plain egui pointer events, see [`TabletSource::ui_events`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{Context as _, bail};
use eframe::egui::{self, vec2};
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, event_created_child};
use wayland_protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::ZwpTabletManagerV2,
    zwp_tablet_pad_group_v2::{self, ZwpTabletPadGroupV2},
    zwp_tablet_pad_ring_v2::ZwpTabletPadRingV2,
    zwp_tablet_pad_strip_v2::ZwpTabletPadStripV2,
    zwp_tablet_pad_v2::{self, ZwpTabletPadV2},
    zwp_tablet_seat_v2::{self, ZwpTabletSeatV2},
    zwp_tablet_tool_v2::{self, ZwpTabletToolV2},
    zwp_tablet_v2::{self, ZwpTabletV2},
};

use super::{Buttons, DEFAULT_PRESSURE, Phase, StylusSample, Tool};

/// Linux evdev codes of the two pen side buttons, as sent by `zwp_tablet_tool_v2.button`.
const BTN_STYLUS: u32 = 0x14b;
const BTN_STYLUS2: u32 = 0x14c;
/// Offset keeping tool ids clear of touch ids and the mouse id.
const TOOL_ID_BASE: u64 = 0x7000_0000;
const MAX_PRESSURE: f32 = 65535.0;
/// A pen button release is only believed after this long without a new press. Some tablets
/// (and drivers) make a held button flip on its own every 150 ms to 1 s, which would keep
/// restarting the hover pan.
const BUTTON_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(40);

pub(super) struct TabletSource {
    conn: Connection,
    queue: wayland_client::EventQueue<State>,
    state: State,
    rx: Receiver<StylusSample>,
    ui_events: Arc<Mutex<Vec<egui::Event>>>,
    /// `native_pixels_per_point / pixels_per_point` as f32 bits, Wayland reports logical pixels.
    scale: Arc<AtomicU32>,
    stats_at: Instant,
    _seat: wl_seat::WlSeat,
    _manager: ZwpTabletManagerV2,
}

impl TabletSource {
    pub(super) fn attach(cc: &eframe::CreationContext<'_>) -> anyhow::Result<Self> {
        let RawDisplayHandle::Wayland(handle) =
            cc.display_handle().context("display handle")?.as_raw()
        else {
            bail!("not a Wayland display");
        };
        // SAFETY: winit owns this wl_display for the whole lifetime of the process and it is a
        // libwayland (client_system) display. The foreign backend never closes it.
        let backend = unsafe { Backend::from_foreign_display(handle.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<State>(&conn).context("registry")?;
        let qh = queue.handle();
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).context("wl_seat")?;
        let manager: ZwpTabletManagerV2 = globals
            .bind(&qh, 1..=1, ())
            .context("compositor has no zwp_tablet_manager_v2")?;
        manager.get_tablet_seat(&seat, &qh, ());

        let (tx, rx) = mpsc::channel();
        let ui_events = Arc::new(Mutex::new(Vec::new()));
        let scale = Arc::new(AtomicU32::new(1.0_f32.to_bits()));
        let state = State {
            tx,
            ui_events: ui_events.clone(),
            scale: scale.clone(),
            tools: HashMap::new(),
            tablet_names: HashMap::new(),
            enter_counter: 0,
            clock: None,
            cadence: Cadence::default(),
        };
        tracing::info!("Wayland tablet protocol attached");
        Ok(Self {
            conn,
            queue,
            state,
            rx,
            ui_events,
            scale,
            stats_at: Instant::now(),
            _seat: seat,
            _manager: manager,
        })
    }

    /// Dispatches the tablet events already queued, on the UI thread: a separate reader thread
    /// starved or overflowed the shared connection.
    ///
    /// winit does not wake up for tablet events (it does not know them), so while a pen is in
    /// range, and at a low rate otherwise, frames are requested to keep polling.
    pub(super) fn drain(&mut self, ctx: &egui::Context, out: &mut Vec<StylusSample>) {
        let _ = self.conn.flush();
        // No explicit socket read here: winit and the Vulkan driver both read the shared
        // connection, and libwayland hands our events to our queue. Reading ourselves could
        // block on their pending reads and freeze the frame (the window never appeared).
        if let Err(e) = self.queue.dispatch_pending(&mut self.state) {
            tracing::warn!("Wayland tablet dispatch failed: {e}");
        }
        self.state.expire_buttons();
        let active = self.state.tools.values().any(|t| t.in_proximity);
        if self.stats_at.elapsed() >= std::time::Duration::from_secs(1) {
            self.stats_at = Instant::now();
            let mut gaps = std::mem::take(&mut self.state.cadence.gaps);
            if !gaps.is_empty() {
                gaps.sort_unstable();
                let n = gaps.len();
                tracing::debug!(
                    target: "rnote::input::cadence",
                    events = n,
                    median_ms = gaps[n / 2],
                    p90_ms = gaps[n * 9 / 10],
                    max_ms = gaps[n - 1],
                    over_12ms = gaps.iter().filter(|g| **g > 12).count(),
                    "compositor event gaps"
                );
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(if active {
            2
        } else if self.state.tablet_names.is_empty() {
            // Only watching for a tablet to be plugged in.
            1000
        } else {
            100
        }));
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        let scale = native / ctx.pixels_per_point();
        self.scale.store(scale.to_bits(), Ordering::Relaxed);
        out.extend(self.rx.try_iter().map(|mut sample| {
            sample.pos = (sample.pos.to_vec2() * scale).to_pos2();
            sample
        }));
    }

    /// Pointer events for egui widgets, to be appended to the next frame's raw input.
    pub(super) fn ui_events(&self) -> Vec<egui::Event> {
        std::mem::take(&mut *self.ui_events.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[derive(Debug)]
struct ToolState {
    tool: Tool,
    has_pressure: bool,
    has_tilt: bool,
    in_proximity: bool,
    down: bool,
    /// Whether the last emitted sample was in contact.
    reported_down: bool,
    pos: (f64, f64),
    pressure: f32,
    tilt: (f32, f32),
    stylus: bool,
    stylus2: bool,
    /// Releases waiting out [`BUTTON_DEBOUNCE`] before they take effect.
    stylus_released: Option<Instant>,
    stylus2_released: Option<Instant>,
    last_flags: (bool, bool),
    /// Higher wins when several tablets report the same physical pen.
    rank: u8,
    /// Order of proximity entry, earlier wins between equal ranks.
    entered: u64,
}

impl ToolState {
    fn new() -> Self {
        Self {
            tool: Tool::Pen,
            has_pressure: false,
            has_tilt: false,
            in_proximity: false,
            down: false,
            reported_down: false,
            pos: (0.0, 0.0),
            pressure: 0.0,
            tilt: (0.0, 0.0),
            stylus: false,
            stylus2: false,
            stylus_released: None,
            stylus2_released: None,
            last_flags: (false, false),
            rank: 0,
            entered: 0,
        }
    }

    fn sample(&mut self, id: u64, phase: Phase) -> StylusSample {
        let contact = matches!(phase, Phase::Down | Phase::Move);
        let pressure = match (contact, self.has_pressure) {
            (false, _) => 0.0,
            (true, true) => self.pressure.clamp(0.0, 1.0),
            (true, false) => DEFAULT_PRESSURE,
        };
        // As on Windows, button 1 is the primary stylus shortcut (the eraser by default) while the
        // pen touches the tablet, and pans the canvas while it hovers. Button 2 is the secondary
        // shortcut (the selector by default) and never pans, so it only counts once drawing.
        let hover = !contact;
        StylusSample {
            id,
            pos: egui::pos2(self.pos.0 as f32, self.pos.1 as f32),
            pressure,
            tilt: self.has_tilt.then(|| vec2(self.tilt.0, self.tilt.1)),
            tool: self.tool,
            buttons: Buttons {
                barrel: self.stylus && !hover,
                barrel_secondary: (self.stylus && hover) || (self.stylus2 && !hover),
                ..Buttons::default()
            },
            phase,
            timestamp: Instant::now(),
        }
    }
}

struct State {
    tx: Sender<StylusSample>,
    ui_events: Arc<Mutex<Vec<egui::Event>>>,
    scale: Arc<AtomicU32>,
    tools: HashMap<ObjectId, ToolState>,
    tablet_names: HashMap<ObjectId, String>,
    enter_counter: u64,
    /// Compositor time (ms) of a frame and the local instant it was first seen at.
    clock: Option<(u32, Instant)>,
    /// Cadence of the compositor frame times, reported once a second.
    cadence: Cadence,
}

#[derive(Default)]
struct Cadence {
    last_ms: Option<u32>,
    gaps: Vec<u32>,
}

impl State {
    /// Converts the compositor's millisecond frame time into a local instant. Events are
    /// dispatched in batches, so `Instant::now()` would bunch them up.
    fn instant_at(&mut self, time_ms: u32) -> Instant {
        let now = Instant::now();
        let (base_ms, base) = *self.clock.get_or_insert((time_ms, now));
        let delta = i64::from(time_ms.wrapping_sub(base_ms) as i32);
        let instant = if delta >= 0 {
            base + std::time::Duration::from_millis(delta as u64)
        } else {
            base - std::time::Duration::from_millis(delta.unsigned_abs())
        };
        // Re-anchor when the two clocks drifted apart (or after a long pause).
        if instant > now || now.duration_since(instant) > std::time::Duration::from_millis(250) {
            self.clock = Some((time_ms, now));
            return now;
        }
        instant
    }

    fn ui_pos(&self, pos: egui::Pos2) -> egui::Pos2 {
        (pos.to_vec2() * f32::from_bits(self.scale.load(Ordering::Relaxed))).to_pos2()
    }

    /// Emits the sample for the state accumulated since the last `frame` event.
    fn frame(&mut self, tool_id: &ObjectId, time_ms: u32) {
        let timestamp = self.instant_at(time_ms);
        if let Some(last) = self.cadence.last_ms.replace(time_ms) {
            self.cadence.gaps.push(time_ms.wrapping_sub(last));
        }
        self.emit_tool(tool_id, timestamp);
    }

    /// Applies button releases that outlived [`BUTTON_DEBOUNCE`], emitting a sample for the
    /// tools whose buttons changed (a release produces no compositor frame by itself).
    fn expire_buttons(&mut self) {
        let now = Instant::now();
        let expired: Vec<ObjectId> = self
            .tools
            .iter_mut()
            .filter_map(|(id, tool)| {
                let mut changed = false;
                for (flag, released) in [
                    (&mut tool.stylus, &mut tool.stylus_released),
                    (&mut tool.stylus2, &mut tool.stylus2_released),
                ] {
                    if released.is_some_and(|t| now.duration_since(t) >= BUTTON_DEBOUNCE) {
                        *flag = false;
                        *released = None;
                        changed = true;
                    }
                }
                changed.then(|| id.clone())
            })
            .collect();
        for id in expired {
            self.emit_tool(&id, now);
        }
    }

    fn emit_tool(&mut self, tool_id: &ObjectId, timestamp: Instant) {
        let Some(state) = self.tools.get_mut(tool_id) else {
            return;
        };
        if !state.in_proximity {
            return;
        }
        // The compositor can expose one physical pen through several tablets (e.g. the
        // OpenTabletDriver virtual device and the raw hardware one), each with its own mapping.
        // Only follow one of them, otherwise every stroke is drawn twice.
        let me = (std::cmp::Reverse(state.rank), state.entered);
        if self.tools.iter().any(|(other_id, other)| {
            other_id != tool_id
                && other.in_proximity
                && (std::cmp::Reverse(other.rank), other.entered) < me
        }) {
            return;
        }
        let Some(state) = self.tools.get_mut(tool_id) else {
            return;
        };
        let id = TOOL_ID_BASE + u64::from(tool_id.protocol_id());
        let phase = match (state.reported_down, state.down) {
            (false, true) => Phase::Down,
            (true, true) => Phase::Move,
            (true, false) => Phase::Up,
            (false, false) => Phase::Hover,
        };
        state.reported_down = state.down;
        let mut sample = state.sample(id, phase);
        sample.timestamp = timestamp;
        let flags = (sample.buttons.barrel, sample.buttons.barrel_secondary);
        if state.last_flags != flags {
            tracing::debug!(
                target: "rnote::input::buttons",
                ?phase, barrel = flags.0, barrel_secondary = flags.1,
                stylus = state.stylus, stylus2 = state.stylus2,
                "sample buttons changed"
            );
            state.last_flags = flags;
        }
        let pos = self.ui_pos(sample.pos);
        let mut events = vec![egui::Event::PointerMoved(pos)];
        match phase {
            Phase::Down | Phase::Up => events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: phase == Phase::Down,
                modifiers: egui::Modifiers::NONE,
            }),
            _ => {}
        }
        let _ = self.tx.send(sample);
        self.ui_events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(events);
    }

    fn proximity_out(&mut self, tool_id: &ObjectId) {
        let Some(state) = self.tools.get_mut(tool_id) else {
            return;
        };
        let was_down = state.reported_down;
        state.in_proximity = false;
        state.down = false;
        state.reported_down = false;
        state.stylus = false;
        state.stylus2 = false;
        state.stylus_released = None;
        state.stylus2_released = None;
        let id = TOOL_ID_BASE + u64::from(tool_id.protocol_id());
        let sample = state.sample(id, if was_down { Phase::Up } else { Phase::Cancel });
        let pos = self.ui_pos(sample.pos);
        let mut events = Vec::new();
        if was_down {
            events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        events.push(egui::Event::PointerGone);
        let _ = self.tx.send(sample);
        self.ui_events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(events);
    }
}

impl Dispatch<ZwpTabletToolV2, ()> for State {
    fn event(
        state: &mut Self,
        tool: &ZwpTabletToolV2,
        event: zwp_tablet_tool_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_tablet_tool_v2::Event;
        let key = tool.id();
        let entry = state
            .tools
            .entry(key.clone())
            .or_insert_with(ToolState::new);
        match event {
            Event::Type { tool_type } => {
                entry.tool = match tool_type {
                    WEnum::Value(zwp_tablet_tool_v2::Type::Eraser) => Tool::Eraser,
                    _ => Tool::Pen,
                };
            }
            Event::Capability { capability } => match capability {
                WEnum::Value(zwp_tablet_tool_v2::Capability::Pressure) => entry.has_pressure = true,
                WEnum::Value(zwp_tablet_tool_v2::Capability::Tilt) => entry.has_tilt = true,
                _ => {}
            },
            Event::ProximityIn { tablet, .. } => {
                let name = state
                    .tablet_names
                    .get(&tablet.id())
                    .cloned()
                    .unwrap_or_default();
                state.enter_counter += 1;
                let entry = state.tools.get_mut(&key).expect("inserted above");
                entry.in_proximity = true;
                entry.entered = state.enter_counter;
                entry.rank = u8::from(name.to_lowercase().contains("opentabletdriver"));
                tracing::info!(tablet = %name, tool = ?entry.tool, rank = entry.rank, "pen entered proximity");
            }
            Event::ProximityOut => state.proximity_out(&key),
            Event::Down { .. } => entry.down = true,
            Event::Up => entry.down = false,
            Event::Motion { x, y } => entry.pos = (x, y),
            Event::Pressure { pressure } => entry.pressure = pressure as f32 / MAX_PRESSURE,
            Event::Tilt { tilt_x, tilt_y } => entry.tilt = (tilt_x as f32, tilt_y as f32),
            Event::Button {
                button,
                state: button_state,
                ..
            } => {
                let pressed = matches!(
                    button_state,
                    WEnum::Value(zwp_tablet_tool_v2::ButtonState::Pressed)
                );
                tracing::debug!(target: "rnote::input::buttons", button, pressed, "tool button event");
                let now = Instant::now();
                match button {
                    BTN_STYLUS if pressed => {
                        entry.stylus = true;
                        entry.stylus_released = None;
                    }
                    BTN_STYLUS => entry.stylus_released = Some(now),
                    BTN_STYLUS2 if pressed => {
                        entry.stylus2 = true;
                        entry.stylus2_released = None;
                    }
                    BTN_STYLUS2 => entry.stylus2_released = Some(now),
                    _ => {}
                }
            }
            Event::Frame { time } => state.frame(&key, time),
            Event::Removed => {
                state.tools.remove(&key);
                tool.destroy();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwpTabletSeatV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpTabletSeatV2,
        _: zwp_tablet_seat_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(State, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
        zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE => (ZwpTabletPadV2, ()),
    ]);
}

impl Dispatch<ZwpTabletV2, ()> for State {
    fn event(
        state: &mut Self,
        tablet: &ZwpTabletV2,
        event: zwp_tablet_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zwp_tablet_v2::Event::Name { name } = event {
            tracing::info!(%name, "tablet found");
            state.tablet_names.insert(tablet.id(), name);
        }
    }
}

impl Dispatch<ZwpTabletPadV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpTabletPadV2,
        _: zwp_tablet_pad_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(State, ZwpTabletPadV2, [
        zwp_tablet_pad_v2::EVT_GROUP_OPCODE => (ZwpTabletPadGroupV2, ()),
    ]);
}

impl Dispatch<ZwpTabletPadGroupV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpTabletPadGroupV2,
        _: zwp_tablet_pad_group_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }

    event_created_child!(State, ZwpTabletPadGroupV2, [
        zwp_tablet_pad_group_v2::EVT_RING_OPCODE => (ZwpTabletPadRingV2, ()),
        zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE => (ZwpTabletPadStripV2, ()),
    ]);
}

macro_rules! ignore_events {
    ($($proxy:ty),*) => {$(
        impl Dispatch<$proxy, ()> for State {
            fn event(
                _: &mut Self,
                _: &$proxy,
                _: <$proxy as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )*};
}

ignore_events!(
    wl_seat::WlSeat,
    ZwpTabletManagerV2,
    ZwpTabletPadRingV2,
    ZwpTabletPadStripV2
);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_one_pans_while_hovering_and_erases_in_contact_button_two_never_pans() {
        let mut tool = ToolState::new();
        tool.has_pressure = true;
        tool.stylus = true;
        let hover = tool.sample(1, Phase::Hover);
        assert!(hover.buttons.barrel_secondary && !hover.buttons.barrel);
        let drawing = tool.sample(1, Phase::Move);
        assert!(drawing.buttons.barrel && !drawing.buttons.barrel_secondary);
        tool.stylus = false;
        tool.stylus2 = true;
        let hover = tool.sample(1, Phase::Hover);
        assert!(!hover.buttons.barrel_secondary && !hover.buttons.barrel);
        let drawing = tool.sample(1, Phase::Move);
        assert!(drawing.buttons.barrel_secondary && !drawing.buttons.barrel);
    }

    #[test]
    fn hover_has_no_pressure_and_contact_without_sensor_uses_the_default() {
        let mut tool = ToolState::new();
        tool.pressure = 0.9;
        assert_eq!(tool.sample(1, Phase::Hover).pressure, 0.0);
        assert_eq!(tool.sample(1, Phase::Down).pressure, DEFAULT_PRESSURE);
        tool.has_pressure = true;
        assert_eq!(tool.sample(1, Phase::Move).pressure, 0.9);
    }
}
