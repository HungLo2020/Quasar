//! What typing does: pairs of brackets and quotes, indentation on Enter,
//! and finding brackets and words. Each looks at a bounded stretch of text,
//! so it stays quick in huge documents.
use crate::document::{Document, Edit, Pos};
use std::ops::Range;

/// Characters looked at for a matching bracket.
const MATCH_LIMIT: usize = 200_000;
/// Longest word [`word_at`] finds, in characters to either side.
const WORD_LIMIT: usize = 64 * 1024;

pub(crate) fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The closing bracket for an opening one.
fn closer(c: char) -> Option<char> {
    Some(match c {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        _ => return None,
    })
}

fn opener(c: char) -> Option<char> {
    Some(match c {
        ')' => '(',
        ']' => '[',
        '}' => '{',
        _ => return None,
    })
}

/// Brackets and quotes that are typed as pairs. The default pairs brackets
/// and double quotes; Rust's lifetimes are why `'` is not among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pairs(Vec<(char, char)>);

impl Default for Pairs {
    fn default() -> Self {
        Self::new("()[]{}\"\"")
    }
}

impl Pairs {
    /// Pairs written one after another: `()[]{}""''`.
    pub fn new(pairs: &str) -> Self {
        let chars: Vec<char> = pairs.chars().collect();
        Self(chars.as_chunks().0.iter().map(|&[a, b]| (a, b)).collect())
    }

    /// No pairs: every character is typed as it is.
    pub fn none() -> Self {
        Self(Vec::new())
    }

    fn close(&self, c: char) -> Option<char> {
        self.0.iter().find(|p| p.0 == c).map(|p| p.1)
    }

    fn is_close(&self, c: char) -> bool {
        self.0.iter().any(|p| p.1 == c)
    }

    fn is_quote(&self, c: char) -> bool {
        self.close(c) == Some(c)
    }
}

/// An edit and where the cursor (and the selection's anchor) go, counted
/// from where the new text starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Typed {
    pub edit: Edit,
    pub head: usize,
    pub anchor: Option<usize>,
}

impl Typed {
    pub(crate) fn plain(range: Range<usize>, text: &str) -> Self {
        Self {
            head: text.len(),
            edit: Edit::new(range, text),
            anchor: None,
        }
    }
}

/// Typing `text` over `range`: an opener brings its closer, a closer steps
/// over the one already there, and an opener typed over a selection goes
/// around it.
pub(crate) fn type_text(d: &Document, range: Range<usize>, text: &str, pairs: &Pairs) -> Typed {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return Typed::plain(range, text);
    };
    let close = pairs.close(c);
    if !range.is_empty() {
        let selected = d.slice(range.clone());
        return match close {
            Some(close) if !(pairs.is_quote(c) && selected.contains('\n')) => Typed {
                head: c.len_utf8() + selected.len(),
                anchor: Some(c.len_utf8()),
                edit: Edit::new(range, format!("{c}{selected}{close}")),
            },
            _ => Typed::plain(range, text),
        };
    }
    let next = d.char_at(range.end);
    if pairs.is_close(c) && next == Some(c) {
        return Typed {
            edit: Edit::new(range, ""),
            head: c.len_utf8(),
            anchor: None,
        };
    }
    let previous = d.char_before(range.start);
    let room = next.is_none_or(|n| {
        n.is_whitespace() || (pairs.is_close(n) && !pairs.is_quote(n)) || ",;:.".contains(n)
    });
    // A quote after a word or another quote closes something.
    let opens = !pairs.is_quote(c) || previous.is_none_or(|p| !is_word(p) && p != c && p != '\\');
    match close {
        Some(close) if room && opens => Typed {
            edit: Edit::new(range, format!("{c}{close}")),
            head: c.len_utf8(),
            anchor: None,
        },
        _ => Typed::plain(range, text),
    }
}

/// The pair around `at` with nothing between, which Backspace deletes.
pub(crate) fn pair_around(d: &Document, at: usize, pairs: &Pairs) -> Option<Range<usize>> {
    let (before, after) = (d.char_before(at)?, d.char_at(at)?);
    (pairs.close(before) == Some(after)).then(|| at - before.len_utf8()..at + after.len_utf8())
}

