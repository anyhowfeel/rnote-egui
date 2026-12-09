// Modules
pub mod connector;
pub mod node;
pub mod ops;
pub mod render;
pub mod routing;
pub mod snap;
pub mod style;
#[cfg(test)]
mod tests;

// Re-exports
pub use connector::{
    ConnectorEndpoint, ConnectorStyle, DiagramConnector, LabelPlacement, LabelStyle,
};
pub use node::{
    DiagramId, DiagramNode, DiagramShapeKind, DiagramThemePreset, NodeStyle, NodeTextStyle, PortId,
    ShapeCategory,
};
pub use routing::{ArrowheadGeometry, PortAnchor, RoutedPath};
pub use snap::{
    AlignMode, DistributeAxis, SnapAxis, SnapGuide, SnapGuideKind, SnapResult, align_bounds,
    align_nodes, compute_snap_guides, distribute_bounds, distribute_nodes,
};
pub use style::{ArrowheadStyle, ConnectorRouting, LineDashStyle};
