//! Keyboard shortcuts: the single table both consumed from input and listed in the help window.
//!
//! Precedence follows GTK, where application accelerators are matched before the canvas key
//! controller: bound shortcuts are consumed here first, the remaining keys reach the engine.

use super::actions::Action;
use super::model::PenStyle;
use crate::widgets::choice::Choice;
use crate::widgets::i18n::tr;
use eframe::egui::{self, Context, Event, Key, KeyboardShortcut, Modifiers};

const CTRL: Modifiers = Modifiers::COMMAND;
const CTRL_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
const CTRL_ALT: Modifiers = Modifiers::COMMAND.plus(Modifiers::ALT);
const ALT: Modifiers = Modifiers::ALT;
const NONE: Modifiers = Modifiers::NONE;

const DIGITS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

const PEN_STYLES: [PenStyle; 6] = [
    PenStyle::Brush,
    PenStyle::Shaper,
    PenStyle::Typewriter,
    PenStyle::Eraser,
    PenStyle::Selector,
    PenStyle::Tools,
];

#[derive(Debug, Clone, PartialEq)]
pub enum Handler {
    App(Action),
    /// Not consumed, the current pen handles the key press.
    Canvas,
}

#[derive(Debug, Clone)]
pub struct Binding {
    pub title: String,
    pub shortcut: KeyboardShortcut,
    pub handler: Handler,
}

fn app(modifiers: Modifiers, key: Key, action: Action, title: &str) -> Binding {
    Binding {
        title: tr(title),
        shortcut: KeyboardShortcut::new(modifiers, key),
        handler: Handler::App(action),
    }
}

fn canvas(modifiers: Modifiers, key: Key, title: &str) -> Binding {
    Binding {
        title: tr(title),
        shortcut: KeyboardShortcut::new(modifiers, key),
        handler: Handler::Canvas,
    }
}

