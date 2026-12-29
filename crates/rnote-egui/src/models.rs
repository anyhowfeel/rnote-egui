//! Recognition models downloaded on request from their authors' GitHub releases.
//!
//! Each model lives in its own folder under `<app data>/models`. A separately configured
//! recognizer receives that folder in the `RNOTE_MODELS` environment variable.

use anyhow::{Context as _, bail, ensure};
use eframe::egui;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const APP_ID: &str = "com.github.flxzt.rnote";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelId {
    /// Handwriting to text, trained on BRUSH.
    Text,
    /// Handwriting to LaTeX, InkTeX v4.
    Formula,
}

enum Asset {
    File {
        name: &'static str,
        sha256: &'static str,
    },
    /// A zip whose files are all put in the model's folder, ignoring the folders inside it.
    Zip {
        name: &'static str,
        sha256: &'static str,
    },
}

struct Spec {
    folder: &'static str,
    base_url: &'static str,
    asset: &'static [Asset],
    /// Files that tell the model is installed.
    files: &'static [&'static str],
    credit: &'static str,
}

const TEXT: Spec = Spec {
    folder: "rnote-handwriting-v1",
    base_url: "https://github.com/anyhowfeel/rnote-handwriting-model/releases/download/v1/",
    asset: &[
        Asset::File {
            name: "inference.onnx",
            sha256: "d5e7207ce680acf08f5feddf41a7c81fd72631bdcd7fb56185f73e208466ae03",
        },
        Asset::File {
            name: "inference.yml",
            sha256: "aeac4b42a0378b30abb4686766257d854f57bf809c1700f392cd4d52fa9c9ea2",
        },
    ],
    files: &["inference.onnx", "inference.yml"],
    credit: "Trained on the BRUSH dataset by Atsunobu Kotani, Stefanie Tellex and James Tompkin \
             (ECCV 2020), with the permission of its authors, from PaddleOCR PP-OCRv6. Apache-2.0.",
};

const FORMULA: Spec = Spec {
    folder: "inktex-v4",
    base_url: "https://github.com/Wosca/inktex/releases/download/v0.7.0-inktex-v4/",
    asset: &[Asset::Zip {
        name: "inktex-v4-onnx-int8.zip",
        sha256: "19c179a50f94a5a4a15732f1e12e5197a3c691de5fb846ad39c2d3d46f4c3fdd",
    }],
    files: &[
        "manifest.json",
        "encoder_int8.onnx",
        "decoder_step_int8.onnx",
    ],
    credit: "InkTeX v4 by Wosca, an on-device handwritten math recognizer (206 MB). \
             For non-commercial use only: CC BY-NC-SA 4.0.",
};

impl ModelId {
    fn spec(self) -> &'static Spec {
        match self {
            Self::Text => &TEXT,
            Self::Formula => &FORMULA,
        }
    }

    pub fn credit(self) -> &'static str {
        self.spec().credit
    }

    /// Whether Rnote can run the model itself, without a recognizer program.
    pub fn built_in(self) -> bool {
        true
    }

    /// The argument Rnote starts itself with to run the model, as a recognizer program.
    pub fn serve_argument(self) -> &'static str {
        match self {
            Self::Text => crate::handwriting::ARGUMENT,
            Self::Formula => crate::inktex::ARGUMENT,
        }
    }

    pub fn folder(self) -> Option<PathBuf> {
        Some(root()?.join(self.spec().folder))
    }

    pub fn installed(self) -> bool {
        self.folder()
            .is_some_and(|dir| self.spec().files.iter().all(|f| dir.join(f).is_file()))
    }

    pub fn status(self) -> Status {
        STATUS.lock().map_or(Status::Idle, |s| {
            s.get(&self).cloned().unwrap_or(if self.installed() {
                Status::Installed
            } else {
                Status::Idle
            })
        })
    }
}

/// The folder holding every model, which recognizer programs are told about.
pub fn root() -> Option<PathBuf> {
    Some(eframe::storage_dir(APP_ID)?.join("models"))
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Idle,
    Downloading,
    Installed,
    Failed(String),
}

