// Imports
use super::render;
use super::routing::PortAnchor;
use super::style::LineDashStyle;
use crate::Drawable;
use crate::strokes::Content;
use crate::strokes::textstroke::TextAlignment;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::ext::AabbExt;
use rnote_compose::shapes::Shapeable;
use rnote_compose::{Color, Transformable};
use serde::{Deserialize, Serialize};
use std::f64::consts::FRAC_1_SQRT_2;
use std::sync::atomic::{AtomicU64, Ordering};

/// Global monotonic generator for unique [`DiagramId`] values.
static NEXT_DIAGRAM_ID: AtomicU64 = AtomicU64::new(1);

/// Stable identifier for diagram elements (nodes and connectors), independent of `StrokeKey`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename = "diagram_id")]
pub struct DiagramId(pub u64);

impl DiagramId {
    /// Largest id a peer or file may carry. Ids above it are never allocated locally, so the counter
    /// cannot be pushed to `u64::MAX` and wrap or saturate into collisions.
    pub const MAX: u64 = 1 << 53;

    /// Generates a new unique non-zero `DiagramId`.
    pub fn new() -> Self {
        Self(NEXT_DIAGRAM_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// Ensures the internal counter is strictly greater than `id` (useful after deserializing a document).
    /// Ids beyond [`Self::MAX`] are ignored: the counter never reaches them.
    pub fn ensure_above(id: DiagramId) {
        if id.0 > Self::MAX {
            return;
        }
        let mut current = NEXT_DIAGRAM_ID.load(Ordering::Relaxed);
        while current <= id.0 {
            match NEXT_DIAGRAM_ID.compare_exchange_weak(
                current,
                id.0 + 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
    }
}

impl Default for DiagramId {
    fn default() -> Self {
        Self::new()
    }
}

/// Logical category for grouping shapes in a Lucidchart-style shape palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "shape_category")]
pub enum ShapeCategory {
    #[serde(rename = "flowchart")]
    Flowchart,
    #[serde(rename = "basic")]
    Basic,
    #[serde(rename = "uml_and_architecture")]
    UmlAndArchitecture,
    #[serde(rename = "containers")]
    Containers,
}

impl ShapeCategory {
    pub const ALL: &'static [Self] = &[
        Self::Flowchart,
        Self::Basic,
        Self::UmlAndArchitecture,
        Self::Containers,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Flowchart => "Flowchart",
            Self::Basic => "Basic",
            Self::UmlAndArchitecture => "UML & Architecture",
            Self::Containers => "Containers",
        }
    }
}

/// Rich Lucidchart-grade shape library (18 shapes across 4 categories).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "diagram_shape_kind")]
pub enum DiagramShapeKind {
    // Flowchart
    #[serde(rename = "rectangle")]
    Rectangle,
    #[serde(rename = "rounded_rect")]
    RoundedRect,
    #[serde(rename = "diamond")]
    Diamond,
    #[serde(rename = "stadium")]
    Stadium,
    #[serde(rename = "parallelogram")]
    Parallelogram,
    #[serde(rename = "cylinder")]
    Cylinder,
    #[serde(rename = "document")]
    Document,
    #[serde(rename = "hexagon")]
    Hexagon,
    #[serde(rename = "subroutine")]
    Subroutine,
    #[serde(rename = "trapezoid")]
    Trapezoid,

    // Basic
    #[serde(rename = "triangle")]
    Triangle,
    #[serde(rename = "circle")]
    Circle,
    #[serde(rename = "cloud")]
    Cloud,
    #[serde(rename = "sticky_note")]
    StickyNote,
    #[serde(rename = "callout")]
    Callout,

    // UML & Architecture
    #[serde(rename = "uml_class")]
    UmlClass,
    #[serde(rename = "actor")]
    Actor,

    // Containers
    #[serde(rename = "container")]
    Container,
}

impl Default for DiagramShapeKind {
    fn default() -> Self {
        Self::RoundedRect
    }
}

impl DiagramShapeKind {
    pub const ALL: &'static [Self] = &[
        Self::Rectangle,
        Self::RoundedRect,
        Self::Diamond,
        Self::Stadium,
        Self::Parallelogram,
        Self::Cylinder,
        Self::Document,
        Self::Hexagon,
        Self::Subroutine,
        Self::Trapezoid,
        Self::Triangle,
        Self::Circle,
        Self::Cloud,
        Self::StickyNote,
        Self::Callout,
        Self::UmlClass,
        Self::Actor,
        Self::Container,
    ];

    pub fn all() -> &'static [Self] {
        Self::ALL
    }

