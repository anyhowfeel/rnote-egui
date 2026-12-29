//! Choosing what the user writes next, to teach the recognizer their hand.
//!
//! The texts are short everyday phrases, such as greetings, dates, times, prices, names and a
//! little arithmetic, so that they are comfortable to write and cover the letters, accents,
//! digits and signs as they are really used. Each round asks for the phrase with the most
//! characters still missing.

use super::alphabet;
use std::collections::{HashMap, HashSet};

/// The most characters of a phrase, so that it fits the writing area on one line.
#[cfg(test)]
const MAX_LENGTH: usize = 26;

const FRENCH: &[&str] = &[
    "Bonjour, comment ça va ?",
    "Je m'appelle Camille.",
    "À demain, à 14h30 !",
    "Merci beaucoup, Xavier.",
    "Quelle belle journée !",
    "Il fait 25°C aujourd'hui.",
    "Rendez-vous à 8h15.",
    "J'ai acheté 3 kiwis.",
    "Zoé joue du xylophone.",
    "Vendredi 13 juin 2026",
    "Ça coûte 45 €, c'est cher.",
    "Où est la bibliothèque ?",
    "Noël, Pâques, août, été.",
    "Quatre-vingt-dix-neuf",
    "Lundi : réunion à 9h00.",
    "Tél. 0472 12 34 56",
    "Quentin et Jacqueline",
    "Wim, Yves, Kevin, Hugo",
    "Océane, Éric et Émilie",
    "Un garçon français naïf",
    "Le prix est de 7,90 €.",
    "Mon frère habite à Paris.",
    "Aide-moi, s'il te plaît.",
    "C'est le 1er mai 2027.",
    "Il y a 18 élèves ici.",
    "Les œufs et le cœur",
    "Ma sœur est très gentille.",
    "Voilà une bonne idée !",
    "Dépêche-toi, il est tard !",
    "Les maths, c'est génial !",
    "Résultat : 12 sur 20",
    "Exercice n°5, page 42",
    "Ouvrez la fenêtre, svp.",
    "Un week-end à la mer",
    "Mardi 4 mars à 17h45",
    "Bonne année 2026 !",
    "Jeudi : cours de chimie",
    "Salut ! Ça roule ?",
    "Zéro, un, deux, trois...",
    "Merci pour ton e-mail.",
    "Attention : danger !",
    "Quel temps fait-il ?",
    "Je suis très fatigué.",
    "L'été, il fait chaud.",
    "Maman, papa et mamie",
    "Un grand verre d'eau",
    "Joyeux anniversaire !",
    "Bonne nuit, à bientôt.",
    "Il pleut depuis hier.",
    "Combien ça coûte ?",
    "Gare du Midi, quai 7",
    "Boulevard Louis Schmidt",
    "J'adore le chocolat !",
    "Vive les vacances !",
    "Ève, Ïsa, Ûma et Nils",
    "Où ça ? Là-bas, à gauche.",
    "« Merci », dit-il.",
    "Félix, Fanny et Fabien",
];

const ENGLISH: &[&str] = &[
    "Hello, how are you?",
    "My name is Alex.",
    "See you tomorrow at 2:30!",
    "Thank you very much.",
    "What a lovely day!",
    "It's 25°C today.",
    "The quick brown fox jumps",
    "over the lazy dog.",
    "Pack my box with five",
    "dozen liquor jugs.",
    "Sphinx of black quartz,",
    "judge my vow.",
    "Friday, June 13th, 2026",
    "It costs $45, so cheap!",
    "Where is the library?",
    "Meeting at 9:00 sharp.",
    "Call me: 555-0199",
    "Kevin, Wendy, Zack, Quinn",
    "Yesterday, Xavier left.",
    "Open the window, please.",
    "Good morning, everyone!",
    "I have 3 cats & 2 dogs",
    "Exercise 5, page 42",
    "She said, \"Maybe later.\"",
    "Is it 7 + 8 = 15 ?",
    "50% of 80 is 40.",
    "Happy birthday, Jack!",
    "A big glass of water",
    "Welcome to Brussels.",
    "Please don't forget.",
    "Monday: math class",
    "Tuesday: physics lab",
    "Wow, that's awesome!",
    "Mr. & Mrs. Johnson",
    "Brian, Gary, Hannah, Ian",
    "Nora, Oscar, Peter, Rita",
    "Sam, Tina, Uma, Victor",
    "Daniel, Emma, Frank, Lucy",
    "Mia, Zoe, Yara, Xena",
    "I'm at home, I'm fine.",
    "Zero, one, two, three...",
    "Just a few more days",
    "Don't be late, 6 pm!",
    "Where were you at 4:15?",
];

