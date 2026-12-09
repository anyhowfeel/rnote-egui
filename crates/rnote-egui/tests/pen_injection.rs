//! Injects synthetic pen input (Windows 10 1809+) into the running app and checks its debug log.
//! Needs an unlocked interactive desktop, so it is ignored by default:
//! `cargo test -p rnote-egui --test pen_injection -- --ignored --nocapture`
#![cfg(windows)]

use std::fs::File;
use std::path::Path;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::UI::Controls::{
    CreateSyntheticPointerDevice, DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE,
    POINTER_FEEDBACK_DEFAULT, POINTER_TYPE_INFO, POINTER_TYPE_INFO_0,
};
use windows_sys::Win32::UI::Input::Pointer::{
    InjectSyntheticPointerInput, POINTER_FLAG_DOWN, POINTER_FLAG_FIRSTBUTTON,
    POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_FLAG_UPDATE,
    POINTER_INFO, POINTER_PEN_INFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetWindowThreadProcessId, IsWindowVisible, PEN_FLAG_BARREL,
    PEN_FLAG_ERASER, PEN_MASK_PRESSURE, PEN_MASK_TILT_X, PEN_MASK_TILT_Y, PT_PEN, PostMessageW,
    SetForegroundWindow, WM_CLOSE,
};

const LOG_FILTER: &str = "warn,rnote::input=trace,rnote::canvas=debug";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);
const FRAME_INTERVAL: Duration = Duration::from_millis(8);

#[test]
#[ignore = "needs an interactive desktop"]
fn pen_strokes_reach_the_canvas() {
    let log_path = std::env::temp_dir().join("rnote-pen-injection.log");
    let mut app = App::launch(&log_path);
    let hwnd = app.window();
    // Let the first frames lay out the canvas.
    sleep(Duration::from_secs(2));
    // SAFETY: valid window handle.
    unsafe { SetForegroundWindow(hwnd) };
    let rect = client_rect_on_screen(hwnd);
    let center = POINT {
        x: (rect.left + rect.right) / 2,
        y: (rect.top + rect.bottom) / 2,
    };

    let pen = Pen::new();
    pen.stroke(center, 0);
    pen.stroke(
        POINT {
            y: center.y + 80,
            ..center
        },
        PEN_FLAG_ERASER,
    );
    pen.hover(
        POINT {
            y: center.y - 80,
            ..center
        },
        PEN_FLAG_BARREL,
    );
    drop(pen);

    let log = app.close();
    println!("{log}");
    let count = |needle: &str| log.lines().filter(|l| l.contains(needle)).count();
    assert!(
        count("Windows Ink attached") == 1,
        "ink source not attached"
    );
    assert!(
        count("pen sample phase=Down tool=Pen") >= 1,
        "no native pen down"
    );
    assert!(
        count("contact started tool=Pen") == 1,
        "pen stroke not routed"
    );
    assert!(
        count("contact started tool=Eraser") == 1,
        "eraser stroke not routed"
    );
    assert_eq!(count("contact ended"), 2, "contacts not ended");
    assert!(
        count("shortcut StylusPrimaryButton") >= 1,
        "barrel button not routed"
    );
}

struct App {
    child: Child,
    log_path: std::path::PathBuf,
}

impl App {
    fn launch(log_path: &Path) -> Self {
        let log = File::create(log_path).expect("create log file");
        let child = Command::new(env!("CARGO_BIN_EXE_rnote"))
            .env("RUST_LOG", LOG_FILTER)
            .env("NO_COLOR", "1")
            .stdout(log.try_clone().expect("clone log handle"))
            .stderr(log)
            .spawn()
            .expect("launch rnote");
        Self {
            child,
            log_path: log_path.to_owned(),
        }
    }

    fn window(&mut self) -> HWND {
        let start = Instant::now();
        loop {
            if let Some(hwnd) = visible_window_of(self.child.id()) {
                return hwnd;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!("rnote exited with {status}: {}", self.read_log());
            }
            assert!(
                start.elapsed() < STARTUP_TIMEOUT,
                "no rnote window appeared"
            );
            sleep(Duration::from_millis(100));
        }
    }

    fn close(mut self) -> String {
        if let Some(hwnd) = visible_window_of(self.child.id()) {
            // SAFETY: posting a message to a window of the child process.
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        }
        let start = Instant::now();
        while self.child.try_wait().ok().flatten().is_none() {
            if start.elapsed() > Duration::from_secs(10) {
                let _ = self.child.kill();
                break;
            }
            sleep(Duration::from_millis(100));
        }
        self.read_log()
    }

