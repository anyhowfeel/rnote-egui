//! Drawing handwriting as the images of text lines the model reads.

use resvg::tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

/// The height of the images the model was trained on.
pub const HEIGHT: usize = 48;
/// The widest image the model is set up for.
const MAX_WIDTH: usize = 3200;
const MIN_WIDTH: usize = 32;
/// Paper around the writing, in pixels of the final image.
const MARGIN: f64 = 6.0;
/// The width of the pen, in pixels of the final image.
const PEN: f64 = 2.4;
const SUPERSAMPLE: usize = 4;

type Stroke2 = Vec<[f64; 2]>;

/// One line of text as the model takes it: `HEIGHT` rows of `width` columns, from -1 (ink) to 1
/// (paper).
pub struct Line {
    pub width: usize,
    pub pixels: Vec<f32>,
}

#[derive(Clone, Copy)]
struct Bounds {
    min: [f64; 2],
    max: [f64; 2],
}

impl Bounds {
    fn of(stroke: &[[f64; 2]]) -> Option<Self> {
        let first = *stroke.first()?;
        Some(stroke.iter().fold(
            Self {
                min: first,
                max: first,
            },
            |b, p| Self {
                min: [b.min[0].min(p[0]), b.min[1].min(p[1])],
                max: [b.max[0].max(p[0]), b.max[1].max(p[1])],
            },
        ))
    }

    fn union(self, other: Self) -> Self {
        Self {
            min: [self.min[0].min(other.min[0]), self.min[1].min(other.min[1])],
            max: [self.max[0].max(other.max[0]), self.max[1].max(other.max[1])],
        }
    }

    fn width(self) -> f64 {
        self.max[0] - self.min[0]
    }

    fn height(self) -> f64 {
        self.max[1] - self.min[1]
    }

    /// How much of the shorter of the two heights lies in both.
    fn vertical_overlap(self, other: Self) -> f64 {
        let shared = self.max[1].min(other.max[1]) - self.min[1].max(other.min[1]);
        let shorter = self.height().min(other.height()).max(1e-9);
        shared / shorter
    }
}

/// Splits the strokes into the lines they were written on, top to bottom, and draws each.
pub fn lines(strokes: &[Stroke2]) -> Vec<Line> {
    group_into_lines(strokes)
        .iter()
        .filter_map(|line| draw(line))
        .collect()
}

/// A stroke joins the line whose height range it shares enough of. Dots and accents, which
/// hover above the letters, are close enough to the line's range to join it.
fn group_into_lines(strokes: &[Stroke2]) -> Vec<Vec<&Stroke2>> {
    let mut boxed: Vec<(&Stroke2, Bounds)> = strokes
        .iter()
        .filter_map(|stroke| Bounds::of(stroke).map(|b| (stroke, b)))
        .collect();
    boxed.sort_by(|(_, a), (_, b)| (a.min[1] + a.max[1]).total_cmp(&(b.min[1] + b.max[1])));

    // Dots and accents hover above the letters, and dashes sit between them: they count with a
    // taller box, a share of what strokes are typically tall, so that they are not left on a
    // line of their own.
    let mut heights: Vec<f64> = boxed.iter().map(|(_, b)| b.height()).collect();
    heights.sort_by(f64::total_cmp);
    let pad = heights.get(heights.len() / 2).copied().unwrap_or_default() * 0.5;

    let expand = |b: Bounds| Bounds {
        min: [b.min[0], b.min[1] - pad],
        max: [b.max[0], b.max[1] + pad],
    };
    let mut lines: Vec<(Bounds, Vec<&Stroke2>)> = Vec::new();
    for (stroke, bounds) in boxed {
        let reach = expand(bounds);
        match lines
            .iter_mut()
            .find(|(range, _)| expand(*range).vertical_overlap(reach) > 0.35)
        {
            Some((range, members)) => {
                *range = range.union(bounds);
                members.push(stroke);
            }
            None => lines.push((bounds, vec![stroke])),
        }
    }
    lines.sort_by(|(a, _), (b, _)| a.min[1].total_cmp(&b.min[1]));
    lines.into_iter().map(|(_, members)| members).collect()
}

