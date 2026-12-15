//! Per-pen option bars: the page of the active pen style is shown.

use super::actions::Action;
use super::form;
use super::labels::{builder_description, shape_builder_groups};
use super::model::{self, *};
use crate::widgets::choice::{self, Choice};
use crate::widgets::i18n::tr;
use crate::widgets::iconpicker;
use crate::widgets::icons;
use crate::widgets::strokewidthpicker::StrokeWidthPicker;
use eframe::egui::{self, Ui};
use rnote_engine::diagram::node::NodeTextStyle;

/// UI state of the pens sidebar that is not part of the engine config.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PensSidebar {
    pub brush_width: StrokeWidthPicker,
    pub shaper_width: StrokeWidthPicker,
    pub eraser_width: StrokeWidthPicker,
    pub vertical: bool,
}

impl Default for PensSidebar {
    fn default() -> Self {
        let width_range = BrushConfig::STROKE_WIDTH_MIN..=BrushConfig::STROKE_WIDTH_MAX;
        Self {
            brush_width: StrokeWidthPicker::default().with_range(width_range.clone()),
            shaper_width: StrokeWidthPicker::default()
                .with_range(ShaperConfig::STROKE_WIDTH_MIN..=ShaperConfig::STROKE_WIDTH_MAX),
            eraser_width: StrokeWidthPicker::default()
                .with_presets([12.0, 32.0, 64.0])
                .with_range(EraserConfig::WIDTH_MIN..=EraserConfig::WIDTH_MAX),
            vertical: true,
        }
    }
}

impl PensSidebar {
    /// Returns whether `config` changed.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pen: PenStyle,
        config: &mut PensConfig,
        actions: &mut Vec<Action>,
    ) -> bool {
        let before = model::snapshot(config);
        for picker in [
            &mut self.brush_width,
            &mut self.shaper_width,
            &mut self.eraser_width,
        ] {
            picker.vertical = self.vertical;
        }
        crate::widgets::bar(ui, self.vertical, |ui| match pen {
            PenStyle::Brush => brush_page(ui, &mut config.brush_config, &mut self.brush_width),
            PenStyle::Shaper => shaper_page(ui, &mut config.shaper_config, &mut self.shaper_width),
            PenStyle::Typewriter => typewriter_page(ui, &mut config.typewriter_config, actions),
            PenStyle::Eraser => eraser_page(ui, &mut config.eraser_config, &mut self.eraser_width),
            PenStyle::Selector => selector_page(ui, &mut config.selector_config, actions),
            PenStyle::Tools => tools_page(ui, &mut config.tools_config),
        });
        model::snapshot(config) != before
    }
}

fn pattern_slider(ui: &mut Ui, title: &str, value: &mut f64) -> bool {
    const VALUE_WIDTH: f32 = 64.;
    ui.horizontal(|ui| {
        let label = ui
            .allocate_ui(egui::vec2(92., 28.), |ui| {
                ui.set_min_width(92.);
                ui.label(title)
            })
            .inner;
        let range = 0.25..=4.;
        let width = ui.available_width() - VALUE_WIDTH - ui.spacing().item_spacing.x;
        let slider = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = width;
                ui.spacing_mut().slider_rail_height = 5.;
                let visuals = ui.visuals_mut();
                visuals.selection.bg_fill = visuals.hyperlink_color;
                let widgets = &mut visuals.widgets;
                for state in [
                    &mut widgets.inactive,
                    &mut widgets.hovered,
                    &mut widgets.active,
                ] {
                    state.fg_stroke.width = 2.5;
                }
                ui.add(
                    egui::Slider::new(value, range.clone())
                        .handle_shape(egui::style::HandleShape::Circle)
                        .show_value(false),
                )
                .labelled_by(label.id)
            })
            .inner;
        let number = ui
            .add_sized(
                [VALUE_WIDTH, 28.],
                egui::DragValue::new(value)
                    .range(range)
                    .speed(0.01)
                    .fixed_decimals(2)
                    .suffix("×"),
            )
            .labelled_by(label.id);
        slider.changed() || number.changed()
    })
    .inner
}

