//! Filesystem logic of the workspace browser: directory listing and file operations.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const DUP_SUFFIX_DELIM: &str = " - ";
const NOTE_EXTENSIONS: &[&str] = &["rnote"];
const FILE_EXTENSIONS: &[&str] = &["pdf", "xopp", "svg", "png", "jpg", "jpeg", "txt"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Folder,
    Note,
    File,
}

impl EntryKind {
    pub fn icon(&self) -> &'static str {
        match self {
            Self::Folder => "workspacelistentryicon-folder-symbolic",
            Self::Note => "application-rnote",
            Self::File => "workspacelistentryicon-document-symbolic",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub path: PathBuf,
    pub name: String,
    pub kind: EntryKind,
}

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

fn classify(path: &Path) -> Option<EntryKind> {
    if path.is_dir() {
        Some(EntryKind::Folder)
    } else if has_extension(path, NOTE_EXTENSIONS) {
        Some(EntryKind::Note)
    } else if has_extension(path, FILE_EXTENSIONS) {
        Some(EntryKind::File)
    } else {
        None
    }
}

fn kind_rank(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::Folder => 0,
        EntryKind::Note => 1,
        EntryKind::File => 2,
    }
}

#[cfg(windows)]
fn has_hidden_attribute(entry: &fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    entry
        .metadata()
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
}

#[cfg(not(windows))]
fn has_hidden_attribute(_entry: &fs::DirEntry) -> bool {
    false
}

fn is_hidden(name: &str, entry: &fs::DirEntry) -> bool {
    name.starts_with('.') || has_hidden_attribute(entry)
}

/// Non-hidden folders, notes and supported files of `dir`, in that order, each sorted
/// human-numerically by name.
pub fn list_dir(dir: &Path) -> io::Result<Vec<DirEntry>> {
    let mut entries = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_hidden(&name, &entry) {
                return None;
            }
            let path = entry.path();
            let kind = classify(&path)?;
            Some(DirEntry { path, name, kind })
        })
        .collect::<Vec<_>>();
    entries.sort_by(|a, b| {
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then_with(|| numeric_sort::cmp(&a.name, &b.name))
    });
    Ok(entries)
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i)
            if i + 1 < name.len()
                && name[i + 1..]
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_') =>
        {
            name.split_at(i)
        }
        _ => (name, ""),
    }
}

/// Strips a `" - <number>"` duplicate suffix from the stem of `name`.
fn remove_dup_suffix(name: &str) -> String {
    let (stem, extension) = split_extension(name);
    let stem = stem
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .strip_suffix(DUP_SUFFIX_DELIM)
        .unwrap_or(stem);
    format!("{stem}{extension}")
}

/// The first non-existing path `<stem> - <n><extension>` next to `source`, counting up from 1.
pub fn duplicate_destination(source: &Path) -> PathBuf {
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let base = remove_dup_suffix(&name);
    let (stem, extension) = split_extension(&base);
    (1..)
        .map(|i| source.with_file_name(format!("{stem}{DUP_SUFFIX_DELIM}{i}{extension}")))
        .find(|candidate| !candidate.exists())
        .expect("an unused duplicate index exists")
}

/// Extensions of programs, scripts, installers and shortcuts that run code when opened.
const RUNNABLE_EXTENSIONS: &[&str] = &[
    "exe", "com", "scr", "pif", "bat", "cmd", "msi", "msp", "ps1", "psm1", "vbs", "vbe", "js",
    "jse", "wsf", "wsh", "hta", "jar", "lnk", "url", "reg", "cpl", "dll", "sh", "command", "app",
    "appimage", "desktop", "py", "pyw",
];

/// True if opening `path` with the default app may execute code, so it needs confirmation.
pub fn opens_as_program(path: &Path) -> bool {
    let by_extension = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        RUNNABLE_EXTENSIONS
            .iter()
            .any(|r| r.eq_ignore_ascii_case(e))
    });
    #[cfg(unix)]
    let by_mode = {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    #[cfg(not(unix))]
    let by_mode = false;
    by_extension || by_mode
}

/// Fails unless `name` is a single plain file name, so it cannot escape its directory.
fn check_plain_name(name: &str) -> io::Result<()> {
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a plain file name",
        )),
    }
}

