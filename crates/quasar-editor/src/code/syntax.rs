//! Syntax colouring for the code editor: small hand-written lexers for
//! Rust, TOML, JSON, WGSL and Markdown that colour one line at a time and
//! carry the state between lines (block comments, raw strings, multi-line
//! strings), so an edit only relexes from the edited line to the last
//! line on screen.
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// A token's colour class.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Token {
    Plain,
    Keyword,
    /// Type names (capitalised in Rust, built-in types).
    Type,
    Function,
    Macro,
    String,
    Escape,
    Number,
    Comment,
    DocComment,
    Attribute,
    Lifetime,
    Operator,
    Punctuation,
    /// `true`, `false`, `None`, `Self`, constants in capitals.
    Constant,
    /// TOML keys, JSON object keys.
    Property,
    /// TOML tables, Markdown headings.
    Heading,
    /// Markdown emphasis and inline code.
    Emphasis,
}

/// A coloured run within a line, in `char` columns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub cols: Range<usize>,
    pub token: Token,
}

/// The languages the editor colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Rust,
    Toml,
    Json,
    Wgsl,
    Markdown,
    Plain,
}

impl Language {
    /// By file extension.
    pub fn for_path(path: &std::path::Path) -> Self {
        match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
            "rs" => Self::Rust,
            "toml" => Self::Toml,
            "json" | "tmj" => Self::Json,
            "wgsl" => Self::Wgsl,
            "md" => Self::Markdown,
            _ => Self::Plain,
        }
    }

    /// The line comment prefix, for toggling comments.
    pub fn line_comment(self) -> Option<&'static str> {
        match self {
            Self::Rust | Self::Wgsl => Some("//"),
            Self::Toml => Some("#"),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Toml => "TOML",
            Self::Json => "JSON",
            Self::Wgsl => "WGSL",
            Self::Markdown => "Markdown",
            Self::Plain => "Plain text",
        }
    }
}

/// Lexer state at a line's start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LineState {
    #[default]
    Normal,
    /// Inside a (nested) block comment.
    Block { depth: u8, doc: bool },
    /// Inside a Rust raw string with this many `#`s.
    Raw(u8),
    /// Inside a string that continues on the next line.
    Str,
    /// Inside a TOML multi-line string (`"""` or `'''`).
    Multi(char),
    /// Inside a Markdown code fence.
    Fence,
}

const RUST_KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
    "return", "static", "struct", "super", "trait", "type", "union", "unsafe", "use", "where",
    "while", "yield", "gen", "try",
];
const RUST_CONSTANTS: &[&str] = &["true", "false", "self", "Self", "None", "Some", "Ok", "Err"];
const RUST_TYPES: &[&str] = &[
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "bool", "char", "str",
];
const WGSL_KEYWORDS: &[&str] = &[
    "alias",
    "break",
    "case",
    "const",
    "const_assert",
    "continue",
    "continuing",
    "default",
    "diagnostic",
    "discard",
    "else",
    "enable",
    "fn",
    "for",
    "if",
    "let",
    "loop",
    "override",
    "requires",
    "return",
    "struct",
    "switch",
    "var",
    "while",
    "uniform",
    "storage",
    "read",
    "read_write",
    "write",
    "function",
    "private",
    "workgroup",
];
const WGSL_TYPES: &[&str] = &[
    "bool",
    "f16",
    "f32",
    "i32",
    "u32",
    "vec2",
    "vec3",
    "vec4",
    "vec2f",
    "vec3f",
    "vec4f",
    "vec2i",
    "vec3i",
    "vec4i",
    "vec2u",
    "vec3u",
    "vec4u",
    "mat2x2",
    "mat3x3",
    "mat4x4",
    "mat2x2f",
    "mat3x3f",
    "mat4x4f",
    "array",
    "atomic",
    "ptr",
    "sampler",
    "sampler_comparison",
    "texture_2d",
    "texture_3d",
    "texture_cube",
    "texture_2d_array",
    "texture_depth_2d",
    "texture_storage_2d",
];

