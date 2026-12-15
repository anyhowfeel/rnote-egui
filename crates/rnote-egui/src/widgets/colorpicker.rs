//! Stroke/fill color picker: two color pads, a palette of editable color setters and a custom
//! color popup. Picking a setter assigns its color to the active pad; a custom color is written to
//! both the active pad and the active setter.

use super::i18n::{tr, trc};
use super::icons;
use eframe::egui::{self, Color32, Response, Sense, Stroke, StrokeKind, Ui, Vec2, color_picker};
use palette::{IntoColor, Okhsv, Srgb};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Pad {
    #[default]
    Stroke,
    Fill,
}

#[derive(Debug, Clone)]
pub struct ColorPicker {
    pub setters: Vec<Color32>,
    pub active_setter: Option<usize>,
    pub active_pad: Pad,
    pub vertical: bool,
}

impl Default for ColorPicker {
    fn default() -> Self {
        Self {
            setters: Self::DEFAULT_SETTERS.to_vec(),
            active_setter: None,
            active_pad: Pad::default(),
            vertical: true,
        }
    }
}

const fn rgba(r: f32, g: f32, b: f32, a: f32) -> [f32; 4] {
    [r, g, b, a]
}

const fn byte(v: f32) -> u8 {
    (v * 255.0 + 0.5) as u8
}

const fn to_color32(c: [f32; 4]) -> Color32 {
    Color32::from_rgba_premultiplied(
        byte(c[0] * c[3]),
        byte(c[1] * c[3]),
        byte(c[2] * c[3]),
        byte(c[3]),
    )
}

impl ColorPicker {
    pub const SETTER_COUNT: usize = 9;

    pub const DEFAULT_SETTERS: [Color32; Self::SETTER_COUNT] = [
        to_color32(rgba(0.0, 0.0, 0.0, 1.0)),
        to_color32(rgba(1.0, 1.0, 1.0, 1.0)),
        to_color32(rgba(0.0, 0.0, 0.0, 0.0)),
        to_color32(rgba(0.597, 0.753, 0.941, 1.0)),
        to_color32(rgba(0.101, 0.371, 0.703, 1.0)),
        to_color32(rgba(0.148, 0.632, 0.410, 1.0)),
        to_color32(rgba(0.957, 0.757, 0.066, 1.0)),
        to_color32(rgba(0.898, 0.378, 0.0, 1.0)),
        to_color32(rgba(0.644, 0.113, 0.175, 1.0)),
    ];

    const PAD_SIZE: f32 = 32.0;
    const SETTER_SIZE: f32 = 24.0;

    pub fn show(&mut self, ui: &mut Ui, stroke: &mut Color32, fill: &mut Color32) -> Response {
        let mut changed = false;
        let mut response = super::bar(ui, self.vertical, |ui| {
            changed |= self.pads(ui, stroke, fill);
            ui.separator();
            for i in 0..self.setters.len() {
                changed |= self.setter(ui, i, stroke, fill);
            }
            ui.separator();
            changed |= self.custom_color_button(ui, stroke, fill);
        })
        .response;
        if changed {
            response.mark_changed();
        }
        response
    }

    pub fn sync_active_swatch(&mut self, mut stroke: Color32, mut fill: Color32) {
        let current = *self.active_color(&mut stroke, &mut fill);
        self.active_setter = self.setters.iter().position(|color| *color == current);
    }

    fn active_color<'c>(&self, stroke: &'c mut Color32, fill: &'c mut Color32) -> &'c mut Color32 {
        match self.active_pad {
            Pad::Stroke => stroke,
            Pad::Fill => fill,
        }
    }

    fn pads(&mut self, ui: &mut Ui, stroke: &mut Color32, fill: &mut Color32) -> bool {
        let mut changed = false;
        for (pad, color, tooltip) in [
            (Pad::Stroke, *stroke, tr("Stroke Color")),
            (Pad::Fill, *fill, tr("Fill Color")),
        ] {
            let response = swatch(ui, color, Self::PAD_SIZE, self.active_pad == pad)
                .on_hover_text(format!("{tooltip}: {}", color_label(color)));
            if response.clicked() && self.active_pad != pad {
                self.active_pad = pad;
                self.active_setter = None;
                changed = true;
            }
        }
        changed
    }

