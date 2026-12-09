//! Style enums shared by diagram nodes, connectors, routing and rendering.
use serde::{Deserialize, Serialize};

/// Connector routing algorithm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "connector_routing")]
pub enum ConnectorRouting {
    #[serde(rename = "straight")]
    Straight,
    #[serde(rename = "orthogonal")]
    Orthogonal,
    #[serde(rename = "curved")]
    Curved,
}

impl Default for ConnectorRouting {
    fn default() -> Self {
        Self::Orthogonal
    }
}

impl ConnectorRouting {
    pub const ALL: &'static [Self] = &[Self::Orthogonal, Self::Curved, Self::Straight];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Straight => "Straight",
            Self::Orthogonal => "Elbow (Orthogonal)",
            Self::Curved => "Curved",
        }
    }
}

/// Arrowhead style for either end of a [`DiagramConnector`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "arrowhead_style")]
pub enum ArrowheadStyle {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "open_arrow")]
    OpenArrow,
    #[serde(rename = "filled_arrow")]
    FilledArrow,
    #[serde(rename = "hollow_triangle")]
    HollowTriangle,
    #[serde(rename = "filled_diamond")]
    FilledDiamond,
    #[serde(rename = "hollow_diamond")]
    HollowDiamond,
    #[serde(rename = "circle")]
    Circle,
    /// Database cardinality marks, crow's foot notation.
    #[serde(rename = "exactly_one")]
    ExactlyOne,
    #[serde(rename = "zero_or_one")]
    ZeroOrOne,
    #[serde(rename = "many")]
    Many,
    #[serde(rename = "one_or_many")]
    OneOrMany,
    #[serde(rename = "zero_or_many")]
    ZeroOrMany,
}

impl Default for ArrowheadStyle {
    fn default() -> Self {
        Self::FilledArrow
    }
}

impl ArrowheadStyle {
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::OpenArrow,
        Self::FilledArrow,
        Self::HollowTriangle,
        Self::FilledDiamond,
        Self::HollowDiamond,
        Self::Circle,
        Self::ExactlyOne,
        Self::ZeroOrOne,
        Self::Many,
        Self::OneOrMany,
        Self::ZeroOrMany,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::OpenArrow => "Open Arrow",
            Self::FilledArrow => "Filled Arrow",
            Self::HollowTriangle => "Hollow Triangle",
            Self::FilledDiamond => "Filled Diamond",
            Self::HollowDiamond => "Hollow Diamond",
            Self::Circle => "Circle",
            Self::ExactlyOne => "Exactly One",
            Self::ZeroOrOne => "Zero Or One",
            Self::Many => "Many",
            Self::OneOrMany => "One Or Many",
            Self::ZeroOrMany => "Zero Or Many",
        }
    }
}

/// Stroke dash pattern shared by diagram nodes and connectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename = "line_dash_style")]
pub enum LineDashStyle {
    #[serde(rename = "solid")]
    Solid,
    #[serde(rename = "dashed")]
    Dashed,
    #[serde(rename = "dotted")]
    Dotted,
}

impl Default for LineDashStyle {
    fn default() -> Self {
        Self::Solid
    }
}

impl LineDashStyle {
    pub const ALL: &'static [Self] = &[Self::Solid, Self::Dashed, Self::Dotted];

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Solid => "Solid",
            Self::Dashed => "Dashed",
            Self::Dotted => "Dotted",
        }
    }

    pub fn to_piet_dash_pattern(self, stroke_width: f64) -> Vec<f64> {
        let w = stroke_width.max(1.0);
        match self {
            Self::Solid => Vec::new(),
            Self::Dashed => vec![w * 4.0, w * 2.5],
            Self::Dotted => vec![w * 0.5, w * 2.5],
        }
    }
}
