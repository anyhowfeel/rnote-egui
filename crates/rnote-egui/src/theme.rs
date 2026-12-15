//! Color-critical Studio Neutral (`R = G = B`) palette, metrics and frames for light and dark mode.
//! Strictly achromatic neutral surfaces prevent simultaneous contrast illusions when judging ink
//! colors on the canvas, paired with a single technical accent (`#0D99FF`).

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontFamily, FontId, Frame, Margin, Shadow, Stroke, Style,
    TextStyle, Theme, ThemePreference, Ui, Visuals, style::ScrollStyle,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ColorScheme {
    #[default]
    System,
    Light,
    Dark,
}

pub struct Palette {
    pub window_bg: Color32,
    pub view_bg: Color32,
    pub headerbar_bg: Color32,
    pub sidebar_bg: Color32,
    pub card_bg: Color32,
    pub popover_bg: Color32,
    pub fg: Color32,
    pub fg_muted: Color32,
    pub accent_bg: Color32,
    pub accent_fg: Color32,
    /// Accent for text and outlines on the window background.
    pub accent: Color32,
    pub destructive: Color32,
    pub borders: Color32,
    pub borders_subtle: Color32,
    pub shade: Color32,
    /// The canvas area around the document (`.canvas_scroller`).
    pub canvas_bg: Color32,
}

const fn gray(v: u8, alpha: u8) -> Color32 {
    Color32::from_rgba_premultiplied(
        (v as u16 * alpha as u16 / 255) as u8,
        (v as u16 * alpha as u16 / 255) as u8,
        (v as u16 * alpha as u16 / 255) as u8,
        alpha,
    )
}

pub const LIGHT: Palette = Palette {
    window_bg: Color32::from_rgb(0xF5, 0xF5, 0xF5),
    view_bg: Color32::WHITE,
    headerbar_bg: Color32::WHITE,
    sidebar_bg: Color32::from_rgb(0xEB, 0xEB, 0xEB),
    card_bg: Color32::WHITE,
    popover_bg: Color32::WHITE,
    fg: Color32::from_rgb(0x17, 0x17, 0x17),
    fg_muted: Color32::from_rgb(0x6B, 0x6B, 0x6B),
    accent_bg: Color32::from_rgb(0x0D, 0x99, 0xFF),
    accent_fg: Color32::WHITE,
    accent: Color32::from_rgb(0x00, 0x7A, 0xD9),
    destructive: Color32::from_rgb(0xC9, 0x2A, 0x2A),
    borders: Color32::from_rgb(0xD4, 0xD4, 0xD4),
    borders_subtle: Color32::from_rgb(0xE5, 0xE5, 0xE5),
    shade: gray(0, 22),
    canvas_bg: Color32::from_rgb(0xDF, 0xDF, 0xDF),
};

pub const DARK: Palette = Palette {
    window_bg: Color32::from_rgb(0x25, 0x25, 0x25),
    view_bg: Color32::from_rgb(0x1E, 0x1E, 0x1E),
    headerbar_bg: Color32::from_rgb(0x2C, 0x2C, 0x2C),
    sidebar_bg: Color32::from_rgb(0x2C, 0x2C, 0x2C),
    card_bg: Color32::from_rgb(0x33, 0x33, 0x33),
    popover_bg: Color32::from_rgb(0x33, 0x33, 0x33),
    fg: Color32::from_rgb(0xEC, 0xEC, 0xEC),
    fg_muted: Color32::from_rgb(0x99, 0x99, 0x99),
    accent_bg: Color32::from_rgb(0x0D, 0x99, 0xFF),
    accent_fg: Color32::WHITE,
    accent: Color32::from_rgb(0x4D, 0xB5, 0xFF),
    destructive: Color32::from_rgb(0xFF, 0x6B, 0x6B),
    borders: Color32::from_rgb(0x44, 0x44, 0x44),
    borders_subtle: Color32::from_rgb(0x3B, 0x3B, 0x3B),
    shade: gray(0, 100),
    canvas_bg: Color32::from_rgb(0x1E, 0x1E, 0x1E),
};