    pub fn by_category(category: ShapeCategory) -> Vec<Self> {
        Self::ALL
            .iter()
            .copied()
            .filter(|s| s.category() == category)
            .collect()
    }

    pub fn category(self) -> ShapeCategory {
        match self {
            Self::Rectangle
            | Self::RoundedRect
            | Self::Diamond
            | Self::Stadium
            | Self::Parallelogram
            | Self::Cylinder
            | Self::Document
            | Self::Hexagon
            | Self::Subroutine
            | Self::Trapezoid => ShapeCategory::Flowchart,
            Self::Triangle | Self::Circle | Self::Cloud | Self::StickyNote | Self::Callout => {
                ShapeCategory::Basic
            }
            Self::UmlClass | Self::Actor => ShapeCategory::UmlAndArchitecture,
            Self::Container => ShapeCategory::Containers,
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Rectangle => "Process",
            Self::RoundedRect => "Rounded Process",
            Self::Diamond => "Decision",
            Self::Stadium => "Terminator",
            Self::Parallelogram => "Data (I/O)",
            Self::Cylinder => "Database",
            Self::Document => "Document",
            Self::Hexagon => "Preparation",
            Self::Subroutine => "Subroutine",
            Self::Trapezoid => "Manual Operation",
            Self::Triangle => "Triangle",
            Self::Circle => "Circle / Connector",
            Self::Cloud => "Cloud",
            Self::StickyNote => "Sticky Note",
            Self::Callout => "Callout",
            Self::UmlClass => "UML Class",
            Self::Actor => "Actor",
            Self::Container => "Container / Swimlane",
        }
    }

    pub fn default_size(self) -> Vector2 {
        match self {
            Self::Rectangle | Self::RoundedRect | Self::Subroutine => Vector2::new(160.0, 80.0),
            Self::Diamond => Vector2::new(140.0, 100.0),
            Self::Stadium => Vector2::new(150.0, 64.0),
            Self::Parallelogram | Self::Hexagon | Self::Trapezoid => Vector2::new(160.0, 80.0),
            Self::Cylinder => Vector2::new(120.0, 110.0),
            Self::Document => Vector2::new(150.0, 96.0),
            Self::Triangle => Vector2::new(120.0, 110.0),
            Self::Circle => Vector2::new(100.0, 100.0),
            Self::Cloud => Vector2::new(170.0, 110.0),
            Self::StickyNote => Vector2::new(140.0, 140.0),
            Self::Callout => Vector2::new(170.0, 100.0),
            Self::UmlClass => Vector2::new(180.0, 140.0),
            Self::Actor => Vector2::new(80.0, 120.0),
            Self::Container => Vector2::new(360.0, 240.0),
        }
    }

    pub fn default_label(self) -> &'static str {
        match self {
            Self::Rectangle => "Process",
            Self::RoundedRect => "Step",
            Self::Diamond => "Decision?",
            Self::Stadium => "Start / End",
            Self::Parallelogram => "Data",
            Self::Cylinder => "Database",
            Self::Document => "Document",
            Self::Hexagon => "Prepare",
            Self::Subroutine => "Subroutine",
            Self::Trapezoid => "Manual Op",
            Self::Triangle => "Triangle",
            Self::Circle => "Node",
            Self::Cloud => "Cloud",
            Self::StickyNote => "Note",
            Self::Callout => "Callout",
            Self::UmlClass => "ClassName",
            Self::Actor => "User",
            Self::Container => "Group",
        }
    }
}