const SPANISH: &[&str] = &[
    "Hola, ¿cómo estás?",
    "Me llamo José María.",
    "¡Hasta mañana, 14:30!",
    "Muchas gracias, Xavier.",
    "¡Qué día tan bonito!",
    "Hoy hacen 25°C.",
    "El niño come una pizza.",
    "Mañana es jueves 13.",
    "Cuesta 45 €, ¡muy caro!",
    "¿Dónde está la biblioteca?",
    "Año nuevo, vida nueva.",
    "Pingüino, cigüeña, búho",
    "Álvaro, Ángel y Úrsula",
    "Éric, Íñigo y Óscar",
    "Quiero un kilo de queso.",
    "Zapatos, whisky y jazz",
    "Teléfono: 612 34 56 78",
    "Ejercicio 5, página 42",
    "El 50% de 80 es 40.",
    "¡Feliz cumpleaños, Jorge!",
    "Buenos días a todos.",
    "Vamos a la playa.",
    "Lunes: clase de física",
    "Wendy, Yago y Kevin",
    "Una copa de agua fría.",
    "¿Qué hora es? Las 9:15.",
    "Gloria, Isabel y Nuria",
    "Rosa, Sofía y Olga",
];

const DUTCH: &[&str] = &[
    "Hallo, hoe gaat het?",
    "Ik heet Daan.",
    "Tot morgen, om 14.30 uur!",
    "Dank je wel, Xavier.",
    "Wat een mooie dag!",
    "Het is vandaag 25°C.",
    "Vrijdag 13 juni 2026",
    "Het kost € 45, duur!",
    "Waar is de bibliotheek?",
    "Zeg maar ja of nee.",
    "Ruïne, reünie, café",
    "Geïnteresseerd, coördinaat",
    "Quincy, Wout, Kevin, Yara",
    "Een quiz voor Quincy",
    "Anna, Femke, Lotte, Pim",
    "Sanne, Ulrich en Willem",
    "Mijn zus woont in Gent.",
    "Oefening 5, pagina 42",
    "Maandag: wiskunde",
    "Dinsdag: scheikunde",
    "Een groot glas water",
    "Gefeliciteerd, Jasper!",
    "Tweeëntwintig euro",
    "50% van 80 is 40.",
    "Jij, ik en zij gaan mee.",
    "België en Nederland",
    "Bel me: 0472 12 34 56",
    "Heel veel succes, Zoë!",
    "Hij zei: \"Misschien.\"",
];

/// Digits, signs and a little arithmetic, which every language shares.
const SHARED: &[&str] = &[
    "f(x) = 2x + 1",
    "x = 3 ; y = 4 ; z = 5",
    "(a + b) * c - d > 0",
    "a/b = 3,14 ; n < 10",
    "[1, 2, 3] et {4, 5}",
    "0 1 2 3 4 5 6 7 8 9",
    "7 - 3 = 4 ; 6 x 5 = 30",
    "12.5 + 0.75 = 13.25",
    "n! = 1 * 2 * 3 * 4",
    "a_1 + a_2 ; x^2 ; |x|",
    "#1 @ 5 ~ 2 ; 'ok' \"ok\"",
];

fn phrases(languages: &[String]) -> Vec<&'static str> {
    let named: Vec<&str> = languages
        .iter()
        .map(String::as_str)
        .filter(|l| ["fr", "en", "es", "nl"].contains(l))
        .collect();
    let all = named.is_empty();
    let mut phrases: Vec<&'static str> = SHARED.to_vec();
    for (code, list) in [
        ("fr", FRENCH),
        ("en", ENGLISH),
        ("es", SPANISH),
        ("nl", DUTCH),
    ] {
        if all || named.contains(&code) {
            phrases.extend_from_slice(list);
        }
    }
    phrases
}

/// How many writings of a character are wanted. A lower case letter or a digit is written
/// `target` times; capitals and accented letters, which are rarer, half as often or less, and a
/// sign half as often.
fn wanted(c: char, target: usize) -> usize {
    let wanted = if c.is_ascii_lowercase() || c.is_ascii_digit() {
        target
    } else if c.is_ascii_uppercase() || (c.is_lowercase() && !c.is_ascii()) {
        target.div_ceil(2)
    } else if c.is_uppercase() {
        (target / 4).max(1)
    } else {
        target / 2
    };
    wanted.max(1)
}

