//! Windows Ink pen input via `WM_POINTER` messages.
//!
//! winit 0.30 turns pen pointer messages into touch events that only carry pressure (and the
//! current pressure for every coalesced sample). This source subclasses the eframe window and
//! reads the full `POINTER_PEN_INFO` history: per-sample pressure, tilt, eraser and barrel button.
//! Messages are passed on unchanged, so egui still sees the pen as touch and its UI stays usable.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use eframe::egui::{self, pos2, vec2};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::UI::Controls::{
    FEEDBACK_PEN_BARRELVISUALIZATION, FEEDBACK_PEN_DOUBLETAP, FEEDBACK_PEN_PRESSANDHOLD,
    FEEDBACK_PEN_RIGHTTAP, FEEDBACK_PEN_TAP, SetWindowFeedbackSetting,
};
use windows_sys::Win32::UI::Input::Pointer::{
    GetPointerDeviceRects, GetPointerPenInfo, GetPointerPenInfoHistory, GetPointerType,
    POINTER_FLAG_CANCELED, POINTER_FLAG_DOWN, POINTER_FLAG_FIFTHBUTTON, POINTER_FLAG_FIRSTBUTTON,
    POINTER_FLAG_FOURTHBUTTON, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE,
    POINTER_FLAG_SECONDBUTTON, POINTER_FLAG_THIRDBUTTON, POINTER_FLAG_UP, POINTER_PEN_INFO,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetMessageExtraInfo, PEN_FLAG_BARREL, PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE,
    PEN_MASK_TILT_X, PEN_MASK_TILT_Y, PT_PEN, WM_ACTIVATE, WM_LBUTTONDOWN, WM_NCDESTROY,
    WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERLEAVE, WM_POINTERUP, WM_POINTERUPDATE,
};

use super::{Buttons, DEFAULT_PRESSURE, Phase, StylusSample, Tool};

const SUBCLASS_ID: usize = 0x524e_4f54;
const MAX_PRESSURE: f32 = 1024.0;
/// Upper bound for the distance between the integer pixel location and the himetric derived one.
/// Larger deviations mean the device rects do not describe the mapping, e.g. with custom tablet areas.
const MAX_SUBPIXEL_DEVIATION: f64 = 1.5;

pub(super) struct InkSource {
    rx: Receiver<StylusSample>,
}

impl InkSource {
    pub(super) fn attach(cc: &eframe::CreationContext<'_>) -> anyhow::Result<Self> {
        let RawWindowHandle::Win32(handle) = cc.window_handle().context("window handle")?.as_raw()
        else {
            bail!("not a Win32 window");
        };
        let hwnd = handle.hwnd.get() as HWND;
        let (tx, rx) = mpsc::channel();
        let mut qpc_frequency = 0;
        // SAFETY: valid out pointer.
        unsafe { QueryPerformanceFrequency(&mut qpc_frequency) };
        let state = Box::into_raw(Box::new(Subclass {
            tx,
            ctx: cc.egui_ctx.clone(),
            qpc_frequency,
            in_contact: None,
        }));
        // SAFETY: hwnd is the live eframe window owned by this thread. `state` is owned by the
        // subclass from here on and freed in WM_NCDESTROY.
        if unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, state as usize) } == 0
        {
            // SAFETY: the subclass was not installed, so nobody else owns `state`.
            drop(unsafe { Box::from_raw(state) });
            bail!("SetWindowSubclass failed");
        }
        disable_pen_feedback(hwnd);
        tracing::info!("Windows Ink attached to window {hwnd:?}");
        Ok(Self { rx })
    }

    /// Converts the queued samples from physical pixels to egui points.
    pub(super) fn drain(&self, pixels_per_point: f32, out: &mut Vec<StylusSample>) {
        out.extend(self.rx.try_iter().map(|mut sample| {
            sample.pos = physical_to_points(sample.pos, pixels_per_point);
            sample
        }));
    }
}

/// Press-and-hold, tap and barrel visualizations add latency and visual noise while drawing.
fn disable_pen_feedback(hwnd: HWND) {
    let disabled: windows_sys::core::BOOL = 0;
    for feedback in [
        FEEDBACK_PEN_BARRELVISUALIZATION,
        FEEDBACK_PEN_TAP,
        FEEDBACK_PEN_DOUBLETAP,
        FEEDBACK_PEN_PRESSANDHOLD,
        FEEDBACK_PEN_RIGHTTAP,
    ] {
        // SAFETY: the configuration points to a BOOL of the given size.
        unsafe {
            SetWindowFeedbackSetting(
                hwnd,
                feedback,
                0,
                size_of_val(&disabled) as u32,
                (&raw const disabled).cast(),
            )
        };
    }
}