/// Curated Lucidchart-inspired theme presets for diagram nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "diagram_theme_preset")]
pub enum DiagramThemePreset {
    #[serde(rename = "ocean_blue")]
    OceanBlue,
    #[serde(rename = "emerald")]
    Emerald,
    #[serde(rename = "amber")]
    Amber,
    #[serde(rename = "rose")]
    Rose,
    #[serde(rename = "violet")]
    Violet,
    #[serde(rename = "slate")]
    Slate,
    #[serde(rename = "dark_pro")]
    DarkPro,
    #[serde(rename = "minimal_white")]
    MinimalWhite,
}

impl Default for DiagramThemePreset {
    fn default() -> Self {
        Self::OceanBlue
    }
}

const fn rgba(r: u8, g: u8, b: u8, a: f64) -> Color {
    Color {
        r: r as f64 / 255.0,
        g: g as f64 / 255.0,
        b: b as f64 / 255.0,
        a,
    }
}

impl DiagramThemePreset {
    pub const ALL: &'static [Self] = &[
        Self::OceanBlue,
        Self::Emerald,
        Self::Amber,
        Self::Rose,
        Self::Violet,
        Self::Slate,
        Self::DarkPro,
        Self::MinimalWhite,
    ];

    pub fn all() -> &'static [Self] {
        Self::ALL
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::OceanBlue => "Ocean Blue",
            Self::Emerald => "Emerald",
            Self::Amber => "Amber",
            Self::Rose => "Rose",
            Self::Violet => "Violet",
            Self::Slate => "Slate",
            Self::DarkPro => "Dark Pro",
            Self::MinimalWhite => "Minimal White",
        }
    }

    pub fn fill_color(self) -> Color {
        match self {
            Self::OceanBlue => rgba(235, 245, 255, 1.0),
            Self::Emerald => rgba(236, 253, 245, 1.0),
            Self::Amber => rgba(255, 251, 235, 1.0),
            Self::Rose => rgba(255, 241, 242, 1.0),
            Self::Violet => rgba(245, 243, 255, 1.0),
            Self::Slate => rgba(241, 245, 249, 1.0),
            Self::DarkPro => rgba(30, 41, 59, 1.0),
            Self::MinimalWhite => rgba(255, 255, 255, 1.0),
        }
    }

    pub fn stroke_color(self) -> Color {
        match self {
            Self::OceanBlue => rgba(37, 99, 235, 1.0),
            Self::Emerald => rgba(5, 150, 105, 1.0),
            Self::Amber => rgba(217, 119, 6, 1.0),
            Self::Rose => rgba(225, 29, 72, 1.0),
            Self::Violet => rgba(124, 58, 237, 1.0),
            Self::Slate => rgba(100, 116, 139, 1.0),
            Self::DarkPro => rgba(96, 165, 250, 1.0),
            Self::MinimalWhite => rgba(100, 116, 139, 1.0),
        }
    }

    pub fn text_color(self) -> Color {
        match self {
            Self::OceanBlue => rgba(30, 58, 138, 1.0),
            Self::Emerald => rgba(6, 78, 59, 1.0),
            Self::Amber => rgba(120, 53, 15, 1.0),
            Self::Rose => rgba(136, 19, 55, 1.0),
            Self::Violet => rgba(76, 29, 149, 1.0),
            Self::Slate => rgba(30, 41, 59, 1.0),
            Self::DarkPro => rgba(241, 245, 249, 1.0),
            Self::MinimalWhite => rgba(15, 23, 42, 1.0),
        }
    }

    pub fn shadow_color(self) -> Color {
        match self {
            Self::DarkPro => rgba(2, 6, 23, 0.45),
            _ => rgba(15, 23, 42, 0.12),
        }
    }

    pub fn to_node_style(self) -> NodeStyle {
        NodeStyle {
            fill_color: self.fill_color(),
            stroke_color: self.stroke_color(),
            stroke_width: 2.0,
            corner_radius: 8.0,
            border_style: LineDashStyle::Solid,
            shadow: true,
            shadow_color: self.shadow_color(),
            shadow_offset: Vector2::new(2.0, 4.0),
            opacity: 1.0,
        }
    }
}

