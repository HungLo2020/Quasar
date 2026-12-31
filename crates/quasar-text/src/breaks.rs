//! Where text may be broken, by the rules of Unicode.
use unicode_bidi::{BidiClass, bidi_class};
use unicode_segmentation::UnicodeSegmentation;

/// The bytes at which a new line may start in `text`: after spaces and
/// hyphens, between the characters of Chinese and Japanese, but not at a
/// nonbreaking space or before closing punctuation (Unicode Annex 14). The
/// start and the end are left out.
///
/// ```
/// assert_eq!(quasar_text::line_breaks("a well-known 10\u{a0}km"), [2, 7, 13]);
/// ```
pub fn line_breaks(text: &str) -> Vec<usize> {
    let breaks = unicode_linebreak::linebreaks(text).map(|(at, _)| at);
    breaks.filter(|at| *at < text.len()).collect()
}

/// The bytes at which each character as people see it starts. An accent
/// belongs to its letter, and a family emoji is one character.
pub fn grapheme_starts(text: &str) -> impl Iterator<Item = usize> + '_ {
    text.grapheme_indices(true).map(|(at, _)| at)
}

/// Whether `text` reads from right to left, by its first letter with a
/// direction. `None` when it has no such letter.
pub fn reads_rtl(text: &str) -> Option<bool> {
    text.chars().find_map(|c| match bidi_class(c) {
        BidiClass::L => Some(false),
        BidiClass::R | BidiClass::AL => Some(true),
        _ => None,
    })
}
