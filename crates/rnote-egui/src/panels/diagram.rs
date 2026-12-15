//! Lucidchart-grade diagramming UI: shape library panel, floating properties & style inspector,
//! and interactive canvas overlay (anchor ports, resize handles, smart guides, quick-add arrows,
//! connector rubber-band preview, and inline text editing).
//!
//! Styled strictly with the Studio Neutral (`R = G = B`) palette and `#0D99FF` technical accent
//! defined in [`crate::theme`].

use crate::panels::form;
use crate::theme;
use crate::widgets::colorpicker;
use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Id, Margin, Order, Pos2, Rect, Response,
    RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, epaint, pos2, vec2,
};
use rnote_engine::diagram::DiagramId;

// ---------------------------------------------------------------------------
// Data View-Models & Actions
// ---------------------------------------------------------------------------

pub use rnote_engine::diagram::DiagramShapeKind;
use rnote_engine::diagram::LineDashStyle;

/// Collapsible categories in the left shape library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagramShapeCategory {
    Flowchart,
    Basic,
    UmlAndArchitecture,
    Containers,
}

impl DiagramShapeCategory {
    pub const ALL: [Self; 4] = [
        Self::Flowchart,
        Self::Basic,
        Self::UmlAndArchitecture,
        Self::Containers,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Flowchart => "Flowchart",
            Self::Basic => "Basic",
            Self::UmlAndArchitecture => "UML & Architecture",
            Self::Containers => "Containers",
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Flowchart => 0,
            Self::Basic => 1,
            Self::UmlAndArchitecture => 2,
            Self::Containers => 3,
        }
    }
}

/// Metadata entry for a single shape tile in the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagramShapeItem {
    pub kind: DiagramShapeKind,
    pub name: &'static str,
    pub category: DiagramShapeCategory,
    pub keywords: &'static str,
}

/// Canonical catalog of all 18 diagram shapes.
pub const SHAPE_CATALOG: &[DiagramShapeItem] = &[
    // Flowchart (6)
    DiagramShapeItem {
        kind: DiagramShapeKind::Rectangle,
        name: "Rectangle",
        category: DiagramShapeCategory::Flowchart,
        keywords: "box process step rect square",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::RoundedRect,
        name: "Rounded Rect",
        category: DiagramShapeCategory::Flowchart,
        keywords: "process card rounded box",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Diamond,
        name: "Diamond",
        category: DiagramShapeCategory::Flowchart,
        keywords: "decision condition branch if",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Stadium,
        name: "Stadium",
        category: DiagramShapeCategory::Flowchart,
        keywords: "terminator start end pill",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Parallelogram,
        name: "Parallelogram",
        category: DiagramShapeCategory::Flowchart,
        keywords: "data input output io",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Subroutine,
        name: "Subroutine",
        category: DiagramShapeCategory::Flowchart,
        keywords: "predefined process function module",
    },
    // Basic (5)
    DiagramShapeItem {
        kind: DiagramShapeKind::Circle,
        name: "Circle",
        category: DiagramShapeCategory::Basic,
        keywords: "oval ellipse connector node",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Triangle,
        name: "Triangle",
        category: DiagramShapeCategory::Basic,
        keywords: "merge extract warning delta",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Trapezoid,
        name: "Trapezoid",
        category: DiagramShapeCategory::Basic,
        keywords: "manual operation polygon",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Hexagon,
        name: "Hexagon",
        category: DiagramShapeCategory::Basic,
        keywords: "preparation loop setup",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Callout,
        name: "Callout",
        category: DiagramShapeCategory::Basic,
        keywords: "speech bubble annotation comment",
    },
    // UML & Architecture (4)
    DiagramShapeItem {
        kind: DiagramShapeKind::UmlClass,
        name: "UML Class",
        category: DiagramShapeCategory::UmlAndArchitecture,
        keywords: "class object struct interface table",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Actor,
        name: "Actor",
        category: DiagramShapeCategory::UmlAndArchitecture,
        keywords: "user person stick figure role",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Cylinder,
        name: "Cylinder",
        category: DiagramShapeCategory::UmlAndArchitecture,
        keywords: "database db storage disk",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Cloud,
        name: "Cloud",
        category: DiagramShapeCategory::UmlAndArchitecture,
        keywords: "network internet aws service",
    },
    // Containers (3)
    DiagramShapeItem {
        kind: DiagramShapeKind::Container,
        name: "Container",
        category: DiagramShapeCategory::Containers,
        keywords: "group swimlane frame boundary",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::Document,
        name: "Document",
        category: DiagramShapeCategory::Containers,
        keywords: "file report page artifact",
    },
    DiagramShapeItem {
        kind: DiagramShapeKind::StickyNote,
        name: "Sticky Note",
        category: DiagramShapeCategory::Containers,
        keywords: "note memo postit comment",
    },
];

/// Quick-insert diagram templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagramTemplateKind {
    BasicFlowchart,
    MicroserviceArchitecture,
    DecisionTree,
    UmlClassDiagram,
}

impl DiagramTemplateKind {
    pub const ALL: [Self; 4] = [
        Self::BasicFlowchart,
        Self::MicroserviceArchitecture,
        Self::DecisionTree,
        Self::UmlClassDiagram,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::BasicFlowchart => "Basic Flowchart",
            Self::MicroserviceArchitecture => "Microservice Architecture",
            Self::DecisionTree => "Decision Tree",
            Self::UmlClassDiagram => "UML Class Diagram",
        }
    }

    pub const fn subtitle(self) -> &'static str {
        match self {
            Self::BasicFlowchart => "Start, process, decision & end",
            Self::MicroserviceArchitecture => "Gateway, services & database",
            Self::DecisionTree => "Root condition & leaf outcomes",
            Self::UmlClassDiagram => "Classes with inheritance links",
        }
    }
}

/// Eight Lucidchart-inspired theme preset swatches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagramThemePreset {
    Ocean,
    Emerald,
    Amber,
    Rose,
    Violet,
    Slate,
    Dark,
    Minimal,
}

/// Resolved colors for a [`DiagramThemePreset`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagramThemeColors {
    pub fill: Color32,
    pub border: Color32,
    pub text: Color32,
    pub connector: Color32,
}

impl DiagramThemePreset {
    pub const ALL: [Self; 8] = [
        Self::Ocean,
        Self::Emerald,
        Self::Amber,
        Self::Rose,
        Self::Violet,
        Self::Slate,
        Self::Dark,
        Self::Minimal,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Ocean => "Ocean",
            Self::Emerald => "Emerald",
            Self::Amber => "Amber",
            Self::Rose => "Rose",
            Self::Violet => "Violet",
            Self::Slate => "Slate",
            Self::Dark => "Dark",
            Self::Minimal => "Minimal",
        }
    }

    pub const fn colors(self) -> DiagramThemeColors {
        match self {
            Self::Ocean => DiagramThemeColors {
                fill: Color32::from_rgb(0xE8, 0xF4, 0xFD),
                border: Color32::from_rgb(0x0D, 0x99, 0xFF),
                text: Color32::from_rgb(0x0B, 0x3B, 0x60),
                connector: Color32::from_rgb(0x0D, 0x99, 0xFF),
            },
            Self::Emerald => DiagramThemeColors {
                fill: Color32::from_rgb(0xE6, 0xF7, 0xF0),
                border: Color32::from_rgb(0x10, 0xB9, 0x81),
                text: Color32::from_rgb(0x06, 0x4E, 0x3B),
                connector: Color32::from_rgb(0x05, 0x96, 0x69),
            },
            Self::Amber => DiagramThemeColors {
                fill: Color32::from_rgb(0xFE, 0xF6, 0xE6),
                border: Color32::from_rgb(0xF5, 0x9E, 0x0B),
                text: Color32::from_rgb(0x78, 0x35, 0x0F),
                connector: Color32::from_rgb(0xD9, 0x77, 0x06),
            },
            Self::Rose => DiagramThemeColors {
                fill: Color32::from_rgb(0xFE, 0xEC, 0xEF),
                border: Color32::from_rgb(0xF4, 0x3F, 0x5E),
                text: Color32::from_rgb(0x88, 0x13, 0x37),
                connector: Color32::from_rgb(0xE1, 0x1D, 0x48),
            },
            Self::Violet => DiagramThemeColors {
                fill: Color32::from_rgb(0xF3, 0xEE, 0xFE),
                border: Color32::from_rgb(0x8B, 0x5C, 0xF6),
                text: Color32::from_rgb(0x4C, 0x1D, 0x95),
                connector: Color32::from_rgb(0x7C, 0x3A, 0xED),
            },
            Self::Slate => DiagramThemeColors {
                fill: Color32::from_rgb(0xF1, 0xF5, 0xF9),
                border: Color32::from_rgb(0x64, 0x74, 0x8B),
                text: Color32::from_rgb(0x1E, 0x29, 0x3B),
                connector: Color32::from_rgb(0x47, 0x55, 0x69),
            },
            Self::Dark => DiagramThemeColors {
                fill: Color32::from_rgb(0x26, 0x26, 0x26),
                border: Color32::from_rgb(0x52, 0x52, 0x52),
                text: Color32::from_rgb(0xF5, 0xF5, 0xF5),
                connector: Color32::from_rgb(0xA3, 0xA3, 0xA3),
            },
            Self::Minimal => DiagramThemeColors {
                fill: Color32::WHITE,
                border: Color32::from_rgb(0x17, 0x17, 0x17),
                text: Color32::from_rgb(0x17, 0x17, 0x17),
                connector: Color32::from_rgb(0x17, 0x17, 0x17),
            },
        }
    }
}

/// Connector routing geometry mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DiagramRoutingMode {
    Straight,
    #[default]
    Elbow,
    Curved,
}

impl DiagramRoutingMode {
    pub const ALL: [Self; 3] = [Self::Straight, Self::Elbow, Self::Curved];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Straight => "Straight",
            Self::Elbow => "Elbow",
            Self::Curved => "Curved",
        }
    }
}

/// Connector start/end arrowhead ornament.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DiagramArrowhead {
    None,
    Open,
    #[default]
    Filled,
    Diamond,
    Circle,
    /// Database cardinality marks.
    ExactlyOne,
    ZeroOrOne,
    Many,
    OneOrMany,
    ZeroOrMany,
}

impl DiagramArrowhead {
    pub const ALL: [Self; 10] = [
        Self::None,
        Self::Open,
        Self::Filled,
        Self::Diamond,
        Self::Circle,
        Self::ExactlyOne,
        Self::ZeroOrOne,
        Self::Many,
        Self::OneOrMany,
        Self::ZeroOrMany,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Open => "Open Arrow",
            Self::Filled => "Filled Arrow",
            Self::Diamond => "Diamond",
            Self::Circle => "Circle",
            Self::ExactlyOne => "Exactly one",
            Self::ZeroOrOne => "Zero or one",
            Self::Many => "Many",
            Self::OneOrMany => "One or many",
            Self::ZeroOrMany => "Zero or many",
        }
    }
}

/// Alignment operations for selected diagram nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagramAlignOp {
    Left,
    Center,
    Right,
    Top,
    Middle,
    Bottom,
}

impl DiagramAlignOp {
    pub const ALL: [Self; 6] = [
        Self::Left,
        Self::Center,
        Self::Right,
        Self::Top,
        Self::Middle,
        Self::Bottom,
    ];

    pub const fn tooltip(self) -> &'static str {
        match self {
            Self::Left => "Align Left",
            Self::Center => "Align Center Horizontally",
            Self::Right => "Align Right",
            Self::Top => "Align Top",
            Self::Middle => "Align Middle Vertically",
            Self::Bottom => "Align Bottom",
        }
    }
}

/// Equal-spacing distribution operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagramDistributeOp {
    Horizontal,
    Vertical,
}

/// Layer ordering operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagramZOrderOp {
    BringToFront,
    SendToBack,
}

/// Cardinal anchor port side on a diagram node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagramPortSide {
    Top,
    Right,
    Bottom,
    Left,
}

impl DiagramPortSide {
    pub const ALL: [Self; 4] = [Self::Top, Self::Right, Self::Bottom, Self::Left];

    pub fn port_pos(self, rect: Rect) -> Pos2 {
        match self {
            Self::Top => pos2(rect.center().x, rect.top()),
            Self::Right => pos2(rect.right(), rect.center().y),
            Self::Bottom => pos2(rect.center().x, rect.bottom()),
            Self::Left => pos2(rect.left(), rect.center().y),
        }
    }

