//! Handwriting which the user wrote for texts they were asked for, to teach a recognizer their
//! hand. It is kept with the settings and can be exported to another machine.

use crate::document::Document;
use crate::input::StylusSample;
use crate::panels::settings::RecognizerSettings;
use crate::recognition::{Answer, Recognition, Sample};
use crate::widgets::i18n::tr;
use eframe::egui::{self, Align2, LayerId, Rect, RichText, Vec2};
use rnote_engine::document::background::PatternStyle;
use rnote_engine::engine::EngineConfigShared;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver};

/// The writing area grows with the window, between these sizes.
const MIN_CANVAS: Vec2 = Vec2::new(600.0, 220.0);
const MAX_CANVAS: Vec2 = Vec2::new(1200.0, 380.0);
const PROMPT_SIZE: f32 = 32.0;
/// How often each character is written in a round of asking.
const WRITINGS_PER_ROUND: usize = 3;
/// Shown in place of a text while the next one is being chosen, so that the window keeps its size.
const WAITING_TEXT: &str = "…";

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
    /// Where the user writes: a document of its own, so that the pen feels as on the canvas, with
    /// the brushes the user chose, and scribbling erases.
    writing: Document,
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
        config: &EngineConfigShared,
    ) {
        self.session = Some(Session {
            prompt: self.ask(ctx, recognition, recognizer, &[], 1),
            progress: None,
            rounds: 1,
            writing: writing_document(ctx, config),
            skipped: Vec::new(),
            area: None,
        });
    }

    /// Where the user writes, the layer of the window and whether a stroke is being drawn.
    pub fn writing_area(&self) -> Option<(Rect, LayerId, bool)> {
        let session = self.session.as_ref()?;
        let (rect, layer) = session.area?;
        Some((rect, layer, session.writing.is_drawing()))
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
        pen_recently_active: bool,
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
        let size = canvas_size(ctx);
        egui::Window::new(tr("Teach Your Handwriting"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                step = show_session(ui, session, saved, samples, pen_recently_active, size);
            });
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
            session.prompt = prompt;
            clear_writing(&mut session.writing);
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
            writing,
            skipped,
            rounds,
            ..
        }) = &mut self.session
        else {
            return;
        };
        let Some(ink) = written_ink(writing) else {
            return;
        };
        let sample = Sample::from_ink(text, &ink);
        clear_writing(writing);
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
    pen_recently_active: bool,
    size: Vec2,
) -> Option<Step> {
    let mut step = None;
    // Always there, so that the window does not grow when the first answer comes.
    ui.add(
        egui::ProgressBar::new(session.progress.unwrap_or(0.0))
            .desired_width(size.x)
            .show_percentage(),
    );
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
        Prompt::Waiting(_) => {
            step = show_writing(
                ui,
                session,
                WAITING_TEXT,
                false,
                (samples, pen_recently_active, size),
            );
        }
        Prompt::Text(text) => {
            let text = text.clone();
            step = show_writing(
                ui,
                session,
                &text,
                true,
                (samples, pen_recently_active, size),
            );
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
    (samples, pen_recently_active, size): (&[StylusSample], bool, Vec2),
) -> Option<Step> {
    let mut step = None;
    ui.horizontal(|ui| {
        ui.label(tr("Write this as you would on paper:"));
        if !active {
            // The first text takes a moment: the model is loaded.
            ui.spinner();
        }
    });
    ui.label(RichText::new(text).size(PROMPT_SIZE).strong());
    let fed = if active { samples } else { &[] };
    let response = ui
        .allocate_ui(size, |ui| {
            session.writing.show(ui, fed, pen_recently_active)
        })
        .inner;
    ui.painter().rect_stroke(
        response.rect,
        0.0,
        ui.visuals().widgets.noninteractive.bg_stroke,
        egui::StrokeKind::Inside,
    );
    // One blue line across the middle, as a guide to write on, which stays where it is.
    let y = response.rect.center().y;
    ui.painter().hline(
        response.rect.x_range(),
        y,
        egui::Stroke::new(
            2.0,
            egui::Color32::from_rgba_unmultiplied(70, 130, 230, 150),
        ),
    );
    session.area = Some((response.rect, ui.layer_id()));
    ui.horizontal(|ui| {
        ui.add_enabled_ui(active, |ui| {
            if ui.button(tr("Clear")).clicked() {
                clear_writing(&mut session.writing);
            }
            if ui.button(tr("Skip this text")).clicked() {
                step = Some(Step::Skip);
            }
            let save = egui::Button::new(tr("Save and continue"));
            if ui
                .add_enabled(has_writing(&session.writing), save)
                .clicked()
            {
                step = Some(Step::Save);
            }
        });
    });
    step
}

/// The size of the writing area, which follows the window.
fn canvas_size(ctx: &egui::Context) -> Vec2 {
    let window = ctx.content_rect().size();
    Vec2::new(
        (window.x * 0.6).clamp(MIN_CANVAS.x, MAX_CANVAS.x),
        (window.y * 0.3).clamp(MIN_CANVAS.y, MAX_CANVAS.y),
    )
}

/// A plain white page to write on, with the pens of the user's `config`, but a copy of it: the
/// settings of the pens stay as they are, and scribbling erases here whatever they say.
fn writing_document(ctx: &egui::Context, config: &EngineConfigShared) -> Document {
    let config = EngineConfigShared::from(config.read().clone());
    config
        .write()
        .pens_config
        .brush_config
        .set_scribbles_to_erase(true);
    let mut document = Document::new(ctx, &config);
    document.lock_navigation();
    if let Some(engine) = document.engine_mut() {
        engine.apply(|engine| {
            let page = &mut engine.document.config;
            page.background.color = rnote_compose::Color::WHITE;
            // The guide line is drawn over the page, where it stays whatever happens to the page.
            page.background.pattern = PatternStyle::None;
            page.format.show_borders = false;
            page.format.show_origin_indicator = false;
            engine.background_rendering_regenerate()
        });
        engine.unsaved_changes = false;
    }
    document
}

fn has_writing(document: &Document) -> bool {
    document.engine().is_some_and(|e| e.engine().has_ink())
}

/// What was written, if anything.
fn written_ink(document: &mut Document) -> Option<rnote_engine::engine::ink::Ink> {
    let engine = document.engine_mut()?;
    engine.engine().written_ink()
}

fn clear_writing(document: &mut Document) {
    if let Some(engine) = document.engine_mut() {
        engine.apply(|engine| engine.clear());
        engine.unsaved_changes = false;
    }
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
}