static STATUS: LazyLock<Mutex<HashMap<ModelId, Status>>> = LazyLock::new(Mutex::default);

fn set(id: ModelId, status: Status) {
    if let Ok(mut all) = STATUS.lock() {
        all.insert(id, status);
    }
}

/// Held while a model is being written, so that two downloads never write the same files.
static INSTALLING: Mutex<()> = Mutex::new(());

/// Downloads the model in the background, replacing any installed one.
pub fn download(id: ModelId, ctx: &egui::Context) {
    if id.status() == Status::Downloading {
        return;
    }
    set(id, Status::Downloading);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _installing = INSTALLING.lock();
        run(id);
        ctx.request_repaint();
    });
}

/// Downloads the model if it is missing and reports a failure to the recognition request.
pub fn fetch_if_missing(id: ModelId) -> anyhow::Result<()> {
    let _installing = INSTALLING.lock();
    if !id.installed() {
        run(id);
    }
    match id.status() {
        Status::Installed => Ok(()),
        Status::Failed(error) => bail!("installing the recognition model failed: {error}"),
        Status::Downloading => bail!("the recognition model is still downloading"),
        Status::Idle => bail!("the recognition model is not installed"),
    }
}

fn run(id: ModelId) {
    set(id, Status::Downloading);
    let status = match install(id) {
        Ok(()) => Status::Installed,
        Err(e) => {
            tracing::warn!("downloading a recognition model failed: {e:#}");
            Status::Failed(format!("{e:#}"))
        }
    };
    set(id, status);
}

fn install(id: ModelId) -> anyhow::Result<()> {
    let spec = id.spec();
    let dir = id.folder().context("no folder for application data")?;
    std::fs::create_dir_all(&dir)?;
    for asset in spec.asset {
        match asset {
            Asset::File { name, sha256 } => {
                let file = fetch(&format!("{}{name}", spec.base_url), sha256, &dir)?;
                file.persist(dir.join(name))?;
            }
            Asset::Zip { name, sha256 } => {
                let file = fetch(&format!("{}{name}", spec.base_url), sha256, &dir)?;
                unzip(file.path(), &dir, spec.files)?;
            }
        }
    }
    Ok(())
}

/// Downloads `url` into a temporary file in `dir`, unless its SHA-256 differs from `sha256`.
fn fetch(url: &str, sha256: &str, dir: &Path) -> anyhow::Result<tempfile::NamedTempFile> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_recv_body(Some(Duration::from_secs(20 * 60)))
            .build(),
    );
    let response = agent
        .get(url)
        .call()
        .with_context(|| format!("downloading {url}"))?;
    let mut body = response.into_body().into_reader();
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    let mut hash = Sha256::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let read = body.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        hash.update(&chunk[..read]);
        file.write_all(&chunk[..read])?;
    }
    let found = hash
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    ensure!(
        found == sha256,
        "the download of {url} is corrupt or changed"
    );
    Ok(file)
}

/// Extracts only `wanted`, by file name, so that nothing in the archive can write elsewhere.
fn unzip(zip: &Path, dir: &Path, wanted: &[&str]) -> anyhow::Result<()> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip)?)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        // Some archives separate folders with backslashes.
        let name = entry
            .name()?
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or_default()
            .to_owned();
        if wanted.contains(&name.as_str()) {
            // Renamed into place once whole, so that an interrupted extraction installs nothing.
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            io::copy(&mut entry, &mut file)?;
            file.persist(dir.join(&name))?;
        }
    }
    if let Some(missing) = wanted.iter().find(|f| !dir.join(f).is_file()) {
        bail!("{missing} is missing from the archive");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unzip_keeps_only_wanted_files_flat() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("a.zip");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        for name in [r"bundle\wanted.onnx", "../evil.txt"] {
            writer.start_file(name, options).unwrap();
            writer.write_all(b"data").unwrap();
        }
        writer.finish().unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        unzip(&zip_path, &out, &["wanted.onnx"]).unwrap();
        assert!(out.join("wanted.onnx").is_file());
        assert!(!dir.path().join("evil.txt").exists());
        assert!(unzip(&zip_path, &out, &["absent.onnx"]).is_err());
    }
}