/// All bindings grouped by section title, in the order they are listed.
pub fn sections() -> Vec<(String, Vec<Binding>)> {
    let tabs = DIGITS
        .iter()
        .enumerate()
        .map(|(i, key)| app(ALT, *key, Action::ActivateTab(i), "Switch to Tab"));
    let pens = DIGITS.iter().zip(PEN_STYLES).map(|(key, style)| Binding {
        title: format!("{} '{}'", tr("Switch to the"), style.label()),
        ..app(CTRL, *key, Action::SelectPenStyle(style), "")
    });
    let colors = DIGITS
        .iter()
        .enumerate()
        .map(|(i, key)| app(CTRL_ALT, *key, Action::SelectColorSetter(i), "Select Color"));
    vec![
        (
            tr("General"),
            [
                app(
                    CTRL,
                    Key::Questionmark,
                    Action::KeyboardShortcuts,
                    "Show Keyboard Shortcuts",
                ),
                app(CTRL, Key::N, Action::NewWindow, "New Window"),
                app(CTRL, Key::T, Action::NewTab, "New Tab"),
                app(CTRL, Key::W, Action::CloseActiveTab, "Close the Active Tab"),
                app(CTRL, Key::Tab, Action::ActivateNextTab, "Next Tab"),
                app(CTRL, Key::PageDown, Action::ActivateNextTab, "Next Tab"),
                app(
                    CTRL_SHIFT,
                    Key::Tab,
                    Action::ActivatePrevTab,
                    "Previous Tab",
                ),
                app(CTRL, Key::PageUp, Action::ActivatePrevTab, "Previous Tab"),
            ]
            .into_iter()
            .chain(tabs)
            .chain([
                app(CTRL, Key::Q, Action::Quit, "Quit the Application"),
                app(
                    CTRL_SHIFT,
                    Key::O,
                    Action::ToggleTabsOverview,
                    "Toggle Tabs Overview",
                ),
                app(
                    NONE,
                    Key::F9,
                    Action::OpenCanvasMenu,
                    "Open the Canvas-Menu",
                ),
                app(NONE, Key::F10, Action::OpenAppMenu, "Open the App-Menu"),
                app(
                    NONE,
                    Key::F11,
                    Action::ToggleFullscreen,
                    "Toggle Fullscreen",
                ),
            ])
            .collect(),
        ),
        (tr("Navigation"), pens.chain(colors).collect()),
        (
            tr("View"),
            vec![
                app(CTRL, Key::Plus, Action::ZoomIn, "Zoom in"),
                app(CTRL, Key::Equals, Action::ZoomIn, "Zoom in"),
                app(CTRL, Key::Minus, Action::ZoomOut, "Zoom out"),
                app(CTRL, Key::Num0, Action::ZoomReset, "Reset Zoom"),
                app(
                    CTRL,
                    Key::Home,
                    Action::ReturnOriginPage,
                    "Return to Origin Page",
                ),
                canvas(NONE, Key::ArrowUp, "Move View"),
                canvas(NONE, Key::ArrowDown, "Move View"),
                canvas(NONE, Key::ArrowLeft, "Move View"),
                canvas(NONE, Key::ArrowRight, "Move View"),
            ],
        ),
        (
            tr("Document"),
            vec![
                app(CTRL, Key::O, Action::OpenDoc, "Open Document"),
                app(CTRL, Key::S, Action::SaveDoc, "Save Document"),
                app(CTRL_SHIFT, Key::S, Action::SaveDocAs, "Save Document As"),
                app(
                    CTRL_SHIFT,
                    Key::P,
                    Action::ToggleSnapPositions,
                    "Snap Positions",
                ),
                app(CTRL, Key::L, Action::ClearDoc, "Clear Document"),
                app(
                    CTRL_SHIFT,
                    Key::A,
                    Action::AddPage,
                    "Add Page (When in Fixed-Size Layout)",
                ),
                app(
                    CTRL_SHIFT,
                    Key::R,
                    Action::RemovePage,
                    "Remove Last Page (When in Fixed-Size Layout)",
                ),
                app(CTRL, Key::P, Action::PrintDoc, "Print Document"),
                app(CTRL_SHIFT, Key::I, Action::ImportFile, "Import File"),
                app(CTRL, Key::B, Action::TextToggleBold, "Bold"),
                app(CTRL, Key::I, Action::TextToggleItalic, "Italic"),
                app(CTRL, Key::U, Action::TextToggleUnderline, "Underline"),
            ],
        ),
        (
            tr("Drawing"),
            vec![
                app(CTRL, Key::C, Action::ClipboardCopy, "Copy to Clipboard"),
                app(CTRL, Key::X, Action::ClipboardCut, "Cut to Clipboard"),
                app(CTRL, Key::V, Action::ClipboardPaste, "Paste Clipboard"),
                app(CTRL, Key::Z, Action::Undo, "Undo"),
                app(CTRL_SHIFT, Key::Z, Action::Redo, "Redo"),
                app(CTRL, Key::Y, Action::Redo, "Redo"),
                canvas(CTRL, Key::A, "Select All"),
                canvas(CTRL, Key::D, "Duplicate Selection"),
                canvas(NONE, Key::Delete, "Delete Selection"),
                canvas(NONE, Key::Escape, "Deselect"),
                canvas(CTRL, Key::Space, "Keyboard Ctrl-Space Action"),
            ],
        ),
    ]
}

/// Pointer gestures listed in the help window, they are not keyboard bindings.
fn gestures() -> [(String, String); 4] {
    [
        (tr("Move View"), tr("Alt + Drag")),
        (
            tr("Zoom in"),
            format!("{} + {}", tr("Ctrl"), tr("Scroll Up")),
        ),
        (
            tr("Zoom out"),
            format!("{} + {}", tr("Ctrl"), tr("Scroll Down")),
        ),
        (tr("Zoom in/out"), tr("Alt + Shift + Drag")),
    ]
}

fn app_bindings() -> Vec<(KeyboardShortcut, Action)> {
    sections()
        .into_iter()
        .flat_map(|(_, bindings)| bindings)
        .filter_map(|binding| match binding.handler {
            Handler::App(action) => Some((binding.shortcut, action)),
            Handler::Canvas => None,
        })
        .collect()
}

