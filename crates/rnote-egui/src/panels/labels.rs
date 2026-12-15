//! Display names and icons of the engine enums edited in the panels.

use super::model::*;
use crate::widgets::choice::Choice;
use crate::widgets::i18n::tr;

macro_rules! choice {
    ($ty:ty { $($variant:ident => $label:literal $(, $icon:literal)?;)+ }) => {
        impl Choice for $ty {
            const ALL: &'static [Self] = &[$(<$ty>::$variant),+];

            fn label(&self) -> String {
                match self {
                    $(<$ty>::$variant => tr($label),)+
                }
            }

            fn icon(&self) -> Option<&'static str> {
                match self {
                    $(<$ty>::$variant => choice!(@icon $($icon)?),)+
                }
            }
        }
    };
    (@icon $icon:literal) => { Some($icon) };
    (@icon) => { None };
}

choice!(PenStyle {
    Brush => "Brush", "pen-brush-symbolic";
    Shaper => "Shaper", "pen-shaper-symbolic";
    Typewriter => "Typewriter", "pen-typewriter-symbolic";
    Eraser => "Eraser", "pen-eraser-symbolic";
    Selector => "Selector", "pen-selector-symbolic";
    Tools => "Tools", "pen-tools-symbolic";
});

choice!(BrushStyle {
    Solid => "Solid", "pen-brush-style-solid-symbolic";
    Marker => "Highlighter / Marker", "pen-brush-style-marker-symbolic";
    Textured => "Textured", "pen-brush-style-textured-symbolic";
});

choice!(PenPathBuilderType {
    Simple => "Simple";
    Curved => "Curved";
    Modeled => "Modeled";
});

pub fn builder_description(builder: PenPathBuilderType) -> String {
    match builder {
        PenPathBuilderType::Simple => tr("Produces line segments from the raw input."),
        PenPathBuilderType::Curved => tr("Produces smooth, curved segments."),
        PenPathBuilderType::Modeled => tr("Produces a modeled path with physics based algorithms."),
    }
}

choice!(PressureCurve {
    Const => "Constant";
    Linear => "Linear";
    Sqrt => "Square root";
    Cbrt => "Cubic root";
    Pow2 => "Quadratic Parabola";
    Pow3 => "Cubic Parabola";
});

choice!(TexturedDotsDistribution {
    Uniform => "Uniform";
    Normal => "Normal";
    Exponential => "Exponential";
    ReverseExponential => "Reverse Exponential";
});

choice!(ShaperStyle {
    Smooth => "Smooth", "pen-shaper-style-smooth-symbolic";
    Rough => "Rough", "pen-shaper-style-rough-symbolic";
    Textured => "Pencil", "pen-brush-style-textured-symbolic";
});

choice!(LineCap {
    Straight => "Straight";
    Rounded => "Round";
});

choice!(LineStyle {
    Solid => "Solid";
    Dotted => "Dotted";
    DashedNarrow => "Dashed (narrow)";
    DashedEquidistant => "Dashed (equidistant)";
    DashedWide => "Dashed (wide)";
});

choice!(FillStyle {
    Solid => "Solid";
    Hachure => "Hachure";
    ZigZag => "Zig-Zag";
    ZigZagLine => "Zig-Zag Line";
    Crosshatch => "Crosshatch";
    Dots => "Dots";
    Dashed => "Dashed";
});

choice!(ShapeBuilderType {
    Line => "Line", "shapebuilder-line-symbolic";
    Arrow => "Arrow", "shapebuilder-arrow-symbolic";
    Rectangle => "Rectangle", "shapebuilder-rectangle-symbolic";
    Grid => "Grid", "shapebuilder-grid-symbolic";
    CoordSystem2D => "2D coordinate system", "shapebuilder-coordsystem2d-symbolic";
    CoordSystem3D => "3D coordinate system", "shapebuilder-coordsystem3d-symbolic";
    QuadrantCoordSystem2D => "2D single quadrant coordinate system", "shapebuilder-quadrantcoordsystem2d-symbolic";
    Ellipse => "Ellipse", "shapebuilder-ellipse-symbolic";
    FociEllipse => "Ellipse with foci", "shapebuilder-fociellipse-symbolic";
    QuadBez => "Quadratic bezier curve", "shapebuilder-quadbez-symbolic";
    CubBez => "Cubic bezier curve", "shapebuilder-cubbez-symbolic";
    Polyline => "Polyline", "shapebuilder-polyline-symbolic";
    Polygon => "Polygon", "shapebuilder-polygon-symbolic";
});