    /// Where the connect dot sits, clear of the shape and its resize handles.
    pub fn dot_pos(self, rect: Rect) -> Pos2 {
        self.port_pos(rect) + self.outward_normal() * 16.0
    }

    pub fn outward_normal(self) -> Vec2 {
        match self {
            Self::Top => vec2(0.0, -1.0),
            Self::Right => vec2(1.0, 0.0),
            Self::Bottom => vec2(0.0, 1.0),
            Self::Left => vec2(-1.0, 0.0),
        }
    }
}

/// Eight resize handles on a selection bounding box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DiagramResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl DiagramResizeHandle {
    pub const ALL: [Self; 8] = [
        Self::TopLeft,
        Self::Top,
        Self::TopRight,
        Self::Right,
        Self::BottomRight,
        Self::Bottom,
        Self::BottomLeft,
        Self::Left,
    ];

    pub fn pos(self, rect: Rect) -> Pos2 {
        match self {
            Self::TopLeft => rect.left_top(),
            Self::Top => pos2(rect.center().x, rect.top()),
            Self::TopRight => rect.right_top(),
            Self::Right => pos2(rect.right(), rect.center().y),
            Self::BottomRight => rect.right_bottom(),
            Self::Bottom => pos2(rect.center().x, rect.bottom()),
            Self::BottomLeft => rect.left_bottom(),
            Self::Left => pos2(rect.left(), rect.center().y),
        }
    }

    pub fn is_corner(self, rect: Rect) -> bool {
        let pos = self.pos(rect);
        pos.x != rect.center().x && pos.y != rect.center().y
    }

    pub fn cursor_icon(self) -> egui::CursorIcon {
        match self {
            Self::TopLeft | Self::BottomRight => egui::CursorIcon::ResizeNwSe,
            Self::TopRight | Self::BottomLeft => egui::CursorIcon::ResizeNeSw,
            Self::Top | Self::Bottom => egui::CursorIcon::ResizeVertical,
            Self::Left | Self::Right => egui::CursorIcon::ResizeHorizontal,
        }
    }
}

/// Node styling snapshot emitted when the user edits node properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiagramNodeStyle {
    pub fill_color: Color32,
    pub border_color: Color32,
    pub border_width: f32,
    pub dash_style: LineDashStyle,
    pub corner_radius: f32,
    pub drop_shadow: bool,
    pub opacity: f32,
}

impl Default for DiagramNodeStyle {
    fn default() -> Self {
        let ocean = DiagramThemePreset::Ocean.colors();
        Self {
            fill_color: ocean.fill,
            border_color: ocean.border,
            border_width: 2.0,
            dash_style: LineDashStyle::Solid,
            corner_radius: 8.0,
            drop_shadow: true,
            opacity: 1.0,
        }
    }
}

/// Connector styling snapshot emitted when the user edits connector properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiagramConnectorStyle {
    pub routing_mode: DiagramRoutingMode,
    pub start_arrow: DiagramArrowhead,
    pub end_arrow: DiagramArrowhead,
    pub dash_style: LineDashStyle,
    pub width: f32,
    pub color: Color32,
    pub label_style: rnote_engine::diagram::LabelStyle,
}

impl Default for DiagramConnectorStyle {
    fn default() -> Self {
        let ocean = DiagramThemePreset::Ocean.colors();
        Self {
            routing_mode: DiagramRoutingMode::Elbow,
            start_arrow: DiagramArrowhead::None,
            end_arrow: DiagramArrowhead::Filled,
            dash_style: LineDashStyle::Solid,
            width: 2.0,
            color: ocean.connector,
            label_style: Default::default(),
        }
    }
}

/// State backing the floating properties & style inspector.
#[derive(Debug, Clone)]
pub struct DiagramInspectorState {
    pub active_theme: Option<DiagramThemePreset>,
    pub has_node_selection: bool,
    pub has_connector_selection: bool,
    pub selection_count: usize,
    pub node_style: DiagramNodeStyle,
    pub connector_style: DiagramConnectorStyle,
    pub snap_to_guides: bool,
    pub snap_to_grid: bool,
}

impl Default for DiagramInspectorState {
    fn default() -> Self {
        Self {
            active_theme: Some(DiagramThemePreset::Ocean),
            has_node_selection: false,
            has_connector_selection: false,
            selection_count: 0,
            node_style: DiagramNodeStyle::default(),
            connector_style: DiagramConnectorStyle::default(),
            snap_to_guides: true,
            snap_to_grid: false,
        }
    }
}

/// Top-level UI state for the diagramming panels.
#[derive(Debug, Clone)]
pub struct DiagramUiState {
    pub diagram_mode: bool,
    pub search_query: String,
    pub selected_shape: Option<DiagramShapeKind>,
    pub dragging_shape: Option<DiagramShapeKind>,
    pub collapsed_categories: [bool; 4],
    pub templates_collapsed: bool,
    pub inspector_visible: bool,
    pub inspector: DiagramInspectorState,
}

impl Default for DiagramUiState {
    fn default() -> Self {
        Self {
            diagram_mode: false,
            search_query: String::new(),
            selected_shape: Some(DiagramShapeKind::RoundedRect),
            dragging_shape: None,
            collapsed_categories: [false; 4],
            templates_collapsed: false,
            inspector_visible: true,
            inspector: DiagramInspectorState::default(),
        }
    }
}

/// Screen-space node geometry passed to the canvas overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayNodeInfo {
    pub id: DiagramId,
    pub rect: Rect,
}

/// Live rubber-band connector preview while dragging from a node port.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConnectorPreview {
    pub source_node_id: DiagramId,
    pub source_port: DiagramPortSide,
    pub start_pos: Pos2,
    pub end_pos: Pos2,
    pub routing_mode: DiagramRoutingMode,
    pub snapped_target: Option<Pos2>,
}

/// Kind of smart alignment / spacing guide line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmartGuideKind {
    /// Magenta edge/center alignment line.
    Alignment,
    /// Cyan equal-spacing indicator line.
    Spacing,
}

/// Screen-space smart guide line with optional distance badge (e.g. `"24 px"`).
#[derive(Debug, Clone, PartialEq)]
pub struct SmartGuideLine {
    pub kind: SmartGuideKind,
    pub start: Pos2,
    pub end: Pos2,
    pub badge_text: Option<String>,
}

/// Active inline text editor over a diagram node or connector label.
#[derive(Debug, Clone, PartialEq)]
pub struct InlineTextEditState {
    pub target_id: DiagramId,
    pub is_connector: bool,
    /// Which of a connector's labels is being edited.
    pub slot: rnote_engine::diagram::LabelPlacement,
    /// Set until the first frame is drawn, so the click that opened the editor cannot close it.
    pub fresh: bool,
    pub screen_rect: Rect,
    pub text: String,
    /// `[caret, anchor]` character indices.
    pub cursor: [usize; 2],
    /// A cursor to apply, from opening the editor or clicking into the label.
    pub set_cursor: Option<[usize; 2]>,
}

/// All screen-space data required by [`draw_diagram_canvas_overlay`].
#[derive(Debug, Clone, Default)]
pub struct CanvasDiagramOverlayState {
    pub hovered_node: Option<OverlayNodeInfo>,
    pub selected_nodes: Vec<OverlayNodeInfo>,
    /// Screen rectangles of the selected text and ink.
    pub selected_ink: Vec<Rect>,
    pub selection_bounds: Option<Rect>,
    pub hovered_port: Option<(DiagramId, DiagramPortSide)>,
    pub active_connector_preview: Option<ConnectorPreview>,
    pub smart_guides: Vec<SmartGuideLine>,
    pub inline_edit: Option<InlineTextEditState>,
    pub show_quick_add: bool,
}

/// Actions emitted by the diagramming UI panels & canvas overlay for the coordinator to execute.
#[derive(Debug, Clone, PartialEq)]
pub enum DiagramUiAction {
    SelectShape(DiagramShapeKind),
    BeginDragShape(DiagramShapeKind),
    DropShapeAt {
        kind: DiagramShapeKind,
        screen_pos: Pos2,
    },
    InsertTemplate(DiagramTemplateKind),
    ApplyThemePreset(DiagramThemePreset),
    UpdateNodeStyle(DiagramNodeStyle),
    UpdateConnectorStyle(DiagramConnectorStyle),
    Align(DiagramAlignOp),
    Distribute(DiagramDistributeOp),
    ZOrder(DiagramZOrderOp),
    DuplicateSelection,
    DeleteSelection,
    ToggleSnapToGuides(bool),
    ToggleSnapToGrid(bool),
    BeginConnectFromPort {
        node_id: DiagramId,
        port: DiagramPortSide,
        screen_pos: Pos2,
    },
    QuickAddConnectedShape {
        source_node_id: DiagramId,
        side: DiagramPortSide,
    },
    BeginResizeHandle {
        handle: DiagramResizeHandle,
        screen_pos: Pos2,
    },
    InlineText {
        target_id: DiagramId,
        is_connector: bool,
        slot: rnote_engine::diagram::LabelPlacement,
        text: String,
        /// Whether editing is finished.
        done: bool,
    },
    SwapArrowheads,
}

// ---------------------------------------------------------------------------
// 1. Left Shape Library Panel
// ---------------------------------------------------------------------------

/// Draws the Lucidchart-inspired left shape library panel: search bar, collapsible Adwaita
/// category cards with custom-painted vector mini-previews for all 18 shapes in a 3-column grid,
/// drag-to-place ghost preview, quick-insert diagram templates, and a subtle hint footer.
/// The shape library, floating over the left side of the canvas.
pub fn draw_floating_shape_library(
    ctx: &egui::Context,
    canvas: Rect,
    state: &mut DiagramUiState,
    actions: &mut Vec<DiagramUiAction>,
) {
    let height = (canvas.height() - 32.0).max(200.0);
    let pos = pos2(canvas.left() + 12.0, canvas.center().y - height * 0.5);
    egui::Area::new(Id::NULL.with("diagram_shape_library"))
        .order(Order::Middle)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            theme::overlay_toolbar_frame(ui)
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::ZERO)
                .show(ui, |ui| {
                    ui.set_width(LIBRARY_WIDTH);
                    ui.set_height(height);
                    ui.set_max_height(height);
                    draw_shape_library(ui, state, actions);
                });
        });
}

const LIBRARY_WIDTH: f32 = 232.0;

