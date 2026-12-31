//! The lines of a text area in shaped fonts, in several languages.
#![cfg(feature = "text")]
use quasar_text::{FontData, FontStack};
use quasar_ui::{
    Edges, Layer, LayoutItem, Length, NodeId, PaintCommand, Rect, ShapedTextMeasure, TextMeasure,
    TextStyle, Theme, Ui, UiInput, UiInputEvent, UiKey, UiText, UiTextStyles, Vec2, Widget,
};
use std::{cell::RefCell, rc::Rc};

const VIEW: Rect = Rect::new(0.0, 0.0, 1000.0, 2000.0);
const DEJAVU: &[u8] = include_bytes!("../../quasar-text/tests/fonts/DejaVuSans.ttf");
const DEVANAGARI: &[u8] =
    include_bytes!("../../quasar-text/tests/fonts/NotoSansDevanagari-Regular.ttf");

fn measure() -> ShapedTextMeasure {
    let mut fonts = FontStack::new();
    fonts
        .add_font(FontData::new("DejaVuSans.ttf", DEJAVU))
        .add_font(FontData::new("Devanagari.ttf", DEVANAGARI));
    fonts.with_default_family("DejaVu Sans");
    let engine = Rc::new(RefCell::new(fonts.build("en-US").unwrap()));
    ShapedTextMeasure::new(engine, UiTextStyles::new("DejaVu Sans"))
}

struct Area {
    ui: Ui,
    id: NodeId,
    measure: ShapedTextMeasure,
}

/// A line on screen: its text, its place and the width it takes.
#[derive(Debug)]
struct Line {
    text: String,
    at: Vec2,
    width: f32,
    size: f32,
}

impl Area {
    fn new(text: &str, width: f32) -> Self {
        let mut ui = Ui::new(Theme::modern());
        let id = ui.add_root(
            Widget::TextArea {
                text: text.into(),
                placeholder: UiText::literal(""),
                cursor: 0,
                anchor: 0,
                max_len: 100_000,
                rows: 4,
                action: None,
            },
            LayoutItem::size(Length::fixed(width), Length::fixed(1500.0)),
            Layer::Normal,
            false,
        );
        ui.focus(Some(id));
        let mut area = Self {
            ui,
            id,
            measure: measure(),
        };
        area.apply(&[]);
        area
    }

    fn apply(&mut self, events: &[UiInputEvent]) {
        self.ui
            .apply_events(events, VIEW, 1.0, Edges::ZERO, &self.measure, 0.5);
    }

    fn key(&mut self, key: UiKey) {
        let modifiers = Default::default();
        self.apply(&[UiInputEvent::Key { key, modifiers }]);
    }

    fn paint(&self) -> Vec<PaintCommand> {
        let mut commands = Vec::new();
        self.ui.paint(&self.measure, &mut commands);
        commands
    }

    fn caret(&self) -> Rect {
        let mut caret = self
            .paint()
            .into_iter()
            .filter_map(|command| match command {
                PaintCommand::Rect { rect, .. } if rect.width <= 2.0 && rect.height > 8.0 => {
                    Some(rect)
                }
                _ => None,
            });
        caret.next_back().expect("no caret")
    }

    /// Lines without the invisible signs for their direction.
    fn lines(&self) -> Vec<Line> {
        let commands = self.paint();
        let texts = commands.into_iter().filter_map(|command| match command {
            PaintCommand::Text {
                position,
                text,
                size,
                ..
            } => Some(Line {
                width: self.measure.measure_style(&text, TextStyle::Body, size).x,
                text: text.replace(['\u{200e}', '\u{200f}'], ""),
                at: position,
                size,
            }),
            _ => None,
        });
        texts.collect()
    }

    fn texts(&self) -> Vec<String> {
        self.lines().into_iter().map(|line| line.text).collect()
    }

    fn cursor(&self) -> (usize, usize) {
        match &self.ui.node(self.id).unwrap().widget {
            Widget::TextArea { cursor, anchor, .. } => (*cursor, *anchor),
            _ => unreachable!(),
        }
    }

