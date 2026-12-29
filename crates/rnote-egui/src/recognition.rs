//! Converting handwriting to text or LaTeX with external recognizer programs.
//!
//! A recognizer runs as its own process, so that a crashing model or driver cannot take the
//! documents with it. It reads one request per line on its standard input,
//! `{"strokes":[[[x,y],..],..]}`, and answers each with one line on its standard output, either
//! `{"latex":".."}`, `{"text":".."}` or `{"error":".."}`. Other output lines are ignored.
//! A request names the languages to expect, as in `"languages":["fr","nl"]`, unless any will do.
//!
//! Once the user accepts the text for some handwriting, a text recognizer is sent both again, as
//! `{"strokes":..,"correct":".."}`, so that it can learn the hand. It answers like to any request.
//!
//! To have the user write texts for the program to learn from, `{"written":{"a":3,..},"known":[..]}`
//! asks which text to ask for next, given how often each character was written and the texts not to
//! ask for again, as `{"text":"..","progress":0.4}`. A `"target"` sets how often each character is to be
//! written. The text is empty once enough was written.
//!
//! Without a program, Rnote runs [`crate::inktex`] in its place.

use crate::document::DocumentId;
use crate::models::{self, ModelId, Status};
use crate::panels::settings::{Device, Language, RecognizerSettings};
use crate::widgets::i18n::tr;
use crate::widgets::icons;
use anyhow::{Context as _, bail};
use eframe::egui::{self, Align2, Pos2, SizeHint, TextureHandle, TextureOptions, Ui};
use rnote_compose::Color;
use rnote_engine::engine::formula::SelectedFormula;
use rnote_engine::engine::ink::Ink;
use rnote_engine::typeset;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{LazyLock, Mutex};

const PREVIEW_FONT_SIZE: f64 = 28.0;
const DIALOG_WIDTH: f32 = 420.0;

/// Pen strokes, in pixels from the corner of the area they were written in, and the text they
/// were written for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub text: String,
    pub strokes: Vec<Vec<[f32; 2]>>,
}

impl Sample {
    pub fn from_ink(text: &str, ink: &Ink) -> Self {
        let strokes = ink
            .strokes
            .iter()
            .map(|stroke| stroke.iter().map(|p| [p.x as f32, p.y as f32]).collect())
            .collect();
        Self {
            text: text.to_owned(),
            strokes,
        }
    }
}

#[derive(Default, Serialize)]
struct Request {
    strokes: Vec<Vec<[f64; 2]>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    correct: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    languages: Vec<Language>,
    #[serde(skip_serializing_if = "Option::is_none")]
    written: Option<HashMap<char, usize>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    known: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<usize>,
}

impl Request {
    fn new(ink: &Ink, languages: &[Language], correct: Option<String>) -> Self {
        let strokes = ink
            .strokes
            .iter()
            .map(|stroke| stroke.iter().map(|p| [p.x, p.y]).collect())
            .collect();
        Self {
            strokes,
            correct,
            languages: languages.to_vec(),
            ..Self::default()
        }
    }
}

#[derive(Deserialize)]
struct Response {
    #[serde(alias = "latex")]
    text: Option<String>,
    error: Option<String>,
    progress: Option<f32>,
}

/// What a recognizer answered. `progress` is how far a user is in teaching it their hand, from 0 to 1.
pub struct Reply {
    pub text: String,
    pub progress: Option<f32>,
}

