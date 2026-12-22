use crate::{
    Language, LineSpans, Span,
    language::{Builtin, Kind},
    lexers::{self, LineState},
};
use quasar_document::Rope;
use std::{borrow::Cow, ops::Range, sync::Arc};

/// Lines between two remembered states.
const STRIDE: usize = 32;
/// Lines longer than this many bytes (minified or generated text) stay
/// plain.
pub const LONG_LINE: usize = 64 * 1024;

#[derive(Clone)]
enum State {
    Builtin(Builtin, LineState),
    #[cfg(feature = "grammars")]
    Grammar(crate::grammars::State),
    /// The grammar failed: plain from here on.
    #[cfg(feature = "grammars")]
    Failed,
}

/// Colours lines of a text, remembering where it stood every few lines so
/// that an edit or a jump does not start again at the top.
///
/// It works when asked and on the caller's thread. [`Highlights`] keeps the
/// colours of a document that is being edited and shown.
///
/// [`Highlights`]: crate::Highlights
#[derive(Clone)]
pub struct Highlighter {
    language: Language,
    /// The state before line `i * STRIDE`.
    checkpoints: Vec<State>,
    #[cfg(feature = "grammars")]
    tokens: crate::grammars::Tokens,
}

impl std::fmt::Debug for Highlighter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Highlighter")
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

impl Highlighter {
    pub fn new(language: Language) -> Self {
        let start = match language.0 {
            Kind::Builtin(b) => State::Builtin(b, LineState::Normal),
            #[cfg(feature = "grammars")]
            Kind::Grammar(i) => State::Grammar(crate::grammars::State::new(i)),
        };
        Self {
            language,
            checkpoints: vec![start],
            #[cfg(feature = "grammars")]
            tokens: Default::default(),
        }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    /// The text changed on `line` or below it.
    pub fn invalidate(&mut self, line: usize) {
        self.checkpoints.truncate(line / STRIDE + 1);
    }

    /// The spans of `lines`. Lines above them that were not read yet are
    /// read first.
    pub fn spans(&mut self, text: &Rope, lines: Range<usize>) -> Vec<LineSpans> {
        self.spans_while(text, lines, || true)
            .expect("nothing stops it")
    }

    /// Like [`spans`](Self::spans), but stops with `None` once `keep_going`
    /// says no. What was read by then is remembered.
    pub fn spans_while(
        &mut self,
        text: &Rope,
        lines: Range<usize>,
        mut keep_going: impl FnMut() -> bool,
    ) -> Option<Vec<LineSpans>> {
        let end = lines.end.min(text.len_lines());
        let first = lines.start.min(end);
        let mut out = Vec::with_capacity(end - first);
        if first == end {
            return Some(out);
        }
        let from = (first / STRIDE).min(self.checkpoints.len() - 1);
        let mut state = self.checkpoints[from].clone();
        let empty = Arc::new(Vec::new());
        for i in from * STRIDE..end {
            if i % STRIDE == 0 {
                if i / STRIDE == self.checkpoints.len() {
                    self.checkpoints.push(state.clone());
                }
                if !keep_going() {
                    return None;
                }
            }
            let line = text.line(i);
            let spans = if line.len_bytes() > LONG_LINE {
                Vec::new()
            } else {
                let line = line
                    .as_str()
                    .map_or_else(|| Cow::Owned(line.to_string()), Cow::Borrowed);
                self.lex(&mut state, &line)
            };
            if i >= first {
                out.push(if spans.is_empty() {
                    empty.clone()
                } else {
                    Arc::new(spans)
                });
            }
        }
        Some(out)
    }

    fn lex(&mut self, state: &mut State, line: &str) -> Vec<Span> {
        match state {
            State::Builtin(language, line_state) => {
                let line = line.strip_suffix('\n').unwrap_or(line);
                let (spans, next) = lexers::lex_line(*language, line, *line_state);
                *line_state = next;
                spans
            }
            #[cfg(feature = "grammars")]
            State::Grammar(grammar) => {
                if let Some(spans) = crate::grammars::lex_line(grammar, &mut self.tokens, line) {
                    return spans;
                }
                *state = State::Failed;
                Vec::new()
            }
            #[cfg(feature = "grammars")]
            State::Failed => Vec::new(),
        }
    }
}