/// Visual styling for a [`DiagramNode`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename = "node_style")]
pub struct NodeStyle {
    pub fill_color: Color,
    pub stroke_color: Color,
    pub stroke_width: f64,
    pub corner_radius: f64,
    pub border_style: LineDashStyle,
    pub shadow: bool,
    pub shadow_color: Color,
    pub shadow_offset: Vector2,
    pub opacity: f64,
}

impl Default for NodeStyle {
    fn default() -> Self {
        DiagramThemePreset::OceanBlue.to_node_style()
    }
}

const CONTAINER_FILL_ALPHA: f64 = 0.12;

/// Text styling for a [`DiagramNode`]'s label.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename = "node_text_style")]
pub struct NodeTextStyle {
    pub font_family: String,
    pub font_size: f64,
    pub font_weight: u16,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub color: Color,
    pub alignment: TextAlignment,
    pub padding: f64,
}

impl Default for NodeTextStyle {
    fn default() -> Self {
        Self {
            font_family: String::from("Sans"),
            font_size: 14.0,
            font_weight: 500,
            italic: false,
            underline: false,
            strikethrough: false,
            color: DiagramThemePreset::OceanBlue.text_color(),
            alignment: TextAlignment::Center,
            padding: 10.0,
        }
    }
}

/// Connection port identifier on a [`DiagramNode`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename = "port_id")]
pub enum PortId {
    #[serde(rename = "top")]
    Top,
    #[serde(rename = "right")]
    Right,
    #[serde(rename = "bottom")]
    Bottom,
    #[serde(rename = "left")]
    Left,
    #[serde(rename = "top_left")]
    TopLeft,
    #[serde(rename = "top_right")]
    TopRight,
    #[serde(rename = "bottom_left")]
    BottomLeft,
    #[serde(rename = "bottom_right")]
    BottomRight,
    #[serde(rename = "center")]
    Center,
    /// Normalized coordinates `(u, v)` in `[0.0, 1.0] x [0.0, 1.0]` within the node's local bounding box.
    #[serde(rename = "custom")]
    Custom(f64, f64),
}

impl PortId {
    pub const CARDINAL: &'static [Self] = &[Self::Top, Self::Right, Self::Bottom, Self::Left];

    pub const STANDARD: &'static [Self] = &[
        Self::Top,
        Self::Right,
        Self::Bottom,
        Self::Left,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    /// Returns the opposite cardinal/diagonal port (useful for quick-add and auto-connection).
    pub fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Right => Self::Left,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
            Self::TopLeft => Self::BottomRight,
            Self::TopRight => Self::BottomLeft,
            Self::BottomLeft => Self::TopRight,
            Self::BottomRight => Self::TopLeft,
            Self::Center => Self::Center,
            Self::Custom(u, v) => Self::Custom(1.0 - u, 1.0 - v),
        }
    }
}

/// A first-class diagram node stored as a [`crate::strokes::Stroke::DiagramNode`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename = "diagram_node")]
pub struct DiagramNode {
    pub id: DiagramId,
    pub shape: DiagramShapeKind,
    pub bounds: Aabb,
    /// Rotation angle in radians around the node center.
    pub rotation: f64,
    pub label: String,
    /// Optional secondary text (e.g. UML class attributes/methods body or container subtitle).
    pub secondary_label: String,
    pub style: NodeStyle,
    pub text_style: NodeTextStyle,
    pub z_index: i32,
}

impl Default for DiagramNode {
    fn default() -> Self {
        let size = DiagramShapeKind::RoundedRect.default_size();
        Self {
            id: DiagramId::new(),
            shape: DiagramShapeKind::RoundedRect,
            bounds: Aabb::new(Vector2::ZERO, size),
            rotation: 0.0,
            label: String::from("Step"),
            secondary_label: String::new(),
            style: NodeStyle::default(),
            text_style: NodeTextStyle::default(),
            z_index: 0,
        }
    }
}

