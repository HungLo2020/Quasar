//! Screen columns: tab stops, wide characters and characters made of
//! several code points.
use ropey::RopeSlice;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Plain ASCII with one column per byte, checked with fast byte searches.
fn plain(text: &str) -> bool {
    text.is_ascii() && !text.bytes().any(|b| b == b'\t' || b == b'\r')
}

/// Columns the character `g` takes at column `col`: a tab reaches the next
/// stop, and anything visible takes at least one.
pub fn grapheme_width(g: &str, col: usize, tab: usize) -> usize {
    match g {
        "\t" => {
            let tab = tab.max(1);
            tab - col % tab
        }
        "\r" | "\r\n" => 0,
        _ => UnicodeWidthStr::width(g).max(1),
    }
}

/// Screen columns `text` takes from the start of a line.
pub fn display_width(text: &str, tab: usize) -> usize {
    advance(text, 0, tab)
}

fn advance(text: &str, col: usize, tab: usize) -> usize {
    if plain(text) {
        return col + text.len();
    }
    text.graphemes(true)
        .fold(col, |col, g| col + grapheme_width(g, col, tab))
}

/// Byte offset in `line` shown at screen column `col`: the start of the
/// character covering it, or the line's end.
pub fn column_offset(line: &str, col: usize, tab: usize) -> usize {
    offset_from(line, 0, col, tab).unwrap_or(line.len())
}

/// The byte in `text` at column `col` when `text` starts at column `x`, or
/// the column it ends at.
fn offset_from(text: &str, mut x: usize, col: usize, tab: usize) -> Result<usize, usize> {
    if plain(text) {
        return if x + text.len() > col {
            Ok(col.saturating_sub(x))
        } else {
            Err(x + text.len())
        };
    }
    for (i, g) in text.grapheme_indices(true) {
        let w = grapheme_width(g, x, tab);
        if x + w > col {
            return Ok(i);
        }
        x += w;
    }
    Err(x)
}

/// The slice as one string, borrowed when it is stored in one piece.
/// Characters can span pieces, so text that is not plain is joined first.
fn joined<'a>(slice: RopeSlice<'a>) -> std::borrow::Cow<'a, str> {
    match slice.as_str() {
        Some(s) => s.into(),
        None => slice.to_string().into(),
    }
}

pub(crate) fn rope_width(slice: RopeSlice<'_>, tab: usize) -> usize {
    if slice.chunks().all(plain) {
        slice.len_bytes()
    } else {
        display_width(&joined(slice), tab)
    }
}

pub(crate) fn rope_column_offset(line: RopeSlice<'_>, col: usize, tab: usize) -> usize {
    if line.chunks().all(plain) {
        col.min(line.len_bytes())
    } else {
        column_offset(&joined(line), col, tab)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_and_wide_characters() {
        assert_eq!(display_width("a\tb", 4), 5);
        assert_eq!(display_width("猫a", 4), 3);
        assert_eq!(display_width("e\u{301}", 4), 1);
        assert_eq!(column_offset("a\tb", 3, 4), 1);
        assert_eq!(column_offset("a\tb", 4, 4), 2);
        assert_eq!(column_offset("猫a", 1, 4), 0);
        assert_eq!(column_offset("ab", 9, 4), 2);
        // A tab width of zero never divides by zero.
        assert_eq!(display_width("a\tb", 0), 3);
    }
}