pub fn palette(ui: &Ui) -> &'static Palette {
    if ui.visuals().dark_mode {
        &DARK
    } else {
        &LIGHT
    }
}

pub const HEADERBAR_HEIGHT: f32 = 46.0;
pub const TABBAR_HEIGHT: f32 = 36.0;
const BUTTON_RADIUS: u8 = 7;
const CARD_RADIUS: u8 = 10;

pub fn install(ctx: &Context, scheme: ColorScheme) {
    ctx.set_style_of(Theme::Light, style(&LIGHT, false));
    ctx.set_style_of(Theme::Dark, style(&DARK, true));
    set_color_scheme(ctx, scheme);
}

pub fn set_color_scheme(ctx: &Context, scheme: ColorScheme) {
    ctx.set_theme(match scheme {
        ColorScheme::System => ThemePreference::System,
        ColorScheme::Light => ThemePreference::Light,
        ColorScheme::Dark => ThemePreference::Dark,
    });
}

/// Applies `scheme` every frame, wherever it was changed, and swaps the window icon whenever
/// the resolved theme flips (including system theme changes).
pub fn sync(ctx: &Context, scheme: ColorScheme) {
    set_color_scheme(ctx, scheme);
    let theme = ctx.theme();
    let id = egui::Id::unique("window-icon-theme");
    if ctx.data(|d| d.get_temp::<Theme>(id)) != Some(theme) {
        ctx.data_mut(|d| d.insert_temp(id, theme));
        ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(std::sync::Arc::new(
            window_icon(theme),
        ))));
    }
}

pub fn window_icon(theme: Theme) -> egui::IconData {
    let png: &[u8] = match theme {
        Theme::Light => include_bytes!("../data/icons/rnote-256.png"),
        Theme::Dark => include_bytes!("../data/icons/rnote-dark-256.png"),
    };
    eframe::icon_data::from_png_bytes(png).expect("the bundled icons are valid pngs")
}

/// The app logo matching the current theme.
pub fn logo_icon(ui: &Ui) -> &'static str {
    if ui.visuals().dark_mode {
        "rnote-dark"
    } else {
        "rnote"
    }
}

/// `alpha(currentColor, a)` over the window background, as Adwaita tints buttons.
fn current_color(p: &Palette, alpha: f32) -> Color32 {
    p.fg.gamma_multiply(alpha)
}

fn style(p: &Palette, dark: bool) -> Style {
    let mut style = Style {
        visuals: visuals(p, dark),
        ..Style::default()
    };
    style.text_styles = [
        (TextStyle::Small, 12.0),
        (TextStyle::Body, 14.5),
        (TextStyle::Button, 14.5),
        (TextStyle::Heading, 15.0),
        (TextStyle::Monospace, 13.5),
    ]
    .into_iter()
    .map(|(text_style, size)| {
        let family = if text_style == TextStyle::Monospace {
            FontFamily::Monospace
        } else {
            FontFamily::Proportional
        };
        (text_style, FontId::new(size, family))
    })
    .collect();
    let spacing = &mut style.spacing;
    spacing.item_spacing = egui::vec2(6.0, 6.0);
    spacing.button_padding = egui::vec2(10.0, 5.0);
    spacing.interact_size = egui::vec2(24.0, 24.0);
    spacing.menu_margin = Margin::same(10);
    spacing.window_margin = Margin::same(12);
    spacing.slider_width = 230.0;
    spacing.combo_height = 300.0;
    spacing.scroll = ScrollStyle::solid();
    style.interaction.tooltip_delay = 0.5;
    style
}