    fn setter(&mut self, ui: &mut Ui, i: usize, stroke: &mut Color32, fill: &mut Color32) -> bool {
        let color = self.setters[i];
        let response = swatch(ui, color, Self::SETTER_SIZE, self.active_setter == Some(i))
            .on_hover_text(color_label(color));
        response.clicked() && self.select_setter(i, stroke, fill)
    }

    /// Assigns the color of setter `i` to the active pad. Returns whether `i` is a setter.
    pub fn select_setter(&mut self, i: usize, stroke: &mut Color32, fill: &mut Color32) -> bool {
        let Some(color) = self.setters.get(i).copied() else {
            return false;
        };
        self.active_setter = Some(i);
        *self.active_color(stroke, fill) = color;
        true
    }

    fn custom_color_button(
        &mut self,
        ui: &mut Ui,
        stroke: &mut Color32,
        fill: &mut Color32,
    ) -> bool {
        let button = icons::button(ui, "preferences-color-symbolic", &tr("Custom Color"));
        let mut changed = false;
        egui::Popup::from_toggle_button_response(&button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                let color = self.active_color(stroke, fill);
                if color_editor(ui, color) {
                    if let Some(i) = self.active_setter
                        && let Some(slot) = self.setters.get_mut(i)
                    {
                        *slot = *color;
                    }
                    changed = true;
                }
            });
        changed
    }
}

/// A color swatch button opening our consistent [`color_editor`] popup.
pub fn color_swatch_button(ui: &mut Ui, color: &mut Color32) -> Response {
    let mut response = swatch(ui, *color, 26.0, false);
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            if color_editor(ui, color) {
                response.mark_changed();
            }
        });
    response
}

/// A swatch that shows its editor in place, see [`open_color_editor`]. For use inside popups,
/// which a second popup would close.
pub fn color_swatch_toggle(ui: &mut Ui, key: &str, color: &mut Color32) {
    let id = egui::Id::unique(key);
    let open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if swatch(ui, *color, 26.0, open).clicked() {
        ui.data_mut(|d| d.insert_temp(id, !open));
    }
}

/// The editor of the [`color_swatch_toggle`] with the same `key`, if opened.
pub fn open_color_editor(ui: &mut Ui, key: &str, color: &mut Color32) -> bool {
    ui.data(|d| d.get_temp::<bool>(egui::Id::unique(key)))
        .unwrap_or(false)
        && color_editor(ui, color)
}

/// An editable, draggable palette swatch with optional removal (via popup or right-click).
pub fn palette_swatch(ui: &mut Ui, color: &mut Color32, can_remove: bool) -> (Response, bool) {
    let mut response = swatch_with_sense(ui, *color, 26.0, false, Sense::click_and_drag());
    let mut remove = false;
    egui::Popup::from_toggle_button_response(&response)
        .id(response.id.with("editor"))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            if color_editor(ui, color) {
                response.mark_changed();
            }
            if can_remove {
                ui.add_space(4.0);
                if ui
                    .add_sized(
                        egui::vec2(ui.available_width(), 24.0),
                        egui::Button::new(tr("Remove")),
                    )
                    .clicked()
                {
                    remove = true;
                    ui.close();
                }
            }
        });
    if can_remove {
        response.context_menu(|ui| {
            if ui.button(tr("Remove")).clicked() {
                remove = true;
                ui.close();
            }
        });
    }
    (response, remove)
}

