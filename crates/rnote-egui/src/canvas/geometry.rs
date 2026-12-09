use kurbo::{Affine, Point, Rect};

/// Maps canvas surface coordinates (egui points relative to the canvas origin)
/// to physical framebuffer pixels and to clip space.
#[derive(Debug, Clone, Copy)]
pub struct SurfaceMapping {
    px_from_surface: Affine,
    screen_px: [u32; 2],
}

impl SurfaceMapping {
    /// `origin` is the canvas top-left in egui points.
    pub fn new(origin: Point, pixels_per_point: f64, screen_px: [u32; 2]) -> Self {
        Self {
            // A canvas starting between two pixels would resample every texture.
            px_from_surface: Affine::translate((origin.to_vec2() * pixels_per_point).round())
                * Affine::scale(pixels_per_point),
            screen_px,
        }
    }

    pub fn screen_px(&self) -> [u32; 2] {
        self.screen_px
    }

    pub fn rect_to_px(&self, rect: Rect) -> Rect {
        self.px_from_surface.transform_rect_bbox(rect)
    }

    pub fn clip_from_surface(&self) -> Affine {
        let w = f64::from(self.screen_px[0].max(1));
        let h = f64::from(self.screen_px[1].max(1));
        Affine::new([2.0 / w, 0.0, 0.0, -2.0 / h, -1.0, 1.0]) * self.px_from_surface
    }
}

/// Corners of `rect` mapped by `transform`, clockwise from the top-left.
pub fn quad_corners(rect: Rect, transform: Affine) -> [Point; 4] {
    [
        Point::new(rect.x0, rect.y0),
        Point::new(rect.x1, rect.y0),
        Point::new(rect.x1, rect.y1),
        Point::new(rect.x0, rect.y1),
    ]
    .map(|p| transform * p)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScissorRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl ScissorRect {
    pub fn from_px(rect: Rect, screen_px: [u32; 2]) -> Self {
        let clamp_x = |v: f64| v.round().clamp(0.0, f64::from(screen_px[0])) as u32;
        let clamp_y = |v: f64| v.round().clamp(0.0, f64::from(screen_px[1])) as u32;
        let (x0, x1) = (clamp_x(rect.x0), clamp_x(rect.x1));
        let (y0, y1) = (clamp_y(rect.y0), clamp_y(rect.y1));
        Self {
            x: x0,
            y: y0,
            width: x1.saturating_sub(x0),
            height: y1.saturating_sub(y0),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// Stack of nested axis-aligned clip rects, each the intersection with its parent.
#[derive(Debug, Clone)]
pub struct ClipStack {
    stack: Vec<Rect>,
}

impl ClipStack {
    pub fn new(base: Rect) -> Self {
        Self { stack: vec![base] }
    }

    pub fn current(&self) -> Rect {
        *self.stack.last().expect("clip stack always holds its base")
    }

    pub fn push(&mut self, rect: Rect) {
        let clip = self.current().intersect(rect);
        self.stack.push(clip);
    }

    pub fn pop(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        } else {
            tracing::warn!("unbalanced PopClip in frame");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_point_eq(a: Point, b: Point) {
        assert!((a - b).hypot() < 1e-9, "{a:?} != {b:?}");
    }

    #[test]
    fn surface_to_clip_space_honours_origin_and_scale() {
        let mapping = SurfaceMapping::new(Point::new(10.0, 20.0), 2.0, [200, 100]);
        let clip = mapping.clip_from_surface();
        assert_point_eq(clip * Point::new(-10.0, -20.0), Point::new(-1.0, 1.0));
        assert_point_eq(clip * Point::new(90.0, 30.0), Point::new(1.0, -1.0));
        assert_point_eq(clip * Point::new(40.0, 5.0), Point::new(0.0, 0.0));
    }

    #[test]
    fn rect_to_px_scales_by_pixels_per_point() {
        let mapping = SurfaceMapping::new(Point::new(5.0, 5.0), 1.5, [100, 100]);
        assert_eq!(
            mapping.rect_to_px(Rect::new(0.0, 0.0, 10.0, 20.0)),
            Rect::new(8.0, 8.0, 23.0, 38.0)
        );
    }

    #[test]
    fn quad_corners_apply_transform() {
        let corners = quad_corners(
            Rect::new(0.0, 0.0, 2.0, 1.0),
            Affine::translate((1.0, 1.0)) * Affine::rotate(std::f64::consts::FRAC_PI_2),
        );
        assert_point_eq(corners[0], Point::new(1.0, 1.0));
        assert_point_eq(corners[1], Point::new(1.0, 3.0));
        assert_point_eq(corners[2], Point::new(0.0, 3.0));
        assert_point_eq(corners[3], Point::new(0.0, 1.0));
    }

    #[test]
    fn clip_stack_intersects_and_restores() {
        let mut stack = ClipStack::new(Rect::new(0.0, 0.0, 100.0, 100.0));
        stack.push(Rect::new(50.0, -10.0, 200.0, 60.0));
        assert_eq!(stack.current(), Rect::new(50.0, 0.0, 100.0, 60.0));
        stack.push(Rect::new(0.0, 40.0, 70.0, 300.0));
        assert_eq!(stack.current(), Rect::new(50.0, 40.0, 70.0, 60.0));
        stack.pop();
        assert_eq!(stack.current(), Rect::new(50.0, 0.0, 100.0, 60.0));
        stack.pop();
        stack.pop();
        assert_eq!(stack.current(), Rect::new(0.0, 0.0, 100.0, 100.0));
    }

    #[test]
    fn disjoint_clips_yield_empty_scissor() {
        let mut stack = ClipStack::new(Rect::new(0.0, 0.0, 10.0, 10.0));
        stack.push(Rect::new(20.0, 20.0, 30.0, 30.0));
        assert!(ScissorRect::from_px(stack.current(), [100, 100]).is_empty());
    }

    #[test]
    fn scissor_is_clamped_to_screen() {
        let scissor = ScissorRect::from_px(Rect::new(-5.0, 10.4, 300.0, 50.6), [200, 100]);
        assert_eq!(
            scissor,
            ScissorRect {
                x: 0,
                y: 10,
                width: 200,
                height: 41
            }
        );
    }
}
