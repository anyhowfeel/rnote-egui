// Imports
use super::{Background, Format, Layout};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename = "document_config")]
pub struct DocumentConfig {
    #[serde(rename = "format")]
    pub format: Format,
    #[serde(rename = "background")]
    pub background: Background,
    #[serde(rename = "layout", alias = "expand_mode")]
    pub layout: Layout,
}

impl DocumentConfig {
    const PATTERN_SIZE_RANGE: (f64, f64) = (1.0, 5000.0);

    /// Parses a config received from an untrusted peer, clamping sizes that would exhaust memory.
    pub fn from_remote_payload(payload: &[u8]) -> anyhow::Result<Self> {
        anyhow::ensure!(payload.len() <= 1 << 20, "document config too large");
        let mut config: Self = serde_json::from_slice(payload)?;
        let format = &mut config.format;
        let (w, h, dpi) = (format.width(), format.height(), format.dpi());
        format.set_width(if w.is_finite() {
            w
        } else {
            Format::WIDTH_DEFAULT
        });
        format.set_height(if h.is_finite() {
            h
        } else {
            Format::HEIGHT_DEFAULT
        });
        format.set_dpi(if dpi.is_finite() {
            dpi
        } else {
            Format::DPI_DEFAULT
        });
        let (min, max) = Self::PATTERN_SIZE_RANGE;
        let size = &mut config.background.pattern_size;
        for v in [&mut size.x, &mut size.y] {
            *v = if v.is_finite() {
                v.clamp(min, max)
            } else {
                min
            };
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_config_is_clamped() {
        let hostile = br#"{"format":{"width":1e300,"height":-5,"dpi":1e9},"background":{"pattern_size":[0,1e12]}}"#;
        let c = DocumentConfig::from_remote_payload(hostile).unwrap();
        assert_eq!(c.format.width(), Format::WIDTH_MAX);
        assert_eq!(c.format.height(), Format::HEIGHT_MIN);
        assert_eq!(c.format.dpi(), Format::DPI_MAX);
        assert_eq!(c.background.pattern_size.x, 1.0);
        assert_eq!(c.background.pattern_size.y, 5000.0);
        assert!(DocumentConfig::from_remote_payload(&vec![b' '; (1 << 20) + 1]).is_err());
    }
}