impl DiagramNode {
    /// Creates a new diagram node centered at `center` with the given `size`.
    pub fn new(shape: DiagramShapeKind, center: Vector2, size: Vector2) -> Self {
        let half = Vector2::new(size.x.abs().max(16.0) * 0.5, size.y.abs().max(16.0) * 0.5);
        let bounds = Aabb::new(center - half, center + half);
        let z_index = if shape == DiagramShapeKind::Container {
            -10
        } else {
            0
        };
        let mut style = DiagramThemePreset::OceanBlue.to_node_style();
        let mut text_style = NodeTextStyle::default();
        if matches!(
            shape,
            DiagramShapeKind::Rectangle | DiagramShapeKind::Subroutine
        ) {
            style.corner_radius = 0.0;
        }
        if shape == DiagramShapeKind::StickyNote {
            style = DiagramThemePreset::Amber.to_node_style();
            text_style.color = DiagramThemePreset::Amber.text_color();
        } else if shape == DiagramShapeKind::Container {
            style.fill_color.a = CONTAINER_FILL_ALPHA;
            style.border_style = LineDashStyle::Dashed;
        }
        Self {
            id: DiagramId::new(),
            shape,
            bounds,
            rotation: 0.0,
            label: shape.default_label().to_string(),
            secondary_label: if shape == DiagramShapeKind::UmlClass {
                String::from("+ field: Type\n+ method(): void")
            } else {
                String::new()
            },
            style,
            text_style,
            z_index,
        }
    }

    /// Creates a new diagram node using the shape's default size.
    pub fn with_default_size(shape: DiagramShapeKind, center: Vector2) -> Self {
        Self::new(shape, center, shape.default_size())
    }

    /// Applies a [`DiagramThemePreset`] to this node's style and text color.
    pub fn apply_preset(&mut self, preset: DiagramThemePreset) {
        let prev_border = self.style.border_style;
        let prev_radius = self.style.corner_radius;
        let prev_alpha = if self.shape == DiagramShapeKind::Container {
            CONTAINER_FILL_ALPHA
        } else {
            1.0
        };
        self.style = preset.to_node_style();
        self.style.border_style = prev_border;
        self.style.corner_radius = prev_radius;
        self.style.fill_color.a = prev_alpha;
        self.text_style.color = preset.text_color();
    }

    pub fn with_preset(mut self, preset: DiagramThemePreset) -> Self {
        self.apply_preset(preset);
        self
    }

    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    pub fn with_secondary_label(mut self, text: impl Into<String>) -> Self {
        self.secondary_label = text.into();
        self
    }

    pub fn center(&self) -> Vector2 {
        self.bounds.center()
    }

    pub fn size(&self) -> Vector2 {
        self.bounds.extents()
    }

    pub fn set_center(&mut self, center: Vector2) {
        let half = self.bounds.half_extents();
        self.bounds = Aabb::new(center - half, center + half);
    }

    pub fn set_size(&mut self, size: Vector2) {
        let center = self.center();
        let half = Vector2::new(size.x.abs().max(16.0) * 0.5, size.y.abs().max(16.0) * 0.5);
        self.bounds = Aabb::new(center - half, center + half);
    }

    /// Rotates a vector by `self.rotation` radians.
    fn rotate_vec(&self, v: Vector2) -> Vector2 {
        if self.rotation.abs() < 1e-12 {
            return v;
        }
        let (s, c) = self.rotation.sin_cos();
        Vector2::new(v.x * c - v.y * s, v.x * s + v.y * c)
    }

    /// Computes the accurate world-space boundary position and outward unit normal for `port`.
    pub fn port_anchor(&self, port: PortId) -> PortAnchor {
        let center = self.center();
        let half = self.bounds.half_extents();
        let hw = half.x.max(1.0);
        let hh = half.y.max(1.0);

        let (local_offset, local_normal) = match port {
            PortId::Center => (Vector2::ZERO, Vector2::new(0.0, -1.0)),
            PortId::Custom(u, v) => {
                let u = u.clamp(0.0, 1.0);
                let v = v.clamp(0.0, 1.0);
                let ox = (u - 0.5) * 2.0 * hw;
                let oy = (v - 0.5) * 2.0 * hh;
                // Pick dominant outward normal
                let nx = u - 0.5;
                let ny = v - 0.5;
                let normal = if nx.abs() > ny.abs() {
                    Vector2::new(nx.signum(), 0.0)
                } else if ny.abs() > 1e-6 {
                    Vector2::new(0.0, ny.signum())
                } else {
                    Vector2::new(0.0, -1.0)
                };
                (Vector2::new(ox, oy), normal)
            }
            _ => self.standard_local_port(port, hw, hh),
        };

        let world_pos = center + self.rotate_vec(local_offset);
        let world_normal = self.rotate_vec(local_normal);
        PortAnchor::new(world_pos, world_normal)
    }