fn stroke_menu(
    ui: &mut Ui,
    options: &mut rnote_compose::style::smooth::SmoothOptions,
    brush: bool,
) {
    use egui::{Stroke, vec2};
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(32.), egui::Sense::click());
    let v = ui.style().interact(&response);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, v.corner_radius, v.weak_bg_fill);
    }
    let at = |x: f32| rect.center() + vec2(x, -x * 0.52);
    let color = v.fg_stroke.color;
    let line = |x, y| {
        ui.painter()
            .line_segment([at(x), at(y)], Stroke::new(2.4, color))
    };
    match options.line_style {
        LineStyle::Solid => {
            line(-10., 10.);
        }
        LineStyle::Dotted => {
            for x in [-9., -3., 3., 9.] {
                ui.painter().circle_filled(at(x), 1.6, color);
            }
        }
        _ => {
            for x in [-10., -2., 6.] {
                line(x, x + 4.);
            }
        }
    }
    let response = response.on_hover_text(tr("Stroke"));
    const WIDTH: f32 = 312.;
    egui::Popup::from_toggle_button_response(&response)
        .align(egui::RectAlign::RIGHT_START)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(WIDTH)
        .show(|ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing = vec2(8., 10.);
            ui.horizontal(|ui| {
                ui.strong(tr("Stroke"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if options.line_style != LineStyle::Solid
                        && ui.button(tr("Reset pattern")).clicked()
                    {
                        options.dash_length = 1.;
                        options.dash_gap = 1.;
                        if !options.line_style.is_dotted() {
                            options.line_style = LineStyle::DashedEquidistant;
                        }
                        options.update_piet_stroke_style();
                    }
                });
            });
            let dash = match options.line_style {
                LineStyle::DashedNarrow | LineStyle::DashedWide => options.line_style,
                _ => LineStyle::DashedEquidistant,
            };
            ui.columns(3, |cols| {
                for (col, (style, label)) in cols.iter_mut().zip([
                    (LineStyle::Solid, "Solid"),
                    (dash, "Dashed"),
                    (LineStyle::Dotted, "Dotted"),
                ]) {
                    let button = egui::Button::new(tr(label)).selected(options.line_style == style);
                    if col
                        .add_sized([col.available_width(), 34.], button)
                        .clicked()
                    {
                        options.update_line_style(style);
                    }
                }
            });
            if brush {
                options.update_line_cap(LineCap::Rounded);
            }
            let patterned = options.line_style != LineStyle::Solid;
            if patterned {
                let mut changed = false;
                if !options.line_style.is_dotted() {
                    changed |= pattern_slider(ui, &tr("Dash length"), &mut options.dash_length);
                }
                changed |= pattern_slider(ui, &tr("Spacing"), &mut options.dash_gap);
                if changed {
                    options.update_piet_stroke_style();
                }
            }
            let (preview, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 40.), egui::Sense::hover());
            ui.painter()
                .rect_filled(preview, 6., ui.visuals().extreme_bg_color);
            let mut sample = options.clone();
            sample.stroke_width = 3.;
            sample.update_piet_stroke_style();
            let pattern = &sample.piet_stroke_style.dash_pattern;
            let mut x = preview.left() + 10.;
            let stop = preview.right() - 10.;
            let y = preview.center().y;
            let color = ui.visuals().text_color();
            while x < stop {
                let end = (x + pattern.first().copied().unwrap_or(f64::INFINITY) as f32).min(stop);
                if sample.line_cap == LineCap::Rounded {
                    ui.painter().line_segment(
                        [egui::pos2(x, y), egui::pos2(end, y)],
                        Stroke::new(3., color),
                    );
                    for tip in [x, end] {
                        ui.painter().circle_filled(egui::pos2(tip, y), 1.5, color);
                    }
                } else {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(egui::pos2(x, y - 1.5), egui::pos2(end, y + 1.5)),
                        0.,
                        color,
                    );
                }
                x = end + pattern.get(1).copied().unwrap_or(300.) as f32;
            }
            if brush || !options.line_style.is_dotted() {
                ui.horizontal(|ui| {
                    ui.label(tr(if brush { "Pressure Curve" } else { "Line Cap" }));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if brush {
                            choice::combo(ui, "pressure", &mut options.pressure_curve);
                        } else {
                            let mut cap = options.line_cap;
                            if choice::combo(ui, "cap", &mut cap).changed() {
                                options.update_line_cap(cap);
                            }
                        }
                    });
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rnote_compose::style::smooth::SmoothOptions;
    #[test]
    fn stroke_menu_opens_and_selects_dashes() {
        let ctx = egui::Context::default();
        let mut options = SmoothOptions::default();
        let mut frame = |click: Option<egui::Pos2>| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
                ..Default::default()
            };
            if let Some(pos) = click {
                input.events.push(egui::Event::PointerMoved(pos));
                for pressed in [true, false] {
                    input.events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
            }
            let mut button = egui::Pos2::ZERO;
            let mut output = ctx.run_ui(input, |ui| {
                button = ui.next_widget_position() + egui::vec2(16., 16.);
                stroke_menu(ui, &mut options, true);
            });
            // This headless test inspects labels without uploading textures.
            output.textures_delta.clear();
            let labels = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) => {
                        Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            (button, labels)
        };
        let (button, _) = frame(None);
        frame(Some(button));
        frame(None);
        let (_, labels) = frame(None);
        let dashed = labels
            .iter()
            .find(|(text, _)| text == &tr("Dashed"))
            .expect("stroke popup");
        frame(Some(dashed.1));
        let (_, labels) = frame(None);
        assert!(labels.iter().any(|(text, _)| text == &tr("Spacing")));
        assert_eq!(options.line_style, LineStyle::DashedEquidistant);
    }
}