struct RecognizerProcess {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl RecognizerProcess {
    fn start(program: &Path, device: Device, model: ModelId) -> anyhow::Result<Self> {
        let mut command = if program.as_os_str().is_empty() {
            let mut command = Command::new(std::env::current_exe()?);
            command.arg(model.serve_argument());
            command
        } else {
            Command::new(program)
        };
        command.stdin(Stdio::piped()).stdout(Stdio::piped());
        command.env("RNOTE_DEVICE", device.name());
        if let Some(models) = crate::models::root() {
            command.env("RNOTE_MODELS", models);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command
            .spawn()
            .with_context(|| format!("starting the recognizer {}", program.display()))?;
        let input = child.stdin.take().context("no input pipe")?;
        let output = BufReader::new(child.stdout.take().context("no output pipe")?);
        Ok(Self {
            child,
            input,
            output,
        })
    }

    fn recognize(&mut self, request: &str) -> anyhow::Result<Response> {
        writeln!(self.input, "{request}")?;
        self.input.flush()?;
        let mut line = String::new();
        loop {
            line.clear();
            if self.output.read_line(&mut line)? == 0 {
                bail!("the recognizer stopped unexpectedly");
            }
            if let Ok(response) = serde_json::from_str(&line) {
                return Ok(response);
            }
        }
    }
}

impl Drop for RecognizerProcess {
    fn drop(&mut self) {
        if let Err(e) = self.child.kill().and_then(|()| self.child.wait().map(drop)) {
            tracing::warn!("stopping the recognizer failed: {e}");
        }
    }
}

pub type Answer = Result<Reply, String>;

struct Job {
    program: PathBuf,
    device: Device,
    model: ModelId,
    request: Request,
    answer: Sender<Answer>,
}

/// Keeps the recognizer processes running between requests, as loading their models takes a while.
fn serve(jobs: Receiver<Job>, ctx: egui::Context) {
    let mut processes: HashMap<(PathBuf, Device), RecognizerProcess> = HashMap::new();
    for job in jobs {
        let key = (job.program.clone(), job.device);
        let response = processes
            .remove(&key)
            .map_or_else(
                || {
                    models::fetch_if_missing(job.model)?;
                    RecognizerProcess::start(&job.program, job.device, job.model)
                },
                Ok,
            )
            .and_then(|mut running| {
                let response = running.recognize(&serde_json::to_string(&job.request)?)?;
                processes.insert(key.clone(), running);
                Ok(response)
            });
        let answer = match response {
            Ok(Response {
                error: Some(error), ..
            }) => Err(error),
            Ok(Response {
                text: Some(text),
                progress,
                ..
            }) => Ok(Reply { text, progress }),
            Ok(_) => Err("the recognizer sent an empty answer".to_owned()),
            Err(e) => Err(format!("{e:#}")),
        };
        // The dialog waiting for the answer may have been closed meanwhile.
        let _ = job.answer.send(answer);
        ctx.request_repaint();
    }
}

/// What accepted source replaces.
#[derive(Clone)]
pub enum Source {
    /// Handwriting which becomes a formula.
    Math(Ink),
    /// Handwriting which becomes typed text.
    Writing(Ink),
    /// An existing formula which is being edited.
    Formula(SelectedFormula),
    /// A formula which is typed from scratch.
    NewFormula,
}

impl Source {
    fn is_latex(&self) -> bool {
        !matches!(self, Self::Writing(_))
    }

    /// The model its recognizer needs.
    fn model(&self) -> ModelId {
        if self.is_latex() {
            ModelId::Formula
        } else {
            ModelId::Text
        }
    }

    fn title(&self) -> String {
        if self.is_latex() {
            tr("Formula")
        } else {
            tr("Text")
        }
    }