fn draw_shape_library(ui: &mut Ui, state: &mut DiagramUiState, actions: &mut Vec<DiagramUiAction>) {
    let p = theme::palette(ui);

    Frame::new()
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Shapes").strong().size(15.0).color(p.fg));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let badge_text = format!("{}", SHAPE_CATALOG.len());
                    Frame::new()
                        .fill(p.fg.gamma_multiply(0.08))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(RichText::new(badge_text).small().color(p.fg_muted));
                        });
                });
            });

            ui.add_space(8.0);

            // Crisp Adwaita search field
            let search_id = ui.make_persistent_id("diagram_shape_search");
            let search_focused = ui.memory(|m| m.has_focus(search_id));
            Frame::new()
                .fill(p.view_bg)
                .stroke(Stroke::new(
                    if search_focused { 1.4 } else { 1.0 },
                    if search_focused { p.accent } else { p.borders },
                ))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(9, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (icon_rect, _) =
                            ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                        paint_search_icon(
                            ui.painter(),
                            icon_rect,
                            if search_focused { p.accent } else { p.fg_muted },
                        );

                        let edit_width = (ui.available_width()
                            - if state.search_query.is_empty() {
                                0.0
                            } else {
                                18.0
                            })
                        .max(40.0);
                        ui.add_sized(
                            vec2(edit_width, 18.0),
                            egui::TextEdit::singleline(&mut state.search_query)
                                .id(search_id)
                                .frame(egui::Frame::NONE)
                                .hint_text(RichText::new("Search shapes...").color(p.fg_muted)),
                        );

                        if !state.search_query.is_empty() {
                            let (clear_rect, clear_resp) =
                                ui.allocate_exact_size(vec2(14.0, 14.0), Sense::click());
                            let c = if clear_resp.hovered() {
                                p.fg
                            } else {
                                p.fg_muted
                            };
                            let r = clear_rect.shrink(3.0);
                            ui.painter().line_segment(
                                [r.left_top(), r.right_bottom()],
                                Stroke::new(1.4, c),
                            );
                            ui.painter().line_segment(
                                [r.right_top(), r.left_bottom()],
                                Stroke::new(1.4, c),
                            );
                            if clear_resp.on_hover_text("Clear search").clicked() {
                                state.search_query.clear();
                            }
                        }
                    });
                });

            ui.add_space(10.0);

            let query = state.search_query.trim().to_lowercase();
            let scroll_max_h = ui.available_height().max(120.0);

            egui::ScrollArea::vertical()
                .id_salt("diagram_shape_library_scroll")
                .max_height(scroll_max_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let mut any_match = false;

                    for category in DiagramShapeCategory::ALL {
                        let items: Vec<&DiagramShapeItem> = SHAPE_CATALOG
                            .iter()
                            .filter(|item| item.category == category)
                            .filter(|item| {
                                query.is_empty()
                                    || item.name.to_lowercase().contains(&query)
                                    || item.keywords.contains(&query)
                            })
                            .collect();

                        if items.is_empty() {
                            continue;
                        }
                        any_match = true;

                        let idx = category.index();
                        if !query.is_empty() {
                            state.collapsed_categories[idx] = false;
                        }
                        let mut is_collapsed = state.collapsed_categories[idx];

                        theme::card_frame(ui)
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                if category_header(ui, category.label(), items.len(), is_collapsed)
                                {
                                    is_collapsed = !is_collapsed;
                                    state.collapsed_categories[idx] = is_collapsed;
                                }

                                if !is_collapsed {
                                    ui.add_space(6.0);
                                    theme::paint_card_divider(ui);
                                    ui.add_space(8.0);
                                    draw_shape_grid(ui, &items, state, actions);
                                }
                            });

                        ui.add_space(8.0);
                    }

                    if !any_match {
                        theme::card_frame(ui)
                            .inner_margin(Margin::symmetric(12, 18))
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        RichText::new("No matching shapes")
                                            .color(p.fg_muted)
                                            .size(13.0),
                                    );
                                });
                            });
                        ui.add_space(8.0);
                    }

                    // Diagram Templates Card (Adwaita boxed-list style)
                    theme::card_frame(ui)
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            if category_header(
                                ui,
                                "Diagram Templates",
                                DiagramTemplateKind::ALL.len(),
                                state.templates_collapsed,
                            ) {
                                state.templates_collapsed = !state.templates_collapsed;
                            }

                            if !state.templates_collapsed {
                                ui.add_space(6.0);
                                theme::paint_card_divider(ui);
                                ui.add_space(6.0);
                                for (i, template) in DiagramTemplateKind::ALL.iter().enumerate() {
                                    if i > 0 {
                                        ui.add_space(4.0);
                                        theme::paint_card_divider(ui);
                                        ui.add_space(4.0);
                                    }
                                    if template_card(ui, *template).clicked() {
                                        actions.push(DiagramUiAction::InsertTemplate(*template));
                                    }
                                }
                            }
                        });

                    ui.add_space(6.0);
                });
        });

    // Render drag-to-place floating ghost & emit DropShapeAt on pointer release
    handle_shape_drag_ghost(ui.ctx(), state, actions);
}

fn category_header(ui: &mut Ui, title: &str, count: usize, collapsed: bool) -> bool {
    let p = theme::palette(ui);
    let count_text =
        ui.painter()
            .layout_no_wrap(count.to_string(), FontId::proportional(11.), p.fg_muted);
    let heading = ui.painter().layout(
        title.to_owned(),
        FontId::proportional(13.),
        p.fg,
        (ui.available_width() - 30. - count_text.size().x).max(1.),
    );
    let desired = vec2(ui.available_width(), (heading.size().y + 6.).max(22.));
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter()
                .rect_filled(rect, CornerRadius::same(6), p.fg.gamma_multiply(0.05));
        }
        let cx = rect.left() + 7.0;
        let cy = rect.center().y;
        let chevron_stroke = Stroke::new(1.5, p.fg_muted);
        if collapsed {
            ui.painter().line_segment(
                [pos2(cx - 2.0, cy - 3.5), pos2(cx + 2.0, cy)],
                chevron_stroke,
            );
            ui.painter().line_segment(
                [pos2(cx + 2.0, cy), pos2(cx - 2.0, cy + 3.5)],
                chevron_stroke,
            );
        } else {
            ui.painter().line_segment(
                [pos2(cx - 3.5, cy - 2.0), pos2(cx, cy + 2.0)],
                chevron_stroke,
            );
            ui.painter().line_segment(
                [pos2(cx, cy + 2.0), pos2(cx + 3.5, cy - 2.0)],
                chevron_stroke,
            );
        }

        ui.painter().galley(
            pos2(rect.left() + 18., cy - heading.size().y / 2.),
            heading,
            p.fg,
        );
        ui.painter().galley(
            pos2(
                rect.right() - 4. - count_text.size().x,
                cy - count_text.size().y / 2.,
            ),
            count_text,
            p.fg_muted,
        );
    }
    resp.clicked()
}

fn draw_shape_grid(
    ui: &mut Ui,
    items: &[&DiagramShapeItem],
    state: &mut DiagramUiState,
    actions: &mut Vec<DiagramUiAction>,
) {
    let p = theme::palette(ui);
    let cols = 3usize;
    let gap = 6.0;
    let avail_w = ui.available_width().max(120.0);
    let tile_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
    let tile_h = 46.0;

    for (row_idx, row) in items.chunks(cols).enumerate() {
        if row_idx > 0 {
            ui.add_space(gap);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for item in row {
                let selected = state.selected_shape == Some(item.kind);
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(tile_w, tile_h), Sense::click_and_drag());

                if ui.is_rect_visible(rect) {
                    let hovered = resp.hovered();
                    let bg = if selected {
                        p.accent_bg.gamma_multiply(0.14)
                    } else if hovered {
                        p.accent_bg.gamma_multiply(0.08)
                    } else {
                        p.fg.gamma_multiply(0.03)
                    };
                    let border = if selected {
                        Stroke::new(1.5, p.accent)
                    } else if hovered {
                        Stroke::new(1.2, p.accent.gamma_multiply(0.75))
                    } else {
                        Stroke::new(1.0, p.borders_subtle)
                    };

                    ui.painter()
                        .rect(rect, CornerRadius::same(7), bg, border, StrokeKind::Inside);

                    let icon_rect = rect.shrink2(vec2(10.0, 9.0));
                    let shape_fill = if selected || hovered {
                        p.accent_bg.gamma_multiply(0.14)
                    } else {
                        p.fg.gamma_multiply(0.05)
                    };
                    let shape_stroke = Stroke::new(
                        1.5,
                        if selected || hovered {
                            p.accent
                        } else {
                            p.fg.gamma_multiply(0.82)
                        },
                    );
                    paint_shape_preview(
                        ui.painter(),
                        icon_rect,
                        item.kind,
                        shape_fill,
                        shape_stroke,
                    );
                }

                let resp = resp.on_hover_text(format!("{} — click or drag onto canvas", item.name));
                if resp.clicked() {
                    state.selected_shape = Some(item.kind);
                    actions.push(DiagramUiAction::SelectShape(item.kind));
                }
                if resp.drag_started() {
                    state.selected_shape = Some(item.kind);
                    state.dragging_shape = Some(item.kind);
                    actions.push(DiagramUiAction::BeginDragShape(item.kind));
                }
            }
        });
    }
}

fn handle_shape_drag_ghost(
    ctx: &egui::Context,
    state: &mut DiagramUiState,
    actions: &mut Vec<DiagramUiAction>,
) {
    let Some(kind) = state.dragging_shape else {
        return;
    };

    let pointer_pos = ctx.input(|i| i.pointer.interact_pos());
    let released = ctx.input(|i| i.pointer.any_released());

    if let Some(pos) = pointer_pos {
        let painter = ctx.layer_painter(egui::LayerId::new(
            Order::Tooltip,
            Id::NULL.with("diagram_drag_ghost"),
        ));
        let ghost_rect = Rect::from_center_size(pos, vec2(84.0, 52.0));
        let accent = Color32::from_rgb(0x0D, 0x99, 0xFF);
        paint_shape_preview(
            &painter,
            ghost_rect,
            kind,
            accent.gamma_multiply(0.18),
            Stroke::new(1.8, accent),
        );
    }

    if released {
        if let Some(pos) = pointer_pos {
            actions.push(DiagramUiAction::DropShapeAt {
                kind,
                screen_pos: pos,
            });
        }
        state.dragging_shape = None;
    }
}

fn template_card(ui: &mut Ui, template: DiagramTemplateKind) -> Response {
    let p = theme::palette(ui);
    let width = (ui.available_width() - 60.).max(1.);
    let title = ui.painter().layout(
        template.title().to_owned(),
        FontId::proportional(12.5),
        p.fg,
        width,
    );
    let subtitle = ui.painter().layout(
        template.subtitle().to_owned(),
        FontId::proportional(10.5),
        p.fg_muted,
        width,
    );
    let height = title.size().y + 3. + subtitle.size().y;
    let desired = vec2(ui.available_width(), (height + 10.).max(44.));
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    if ui.is_rect_visible(rect) {
        if resp.hovered() {
            ui.painter().rect_filled(
                rect,
                CornerRadius::same(7),
                p.accent_bg.gamma_multiply(0.10),
            );
        }

        // Mini template thumbnail on the left
        let thumb_rect = Rect::from_min_size(
            pos2(rect.left() + 4., rect.center().y - 17.),
            vec2(42., 34.),
        );
        ui.painter().rect(
            thumb_rect,
            CornerRadius::same(5),
            p.view_bg,
            Stroke::new(
                1.0,
                if resp.hovered() {
                    p.accent.gamma_multiply(0.75)
                } else {
                    p.borders_subtle
                },
            ),
            StrokeKind::Inside,
        );
        paint_template_thumbnail(
            ui.painter(),
            thumb_rect.shrink(4.0),
            template,
            p.accent,
            p.fg_muted,
        );

        let text_x = thumb_rect.right() + 9.0;
        let y = rect.center().y - height / 2.;
        ui.painter()
            .galley(pos2(text_x, y + title.size().y + 3.), subtitle, p.fg_muted);
        ui.painter().galley(pos2(text_x, y), title, p.fg);
    }
    resp.on_hover_text(format!("Insert {} template", template.title()))
}

