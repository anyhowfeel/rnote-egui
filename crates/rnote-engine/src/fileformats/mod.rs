// Modules
pub mod rnoteformat;
pub mod xoppformat;

// Imports
use roxmltree::Node;
use std::io::Read;

/// Upper bound for the decompressed size of any file loaded from disk.
pub const MAX_DECOMPRESSED_SIZE: u64 = 512 * 1024 * 1024;

/// Decompress gzip, failing instead of allocating past `max_size` bytes.
pub(crate) fn decompress_gzip_capped(
    compressed: &[u8],
    max_size: u64,
) -> Result<Vec<u8>, anyhow::Error> {
    let mut bytes = Vec::new();
    // one extra byte distinguishes "exactly max_size" from "too large"
    flate2::read::MultiGzDecoder::new(compressed)
        .take(max_size + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_size {
        anyhow::bail!("decompressed data exceeds the {max_size} byte limit");
    }
    Ok(bytes)
}

/// The file format loader trait, implemented by `<Format>File` types.
pub trait FileFormatLoader {
    /// load from bytes.
    fn load_from_bytes(bytes: &[u8]) -> anyhow::Result<Self>
    where
        Self: Sized;
}

/// The file format saver trait, implemented by `<Format>File` types.
pub trait FileFormatSaver {
    /// Save as bytes.
    fn save_as_bytes(&self, file_name: &str) -> anyhow::Result<Vec<u8>>;
}

/// Implemented on types that are loadable from a Xml. Using roxmltree as parser.
pub trait XmlLoadable {
    /// load from an Xml node.
    fn load_from_xml(&mut self, node: Node) -> anyhow::Result<()>;
}

/// Implemented on types that can write to a Xml. Using xmlwriter as writer.
pub trait XmlWritable {
    /// Write to the xml writer.
    fn write_to_xml(&self, w: &mut xmlwriter::XmlWriter);
}

/// Implemented on types that can be saved a Xml attribute value.
pub trait ToXmlAttributeValue {
    /// To Xml attribute value.
    fn to_xml_attr_value(&self) -> String;
}

/// Implemented on types that can be loaded from a Xml attribute value.
pub trait FromXmlAttributeValue {
    /// From Xml attribute value.
    fn from_xml_attr_value(s: &str) -> Result<Self, anyhow::Error>
    where
        Self: Sized;
}