struct Subclass {
    tx: Sender<StylusSample>,
    ctx: egui::Context,
    qpc_frequency: i64,
    /// Last sample of a pen in contact, re-sent as [`Phase::Cancel`] when the capture is lost.
    in_contact: Option<StylusSample>,
}

impl Subclass {
    fn on_pointer(&mut self, hwnd: HWND, pointer_id: u32) {
        let Some(history) = pen_history(pointer_id) else {
            return;
        };
        let rects = device_rects(&history[0]);
        let mut client_origin = POINT { x: 0, y: 0 };
        // SAFETY: valid window and out pointer.
        unsafe { ClientToScreen(hwnd, &mut client_origin) };
        let now = Instant::now();
        let mut now_qpc = 0;
        // SAFETY: valid out pointer.
        unsafe { QueryPerformanceCounter(&mut now_qpc) };

        // The history is ordered newest first.
        for info in history.iter().rev() {
            let pointer = &info.pointerInfo;
            let timestamp =
                instant_from_qpc(now, now_qpc, pointer.PerformanceCount, self.qpc_frequency);
            // Wacom reports barrel-button presses while hovering with INCONTACT + SECONDBUTTON
            // and pressure == 0 (never setting FIRSTBUTTON even on nib contact while BARREL is held).
            // Distinguish hover-pan from nib-contact barrel actions by pressure > 0.
            let hover_barrel = is_hover_barrel(
                pointer.pointerFlags,
                info.penFlags,
                info.penMask,
                info.pressure,
            );
            let phase = if hover_barrel {
                if let Some(last) = self.in_contact.take() {
                    let _ = self.tx.send(StylusSample {
                        phase: Phase::Up,
                        timestamp,
                        ..last
                    });
                }
                Phase::Hover
            } else {
                let Some(raw_phase) = phase_from_flags(pointer.pointerFlags) else {
                    continue;
                };
                if raw_phase == Phase::Move && self.in_contact.is_none() {
                    Phase::Down
                } else {
                    raw_phase
                }
            };
            let [x, y] = match rects {
                Some((device, display)) => subpixel_screen_pos(
                    pointer.ptPixelLocation,
                    pointer.ptHimetricLocation,
                    device,
                    display,
                ),
                None => [
                    f64::from(pointer.ptPixelLocation.x),
                    f64::from(pointer.ptPixelLocation.y),
                ],
            };
            let sample = StylusSample {
                id: u64::from(pointer_id),
                pos: pos2(
                    (x - f64::from(client_origin.x)) as f32,
                    (y - f64::from(client_origin.y)) as f32,
                ),
                pressure: pressure(info.penMask, info.pressure),
                tilt: tilt(info.penMask, info.tiltX, info.tiltY),
                tool: tool(info.penFlags),
                buttons: Buttons {
                    barrel: !hover_barrel
                        && (info.penFlags & PEN_FLAG_BARREL != 0
                            || pointer.pointerFlags & POINTER_FLAG_SECONDBUTTON != 0),
                    barrel_secondary: hover_barrel
                        || pointer.pointerFlags
                            & (POINTER_FLAG_THIRDBUTTON
                                | POINTER_FLAG_FOURTHBUTTON
                                | POINTER_FLAG_FIFTHBUTTON)
                            != 0,
                    ..Buttons::default()
                },
                phase,
                timestamp,
            };
            log_sample(&sample, pointer.pointerFlags, info.penFlags);
            self.in_contact = matches!(phase, Phase::Down | Phase::Move).then_some(sample);
            let _ = self.tx.send(sample);
        }
        self.ctx.request_repaint();
    }

    fn on_capture_lost(&mut self, pointer_id: u32) {
        if let Some(last) = self.in_contact.take_if(|s| s.id == u64::from(pointer_id)) {
            let _ = self.tx.send(StylusSample {
                phase: Phase::Cancel,
                timestamp: Instant::now(),
                ..last
            });
            self.ctx.request_repaint();
        }
    }