fn paint_template_thumbnail(
    painter: &egui::Painter,
    r: Rect,
    template: DiagramTemplateKind,
    accent: Color32,
    muted: Color32,
) {
    let stroke = Stroke::new(1.1, accent);
    let line = Stroke::new(1.0, muted);
    let fill = accent.gamma_multiply(0.16);
    match template {
        DiagramTemplateKind::BasicFlowchart => {
            let a = Rect::from_center_size(pos2(r.center().x, r.top() + 4.0), vec2(16.0, 6.0));
            let b = Rect::from_center_size(r.center(), vec2(12.0, 9.0));
            let c = Rect::from_center_size(pos2(r.center().x, r.bottom() - 4.0), vec2(16.0, 6.0));
            painter.rect(a, CornerRadius::same(3), fill, stroke, StrokeKind::Inside);
            paint_shape_preview(painter, b, DiagramShapeKind::Diamond, fill, stroke);
            painter.rect(c, CornerRadius::same(3), fill, stroke, StrokeKind::Inside);
            painter.line_segment(
                [pos2(r.center().x, a.bottom()), pos2(r.center().x, b.top())],
                line,
            );
            painter.line_segment(
                [pos2(r.center().x, b.bottom()), pos2(r.center().x, c.top())],
                line,
            );
        }
        DiagramTemplateKind::MicroserviceArchitecture => {
            let left = Rect::from_center_size(pos2(r.left() + 6.0, r.center().y), vec2(9.0, 12.0));
            let top =
                Rect::from_center_size(pos2(r.center().x + 2.0, r.top() + 5.0), vec2(10.0, 7.0));
            let bot =
                Rect::from_center_size(pos2(r.center().x + 2.0, r.bottom() - 5.0), vec2(10.0, 7.0));
            let db = Rect::from_center_size(pos2(r.right() - 5.0, r.center().y), vec2(8.0, 11.0));
            painter.rect(
                left,
                CornerRadius::same(2),
                fill,
                stroke,
                StrokeKind::Inside,
            );
            painter.rect(top, CornerRadius::same(2), fill, stroke, StrokeKind::Inside);
            painter.rect(bot, CornerRadius::same(2), fill, stroke, StrokeKind::Inside);
            paint_shape_preview(painter, db, DiagramShapeKind::Cylinder, fill, stroke);
            painter.line_segment(
                [
                    pos2(left.right(), left.center().y),
                    pos2(top.left(), top.center().y),
                ],
                line,
            );
            painter.line_segment(
                [
                    pos2(left.right(), left.center().y),
                    pos2(bot.left(), bot.center().y),
                ],
                line,
            );
            painter.line_segment(
                [
                    pos2(top.right(), top.center().y),
                    pos2(db.left(), db.center().y),
                ],
                line,
            );
            painter.line_segment(
                [
                    pos2(bot.right(), bot.center().y),
                    pos2(db.left(), db.center().y),
                ],
                line,
            );
        }
        DiagramTemplateKind::DecisionTree => {
            let root = Rect::from_center_size(pos2(r.center().x, r.top() + 5.0), vec2(12.0, 8.0));
            let l = Rect::from_center_size(pos2(r.left() + 8.0, r.bottom() - 5.0), vec2(11.0, 7.0));
            let rt =
                Rect::from_center_size(pos2(r.right() - 8.0, r.bottom() - 5.0), vec2(11.0, 7.0));
            paint_shape_preview(painter, root, DiagramShapeKind::Diamond, fill, stroke);
            painter.rect(l, CornerRadius::same(2), fill, stroke, StrokeKind::Inside);
            painter.rect(rt, CornerRadius::same(2), fill, stroke, StrokeKind::Inside);
            painter.line_segment(
                [
                    pos2(root.center().x, root.bottom()),
                    pos2(l.center().x, l.top()),
                ],
                line,
            );
            painter.line_segment(
                [
                    pos2(root.center().x, root.bottom()),
                    pos2(rt.center().x, rt.top()),
                ],
                line,
            );
        }
        DiagramTemplateKind::UmlClassDiagram => {
            let top = Rect::from_center_size(pos2(r.center().x, r.top() + 6.0), vec2(18.0, 10.0));
            let bl =
                Rect::from_center_size(pos2(r.left() + 9.0, r.bottom() - 5.0), vec2(13.0, 8.0));
            let br =
                Rect::from_center_size(pos2(r.right() - 9.0, r.bottom() - 5.0), vec2(13.0, 8.0));
            paint_shape_preview(painter, top, DiagramShapeKind::UmlClass, fill, stroke);
            painter.rect(bl, CornerRadius::same(1), fill, stroke, StrokeKind::Inside);
            painter.rect(br, CornerRadius::same(1), fill, stroke, StrokeKind::Inside);
            painter.line_segment(
                [
                    pos2(top.center().x, top.bottom()),
                    pos2(bl.center().x, bl.top()),
                ],
                line,
            );
            painter.line_segment(
                [
                    pos2(top.center().x, top.bottom()),
                    pos2(br.center().x, br.top()),
                ],
                line,
            );
        }
    }
}

fn paint_search_icon(painter: &egui::Painter, rect: Rect, color: Color32) {
    let c = rect.center() - vec2(1.5, 1.5);
    let r = rect.width() * 0.30;
    painter.circle_stroke(c, r, Stroke::new(1.4, color));
    let handle_start = c + vec2(r * 0.72, r * 0.72);
    let handle_end = rect.right_bottom() - vec2(1.5, 1.5);
    painter.line_segment([handle_start, handle_end], Stroke::new(1.5, color));
}

// ---------------------------------------------------------------------------
// Custom-Painted Vector Mini-Previews for All 18 Shapes
// ---------------------------------------------------------------------------

/// Paints a crisp vector preview of any [`DiagramShapeKind`] inside `rect`.
pub fn paint_shape_preview(
    painter: &egui::Painter,
    rect: Rect,
    kind: DiagramShapeKind,
    fill: Color32,
    stroke: Stroke,
) {
    let w = rect.width();
    let h = rect.height();
    let c = rect.center();

    match kind {
        DiagramShapeKind::Rectangle => {
            painter.rect(rect, CornerRadius::ZERO, fill, stroke, StrokeKind::Inside);
        }
        DiagramShapeKind::RoundedRect => {
            painter.rect(
                rect,
                CornerRadius::same(6),
                fill,
                stroke,
                StrokeKind::Inside,
            );
        }
        DiagramShapeKind::Diamond => {
            let pts = vec![
                pos2(c.x, rect.top()),
                pos2(rect.right(), c.y),
                pos2(c.x, rect.bottom()),
                pos2(rect.left(), c.y),
            ];
            painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                pts, fill, stroke,
            )));
        }
        DiagramShapeKind::Stadium => {
            let radius = (h * 0.5).clamp(2.0, 255.0) as u8;
            painter.rect(
                rect,
                CornerRadius::same(radius),
                fill,
                stroke,
                StrokeKind::Inside,
            );
        }
        DiagramShapeKind::Parallelogram => {
            let skew = w * 0.22;
            let pts = vec![
                pos2(rect.left() + skew, rect.top()),
                pos2(rect.right(), rect.top()),
                pos2(rect.right() - skew, rect.bottom()),
                pos2(rect.left(), rect.bottom()),
            ];
            painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                pts, fill, stroke,
            )));
        }
        DiagramShapeKind::Cylinder => {
            let rx = w * 0.44;
            let ry = (h * 0.18).max(3.0);
            let top_y = rect.top() + ry;
            let bot_y = rect.bottom() - ry;
            let steps = 16;

            // Body polygon (top ellipse upper half -> right side -> bottom arc -> left side)
            let mut body = Vec::with_capacity(steps * 2 + 2);
            for i in 0..=steps {
                let a = std::f32::consts::PI * (1.0 + i as f32 / steps as f32);
                body.push(pos2(c.x + rx * a.cos(), top_y + ry * a.sin()));
            }
            for i in 0..=steps {
                let a = std::f32::consts::PI * (i as f32 / steps as f32);
                body.push(pos2(c.x + rx * a.cos(), bot_y + ry * a.sin()));
            }
            painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                body, fill, stroke,
            )));

            // Lower rim of the top ellipse
            let mut rim = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let a = std::f32::consts::PI * (i as f32 / steps as f32);
                rim.push(pos2(c.x + rx * a.cos(), top_y + ry * a.sin()));
            }
            painter.add(Shape::Path(epaint::PathShape::line(rim, stroke)));
        }
        DiagramShapeKind::Document => {
            let wave_h = h * 0.16;
            let base_y = rect.bottom() - wave_h;
            let mut pts = vec![
                rect.left_top(),
                rect.right_top(),
                pos2(rect.right(), base_y),
            ];
            let steps = 16;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let x = rect.right() - t * w;
                let y = base_y + (t * std::f32::consts::TAU).sin() * wave_h * 0.85;
                pts.push(pos2(x, y));
            }
            // Non-convex wavy bottom: fill clean inner body + stroke closed contour to avoid
            // convex_polygon diagonal triangulation artifacts.
            if fill != Color32::TRANSPARENT {
                let fill_rect = Rect::from_min_max(rect.left_top(), pos2(rect.right(), base_y));
                painter.rect_filled(fill_rect, CornerRadius::ZERO, fill);
            }
            painter.add(Shape::Path(epaint::PathShape::closed_line(pts, stroke)));
        }
        DiagramShapeKind::Hexagon => {
            let dx = w * 0.22;
            let pts = vec![
                pos2(rect.left() + dx, rect.top()),
                pos2(rect.right() - dx, rect.top()),
                pos2(rect.right(), c.y),
                pos2(rect.right() - dx, rect.bottom()),
                pos2(rect.left() + dx, rect.bottom()),
                pos2(rect.left(), c.y),
            ];
            painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                pts, fill, stroke,
            )));
        }
        DiagramShapeKind::Subroutine => {
            painter.rect(
                rect,
                CornerRadius::same(2),
                fill,
                stroke,
                StrokeKind::Inside,
            );
            let inset = (w * 0.16).max(4.0);
            painter.line_segment(
                [
                    pos2(rect.left() + inset, rect.top()),
                    pos2(rect.left() + inset, rect.bottom()),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    pos2(rect.right() - inset, rect.top()),
                    pos2(rect.right() - inset, rect.bottom()),
                ],
                stroke,
            );
        }
        DiagramShapeKind::Trapezoid => {
            let inset = w * 0.18;
            let pts = vec![
                pos2(rect.left() + inset, rect.top()),
                pos2(rect.right() - inset, rect.top()),
                rect.right_bottom(),
                rect.left_bottom(),
            ];
            painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                pts, fill, stroke,
            )));
        }
        DiagramShapeKind::Triangle => {
            let pts = vec![
                pos2(c.x, rect.top()),
                rect.right_bottom(),
                rect.left_bottom(),
            ];
            painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                pts, fill, stroke,
            )));
        }
        DiagramShapeKind::Circle => {
            let radius = w.min(h) * 0.48;
            painter.circle(c, radius, fill, stroke);
        }
        DiagramShapeKind::Cloud => {
            // Smooth multi-lobe cloud silhouette (non-convex: fill via inner lobes + closed_line)
            let pts = vec![
                pos2(rect.left() + w * 0.20, rect.bottom() - h * 0.10),
                pos2(rect.left() + w * 0.05, rect.bottom() - h * 0.25),
                pos2(rect.left() + w * 0.06, rect.top() + h * 0.46),
                pos2(rect.left() + w * 0.22, rect.top() + h * 0.34),
                pos2(rect.left() + w * 0.30, rect.top() + h * 0.12),
                pos2(rect.left() + w * 0.52, rect.top() + h * 0.08),
                pos2(rect.left() + w * 0.68, rect.top() + h * 0.22),
                pos2(rect.left() + w * 0.85, rect.top() + h * 0.26),
                pos2(rect.right() - w * 0.04, rect.top() + h * 0.48),
                pos2(rect.right() - w * 0.06, rect.bottom() - h * 0.22),
                pos2(rect.right() - w * 0.20, rect.bottom() - h * 0.10),
            ];
            if fill != Color32::TRANSPARENT {
                let base_fill = Rect::from_min_max(
                    pos2(rect.left() + w * 0.14, rect.top() + h * 0.42),
                    pos2(rect.right() - w * 0.14, rect.bottom() - h * 0.12),
                );
                painter.rect_filled(base_fill, CornerRadius::same(4), fill);
                painter.circle_filled(
                    pos2(rect.left() + w * 0.44, rect.top() + h * 0.34),
                    (w.min(h) * 0.24).max(2.0),
                    fill,
                );
                painter.circle_filled(
                    pos2(rect.left() + w * 0.72, rect.top() + h * 0.46),
                    (w.min(h) * 0.20).max(2.0),
                    fill,
                );
            }
            painter.add(Shape::Path(epaint::PathShape::closed_line(pts, stroke)));
        }
        DiagramShapeKind::StickyNote => {
            let side = w.min(h);
            let sq = Rect::from_center_size(c, vec2(side, side));
            let fold = side * 0.28;
            let pts = vec![
                sq.left_top(),
                sq.right_top(),
                pos2(sq.right(), sq.bottom() - fold),
                pos2(sq.right() - fold, sq.bottom()),
                sq.left_bottom(),
            ];
            painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                pts, fill, stroke,
            )));
            let fold_pts = vec![
                pos2(sq.right(), sq.bottom() - fold),
                pos2(sq.right() - fold, sq.bottom() - fold),
                pos2(sq.right() - fold, sq.bottom()),
            ];
            painter.add(Shape::Path(epaint::PathShape::line(fold_pts, stroke)));
        }
        DiagramShapeKind::UmlClass => {
            painter.rect(
                rect,
                CornerRadius::same(2),
                fill,
                stroke,
                StrokeKind::Inside,
            );
            let y1 = rect.top() + h * 0.33;
            let y2 = rect.top() + h * 0.67;
            painter.line_segment([pos2(rect.left(), y1), pos2(rect.right(), y1)], stroke);
            painter.line_segment([pos2(rect.left(), y2), pos2(rect.right(), y2)], stroke);
        }
        DiagramShapeKind::Actor => {
            let head_r = (h * 0.16).max(3.0);
            let head_c = pos2(c.x, rect.top() + head_r + 1.0);
            let neck_y = head_c.y + head_r;
            let hip_y = rect.top() + h * 0.66;
            let arm_y = neck_y + h * 0.14;
            let arm_span = w * 0.28;
            let leg_span = w * 0.24;

            painter.circle(head_c, head_r, fill, stroke);
            painter.line_segment([pos2(c.x, neck_y), pos2(c.x, hip_y)], stroke);
            painter.line_segment(
                [pos2(c.x - arm_span, arm_y), pos2(c.x + arm_span, arm_y)],
                stroke,
            );
            painter.line_segment(
                [pos2(c.x, hip_y), pos2(c.x - leg_span, rect.bottom())],
                stroke,
            );
            painter.line_segment(
                [pos2(c.x, hip_y), pos2(c.x + leg_span, rect.bottom())],
                stroke,
            );
        }
        DiagramShapeKind::Container => {
            // Outer container with subtle header bar
            painter.rect(
                rect,
                CornerRadius::same(3),
                fill,
                Stroke::NONE,
                StrokeKind::Inside,
            );
            paint_dashed_rect(painter, rect, stroke, 4.0, 2.5);
            let header_y = rect.top() + h * 0.28;
            painter.line_segment(
                [pos2(rect.left(), header_y), pos2(rect.right(), header_y)],
                stroke,
            );
        }
        DiagramShapeKind::Callout => {
            let tail_h = h * 0.22;
            let body_b = rect.bottom() - tail_h;
            let pts = vec![
                rect.left_top(),
                rect.right_top(),
                pos2(rect.right(), body_b),
                pos2(rect.left() + w * 0.42, body_b),
                pos2(rect.left() + w * 0.20, rect.bottom()),
                pos2(rect.left() + w * 0.24, body_b),
                pos2(rect.left(), body_b),
            ];
            // Non-convex speech bubble: fill body rect + convex tail triangle, then stroke outline.
            if fill != Color32::TRANSPARENT {
                painter.rect_filled(
                    Rect::from_min_max(rect.left_top(), pos2(rect.right(), body_b)),
                    CornerRadius::ZERO,
                    fill,
                );
                let tail = vec![
                    pos2(rect.left() + w * 0.42, body_b),
                    pos2(rect.left() + w * 0.20, rect.bottom()),
                    pos2(rect.left() + w * 0.24, body_b),
                ];
                painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                    tail,
                    fill,
                    Stroke::NONE,
                )));
            }
            painter.add(Shape::Path(epaint::PathShape::closed_line(pts, stroke)));
        }
    }
}

