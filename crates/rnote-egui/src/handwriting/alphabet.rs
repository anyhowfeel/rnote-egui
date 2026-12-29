//! Which characters the recognizer may answer with, for the languages the user writes.
//!
//! The model knows tens of thousands of characters, of which a person writing French, English,
//! Spanish or Dutch needs a few hundred. Leaving the rest out makes it both quicker and surer.

/// Printable ASCII: letters, digits and the punctuation of every language.
const ASCII: std::ops::RangeInclusive<char> = '!'..='~';

/// What a language writes beyond ASCII.
fn extras(language: &str) -> &'static str {
    match language {
        "fr" => "àâäçéèêëîïôöùûüÿœæÀÂÄÇÉÈÊËÎÏÔÖÙÛÜŸŒÆ«»’€°",
        "es" => "áéíóúüñÁÉÍÓÚÜÑ¿¡«»’€°",
        "nl" => "äëïöüéèêáàíóúçÄËÏÖÜÉÈ’€°",
        "en" => "’“”£€°",
        _ => "",
    }
}

const LANGUAGES: [&str; 4] = ["fr", "en", "es", "nl"];

/// Every character any supported language uses, which the learned corrections are kept for.
pub fn universe() -> Vec<char> {
    characters(&[])
}

/// The characters of the languages, or of all of them when none is named. The space is not part
/// of them, it is a class of its own.
pub fn characters(languages: &[String]) -> Vec<char> {
    let named: Vec<&str> = languages
        .iter()
        .map(String::as_str)
        .filter(|l| LANGUAGES.contains(l))
        .collect();
    let chosen: &[&str] = if named.is_empty() { &LANGUAGES } else { &named };
    let mut all: Vec<char> = ASCII.collect();
    for language in chosen {
        for c in extras(language).chars() {
            if !all.contains(&c) {
                all.push(c);
            }
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_adds_its_own_letters_to_ascii() {
        let french = characters(&["fr".to_owned()]);
        assert!(french.contains(&'é') && french.contains(&'ç') && french.contains(&'a'));
        assert!(!french.contains(&'ñ'));
        let spanish = characters(&["es".to_owned()]);
        assert!(spanish.contains(&'ñ') && !spanish.contains(&'ç'));
    }

    #[test]
    fn no_language_means_all_of_them() {
        assert_eq!(characters(&[]), universe());
        assert!(universe().contains(&'ñ') && universe().contains(&'œ'));
        assert_eq!(characters(&["xx".to_owned()]), universe());
    }
}