    fn cancel_active_contact(&mut self) {
        if let Some(last) = self.in_contact.take() {
            let _ = self.tx.send(StylusSample {
                phase: Phase::Cancel,
                timestamp: Instant::now(),
                ..last
            });
            self.ctx.request_repaint();
        }
    }
}

/// Positions are physical pixels relative to the client area.
fn log_sample(s: &StylusSample, pointer_flags: u32, pen_flags: u32) {
    macro_rules! log {
        ($level:ident) => {
            tracing::$level!(
                phase = ?s.phase, tool = ?s.tool, pos = ?s.pos, pressure = s.pressure,
                tilt = ?s.tilt, barrel = s.buttons.barrel, barrel2 = s.buttons.barrel_secondary,
                pointer_flags = format_args!("{pointer_flags:#x}"),
                pen_flags = format_args!("{pen_flags:#x}"),
                "pen sample"
            )
        };
    }
    match s.phase {
        Phase::Hover | Phase::Move => log!(trace),
        Phase::Down | Phase::Up | Phase::Cancel => log!(debug),
    }
}

/// Contact related messages of every pointer kind, to tell where missing pen input goes.
fn log_message(msg: u32, pointer_id: u32) {
    match msg {
        WM_POINTERDOWN | WM_POINTERUP | WM_POINTERLEAVE | WM_POINTERCAPTURECHANGED => {
            let mut kind = 0;
            // SAFETY: valid out pointer.
            unsafe { GetPointerType(pointer_id, &mut kind) };
            tracing::debug!(
                msg = format_args!("{msg:#x}"),
                pointer_id,
                kind,
                "pointer message"
            );
        }
        WM_LBUTTONDOWN => {
            // Windows marks mouse messages which it synthesized from a pen here
            // SAFETY: no preconditions.
            let extra = unsafe { GetMessageExtraInfo() };
            tracing::debug!(extra = format_args!("{extra:#x}"), "mouse button message");
        }
        WM_ACTIVATE => tracing::debug!(active = pointer_id != 0, "window activation"),
        _ => {}
    }
}

unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    data: usize,
) -> LRESULT {
    let state = data as *mut Subclass;
    let pointer_id = (wparam & 0xffff) as u32;
    log_message(msg, pointer_id);
    match msg {
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
            // SAFETY: `state` is valid until WM_NCDESTROY and only accessed on the window thread.
            unsafe { &mut *state }.on_pointer(hwnd, pointer_id)
        }
        // SAFETY: as above.
        WM_POINTERCAPTURECHANGED | WM_POINTERLEAVE => {
            unsafe { &mut *state }.on_capture_lost(pointer_id)
        }
        WM_ACTIVATE if (wparam & 0xffff) == 0 => {
            // SAFETY: as above; window lost focus, cancel any open pen contact.
            unsafe { &mut *state }.cancel_active_contact()
        }
        WM_NCDESTROY => {
            // SAFETY: last message of the window, the subclass is removed before freeing its state.
            unsafe {
                RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
                drop(Box::from_raw(state));
            }
        }
        _ => {}
    }
    // SAFETY: forwarding the unmodified message of this subclass procedure.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// The coalesced samples of a pen pointer message, newest first. `None` for other pointer types.
fn pen_history(pointer_id: u32) -> Option<Vec<POINTER_PEN_INFO>> {
    let mut pointer_type = 0;
    let mut current = POINTER_PEN_INFO::default();
    // SAFETY: valid out pointers.
    let is_pen = unsafe {
        GetPointerType(pointer_id, &mut pointer_type) != 0
            && pointer_type == PT_PEN
            && GetPointerPenInfo(pointer_id, &mut current) != 0
    };
    if !is_pen {
        return None;
    }
    let mut count = current.pointerInfo.historyCount.max(1);
    let mut history = vec![POINTER_PEN_INFO::default(); count as usize];
    // SAFETY: `history` holds `count` entries.
    if unsafe { GetPointerPenInfoHistory(pointer_id, &mut count, history.as_mut_ptr()) } == 0 {
        return Some(vec![current]);
    }
    history.truncate(count as usize);
    (!history.is_empty()).then_some(history)
}

fn device_rects(info: &POINTER_PEN_INFO) -> Option<(RECT, RECT)> {
    let mut device = RECT::default();
    let mut display = RECT::default();
    // SAFETY: valid out pointers.
    let ok = unsafe {
        GetPointerDeviceRects(info.pointerInfo.sourceDevice, &mut device, &mut display) != 0
    };
    ok.then_some((device, display))
}