fn paint_dashed_rect(painter: &egui::Painter, rect: Rect, stroke: Stroke, dash: f32, gap: f32) {
    paint_dashed_segment(
        painter,
        rect.left_top(),
        rect.right_top(),
        stroke,
        dash,
        gap,
    );
    paint_dashed_segment(
        painter,
        rect.right_top(),
        rect.right_bottom(),
        stroke,
        dash,
        gap,
    );
    paint_dashed_segment(
        painter,
        rect.right_bottom(),
        rect.left_bottom(),
        stroke,
        dash,
        gap,
    );
    paint_dashed_segment(
        painter,
        rect.left_bottom(),
        rect.left_top(),
        stroke,
        dash,
        gap,
    );
}

fn paint_dashed_segment(
    painter: &egui::Painter,
    a: Pos2,
    b: Pos2,
    stroke: Stroke,
    dash: f32,
    gap: f32,
) {
    let delta = b - a;
    let len = delta.length();
    if len <= f32::EPSILON {
        return;
    }
    let dir = delta / len;
    let step = (dash + gap).max(1.0);
    let mut dist = 0.0;
    while dist < len {
        let end = (dist + dash).min(len);
        painter.line_segment([a + dir * dist, a + dir * end], stroke);
        dist += step;
    }
}

// ---------------------------------------------------------------------------
// 2. Contextual Floating Pill Bar (Lucidchart-style) & Inspector Contents
// ---------------------------------------------------------------------------

const DIAGRAM_CANVAS_RECT_KEY: &str = "diagram_last_canvas_rect";

/// Draws the sleek, Lucidchart-style Contextual Floating Pill Bar near the top-center of the
/// canvas (matching Rnote's `colorpicker` & `penpicker` floating toolbar aesthetic) when diagram
/// mode is active or any diagram node/connector is selected.
pub fn draw_diagram_inspector(
    ctx: &egui::Context,
    state: &mut DiagramUiState,
    actions: &mut Vec<DiagramUiAction>,
) {
    let should_show = state.inspector_visible
        && (state.diagram_mode
            || state.inspector.has_node_selection
            || state.inspector.has_connector_selection);
    if !should_show {
        return;
    }

    let screen = ctx.content_rect();
    let canvas_rect = ctx
        .data(|d| d.get_temp::<Rect>(Id::NULL.with(DIAGRAM_CANVAS_RECT_KEY)))
        .filter(|r| r.width() > 100.0 && r.height() > 100.0);

    // Center horizontally over the canvas and tuck cleanly below the top colorpicker pill
    // (colorpicker sits at canvas.top() + 18.0 with ~44px height -> ends at +62px).
    let top_offset = if state.diagram_mode { 18.0 } else { 70.0 };
    let (anchor_pos, constrain_rect) = if let Some(canvas) = canvas_rect {
        (pos2(canvas.center().x, canvas.top() + top_offset), {
            let mut keep_in = canvas.shrink(8.0);
            if state.diagram_mode {
                keep_in.min.x = keep_in.min.x.max(canvas.left() + LIBRARY_WIDTH + 24.0);
            }
            keep_in
        })
    } else {
        (pos2(screen.center().x, 58.0), screen.shrink(8.0))
    };

    egui::Area::new(Id::NULL.with("diagram_floating_inspector"))
        .order(Order::Middle)
        .pivot(Align2::CENTER_TOP)
        .fixed_pos(anchor_pos)
        .constrain_to(constrain_rect)
        .sense(Sense::click_and_drag())
        .show(ctx, |ui| {
            theme::overlay_toolbar_frame(ui)
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    draw_contextual_pill_contents(ui, state, actions);
                });
        });
}

fn draw_contextual_pill_contents(
    ui: &mut Ui,
    state: &mut DiagramUiState,
    actions: &mut Vec<DiagramUiAction>,
) {
    let p = theme::palette(ui);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;

        // 1. Compact 18px Theme Swatch Dots (1-click recolor)
        for preset in DiagramThemePreset::ALL {
            let active = state.inspector.active_theme == Some(preset);
            let colors = preset.colors();
            let (rect, resp) = ui.allocate_exact_size(vec2(18.0, 28.0), Sense::click());
            if ui.is_rect_visible(rect) {
                let c = rect.center();
                let r = if resp.hovered() || active { 7.5 } else { 7.0 };
                if active {
                    ui.painter()
                        .circle_stroke(c, r + 2.2, Stroke::new(1.5, p.accent));
                }
                ui.painter()
                    .circle(c, r, colors.fill, Stroke::new(1.6, colors.border));
                // Small inner dot showing the theme's accent/border tone
                ui.painter().circle_filled(c, 2.3, colors.border);
            }
            if resp
                .on_hover_text(format!("{} theme", preset.name()))
                .clicked()
            {
                state.inspector.active_theme = Some(preset);
                state.inspector.node_style.fill_color = colors.fill;
                state.inspector.node_style.border_color = colors.border;
                state.inspector.connector_style.color = colors.connector;
                actions.push(DiagramUiAction::ApplyThemePreset(preset));
            }
        }

        pill_divider(ui);

        // 2. Fill / Border / Text popover button
        let style_btn = pill_popover_button(
            ui,
            "Style",
            "Fill, border, shadow & text style",
            |painter, icon_rect| {
                let ns = state.inspector.node_style;
                let swatch = icon_rect.shrink(1.0);
                painter.rect(
                    swatch,
                    CornerRadius::same(4),
                    ns.fill_color,
                    Stroke::new(1.8, ns.border_color),
                    StrokeKind::Inside,
                );
            },
        );
        egui::Popup::from_toggle_button_response(&style_btn)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(252.0);
                inspector_section_label(ui, "Node Style");
                ui.add_space(6.0);
                draw_node_style_section(ui, &mut state.inspector.node_style, actions);
            });

        // 3. Connector popover button
        let routing_mode = state.inspector.connector_style.routing_mode;
        let conn_color = state.inspector.connector_style.color;
        let conn_btn = pill_popover_button(
            ui,
            "Line",
            "Connector routing, arrowheads & line style",
            |painter, icon_rect| {
                paint_routing_icon(
                    painter,
                    icon_rect,
                    routing_mode,
                    Stroke::new(1.6, conn_color),
                );
            },
        );
        egui::Popup::from_toggle_button_response(&conn_btn)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(256.0);
                inspector_section_label(ui, "Connector");
                ui.add_space(6.0);
                draw_connector_style_section(ui, &mut state.inspector.connector_style, actions);
            });

        // 4. Arrange & Align popover button
        let arrange_btn = pill_popover_button(
            ui,
            "Arrange",
            "Align, distribute, layer order & snapping",
            |painter, icon_rect| {
                paint_align_icon(painter, icon_rect.shrink(1.0), DiagramAlignOp::Center, p.fg);
            },
        );
        egui::Popup::from_toggle_button_response(&arrange_btn)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(252.0);
                inspector_section_label(ui, "Arrange & Align");
                ui.add_space(6.0);
                draw_arrange_align_section(ui, &mut state.inspector, actions);
            });

        // 5. Selection-specific quick actions (Duplicate, Delete, Count badge)
        if state.inspector.selection_count > 0 {
            pill_divider(ui);

            if pill_icon_button(
                ui,
                "Duplicate Selection (Ctrl+D)",
                false,
                |painter, r, col| {
                    paint_duplicate_icon(painter, r, col);
                },
            )
            .clicked()
            {
                actions.push(DiagramUiAction::DuplicateSelection);
            }

            if pill_icon_button(ui, "Delete Selection (Del)", true, |painter, r, col| {
                paint_delete_icon(painter, r, col);
            })
            .clicked()
            {
                actions.push(DiagramUiAction::DeleteSelection);
            }

            let count_text = format!("{}", state.inspector.selection_count);
            let tooltip = if state.inspector.selection_count == 1 {
                "1 item selected".to_owned()
            } else {
                format!("{} items selected", state.inspector.selection_count)
            };
            Frame::new()
                .fill(p.accent_bg.gamma_multiply(0.14))
                .stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.35)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(7, 2))
                .show(ui, |ui| {
                    ui.label(RichText::new(count_text).small().strong().color(p.accent))
                        .on_hover_text(tooltip);
                });
        }
    });
}

fn pill_divider(ui: &mut Ui) {
    let p = theme::palette(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(5.0, 22.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let x = rect.center().x;
        ui.painter().line_segment(
            [pos2(x, rect.top() + 2.0), pos2(x, rect.bottom() - 2.0)],
            Stroke::new(1.0, p.borders),
        );
    }
}

fn pill_popover_button(
    ui: &mut Ui,
    label: &str,
    tooltip: &str,
    paint_icon: impl FnOnce(&egui::Painter, Rect),
) -> Response {
    let p = theme::palette(ui);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), FontId::proportional(12.5), p.fg);
    let width = 8.0 + 16.0 + 5.0 + galley.size().x + 5.0 + 7.0 + 7.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if resp.is_pointer_button_down_on() {
            p.fg.gamma_multiply(0.14)
        } else if resp.hovered() {
            p.fg.gamma_multiply(0.08)
        } else {
            Color32::TRANSPARENT
        };
        let border = if resp.hovered() {
            Stroke::new(1.0, p.borders)
        } else {
            Stroke::NONE
        };
        ui.painter()
            .rect(rect, CornerRadius::same(7), bg, border, StrokeKind::Inside);

        let icon_rect = Rect::from_center_size(
            pos2(rect.left() + 8.0 + 8.0, rect.center().y),
            vec2(16.0, 16.0),
        );
        paint_icon(ui.painter(), icon_rect);

        let text_pos = pos2(
            icon_rect.right() + 5.0,
            rect.center().y - galley.size().y * 0.5,
        );
        ui.painter().galley(text_pos, galley, p.fg);

        let cx = rect.right() - 9.0;
        let cy = rect.center().y;
        let chev = Stroke::new(1.3, p.fg_muted);
        ui.painter()
            .line_segment([pos2(cx - 3.0, cy - 1.5), pos2(cx, cy + 1.8)], chev);
        ui.painter()
            .line_segment([pos2(cx, cy + 1.8), pos2(cx + 3.0, cy - 1.5)], chev);
    }
    resp.on_hover_text(tooltip)
}