/// Lexes one line starting in `state`; returns its spans (gaps are
/// plain) and the state at the next line's start.
pub fn lex_line(lang: Language, line: &str, state: LineState) -> (Vec<Span>, LineState) {
    let chars: Vec<char> = line.chars().collect();
    let mut l = Lexer {
        c: &chars,
        i: 0,
        out: Vec::new(),
    };
    let state = match lang {
        Language::Rust => l.c_like(state, true),
        Language::Wgsl => l.c_like(state, false),
        Language::Toml => l.toml(state),
        Language::Json => {
            l.json();
            LineState::Normal
        }
        Language::Markdown => l.markdown(state),
        Language::Plain => LineState::Normal,
    };
    (l.out, state)
}

struct Lexer<'a> {
    c: &'a [char],
    i: usize,
    out: Vec<Span>,
}

impl Lexer<'_> {
    fn peek(&self, k: usize) -> Option<char> {
        self.c.get(self.i + k).copied()
    }

    fn push(&mut self, from: usize, token: Token) {
        if self.i > from {
            if let Some(last) = self.out.last_mut()
                && last.token == token
                && last.cols.end == from
            {
                last.cols.end = self.i;
                return;
            }
            self.out.push(Span {
                cols: from..self.i,
                token,
            });
        }
    }

    fn starts_with(&self, s: &str) -> bool {
        s.chars()
            .enumerate()
            .all(|(k, ch)| self.peek(k) == Some(ch))
    }

    fn ident(&mut self) -> String {
        let from = self.i;
        while self
            .peek(0)
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
        {
            self.i += 1;
        }
        self.c[from..self.i].iter().collect()
    }

    /// Continues a block comment; returns the state after the line.
    fn block(&mut self, mut depth: u8, doc: bool) -> LineState {
        let from = self.i;
        let token = if doc {
            Token::DocComment
        } else {
            Token::Comment
        };
        while self.i < self.c.len() {
            if self.starts_with("*/") {
                self.i += 2;
                depth -= 1;
                if depth == 0 {
                    self.push(from, token);
                    return LineState::Normal;
                }
            } else if self.starts_with("/*") {
                self.i += 2;
                depth = depth.saturating_add(1);
            } else {
                self.i += 1;
            }
        }
        self.push(from, token);
        LineState::Block { depth, doc }
    }

    /// Continues a string after its opening quote; `raw` is the `#` count
    /// of a raw string. Returns whether it closed.
    fn string(&mut self, quote: char, raw: Option<u8>) -> bool {
        let mut from = self.i;
        while let Some(c) = self.peek(0) {
            if raw.is_none() && c == '\\' {
                self.push(from, Token::String);
                let e = self.i;
                self.i = (self.i + 2).min(self.c.len());
                self.push(e, Token::Escape);
                from = self.i;
                continue;
            }
            self.i += 1;
            if c == quote {
                let hashes = raw.unwrap_or(0) as usize;
                if (0..hashes).all(|k| self.peek(k) == Some('#')) {
                    self.i += hashes;
                    self.push(from, Token::String);
                    return true;
                }
            }
        }
        self.push(from, Token::String);
        false
    }

    fn number(&mut self) {
        let from = self.i;
        while self
            .peek(0)
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        {
            // `1..2` is a range, not a number with two dots.
            if self.peek(0) == Some('.')
                && (self.peek(1) == Some('.') || !self.peek(1).is_some_and(|c| c.is_ascii_digit()))
            {
                break;
            }
            self.i += 1;
        }
        self.push(from, Token::Number);
    }

    fn c_like(&mut self, state: LineState, rust: bool) -> LineState {
        match state {
            LineState::Block { depth, doc } => {
                if let s @ LineState::Block { .. } = self.block(depth, doc) {
                    return s;
                }
            }
            LineState::Raw(h) if !self.string('"', Some(h)) => return LineState::Raw(h),
            LineState::Str if !self.string('"', None) => return LineState::Str,
            _ => {}
        }
        let mut after_fn = false;
        while let Some(c) = self.peek(0) {
            let from = self.i;
            if c.is_whitespace() {
                self.i += 1;
                continue;
            }
            let was_after_fn = std::mem::take(&mut after_fn);
            if self.starts_with("//") {
                let doc =
                    self.starts_with("///") && !self.starts_with("////") || self.starts_with("//!");
                self.i = self.c.len();
                self.push(
                    from,
                    if doc {
                        Token::DocComment
                    } else {
                        Token::Comment
                    },
                );
            } else if self.starts_with("/*") {
                let doc =
                    self.starts_with("/**") && !self.starts_with("/**/") || self.starts_with("/*!");
                self.i += 2;
                if let s @ LineState::Block { .. } = self.block(1, doc) {
                    // `block` pushed from after the opener; widen it.
                    if let Some(last) = self.out.last_mut() {
                        last.cols.start = from;
                    }
                    return s;
                }
                if let Some(last) = self.out.last_mut() {
                    last.cols.start = from;
                }
            } else if rust && c == '#' && matches!(self.peek(1), Some('[') | Some('!')) {
                // Attribute up to its closing bracket.
                let mut depth = 0;
                while let Some(ch) = self.peek(0) {
                    self.i += 1;
                    match ch {
                        '[' => depth += 1,
                        ']' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                self.push(from, Token::Attribute);
            } else if rust && (c == 'r' || c == 'b' || c == 'c') && self.raw_prefix().is_some() {
                let (skip, hashes) = self.raw_prefix().expect("checked");
                self.i += skip;
                self.push(from, Token::String);
                if !self.string('"', Some(hashes)) {
                    return LineState::Raw(hashes);
                }
            } else if c == '"' || (rust && (c == 'b' || c == 'c') && self.peek(1) == Some('"')) {
                self.i += if c == '"' { 1 } else { 2 };
                self.push(from, Token::String);
                if !self.string('"', None) {
                    return LineState::Str;
                }
            } else if rust && c == '\'' {
                // A char literal or a lifetime.
                if self.peek(1) == Some('\\') || self.peek(2) == Some('\'') {
                    self.i += 1;
                    self.push(from, Token::String);
                    self.string('\'', None);
                } else {
                    self.i += 1;
                    self.ident();
                    self.push(from, Token::Lifetime);
                }
            } else if c.is_ascii_digit() {
                self.number();
            } else if c.is_alphabetic() || c == '_' {
                let word = self.ident();
                let token = if rust && self.peek(0) == Some('!') && self.peek(1) != Some('=') {
                    self.i += 1;
                    Token::Macro
                } else if rust && RUST_KEYWORDS.contains(&word.as_str())
                    || !rust && WGSL_KEYWORDS.contains(&word.as_str())
                {
                    Token::Keyword
                } else if rust && RUST_CONSTANTS.contains(&word.as_str())
                    || !rust && (word == "true" || word == "false")
                {
                    Token::Constant
                } else if rust && RUST_TYPES.contains(&word.as_str())
                    || !rust && WGSL_TYPES.contains(&word.as_str())
                {
                    Token::Type
                } else if word
                    .chars()
                    .all(|c| c.is_uppercase() || c == '_' || c.is_ascii_digit())
                    && word.chars().any(char::is_uppercase)
                    && word.chars().count() > 1
                {
                    Token::Constant
                } else if word.starts_with(char::is_uppercase) {
                    Token::Type
                } else if was_after_fn
                    || self.next_non_space() == Some('(')
                    || self.starts_with("::<")
                {
                    Token::Function
                } else {
                    Token::Plain
                };
                after_fn = word == "fn";
                self.push(from, token);
            } else if "+-*/%=<>!&|^~?".contains(c) {
                self.i += 1;
                self.push(from, Token::Operator);
            } else if "(){}[];,.:@".contains(c) {
                self.i += 1;
                self.push(from, Token::Punctuation);
            } else {
                self.i += 1;
            }
        }
        LineState::Normal
    }

    fn next_non_space(&self) -> Option<char> {
        self.c[self.i..]
            .iter()
            .copied()
            .find(|c| !c.is_whitespace())
    }

    /// `r"`, `r#"`, `br"`, `cr##"` and so on: (chars before the quote
    /// including it, number of `#`s).
    fn raw_prefix(&self) -> Option<(usize, u8)> {
        let mut k = 0;
        if matches!(self.peek(0), Some('b') | Some('c')) {
            k += 1;
        }
        if self.peek(k) != Some('r') {
            return None;
        }
        // Not part of a longer identifier.
        if self.i > 0 && self.c[self.i - 1].is_alphanumeric() {
            return None;
        }
        k += 1;
        let mut hashes = 0u8;
        while self.peek(k) == Some('#') {
            hashes = hashes.saturating_add(1);
            k += 1;
        }
        (self.peek(k) == Some('"')).then_some((k + 1, hashes))
    }

    fn toml(&mut self, state: LineState) -> LineState {
        if let LineState::Multi(q) = state {
            let delim: String = std::iter::repeat_n(q, 3).collect();
            let from = self.i;
            while self.i < self.c.len() && !self.starts_with(&delim) {
                self.i += 1;
            }
            if self.i >= self.c.len() {
                self.push(from, Token::String);
                return state;
            }
            self.i += 3;
            self.push(from, Token::String);
        }
        // A table header or a key at the line start.
        let first = self.c.iter().position(|c| !c.is_whitespace());
        if state == LineState::Normal
            && let Some(f) = first
            && self.c[f] == '['
        {
            self.i = f;
            let from = self.i;
            while self.peek(0).is_some_and(|c| c != '#') {
                self.i += 1;
            }
            self.push(from, Token::Heading);
        }
        // `expect_key`: a bare word or quoted string here is a key (line
        // start, after `{` or after `,` inside an inline table).
        let mut expect_key = matches!(state, LineState::Normal) && self.i == 0;
        let mut nest: Vec<char> = Vec::new();
        while let Some(c) = self.peek(0) {
            let from = self.i;
            if c.is_whitespace() {
                self.i += 1;
            } else if c == '#' {
                self.i = self.c.len();
                self.push(from, Token::Comment);
            } else if self.starts_with("\"\"\"") || self.starts_with("'''") {
                self.i += 3;
                let delim: String = std::iter::repeat_n(c, 3).collect();
                while self.i < self.c.len() && !self.starts_with(&delim) {
                    self.i += 1;
                }
                if self.i >= self.c.len() {
                    self.push(from, Token::String);
                    return LineState::Multi(c);
                }
                self.i += 3;
                self.push(from, Token::String);
            } else if c == '"' || c == '\'' {
                self.i += 1;
                let before = self.out.len();
                if c == '"' {
                    self.string('"', None);
                } else {
                    while self.peek(0).is_some_and(|x| x != '\'') {
                        self.i += 1;
                    }
                    self.i = (self.i + 1).min(self.c.len());
                }
                self.out.truncate(before);
                self.push(
                    from,
                    if expect_key {
                        Token::Property
                    } else {
                        Token::String
                    },
                );
            } else if c == '=' {
                expect_key = false;
                self.i += 1;
                self.push(from, Token::Operator);
            } else if expect_key && (c.is_alphanumeric() || c == '_' || c == '-') {
                while self
                    .peek(0)
                    .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '-')
                {
                    self.i += 1;
                }
                self.push(from, Token::Property);
            } else if c.is_ascii_digit()
                || (c == '-' || c == '+') && self.peek(1).is_some_and(|d| d.is_ascii_digit())
            {
                self.i += 1;
                while self
                    .peek(0)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || "_.:-+".contains(c))
                {
                    self.i += 1;
                }
                self.push(from, Token::Number);
            } else if c.is_alphabetic() {
                let w = self.ident();
                let token = if matches!(w.as_str(), "true" | "false" | "inf" | "nan") {
                    Token::Constant
                } else {
                    Token::Plain
                };
                self.push(from, token);
            } else {
                match c {
                    '{' => {
                        nest.push('{');
                        expect_key = true;
                    }
                    '[' => nest.push('['),
                    '}' | ']' => {
                        nest.pop();
                    }
                    ',' => expect_key = nest.last() == Some(&'{'),
                    '.' => {}
                    _ => {}
                }
                self.i += 1;
                self.push(from, Token::Punctuation);
            }
        }
        LineState::Normal
    }

    fn json(&mut self) {
        while let Some(c) = self.peek(0) {
            let from = self.i;
            if c == '"' {
                self.i += 1;
                self.string('"', None);
                // A key when followed by `:`.
                let key = self.next_non_space() == Some(':');
                if let Some(last) = self.out.last_mut()
                    && last.cols.end == self.i
                {
                    last.cols.start = from;
                    if key {
                        last.token = Token::Property;
                    }
                }
                if key {
                    // Escapes inside a key stay key-coloured.
                    for s in self.out.iter_mut().rev() {
                        if s.cols.start < from {
                            break;
                        }
                        s.token = Token::Property;
                    }
                }
            } else if c == '-' || c.is_ascii_digit() {
                self.i += 1;
                while self
                    .peek(0)
                    .is_some_and(|c| c.is_ascii_digit() || "eE.+-".contains(c))
                {
                    self.i += 1;
                }
                self.push(from, Token::Number);
            } else if c.is_alphabetic() {
                self.ident();
                self.push(from, Token::Constant);
            } else if "{}[]:,".contains(c) {
                self.i += 1;
                self.push(from, Token::Punctuation);
            } else {
                self.i += 1;
            }
        }
    }

    fn markdown(&mut self, state: LineState) -> LineState {
        let trimmed: String = self.c.iter().collect::<String>().trim_start().to_owned();
        if trimmed.starts_with("```") {
            self.i = self.c.len();
            self.push(0, Token::Emphasis);
            return if state == LineState::Fence {
                LineState::Normal
            } else {
                LineState::Fence
            };
        }
        if state == LineState::Fence {
            self.i = self.c.len();
            self.push(0, Token::String);
            return state;
        }
        if trimmed.starts_with('#') {
            self.i = self.c.len();
            self.push(0, Token::Heading);
            return LineState::Normal;
        }
        while let Some(c) = self.peek(0) {
            let from = self.i;
            if c == '`' {
                self.i += 1;
                while self.peek(0).is_some_and(|c| c != '`') {
                    self.i += 1;
                }
                self.i = (self.i + 1).min(self.c.len());
                self.push(from, Token::String);
            } else if (c == '*' || c == '_') && self.peek(1).is_some_and(|n| !n.is_whitespace()) {
                self.i += 1;
                let double = self.peek(0) == Some(c);
                if double {
                    self.i += 1;
                }
                while self.peek(0).is_some_and(|x| x != c) {
                    self.i += 1;
                }
                self.i = (self.i + if double { 2 } else { 1 }).min(self.c.len());
                self.push(from, Token::Emphasis);
            } else if c == '[' {
                while self.peek(0).is_some_and(|x| x != ']') {
                    self.i += 1;
                }
                self.i = (self.i + 1).min(self.c.len());
                self.push(from, Token::Function);
            } else {
                self.i += 1;
            }
        }
        LineState::Normal
    }
}