/// Fixed-width HSV + RGBA color editor with evenly spaced channels and no missing-glyph icons.
pub fn color_editor(ui: &mut Ui, color: &mut Color32) -> bool {
    const WIDTH: f32 = 256.0;
    const SV_HEIGHT: f32 = 172.0;
    const BAR_HEIGHT: f32 = 18.0;

    let mut changed = false;
    let state_id = ui.scope_id().with("hsva-cache");
    let mut hsva = ui
        .data(|d| d.get_temp::<(Color32, egui::ecolor::Hsva)>(state_id))
        .filter(|(cached, _)| *cached == *color)
        .map_or_else(|| egui::ecolor::Hsva::from(*color), |(_, h)| h);

    egui::Frame::new()
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing.y = 8.0;

            let (preview_rect, _) = ui.allocate_exact_size(egui::vec2(WIDTH, 22.0), Sense::hover());
            color_picker::show_color_at(ui.painter(), *color, preview_rect);
            ui.painter().rect_stroke(
                preview_rect,
                4.0,
                ui.visuals().widgets.noninteractive.bg_stroke,
                StrokeKind::Inside,
            );

            let (sv_rect, sv_resp) =
                ui.allocate_exact_size(egui::vec2(WIDTH, SV_HEIGHT), Sense::click_and_drag());
            if let Some(pos) = sv_resp.interact_pointer_pos() {
                hsva.s = ((pos.x - sv_rect.left()) / sv_rect.width()).clamp(0.0, 1.0);
                hsva.v = (1.0 - (pos.y - sv_rect.top()) / sv_rect.height()).clamp(0.0, 1.0);
                *color = Color32::from(hsva);
                changed = true;
            }
            paint_sv_square(ui, sv_rect, hsva);

            let (hue_rect, hue_resp) =
                ui.allocate_exact_size(egui::vec2(WIDTH, BAR_HEIGHT), Sense::click_and_drag());
            if let Some(pos) = hue_resp.interact_pointer_pos() {
                hsva.h = ((pos.x - hue_rect.left()) / hue_rect.width()).clamp(0.0, 1.0);
                *color = Color32::from(hsva);
                changed = true;
            }
            paint_hue_bar(ui, hue_rect, hsva.h);

            let (alpha_rect, alpha_resp) =
                ui.allocate_exact_size(egui::vec2(WIDTH, BAR_HEIGHT), Sense::click_and_drag());
            if let Some(pos) = alpha_resp.interact_pointer_pos() {
                hsva.a = ((pos.x - alpha_rect.left()) / alpha_rect.width()).clamp(0.0, 1.0);
                *color = Color32::from(hsva);
                changed = true;
            }
            paint_alpha_bar(ui, alpha_rect, hsva);

            let mut rgba = color.to_srgba_unmultiplied();
            let mut rgba_changed = false;
            ui.columns(4, |cols| {
                for (i, label) in ["R ", "G ", "B ", "A "].into_iter().enumerate() {
                    cols[i].vertical_centered_justified(|ui| {
                        rgba_changed |= ui
                            .add(
                                egui::DragValue::new(&mut rgba[i])
                                    .range(0..=255)
                                    .prefix(label),
                            )
                            .changed();
                    });
                }
            });
            if rgba_changed {
                *color = Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3]);
                hsva = egui::ecolor::Hsva::from(*color);
                changed = true;
            }
        });

    ui.data_mut(|d| d.insert_temp(state_id, (*color, hsva)));
    changed
}