fn pill_icon_button(
    ui: &mut Ui,
    tooltip: &str,
    destructive: bool,
    paint_icon: impl FnOnce(&egui::Painter, Rect, Color32),
) -> Response {
    let p = theme::palette(ui);
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let bg = if hovered {
            if destructive {
                p.destructive.gamma_multiply(0.14)
            } else {
                p.fg.gamma_multiply(0.09)
            }
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, CornerRadius::same(7), bg);
        let color = if destructive && hovered {
            p.destructive
        } else if destructive {
            p.destructive.gamma_multiply(0.85)
        } else {
            p.fg
        };
        paint_icon(ui.painter(), rect.shrink(6.0), color);
    }
    resp.on_hover_text(tooltip)
}

fn paint_duplicate_icon(painter: &egui::Painter, r: Rect, color: Color32) {
    let s = Stroke::new(1.4, color);
    let back = Rect::from_min_max(r.min, r.max - vec2(4.0, 4.0));
    let front = Rect::from_min_max(r.min + vec2(4.0, 4.0), r.max);
    painter.rect_stroke(back, CornerRadius::same(2), s, StrokeKind::Inside);
    painter.rect_stroke(front, CornerRadius::same(2), s, StrokeKind::Inside);
}

fn paint_delete_icon(painter: &egui::Painter, r: Rect, color: Color32) {
    let s = Stroke::new(1.4, color);
    let lid_y = r.top() + 3.0;
    painter.line_segment(
        [pos2(r.left() + 1.0, lid_y), pos2(r.right() - 1.0, lid_y)],
        s,
    );
    painter.line_segment(
        [
            pos2(r.center().x - 2.5, r.top() + 1.0),
            pos2(r.center().x + 2.5, r.top() + 1.0),
        ],
        s,
    );
    let body = Rect::from_min_max(
        pos2(r.left() + 2.5, lid_y),
        pos2(r.right() - 2.5, r.bottom() - 1.0),
    );
    painter.rect_stroke(body, CornerRadius::same(2), s, StrokeKind::Inside);
    let inner_top = lid_y + 3.0;
    let inner_bot = r.bottom() - 3.5;
    painter.line_segment(
        [
            pos2(r.center().x - 1.8, inner_top),
            pos2(r.center().x - 1.8, inner_bot),
        ],
        Stroke::new(1.2, color),
    );
    painter.line_segment(
        [
            pos2(r.center().x + 1.8, inner_top),
            pos2(r.center().x + 1.8, inner_bot),
        ],
        Stroke::new(1.2, color),
    );
}

fn inspector_section_label(ui: &mut Ui, label: &str) {
    ui.label(
        RichText::new(label)
            .small()
            .strong()
            .color(theme::palette(ui).fg_muted),
    );
}

fn draw_node_style_section(
    ui: &mut Ui,
    style: &mut DiagramNodeStyle,
    actions: &mut Vec<DiagramUiAction>,
) {
    let p = theme::palette(ui);
    let mut changed = false;

    ui.horizontal(|ui| {
        ui.label(RichText::new("Fill").small().color(p.fg_muted));
        colorpicker::color_swatch_toggle(ui, "diagram_fill", &mut style.fill_color);
        ui.add_space(10.0);
        ui.label(RichText::new("Border").small().color(p.fg_muted));
        colorpicker::color_swatch_toggle(ui, "diagram_border", &mut style.border_color);
    });
    changed |= colorpicker::open_color_editor(ui, "diagram_fill", &mut style.fill_color);
    changed |= colorpicker::open_color_editor(ui, "diagram_border", &mut style.border_color);

    ui.add_space(4.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new("Width").small().color(p.fg_muted));
        if ui
            .add_sized(
                vec2(56.0, 24.0),
                egui::DragValue::new(&mut style.border_width)
                    .range(0.0..=12.0)
                    .speed(0.2)
                    .fixed_decimals(1)
                    .suffix(" px"),
            )
            .changed()
        {
            changed = true;
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Radius").small().color(p.fg_muted));
        if ui
            .add_sized(
                vec2(54.0, 24.0),
                egui::DragValue::new(&mut style.corner_radius)
                    .range(0.0..=32.0)
                    .speed(0.5)
                    .fixed_decimals(0)
                    .suffix(" px"),
            )
            .changed()
        {
            changed = true;
        }
    });

    ui.add_space(4.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new("Line").small().color(p.fg_muted));
        if dash_style_segmented(ui, &mut style.dash_style) {
            changed = true;
        }
    });

    ui.add_space(4.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new("Opacity").small().color(p.fg_muted));
        let mut pct = (style.opacity * 100.0).round();
        if ui
            .add_sized(
                vec2(58.0, 24.0),
                egui::DragValue::new(&mut pct)
                    .range(0.0..=100.0)
                    .speed(1.0)
                    .fixed_decimals(0)
                    .suffix("%"),
            )
            .changed()
        {
            style.opacity = (pct / 100.0).clamp(0.0, 1.0);
            changed = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if form::toggle_switch(ui, &mut style.drop_shadow).changed() {
                changed = true;
            }
            ui.label(RichText::new("Shadow").small().color(p.fg_muted));
        });
    });

    ui.add_space(4.0);

    if changed {
        actions.push(DiagramUiAction::UpdateNodeStyle(*style));
    }
}

fn draw_connector_style_section(
    ui: &mut Ui,
    style: &mut DiagramConnectorStyle,
    actions: &mut Vec<DiagramUiAction>,
) {
    let p = theme::palette(ui);
    let mut changed = false;

    // Routing mode segmented buttons (Straight / Elbow / Curved)
    let avail = ui.available_width();
    let seg_w = ((avail - 8.0) / 3.0).floor();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for mode in DiagramRoutingMode::ALL {
            let active = style.routing_mode == mode;
            let (rect, resp) = ui.allocate_exact_size(vec2(seg_w, 28.0), Sense::click());
            if ui.is_rect_visible(rect) {
                let bg = if active {
                    p.accent_bg.gamma_multiply(0.18)
                } else if resp.hovered() {
                    p.fg.gamma_multiply(0.08)
                } else {
                    p.fg.gamma_multiply(0.04)
                };
                let border = if active {
                    Stroke::new(1.2, p.accent)
                } else {
                    Stroke::new(1.0, p.borders)
                };
                ui.painter()
                    .rect(rect, CornerRadius::same(6), bg, border, StrokeKind::Inside);

                let icon_rect = Rect::from_min_size(rect.min + vec2(6.0, 6.0), vec2(16.0, 16.0));
                let color = if active { p.accent } else { p.fg };
                paint_routing_icon(ui.painter(), icon_rect, mode, Stroke::new(1.5, color));

                ui.painter().text(
                    pos2(icon_rect.right() + 4.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    mode.label(),
                    FontId::proportional(11.5),
                    if active { p.accent } else { p.fg },
                );
            }
            if resp
                .on_hover_text(format!("{} routing", mode.label()))
                .clicked()
                && !active
            {
                style.routing_mode = mode;
                changed = true;
            }
        }
    });

    ui.add_space(5.0);

    // Start & End Arrowhead pickers with custom-drawn arrow icons
    ui.horizontal(|ui| {
        ui.label(RichText::new("Start").small().color(p.fg_muted));
        if arrowhead_picker_row(ui, &mut style.start_arrow, true) {
            changed = true;
        }
    });
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("End  ").small().color(p.fg_muted));
        if arrowhead_picker_row(ui, &mut style.end_arrow, false) {
            changed = true;
        }
    });

    ui.add_space(5.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new("Line").small().color(p.fg_muted));
        if dash_style_segmented(ui, &mut style.dash_style) {
            changed = true;
        }
    });

    ui.add_space(4.0);

    ui.horizontal(|ui| {
        ui.label(RichText::new("Width").small().color(p.fg_muted));
        if ui
            .add_sized(
                vec2(58.0, 24.0),
                egui::DragValue::new(&mut style.width)
                    .range(0.5..=12.0)
                    .speed(0.2)
                    .fixed_decimals(1)
                    .suffix(" px"),
            )
            .changed()
        {
            changed = true;
        }
        ui.add_space(10.0);
        ui.label(RichText::new("Color").small().color(p.fg_muted));
        colorpicker::color_swatch_toggle(ui, "diagram_line", &mut style.color);
    });
    changed |= colorpicker::open_color_editor(ui, "diagram_line", &mut style.color);

    ui.horizontal(|ui| {
        ui.label(RichText::new("Label").small().color(p.fg_muted));
        for option in rnote_engine::diagram::LabelStyle::ALL {
            if ui
                .selectable_label(style.label_style == option, option.label())
                .clicked()
            {
                style.label_style = option;
                changed = true;
            }
        }
    });

    if ui.button("Swap direction").clicked() {
        std::mem::swap(&mut style.start_arrow, &mut style.end_arrow);
        actions.push(DiagramUiAction::SwapArrowheads);
    }

    if changed {
        actions.push(DiagramUiAction::UpdateConnectorStyle(*style));
    }
}

fn dash_style_segmented(ui: &mut Ui, current: &mut LineDashStyle) -> bool {
    let p = theme::palette(ui);
    let mut changed = false;
    let btn_w = 46.0;
    let gap = 3.0;
    let group_w = btn_w * 3.0 + gap * 2.0;
    let pad = (ui.available_width() - group_w - 2.0 * ui.spacing().item_spacing.x).max(0.0);
    if pad > 0.0 {
        ui.add_space(pad);
    }
    ui.spacing_mut().item_spacing.x = gap;
    for style in LineDashStyle::ALL.iter().copied() {
        let active = *current == style;
        let (rect, resp) = ui.allocate_exact_size(vec2(btn_w, 22.0), Sense::click());
        if ui.is_rect_visible(rect) {
            let bg = if active {
                p.accent_bg.gamma_multiply(0.18)
            } else if resp.hovered() {
                p.fg.gamma_multiply(0.08)
            } else {
                p.fg.gamma_multiply(0.04)
            };
            let border = if active {
                Stroke::new(1.2, p.accent)
            } else {
                Stroke::new(1.0, p.borders)
            };
            ui.painter()
                .rect(rect, CornerRadius::same(5), bg, border, StrokeKind::Inside);

            let y = rect.center().y;
            let a = pos2(rect.left() + 8.0, y);
            let b = pos2(rect.right() - 8.0, y);
            let s = Stroke::new(1.6, if active { p.accent } else { p.fg });
            match style {
                LineDashStyle::Solid => {
                    ui.painter().line_segment([a, b], s);
                }
                LineDashStyle::Dashed => paint_dashed_segment(ui.painter(), a, b, s, 6.0, 3.5),
                LineDashStyle::Dotted => paint_dashed_segment(ui.painter(), a, b, s, 1.8, 3.0),
            }
        }
        if resp.on_hover_text(style.display_name()).clicked() && !active {
            *current = style;
            changed = true;
        }
    }
    changed
}

fn arrowhead_picker_row(ui: &mut Ui, current: &mut DiagramArrowhead, is_start: bool) -> bool {
    let p = theme::palette(ui);
    let mut changed = false;
    ui.vertical(|ui| {
        for row in DiagramArrowhead::ALL.chunks(5) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for &head in row {
                    let active = *current == head;
                    let (rect, resp) = ui.allocate_exact_size(vec2(36.0, 22.0), Sense::click());
                    if ui.is_rect_visible(rect) {
                        let bg = if active {
                            p.accent_bg.gamma_multiply(0.18)
                        } else if resp.hovered() {
                            p.fg.gamma_multiply(0.08)
                        } else {
                            p.fg.gamma_multiply(0.04)
                        };
                        let border = if active {
                            Stroke::new(1.2, p.accent)
                        } else {
                            Stroke::new(1.0, p.borders)
                        };
                        ui.painter().rect(
                            rect,
                            CornerRadius::same(5),
                            bg,
                            border,
                            StrokeKind::Inside,
                        );

                        let color = if active { p.accent } else { p.fg };
                        paint_arrowhead_icon(
                            ui.painter(),
                            rect.shrink2(vec2(6.0, 4.0)),
                            head,
                            is_start,
                            color,
                        );
                    }
                    if resp.on_hover_text(head.label()).clicked() && !active {
                        *current = head;
                        changed = true;
                    }
                }
            });
        }
    });
    changed
}

