// Imports
use crate::strokes::textstroke::TextStyle;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename = "typewriter_config")]
pub struct TypewriterConfig {
    #[serde(rename = "text_style")]
    pub text_style: TextStyle,
    #[serde(rename = "text_width")]
    text_width: f64,
}

impl Default for TypewriterConfig {
    fn default() -> Self {
        Self {
            text_style: Self::default_text_style(),
            text_width: Self::TEXT_WIDTH_DEFAULT,
        }
    }
}

impl TypewriterConfig {
    pub const TEXT_WIDTH_DEFAULT: f64 = 600.;

    fn default_text_style() -> TextStyle {
        let mut style = TextStyle::default();
        style.font_family = String::from("sans-serif");
        style
    }

    pub fn text_width(&self) -> f64 {
        self.text_width
    }

    pub fn set_text_width(&mut self, text_width: f64) {
        self.text_width = text_width.max(0.);
    }
}
