//! The built-in recognizer of handwritten text, which runs a PP-OCR line recognition model on the
//! CPU.
//!
//! Rnote starts itself with [`ARGUMENT`] for it, as an own process like any other recognizer
//! program, see [`crate::recognition`]. The strokes are split into lines, each line is drawn as
//! an image of the height the model was trained on, and the model's CTC output is read back as
//! characters, out of those of the languages the user writes. Handwriting for a known text
//! teaches it the hand of the user, see [`learn`].

mod alphabet;
mod learn;
mod render;
mod teach;

use crate::models::ModelId;
use anyhow::{Context as _, ensure};
use learn::{Hand, Labelled, Sample};
use ort::session::Session;
use ort::value::Tensor;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

pub const ARGUMENT: &str = "--recognize-text";

const THREADS: usize = 4;

/// Answers the requests on the standard input until it is closed.
pub fn serve() -> anyhow::Result<()> {
    let folder = ModelId::Text
        .folder()
        .context("no folder for application data")?;
    let mut recognizer = Recognizer::load(&folder)?;
    for line in std::io::stdin().lock().lines() {
        let answer = match serde_json::from_str::<Request>(&line?) {
            Ok(request) => recognizer
                .answer(request)
                .unwrap_or_else(|e| serde_json::json!({ "error": format!("{e:#}") })),
            Err(e) => serde_json::json!({ "error": format!("{e:#}") }),
        };
        let mut output = std::io::stdout().lock();
        writeln!(output, "{answer}")?;
        output.flush()?;
    }
    Ok(())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Request {
    strokes: Vec<Vec<[f64; 2]>>,
    /// The language codes to expect, any when empty.
    languages: Vec<String>,
    /// The text the strokes were written for, which teaches the hand.
    correct: Option<String>,
    /// Present when the teaching dialog asks which text to write next: how often each character
    /// was written so far.
    written: Option<HashMap<char, usize>>,
    /// The texts not to ask for again.
    known: Vec<String>,
    /// How often each character is to be written.
    target: Option<usize>,
    /// Forgets everything learned of the hand.
    forget: bool,
}

/// The characters the model is read out for, apart from the blank: those of the supported
/// languages, as classes of the model.
struct Universe {
    /// The class of the model for each of them, the first being class 1 here.
    classes: Vec<usize>,
    chars: Vec<char>,
}

struct Recognizer {
    session: Session,
    /// The characters of the model, the output class `i + 1` being `characters[i]`.
    characters: Vec<String>,
    hand_file: PathBuf,
    hand: Hand,
    universe: Option<Universe>,
    /// The bias of the blank and of every character of the universe.
    bias: Vec<f32>,
    /// The scores of the samples of the hand, once computed, in the order of `hand.samples`.
    learned: Vec<Option<Vec<Labelled>>>,
}

impl Recognizer {
    fn load(folder: &Path) -> anyhow::Result<Self> {
        let config = std::fs::read_to_string(folder.join("inference.yml"))?;
        let characters = parse_characters(&config);
        ensure!(
            !characters.is_empty(),
            "inference.yml lists no characters to recognize"
        );
        let environment = ort::init().build()?;
        let session = Session::builder(&environment)?
            .with_intra_threads(THREADS)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .commit_from_file(folder.join("inference.onnx"))?;
        let hand_file = folder.join("hand.json");
        let hand = Hand::load(&hand_file);
        Ok(Self {
            session,
            characters,
            hand_file,
            learned: (0..hand.samples.len()).map(|_| None).collect(),
            hand,
            universe: None,
            bias: Vec::new(),
        })
    }

    fn answer(&mut self, request: Request) -> anyhow::Result<serde_json::Value> {
        if request.forget {
            self.hand = Hand::default();
            self.learned.clear();
            self.bias.fill(0.0);
            let _ = std::fs::remove_file(&self.hand_file);
            return Ok(serde_json::json!({ "text": "" }));
        }
        if let Some(written) = &request.written {
            let (text, progress) = teach::next(
                &request.languages,
                written,
                &request.known,
                request.target.unwrap_or(5),
            );
            return Ok(serde_json::json!({ "text": text, "progress": progress }));
        }
        let text = self.recognize(&request.strokes, &request.languages)?;
        if let Some(correct) = &request.correct {
            // A failure to learn must not lose the answer, nothing waits for it anyway.
            if let Err(e) = self.learn(&request, correct) {
                eprintln!("learning the hand failed: {e:#}");
            }
        }
        Ok(serde_json::json!({ "text": text }))
    }

    fn recognize(
        &mut self,
        strokes: &[Vec<[f64; 2]>],
        languages: &[String],
    ) -> anyhow::Result<String> {
        let lines = render::lines(strokes);
        ensure!(!lines.is_empty(), "no strokes");
        let mut text = Vec::new();
        for line in lines {
            text.push(self.read(&line, languages)?);
        }
        Ok(text.join("\n"))
    }

    /// The scores of the characters of the universe at every step, with the blank first, and how
    /// many classes that makes.
    fn scores(&mut self, line: &render::Line) -> anyhow::Result<(Vec<f32>, usize)> {
        // The model takes three channels, all equal for ink on paper.
        let pixels = line.pixels.repeat(3);
        let outputs = self.session.run(ort::inputs![
            "x" => Tensor::from_array(([1, 3, render::HEIGHT, line.width], pixels))?,
        ])?;
        let (shape, scores) = outputs[0].try_extract_tensor::<f32>()?;
        let classes = *shape.last().context("the model answered without a shape")? as usize;
        ensure!(classes > 1, "the model answered without classes");
        if self.universe.is_none() {
            let universe = build_universe(&self.characters, classes);
            self.bias = std::iter::once(0.0)
                .chain(
                    universe
                        .chars
                        .iter()
                        .map(|c| self.hand.bias.get(&c.to_string()).copied().unwrap_or(0.0)),
                )
                .collect();
            self.universe = Some(universe);
        }
        let universe = self.universe.as_ref().context("no universe")?;
        let width = universe.classes.len() + 1;
        let mut restricted = Vec::with_capacity(scores.len() / classes * width);
        for step in scores.chunks_exact(classes) {
            restricted.push(step[0]);
            restricted.extend(universe.classes.iter().map(|&c| step[c]));
        }
        Ok((restricted, width))
    }

    fn read(&mut self, line: &render::Line, languages: &[String]) -> anyhow::Result<String> {
        let (scores, width) = self.scores(line)?;
        let universe = self.universe.as_ref().context("no universe")?;
        let allowed: HashSet<char> = alphabet::characters(languages)
            .into_iter()
            .chain([' '])
            .collect();
        let permitted: Vec<usize> = universe
            .chars
            .iter()
            .enumerate()
            .filter(|(_, c)| allowed.contains(c))
            .map(|(i, _)| i + 1)
            .collect();
        // What was learned counts in proportion to how much it was learned from.
        let weight =
            (self.hand.samples.len() as f32 / learn::SAMPLES_FOR_FULL_EFFECT as f32).min(1.0);
        let bias: Vec<f32> = self.bias.iter().map(|b| b * weight).collect();
        Ok(decode(&universe.chars, &permitted, &bias, &scores, width))
    }

    /// Learns from handwriting written for a text.
    fn learn(&mut self, request: &Request, correct: &str) -> anyhow::Result<()> {
        let sample = Sample {
            text: correct.to_owned(),
            strokes: request.strokes.clone(),
        };
        if !self.hand.add(sample) {
            return Ok(());
        }
        // The hand forgets its oldest sample when it is full, which the scores follow.
        while self.learned.len() > self.hand.samples.len() {
            self.learned.remove(0);
        }
        while self.learned.len() < self.hand.samples.len() {
            self.learned.push(None);
        }
        for index in 0..self.hand.samples.len() {
            if self.learned[index].is_none() {
                let sample = self.hand.samples[index].clone();
                self.learned[index] = Some(self.labelled(&sample)?);
            }
        }
        let lines: Vec<Labelled> = self.learned.iter().flatten().flatten().cloned().collect();
        let learnable: Vec<bool> = std::iter::once(false)
            .chain(
                self.universe
                    .iter()
                    .flat_map(|u| u.chars.iter().map(|c| c.is_alphanumeric())),
            )
            .collect();
        let loss = learn::fit(&lines, &mut self.bias, &learnable);
        eprintln!(
            "learned the hand from {} samples, loss {loss:.2}",
            lines.len()
        );
        if let Some(universe) = &self.universe {
            self.hand.bias = universe
                .chars
                .iter()
                .zip(&self.bias[1..])
                .filter(|(_, b)| b.abs() > 1e-4)
                .map(|(c, b)| (c.to_string(), *b))
                .collect();
        }
        self.hand.save(&self.hand_file)
    }

    /// The scores of a sample, line by line, with the classes of the text for each.
    fn labelled(&mut self, sample: &Sample) -> anyhow::Result<Vec<Labelled>> {
        let lines = render::lines(&sample.strokes);
        let texts: Vec<&str> = sample.text.lines().collect();
        if lines.len() != texts.len() {
            // Which line is which text cannot be told.
            return Ok(Vec::new());
        }
        let mut labelled = Vec::new();
        for (line, text) in lines.iter().zip(texts) {
            let (scores, classes) = self.scores(line)?;
            let universe = self.universe.as_ref().context("no universe")?;
            let labels: Option<Vec<usize>> = text
                .trim()
                .chars()
                .map(|c| universe.chars.iter().position(|u| *u == c).map(|i| i + 1))
                .collect();
            if let Some(labels) = labels {
                labelled.push(Labelled {
                    scores,
                    classes,
                    labels,
                });
            }
        }
        Ok(labelled)
    }
}

/// The characters of the universe which the model knows, and the space, which it has a class of
/// its own for after the last character.
fn build_universe(characters: &[String], classes: usize) -> Universe {
    let index: HashMap<&str, usize> = characters
        .iter()
        .enumerate()
        .map(|(i, c)| (c.as_str(), i + 1))
        .collect();
    let mut universe = Universe {
        classes: Vec::new(),
        chars: Vec::new(),
    };
    for c in alphabet::universe() {
        if let Some(&class) = index.get(c.to_string().as_str()) {
            universe.classes.push(class);
            universe.chars.push(c);
        }
    }
    if classes > characters.len() + 1 {
        universe.classes.push(characters.len() + 1);
        universe.chars.push(' ');
    }
    universe
}

/// Takes the likeliest permitted class at every step, merging repeats and dropping the blank, as
/// CTC does.
fn decode(
    chars: &[char],
    permitted: &[usize],
    bias: &[f32],
    scores: &[f32],
    width: usize,
) -> String {
    let mut text = String::new();
    let mut previous = 0;
    for step in scores.chunks_exact(width) {
        let mut best = 0;
        let mut best_score = step[0] + bias[0];
        for &class in permitted {
            let score = step[class] + bias[class];
            if score > best_score {
                best = class;
                best_score = score;
            }
        }
        if best != 0 && best != previous {
            text.push(chars[best - 1]);
        }
        previous = best;
    }
    text.trim().to_owned()
}

/// The `character_dict` of an `inference.yml`, a list of one character per line.
fn parse_characters(config: &str) -> Vec<String> {
    let Some(start) = config.find("character_dict:") else {
        return Vec::new();
    };
    config[start..]
        .lines()
        .skip(1)
        .map_while(|line| line.strip_prefix("  - "))
        .map(unquote)
        .collect()
}

/// A YAML scalar of a character: plain, or in single or double quotes.
fn unquote(item: &str) -> String {
    let item = item.trim_end_matches(['\r', '\n']);
    if let Some(inner) = item
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''))
    {
        inner.replace("''", "'")
    } else if let Some(inner) = item
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    {
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    } else {
        item.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn characters_are_read_in_every_yaml_form() {
        let config = "PostProcess:\n  name: CTCLabelDecode\n  character_dict:\n  - '!'\n  - '\"'\n  - ''''\n  - $\n  - \\\n  - 'a'\n  - \u{3000}\nother: 1\n";
        assert_eq!(
            parse_characters(config),
            ["!", "\"", "'", "$", "\\", "a", "\u{3000}"]
        );
    }

    #[test]
    fn the_universe_has_the_known_characters_and_the_space_after_them() {
        let characters: Vec<String> = ["a", "b", "é", "中"].map(str::to_owned).into();
        let universe = build_universe(&characters, characters.len() + 2);
        assert_eq!(universe.chars, ['a', 'b', 'é', ' ']);
        assert_eq!(universe.classes, [1, 2, 3, 5]);
        let without_space = build_universe(&characters, characters.len() + 1);
        assert_eq!(without_space.chars, ['a', 'b', 'é']);
    }

    #[test]
    fn decoding_merges_repeats_and_honors_the_permitted_characters_and_biases() {
        let chars = ['a', 'b', 'c'];
        // Blank, a, b, c at five steps: a a blank b, then b and c nearly equal.
        let scores = [
            0.0, 5.0, 0.0, 0.0, //
            0.0, 5.0, 0.0, 0.0, //
            5.0, 0.0, 0.0, 0.0, //
            0.0, 0.0, 5.0, 0.0, //
            0.0, 0.0, 4.0, 4.5,
        ];
        let none = [0.0; 4];
        assert_eq!(decode(&chars, &[1, 2, 3], &none, &scores, 4), "abc");
        // Without c, the last step reads b again and merges with the one before.
        assert_eq!(decode(&chars, &[1, 2], &none, &scores, 4), "ab");
        // A bias for b takes the last step from c.
        let bias = [0.0, 0.0, 1.0, 0.0];
        assert_eq!(decode(&chars, &[1, 2, 3], &bias, &scores, 4), "ab");
    }

    /// Needs the model downloaded in Settings and `RNOTE_TEST_LINE_PNG` set to an image of
    /// dark text on white paper.
    #[test]
    #[ignore]
    fn reads_an_image_of_text() {
        let folder = ModelId::Text.folder().expect("data folder");
        let mut recognizer = Recognizer::load(&folder).expect("model");
        let path = std::env::var("RNOTE_TEST_LINE_PNG").expect("RNOTE_TEST_LINE_PNG");
        let line = render::from_image(Path::new(&path)).expect("image");
        let text = recognizer.read(&line, &[]).expect("recognition");
        println!("recognized: {text:?}");
        assert!(!text.is_empty());
    }
}