    fn standard_local_port(&self, port: PortId, hw: f64, hh: f64) -> (Vector2, Vector2) {
        // Cardinal directions first (exact on all shapes)
        match port {
            PortId::Top => match self.shape {
                DiagramShapeKind::Actor => {
                    return (Vector2::new(0.0, -hh), Vector2::new(0.0, -1.0));
                }
                _ => return (Vector2::new(0.0, -hh), Vector2::new(0.0, -1.0)),
            },
            PortId::Bottom => match self.shape {
                DiagramShapeKind::Document => {
                    // Bottom wave midpoint sits slightly above maxs.y
                    return (Vector2::new(0.0, hh * 0.88), Vector2::new(0.0, 1.0));
                }
                DiagramShapeKind::Callout => {
                    return (Vector2::new(0.0, hh * 0.78), Vector2::new(0.0, 1.0));
                }
                _ => return (Vector2::new(0.0, hh), Vector2::new(0.0, 1.0)),
            },
            PortId::Left => match self.shape {
                DiagramShapeKind::Parallelogram => {
                    // Slanted left edge midpoint is shifted inward by skew/2
                    let skew = (hw * 0.25).min(hh * 0.6);
                    return (Vector2::new(-hw + skew * 0.5, 0.0), Vector2::new(-1.0, 0.0));
                }
                DiagramShapeKind::Trapezoid => {
                    let inset = hw * 0.2;
                    return (
                        Vector2::new(-hw + inset * 0.5, 0.0),
                        Vector2::new(-1.0, 0.0),
                    );
                }
                DiagramShapeKind::Triangle => {
                    // Left edge at y=0 (midpoint of side) is at x = -hw/2
                    return (Vector2::new(-hw * 0.5, 0.0), Vector2::new(-1.0, 0.0));
                }
                _ => return (Vector2::new(-hw, 0.0), Vector2::new(-1.0, 0.0)),
            },
            PortId::Right => match self.shape {
                DiagramShapeKind::Parallelogram => {
                    let skew = (hw * 0.25).min(hh * 0.6);
                    return (Vector2::new(hw - skew * 0.5, 0.0), Vector2::new(1.0, 0.0));
                }
                DiagramShapeKind::Trapezoid => {
                    let inset = hw * 0.2;
                    return (Vector2::new(hw - inset * 0.5, 0.0), Vector2::new(1.0, 0.0));
                }
                DiagramShapeKind::Triangle => {
                    return (Vector2::new(hw * 0.5, 0.0), Vector2::new(1.0, 0.0));
                }
                _ => return (Vector2::new(hw, 0.0), Vector2::new(1.0, 0.0)),
            },
            _ => {}
        }

        // Diagonal ports (TopLeft, TopRight, BottomLeft, BottomRight)
        let (sx, sy) = match port {
            PortId::TopLeft => (-1.0, -1.0),
            PortId::TopRight => (1.0, -1.0),
            PortId::BottomLeft => (-1.0, 1.0),
            PortId::BottomRight => (1.0, 1.0),
            _ => (0.0, 0.0),
        };
        let diag_normal = Vector2::new(sx * FRAC_1_SQRT_2, sy * FRAC_1_SQRT_2);

        let local_pos = match self.shape {
            DiagramShapeKind::Diamond => Vector2::new(sx * hw * 0.5, sy * hh * 0.5),
            DiagramShapeKind::Circle | DiagramShapeKind::Cloud => {
                Vector2::new(sx * hw * FRAC_1_SQRT_2, sy * hh * FRAC_1_SQRT_2)
            }
            DiagramShapeKind::Stadium => {
                let r = hh.min(hw);
                let cx = (hw - r).max(0.0);
                Vector2::new(
                    sx * (cx + r * FRAC_1_SQRT_2),
                    sy * (r * FRAC_1_SQRT_2).min(hh),
                )
            }
            DiagramShapeKind::Hexagon => {
                let inset = (hw * 0.25).min(hh * 0.8);
                Vector2::new(sx * (hw - inset), sy * hh)
            }
            DiagramShapeKind::Triangle => {
                if sy < 0.0 {
                    Vector2::new(sx * hw * 0.25, -hh * 0.5)
                } else {
                    Vector2::new(sx * hw, hh)
                }
            }
            DiagramShapeKind::Trapezoid => {
                if sy < 0.0 {
                    Vector2::new(sx * hw * 0.8, -hh)
                } else {
                    Vector2::new(sx * hw, hh)
                }
            }
            DiagramShapeKind::Parallelogram => {
                let skew = (hw * 0.25).min(hh * 0.6);
                let shift = if sy < 0.0 { skew * 0.5 } else { -skew * 0.5 };
                Vector2::new((sx * (hw - skew * 0.5) + shift).clamp(-hw, hw), sy * hh)
            }
            _ => Vector2::new(sx * hw, sy * hh),
        };

        (local_pos, diag_normal)
    }