fn highlight_toggle(ui: &mut Ui, merge: &mut bool) {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(32.), egui::Sense::click());
    if response.clicked() {
        *merge = !*merge;
    }
    let v = ui.style().interact_selectable(&response, *merge);
    if response.hovered() || *merge {
        ui.painter()
            .rect_filled(rect, v.corner_radius, v.weak_bg_fill);
    }
    let color = v.fg_stroke.color;
    for x in [-4., 4.] {
        ui.painter().circle_filled(
            rect.center() + egui::vec2(x, 0.),
            7.,
            if *merge {
                color
            } else {
                color.gamma_multiply(0.52)
            },
        );
    }
    response.on_hover_text(if *merge {
        tr("Merged highlights · click to stack opacity")
    } else {
        tr("Stacking highlights · click to merge opacity")
    });
}

fn brush_page(ui: &mut Ui, config: &mut BrushConfig, width: &mut StrokeWidthPicker) {
    choice::segmented(ui, &mut config.style);
    match config.style {
        BrushStyle::Solid => stroke_menu(ui, &mut config.solid_options, true),
        BrushStyle::Marker => highlight_toggle(ui, &mut config.marker_options.merge_highlights),
        BrushStyle::Textured => {}
    }
    form::popup_button(ui, "settings-symbolic", &tr("Brush Configuration"), |ui| {
        form::group(ui, &tr("Path Modelling"), |ui| {
            ui.columns(PenPathBuilderType::ALL.len(), |cols| {
                for (col, builder) in cols.iter_mut().zip(PenPathBuilderType::ALL) {
                    col.with_layout(
                        egui::Layout::top_down_justified(egui::Align::Center),
                        |ui| {
                            ui.selectable_value(
                                &mut config.builder_type,
                                *builder,
                                builder.label(),
                            )
                            .on_hover_text(builder_description(*builder));
                        },
                    );
                }
            });
        });
        form::group(ui, &tr("Gestures"), |ui| {
            form::switch_row(
                ui,
                &tr("Shape Snapping"),
                &tr("Hold still at the end of a stroke"),
                &mut config.shape_recognition,
            );
            form::switch_row(
                ui,
                &tr("Snap Shapes to Grid"),
                &tr("Attach ends and corners to the background pattern"),
                &mut config.snap_to_grid,
            );
            form::switch_row(
                ui,
                &tr("Scribble to Erase"),
                &tr("Zigzag over strokes to remove them"),
                &mut config.scribble_to_erase,
            );
        });
        if config.style == BrushStyle::Marker {
            form::group(ui, &tr("Highlighter"), |ui| {
                form::switch_row(
                    ui,
                    &tr("Merge highlights"),
                    &tr("Keep one opacity for matching colors and opacity levels"),
                    &mut config.marker_options.merge_highlights,
                );
                let mut opacity = config.marker_opacity * 100.;
                if form::spin_row(
                    ui,
                    &tr("Opacity (%)"),
                    &tr("100% for an opaque marker"),
                    &mut opacity,
                    1.0..=100.0,
                    1.,
                    0,
                )
                .changed()
                {
                    config.marker_opacity = opacity / 100.;
                }
            });
        }
        form::group(ui, &tr("Textured Style"), |ui| {
            form::spin_row(
                ui,
                &tr("Density"),
                &tr("The density is the amount of dots per 10x10 area"),
                &mut config.textured_options.density,
                TexturedOptions::DENSITY_MIN..=TexturedOptions::DENSITY_MAX,
                0.1,
                1,
            );
            form::combo_row(
                ui,
                &tr("Stroke Dots Position Distribution"),
                &tr("Choose a dots position probability distribution"),
                &mut config.textured_options.distribution,
            );
        });
    });
    let stroke_width = match config.style {
        BrushStyle::Marker => &mut config.marker_options.stroke_width,
        BrushStyle::Solid => &mut config.solid_options.stroke_width,
        BrushStyle::Textured => &mut config.textured_options.stroke_width,
    };
    if width.show(ui, stroke_width).changed() {
        config.solid_options.update_piet_stroke_style();
        config.marker_options.update_piet_stroke_style();
    }
}

