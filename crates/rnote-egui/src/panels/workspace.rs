//! A workspace: a directory shown in the workspace browser with a name, icon and color.

use crate::widgets::choice::Choice;
use crate::widgets::i18n::tr;
use eframe::egui::Color32;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceListEntry {
    pub dir: PathBuf,
    pub icon: WorkspaceIcon,
    pub color: Color32,
    pub name: String,
}

impl Default for WorkspaceListEntry {
    fn default() -> Self {
        let fallback = if cfg!(target_os = "windows") {
            "C:\\"
        } else {
            "./"
        };
        Self {
            dir: std::env::home_dir().unwrap_or_else(|| PathBuf::from(fallback)),
            icon: WorkspaceIcon::default(),
            color: Self::COLOR_DEFAULT,
            name: String::from("default"),
        }
    }
}

impl WorkspaceListEntry {
    pub const COLOR_DEFAULT: Color32 = Color32::from_rgb(0x1a, 0x5f, 0xb4);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceIcon(pub &'static str);

impl Serialize for WorkspaceIcon {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0)
    }
}

impl<'de> Deserialize<'de> for WorkspaceIcon {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::from_name(&name)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown workspace icon `{name}`")))
    }
}

impl Default for WorkspaceIcon {
    fn default() -> Self {
        Self("workspacelistentryicon-folder-symbolic")
    }
}

impl WorkspaceIcon {
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|icon| icon.0 == name)
    }
}

macro_rules! workspace_icons {
    ($($name:literal => $label:literal),+ $(,)?) => {
        impl Choice for WorkspaceIcon {
            const ALL: &'static [Self] = &[$(Self(concat!("workspacelistentryicon-", $name, "-symbolic"))),+];

            fn label(&self) -> String {
                match self.0.trim_start_matches("workspacelistentryicon-").trim_end_matches("-symbolic") {
                    $($name => tr($label),)+
                    other => other.to_owned(),
                }
            }

            fn icon(&self) -> Option<&'static str> {
                Some(self.0)
            }
        }
    };
}

workspace_icons! {
    "bandaid" => "Band-Aid",
    "bank" => "Bank",
    "bookmark" => "Bookmark",
    "book" => "Book",
    "bread" => "Bread",
    "calendar" => "Calendar",
    "camera" => "Camera",
    "chip" => "Chip",
    "clock" => "Clock",
    "code" => "Code",
    "compose" => "Compose",
    "crop" => "Crop",
    "dictionary" => "Dictionary",
    "document" => "Document",
    "drinks" => "Drinks",
    "flag" => "Flag",
    "folder" => "Folder",
    "footprints" => "Footprints",
    "gamepad" => "Gamepad",
    "gear" => "Gear",
    "globe" => "Globe",
    "hammer" => "Hammer",
    "heart" => "Heart",
    "hourglass" => "Hourglass",
    "key" => "Key",
    "language" => "Language",
    "library" => "Library",
    "lightbulb" => "Lightbulb",
    "math" => "Mathematics",
    "meeting" => "Meeting",
    "money" => "Money",
    "musicnote" => "Musical Note",
    "nature" => "Nature",
    "open-book" => "Open Book",
    "paintbrush" => "Paintbrush",
    "pencilandpaper" => "Pencil and Paper",
    "people" => "People",
    "person" => "Person",
    "projector" => "Projector",
    "science" => "Science",
    "scratchpad" => "Scratchpad",
    "shapes" => "Shapes",
    "shopping" => "Shopping",
    "speechbubble" => "Speech Bubble",
    "speedometer" => "Speedometer",
    "star" => "Star",
    "terminal" => "Terminal",
    "text" => "Text",
    "travel" => "Travel",
    "weather" => "Weather",
    "weight" => "Weight",
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::icons;

    #[test]
    fn workspace_icons_exist() {
        for icon in WorkspaceIcon::ALL {
            assert!(icons::exists(icon.0), "{}", icon.0);
            assert_eq!(WorkspaceIcon::from_name(icon.0), Some(*icon));
        }
        assert_eq!(WorkspaceIcon::default().label(), "Folder");
    }
}
