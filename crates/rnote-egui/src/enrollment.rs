//! Handwriting which the user wrote for texts they were asked for, to teach a recognizer their
//! hand. It is kept with the settings and can be exported to another machine.

use crate::input::{Phase, StylusSample, Tool};
use crate::panels::settings::RecognizerSettings;
use crate::recognition::{Answer, Recognition, Sample};
use crate::widgets::i18n::tr;
use eframe::egui::{self, Align2, Color32, LayerId, Rect, RichText, Sense, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};

const CANVAS_SIZE: Vec2 = Vec2::new(560.0, 180.0);
const PEN_WIDTH: f32 = 2.5;
/// A pen pressing with half its strength draws a line of the pen width.
const PRESSURE_BASE: f32 = 0.5;
const PROMPT_SIZE: f32 = 32.0;
/// How often each character is written in a round of asking.
const WRITINGS_PER_ROUND: usize = 5;
/// How many times the corners of the stroke are cut to draw it smoothly.
const SMOOTHING_PASSES: usize = 2;
/// Shown in place of a text while the next one is being chosen, so that the window keeps its size.
const WAITING_TEXT: &str = "…";

/// A point of a stroke as it is written: where it is in the writing area and how hard the pen
/// pressed.
type Point = [f32; 3];

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Handwriting {
    samples: Vec<Sample>,
}

impl Handwriting {
    pub fn count(&self) -> usize {
        self.samples.len()
    }

    /// Adds a sample unless it is there already.
    pub fn add(&mut self, sample: Sample) {
        if !self.samples.contains(&sample) {
            self.samples.push(sample);
        }
    }

    /// How often each character was written.
    fn written(&self) -> HashMap<char, usize> {
        let mut written = HashMap::new();
        for c in self
            .samples
            .iter()
            .flat_map(|s| s.text.chars())
            .filter(|c| !c.is_whitespace())
        {
            *written.entry(c).or_default() += 1;
        }
        written
    }

    /// Adds the samples which are not there yet and returns them.
    pub fn merge(&mut self, other: Self) -> Vec<Sample> {
        let new: Vec<Sample> = other
            .samples
            .into_iter()
            .filter(|s| !self.samples.contains(s))
            .collect();
        self.samples.extend(new.iter().cloned());
        new
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }
}

enum Prompt {
    Waiting(Receiver<Answer>),
    Text(String),
    Complete,
    Failed(String),
}

/// The writing area and what it asks for.
struct Session {
    prompt: Prompt,
    /// How much of what is to be written was, once known.
    progress: Option<f32>,
    /// How many rounds of asking were started, each asking every character once more.
    rounds: usize,
    strokes: Vec<Vec<Point>>,
    /// The pointer which writes, from its first contact to its end.
    contact: Option<u64>,
    /// Texts the user declined to write.
    skipped: Vec<String>,
    /// Where the writing is, as of the last frame.
    area: Option<(Rect, LayerId)>,
}

enum Step {
    Save,
    Skip,
    More,
    Close,
}

pub struct Enrollment {
    pub handwriting: Handwriting,
    session: Option<Session>,
}

impl Enrollment {
    pub fn new(handwriting: Handwriting) -> Self {
        Self {
            handwriting,
            session: None,
        }
    }

    pub fn open(
        &mut self,
        ctx: &egui::Context,
        recognition: &mut Recognition,
        recognizer: &RecognizerSettings,
    ) {
        self.session = Some(Session {
            prompt: self.ask(ctx, recognition, recognizer, &[], 1),
            progress: None,
            rounds: 1,
            strokes: Vec::new(),
            contact: None,
            skipped: Vec::new(),
            area: None,
        });
    }

    /// Where the user writes, the layer of the window and whether a stroke is being drawn.
    pub fn writing_area(&self) -> Option<(Rect, LayerId, bool)> {
        let session = self.session.as_ref()?;
        let (rect, layer) = session.area?;
        Some((rect, layer, session.contact.is_some()))
    }

    fn ask(
        &self,
        ctx: &egui::Context,
        recognition: &mut Recognition,
        recognizer: &RecognizerSettings,
        skipped: &[String],
        rounds: usize,
    ) -> Prompt {
        let known = self
            .handwriting
            .samples
            .iter()
            .map(|s| s.text.clone())
            .chain(skipped.iter().cloned());
        Prompt::Waiting(recognition.ask_for_text(
            ctx,
            recognizer,
            self.handwriting.written(),
            known.collect(),
            WRITINGS_PER_ROUND * rounds,
        ))
    }