fn shaper_page(ui: &mut Ui, config: &mut ShaperConfig, width: &mut StrokeWidthPicker) {
    iconpicker::icon_menu_button(
        ui,
        &mut config.builder_type,
        &tr("Shape Builders"),
        |ui, value| iconpicker::grouped_icon_picker(ui, value, &shape_builder_groups()),
    );
    choice::segmented(ui, &mut config.style);
    if config.style == ShaperStyle::Smooth {
        stroke_menu(ui, &mut config.smooth_options, false);
    }
    form::popup_button(ui, "settings-symbolic", &tr("Shape Configuration"), |ui| {
        form::group(ui, &tr("Highlighting"), |ui| {
            form::switch_row(
                ui,
                &tr("Highlight-Mode"),
                &tr("Fade active color"),
                &mut config.highlight_mode,
            );
            let mut percent = (config.highlight_opacity * 100.0).round();
            if form::spin_row(
                ui,
                &tr("Highlight-Opacity"),
                &tr("Modify the highlight opacity (%)"),
                &mut percent,
                0.0..=100.0,
                1.0,
                0,
            )
            .changed()
            {
                config.highlight_opacity = percent.round() / 100.0;
            }
        });
        match config.style {
            ShaperStyle::Smooth => {}
            ShaperStyle::Textured => {
                ui.label(tr("Pencil outlines use the textured brush settings."));
            }
            ShaperStyle::Rough => form::group(ui, &tr("Rough Style"), |ui| {
                let options = &mut config.rough_options;
                form::combo_row(
                    ui,
                    &tr("Fill Style"),
                    &tr("Choose a fill style"),
                    &mut options.fill_style,
                );
                let mut degrees = options.hachure_angle.to_degrees();
                if form::spin_row(
                    ui,
                    &tr("Hachure Angle"),
                    &tr("Set the angle of hachure fills"),
                    &mut degrees,
                    -180.0..=180.0,
                    2.0,
                    0,
                )
                .changed()
                {
                    options.hachure_angle = degrees.to_radians();
                }
            }),
        }
        form::group(ui, &tr("Constraints"), |ui| {
            let constraints = &mut config.constraints;
            form::switch_row(
                ui,
                &tr("Enabled"),
                &tr("Hold Ctrl to temporarily enable/disable"),
                &mut constraints.enabled,
            );
            for (ratio, title) in [
                (ConstraintRatio::OneToOne, tr("1:1")),
                (ConstraintRatio::ThreeToTwo, tr("3:2")),
                (ConstraintRatio::Golden, tr("Golden Ratio (1:1.618)")),
            ] {
                let mut active = constraints.ratios.contains(&ratio);
                if form::switch_row(ui, &title, "", &mut active).changed() {
                    if active {
                        constraints.ratios.insert(ratio);
                    } else {
                        constraints.ratios.remove(&ratio);
                    }
                }
            }
        });
    });
    let stroke_width = match config.style {
        ShaperStyle::Smooth | ShaperStyle::Textured => &mut config.smooth_options.stroke_width,
        ShaperStyle::Rough => &mut config.rough_options.stroke_width,
    };
    if width.show(ui, stroke_width).changed() && config.style == ShaperStyle::Smooth {
        config.smooth_options.update_piet_stroke_style();
    }
}