    fn read_log(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn visible_window_of(pid: u32) -> Option<HWND> {
    struct Search {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `data` points to the `Search` below, alive for the whole enumeration.
        let search = unsafe { &mut *(data as *mut Search) };
        let mut pid = 0;
        // SAFETY: valid window handle and out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        // SAFETY: valid window handle.
        if pid == search.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
            search.found = Some(hwnd);
            return 0;
        }
        1
    }
    let mut search = Search { pid, found: None };
    // SAFETY: the callback only dereferences `search` during this call.
    unsafe { EnumWindows(Some(visit), &raw mut search as LPARAM) };
    search.found
}

fn client_rect_on_screen(hwnd: HWND) -> RECT {
    let mut rect = RECT::default();
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: valid window handle and out pointers.
    unsafe {
        GetClientRect(hwnd, &mut rect);
        ClientToScreen(hwnd, &mut origin);
    }
    RECT {
        left: origin.x,
        top: origin.y,
        right: origin.x + rect.right,
        bottom: origin.y + rect.bottom,
    }
}

struct Pen(HSYNTHETICPOINTERDEVICE);

impl Pen {
    fn new() -> Self {
        // SAFETY: no preconditions.
        let device = unsafe { CreateSyntheticPointerDevice(PT_PEN, 1, POINTER_FEEDBACK_DEFAULT) };
        assert!(device != 0 as _, "CreateSyntheticPointerDevice failed");
        Self(device)
    }

    /// Hovers in, draws a line to the right with rising pressure and tilt, lifts and leaves.
    fn stroke(&self, start: POINT, pen_flags: u32) {
        let at = |dx: i32| POINT {
            x: start.x + dx,
            y: start.y,
        };
        let hover = POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE;
        let contact = POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_FIRSTBUTTON;
        for dx in [-20, -10] {
            self.inject(at(dx), hover, pen_flags, 0);
        }
        self.inject(at(0), contact | POINTER_FLAG_DOWN, pen_flags, 100);
        for step in 1..=30 {
            self.inject(
                at(step * 6),
                contact | POINTER_FLAG_UPDATE,
                pen_flags,
                100 + step * 25,
            );
        }
        self.inject(
            at(180),
            POINTER_FLAG_INRANGE | POINTER_FLAG_UP,
            pen_flags,
            0,
        );
        self.inject(at(190), hover, pen_flags, 0);
        self.inject(at(190), POINTER_FLAG_UPDATE, pen_flags, 0);
    }

    /// Hovers with the given pen flags held, then releases them and leaves.
    fn hover(&self, at: POINT, pen_flags: u32) {
        let hover = POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE;
        self.inject(at, hover, 0, 0);
        self.inject(at, hover, pen_flags, 0);
        self.inject(at, hover, pen_flags, 0);
        self.inject(at, hover, 0, 0);
        self.inject(at, POINTER_FLAG_UPDATE, 0, 0);
    }

    fn inject(&self, pos: POINT, pointer_flags: u32, pen_flags: u32, pressure: i32) {
        let info = POINTER_TYPE_INFO {
            r#type: PT_PEN,
            Anonymous: POINTER_TYPE_INFO_0 {
                penInfo: POINTER_PEN_INFO {
                    pointerInfo: POINTER_INFO {
                        pointerType: PT_PEN,
                        pointerFlags: pointer_flags,
                        ptPixelLocation: pos,
                        ..POINTER_INFO::default()
                    },
                    penFlags: pen_flags,
                    penMask: PEN_MASK_PRESSURE | PEN_MASK_TILT_X | PEN_MASK_TILT_Y,
                    pressure: pressure as u32,
                    tiltX: 20,
                    tiltY: -10,
                    ..POINTER_PEN_INFO::default()
                },
            },
        };
        // SAFETY: `info` is one valid pen pointer description.
        let ok = unsafe { InjectSyntheticPointerInput(self.0, &info, 1) };
        assert!(
            ok != 0,
            "InjectSyntheticPointerInput failed: {}",
            std::io::Error::last_os_error()
        );
        sleep(FRAME_INTERVAL);
    }
}

impl Drop for Pen {
    fn drop(&mut self) {
        // SAFETY: the device was created by this value and is destroyed once.
        unsafe { DestroySyntheticPointerDevice(self.0) };
    }
}