/// Enter over `range`: keeps the line's indentation, indents one `unit`
/// more after an opening bracket (or a trailing colon with `after_colon`),
/// and gives a closing bracket right after the cursor its own line.
pub(crate) fn enter(d: &Document, range: Range<usize>, unit: &str, after_colon: bool) -> Typed {
    let line = d.line_range(d.line_of(range.start));
    let before = d.slice(line.start..range.start);
    // Only the indentation before the cursor counts when splitting it.
    let indent: String = before
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .collect();
    // Spaces left at the end of the line go, but not a blank line's own.
    let kept = before.trim_end_matches([' ', '\t']);
    let start = if kept.is_empty() {
        range.start
    } else {
        line.start + kept.len()
    };
    let last = kept.chars().next_back();
    let close = last.and_then(closer);
    let mut text = format!("\n{indent}");
    if close.is_some() || (after_colon && last == Some(':')) {
        text.push_str(unit);
    }
    let head = text.len();
    if close.is_some() && d.char_at(range.end) == close {
        text.push('\n');
        text.push_str(&indent);
    }
    Typed {
        edit: Edit::new(start..range.end, text),
        head,
        anchor: None,
    }
}

/// Typing a closing bracket on a line with only indentation before it lines
/// it up with the line of its opening bracket.
pub(crate) fn line_up_closer(d: &Document, at: usize, c: char) -> Option<Typed> {
    let open = opener(c)?;
    let line = d.line_start(d.line_of(at));
    let before = d.slice(line..at);
    if before.is_empty() || !before.trim_matches([' ', '\t']).is_empty() {
        return None;
    }
    let target = unmatched_opener(d, line, open, c, &|_| false)?;
    let indent = d.indent_of(d.line_of(target));
    (*before != *indent).then(|| Typed::plain(line..at, &format!("{indent}{c}")))
}

/// The nearest `open` before `offset` that nothing closes.
fn unmatched_opener(
    d: &Document,
    offset: usize,
    open: char,
    close: char,
    skip: &dyn Fn(usize) -> bool,
) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = offset;
    let start = d.rope().byte_to_char(offset);
    for c in d.rope().chars_at(start).reversed().take(MATCH_LIMIT) {
        at -= c.len_utf8();
        if (c != open && c != close) || skip(at) {
            continue;
        }
        if c == close {
            depth += 1;
        } else if depth == 0 {
            return Some(at);
        } else {
            depth -= 1;
        }
    }
    None
}

/// The bracket at (else just before) `offset` and its partner, both as
/// offsets, the one at the cursor first. Brackets at offsets where `skip`
/// says so are not looked at: those in strings and comments.
pub fn matching_bracket(
    d: &Document,
    offset: usize,
    skip: &dyn Fn(usize) -> bool,
) -> Option<(usize, usize)> {
    let at = d.char_at(offset).map(|c| (offset, c));
    let before = d.char_before(offset).map(|c| (offset - c.len_utf8(), c));
    [at, before].into_iter().flatten().find_map(|(at, c)| {
        if skip(at) {
            return None;
        }
        if let Some(open) = opener(c) {
            return unmatched_opener(d, at, open, c, skip).map(|o| (at, o));
        }
        let close = closer(c)?;
        let mut depth = 0usize;
        let mut i = at;
        let first = d.rope().byte_to_char(at);
        for x in d.rope().chars_at(first).take(MATCH_LIMIT) {
            if (x == c || x == close) && !skip(i) {
                if x == c {
                    depth += 1;
                } else if depth == 1 {
                    return Some((at, i));
                } else {
                    depth -= 1;
                }
            }
            i += x.len_utf8();
        }
        None
    })
}

/// The word (letters, digits and `_`) around `offset`; empty when there is
/// none.
pub fn word_at(d: &Document, offset: usize) -> Range<usize> {
    let offset = d.floor(offset);
    let at = d.rope().byte_to_char(offset);
    let size = |chars: ropey::iter::Chars<'_>| -> usize {
        chars
            .take(WORD_LIMIT)
            .take_while(|c| is_word(*c))
            .map(char::len_utf8)
            .sum()
    };
    offset - size(d.rope().chars_at(at).reversed())..offset + size(d.rope().chars_at(at))
}

/// The start of the next word to the right, or of the run of other
/// characters: where Ctrl+Right goes.
pub(crate) fn word_right(d: &Document, offset: usize) -> usize {
    let mut chars = d.rope().chars_at(d.rope().byte_to_char(offset)).peekable();
    let mut at = offset;
    while let Some(c) = chars.next_if(|c| c.is_whitespace()) {
        at += c.len_utf8();
    }
    let Some(first) = chars.next() else {
        return at;
    };
    at += first.len_utf8();
    if is_word(first) {
        while let Some(c) = chars.next_if(|c| is_word(*c)) {
            at += c.len_utf8();
        }
    }
    at
}