    fn text(&self) -> String {
        match &self.ui.node(self.id).unwrap().widget {
            Widget::TextArea { text, .. } => text.clone(),
            _ => unreachable!(),
        }
    }

    fn click(&mut self, at: Vec2) {
        let input = UiInput::default().with_pointer(at.x, at.y);
        for input in [input.clone().pressed(), input] {
            let measure = &self.measure;
            self.ui.update(&input, VIEW, 1.0, Edges::ZERO, measure, 0.5);
        }
    }
}

/// Lines come in the order of the text and leave out only the spaces they
/// were broken at.
fn assert_whole(text: &str, lines: &[String]) {
    let mut rest = text;
    for line in lines {
        rest = rest.trim_start_matches([' ', '\n', '　']);
        let line = line.trim_start_matches([' ', '　']);
        rest = rest
            .strip_prefix(line)
            .unwrap_or_else(|| panic!("{line:?} is not next in {rest:?}"));
    }
    assert_eq!(rest.trim(), "");
}

const SAMPLES: [&str; 7] = [
    "The quick brown fox jumps over the lazy dog, a well-known one.\n\nAnd again.",
    "これは「とても長い」文章です。次の文は、もう少し短い。",
    "مرحبا بالعالم هذا نص طويل with some English words وبعض الكلمات العربية",
    "e\u{301}a\u{308}e\u{301}a\u{308}e\u{301}a\u{308}e\u{301}a\u{308}e\u{301}a\u{308}e\u{301}a\u{308}",
    "👩‍👩‍👧👩‍👩‍👧👩‍👩‍👧👩‍👩‍👧👩‍👩‍👧👩‍👩‍👧👩‍👩‍👧 fin",
    "नमस्ते दुनिया यह एक लंबा पाठ है क्षत्रियक्षत्रियक्षत्रियक्षत्रिय",
    "Donaudampfschifffahrtsgesellschaftskapitänsmützenabzeichen",
];

#[test]
fn every_line_fits_and_no_character_is_split() {
    for text in SAMPLES {
        for width in [40.0, 75.0, 130.0, 260.0, 700.0] {
            let area = Area::new(text, width);
            let lines = area.lines();
            assert_whole(text, &area.texts());
            let inner = area.ui.rect(area.id).unwrap().width
                - 2.0 * (lines[0].at.x - area.ui.rect(area.id).unwrap().x);
            for line in &lines {
                let one = quasar_text::grapheme_starts(line.text.trim()).count() <= 1;
                assert!(
                    one || line.width <= inner + 0.01,
                    "{line:?} is wider than {inner}"
                );
            }
            // Where lines start, characters start.
            let starts: Vec<usize> = quasar_text::grapheme_starts(text).collect();
            let mut at = 0;
            for line in lines.iter().filter(|line| !line.text.is_empty()) {
                at += text[at..].find(&line.text).unwrap();
                assert!(starts.contains(&at), "{line:?} starts inside a character");
                at += line.text.len();
            }
        }
    }
}

#[test]
fn lines_break_where_the_language_allows_it() {
    for width in 30..200 {
        let text = "これは「とても長い」文章です。次の文は、もう少し短い。";
        for line in Area::new(text, width as f32 * 2.0).texts() {
            assert!(!line.starts_with(['。', '、', '」']), "{line}");
            assert!(!line.ends_with('「'), "{line}");
        }
        let text = "It weighs 10\u{a0}kg and is 5\u{202f}m long.";
        let lines = Area::new(text, 70.0 + width as f32).texts();
        assert!(!lines.iter().any(|line| line.ends_with("10")), "{lines:?}");
        assert!(!lines.iter().any(|line| line.ends_with(" 5")), "{lines:?}");
    }
    let lines = Area::new("a well-known fact", 80.0).texts();
    assert_eq!(lines, ["a well-", "known", "fact"]);
}

#[test]
fn the_caret_is_where_a_click_puts_it() {
    for text in SAMPLES {
        let mut area = Area::new(text, 150.0);
        for line in area.lines() {
            for step in 0..12 {
                let x = line.at.x + line.width * step as f32 / 11.0;
                area.click(Vec2::new(x, line.at.y + line.size * 0.5));
                let caret = area.caret();
                assert!((caret.y - line.at.y).abs() < 1.0, "{line:?} at {x}");
                // The nearest place is at most half a wide character away.
                assert!((caret.x - x).abs() < line.size * 1.5, "{line:?} at {x}");
            }
        }
    }
}