/// Colours a buffer incrementally: lines before the first edited line
/// keep their spans.
#[derive(Clone, Debug)]
pub struct Highlighter {
    pub lang: Language,
    /// (spans, state at the next line's start) for each lexed line.
    lines: Vec<(Vec<Span>, LineState)>,
}

impl Highlighter {
    pub fn new(lang: Language) -> Self {
        Self {
            lang,
            lines: Vec::new(),
        }
    }

    /// Forgets lines from `line` on (after an edit there).
    pub fn invalidate(&mut self, line: usize) {
        self.lines.truncate(line);
    }

    /// Lexes up to line `to` (exclusive) of `lines`.
    pub fn ensure(&mut self, lines: &[String], to: usize) {
        let to = to.min(lines.len());
        while self.lines.len() < to {
            let i = self.lines.len();
            let state = self.lines.last().map_or(LineState::Normal, |(_, s)| *s);
            self.lines.push(lex_line(self.lang, &lines[i], state));
        }
    }

    /// The spans of line `i` (call [`Highlighter::ensure`] first).
    pub fn spans(&self, i: usize) -> &[Span] {
        self.lines.get(i).map_or(&[], |(s, _)| s.as_slice())
    }

    /// The token at a column (for tests and hover colouring).
    pub fn token_at(&self, line: usize, col: usize) -> Token {
        self.spans(line)
            .iter()
            .find(|s| s.cols.contains(&col))
            .map_or(Token::Plain, |s| s.token)
    }