    fn accept_label(&self) -> String {
        match self {
            Self::Math(_) | Self::Writing(_) => tr("Replace Handwriting"),
            Self::Formula(_) => tr("Update Formula"),
            Self::NewFormula => tr("Insert Formula"),
        }
    }
}

/// Recognizers write the brackets of a matrix as plain characters, which do not grow with it.
fn stretch_brackets(mut latex: String) -> String {
    for (open, close, environment) in [
        ("[", "]", "bmatrix"),
        ("(", ")", "pmatrix"),
        (r"\{", r"\}", "Bmatrix"),
        ("|", "|", "vmatrix"),
    ] {
        let before = format!(r"{open}\begin{{matrix}}");
        let after = format!(r"\end{{matrix}}{close}");
        // Left alone if the two sides do not pair up, which would break the formula.
        if latex.matches(&before).count() == latex.matches(&after).count() {
            latex = latex
                .replace(&before, &format!(r"\begin{{{environment}}}"))
                .replace(&after, &format!(r"\end{{{environment}}}"));
        }
    }
    latex
}

enum State {
    Waiting(Receiver<Answer>),
    Recognized(Draft),
    Failed(String),
}

/// The recognized text or LaTeX while the user edits it.
struct Draft {
    text: String,
    preview: Option<Preview>,
}

/// The typeset form of one version of the LaTeX.
struct Preview {
    latex: String,
    image: Result<TextureHandle, String>,
}

impl Preview {
    fn new(ctx: &egui::Context, latex: &str, color: egui::Color32) -> Self {
        let [r, g, b, a] = color.to_normalized_gamma_f32().map(f64::from);
        let image = typeset::latex_to_svg(latex, PREVIEW_FONT_SIZE, Color::new(r, g, b, a))
            .map_err(|e| format!("{e:#}"))
            .and_then(|svg| {
                let scale = SizeHint::Scale(ctx.pixels_per_point().into());
                icons::rasterize(svg.as_bytes(), scale, false)
            })
            .map(|image| ctx.load_texture("formula-preview", image, TextureOptions::LINEAR));
        Self {
            latex: latex.to_owned(),
            image,
        }
    }
}

impl Draft {
    fn new(text: String) -> Self {
        Self {
            text,
            preview: None,
        }
    }

    /// Shows the typeset formula, if it is one. Returns whether it can be typeset.
    fn show_preview(&mut self, ui: &mut Ui) -> bool {
        if self.preview.as_ref().is_none_or(|p| p.latex != self.text) {
            let color = ui.visuals().text_color();
            self.preview = Some(Preview::new(ui.ctx(), &self.text, color));
        }
        let valid = match self.preview.as_ref().map(|preview| &preview.image) {
            Some(Ok(texture)) => {
                let size = texture.resolution_vec2() / ui.ctx().pixels_per_point();
                ui.add(egui::Image::new((texture.id(), size)).max_width(DIALOG_WIDTH));
                true
            }
            Some(Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                false
            }
            None => false,
        };
        ui.separator();
        valid
    }

    /// Shows the editable source, below its preview for formulas. Returns whether the user accepts
    /// it.
    fn show(&mut self, ui: &mut Ui, source: &Source) -> bool {
        let latex = source.is_latex();
        let valid =
            if latex { self.show_preview(ui) } else { true } && !self.text.trim().is_empty();
        let mut edit = egui::TextEdit::multiline(&mut self.text).desired_width(DIALOG_WIDTH);
        if latex {
            edit = edit.code_editor();
        }
        let edit = ui.add(edit);
        if matches!(source, Source::NewFormula) && self.text.is_empty() {
            edit.request_focus();
        }
        ui.horizontal(|ui| {
            let accepted = ui
                .add_enabled(valid, egui::Button::new(source.accept_label()))
                .clicked();
            if ui.button(tr("Copy")).clicked() {
                ui.ctx().copy_text(self.text.clone());
            }
            accepted
        })
        .inner
    }
}

struct Conversion {
    document: DocumentId,
    source: Source,
    state: State,
}

/// Text or LaTeX the user accepted, to be inserted into a document.
pub struct Insertion {
    pub document: DocumentId,
    pub source: Source,
    pub text: String,
}

#[derive(Default)]
pub struct Recognition {
    jobs: Option<Sender<Job>>,
    current: Option<Conversion>,
}

impl Recognition {
    /// Lets the program read the handwriting.
    pub fn start(
        &mut self,
        ctx: &egui::Context,
        recognizer: &RecognizerSettings,
        document: DocumentId,
        source: Source,
    ) {
        let (Source::Math(ink) | Source::Writing(ink)) = &source else {
            return;
        };
        let request = Request::new(ink, &recognizer.languages, None);
        let answer = self.send(ctx, recognizer, source.model(), request);
        self.current = Some(Conversion {
            document,
            source,
            state: State::Waiting(answer),
        });
    }