fn visuals(p: &Palette, dark: bool) -> Visuals {
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    let radius = CornerRadius::same(BUTTON_RADIUS);
    let fg = |alpha| Stroke::new(1.0, p.fg.gamma_multiply(alpha));
    let widgets = &mut v.widgets;
    widgets.noninteractive.bg_fill = p.window_bg;
    widgets.noninteractive.weak_bg_fill = p.window_bg;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.borders);
    widgets.noninteractive.fg_stroke = fg(1.0);
    widgets.noninteractive.corner_radius = radius;
    for (state, alpha, stroke, text_alpha) in [
        (
            &mut widgets.inactive,
            0.06,
            Stroke::new(1.0, p.borders),
            1.0,
        ),
        (&mut widgets.hovered, 0.12, Stroke::new(1.0, p.borders), 1.0),
        (&mut widgets.active, 0.22, Stroke::new(1.0, p.accent), 1.0),
        (&mut widgets.open, 0.12, Stroke::new(1.0, p.accent), 1.0),
    ] {
        state.bg_fill = current_color(p, alpha);
        state.weak_bg_fill = current_color(p, alpha);
        state.bg_stroke = stroke;
        state.fg_stroke = fg(text_alpha);
        state.corner_radius = radius;
        state.expansion = 0.0;
    }
    v.selection.bg_fill = p.accent_bg.gamma_multiply(if dark { 0.28 } else { 0.16 });
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.text_edit_bg_color = Some(if dark { p.view_bg } else { p.window_bg });
    v.override_text_color = None;
    v.weak_text_alpha = 0.62;
    v.hyperlink_color = p.accent;
    v.faint_bg_color = current_color(p, 0.04);
    v.extreme_bg_color = p.view_bg;
    v.error_fg_color = p.destructive;
    v.window_fill = p.popover_bg;
    v.window_stroke = Stroke::new(1.0, p.borders);
    v.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    v.window_shadow = Shadow {
        offset: [0, 4],
        blur: 16,
        spread: 0,
        color: p.shade.gamma_multiply(2.0),
    };
    v.popup_shadow = Shadow {
        offset: [0, 2],
        blur: 8,
        spread: 0,
        color: p.shade.gamma_multiply(2.0),
    };
    v.menu_corner_radius = CornerRadius::same(CARD_RADIUS);
    v.panel_fill = p.window_bg;
    v.window_highlight_topmost = false;
    v.indent_has_left_vline = false;
    v.slider_trailing_fill = true;
    v.text_cursor.stroke = Stroke::new(2.0, p.accent);
    v
}

/// The header bar: flat background with a bottom shade (`top-bar-style: raised`).
pub fn headerbar_frame(ui: &Ui) -> Frame {
    Frame::new()
        .fill(palette(ui).headerbar_bg)
        .inner_margin(Margin::symmetric(6, 6))
}

/// The floating toolbars above the canvas (`.overlay_toolbar`).
pub fn overlay_toolbar_frame(ui: &Ui) -> Frame {
    let p = palette(ui);
    Frame::new()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0, p.borders))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::same(6))
        .shadow(Shadow {
            offset: [0, 3],
            blur: 10,
            spread: 0,
            color: p.shade,
        })
}

/// A boxed list (`.boxed-list`, `AdwPreferencesGroup`).
pub fn card_frame(ui: &Ui) -> Frame {
    let p = palette(ui);
    Frame::new()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0, p.borders))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::symmetric(14, 10))
        .shadow(Shadow {
            offset: [0, 1],
            blur: 3,
            spread: 0,
            color: p.shade,
        })
}

/// Paints a crisp 1px horizontal divider inside a card.
pub fn paint_card_divider(ui: &Ui) {
    let rect = ui.available_rect_before_wrap();
    ui.painter().hline(
        rect.x_range(),
        rect.top(),
        Stroke::new(1.0, palette(ui).borders_subtle),
    );
}

/// A button with Adwaita's `suggested-action` style.
pub fn suggested_button(ui: &Ui, text: &str) -> egui::Button<'static> {
    let p = palette(ui);
    egui::Button::new(egui::RichText::new(text).color(p.accent_fg).strong())
        .fill(p.accent_bg)
        .stroke(Stroke::NONE)
}
