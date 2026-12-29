//! Keyboard and text input of the canvas, forwarded to the engine like the GTK canvas key controller.

use crate::canvas::modifier_keys;
use crate::engine_document::EngineDocument;
use eframe::egui::{self, Event, EventFilter, Id, Key, Modifiers};
use rnote_compose::PenEvent;
use rnote_compose::penevent::{KeyboardKey, ModifierKey, ShortcutKey};
use rnote_engine::{Engine, WidgetFlags};
use std::collections::HashSet;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq)]
pub enum KeyInput {
    Pressed {
        keyboard_key: KeyboardKey,
        modifier_keys: HashSet<ModifierKey>,
    },
    Text(String),
    Shortcut(ShortcutKey),
}

/// Translates the events of one frame.
///
/// While the engine handles text input, keys that produce text are delivered as [`KeyInput::Text`]
/// (from `Event::Text` or an IME commit) and not as key presses, like keys consumed by the GTK input method.
pub fn key_inputs(events: &[Event], text_input: bool) -> Vec<KeyInput> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } => key_input(*key, *modifiers, text_input),
            Event::Text(text) | Event::Ime(egui::ImeEvent::Commit(text)) if text_input => {
                Some(KeyInput::Text(text.clone()))
            }
            _ => None,
        })
        .collect()
}

fn key_input(key: Key, modifiers: Modifiers, text_input: bool) -> Option<KeyInput> {
    if key == Key::Space && modifiers.command {
        return Some(KeyInput::Shortcut(ShortcutKey::KeyboardCtrlSpace));
    }
    let keyboard_key = keyboard_key(key, modifiers.shift);
    let produces_text = matches!(keyboard_key, KeyboardKey::Unicode(_)) && !modifiers.command;
    (!(text_input && produces_text)).then(|| KeyInput::Pressed {
        keyboard_key,
        modifier_keys: modifier_keys(modifiers),
    })
}

pub fn keyboard_key(key: Key, shift: bool) -> KeyboardKey {
    match key {
        Key::Backspace => KeyboardKey::BackSpace,
        Key::Tab => KeyboardKey::HorizontalTab,
        Key::Enter => KeyboardKey::CarriageReturn,
        Key::Escape => KeyboardKey::Escape,
        Key::Delete => KeyboardKey::Delete,
        Key::ArrowDown => KeyboardKey::NavDown,
        Key::ArrowUp => KeyboardKey::NavUp,
        Key::ArrowLeft => KeyboardKey::NavLeft,
        Key::ArrowRight => KeyboardKey::NavRight,
        Key::ShiftLeft => KeyboardKey::ShiftLeft,
        Key::ShiftRight => KeyboardKey::ShiftRight,
        Key::ControlLeft => KeyboardKey::CtrlLeft,
        Key::ControlRight => KeyboardKey::CtrlRight,
        Key::Home => KeyboardKey::Home,
        Key::End => KeyboardKey::End,
        _ => key_char(key).map_or(KeyboardKey::Unsupported, |c| {
            let c = if shift { c.to_ascii_uppercase() } else { c };
            KeyboardKey::Unicode(c).filter_convert_unicode_control_chars()
        }),
    }
}

/// The character of a key on a US layout, letters in lower case.
fn key_char(key: Key) -> Option<char> {
    match key {
        Key::Space => Some(' '),
        Key::Minus => Some('-'),
        Key::Quote => Some('\''),
        _ => {
            let mut chars = key.symbol_or_name().chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Some(c.to_ascii_lowercase()),
                _ => None,
            }
        }
    }
}

pub fn handle(engine: &mut Engine, input: KeyInput) -> WidgetFlags {
    let now = Instant::now();
    let event = match input {
        KeyInput::Shortcut(shortcut_key) => {
            return engine.handle_pressed_shortcut_key(shortcut_key, now).1;
        }
        KeyInput::Pressed {
            keyboard_key,
            modifier_keys,
        } => PenEvent::KeyPressed {
            keyboard_key,
            modifier_keys,
        },
        KeyInput::Text(text) => PenEvent::Text { text },
    };
    engine.handle_pen_event(event, None, now).1
}

#[derive(Debug, Clone, Copy)]
struct Canvas {
    rect: egui::Rect,
}

fn canvas_key() -> Id {
    Id::NULL.with("rnote_keyboard_canvas")
}

fn canvas(ctx: &egui::Context) -> Option<Canvas> {
    ctx.data(|data| data.get_temp(canvas_key()))
}

/// The pointer position relative to the canvas, if it is over the canvas.
pub fn canvas_pointer_pos(ctx: &egui::Context) -> Option<egui::Vec2> {
    let canvas = canvas(ctx)?;
    let pos = ctx.input(|input| input.pointer.latest_pos())?;
    canvas.rect.contains(pos).then(|| pos - canvas.rect.min)
}

