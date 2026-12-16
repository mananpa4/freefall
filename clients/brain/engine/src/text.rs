//! How the brain reads text for risk: what a person sees, not the code
//! points. Port of the helpers in `freefall/decide/local.py`.

use freefall_pycompat::text::{is_format_char, is_space, squash};
use unicode_normalization::UnicodeNormalization;

use crate::data::unicode::{ALPHA_SCRIPTS, CASEFOLD, INVISIBLE, LETTERS_NUMBERS, LOOKALIKES, MARKS, PUNCTUATION};

fn within(ranges: &[(u32, u32)], c: char) -> bool {
    let cp = c as u32;
    let i = ranges.partition_point(|&(_, b)| b < cp);
    ranges.get(i).is_some_and(|&(a, _)| a <= cp)
}

pub fn is_mark(c: char) -> bool {
    within(MARKS, c)
}

pub fn is_punctuation(c: char) -> bool {
    within(PUNCTUATION, c)
}

pub fn is_letter_or_number(c: char) -> bool {
    within(LETTERS_NUMBERS, c)
}

/// The script of a letter (`gate._KNOWN_SCRIPTS`, 1 = Latin, 2 = Cyrillic;
/// 0 = a letter of another script), or None when it is not a letter.
pub fn letter_script(c: char) -> Option<u8> {
    let cp = c as u32;
    let i = ALPHA_SCRIPTS.partition_point(|&(_, b, _)| b < cp);
    ALPHA_SCRIPTS.get(i).filter(|r| r.0 <= cp).map(|r| r.2)
}

/// `str.casefold()`.
pub fn casefold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match CASEFOLD.binary_search_by_key(&(c as u32), |r| r.0) {
            Ok(i) => out.push_str(CASEFOLD[i].1),
            Err(_) => out.push(c),
        }
    }
    out
}

/// The text as a reader sees it: compatibility forms folded, invisible
/// characters dropped, case folded.
pub fn normalize(text: &str) -> String {
    let seen: String = text.nfkc().filter(|&c| !within(INVISIBLE, c)).collect();
    casefold(&seen)
}

/// The text without combining marks.
pub fn strip_marks(text: &str) -> String {
    text.nfd().filter(|&c| !is_mark(c)).nfc().collect()
}

/// Cyrillic and Greek letters that look Latin, as the Latin ones.
pub fn latin_lookalikes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match LOOKALIKES.binary_search_by_key(&c, |r| r.0) {
            Ok(i) => out.push_str(LOOKALIKES[i].1),
            Err(_) => out.push(c),
        }
    }
    out
}

/// The four ways `risky` reads a text.
pub fn readings(text: &str) -> [String; 4] {
    let n = normalize(text);
    let s = strip_marks(&n);
    let (ln, ls) = (latin_lookalikes(&n), latin_lookalikes(&s));
    [n, s, ln, ls]
}

/// One line for Insert: control and format characters gone, spaces collapsed.
pub fn insert_text(text: &str) -> String {
    let words = text.split(is_space).map(|w| {
        w.chars()
            .filter(|&c| !c.is_control() && !is_format_char(c))
            .collect::<String>()
    });
    squash(&words.collect::<Vec<_>>().join(" "))
}
