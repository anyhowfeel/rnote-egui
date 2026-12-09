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
#[derive(Debug, Clone)]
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

fn brush_page(ui: &mut Ui, config: &mut BrushConfig, width: &mut StrokeWidthPicker) {
    choice::segmented(ui, &mut config.style);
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
        form::group(ui, &tr("Solid Style"), |ui| {
            form::combo_row(
                ui,
                &tr("Pressure Curve"),
                &tr("Choose a pressure curve"),
                &mut config.solid_options.pressure_curve,
            );
        });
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
    width.show(ui, stroke_width);
}

fn shaper_page(ui: &mut Ui, config: &mut ShaperConfig, width: &mut StrokeWidthPicker) {
    iconpicker::icon_menu_button(
        ui,
        &mut config.builder_type,
        &tr("Shape Builders"),
        |ui, value| iconpicker::grouped_icon_picker(ui, value, &shape_builder_groups()),
    );
    choice::segmented(ui, &mut config.style);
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
            ShaperStyle::Smooth => form::group(ui, &tr("Smooth Style"), |ui| {
                let options = &mut config.smooth_options;
                let mut line_cap = options.line_cap;
                if form::combo_row(ui, &tr("Line Cap"), &tr("Choose a line cap"), &mut line_cap)
                    .changed()
                {
                    options.update_line_cap(line_cap);
                }
                let mut line_style = options.line_style;
                if form::combo_row(
                    ui,
                    &tr("Line Style"),
                    &tr("Choose a line style"),
                    &mut line_style,
                )
                .changed()
                {
                    options.update_line_style(line_style);
                }
            }),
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
        ShaperStyle::Smooth => &mut config.smooth_options.stroke_width,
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