/// Keeps the keyboard focus on the canvas unless another widget takes it, and forwards the
/// keys left over by the application shortcuts and the committed text to the engine.
pub fn forward(response: &egui::Response, document: &mut EngineDocument) {
    let ctx = &response.ctx;
    ctx.data_mut(|data| {
        data.insert_temp(
            canvas_key(),
            Canvas {
                rect: response.rect,
            },
        )
    });
    let nothing_focused = ctx.memory(|memory| memory.focused().is_none());
    let pressed_on_canvas = response.hovered() && ctx.input(|input| input.pointer.any_pressed());
    if nothing_focused || pressed_on_canvas {
        response.request_focus();
    }
    if !response.has_focus() {
        return;
    }
    ctx.memory_mut(|memory| {
        memory.set_focus_lock_filter(
            response.id,
            EventFilter {
                tab: true,
                horizontal_arrows: true,
                vertical_arrows: true,
                escape: true,
            },
        )
    });
    let text_input = document.engine().penholder.is_handling_text_input();
    for input in ctx.input(|input| key_inputs(&input.events, text_input)) {
        let widget_flags = handle(document.engine_mut(), input);
        document.handle_widget_flags(widget_flags);
    }
    if text_input {
        ctx.output_mut(|output| {
            output.ime = Some(egui::output::IMEOutput {
                purpose: egui::IMEPurpose::Normal,
                rect: response.rect,
                cursor_rect: response.rect,
                should_interrupt_composition: false,
            })
        });
    }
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

    fn pressed(keyboard_key: KeyboardKey, modifiers: &[ModifierKey]) -> KeyInput {
        KeyInput::Pressed {
            keyboard_key,
            modifier_keys: modifiers.iter().copied().collect(),
        }
    }

    #[test]
    fn maps_keys() {
        assert_eq!(keyboard_key(Key::A, false), KeyboardKey::Unicode('a'));
        assert_eq!(keyboard_key(Key::A, true), KeyboardKey::Unicode('A'));
        assert_eq!(keyboard_key(Key::Num7, false), KeyboardKey::Unicode('7'));
        assert_eq!(keyboard_key(Key::Minus, false), KeyboardKey::Unicode('-'));
        assert_eq!(keyboard_key(Key::Plus, true), KeyboardKey::Unicode('+'));
        assert_eq!(keyboard_key(Key::Quote, false), KeyboardKey::Unicode('\''));
        assert_eq!(keyboard_key(Key::Space, false), KeyboardKey::Unicode(' '));
        assert_eq!(keyboard_key(Key::Enter, false), KeyboardKey::CarriageReturn);
        assert_eq!(keyboard_key(Key::Backspace, false), KeyboardKey::BackSpace);
        assert_eq!(keyboard_key(Key::Tab, true), KeyboardKey::HorizontalTab);
        assert_eq!(keyboard_key(Key::ArrowLeft, false), KeyboardKey::NavLeft);
        assert_eq!(keyboard_key(Key::ControlLeft, false), KeyboardKey::CtrlLeft);
        assert_eq!(keyboard_key(Key::F5, false), KeyboardKey::Unsupported);
        assert_eq!(keyboard_key(Key::PageUp, false), KeyboardKey::Unsupported);
    }

    #[test]
    fn text_input_takes_printable_keys_as_text() {
        let events = [
            key(Key::A, Modifiers::NONE),
            Event::Text("a".into()),
            key(Key::A, Modifiers::COMMAND),
            key(Key::Enter, Modifiers::NONE),
            key(Key::ArrowLeft, Modifiers::SHIFT | Modifiers::COMMAND),
            Event::Ime(egui::ImeEvent::Commit("日本".into())),
        ];
        assert_eq!(
            key_inputs(&events, true),
            [
                KeyInput::Text("a".into()),
                pressed(KeyboardKey::Unicode('a'), &[ModifierKey::KeyboardCtrl]),
                pressed(KeyboardKey::CarriageReturn, &[]),
                pressed(
                    KeyboardKey::NavLeft,
                    &[ModifierKey::KeyboardShift, ModifierKey::KeyboardCtrl]
                ),
                KeyInput::Text("日本".into()),
            ]
        );
    }

    #[test]
    fn without_text_input_all_keys_are_pressed_and_text_is_dropped() {
        let events = [
            key(Key::A, Modifiers::NONE),
            Event::Text("a".into()),
            key(Key::Delete, Modifiers::NONE),
        ];
        assert_eq!(
            key_inputs(&events, false),
            [
                pressed(KeyboardKey::Unicode('a'), &[]),
                pressed(KeyboardKey::Delete, &[]),
            ]
        );
    }

    #[test]
    fn ctrl_space_is_a_shortcut_key() {
        let events = [key(Key::Space, Modifiers::COMMAND)];
        for text_input in [false, true] {
            assert_eq!(
                key_inputs(&events, text_input),
                [KeyInput::Shortcut(ShortcutKey::KeyboardCtrlSpace)]
            );
        }
    }

    #[test]
    fn released_keys_are_ignored() {
        let events = [Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }];
        assert!(key_inputs(&events, false).is_empty());
    }
}