    /// Returns all 8 standard boundary port anchors for this node.
    pub fn all_port_anchors(&self) -> Vec<(PortId, PortAnchor)> {
        PortId::STANDARD
            .iter()
            .map(|&pid| (pid, self.port_anchor(pid)))
            .collect()
    }

    /// Returns the 4 cardinal port anchors (`Top`, `Right`, `Bottom`, `Left`).
    pub fn cardinal_port_anchors(&self) -> [(PortId, PortAnchor); 4] {
        [
            (PortId::Top, self.port_anchor(PortId::Top)),
            (PortId::Right, self.port_anchor(PortId::Right)),
            (PortId::Bottom, self.port_anchor(PortId::Bottom)),
            (PortId::Left, self.port_anchor(PortId::Left)),
        ]
    }

    /// Finds the nearest standard port to `point`, returning `(PortId, PortAnchor, distance)`.
    pub fn nearest_port(&self, point: Vector2) -> (PortId, PortAnchor, f64) {
        let mut best_id = PortId::Top;
        let mut best_anchor = self.port_anchor(PortId::Top);
        let mut best_dist = (best_anchor.pos - point).length();

        for &pid in &PortId::STANDARD[1..] {
            let anchor = self.port_anchor(pid);
            let dist = (anchor.pos - point).length();
            if dist < best_dist {
                best_dist = dist;
                best_id = pid;
                best_anchor = anchor;
            }
        }

        (best_id, best_anchor, best_dist)
    }

    /// Automatically chooses the best Lucidchart-style cardinal ports connecting `src` to `dst`.
    pub fn auto_best_ports(src: &DiagramNode, dst: &DiagramNode) -> (PortId, PortId) {
        let d = dst.center() - src.center();
        if d.x.abs() >= d.y.abs() {
            if d.x >= 0.0 {
                (PortId::Right, PortId::Left)
            } else {
                (PortId::Left, PortId::Right)
            }
        } else if d.y >= 0.0 {
            (PortId::Bottom, PortId::Top)
        } else {
            (PortId::Top, PortId::Bottom)
        }
    }

    /// Point-in-node test (accounting for rotation).
    pub fn contains_point(&self, point: Vector2) -> bool {
        let center = self.center();
        let rel = point - center;
        let local = if self.rotation.abs() < 1e-12 {
            rel
        } else {
            let (s, c) = (-self.rotation).sin_cos();
            Vector2::new(rel.x * c - rel.y * s, rel.x * s + rel.y * c)
        };
        let half = self.bounds.half_extents();
        let hw = half.x.max(1.0);
        let hh = half.y.max(1.0);

        match self.shape {
            DiagramShapeKind::Diamond => (local.x.abs() / hw) + (local.y.abs() / hh) <= 1.0,
            DiagramShapeKind::Circle => {
                let nx = local.x / hw;
                let ny = local.y / hh;
                nx * nx + ny * ny <= 1.0
            }
            _ => local.x.abs() <= hw && local.y.abs() <= hh,
        }
    }