fn paint_routing_icon(
    painter: &egui::Painter,
    rect: Rect,
    mode: DiagramRoutingMode,
    stroke: Stroke,
) {
    let a = pos2(rect.left() + 1.0, rect.bottom() - 2.0);
    let b = pos2(rect.right() - 1.0, rect.top() + 2.0);
    match mode {
        DiagramRoutingMode::Straight => {
            painter.line_segment([a, b], stroke);
        }
        DiagramRoutingMode::Elbow => {
            let mid_x = rect.center().x;
            let pts = vec![a, pos2(mid_x, a.y), pos2(mid_x, b.y), b];
            painter.add(Shape::Path(epaint::PathShape::line(pts, stroke)));
        }
        DiagramRoutingMode::Curved => {
            let ctrl1 = pos2(rect.center().x + 2.0, a.y);
            let ctrl2 = pos2(rect.center().x - 2.0, b.y);
            painter.add(Shape::CubicBezier(
                epaint::CubicBezierShape::from_points_stroke(
                    [a, ctrl1, ctrl2, b],
                    false,
                    Color32::TRANSPARENT,
                    stroke,
                ),
            ));
        }
    }
}

fn paint_arrowhead_icon(
    painter: &egui::Painter,
    rect: Rect,
    head: DiagramArrowhead,
    is_start: bool,
    color: Color32,
) {
    let y = rect.center().y;
    let stroke = Stroke::new(1.4, color);
    let (tip, tail, dir) = if is_start {
        (
            pos2(rect.left() + 1.0, y),
            pos2(rect.right() - 1.0, y),
            1.0_f32,
        )
    } else {
        (
            pos2(rect.right() - 1.0, y),
            pos2(rect.left() + 1.0, y),
            -1.0_f32,
        )
    };

    // Open circles end the shaft, so it does not show through them.
    let shaft_end = match head {
        DiagramArrowhead::ZeroOrOne => pos2(tip.x + dir * 11.0, y),
        DiagramArrowhead::ZeroOrMany => pos2(tip.x + dir * 15.0, y),
        _ => tip,
    };
    painter.line_segment([tail, shaft_end], stroke);

    match head {
        DiagramArrowhead::None => {}
        DiagramArrowhead::Open => {
            let wing1 = pos2(tip.x + dir * 5.0, y - 4.0);
            let wing2 = pos2(tip.x + dir * 5.0, y + 4.0);
            painter.line_segment([wing1, tip], stroke);
            painter.line_segment([wing2, tip], stroke);
        }
        DiagramArrowhead::Filled => {
            let pts = vec![
                tip,
                pos2(tip.x + dir * 6.0, y - 4.0),
                pos2(tip.x + dir * 6.0, y + 4.0),
            ];
            painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                pts,
                color,
                Stroke::NONE,
            )));
        }
        DiagramArrowhead::Diamond => {
            let pts = vec![
                tip,
                pos2(tip.x + dir * 4.5, y - 3.5),
                pos2(tip.x + dir * 9.0, y),
                pos2(tip.x + dir * 4.5, y + 3.5),
            ];
            painter.add(Shape::Path(epaint::PathShape::convex_polygon(
                pts,
                color,
                Stroke::NONE,
            )));
        }
        DiagramArrowhead::Circle => {
            let center = pos2(tip.x + dir * 3.5, y);
            painter.circle_filled(center, 3.2, color);
        }
        DiagramArrowhead::ExactlyOne
        | DiagramArrowhead::ZeroOrOne
        | DiagramArrowhead::Many
        | DiagramArrowhead::OneOrMany
        | DiagramArrowhead::ZeroOrMany => {
            let at = |dist: f32| pos2(tip.x + dir * dist, y);
            let bar = |dist: f32| {
                painter.line_segment(
                    [at(dist) - vec2(0.0, 4.0), at(dist) + vec2(0.0, 4.0)],
                    stroke,
                );
            };
            let foot = matches!(
                head,
                DiagramArrowhead::Many | DiagramArrowhead::OneOrMany | DiagramArrowhead::ZeroOrMany
            );
            if foot {
                for dy in [-4.0, 0.0, 4.0] {
                    painter.line_segment([pos2(tip.x, y + dy), at(7.0)], stroke);
                }
            }
            match head {
                DiagramArrowhead::ExactlyOne => {
                    bar(3.0);
                    bar(6.0);
                }
                DiagramArrowhead::ZeroOrOne => bar(3.0),
                DiagramArrowhead::OneOrMany => bar(10.0),
                _ => {}
            }
            match head {
                DiagramArrowhead::ZeroOrOne => {
                    painter.circle_stroke(at(8.0), 3.0, stroke);
                }
                DiagramArrowhead::ZeroOrMany => {
                    painter.circle_stroke(at(12.0), 3.0, stroke);
                }
                _ => {}
            }
        }
    }
}

fn draw_arrange_align_section(
    ui: &mut Ui,
    inspector: &mut DiagramInspectorState,
    actions: &mut Vec<DiagramUiAction>,
) {
    let p = theme::palette(ui);

    let align_gap = 4.0;
    let align_w = ((ui.available_width() - align_gap * 5.0) / 6.0).floor();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = align_gap;
        for op in DiagramAlignOp::ALL {
            let (rect, resp) = ui.allocate_exact_size(vec2(align_w, 26.0), Sense::click());
            if ui.is_rect_visible(rect) {
                let bg = if resp.hovered() {
                    p.fg.gamma_multiply(0.10)
                } else {
                    p.fg.gamma_multiply(0.04)
                };
                ui.painter().rect(
                    rect,
                    CornerRadius::same(5),
                    bg,
                    Stroke::new(1.0, p.borders),
                    StrokeKind::Inside,
                );
                paint_align_icon(ui.painter(), rect.shrink(6.0), op, p.fg);
            }
            if resp.on_hover_text(op.tooltip()).clicked() {
                actions.push(DiagramUiAction::Align(op));
            }
        }
    });

    ui.add_space(5.0);

    // Distribute H / V & Z-Order Front / Back
    let btn_gap = 4.0;
    let btn_w = ((ui.available_width() - btn_gap * 3.0) / 4.0).floor();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = btn_gap;
        if small_action_pill(
            ui,
            vec2(btn_w, 24.0),
            "Dist H",
            "Distribute Horizontally",
            p.fg,
        )
        .clicked()
        {
            actions.push(DiagramUiAction::Distribute(DiagramDistributeOp::Horizontal));
        }
        if small_action_pill(
            ui,
            vec2(btn_w, 24.0),
            "Dist V",
            "Distribute Vertically",
            p.fg,
        )
        .clicked()
        {
            actions.push(DiagramUiAction::Distribute(DiagramDistributeOp::Vertical));
        }
        if small_action_pill(ui, vec2(btn_w, 24.0), "Front", "Bring to Front", p.fg).clicked() {
            actions.push(DiagramUiAction::ZOrder(DiagramZOrderOp::BringToFront));
        }
        if small_action_pill(ui, vec2(btn_w, 24.0), "Back", "Send to Back", p.fg).clicked() {
            actions.push(DiagramUiAction::ZOrder(DiagramZOrderOp::SendToBack));
        }
    });

    ui.add_space(5.0);

    let half_w = ((ui.available_width() - 6.0) * 0.5).floor();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if small_action_pill(
            ui,
            vec2(half_w, 26.0),
            "Duplicate",
            "Duplicate Selection (Ctrl+D)",
            p.fg,
        )
        .clicked()
        {
            actions.push(DiagramUiAction::DuplicateSelection);
        }
        if small_action_pill(
            ui,
            vec2(half_w, 26.0),
            "Delete",
            "Delete Selection (Del)",
            p.destructive,
        )
        .clicked()
        {
            actions.push(DiagramUiAction::DeleteSelection);
        }
    });

    ui.add_space(7.0);

    // Snap-to-Guides & Grid Snap toggles
    ui.horizontal(|ui| {
        ui.label(RichText::new("Smart Guides").small().color(p.fg_muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if form::toggle_switch(ui, &mut inspector.snap_to_guides).changed() {
                actions.push(DiagramUiAction::ToggleSnapToGuides(
                    inspector.snap_to_guides,
                ));
            }
        });
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Grid Snap").small().color(p.fg_muted));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if form::toggle_switch(ui, &mut inspector.snap_to_grid).changed() {
                actions.push(DiagramUiAction::ToggleSnapToGrid(inspector.snap_to_grid));
            }
        });
    });
}

fn small_action_pill(
    ui: &mut Ui,
    size: Vec2,
    label: &str,
    tooltip: &str,
    text_color: Color32,
) -> Response {
    let p = theme::palette(ui);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if resp.hovered() {
            p.fg.gamma_multiply(0.10)
        } else {
            p.fg.gamma_multiply(0.04)
        };
        ui.painter().rect(
            rect,
            CornerRadius::same(6),
            bg,
            Stroke::new(1.0, p.borders),
            StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(11.5),
            text_color,
        );
    }
    resp.on_hover_text(tooltip)
}

fn paint_align_icon(painter: &egui::Painter, r: Rect, op: DiagramAlignOp, color: Color32) {
    let axis = Stroke::new(1.3, color.gamma_multiply(0.7));
    let bar = color;
    match op {
        DiagramAlignOp::Left => {
            painter.line_segment([r.left_top(), r.left_bottom()], axis);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(r.left() + 2.5, r.top() + 2.0),
                    pos2(r.right(), r.center().y - 1.0),
                ),
                1.0,
                bar,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(r.left() + 2.5, r.center().y + 1.5),
                    pos2(r.center().x + 2.0, r.bottom() - 2.0),
                ),
                1.0,
                bar,
            );
        }
        DiagramAlignOp::Center => {
            painter.line_segment(
                [pos2(r.center().x, r.top()), pos2(r.center().x, r.bottom())],
                axis,
            );
            painter.rect_filled(
                Rect::from_center_size(pos2(r.center().x, r.top() + 4.0), vec2(r.width(), 3.2)),
                1.0,
                bar,
            );
            painter.rect_filled(
                Rect::from_center_size(
                    pos2(r.center().x, r.bottom() - 4.0),
                    vec2(r.width() * 0.62, 3.2),
                ),
                1.0,
                bar,
            );
        }
        DiagramAlignOp::Right => {
            painter.line_segment([r.right_top(), r.right_bottom()], axis);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(r.left(), r.top() + 2.0),
                    pos2(r.right() - 2.5, r.center().y - 1.0),
                ),
                1.0,
                bar,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(r.center().x - 2.0, r.center().y + 1.5),
                    pos2(r.right() - 2.5, r.bottom() - 2.0),
                ),
                1.0,
                bar,
            );
        }
        DiagramAlignOp::Top => {
            painter.line_segment([r.left_top(), r.right_top()], axis);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(r.left() + 2.0, r.top() + 2.5),
                    pos2(r.center().x - 1.0, r.bottom()),
                ),
                1.0,
                bar,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(r.center().x + 1.5, r.top() + 2.5),
                    pos2(r.right() - 2.0, r.center().y + 2.0),
                ),
                1.0,
                bar,
            );
        }
        DiagramAlignOp::Middle => {
            painter.line_segment(
                [pos2(r.left(), r.center().y), pos2(r.right(), r.center().y)],
                axis,
            );
            painter.rect_filled(
                Rect::from_center_size(pos2(r.left() + 4.0, r.center().y), vec2(3.2, r.height())),
                1.0,
                bar,
            );
            painter.rect_filled(
                Rect::from_center_size(
                    pos2(r.right() - 4.0, r.center().y),
                    vec2(3.2, r.height() * 0.62),
                ),
                1.0,
                bar,
            );
        }
        DiagramAlignOp::Bottom => {
            painter.line_segment([r.left_bottom(), r.right_bottom()], axis);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(r.left() + 2.0, r.top()),
                    pos2(r.center().x - 1.0, r.bottom() - 2.5),
                ),
                1.0,
                bar,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(r.center().x + 1.5, r.center().y - 2.0),
                    pos2(r.right() - 2.0, r.bottom() - 2.5),
                ),
                1.0,
                bar,
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Interactive Canvas Overlay
// ---------------------------------------------------------------------------

const ACCENT_BLUE: Color32 = Color32::from_rgb(0x0D, 0x99, 0xFF);
const GUIDE_MAGENTA: Color32 = Color32::from_rgb(0xFF, 0x2D, 0x95);
const GUIDE_CYAN: Color32 = Color32::from_rgb(0x00, 0xB8, 0xD9);

