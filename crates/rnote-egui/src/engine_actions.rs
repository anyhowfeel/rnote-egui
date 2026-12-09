//! Actions on the active engine document, mirroring the GTK `win.*` actions.

use crate::clipboard::Clipboard;
use crate::engine_document::EngineDocument;
use crate::panels::actions::Action;
use eframe::egui;
use parry2d_f64::math::Vector2;
use rnote_engine::strokes::textstroke::{FontStyle, TextAttribute};
use rnote_engine::{Camera, Engine, WidgetFlags};
use std::time::Instant;

const ZOOM_STEP: f64 = 0.1;
/// egui points are 1/96 inch on Windows and most Linux setups.
const POINTS_PER_INCH: f64 = 96.0;

/// Performs `action` if it acts on the document.
///
/// Returns `None` for actions of the application, otherwise follow-up actions
/// (files pasted from the clipboard are opened).
pub fn perform(
    document: &mut EngineDocument,
    action: &Action,
    clipboard: &mut Clipboard,
    ctx: &egui::Context,
    respect_borders: bool,
) -> Option<Vec<Action>> {
    let clipboard_result = match action {
        Action::ClipboardCopy => clipboard.copy(document).map(|()| Vec::new()),
        Action::ClipboardCut => clipboard.cut(document).map(|()| Vec::new()),
        Action::ClipboardPaste => {
            let target_pos = crate::keyboard::canvas_pointer_pos(ctx).map(|pos| {
                document
                    .engine()
                    .camera
                    .transform()
                    .inverse()
                    .transform_point2(Vector2::new(pos.x.into(), pos.y.into()))
            });
            clipboard
                .paste(document, target_pos, respect_borders)
                .map(|files| files.into_iter().map(Action::OpenFile).collect())
        }
        Action::EmojiInsert(emoji) => {
            document.apply(|engine| engine.insert_emoji(emoji.clone()));
            return Some(Vec::new());
        }
        _ => {
            let widget_flags = update(document.engine_mut(), action)?;
            document.handle_widget_flags(widget_flags);
            return Some(Vec::new());
        }
    };
    Some(clipboard_result.unwrap_or_else(|e| {
        tracing::error!("{action:?} failed: {e:#}");
        Vec::new()
    }))
}

fn update(engine: &mut Engine, action: &Action) -> Option<WidgetFlags> {
    let now = Instant::now();
    Some(match action {
        Action::Undo => engine.undo(now),
        Action::Redo => engine.redo(now),
        Action::SelectPenStyle(style) => {
            if *style == engine.current_pen_style_w_override() {
                WidgetFlags::default()
            } else {
                engine.change_pen_style(*style) | engine.change_pen_style_override(None)
            }
        }
        Action::SelectionSelectAll => engine.select_all_strokes(),
        Action::SelectionDeselectAll => engine.deselect_all_strokes(),
        Action::SelectionInvertColor => engine.invert_selection_colors(),
        Action::SelectionDuplicate => engine.duplicate_selection(),
        Action::SelectionTrash => engine.trash_selection(),
        Action::TextResetAttributes => engine.text_selection_remove_attributes(),
        Action::TextApplyFont => engine.text_apply_config_font(),
        Action::TextToggleBold => engine.text_selection_toggle_attribute(
            TextAttribute::FontWeight(piet::FontWeight::BOLD.to_raw()),
        ),
        Action::TextToggleItalic => {
            engine.text_selection_toggle_attribute(TextAttribute::Style(FontStyle::Italic))
        }
        Action::TextToggleUnderline => {
            engine.text_selection_toggle_attribute(TextAttribute::Underline(true))
        }
        Action::TextToggleStrikethrough => {
            engine.text_selection_toggle_attribute(TextAttribute::Strikethrough(true))
        }
        Action::ZoomIn => zoom(engine, engine.camera.total_zoom() * (1.0 + ZOOM_STEP)),
        Action::ZoomOut => zoom(engine, engine.camera.total_zoom() / (1.0 + ZOOM_STEP)),
        Action::ZoomReset => zoom(engine, Camera::ZOOM_DEFAULT),
        Action::ZoomFitWidth => {
            let format_width = engine.document.config.format.width();
            let new_zoom =
                engine.camera.size()[0] / (format_width + 2.0 * Camera::OVERSHOOT_HORIZONTAL);
            zoom(engine, new_zoom)
        }
        Action::ZoomRealSize => {
            let dpi = engine.document.config.format.dpi();
            zoom(engine, POINTS_PER_INCH / dpi)
        }
        Action::ReturnOriginPage => {
            let width = engine.camera.size()[0];
            engine.return_to_origin(Some(width))
        }
        Action::AddPage => engine.doc_add_page_fixed_size(),
        Action::RemovePage => engine.doc_remove_page_fixed_size(),
        Action::ResizeToFitContent => engine.doc_resize_to_fit_content(),
        _ => return None,
    })
}