    /// Shows the window while there is a session, writing in it with the stylus `samples`.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        recognition: &mut Recognition,
        recognizer: &RecognizerSettings,
        samples: &[StylusSample],
    ) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Prompt::Waiting(receiver) = &session.prompt {
            match receiver.try_recv() {
                Ok(Ok(reply)) => {
                    session.progress = reply.progress.or(session.progress);
                    session.prompt = if reply.text.is_empty() {
                        Prompt::Complete
                    } else {
                        Prompt::Text(reply.text)
                    };
                }
                Ok(Err(error)) => session.prompt = Prompt::Failed(error),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    session.prompt = Prompt::Failed(tr("The recognizer is not running"));
                }
            }
        }
        let (mut open, mut step) = (true, None);
        let saved = self.handwriting.count();
        egui::Window::new(tr("Teach Your Handwriting"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| step = show_session(ui, session, saved, samples));
        match step {
            Some(Step::Save) => self.save(ctx, recognition, recognizer),
            Some(Step::Skip) => self.skip(ctx, recognition, recognizer),
            Some(Step::More) => self.more(ctx, recognition, recognizer),
            Some(Step::Close) => self.session = None,
            None => {}
        }
        if !open {
            self.session = None;
        }
    }

    fn skip(
        &mut self,
        ctx: &egui::Context,
        recognition: &mut Recognition,
        recognizer: &RecognizerSettings,
    ) {
        let Some(Session {
            prompt: Prompt::Text(text),
            skipped,
            rounds,
            ..
        }) = &mut self.session
        else {
            return;
        };
        skipped.push(text.clone());
        let (skipped, rounds) = (skipped.clone(), *rounds);
        let prompt = self.ask(ctx, recognition, recognizer, &skipped, rounds);
        if let Some(session) = self.session.as_mut() {
            (session.prompt, session.strokes) = (prompt, Vec::new());
        }
    }

    /// Asks for every character once more than before.
    fn more(
        &mut self,
        ctx: &egui::Context,
        recognition: &mut Recognition,
        recognizer: &RecognizerSettings,
    ) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        session.rounds += 1;
        let (skipped, rounds) = (session.skipped.clone(), session.rounds);
        let prompt = self.ask(ctx, recognition, recognizer, &skipped, rounds);
        if let Some(session) = self.session.as_mut() {
            session.prompt = prompt;
        }
    }

    fn save(
        &mut self,
        ctx: &egui::Context,
        recognition: &mut Recognition,
        recognizer: &RecognizerSettings,
    ) {
        let Some(Session {
            prompt: Prompt::Text(text),
            strokes,
            skipped,
            rounds,
            ..
        }) = &mut self.session
        else {
            return;
        };
        let strokes = std::mem::take(strokes)
            .iter()
            .map(|stroke| stroke.iter().map(|&[x, y, _]| [x, y]).collect())
            .collect();
        let sample = Sample {
            text: text.clone(),
            strokes,
        };
        let (skipped, rounds) = (skipped.clone(), *rounds);
        self.handwriting.add(sample.clone());
        let prompt = self.ask(ctx, recognition, recognizer, &skipped, rounds);
        if let Some(session) = self.session.as_mut() {
            session.prompt = prompt;
        }
        // Asked first, so that the next text does not wait for the program to learn this one
        recognition.teach_sample(ctx, recognizer, &sample);
    }
}

fn show_session(
    ui: &mut egui::Ui,
    session: &mut Session,
    saved: usize,
    samples: &[StylusSample],
) -> Option<Step> {
    let mut step = None;
    if let Some(progress) = session.progress {
        ui.add(
            egui::ProgressBar::new(progress)
                .desired_width(CANVAS_SIZE.x)
                .show_percentage(),
        );
    }
    match &session.prompt {
        Prompt::Failed(error) => {
            ui.label(error.as_str());
        }
        Prompt::Complete => {
            ui.label(tr(
                "Every letter, capital and digit was written enough times. Thank you!",
            ));
            ui.horizontal(|ui| {
                if ui.button(tr("Keep going")).clicked() {
                    step = Some(Step::More);
                }
            });
        }
        Prompt::Waiting(_) => step = show_writing(ui, session, WAITING_TEXT, false, samples),
        Prompt::Text(text) => {
            let text = text.clone();
            step = show_writing(ui, session, &text, true, samples);
        }
    }
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(format!("{saved} {}", tr("samples saved")));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(tr("Finish")).clicked() {
                step = Some(Step::Close);
            }
        });
    });
    step
}

/// The text to write and the area to write it in, which stays as it is while the next text is
/// chosen, so that the window does not jump.
fn show_writing(
    ui: &mut egui::Ui,
    session: &mut Session,
    text: &str,
    active: bool,
    samples: &[StylusSample],
) -> Option<Step> {
    let mut step = None;
    ui.label(tr("Write this as you would on paper:"));
    ui.label(RichText::new(text).size(PROMPT_SIZE).strong());
    let fed = if active { samples } else { &[] };
    session.area = Some(write_on(
        ui,
        &mut session.strokes,
        &mut session.contact,
        fed,
    ));
    ui.horizontal(|ui| {
        ui.add_enabled_ui(active, |ui| {
            if ui.button(tr("Clear")).clicked() {
                session.strokes.clear();
            }
            if ui.button(tr("Skip this text")).clicked() {
                step = Some(Step::Skip);
            }
            let save = egui::Button::new(tr("Save and continue"));
            if ui.add_enabled(!session.strokes.is_empty(), save).clicked() {
                step = Some(Step::Save);
            }
        });
    });
    step
}