#[test]
fn home_and_end_stay_on_the_line() {
    let word = "abcdefghijklmnopqrstuvwxyz";
    let mut area = Area::new(word, 80.0);
    let first = area.texts()[0].chars().count();
    assert!(first < 20);
    let top = area.caret().y;
    area.key(UiKey::End);
    let caret = area.caret();
    assert_eq!((area.cursor().0, caret.y), (first, top));
    // Again, and back to the start of the same line.
    area.key(UiKey::End);
    assert_eq!(area.cursor().0, first);
    area.key(UiKey::Home);
    assert_eq!(area.cursor().0, 0);
    // The start of the second line is the same place in the text.
    area.key(UiKey::Down);
    area.key(UiKey::Home);
    let caret = area.caret();
    assert_eq!(area.cursor().0, first);
    assert!(caret.y > top);
    // What is typed at the end of a line goes there.
    area.key(UiKey::Up);
    area.key(UiKey::End);
    area.apply(&[UiInputEvent::Text("-".into())]);
    assert_eq!(area.text().find('-'), Some(first));
}

#[test]
fn a_selection_in_two_directions_has_two_parts() {
    let text = "abc مرحبا def";
    let measure = measure();
    let spans = |from, to| measure.selection_spans(text, TextStyle::Body, 16.0, from, to);
    assert_eq!(spans(0, 3).len(), 1);
    // From inside the Latin word to inside the Arabic one, whose start is on
    // its right.
    let parts = spans(1, 6);
    assert_eq!(parts.len(), 2, "{parts:?}");
    assert!(parts[1].0 > parts[0].0 + parts[0].1 + 5.0, "{parts:?}");
    assert!(parts.iter().all(|(_, width)| *width > 0.0));
    let whole: f32 = spans(0, 13).iter().map(|(_, width)| width).sum();
    let width = measure.measure_style(text, TextStyle::Body, 16.0).x;
    assert!((whole - width).abs() < 0.5, "{whole} {width}");
}

/// A line of an Arabic paragraph runs from right to left even when it starts
/// with an English word.
#[test]
fn lines_keep_the_direction_of_their_paragraph() {
    let text = "مرحبا بالعالم English نص";
    let measure = measure();
    let caret = |text: &str, index| measure.caret_x(text, TextStyle::Body, 16.0, index).unwrap();
    // Alone, the line would put the English word on the left.
    assert!(caret("English نص", 0) < 1.0);
    let commands = (60..400).find_map(|width| {
        let area = Area::new(text, width as f32);
        let at = area.texts().iter().position(|line| line == "English نص")?;
        let commands = area.paint();
        let texts = commands.iter().filter_map(|command| match command {
            PaintCommand::Text { text, .. } => Some(text.to_string()),
            _ => None,
        });
        texts.collect::<Vec<_>>().into_iter().nth(at)
    });
    let line = commands.expect("some width breaks before the English word");
    assert_eq!(line, "\u{200f}English نص");
    assert!(caret(&line, 1) > 10.0);
    let alone = measure.measure_style("English نص", TextStyle::Body, 16.0).x;
    let shown = measure.measure_style(&line, TextStyle::Body, 16.0).x;
    assert!((alone - shown).abs() < 0.5, "the sign takes no room");
}

#[test]
fn resizing_wraps_anew_and_keeps_the_caret() {
    let mut area = Area::new(SAMPLES[0], 300.0);
    area.click(Vec2::new(60.0, 10.0));
    let (cursor, wide) = (area.cursor(), area.texts());
    for width in [60.0, 300.0] {
        let item = LayoutItem::size(Length::fixed(width), Length::fixed(1500.0));
        area.ui.set_layout_item(area.id, item).unwrap();
        area.apply(&[]);
        assert_eq!(area.texts() == wide, width == 300.0);
        assert_eq!(area.cursor(), cursor);
        assert_whole(SAMPLES[0], &area.texts());
    }
}