fn copy_recursively(source: &Path, destination: &Path) -> io::Result<()> {
    // symlinks are not followed, they could loop or point outside of the workspace
    if fs::symlink_metadata(source)?.is_dir() {
        fs::create_dir(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_recursively(&entry.path(), &destination.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(source, destination).map(|_| ())
    }
}

pub fn duplicate(source: &Path) -> io::Result<PathBuf> {
    let destination = duplicate_destination(source);
    copy_recursively(source, &destination)?;
    Ok(destination)
}

/// Renames `source` to `new_name` in the same directory, refusing to overwrite.
pub fn rename(source: &Path, new_name: &str) -> io::Result<PathBuf> {
    check_plain_name(new_name)?;
    let destination = source.with_file_name(new_name);
    if destination.exists() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    fs::rename(source, &destination)?;
    Ok(destination)
}

pub fn create_folder(parent: &Path, name: &str) -> io::Result<PathBuf> {
    check_plain_name(name)?;
    let path = parent.join(name);
    fs::create_dir(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_and_scripts_need_confirmation() {
        for name in [
            "a.exe",
            "a.BAT",
            "dir/a.Ps1",
            "a.lnk",
            "a.msi",
            "a.js",
            "a.jar",
            "a.reg",
        ] {
            assert!(opens_as_program(Path::new(name)), "{name}");
        }
        for name in ["a.pdf", "a.rnote", "a.txt", "exe", "a.exe.txt"] {
            assert!(!opens_as_program(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn removes_dup_suffix_like_gtk() {
        assert_eq!(remove_dup_suffix("normal_file.txt"), "normal_file.txt");
        assert_eq!(remove_dup_suffix("normal_file - 1.txt"), "normal_file.txt");
        assert_eq!(remove_dup_suffix("normal_file - 2.txt"), "normal_file.txt");
        assert_eq!(remove_dup_suffix("normal_file.1.txt"), "normal_file.1.txt");
        assert_eq!(remove_dup_suffix("normal_folder"), "normal_folder");
        assert_eq!(remove_dup_suffix("normal_folder - "), "normal_folder");
        assert_eq!(
            remove_dup_suffix("normal - file.rnote"),
            "normal - file.rnote"
        );
        assert_eq!(
            remove_dup_suffix("normal - file - 1.rnote"),
            "normal - file.rnote"
        );
    }

    #[test]
    fn rename_and_create_refuse_path_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ws");
        fs::create_dir(&root).unwrap();
        let file = root.join("a.rnote");
        fs::write(&file, b"x").unwrap();
        for name in ["../escaped.rnote", "sub/a.rnote", "..", "", "/abs.rnote"] {
            assert!(rename(&file, name).is_err(), "{name}");
            assert!(create_folder(&root, name).is_err(), "{name}");
        }
        assert!(file.exists());
        assert!(!dir.path().join("escaped.rnote").exists());
        assert!(rename(&file, "b.rnote").is_ok());
    }

    #[test]
    fn lists_duplicates_renames_and_creates() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in [
            "note10.rnote",
            "note2.rnote",
            "doc.pdf",
            ".hidden.rnote",
            "ignored.exe",
        ] {
            fs::write(root.join(name), b"x").unwrap();
        }
        create_folder(root, "folder").unwrap();

        let names = |root| {
            list_dir(root)
                .unwrap()
                .into_iter()
                .map(|e| e.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(root),
            ["folder", "note2.rnote", "note10.rnote", "doc.pdf"]
        );

        let copy = duplicate(&root.join("note2.rnote")).unwrap();
        assert_eq!(copy, root.join("note2 - 1.rnote"));
        assert_eq!(duplicate(&copy).unwrap(), root.join("note2 - 2.rnote"));
        assert_eq!(
            duplicate(&root.join("folder")).unwrap(),
            root.join("folder - 1")
        );

        assert!(rename(&root.join("doc.pdf"), "note10.rnote").is_err());
        assert_eq!(
            rename(&root.join("doc.pdf"), "paper.pdf").unwrap(),
            root.join("paper.pdf")
        );
    }
}