/// Draws the interactive Lucidchart-style canvas overlay directly over `canvas_rect`:
/// - Magenta/cyan smart alignment & equal-spacing guide lines with distance badges
/// - Crisp selection bounding box + 8 interactive resize handles
/// - Blue anchor port dots (with white ring & hover glow) around hovered/selected nodes
/// - Quick-add `"+"` directional arrows around a single selected node
/// - Live connector rubber-band preview while dragging from a port
/// - Inline text editing overlay when double-clicking a node or connector label
pub fn draw_diagram_canvas_overlay(
    ui: &mut Ui,
    canvas_rect: Rect,
    overlay: &mut CanvasDiagramOverlayState,
    actions: &mut Vec<DiagramUiAction>,
) {
    // Remember the active canvas rect so the top-center contextual pill aligns over the canvas.
    ui.ctx()
        .data_mut(|d| d.insert_temp(Id::NULL.with(DIAGRAM_CANVAS_RECT_KEY), canvas_rect));

    let painter = ui.painter().with_clip_rect(canvas_rect);

    // 1. Smart alignment & equal-spacing guides
    for guide in &overlay.smart_guides {
        draw_smart_guide(&painter, guide);
    }

    // 2. Individual selected node outlines
    for node in &overlay.selected_nodes {
        painter.rect_stroke(
            node.rect,
            CornerRadius::ZERO,
            Stroke::new(1.5, ACCENT_BLUE),
            StrokeKind::Outside,
        );
    }

    for rect in &overlay.selected_ink {
        painter.rect_stroke(
            rect.expand(4.0),
            CornerRadius::ZERO,
            Stroke::new(1.5, ACCENT_BLUE),
            StrokeKind::Outside,
        );
    }

    // 3. Combined selection bounding box + 8 resize handles
    if let Some(bounds) = overlay.selection_bounds {
        painter.rect_stroke(
            bounds,
            CornerRadius::ZERO,
            Stroke::new(1.5, ACCENT_BLUE),
            StrokeKind::Outside,
        );
        for handle in DiagramResizeHandle::ALL
            .into_iter()
            .filter(|h| h.is_corner(bounds))
        {
            let center = handle.pos(bounds);
            let hit_rect = Rect::from_center_size(center, vec2(12.0, 12.0));
            let resp = ui.interact(
                hit_rect,
                Id::NULL.with(("diagram_resize_handle", handle)),
                Sense::drag(),
            );
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(handle.cursor_icon());
            }
            let visual_size = if resp.hovered() || resp.dragged() {
                8.5
            } else {
                7.0
            };
            let handle_rect = Rect::from_center_size(center, Vec2::splat(visual_size));
            painter.rect(
                handle_rect,
                CornerRadius::same(2),
                Color32::WHITE,
                Stroke::new(1.5, ACCENT_BLUE),
                StrokeKind::Inside,
            );
            if resp.drag_started() {
                actions.push(DiagramUiAction::BeginResizeHandle {
                    handle,
                    screen_pos: resp.interact_pointer_pos().unwrap_or(center),
                });
            }
        }
    }

    // 4. Blue anchor port dots on hovered & selected nodes
    let mut port_nodes: Vec<OverlayNodeInfo> = overlay.selected_nodes.clone();
    if let Some(hovered) = overlay.hovered_node
        && !port_nodes.iter().any(|n| n.id == hovered.id)
    {
        port_nodes.push(hovered);
    }

    for (node_idx, node) in port_nodes.iter().enumerate() {
        for side in DiagramPortSide::ALL {
            let pos = side.dot_pos(node.rect);
            let hit_rect = Rect::from_center_size(pos, vec2(16.0, 16.0));
            let resp = ui.interact(
                hit_rect,
                Id::NULL.with(("diagram_port", node_idx, node.id, side)),
                Sense::click_and_drag(),
            );
            if resp.clicked() {
                actions.push(DiagramUiAction::QuickAddConnectedShape {
                    source_node_id: node.id,
                    side,
                });
            }
            let is_hovered = resp.hovered() || overlay.hovered_port == Some((node.id, side));

            if is_hovered {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                // Soft Lucidchart hover glow halo
                painter.circle_filled(pos, 9.0, ACCENT_BLUE.gamma_multiply(0.24));
            }
            // Crisp white outer ring + blue core dot (radius 4.5px at rest)
            painter.circle(
                pos,
                if is_hovered { 5.2 } else { 4.5 },
                ACCENT_BLUE,
                Stroke::new(1.8, Color32::WHITE),
            );

            if resp.drag_started() {
                actions.push(DiagramUiAction::BeginConnectFromPort {
                    node_id: node.id,
                    port: side,
                    screen_pos: resp.interact_pointer_pos().unwrap_or(pos),
                });
            }
        }
    }

    // 5. Live connector rubber-band preview
    if let Some(preview) = overlay.active_connector_preview {
        draw_connector_preview(&painter, preview);
    }

    // 6. Inline text editing overlay
    if let Some(edit) = overlay.inline_edit.as_mut() {
        draw_inline_text_editor(ui.ctx(), edit, actions);
    }
}

fn draw_smart_guide(painter: &egui::Painter, guide: &SmartGuideLine) {
    let color = match guide.kind {
        SmartGuideKind::Alignment => GUIDE_MAGENTA,
        SmartGuideKind::Spacing => GUIDE_CYAN,
    };
    let stroke = Stroke::new(1.1, color);

    match guide.kind {
        SmartGuideKind::Alignment => {
            paint_dashed_segment(painter, guide.start, guide.end, stroke, 5.0, 3.0);
        }
        SmartGuideKind::Spacing => {
            painter.line_segment([guide.start, guide.end], stroke);
            // End-cap ticks perpendicular to the spacing segment
            let delta = guide.end - guide.start;
            let len = delta.length();
            if len > f32::EPSILON {
                let perp = vec2(-delta.y / len, delta.x / len) * 4.0;
                painter.line_segment([guide.start - perp, guide.start + perp], stroke);
                painter.line_segment([guide.end - perp, guide.end + perp], stroke);
            }
        }
    }

    if let Some(badge) = &guide.badge_text {
        let mid = pos2(
            (guide.start.x + guide.end.x) * 0.5,
            (guide.start.y + guide.end.y) * 0.5,
        );
        let galley =
            painter.layout_no_wrap(badge.clone(), FontId::proportional(10.5), Color32::WHITE);
        let pill = Rect::from_center_size(mid, galley.size() + vec2(12.0, 5.0));
        painter.rect_filled(pill, CornerRadius::same(6), color);
        painter.galley(pill.center() - galley.size() * 0.5, galley, Color32::WHITE);
    }
}

fn draw_connector_preview(painter: &egui::Painter, preview: ConnectorPreview) {
    let end = preview.snapped_target.unwrap_or(preview.end_pos);
    let stroke = Stroke::new(2.0, ACCENT_BLUE);

    let last_dir = match preview.routing_mode {
        DiagramRoutingMode::Straight => {
            painter.line_segment([preview.start_pos, end], stroke);
            (end - preview.start_pos).normalized()
        }
        DiagramRoutingMode::Elbow => {
            let n = preview.source_port.outward_normal();
            let pts = if n.x.abs() > 0.5 {
                let mid_x = (preview.start_pos.x + end.x) * 0.5;
                vec![
                    preview.start_pos,
                    pos2(mid_x, preview.start_pos.y),
                    pos2(mid_x, end.y),
                    end,
                ]
            } else {
                let mid_y = (preview.start_pos.y + end.y) * 0.5;
                vec![
                    preview.start_pos,
                    pos2(preview.start_pos.x, mid_y),
                    pos2(end.x, mid_y),
                    end,
                ]
            };
            let prev = pts[pts.len() - 2];
            painter.add(Shape::Path(epaint::PathShape::line(pts, stroke)));
            (end - prev).normalized()
        }
        DiagramRoutingMode::Curved => {
            let dist = (end - preview.start_pos).length().max(40.0) * 0.42;
            let n = preview.source_port.outward_normal();
            let ctrl1 = preview.start_pos + n * dist;
            let ctrl2 = end - n * dist * 0.5;
            painter.add(Shape::CubicBezier(
                epaint::CubicBezierShape::from_points_stroke(
                    [preview.start_pos, ctrl1, ctrl2, end],
                    false,
                    Color32::TRANSPARENT,
                    stroke,
                ),
            ));
            (end - ctrl2).normalized()
        }
    };

    // Filled arrowhead at cursor tip
    if last_dir.length_sq() > 0.1 {
        let perp = vec2(-last_dir.y, last_dir.x);
        let arrow_pts = vec![
            end,
            end - last_dir * 10.0 + perp * 5.0,
            end - last_dir * 10.0 - perp * 5.0,
        ];
        painter.add(Shape::Path(epaint::PathShape::convex_polygon(
            arrow_pts,
            ACCENT_BLUE,
            Stroke::NONE,
        )));
    }

    // Glowing snap target ring
    if let Some(target) = preview.snapped_target {
        painter.circle_filled(target, 9.0, ACCENT_BLUE.gamma_multiply(0.25));
        painter.circle(target, 5.0, ACCENT_BLUE, Stroke::new(1.8, Color32::WHITE));
    }
}

/// Overlay id of the shape text bar.
pub const TEXT_BAR_ID: &str = "shapetextbar";

fn draw_inline_text_editor(
    ctx: &egui::Context,
    edit: &mut InlineTextEditState,
    actions: &mut Vec<DiagramUiAction>,
) {
    // Plain Enter commits & finishes editing; Shift+Enter passes through to insert a newline.
    let enter_commit = !egui::Popup::is_any_open(ctx)
        && ctx.input_mut(|i| {
            let mut committed = false;
            i.events.retain(|e| {
                if !committed
                    && matches!(
                        e,
                        egui::Event::Key {
                            key: egui::Key::Enter,
                            pressed: true,
                            modifiers,
                            ..
                        } if *modifiers == egui::Modifiers::NONE
                    )
                {
                    committed = true;
                    false
                } else {
                    true
                }
            });
            committed
        });

    // An invisible text field only takes the typing: what is on screen is the shape's own
    // rendering, with the cursor drawn over it by the controller.
    let id = Id::NULL.with(("diagram_inline_edit", edit.target_id));
    let mut changed = false;
    egui::Area::new(id)
        .fixed_pos(edit.screen_rect.center())
        .constrain(false)
        .order(Order::Background)
        .show(ctx, |ui| {
            ui.set_opacity(0.0);
            ui.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
            let mut output = egui::TextEdit::multiline(&mut edit.text)
                .desired_width(edit.screen_rect.width())
                .show(ui);
            changed = output.response.changed();
            let other_text_focused = ui.memory(|m| m.focused()).is_some_and(|fid| {
                fid != output.response.id
                    && egui::text_edit::TextEditState::load(ui.ctx(), fid).is_some()
            });
            if !output.response.has_focus()
                && !other_text_focused
                && !egui::Popup::is_any_open(ui.ctx())
            {
                output.response.request_focus();
            }
            if let Some([caret, anchor]) = edit.set_cursor.take() {
                let range = CCursorRange::two(CCursor::new(anchor), CCursor::new(caret));
                output.state.cursor.set_char_range(Some(range));
                output.state.store(ui.ctx(), output.response.id);
                edit.cursor = [caret, anchor];
                ui.ctx().request_repaint();
            } else if let Some(range) = output.cursor_range {
                edit.cursor = [range.primary.index.into(), range.secondary.index.into()];
            }
        });

    // Plain Enter, Escape, or clicking outside the shape & floating diagram bars finishes editing.
    let fresh = std::mem::take(&mut edit.fresh);
    let esc = !egui::Popup::is_any_open(ctx) && ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let done = enter_commit
        || esc
        || (!fresh
            && ctx.input(|i| i.pointer.any_pressed())
            && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|pos| {
                let bar = Id::NULL.with(("overlay", TEXT_BAR_ID));
                let inspector = Id::NULL.with("diagram_floating_inspector");
                !edit.screen_rect.expand(8.0).contains(pos)
                    && !ctx.layer_id_at(pos).is_some_and(|layer| {
                        layer.id == bar || layer.id == inspector || layer.order == Order::Foreground
                    })
            }));
    if changed || done {
        actions.push(DiagramUiAction::InlineText {
            target_id: edit.target_id,
            is_connector: edit.is_connector,
            slot: edit.slot,
            text: edit.text.clone(),
            done,
        });
    }
}