/// Draws the strokes of one line, scaled to the height of the model's images.
fn draw(strokes: &[&Stroke2]) -> Option<Line> {
    let bounds = strokes
        .iter()
        .filter_map(|stroke| Bounds::of(stroke))
        .reduce(Bounds::union)?;
    let inner = HEIGHT as f64 - 2.0 * MARGIN;
    // A line of a lone dash or dot has hardly any height to go by. The widest line the model
    // takes is about 60 times as wide as tall, so the width stands in below that ratio.
    let (w, h) = (bounds.width().max(1e-6), bounds.height().max(1e-6));
    let mut scale = inner / h.max(w / 60.0);
    if w * scale + 2.0 * MARGIN > MAX_WIDTH as f64 {
        scale = (MAX_WIDTH as f64 - 2.0 * MARGIN) / w;
    }
    let width = ((w * scale + 2.0 * MARGIN).ceil() as usize).clamp(MIN_WIDTH, MAX_WIDTH);
    let offset = [
        MARGIN - bounds.min[0] * scale,
        (HEIGHT as f64 - h * scale) / 2.0 - bounds.min[1] * scale,
    ];

    let ss = SUPERSAMPLE as f64;
    let mut paper = Pixmap::new((width * SUPERSAMPLE) as u32, (HEIGHT * SUPERSAMPLE) as u32)?;
    paper.fill(Color::WHITE);
    let mut ink = Paint::default();
    ink.set_color(Color::BLACK);
    ink.anti_alias = true;
    let pen = Stroke {
        width: (PEN * ss) as f32,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    for stroke in strokes {
        let mapped: Vec<(f32, f32)> = stroke
            .iter()
            .map(|p| {
                (
                    ((p[0] * scale + offset[0]) * ss) as f32,
                    ((p[1] * scale + offset[1]) * ss) as f32,
                )
            })
            .collect();
        let Some(&(x, y)) = mapped.first() else {
            continue;
        };
        if mapped.len() == 1 {
            if let Some(dot) = PathBuilder::from_circle(x, y, pen.width / 2.0) {
                paper.fill_path(&dot, &ink, FillRule::Winding, Transform::identity(), None);
            }
            continue;
        }
        let mut path = PathBuilder::new();
        path.move_to(x, y);
        for &(x, y) in &mapped[1..] {
            path.line_to(x, y);
        }
        if let Some(path) = path.finish() {
            paper.stroke_path(&path, &ink, &pen, Transform::identity(), None);
        }
    }

    // Averages the supersampled pixels down and normalizes as PP-OCR does: (v / 255 - 0.5) / 0.5.
    let mut pixels = vec![0.0f32; HEIGHT * width];
    let data = paper.data();
    let samples = (SUPERSAMPLE * SUPERSAMPLE) as f32;
    for y in 0..HEIGHT {
        for x in 0..width {
            let mut sum = 0.0;
            for dy in 0..SUPERSAMPLE {
                for dx in 0..SUPERSAMPLE {
                    let at =
                        ((y * SUPERSAMPLE + dy) * width * SUPERSAMPLE + x * SUPERSAMPLE + dx) * 4;
                    sum += f32::from(data[at]);
                }
            }
            pixels[y * width + x] = (sum / samples / 255.0 - 0.5) / 0.5;
        }
    }
    Some(Line { width, pixels })
}

/// A picture of text, scaled to the height of the model's images. For tests.
#[cfg(test)]
pub fn from_image(path: &std::path::Path) -> anyhow::Result<Line> {
    use image::imageops::{FilterType, resize};
    let gray = image::open(path)?.to_luma8();
    let ratio = f64::from(gray.width()) / f64::from(gray.height());
    let width = ((HEIGHT as f64 * ratio).ceil() as usize).clamp(MIN_WIDTH, MAX_WIDTH);
    let scaled = resize(&gray, width as u32, HEIGHT as u32, FilterType::Triangle);
    let pixels = scaled
        .pixels()
        .map(|p| (f32::from(p.0[0]) / 255.0 - 0.5) / 0.5)
        .collect();
    Ok(Line { width, pixels })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(top: f64) -> Vec<Stroke2> {
        vec![
            vec![[0.0, top], [10.0, top + 30.0]],
            vec![[14.0, top + 5.0], [30.0, top + 28.0]],
            // A dot above the letters.
            vec![[16.0, top - 6.0]],
        ]
    }

    #[test]
    fn lines_are_separated_vertically_and_read_top_down() {
        let mut strokes = word(200.0);
        strokes.extend(word(0.0));
        let grouped = group_into_lines(&strokes);
        assert_eq!(grouped.len(), 2);
        assert_eq!(grouped[0].len(), 3);
        assert!(grouped[0].iter().all(|s| s[0][1] < 100.0));
    }

    #[test]
    fn a_line_is_as_tall_as_the_model_wants_and_normalized() {
        let strokes = word(0.0);
        let drawn = lines(&strokes);
        assert_eq!(drawn.len(), 1);
        let line = &drawn[0];
        assert_eq!(line.pixels.len(), HEIGHT * line.width);
        assert!(line.pixels.iter().all(|v| (-1.0..=1.0).contains(v)));
        assert!(line.pixels.iter().any(|v| *v < -0.5), "some ink");
        assert!(line.pixels.iter().any(|v| *v > 0.9), "some paper");
    }

    #[test]
    fn no_strokes_make_no_lines() {
        assert!(lines(&[]).is_empty());
        assert!(lines(&[vec![]]).is_empty());
    }
}