/// Where Ctrl+Left goes.
pub(crate) fn word_left(d: &Document, offset: usize) -> usize {
    let mut chars = d
        .rope()
        .chars_at(d.rope().byte_to_char(offset))
        .reversed()
        .peekable();
    let mut at = offset;
    while let Some(c) = chars.next_if(|c| c.is_whitespace()) {
        at -= c.len_utf8();
    }
    let Some(first) = chars.next() else {
        return at;
    };
    at -= first.len_utf8();
    if is_word(first) {
        while let Some(c) = chars.next_if(|c| is_word(*c)) {
            at -= c.len_utf8();
        }
    }
    at
}

/// Characters before the first one that is not a space on `line`.
pub(crate) fn first_non_blank(d: &Document, line: usize) -> Pos {
    let col = d
        .line(line)
        .chars()
        .take_while(|c| c.is_whitespace())
        .count();
    Pos::new(line, col)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, t: &Typed) -> (String, usize) {
        let mut s = text.to_owned();
        s.replace_range(t.edit.range.clone(), &t.edit.text);
        (s, t.edit.range.start + t.head)
    }

    fn typed(text: &str, range: Range<usize>, c: &str) -> (String, usize) {
        let d = Document::new(text);
        apply(text, &type_text(&d, range, c, &Pairs::default()))
    }

    #[test]
    fn pairs_wrap_and_step_over() {
        assert_eq!(typed("f x", 1..1, "("), ("f() x".into(), 2));
        assert_eq!(typed("f()", 2..2, ")"), ("f()".into(), 3), "steps over");
        assert_eq!(typed("word", 0..0, "("), ("(word".into(), 1));
        assert_eq!(typed("a sel b", 2..5, "["), ("a [sel] b".into(), 6));
        assert_eq!(typed("say", 3..3, "\""), ("say\"".into(), 4), "closes");
        assert_eq!(typed("&", 1..1, "'"), ("&'".into(), 2), "a lifetime");
        let d = Document::new("f()");
        assert_eq!(pair_around(&d, 2, &Pairs::default()), Some(1..3));
        assert_eq!(pair_around(&d, 1, &Pairs::default()), None);
        let quotes = Pairs::new("''");
        assert_eq!(type_text(&d, 3..3, "'", &quotes).edit.text, "''");
    }

    #[test]
    fn enter_indents_and_closers_line_up() {
        let after = |text: &str, at: usize, unit: &str| {
            let d = Document::new(text);
            apply(text, &enter(&d, at..at, unit, true))
        };
        assert_eq!(
            after("    if x {}", 10, "    "),
            ("    if x {\n        \n    }".into(), 19)
        );
        assert_eq!(after("def f():", 8, "  ").0, "def f():\n  ");
        assert_eq!(after("  plain  ", 9, "  ").0, "  plain\n  ");
        assert_eq!(after("    ", 4, "  ").0, "    \n    ");
        let text = "fn f() {\n    if x {\n        y\n        ";
        let d = Document::new(text);
        let t = line_up_closer(&d, text.len(), '}').unwrap();
        assert_eq!(apply(text, &t).0, "fn f() {\n    if x {\n        y\n    }");
        assert!(line_up_closer(&Document::new("  "), 2, '}').is_none());
    }

    #[test]
    fn brackets_and_words() {
        let d = Document::new("a(b[c]d)é_1 \"(\"");
        let any = |_| false;
        assert_eq!(matching_bracket(&d, 1, &any), Some((1, 7)));
        assert_eq!(matching_bracket(&d, 8, &any), Some((7, 1)), "just before");
        assert_eq!(matching_bracket(&d, 5, &any), Some((5, 3)));
        assert_eq!(matching_bracket(&d, 0, &any), None);
        assert_eq!(
            matching_bracket(&Document::new("(\")\")"), 0, &any),
            Some((0, 2))
        );
        let quoted = |at| at == 2;
        assert_eq!(
            matching_bracket(&Document::new("(\")\")"), 0, &quoted),
            Some((0, 4))
        );
        assert_eq!(word_at(&d, 10), 8..12);
        assert_eq!(word_at(&d, 13), 13..13);
        let d = Document::new("foo.bar  baz");
        assert_eq!(word_right(&d, 0), 3);
        assert_eq!(word_right(&d, 3), 4);
        assert_eq!(word_right(&d, 7), 12);
        assert_eq!(word_left(&d, 9), 4);
        assert_eq!(word_left(&d, 4), 3);
    }
}