fn is_hover_barrel(pointer_flags: u32, pen_flags: u32, pen_mask: u32, raw_pressure: u32) -> bool {
    let barrel_down =
        pointer_flags & POINTER_FLAG_SECONDBUTTON != 0 || pen_flags & PEN_FLAG_BARREL != 0;
    if !barrel_down || pointer_flags & POINTER_FLAG_INCONTACT == 0 {
        return false;
    }
    if pen_mask & PEN_MASK_PRESSURE != 0 {
        raw_pressure == 0
    } else {
        pointer_flags & POINTER_FLAG_FIRSTBUTTON == 0
    }
}

fn phase_from_flags(flags: u32) -> Option<Phase> {
    let has = |flag| flags & flag != 0;
    if has(POINTER_FLAG_CANCELED) {
        Some(Phase::Cancel)
    } else if has(POINTER_FLAG_DOWN) {
        Some(Phase::Down)
    } else if has(POINTER_FLAG_UP) {
        Some(Phase::Up)
    } else if has(POINTER_FLAG_INCONTACT) {
        Some(Phase::Move)
    } else if has(POINTER_FLAG_INRANGE) {
        Some(Phase::Hover)
    } else {
        None
    }
}

fn tool(pen_flags: u32) -> Tool {
    if pen_flags & (PEN_FLAG_ERASER | PEN_FLAG_INVERTED) != 0 {
        Tool::Eraser
    } else {
        Tool::Pen
    }
}

fn pressure(pen_mask: u32, raw: u32) -> f32 {
    if pen_mask & PEN_MASK_PRESSURE != 0 {
        (raw as f32 / MAX_PRESSURE).clamp(0.0, 1.0)
    } else {
        DEFAULT_PRESSURE
    }
}

fn tilt(pen_mask: u32, x: i32, y: i32) -> Option<egui::Vec2> {
    let has = |flag| pen_mask & flag != 0;
    (has(PEN_MASK_TILT_X) || has(PEN_MASK_TILT_Y)).then(|| {
        vec2(
            if has(PEN_MASK_TILT_X) { x as f32 } else { 0.0 },
            if has(PEN_MASK_TILT_Y) { y as f32 } else { 0.0 },
        )
    })
}

/// Screen position with sub-pixel precision, derived from the himetric location and the
/// device to display mapping. Falls back to the integer pixel location if they disagree.
fn subpixel_screen_pos(pixel: POINT, himetric: POINT, device: RECT, display: RECT) -> [f64; 2] {
    let map = |him: i32, dev_min: i32, dev_max: i32, disp_min: i32, disp_max: i32| {
        f64::from(disp_min)
            + f64::from(him - dev_min) * f64::from(disp_max - disp_min)
                / f64::from(dev_max - dev_min)
    };
    let x = map(
        himetric.x,
        device.left,
        device.right,
        display.left,
        display.right,
    );
    let y = map(
        himetric.y,
        device.top,
        device.bottom,
        display.top,
        display.bottom,
    );
    let (px, py) = (f64::from(pixel.x), f64::from(pixel.y));
    // Written so that NaN from an empty device rect also falls back.
    let close =
        (x - px).abs() <= MAX_SUBPIXEL_DEVIATION && (y - py).abs() <= MAX_SUBPIXEL_DEVIATION;
    if close { [x, y] } else { [px, py] }
}

fn instant_from_qpc(now: Instant, now_qpc: i64, sample_qpc: u64, frequency: i64) -> Instant {
    if sample_qpc == 0 || frequency <= 0 {
        return now;
    }
    let ticks = now_qpc.saturating_sub(sample_qpc as i64).max(0);
    now.checked_sub(Duration::from_secs_f64(ticks as f64 / frequency as f64))
        .unwrap_or(now)
}

