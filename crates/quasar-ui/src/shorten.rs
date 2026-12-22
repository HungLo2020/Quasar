//! Text cut to the room it has, ending in "…".
use crate::line::byte_index;
use crate::{TextMeasure, TextStyle};

const ELLIPSIS: char = '…';

/// `text` as one line at most `max_width` wide (physical units): unchanged
/// when it fits, otherwise cut at a character boundary and ended with "…".
/// Line breaks become spaces. Empty when not even the "…" fits.
pub fn shorten_text(
    measure: &dyn TextMeasure,
    text: &str,
    style: TextStyle,
    size: f32,
    max_width: f32,
) -> String {
    let line = if text.contains(['\n', '\r']) {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        text.to_owned()
    };
    // Half a unit of slack, so a box sized to the text always holds it.
    let fits = |part: &str| measure.measure_style(part, style, size).x <= max_width + 0.5;
    if fits(&line) {
        return line;
    }
    let cut = |chars: usize| {
        let mut part = line[..byte_index(&line, chars)].trim_end().to_owned();
        part.push(ELLIPSIS);
        part
    };
    let (mut low, mut high) = (0, line.chars().count());
    if !fits(&cut(0)) {
        return String::new();
    }
    // `low` characters fit with the "…"; `high` do not.
    while high - low > 1 {
        let middle = low + (high - low) / 2;
        if fits(&cut(middle)) {
            low = middle;
        } else {
            high = middle;
        }
    }
    // Do not cut inside a character made of several code points.
    let previous = measure.previous_boundary(&line, low + 1);
    cut(previous.min(low))
}

/// `text` wrapped at `max_width` into at most `lines` lines, the last one
/// ending in "…" when text is left over. What [`crate::LabelWrap::Shorten`]
/// labels show.
pub fn shorten_lines(
    measure: &dyn TextMeasure,
    text: &str,
    style: TextStyle,
    size: f32,
    max_width: f32,
    lines: u32,
) -> Vec<String> {
    let lines = lines.max(1) as usize;
    if lines == 1 {
        return vec![shorten_text(measure, text, style, size, max_width)];
    }
    let mut wrapped = measure.wrap_lines(text, style, size, max_width + 0.5);
    if wrapped.len() > lines {
        wrapped.truncate(lines);
        if let Some(last) = wrapped.last_mut() {
            // The line fits; with the "…" after it, it may not.
            let mut full = last.trim_end().to_owned();
            full.push(ELLIPSIS);
            let shorter = shorten_text(measure, &full, style, size, max_width);
            *last = shorter;
        }
    }
    wrapped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MonospaceMeasure;

    // MonospaceMeasure: 0.6 per character, so 6 units at size 10.
    fn one(text: &str, width: f32) -> String {
        shorten_text(&MonospaceMeasure, text, TextStyle::Body, 10.0, width)
    }

    #[test]
    fn text_is_cut_only_when_it_does_not_fit() {
        assert_eq!(one("Black Ops", 54.0), "Black Ops");
        assert_eq!(one("Black Ops", 48.0), "Black O…");
        // No space is left hanging before the dots.
        assert_eq!(one("Black Ops", 42.0), "Black…");
        assert_eq!(one("Black Ops", 6.0), "…");
        assert_eq!(one("Black Ops", 3.0), "");
        assert_eq!(one("a\nb", 100.0), "a b");
        assert_eq!(one("", 0.0), "");
    }

    #[test]
    fn several_lines_end_in_dots_only_when_text_is_left() {
        let lines =
            |text: &str, n| shorten_lines(&MonospaceMeasure, text, TextStyle::Body, 10.0, 60.0, n);
        assert_eq!(
            lines("one two three four five", 3),
            ["one two", "three four", "five"]
        );
        assert_eq!(
            lines("one two three four five", 2),
            ["one two", "three fou…"]
        );
        assert_eq!(lines("one two three four five", 1), ["one two t…"]);
    }
}