    /// Tells the program which text the handwriting turned out to be.
    pub fn teach(
        &mut self,
        ctx: &egui::Context,
        recognizer: &RecognizerSettings,
        ink: &Ink,
        text: &str,
    ) {
        // Nothing waits for the answer
        let request = Request::new(ink, &recognizer.languages, Some(text.to_owned()));
        drop(self.send(ctx, recognizer, ModelId::Text, request));
    }

    /// Which text to have written next, to teach the program the hand.
    pub fn ask_for_text(
        &mut self,
        ctx: &egui::Context,
        recognizer: &RecognizerSettings,
        written: HashMap<char, usize>,
        known: Vec<String>,
        target: usize,
    ) -> Receiver<Answer> {
        let request = Request {
            languages: recognizer.languages.clone(),
            written: Some(written),
            known,
            target: Some(target),
            ..Request::default()
        };
        self.send(ctx, recognizer, ModelId::Text, request)
    }

    /// Teaches the program handwriting which was written for a known text.
    pub fn teach_sample(
        &mut self,
        ctx: &egui::Context,
        recognizer: &RecognizerSettings,
        sample: &Sample,
    ) {
        let strokes = sample
            .strokes
            .iter()
            .map(|stroke| {
                stroke
                    .iter()
                    .map(|p| [f64::from(p[0]), f64::from(p[1])])
                    .collect()
            })
            .collect();
        let request = Request {
            strokes,
            correct: Some(sample.text.clone()),
            languages: recognizer.languages.clone(),
            ..Request::default()
        };
        drop(self.send(ctx, recognizer, ModelId::Text, request));
    }

    fn send(
        &mut self,
        ctx: &egui::Context,
        recognizer: &RecognizerSettings,
        model: ModelId,
        request: Request,
    ) -> Receiver<Answer> {
        let jobs = self.jobs.get_or_insert_with(|| {
            let (sender, receiver) = mpsc::channel();
            let ctx = ctx.clone();
            std::thread::spawn(move || serve(receiver, ctx));
            sender
        });
        let (sender, receiver) = mpsc::channel();
        let job = Job {
            program: recognizer.program.clone(),
            device: recognizer.device,
            model,
            request,
            answer: sender,
        };
        if jobs.send(job).is_err() {
            tracing::error!("the recognizer thread is gone");
        }
        receiver
    }

    /// Opens the LaTeX of an existing formula, which needs no recognizer.
    pub fn edit(&mut self, document: DocumentId, formula: SelectedFormula) {
        let draft = Draft::new(formula.latex.clone());
        self.current = Some(Conversion {
            document,
            source: Source::Formula(formula),
            state: State::Recognized(draft),
        });
    }

    /// Opens an empty editor for LaTeX, which needs no recognizer either.
    pub fn create(&mut self, document: DocumentId) {
        self.current = Some(Conversion {
            document,
            source: Source::NewFormula,
            state: State::Recognized(Draft::new(String::new())),
        });
    }

    pub fn is_open(&self) -> bool {
        self.current.is_some()
    }

    pub fn close(&mut self) {
        self.current = None;
    }