fn paint_sv_square(ui: &Ui, rect: egui::Rect, hsva: egui::ecolor::Hsva) {
    const N: usize = 16;
    let mut mesh = egui::Mesh::default();
    for y in 0..=N {
        let v = 1.0 - y as f32 / N as f32;
        let py = egui::lerp(rect.top()..=rect.bottom(), y as f32 / N as f32);
        for x in 0..=N {
            let s = x as f32 / N as f32;
            let px = egui::lerp(rect.left()..=rect.right(), s);
            let c = Color32::from(egui::ecolor::Hsva::new(hsva.h, s, v, 1.0));
            mesh.colored_vertex(egui::pos2(px, py), c);
        }
    }
    let stride = (N + 1) as u32;
    for y in 0..N as u32 {
        for x in 0..N as u32 {
            let i = y * stride + x;
            mesh.add_triangle(i, i + 1, i + stride);
            mesh.add_triangle(i + 1, i + stride + 1, i + stride);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().rect_stroke(
        rect,
        2.0,
        ui.visuals().widgets.noninteractive.bg_stroke,
        StrokeKind::Inside,
    );
    let handle = egui::pos2(
        egui::lerp(rect.left()..=rect.right(), hsva.s),
        egui::lerp(rect.bottom()..=rect.top(), hsva.v),
    );
    let fill = Color32::from(egui::ecolor::Hsva::new(hsva.h, hsva.s, hsva.v, 1.0));
    ui.painter()
        .circle(handle, 7.0, fill, egui::Stroke::new(2.0, Color32::WHITE));
    ui.painter()
        .circle_stroke(handle, 8.0, egui::Stroke::new(1.0, Color32::BLACK));
}

fn paint_hue_bar(ui: &Ui, rect: egui::Rect, hue: f32) {
    const STOPS: usize = 6;
    let mut mesh = egui::Mesh::default();
    for i in 0..=STOPS {
        let t = i as f32 / STOPS as f32;
        let x = egui::lerp(rect.left()..=rect.right(), t);
        let c = Color32::from(egui::ecolor::Hsva::new(t, 1.0, 1.0, 1.0));
        mesh.colored_vertex(egui::pos2(x, rect.top()), c);
        mesh.colored_vertex(egui::pos2(x, rect.bottom()), c);
        if i > 0 {
            let b = (i as u32 - 1) * 2;
            mesh.add_triangle(b, b + 2, b + 1);
            mesh.add_triangle(b + 2, b + 3, b + 1);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
    paint_bar_handle(ui, rect, hue);
}

fn paint_alpha_bar(ui: &Ui, rect: egui::Rect, hsva: egui::ecolor::Hsva) {
    color_picker::show_color_at(ui.painter(), Color32::TRANSPARENT, rect);
    let opaque = Color32::from(egui::ecolor::Hsva::new(hsva.h, hsva.s, hsva.v, 1.0));
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), Color32::TRANSPARENT);
    mesh.colored_vertex(rect.left_bottom(), Color32::TRANSPARENT);
    mesh.colored_vertex(rect.right_top(), opaque);
    mesh.colored_vertex(rect.right_bottom(), opaque);
    mesh.add_triangle(0, 2, 1);
    mesh.add_triangle(2, 3, 1);
    ui.painter().add(egui::Shape::mesh(mesh));
    paint_bar_handle(ui, rect, hsva.a);
}

fn paint_bar_handle(ui: &Ui, rect: egui::Rect, t: f32) {
    ui.painter().rect_stroke(
        rect,
        2.0,
        ui.visuals().widgets.noninteractive.bg_stroke,
        StrokeKind::Inside,
    );
    let x = egui::lerp(rect.left()..=rect.right(), t.clamp(0.0, 1.0));
    let handle = egui::Rect::from_center_size(
        egui::pos2(x, rect.center().y),
        egui::vec2(6.0, rect.height() + 4.0),
    );
    ui.painter().rect(
        handle,
        3.0,
        Color32::WHITE,
        egui::Stroke::new(1.0, Color32::BLACK),
        StrokeKind::Outside,
    );
}

fn swatch(ui: &mut Ui, color: Color32, size: f32, active: bool) -> Response {
    swatch_with_sense(ui, color, size, active, Sense::click())
}

fn swatch_with_sense(
    ui: &mut Ui,
    color: Color32,
    size: f32,
    active: bool,
    sense: Sense,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), sense);
    if ui.is_rect_visible(rect) {
        let inner = rect.shrink(3.0);
        color_picker::show_color_at(ui.painter(), color, inner);
        ui.painter().rect_stroke(
            inner,
            2.0,
            ui.visuals().widgets.noninteractive.bg_stroke,
            StrokeKind::Outside,
        );
        let highlight = if active {
            Some(ui.visuals().selection.bg_fill)
        } else if response.hovered() {
            Some(ui.visuals().widgets.hovered.bg_stroke.color)
        } else {
            None
        };
        if let Some(highlight) = highlight {
            ui.painter()
                .rect_stroke(rect, 4.0, Stroke::new(2.0, highlight), StrokeKind::Inside);
        }
    }
    response
}

