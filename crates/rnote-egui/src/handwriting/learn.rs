//! Learning the hand of the user.
//!
//! The network itself is not trained. What is learned is a bias per character, added to the
//! model's scores before it picks the likeliest character at every step. It is fitted by gradient
//! descent on the CTC loss of the handwriting the user wrote for known texts, so that a writer
//! whose `1` looks like an `I` ends up with the one preferred over the other. The samples and
//! the bias are kept in a file next to the model.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const STEPS: usize = 40;
const LEARNING_RATE: f32 = 0.5;
/// Pulls the biases back to zero, so that a few samples cannot bend the model much.
const DECAY: f32 = 0.15;
/// A bias bends the scores of every step, most of which are the blank, so it stays small.
const MAX_BIAS: f32 = 0.7;
/// The most samples kept; the oldest are forgotten first.
const MAX_SAMPLES: usize = 400;

/// Handwriting for a text, as the app sends it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub text: String,
    pub strokes: Vec<Vec<[f64; 2]>>,
}

/// What is kept of the learning.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hand {
    pub samples: Vec<Sample>,
    /// The bias of each character.
    pub bias: HashMap<String, f32>,
}

impl Hand {
    pub fn load(file: &Path) -> Self {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, file: &Path) -> anyhow::Result<()> {
        let json = serde_json::to_string(self)?;
        // Renamed into place once whole, so that an interrupted save keeps the old one.
        let temporary: PathBuf = file.with_extension("json.part");
        std::fs::write(&temporary, json)?;
        std::fs::rename(&temporary, file)?;
        Ok(())
    }

    /// Keeps a sample, unless it is there already. Returns whether it is new.
    pub fn add(&mut self, sample: Sample) -> bool {
        if self.samples.contains(&sample) {
            return false;
        }
        self.samples.push(sample);
        if self.samples.len() > MAX_SAMPLES {
            self.samples.remove(0);
        }
        true
    }
}

/// The scores of the classes a model could answer with at each step, for one line of text, and
/// the classes of the text it was written for. Class 0 is the blank.
#[derive(Clone)]
pub struct Labelled {
    pub scores: Vec<f32>,
    pub classes: usize,
    pub labels: Vec<usize>,
}

fn log_sum_exp(values: impl Iterator<Item = f32>) -> f32 {
    let values: Vec<f32> = values.collect();
    let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    if !max.is_finite() {
        return f32::NEG_INFINITY;
    }
    max + values.iter().map(|v| (v - max).exp()).sum::<f32>().ln()
}

/// The CTC loss of the labels and its gradient with respect to the bias of every class, or
/// `None` when the labels cannot be read from so few steps.
pub fn loss_and_gradient(line: &Labelled, bias: &[f32]) -> Option<(f32, Vec<f32>)> {
    let k = line.classes;
    let steps = line.scores.len() / k;
    let labels = &line.labels;
    if steps == 0 || labels.is_empty() {
        return None;
    }
    let repeats = labels.windows(2).filter(|w| w[0] == w[1]).count();
    if steps < labels.len() + repeats {
        return None;
    }

    // Log probabilities of every class at every step.
    let mut log_p = vec![0.0f32; steps * k];
    for t in 0..steps {
        let row = &line.scores[t * k..(t + 1) * k];
        let shifted: Vec<f32> = row.iter().zip(bias).map(|(s, b)| s + b).collect();
        let norm = log_sum_exp(shifted.iter().copied());
        for (c, s) in shifted.iter().enumerate() {
            log_p[t * k + c] = s - norm;
        }
    }

    // The labels with a blank before, between and after.
    let extended: Vec<usize> = std::iter::once(0)
        .chain(labels.iter().flat_map(|&l| [l, 0]))
        .collect();
    let s = extended.len();
    let neg = f32::NEG_INFINITY;
    let emit = |t: usize, i: usize| log_p[t * k + extended[i]];
    let skips = |i: usize| i >= 2 && extended[i] != 0 && extended[i] != extended[i - 2];

    let mut alpha = vec![neg; steps * s];
    alpha[0] = emit(0, 0);
    if s > 1 {
        alpha[1] = emit(0, 1);
    }
    for t in 1..steps {
        for i in 0..s {
            let mut incoming = vec![alpha[(t - 1) * s + i]];
            if i >= 1 {
                incoming.push(alpha[(t - 1) * s + i - 1]);
            }
            if skips(i) {
                incoming.push(alpha[(t - 1) * s + i - 2]);
            }
            alpha[t * s + i] = log_sum_exp(incoming.into_iter()) + emit(t, i);
        }
    }
    let total = log_sum_exp(
        [
            alpha[(steps - 1) * s + s - 1],
            alpha[(steps - 1) * s + s - 2],
        ]
        .into_iter(),
    );
    if !total.is_finite() {
        return None;
    }

    let mut beta = vec![neg; steps * s];
    beta[(steps - 1) * s + s - 1] = emit(steps - 1, s - 1);
    beta[(steps - 1) * s + s - 2] = emit(steps - 1, s - 2);
    for t in (0..steps - 1).rev() {
        for i in 0..s {
            let mut incoming = vec![beta[(t + 1) * s + i]];
            if i + 1 < s {
                incoming.push(beta[(t + 1) * s + i + 1]);
            }
            if i + 2 < s && skips(i + 2) {
                incoming.push(beta[(t + 1) * s + i + 2]);
            }
            beta[t * s + i] = log_sum_exp(incoming.into_iter()) + emit(t, i);
        }
    }

    // The gradient with respect to the scores is what the model predicts less what the labels
    // say, which sums over the steps for the bias.
    let mut gradient = vec![0.0f32; k];
    for t in 0..steps {
        for c in 0..k {
            gradient[c] += log_p[t * k + c].exp();
        }
        for i in 0..s {
            let occupancy = alpha[t * s + i] + beta[t * s + i] - emit(t, i) - total;
            gradient[extended[i]] -= occupancy.exp();
        }
    }
    Some((-total, gradient))
}