fn action_button(
    ui: &mut Ui,
    icon: &str,
    tooltip: &str,
    action: Action,
    actions: &mut Vec<Action>,
) {
    if icons::button(ui, icon, tooltip).clicked() {
        actions.push(action);
    }
}

fn typewriter_page(ui: &mut Ui, config: &mut TypewriterConfig, actions: &mut Vec<Action>) {
    let style = &mut config.text_style;
    let font = (style.font_family.clone(), style.font_size);
    form::popup_button(
        ui,
        "pen-typewriter-fontchooser-symbolic",
        &tr("Font Chooser"),
        |ui| {
            crate::widgets::fontpicker::font_picker(ui, &mut style.font_family);
        },
    );
    ui.add(
        egui::DragValue::new(&mut style.font_size)
            .range(TextStyle::FONT_SIZE_MIN..=TextStyle::FONT_SIZE_MAX)
            .speed(1.0)
            .fixed_decimals(0),
    )
    .on_hover_text(tr("Edit Font Size"));
    if font != (style.font_family.clone(), style.font_size) {
        actions.push(Action::TextApplyFont);
    }
    action_button(
        ui,
        "selection-formula-symbolic",
        &tr("Insert LaTeX Formula"),
        Action::TextInsertFormula,
        actions,
    );
    form::popup_button(
        ui,
        "emojichooser-symbolic",
        &tr("Pick And Insert Emoji"),
        |ui| {
            if let Some(emoji) = crate::widgets::emoji::grid(ui, crate::widgets::emoji::EMOJIS) {
                actions.push(Action::EmojiInsert(emoji.to_owned()));
            }
        },
    );
    ui.separator();
    action_button(
        ui,
        "reset-state-symbolic",
        &tr("Reset Text Attributes"),
        Action::TextResetAttributes,
        actions,
    );
    action_button(
        ui,
        "text-bold-symbolic",
        &tr("Bold"),
        Action::TextToggleBold,
        actions,
    );
    action_button(
        ui,
        "text-italic-symbolic",
        &tr("Italic"),
        Action::TextToggleItalic,
        actions,
    );
    action_button(
        ui,
        "text-underline-symbolic",
        &tr("Underline"),
        Action::TextToggleUnderline,
        actions,
    );
    action_button(
        ui,
        "text-strikethrough-symbolic",
        &tr("Strikethrough"),
        Action::TextToggleStrikethrough,
        actions,
    );
    ui.separator();
    choice::segmented(ui, &mut style.alignment);
}

/// The text options of the text tool, for a shape label. Returns a picked emoji.
pub fn shape_text_bar(ui: &mut Ui, style: &mut NodeTextStyle) -> Option<&'static str> {
    let mut picked = None;
    crate::widgets::bar(ui, true, |ui| {
        form::popup_button(
            ui,
            "pen-typewriter-fontchooser-symbolic",
            &tr("Font Chooser"),
            |ui| {
                crate::widgets::fontpicker::font_picker(ui, &mut style.font_family);
            },
        );
        ui.add(
            egui::DragValue::new(&mut style.font_size)
                .range(TextStyle::FONT_SIZE_MIN..=TextStyle::FONT_SIZE_MAX)
                .speed(1.0)
                .fixed_decimals(0),
        )
        .on_hover_text(tr("Edit Font Size"));
        form::popup_button(
            ui,
            "emojichooser-symbolic",
            &tr("Pick And Insert Emoji"),
            |ui| picked = crate::widgets::emoji::grid(ui, crate::widgets::emoji::EMOJIS),
        );
        let mut color = to_color32(style.color);
        if crate::widgets::colorpicker::color_swatch_button(ui, &mut color).changed() {
            style.color = from_color32(color);
        }
        ui.separator();
        let mut bold = style.font_weight >= 700;
        if icons::button(ui, "reset-state-symbolic", &tr("Reset Text Attributes")).clicked() {
            bold = false;
            style.italic = false;
            style.underline = false;
            style.strikethrough = false;
        }
        icons::toggle(ui, &mut bold, "text-bold-symbolic", &tr("Bold"));
        if bold != (style.font_weight >= 700) {
            style.font_weight = if bold { 700 } else { 500 };
        }
        icons::toggle(ui, &mut style.italic, "text-italic-symbolic", &tr("Italic"));
        icons::toggle(
            ui,
            &mut style.underline,
            "text-underline-symbolic",
            &tr("Underline"),
        );
        icons::toggle(
            ui,
            &mut style.strikethrough,
            "text-strikethrough-symbolic",
            &tr("Strikethrough"),
        );
        ui.separator();
        choice::segmented(ui, &mut style.alignment);
    });
    picked
}