/// A white area to write on, fed like the canvas by the samples of the pen, a finger or the mouse,
/// so that it feels the same. The width of the line follows the pressure. Returns where it is.
fn write_on(
    ui: &mut egui::Ui,
    strokes: &mut Vec<Vec<Point>>,
    contact: &mut Option<u64>,
    samples: &[StylusSample],
) -> (Rect, LayerId) {
    let (response, painter) = ui.allocate_painter(CANVAS_SIZE, Sense::hover());
    let rect = response.rect;
    let on_top = |pos| ui.ctx().layer_id_at(pos) == Some(ui.layer_id());
    // A tap this close to the buttons below presses one of them, and is not writing
    let writable = rect.with_max_y(rect.max.y - ui.style().interaction.interact_radius * 2.0);
    for sample in samples.iter().filter(|s| s.tool != Tool::Eraser) {
        let held = match sample.tool {
            Tool::Mouse => sample.buttons.primary && sample.phase != Phase::Cancel,
            _ => matches!(sample.phase, Phase::Down | Phase::Move),
        };
        let point = [
            sample.pos.x - rect.min.x,
            sample.pos.y - rect.min.y,
            sample.pressure,
        ];
        match *contact {
            None if held && writable.contains(sample.pos) && on_top(sample.pos) => {
                *contact = Some(sample.id);
                strokes.push(vec![point]);
            }
            Some(id) if id == sample.id => match strokes.last_mut() {
                Some(stroke) if held => stroke.push(point),
                _ => *contact = None,
            },
            _ => {}
        }
    }
    painter.rect_filled(rect, 6.0, Color32::WHITE);
    painter.rect_stroke(
        rect,
        6.0,
        ui.visuals().widgets.noninteractive.bg_stroke,
        egui::StrokeKind::Inside,
    );
    let at = |&[x, y, _]: &Point| rect.min + Vec2::new(x, y);
    for stroke in strokes.iter() {
        let smooth = smoothed(stroke);
        for pair in smooth.windows(2) {
            let width = PEN_WIDTH * (PRESSURE_BASE + pair[1][2]);
            let line = egui::Stroke::new(width, Color32::BLACK);
            painter.line_segment([at(&pair[0]), at(&pair[1])], line);
        }
        for point in &smooth {
            let radius = PEN_WIDTH * (PRESSURE_BASE + point[2]) / 2.0;
            painter.circle_filled(at(point), radius, Color32::BLACK);
        }
    }
    (rect, ui.layer_id())
}

/// The stroke with its corners cut, as the pen path of the canvas is drawn smooth.
fn smoothed(stroke: &[Point]) -> Vec<Point> {
    let mut points = stroke.to_vec();
    for _ in 0..SMOOTHING_PASSES {
        if points.len() < 3 {
            break;
        }
        let mut cut = vec![points[0]];
        for pair in points.windows(2) {
            let mix =
                |a: Point, b: Point, t: f32| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
            cut.push(mix(pair[0], pair[1], 0.25));
            cut.push(mix(pair[0], pair[1], 0.75));
        }
        cut.push(points[points.len() - 1]);
        points = cut;
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(text: &str) -> Sample {
        Sample {
            text: text.to_owned(),
            strokes: vec![vec![[1.0, 2.0], [3.0, 4.0]]],
        }
    }

    #[test]
    fn merging_keeps_only_samples_not_there_yet() {
        let mut mine = Handwriting {
            samples: vec![sample("chat")],
        };
        let theirs = Handwriting {
            samples: vec![sample("chat"), sample("Zoo 7")],
        };
        let new = mine.merge(theirs);
        assert_eq!(new, vec![sample("Zoo 7")]);
        assert_eq!(mine.count(), 2);
    }

    #[test]
    fn adding_the_same_sample_twice_keeps_one() {
        let mut handwriting = Handwriting::default();
        handwriting.add(sample("chat"));
        handwriting.add(sample("chat"));
        assert_eq!(handwriting.count(), 1);
    }

    #[test]
    fn counts_every_written_character_but_spaces() {
        let handwriting = Handwriting {
            samples: vec![sample("aa b"), sample("a")],
        };
        let written = handwriting.written();
        assert_eq!(
            (written[&'a'], written[&'b'], written.get(&' ')),
            (3, 1, None)
        );
    }

    #[test]
    fn survives_the_trip_through_a_file() {
        let handwriting = Handwriting {
            samples: vec![sample("é")],
        };
        let json = serde_json::to_string(&handwriting).unwrap();
        let back: Handwriting = serde_json::from_str(&json).unwrap();
        assert_eq!(back.samples, handwriting.samples);
    }

    #[test]
    fn smoothing_keeps_the_ends_and_adds_points() {
        let stroke = [[0.0, 0.0, 0.5], [10.0, 0.0, 0.5], [10.0, 10.0, 0.5]];
        let smooth = smoothed(&stroke);
        assert_eq!(smooth.first(), stroke.first());
        assert_eq!(smooth.last(), stroke.last());
        assert!(smooth.len() > stroke.len());
    }
}