pub fn shape_builder_groups() -> [(String, &'static [ShapeBuilderType]); 4] {
    use ShapeBuilderType::*;
    [
        (tr("Miscellaneous"), &[Line, Arrow, Rectangle, Grid]),
        (
            tr("Coordinate Systems"),
            &[CoordSystem2D, CoordSystem3D, QuadrantCoordSystem2D],
        ),
        (tr("Ellipses"), &[Ellipse, FociEllipse]),
        (tr("Curves & Paths"), &[QuadBez, CubBez, Polyline, Polygon]),
    ]
}

choice!(TextAlignment {
    Start => "Align Left", "text-align-start-symbolic";
    Center => "Align Center", "text-align-center-symbolic";
    End => "Align Right", "text-align-end-symbolic";
    Fill => "Fill", "text-align-fill-symbolic";
});

choice!(EraserStyle {
    TrashCollidingStrokes => "Trash Strokes", "pen-eraser-trash-colliding-strokes-symbolic";
    SplitCollidingStrokes => "Split Strokes", "pen-eraser-split-colliding-strokes-symbolic";
});

choice!(SelectorStyle {
    Polygon => "Select With a Polygon", "pen-selector-polygon-symbolic";
    Rectangle => "Select With a Rectangle", "pen-selector-rectangle-symbolic";
    Single => "Select One by One", "pen-selector-single-symbolic";
    IntersectingPath => "Select Intersecting Path", "pen-selector-intersectingpath-symbolic";
});

choice!(ToolStyle {
    VerticalSpace => "Insert Vertical Space", "pen-tools-verticalspacetool-symbolic";
    OffsetCamera => "Move View", "pen-tools-offsetcameratool-symbolic";
    Zoom => "Zoom In/Out", "pen-tools-zoomtool-symbolic";
    Laser => "Laser", "pen-tools-laser-symbolic";
});

choice!(ShortcutKey {
    StylusPrimaryButton => "Stylus Primary Button Action", "stylus-button-primary-symbolic";
    StylusSecondaryButton => "Stylus Secondary Button Action", "stylus-button-secondary-symbolic";
    MouseSecondaryButton => "Mouse Secondary Button Action", "mouse-button-secondary-symbolic";
    TouchTwoFingerLongPress => "Touch Two-Finger Long-Press Action", "touch-two-finger-long-press-symbolic";
    KeyboardCtrlSpace => "Keyboard Ctrl-Space Action", "keyboard-ctrl-space-shortcut-symbolic";
    DrawingPadButton0 => "Drawing Pad Button 1 Action", "drawing-pad-button-1-symbolic";
    DrawingPadButton1 => "Drawing Pad Button 2 Action", "drawing-pad-button-2-symbolic";
    DrawingPadButton2 => "Drawing Pad Button 3 Action", "drawing-pad-button-3-symbolic";
    DrawingPadButton3 => "Drawing Pad Button 4 Action", "drawing-pad-button-4-symbolic";
});

choice!(ShortcutMode {
    Temporary => "Temporary";
    Permanent => "Permanent";
    Toggle => "Toggle";
    Disabled => "Disabled";
});

choice!(PredefinedFormat {
    A6 => "A6";
    A5 => "A5";
    A4 => "A4";
    A3 => "A3";
    A2 => "A2";
    UsLetter => "US letter";
    UsLegal => "US legal";
    Custom => "Custom";
});

choice!(Orientation {
    Portrait => "Portrait";
    Landscape => "Landscape";
});

choice!(Layout {
    FixedSize => "Fixed Size";
    ContinuousVertical => "Continuous Vertical";
    SemiInfinite => "Semi Infinite";
    Infinite => "Infinite";
});

choice!(PatternStyle {
    None => "None";
    Lines => "Lines";
    Grid => "Grid";
    Dots => "Dots";
    IsometricGrid => "Isometric Grid";
    IsometricDots => "Isometric Dots";
});

choice!(SplitOrder {
    RowMajor => "Horizontal First";
    ColumnMajor => "Vertical First";
});

choice!(DocExportFormat {
    Svg => "Svg";
    Pdf => "Pdf";
    Xopp => "Xopp";
});

choice!(DocPagesExportFormat {
    Svg => "Svg";
    Png => "Png";
    Jpeg => "Jpeg";
});

choice!(SelectionExportFormat {
    Svg => "Svg";
    Png => "Png";
    Jpeg => "Jpeg";
});

choice!(PdfImportPagesType {
    Vector => "Vector";
    Bitmap => "Bitmap";
});

choice!(PdfImportPageSpacing {
    Continuous => "Continuous";
    OnePerDocumentPage => "One per Document Page";
});