    /// Returns the world-space Aabb including stroke width, drop shadow, and rotation.
    fn visual_bounds(&self) -> Aabb {
        let base = if self.rotation.abs() < 1e-12 {
            self.bounds
        } else {
            let c = self.center();
            let h = self.bounds.half_extents();
            let corners = [
                Vector2::new(-h.x, -h.y),
                Vector2::new(h.x, -h.y),
                Vector2::new(h.x, h.y),
                Vector2::new(-h.x, h.y),
            ];
            let mut aabb = Aabb::new_invalid();
            for corner in corners {
                let p = c + self.rotate_vec(corner);
                aabb.take_point(p.into());
            }
            aabb
        };

        let pad = self.style.stroke_width * 0.5
            + if self.style.shadow {
                self.style
                    .shadow_offset
                    .x
                    .abs()
                    .max(self.style.shadow_offset.y.abs())
                    + 6.0
            } else {
                2.0
            };

        base.loosened(pad)
    }
}

impl Shapeable for DiagramNode {
    fn bounds(&self) -> Aabb {
        self.visual_bounds()
    }

    fn hitboxes(&self) -> Vec<Aabb> {
        vec![self.bounds]
    }

    fn outline_path(&self) -> kurbo::BezPath {
        render::node_outline_path(self)
    }
}

impl Transformable for DiagramNode {
    fn translate(&mut self, offset: Vector2) {
        self.bounds = self.bounds.translate(offset);
    }

    fn rotate(&mut self, angle: f64, center: Vector2) {
        let old_center = self.center();
        let rel = old_center - center;
        let (s, c) = angle.sin_cos();
        let new_center = center + Vector2::new(rel.x * c - rel.y * s, rel.x * s + rel.y * c);
        self.set_center(new_center);
        self.rotation += angle;
    }

    fn scale(&mut self, scale: Vector2) {
        let new_mins = Vector2::new(self.bounds.mins.x * scale.x, self.bounds.mins.y * scale.y);
        let new_maxs = Vector2::new(self.bounds.maxs.x * scale.x, self.bounds.maxs.y * scale.y);
        let mut aabb = Aabb::new(new_mins.min(new_maxs), new_mins.max(new_maxs));
        // Enforce a minimum size so nodes never collapse to zero area
        let ext = aabb.extents();
        if ext.x < 16.0 || ext.y < 16.0 {
            let c = aabb.center();
            let h = Vector2::new(ext.x.max(16.0) * 0.5, ext.y.max(16.0) * 0.5);
            aabb = Aabb::new(c - h, c + h);
        }
        self.bounds = aabb;
    }
}

impl Drawable for DiagramNode {
    fn draw(&self, cx: &mut impl piet::RenderContext, image_scale: f64) -> anyhow::Result<()> {
        if image_scale <= 0.0 || self.rotation != 0.0 {
            return render::draw_node(self, cx);
        }
        // Borders on whole pixels, else they smear over two and look soft.
        let mut crisp = self.clone();
        let width_px = if self.style.stroke_width > 0.0 {
            (self.style.stroke_width * image_scale).round().max(1.0)
        } else {
            0.0
        };
        let snap = |v: f64| super::routing::snap_to_pixels(v, image_scale, width_px);
        crisp.style.stroke_width = width_px / image_scale;
        crisp.bounds.mins = Vector2::new(snap(self.bounds.mins.x), snap(self.bounds.mins.y));
        crisp.bounds.maxs = Vector2::new(snap(self.bounds.maxs.x), snap(self.bounds.maxs.y));
        render::draw_node(&crisp, cx)
    }
}

impl Content for DiagramNode {
    fn update_geometry(&mut self) {
        self.bounds.ensure_positive();
    }
}