fn near_zero(v: f64) -> bool {
    v <= f32::EPSILON as f64
}

fn near_one(v: f64) -> bool {
    v >= 1.0 - f32::EPSILON as f64
}

/// A human readable description of the hue, saturation, brightness and opacity of `color`.
pub fn color_label(color: Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied().map(|c| c as f64 / 255.0);
    let okhsv: Okhsv<f64> = Srgb::new(r, g, b).into_linear().into_color();
    let hue = okhsv.hue.into_positive_degrees();
    let (saturation, value, alpha) = (okhsv.saturation, okhsv.value, a);

    let min_saturated = near_zero(saturation);
    let min_bright = near_zero(value);
    let max_bright = near_one(value);
    let ctx = "part of string representation of a color";

    if near_zero(alpha) {
        return trc(ctx, "fully transparent");
    }
    if min_saturated && min_bright {
        return trc(ctx, "black");
    }
    if min_saturated && max_bright {
        return trc(ctx, "white");
    }

    let hue_str = match hue {
        _ if min_saturated => trc(
            "used in string representation of the current selected color",
            "grey",
        ),
        v if v < 40.0 => trc(ctx, "red"),
        v if v < 80.0 => trc(ctx, "orange"),
        v if v < 108.0 => trc(ctx, "yellow"),
        v if v < 120.0 => trc(ctx, "chartreuse-green"),
        v if v < 150.0 => trc(ctx, "green"),
        v if v < 180.0 => trc(ctx, "spring-green"),
        v if v < 210.0 => trc(ctx, "cyan"),
        v if v < 240.0 => trc(ctx, "azure"),
        v if v < 280.0 => trc(ctx, "blue"),
        v if v < 315.0 => trc(ctx, "violet"),
        v if v < 345.0 => trc(ctx, "magenta"),
        _ => trc(ctx, "rose"),
    };
    let saturation_str = match saturation {
        _ if min_saturated => String::new(),
        v if v < 0.25 => trc(ctx, "greyish"),
        v if v < 0.50 => String::new(),
        v if v < 0.75 => trc(ctx, "strong"),
        _ => trc(ctx, "vivid"),
    };
    let value_str = match value {
        v if v < 0.25 => trc(ctx, "very-dark"),
        v if v < 0.50 => trc(ctx, "dark"),
        v if v < 0.75 => trc(ctx, "mid"),
        _ => trc(ctx, "bright"),
    };
    let alpha_str = match alpha {
        v if v < 0.333 => trc(ctx, "transparent"),
        v if v < 0.667 => trc(ctx, "translucent"),
        v if v < 1.0 => trc(ctx, "slightly-translucent"),
        _ => String::new(),
    };
    [alpha_str, saturation_str, value_str, hue_str]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_extremes() {
        assert_eq!(color_label(Color32::BLACK), "black");
        assert_eq!(color_label(Color32::WHITE), "white");
        assert_eq!(color_label(Color32::TRANSPARENT), "fully transparent");
    }

    #[test]
    fn labels_hues() {
        assert!(color_label(Color32::from_rgb(255, 0, 0)).ends_with("red"));
        assert!(color_label(Color32::from_rgb(0, 0, 255)).ends_with("blue"));
        assert!(color_label(Color32::from_rgb(0, 200, 0)).ends_with("green"));
        assert!(color_label(Color32::from_rgb(128, 128, 128)).ends_with("grey"));
    }

    #[test]
    fn labels_translucency() {
        let red = Color32::from_rgba_unmultiplied(255, 0, 0, 128);
        assert!(color_label(red).starts_with("translucent"));
    }

    #[test]
    fn default_setters_match_gtk_palette() {
        let setters = ColorPicker::DEFAULT_SETTERS;
        assert_eq!(setters[0], Color32::BLACK);
        assert_eq!(setters[1], Color32::WHITE);
        assert_eq!(setters[2], Color32::TRANSPARENT);
        assert_eq!(setters[4].to_srgba_unmultiplied(), [26, 95, 179, 255]);
    }
}