/// Zooms keeping the viewport center in place.
fn zoom(engine: &mut Engine, new_zoom: f64) -> WidgetFlags {
    let center = engine.camera.viewport_center();
    engine.zoom_w_timeout(new_zoom) | engine.camera.set_viewport_center(center)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyboard::{KeyInput, handle};
    use rnote_compose::penevent::{KeyboardKey, ModifierKey};
    use rnote_engine::pens::PenStyle;
    use rnote_engine::strokes::Stroke;

    fn document() -> EngineDocument {
        let mut document = EngineDocument::new(&egui::Context::default());
        document.set_viewport(egui::vec2(800.0, 600.0), 1.0);
        document
    }

    fn act(document: &mut EngineDocument, action: Action) {
        let ctx = egui::Context::default();
        let follow_ups = perform(document, &action, &mut Clipboard::default(), &ctx, false);
        assert_eq!(follow_ups, Some(Vec::new()), "{action:?}");
    }

    fn key(document: &mut EngineDocument, keyboard_key: KeyboardKey, modifiers: &[ModifierKey]) {
        let input = KeyInput::Pressed {
            keyboard_key,
            modifier_keys: modifiers.iter().copied().collect(),
        };
        let widget_flags = handle(document.engine_mut(), input);
        document.handle_widget_flags(widget_flags);
    }

    fn text(document: &mut EngineDocument, text: &str) {
        let widget_flags = handle(document.engine_mut(), KeyInput::Text(text.into()));
        document.handle_widget_flags(widget_flags);
    }

    fn texts(document: &EngineDocument) -> Vec<String> {
        document
            .engine()
            .take_snapshot()
            .stroke_components
            .values()
            .filter_map(|stroke| match stroke.as_ref() {
                Stroke::TextStroke(stroke) => Some(stroke.text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn picked_emojis_are_inserted_into_the_text() {
        let mut document = document();
        start_typing(&mut document);
        text(&mut document, "a");
        act(&mut document, Action::EmojiInsert("\u{1f600}".into()));
        assert_eq!(texts(&document), ["a\u{1f600}"]);
    }

    #[test]
    fn emojis_are_stickers_unless_text_is_edited() {
        let mut document = document();
        act(&mut document, Action::EmojiInsert("\u{1f600}".into()));
        assert_eq!(texts(&document), ["\u{1f600}"]);
        assert!(!document.engine().nothing_selected());
        assert_eq!(
            document.engine().current_pen_style_w_override(),
            PenStyle::Selector
        );
    }

    fn start_typing(document: &mut EngineDocument) {
        act(document, Action::SelectPenStyle(PenStyle::Typewriter));
        let element = rnote_compose::penpath::Element::new(Vector2::new(100.0, 100.0), 0.5);
        for event in [
            rnote_compose::PenEvent::Down {
                element,
                modifier_keys: Default::default(),
            },
            rnote_compose::PenEvent::Up {
                element,
                modifier_keys: Default::default(),
            },
        ] {
            let (_, widget_flags) =
                document
                    .engine_mut()
                    .handle_pen_event(event, None, Instant::now());
            document.handle_widget_flags(widget_flags);
        }
        assert!(document.engine().penholder.is_handling_text_input());
    }

    #[test]
    fn typewriter_edits_text_with_keys() {
        let mut document = document();
        start_typing(&mut document);
        text(&mut document, "Hello world");
        key(&mut document, KeyboardKey::BackSpace, &[]);
        key(
            &mut document,
            KeyboardKey::NavLeft,
            &[ModifierKey::KeyboardCtrl],
        );
        text(&mut document, "big ");
        key(&mut document, KeyboardKey::End, &[]);
        key(
            &mut document,
            KeyboardKey::CarriageReturn,
            &[ModifierKey::KeyboardShift],
        );
        text(&mut document, "!");
        assert_eq!(texts(&document), ["Hello big worl\n!"]);
        key(&mut document, KeyboardKey::CarriageReturn, &[]);
        assert!(!document.engine().penholder.is_handling_text_input());

        act(&mut document, Action::Undo);
        assert_ne!(texts(&document), ["Hello big worl\n!"]);
    }

    #[test]
    fn typewriter_selects_with_shift_and_replaces() {
        let mut document = document();
        start_typing(&mut document);
        text(&mut document, "abc");
        key(
            &mut document,
            KeyboardKey::NavLeft,
            &[ModifierKey::KeyboardShift],
        );
        key(
            &mut document,
            KeyboardKey::NavLeft,
            &[ModifierKey::KeyboardShift],
        );
        text(&mut document, "X");
        assert_eq!(texts(&document), ["aX"]);
        key(
            &mut document,
            KeyboardKey::Unicode('a'),
            &[ModifierKey::KeyboardCtrl],
        );
        text(&mut document, "new");
        assert_eq!(texts(&document), ["new"]);
    }

    #[test]
    fn view_actions_zoom_around_the_center() {
        let mut document = document();
        let center = document.engine().camera.viewport_center();
        act(&mut document, Action::ZoomIn);
        let camera = &document.engine().camera;
        assert!((camera.total_zoom() - 1.1).abs() < 1e-9);
        assert!((camera.viewport_center() - center).length() < 1e-6);
        act(&mut document, Action::ZoomReset);
        assert_eq!(document.engine().camera.total_zoom(), Camera::ZOOM_DEFAULT);
    }

    #[test]
    fn app_actions_are_left_to_the_app() {
        let mut document = document();
        let ctx = egui::Context::default();
        let action = Action::NewTab;
        assert_eq!(
            perform(
                &mut document,
                &action,
                &mut Clipboard::default(),
                &ctx,
                false
            ),
            None
        );
    }
}