pub fn text_field_focused(ctx: &Context) -> bool {
    ctx.memory(|memory| memory.focused())
        .is_some_and(|id| egui::text_edit::TextEditState::load(ctx, id).is_some())
}

/// Consumes the pressed application shortcuts and returns their actions.
/// A focused text field keeps all keys, so editing text works as usual.
pub fn consume(ctx: &Context) -> Vec<Action> {
    if text_field_focused(ctx) {
        return Vec::new();
    }
    let bindings = app_bindings();
    ctx.input_mut(|input| take_actions(&mut input.events, &bindings))
}

fn take_actions(events: &mut Vec<Event>, bindings: &[(KeyboardShortcut, Action)]) -> Vec<Action> {
    let mut actions = Vec::new();
    events.retain(|event| {
        let action = match event {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => bindings
                .iter()
                .find(|(shortcut, _)| matches(shortcut, *key, *modifiers))
                .map(|(_, action)| action.clone()),
            // egui-winit turns the clipboard shortcuts into these events.
            Event::Copy => Some(Action::ClipboardCopy),
            Event::Cut => Some(Action::ClipboardCut),
            Event::Paste(_) | Event::PasteImage(_) => Some(Action::ClipboardPaste),
            _ => None,
        };
        let consumed = action.is_some();
        actions.extend(action);
        !consumed
    });
    actions
}

/// Modifiers must match exactly, except Shift for symbols which need it on some layouts
/// (`Ctrl` + `+` is `Ctrl` + `Shift` + `=` on a US layout).
fn matches(shortcut: &KeyboardShortcut, key: Key, modifiers: Modifiers) -> bool {
    shortcut.logical_key == key
        && modifiers.cmd_ctrl_matches(shortcut.modifiers)
        && modifiers.alt == shortcut.modifiers.alt
        && (modifiers.shift == shortcut.modifiers.shift || is_symbol(key))
}

fn is_symbol(key: Key) -> bool {
    matches!(
        key,
        Key::Colon
            | Key::Comma
            | Key::Backslash
            | Key::Slash
            | Key::Pipe
            | Key::Questionmark
            | Key::Exclamationmark
            | Key::OpenBracket
            | Key::CloseBracket
            | Key::OpenCurlyBracket
            | Key::CloseCurlyBracket
            | Key::Backtick
            | Key::Minus
            | Key::Period
            | Key::Plus
            | Key::Equals
            | Key::Semicolon
            | Key::Quote
    )
}

/// Rows of the help window: consecutive bindings with the same title share a row.
fn rows(ctx: &Context, bindings: &[Binding]) -> Vec<(String, String)> {
    let mut grouped: Vec<(String, Vec<String>)> = Vec::new();
    for binding in bindings {
        let keys = ctx
            .format_shortcut(&binding.shortcut)
            .replace("Questionmark", "?");
        match grouped.last_mut() {
            Some((title, all_keys)) if *title == binding.title => all_keys.push(keys),
            _ => grouped.push((binding.title.clone(), vec![keys])),
        }
    }
    grouped
        .into_iter()
        .map(|(title, keys)| {
            let formatted = if keys.len() > 3 {
                format!("{} .. {}", keys[0], keys[keys.len() - 1])
            } else {
                keys.join(" / ")
            };
            (title, formatted)
        })
        .collect()
}