fn eraser_page(ui: &mut Ui, config: &mut EraserConfig, width: &mut StrokeWidthPicker) {
    choice::segmented(ui, &mut config.style);
    width.show(ui, &mut config.width);
}

/// The most frequent actions on a selection, shown right next to it. The destructive one is set
/// apart at the far end.
pub fn selection_bar(ui: &mut Ui, conversions: &[Action], actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.set_height(icons::BUTTON_SIZE);
        ui.spacing_mut().item_spacing.x = 4.0;
        for action in conversions {
            let (icon, tooltip) = match action {
                Action::SelectionRecognizeText => {
                    ("pen-typewriter-symbolic", tr("Convert Selection to Text"))
                }
                Action::SelectionEditFormula => ("selection-formula-symbolic", tr("Edit Formula")),
                _ => (
                    "selection-formula-symbolic",
                    tr("Convert Selection to Formula"),
                ),
            };
            action_button(ui, icon, &tooltip, action.clone(), actions);
        }
        if !conversions.is_empty() {
            ui.separator();
        }
        action_button(
            ui,
            "selection-duplicate-symbolic",
            &tr("Duplicate Selection"),
            Action::SelectionDuplicate,
            actions,
        );
        action_button(
            ui,
            "selection-invert-color-symbolic",
            &tr("Invert Color Brightness of All Selected Strokes"),
            Action::SelectionInvertColor,
            actions,
        );
        ui.separator();
        ui.visuals_mut().override_text_color = Some(ui.visuals().error_fg_color);
        action_button(
            ui,
            "selection-trash-symbolic",
            &tr("Delete Selection"),
            Action::SelectionTrash,
            actions,
        );
    });
}

fn selector_page(ui: &mut Ui, config: &mut SelectorConfig, actions: &mut Vec<Action>) {
    choice::segmented(ui, &mut config.style);
    ui.separator();
    let lock = egui::Button::image(icons::icon(
        ui,
        "selection-resize-lock-aspectratio-symbolic",
        icons::SIZE_LARGE,
    ))
    .selected(config.resize_lock_aspectratio);
    if ui
        .add(lock)
        .on_hover_text(tr("Lock Aspect Ratio While Resizing the Selection"))
        .clicked()
    {
        config.resize_lock_aspectratio = !config.resize_lock_aspectratio;
    }
    action_button(
        ui,
        "selection-select-all-symbolic",
        &tr("Select All Strokes"),
        Action::SelectionSelectAll,
        actions,
    );
    action_button(
        ui,
        "selection-deselect-all-symbolic",
        &tr("Deselect All Strokes"),
        Action::SelectionDeselectAll,
        actions,
    );
    action_button(
        ui,
        "selection-invert-color-symbolic",
        &tr("Invert Color Brightness of All Selected Strokes"),
        Action::SelectionInvertColor,
        actions,
    );
    action_button(
        ui,
        "selection-duplicate-symbolic",
        &tr("Duplicate Selection"),
        Action::SelectionDuplicate,
        actions,
    );
    action_button(
        ui,
        "selection-trash-symbolic",
        &tr("Delete Selection"),
        Action::SelectionTrash,
        actions,
    );
}

fn tools_page(ui: &mut Ui, config: &mut ToolsConfig) {
    choice::segmented(ui, &mut config.style);
    let vertical_space = &mut config.verticalspace_tool_config;
    form::popup_button(
        ui,
        "settings-symbolic",
        &tr("Vertical-Space Tool Configuration"),
        |ui| {
            form::switch_row(
                ui,
                &tr("Limit movement to Vertical Page Borders"),
                &tr(
                    "Only select elements that are inside or below the\npage selected, not ones on the left/right",
                ),
                &mut vertical_space.limit_movement_vertical_borders,
            );
            form::switch_row(
                ui,
                &tr("Limit movement to Horizontal Page Borders"),
                &tr(
                    "Only select elements between the current position\nand the next horizontal border below",
                ),
                &mut vertical_space.limit_movement_horizontal_borders,
            );
        },
    );
}