    /// Shows the running conversion. Returns the source while the user asks to insert it, and
    /// stays open until [closed](Self::close), so that rejected LaTeX can be corrected.
    pub fn show(&mut self, ctx: &egui::Context, below: Option<Pos2>) -> Option<Insertion> {
        let conversion = self.current.as_mut()?;
        if let State::Waiting(receiver) = &conversion.state {
            match receiver.try_recv() {
                Ok(Ok(reply)) => {
                    let text = if conversion.source.is_latex() {
                        stretch_brackets(reply.text)
                    } else {
                        reply.text
                    };
                    conversion.state = State::Recognized(Draft::new(text));
                }
                Ok(Err(error)) => conversion.state = State::Failed(error),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    conversion.state = State::Failed(tr("The recognizer is not running"));
                }
            }
        }
        let mut open = true;
        let mut insert = false;
        let window = egui::Window::new(conversion.source.title())
            .id(egui::Id::unique("recognition"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false);
        match below {
            Some(position) => window.pivot(Align2::CENTER_TOP).fixed_pos(position),
            None => window.anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO),
        }
        .show(ctx, |ui| match &mut conversion.state {
            State::Waiting(_) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(match conversion.source.model().status() {
                        Status::Downloading => tr("Downloading the model…"),
                        _ => tr("Recognizing…"),
                    });
                });
            }
            State::Recognized(draft) => insert = draft.show(ui, &conversion.source),
            State::Failed(error) => {
                ui.label(error.as_str());
            }
        });
        let insertion = match &conversion.state {
            State::Recognized(draft) if insert => Some(Insertion {
                document: conversion.document,
                source: conversion.source.clone(),
                text: draft.text.clone(),
            }),
            _ => None,
        };
        if !open {
            self.close();
        }
        insertion
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brackets_around_a_matrix_stretch() {
        assert_eq!(
            stretch_brackets(r"x=[\begin{matrix}1\end{matrix}]".to_owned()),
            r"x=\begin{bmatrix}1\end{bmatrix}"
        );
        let unpaired = r"[\begin{matrix}1\end{matrix})";
        assert_eq!(stretch_brackets(unpaired.to_owned()), unpaired);
    }

    #[test]
    fn requests_and_responses_have_the_documented_form() {
        let request = Request {
            strokes: vec![vec![[1.0, 2.0]]],
            correct: None,
            languages: vec![Language::French, Language::Dutch],
            ..Request::default()
        };
        assert_eq!(
            serde_json::to_string(&request).unwrap(),
            r#"{"strokes":[[[1.0,2.0]]],"languages":["fr","nl"]}"#
        );
        for (answer, expected) in [
            (r#"{"latex":"x^{2}"}"#, "x^{2}"),
            (r#"{"text":"Salut"}"#, "Salut"),
        ] {
            let response: Response = serde_json::from_str(answer).unwrap();
            assert_eq!(response.text.as_deref(), Some(expected));
        }
        let failure: Response = serde_json::from_str(r#"{"error":"no ink"}"#).unwrap();
        assert_eq!(failure.error.as_deref(), Some("no ink"));
    }
}

/// What each recognizer program can run on, found by asking the program once.
static DEVICES: LazyLock<Mutex<HashMap<PathBuf, Vec<Device>>>> = LazyLock::new(Mutex::default);

/// The devices a recognizer program can use, once it has told, which it is asked for in the
/// background the first time.
pub fn devices(program: &Path, ctx: &egui::Context) -> Option<Vec<Device>> {
    let mut known = DEVICES.lock().ok()?;
    if let Some(devices) = known.get(program) {
        return Some(devices.clone());
    }
    // An empty entry stands for the question being asked, so that it is asked only once.
    known.insert(program.to_owned(), Vec::new());
    let (program, ctx) = (program.to_owned(), ctx.clone());
    std::thread::spawn(move || {
        let names = ask_devices(&program).unwrap_or_else(|e| {
            tracing::warn!("asking {} for its devices failed: {e:#}", program.display());
            Vec::new()
        });
        let mut devices = vec![Device::Auto];
        devices.extend(names.iter().filter_map(|name| Device::from_name(name)));
        if let Ok(mut known) = DEVICES.lock() {
            known.insert(program, devices);
        }
        ctx.request_repaint();
    });
    None
}

fn ask_devices(program: &Path) -> anyhow::Result<Vec<String>> {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.arg("devices").output()?;
    Ok(serde_json::from_slice(&output.stdout)?)
}