fn physical_to_points(pos: egui::Pos2, pixels_per_point: f32) -> egui::Pos2 {
    (pos.to_vec2() / pixels_per_point).to_pos2()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::Input::Pointer::POINTER_FLAG_UPDATE;

    #[test]
    fn phases_from_pointer_flags() {
        let update = POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE;
        assert_eq!(
            phase_from_flags(POINTER_FLAG_DOWN | POINTER_FLAG_INCONTACT | POINTER_FLAG_INRANGE),
            Some(Phase::Down)
        );
        assert_eq!(
            phase_from_flags(update | POINTER_FLAG_INCONTACT),
            Some(Phase::Move)
        );
        assert_eq!(phase_from_flags(update), Some(Phase::Hover));
        assert_eq!(
            phase_from_flags(POINTER_FLAG_UP | POINTER_FLAG_INRANGE),
            Some(Phase::Up)
        );
        assert_eq!(
            phase_from_flags(POINTER_FLAG_UP | POINTER_FLAG_CANCELED),
            Some(Phase::Cancel)
        );
        assert_eq!(phase_from_flags(POINTER_FLAG_UPDATE), None);
    }

    #[test]
    fn hover_barrel_distinguishes_hover_pan_from_contact_erase() {
        let flags = POINTER_FLAG_UPDATE
            | POINTER_FLAG_INRANGE
            | POINTER_FLAG_INCONTACT
            | POINTER_FLAG_SECONDBUTTON;
        assert!(is_hover_barrel(
            flags,
            PEN_FLAG_BARREL,
            PEN_MASK_PRESSURE,
            0
        ));
        assert!(!is_hover_barrel(
            flags,
            PEN_FLAG_BARREL,
            PEN_MASK_PRESSURE,
            94
        ));
        let post_lift = POINTER_FLAG_UPDATE | POINTER_FLAG_INRANGE;
        assert!(!is_hover_barrel(
            post_lift,
            PEN_FLAG_BARREL,
            PEN_MASK_PRESSURE,
            0
        ));
    }

    #[test]
    fn pen_flags_decode() {
        assert_eq!(tool(0), Tool::Pen);
        assert_eq!(tool(PEN_FLAG_BARREL), Tool::Pen);
        assert_eq!(tool(PEN_FLAG_INVERTED), Tool::Eraser);
        assert_eq!(tool(PEN_FLAG_ERASER | PEN_FLAG_BARREL), Tool::Eraser);
    }

    #[test]
    fn pen_mask_decode() {
        assert_eq!(pressure(PEN_MASK_PRESSURE, 512), 0.5);
        assert_eq!(pressure(PEN_MASK_PRESSURE, 4096), 1.0);
        assert_eq!(pressure(0, 1024), DEFAULT_PRESSURE);
        assert_eq!(tilt(0, 10, 20), None);
        assert_eq!(
            tilt(PEN_MASK_TILT_X | PEN_MASK_TILT_Y, -30, 45),
            Some(vec2(-30.0, 45.0))
        );
        assert_eq!(tilt(PEN_MASK_TILT_Y, -30, 45), Some(vec2(0.0, 45.0)));
    }

    #[test]
    fn subpixel_position_maps_himetric_to_display() {
        let device = RECT {
            left: 0,
            top: 0,
            right: 40_000,
            bottom: 20_000,
        };
        let display = RECT {
            left: 1920,
            top: 0,
            right: 3840,
            bottom: 1080,
        };
        let [x, y] = subpixel_screen_pos(
            POINT { x: 2880, y: 540 },
            POINT {
                x: 20_010,
                y: 10_000,
            },
            device,
            display,
        );
        assert!((x - 2880.48).abs() < 1e-9);
        assert!((y - 540.0).abs() < 1e-9);
    }

    #[test]
    fn subpixel_position_falls_back_to_pixels() {
        let pixel = POINT { x: 100, y: 200 };
        let display = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let empty = RECT::default();
        assert_eq!(
            subpixel_screen_pos(pixel, POINT { x: 5, y: 5 }, empty, display),
            [100.0, 200.0]
        );
        let mismatched = RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        assert_eq!(
            subpixel_screen_pos(pixel, POINT { x: 50, y: 50 }, mismatched, display),
            [100.0, 200.0]
        );
    }

    #[test]
    fn qpc_timestamps_are_relative_to_now() {
        let now = Instant::now();
        assert_eq!(
            instant_from_qpc(now, 10_000, 9_000, 1_000),
            now - Duration::from_secs(1)
        );
        assert_eq!(instant_from_qpc(now, 10_000, 0, 1_000), now);
        assert_eq!(instant_from_qpc(now, 10_000, 11_000, 1_000), now);
        assert_eq!(instant_from_qpc(now, 10_000, 9_000, 0), now);
    }

    #[test]
    fn physical_pixels_to_points() {
        assert_eq!(
            physical_to_points(pos2(300.0, 150.0), 1.5),
            pos2(200.0, 100.0)
        );
    }
}