/// How many samples make the learned bias count in full. With fewer it counts proportionally,
/// so that a handful of samples cannot bend the recognition.
pub const SAMPLES_FOR_FULL_EFFECT: usize = 40;

/// Fits the bias to the lines, continuing from `bias`, and returns the loss it ended on. Only
/// the classes `learnable` says yes to are changed.
pub fn fit(lines: &[Labelled], bias: &mut [f32], learnable: &[bool]) -> f32 {
    let mut loss = 0.0;
    for _ in 0..STEPS {
        let mut gradient = vec![0.0f32; bias.len()];
        let (mut total, mut used) = (0.0, 0);
        for line in lines {
            if let Some((l, g)) = loss_and_gradient(line, bias) {
                total += l;
                used += 1;
                // A bias acts on every step, so what counts is its gradient per step.
                let steps = (line.scores.len() / line.classes) as f32;
                for (sum, g) in gradient.iter_mut().zip(g) {
                    *sum += g / steps;
                }
            }
        }
        if used == 0 {
            return 0.0;
        }
        loss = total / used as f32;
        for ((b, g), learn) in bias.iter_mut().zip(&gradient).zip(learnable) {
            if *learn {
                *b -= LEARNING_RATE * (g / used as f32 + DECAY * *b);
                *b = b.clamp(-MAX_BIAS, MAX_BIAS);
            }
        }
        // The blank is not a character to prefer.
        bias[0] = 0.0;
    }
    loss
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three steps, four classes: blank and 1..=3.
    fn line() -> Labelled {
        Labelled {
            scores: vec![
                0.2, 1.5, 0.1, 0.0, //
                1.0, 0.3, 0.2, 0.1, //
                0.1, 0.2, 1.2, 0.4,
            ],
            classes: 4,
            labels: vec![1, 2],
        }
    }

    #[test]
    fn the_gradient_matches_finite_differences() {
        let line = line();
        let bias = vec![0.0, 0.1, -0.2, 0.3];
        let (_, gradient) = loss_and_gradient(&line, &bias).unwrap();
        for c in 0..4 {
            let (mut up, mut down) = (bias.clone(), bias.clone());
            up[c] += 1e-3;
            down[c] -= 1e-3;
            let numeric = (loss_and_gradient(&line, &up).unwrap().0
                - loss_and_gradient(&line, &down).unwrap().0)
                / 2e-3;
            assert!(
                (numeric - gradient[c]).abs() < 2e-2,
                "class {c}: {numeric} vs {}",
                gradient[c]
            );
        }
    }

    #[test]
    fn fitting_lowers_the_loss() {
        let line = line();
        let mut bias = vec![0.0; 4];
        let before = loss_and_gradient(&line, &bias).unwrap().0;
        let after = fit(std::slice::from_ref(&line), &mut bias, &[true; 4]);
        assert!(after < before, "{after} >= {before}");
        assert_eq!(bias[0], 0.0);
        assert!(bias.iter().all(|b| b.abs() <= MAX_BIAS));
    }

    #[test]
    fn labels_that_do_not_fit_in_the_steps_are_skipped() {
        let mut line = line();
        line.labels = vec![1, 1, 1, 1];
        assert!(loss_and_gradient(&line, &[0.0; 4]).is_none());
    }

    #[test]
    fn a_hand_survives_being_saved() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hand.json");
        let mut hand = Hand::default();
        assert!(hand.add(Sample {
            text: "ab".into(),
            strokes: vec![vec![[0.0, 1.0], [2.0, 3.0]]],
        }));
        hand.bias.insert("a".into(), 0.5);
        hand.save(&file).unwrap();
        let back = Hand::load(&file);
        assert_eq!(back.samples, hand.samples);
        assert_eq!(back.bias["a"], 0.5);
        assert!(Hand::load(&dir.path().join("none.json")).samples.is_empty());
    }
}