    pub fn lexed_lines(&self) -> usize {
        self.lines.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(lang: Language, text: &str) -> Vec<(String, Token)> {
        let mut state = LineState::Normal;
        let mut out = Vec::new();
        for line in text.split('\n') {
            let (spans, next) = lex_line(lang, line, state);
            let chars: Vec<char> = line.chars().collect();
            for s in spans {
                out.push((chars[s.cols.clone()].iter().collect(), s.token));
            }
            state = next;
        }
        out
    }

    fn has(t: &[(String, Token)], text: &str, token: Token) -> bool {
        t.iter().any(|(s, k)| s == text && *k == token)
    }

    #[test]
    fn rust() {
        let t = tokens(
            Language::Rust,
            "/// Docs\n#[derive(Debug)]\npub struct Spin { speed: f32 }\nfn spin<'a>(x: &'a str) -> u32 { println!(\"hi\\n{x}\"); let c = 'c'; 0x1F + 2.5 }\nconst MAX: u8 = 3;",
        );
        assert!(has(&t, "/// Docs", Token::DocComment));
        assert!(has(&t, "#[derive(Debug)]", Token::Attribute));
        assert!(has(&t, "pub", Token::Keyword));
        assert!(has(&t, "Spin", Token::Type));
        assert!(has(&t, "f32", Token::Type));
        assert!(has(&t, "spin", Token::Function));
        assert!(has(&t, "'a", Token::Lifetime));
        assert!(has(&t, "println!", Token::Macro));
        assert!(has(&t, "\\n", Token::Escape));
        assert!(has(&t, "'c'", Token::String));
        assert!(has(&t, "0x1F", Token::Number));
        assert!(has(&t, "2.5", Token::Number));
        assert!(has(&t, "MAX", Token::Constant));
    }

    #[test]
    fn rust_multiline_states() {
        let t = tokens(
            Language::Rust,
            "let s = r#\"one\n\"two\"\nthree\"#; /* a /* nested\n */ still */ x",
        );
        assert!(has(&t, "\"two\"", Token::String));
        assert!(
            t.iter()
                .any(|(s, k)| s.starts_with("three") && *k == Token::String)
        );
        assert!(has(&t, " */ still */", Token::Comment));
        assert!(has(&t, "x", Token::Plain) || !t.iter().any(|(s, _)| s == "x"));
    }

    #[test]
    fn toml_and_json() {
        let t = tokens(
            Language::Toml,
            "[workspace]\nmembers = [\"game\"] # comment\nquasar = { git = \"x\", default-features = false }",
        );
        assert!(has(&t, "[workspace]", Token::Heading));
        assert!(has(&t, "members", Token::Property));
        assert!(has(&t, "\"game\"", Token::String));
        assert!(has(&t, "# comment", Token::Comment));
        assert!(has(&t, "git", Token::Property));
        assert!(has(&t, "default-features", Token::Property));
        assert!(has(&t, "false", Token::Constant));
        let j = tokens(
            Language::Json,
            "{\"id\": \"coin\", \"speed\": 1.5, \"on\": true}",
        );
        assert!(has(&j, "\"id\"", Token::Property));
        assert!(has(&j, "\"coin\"", Token::String));
        assert!(has(&j, "1.5", Token::Number));
        assert!(has(&j, "true", Token::Constant));
    }

    #[test]
    fn wgsl_and_markdown() {
        let w = tokens(
            Language::Wgsl,
            "@fragment fn fs(@location(0) c: vec4f) -> vec4f { return c; }",
        );
        assert!(has(&w, "fn", Token::Keyword));
        assert!(has(&w, "vec4f", Token::Type));
        let m = tokens(
            Language::Markdown,
            "# Title\nsome `code` and **bold**\n```\nfn x\n```",
        );
        assert!(has(&m, "# Title", Token::Heading));
        assert!(has(&m, "`code`", Token::String));
        assert!(has(&m, "**bold**", Token::Emphasis));
        assert!(has(&m, "fn x", Token::String));
    }

    #[test]
    fn highlighter_is_incremental() {
        let lines: Vec<String> = "a\n/* b\nc */\nd".split('\n').map(str::to_owned).collect();
        let mut h = Highlighter::new(Language::Rust);
        h.ensure(&lines, 4);
        assert_eq!(h.token_at(2, 0), Token::Comment);
        assert_eq!(h.token_at(3, 0), Token::Plain);
        let mut lines = lines;
        lines[1] = "b".into();
        h.invalidate(1);
        h.ensure(&lines, 4);
        assert_eq!(h.token_at(2, 0), Token::Plain);
        assert_eq!(h.lexed_lines(), 4);
    }
}