/// The keyboard shortcuts help window, shown while `open`.
pub fn shortcuts_window(ctx: &Context, open: &mut bool) {
    egui::Window::new(tr("Keyboard Shortcuts"))
        .open(open)
        .collapsible(false)
        .default_size([520.0, 560.0])
        .min_width(420.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .vscroll(true)
        .show(ctx, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    let col_width = ((ui.available_width() - 16.0) / 2.0).max(160.0);
                    let sections = sections()
                        .into_iter()
                        .map(|(section, bindings)| (section, rows(ctx, &bindings)));
                    let gestures = (tr("Gestures"), gestures().to_vec());
                    for (section, rows) in sections.chain([gestures]) {
                        ui.heading(&section);
                        ui.add_space(4.0);
                        egui::Grid::new(("shortcuts", &section))
                            .num_columns(2)
                            .min_col_width(col_width)
                            .spacing([16.0, 6.0])
                            .striped(true)
                            .show(ui, |ui| {
                                for (title, keys) in rows {
                                    ui.label(title);
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.monospace(keys);
                                        },
                                    );
                                    ui.end_row();
                                }
                            });
                        ui.add_space(12.0);
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(key: Key, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    fn all() -> Vec<Binding> {
        sections().into_iter().flat_map(|(_, b)| b).collect()
    }

    #[test]
    fn shortcuts_are_unique() {
        let all = all();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert!(
                    !matches(&a.shortcut, b.shortcut.logical_key, b.shortcut.modifiers),
                    "{:?} shadows {:?}",
                    a.shortcut,
                    b.shortcut
                );
            }
        }
    }

    #[test]
    fn gtk_accelerators_are_bound() {
        let bindings = app_bindings();
        let action = |modifiers, key| {
            bindings
                .iter()
                .find(|(s, _)| matches(s, key, modifiers))
                .map(|(_, a)| a.clone())
        };
        let expected = [
            (CTRL, Key::Z, Action::Undo),
            (CTRL_SHIFT, Key::Z, Action::Redo),
            (CTRL, Key::S, Action::SaveDoc),
            (CTRL_SHIFT, Key::S, Action::SaveDocAs),
            (CTRL, Key::W, Action::CloseActiveTab),
            (CTRL, Key::Num0, Action::ZoomReset),
            (CTRL_SHIFT, Key::Plus, Action::ZoomIn),
            (CTRL, Key::Equals, Action::ZoomIn),
            (CTRL_SHIFT, Key::Questionmark, Action::KeyboardShortcuts),
            (
                CTRL,
                Key::Num3,
                Action::SelectPenStyle(PenStyle::Typewriter),
            ),
            (CTRL_ALT, Key::Num3, Action::SelectColorSetter(2)),
            (ALT, Key::Num3, Action::ActivateTab(2)),
            (NONE, Key::F11, Action::ToggleFullscreen),
        ];
        for (modifiers, key, expected) in expected {
            assert_eq!(
                action(modifiers, key),
                Some(expected),
                "{modifiers:?} {key:?}"
            );
        }
    }

    #[test]
    fn extra_modifiers_do_not_match() {
        let ctrl_z = KeyboardShortcut::new(CTRL, Key::Z);
        assert!(matches(&ctrl_z, Key::Z, CTRL));
        assert!(!matches(&ctrl_z, Key::Z, CTRL_SHIFT));
        assert!(!matches(&ctrl_z, Key::Z, CTRL_ALT));
        assert!(!matches(&ctrl_z, Key::Z, NONE));
    }

    #[test]
    fn unbound_keys_are_left_for_the_canvas() {
        let mut events = vec![
            key(Key::Z, CTRL),
            key(Key::A, CTRL),
            key(Key::A, NONE),
            key(Key::ArrowLeft, CTRL_SHIFT),
            key(Key::Enter, NONE),
            Event::Text("a".into()),
            Event::Copy,
        ];
        let actions = take_actions(&mut events, &app_bindings());
        assert_eq!(actions, [Action::Undo, Action::ClipboardCopy]);
        assert_eq!(
            events,
            [
                key(Key::A, CTRL),
                key(Key::A, NONE),
                key(Key::ArrowLeft, CTRL_SHIFT),
                key(Key::Enter, NONE),
                Event::Text("a".into()),
            ]
        );
    }

    #[test]
    fn canvas_bindings_are_not_consumed() {
        for binding in all() {
            if binding.handler == Handler::Canvas {
                let mut events = vec![key(
                    binding.shortcut.logical_key,
                    binding.shortcut.modifiers,
                )];
                assert!(take_actions(&mut events, &app_bindings()).is_empty());
                assert_eq!(events.len(), 1);
            }
        }
    }
}