/// The text to write next and how far the hand has been taught, from 0 to 1. The text is empty
/// once everything was written.
pub fn next(
    languages: &[String],
    written: &HashMap<char, usize>,
    known: &[String],
    target: usize,
) -> (String, f32) {
    let target = target.max(1);
    let candidates = phrases(languages);
    // Only what some phrase has can be asked for, the rest would keep the bar from reaching its
    // end.
    let askable: HashSet<char> = candidates.iter().flat_map(|p| p.chars()).collect();
    let characters: Vec<char> = alphabet::characters(languages)
        .into_iter()
        .filter(|c| askable.contains(c))
        .collect();
    // No more is wanted of a character than half of what the phrases hold of it, so that the bar
    // can reach its end without asking for every phrase.
    let mut supply: HashMap<char, usize> = HashMap::new();
    for c in candidates.iter().flat_map(|p| p.chars()) {
        *supply.entry(c).or_default() += 1;
    }
    let goal = |c: char| wanted(c, target).min(supply[&c].div_ceil(2)).max(1);
    let total: usize = characters.iter().map(|&c| goal(c)).sum();
    let need: HashMap<char, usize> = characters
        .iter()
        .filter_map(|&c| {
            let have = written.get(&c).copied().unwrap_or(0);
            (goal(c) > have).then(|| (c, goal(c) - have))
        })
        .collect();
    let missing: usize = need.values().sum();
    let progress = (1.0 - missing as f32 / total.max(1) as f32).clamp(0.0, 1.0);
    if need.is_empty() {
        return (String::new(), 1.0);
    }

    // The phrase with the most missing characters, not counting a character beyond what is still
    // missing of it, and a little less so the longer it is.
    let best = candidates
        .iter()
        .filter(|phrase| !known.iter().any(|k| k == *phrase))
        .map(|phrase| {
            let mut left = need.clone();
            let gain = phrase
                .chars()
                .filter(|c| {
                    left.get_mut(c).is_some_and(|n| {
                        let useful = *n > 0;
                        *n = n.saturating_sub(1);
                        useful
                    })
                })
                .count();
            let length = phrase.chars().count().max(1) as f32;
            // Lines of signs and numbers come after the phrases of everyday life.
            let comfort = if SHARED.contains(phrase) { 0.6 } else { 1.0 };
            (comfort * gain as f32 / length.sqrt(), phrase)
        })
        .filter(|(score, _)| *score > 0.0)
        .max_by(|a, b| a.0.total_cmp(&b.0));
    match best {
        Some((_, phrase)) => ((*phrase).to_owned(), progress),
        // Everything left is only in texts which were asked for: stop asking.
        None => (String::new(), 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_phrases() -> Vec<&'static str> {
        [FRENCH, ENGLISH, SPANISH, DUTCH, SHARED].concat()
    }

    #[test]
    fn every_phrase_fits_the_writing_area_and_is_there_once() {
        let phrases = all_phrases();
        for phrase in &phrases {
            assert!(
                phrase.chars().count() <= MAX_LENGTH,
                "{phrase:?} is {} characters",
                phrase.chars().count()
            );
        }
        let unique: HashSet<_> = phrases.iter().collect();
        assert_eq!(unique.len(), phrases.len(), "a phrase is listed twice");
    }

    #[test]
    fn every_language_covers_all_ascii_letters_and_digits() {
        for language in ["fr", "en", "es", "nl"] {
            let chars: HashSet<char> = phrases(&[language.to_owned()])
                .iter()
                .flat_map(|p| p.chars())
                .collect();
            let missing: String = ('a'..='z')
                .chain('A'..='Z')
                .chain('0'..='9')
                .filter(|c| !chars.contains(c))
                .collect();
            assert!(missing.is_empty(), "{language} lacks {missing:?}");
        }
    }

    #[test]
    fn it_asks_for_missing_characters_and_stops_when_all_were_written() {
        let languages = vec!["fr".to_owned()];
        let (text, progress) = next(&languages, &HashMap::new(), &[], 2);
        assert!(!text.is_empty() && progress == 0.0, "{text:?}");

        let all: HashMap<char, usize> = alphabet::characters(&languages)
            .into_iter()
            .map(|c| (c, 100))
            .collect();
        assert_eq!(next(&languages, &all, &[], 2), (String::new(), 1.0));
    }

    #[test]
    fn progress_grows_and_texts_are_never_asked_twice() {
        for languages in [vec!["fr".to_owned()], vec!["en".to_owned()], Vec::new()] {
            let mut written = HashMap::new();
            let mut known: Vec<String> = Vec::new();
            let mut last = 0.0;
            for _ in 0..400 {
                let (text, progress) = next(&languages, &written, &known, 5);
                assert!(progress >= last, "{progress} < {last}");
                last = progress;
                if text.is_empty() {
                    break;
                }
                assert!(!known.contains(&text), "asked twice: {text}");
                for c in text.chars().filter(|c| !c.is_whitespace()) {
                    *written.entry(c).or_insert(0) += 1;
                }
                known.push(text);
            }
            assert!(last > 0.95, "{languages:?}: progress only reached {last}");
            assert!(known.len() < 80, "{languages:?}: {} texts", known.len());
        }
    }
}
