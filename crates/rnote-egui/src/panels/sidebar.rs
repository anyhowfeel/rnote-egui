//! The window sidebar (`sidebar.ui`): a header bar with a view switcher between the workspace
//! browser and the settings panel.

use super::actions::Action;
use super::headerbar::HeaderBar;
use super::menus::{self, AppMenuState, Side};
use crate::theme;
use crate::widgets::i18n::tr;
use crate::widgets::icons;
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SidebarPage {
    #[default]
    #[serde(alias = "Diagram")]
    Workspace,
    Settings,
}

impl SidebarPage {
    fn icon(self) -> &'static str {
        match self {
            Self::Workspace => "workspacebrowser-symbolic",
            Self::Settings => "settings-symbolic",
        }
    }

    fn title(self) -> String {
        match self {
            Self::Workspace => tr("Workspace"),
            Self::Settings => tr("Settings"),
        }
    }
}

pub struct Sidebar<'a> {
    pub page: &'a mut SidebarPage,
    pub shown: &'a mut bool,
    /// Collapsed, the sidebar overlays the content and has a close button instead of the app menu.
    pub collapsed: bool,
    pub window_controls: bool,
    pub app_menu: &'a mut AppMenuState,
}

impl Sidebar<'_> {
    pub fn show(
        self,
        ui: &mut Ui,
        actions: &mut Vec<Action>,
        add_page: impl FnOnce(&mut Ui, SidebarPage, &mut Vec<Action>),
    ) {
        let Self {
            page,
            shown,
            collapsed,
            window_controls,
            app_menu,
        } = self;
        let side = menus::sidebar_side(app_menu);
        let close_icon = match side {
            Side::Left => "dir-left-symbolic",
            Side::Right => "dir-right-symbolic",
        };
        let mut hide = false;
        egui::Panel::top("sidebar-header")
            .exact_size(theme::HEADERBAR_HEIGHT)
            .frame(theme::headerbar_frame(ui))
            .show_separator_line(true)
            .show(ui, |ui| {
                HeaderBar {
                    id: "sidebar-header",
                    window_controls,
                }
                .show(
                    ui,
                    |ui| {
                        if collapsed
                            && side == Side::Right
                            && icons::button(ui, close_icon, &tr("Hide Sidebar")).clicked()
                        {
                            hide = true;
                        }
                    },
                    |ui| view_switcher(ui, page),
                    |ui| {
                        if collapsed
                            && side == Side::Left
                            && icons::button(ui, close_icon, &tr("Hide Sidebar")).clicked()
                        {
                            *shown = false;
                        }
                        if !collapsed {
                            icons::menu_button(ui, "misc-menu-symbolic", &tr("App Menu"), |ui| {
                                menus::app_menu_contents(ui, app_menu, actions)
                            });
                        }
                    },
                );
            });
        if hide {
            *shown = false;
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::palette(ui).sidebar_bg))
            .show(ui, |ui| add_page(ui, *page, actions));
    }
}

/// `AdwViewSwitcherTitle`: segmented toggle with icon and title per page,
/// collapsing gracefully to icon-only when the sidebar is narrow.
fn view_switcher(ui: &mut Ui, page: &mut SidebarPage) {
    let p = theme::palette(ui);
    let compact = ui.available_width() < 250.0;
    ui.spacing_mut().item_spacing.x = 2.0;
    ui.spacing_mut().button_padding = egui::vec2(6.0, 4.0);
    for candidate in [SidebarPage::Workspace, SidebarPage::Settings] {
        let active = *page == candidate;
        let title = candidate.title();
        let mut button = if compact {
            egui::Button::image(icons::icon(ui, candidate.icon(), icons::SIZE_SMALL))
                .min_size(egui::vec2(34.0, 30.0))
        } else {
            let label = if active {
                egui::RichText::new(&title).size(12.5).strong().color(p.fg)
            } else {
                egui::RichText::new(&title).size(12.5).color(p.fg_muted)
            };
            egui::Button::image_and_text(
                icons::icon(ui, candidate.icon(), icons::SIZE_SMALL),
                label,
            )
            .min_size(egui::vec2(0.0, 30.0))
        };
        if active {
            button = button
                .fill(ui.visuals().selection.bg_fill)
                .stroke(egui::Stroke::new(1.0, p.accent));
        } else {
            button = button
                .fill(egui::Color32::TRANSPARENT)
                .stroke(egui::Stroke::NONE);
        }
        let resp = ui.add(button).on_hover_text(&title);
        if resp.clicked() {
            *page = candidate;
        }
    }
}
