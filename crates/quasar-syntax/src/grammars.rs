//! About 200 more languages: syntect's parser with the grammars bat uses.
//! Their scopes (`keyword.control.rust`) become [`Token`]s.
use crate::{Language, Span, Token, language::Kind};
use std::{collections::HashMap, sync::OnceLock};
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

fn set() -> &'static SyntaxSet {
    static SET: OnceLock<SyntaxSet> = OnceLock::new();
    SET.get_or_init(two_face::syntax::extra_newlines)
}

fn language(found: &SyntaxReference) -> Option<Language> {
    let i = set()
        .syntaxes()
        .iter()
        .position(|s| std::ptr::eq(s, found))?;
    if found.name == "Plain Text" {
        return Some(Language::PLAIN);
    }
    Some(Language(Kind::Grammar(u16::try_from(i).ok()?)))
}

pub(crate) fn all() -> impl Iterator<Item = Language> {
    set()
        .syntaxes()
        .iter()
        .filter(|s| !s.hidden && s.name != "Plain Text")
        .filter_map(language)
}

pub(crate) fn by_name(name: &str) -> Option<Language> {
    set()
        .syntaxes()
        .iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .and_then(language)
}

/// Whole names first (Makefile, .bashrc), then extensions.
pub(crate) fn by_file(name: &str, extension: &str) -> Option<Language> {
    let set = set();
    set.find_syntax_by_extension(name)
        .or_else(|| set.find_syntax_by_extension(extension))
        .and_then(language)
}

pub(crate) fn by_first_line(line: &str) -> Option<Language> {
    set().find_syntax_by_first_line(line).and_then(language)
}

pub(crate) fn name(i: u16) -> &'static str {
    &set().syntaxes()[usize::from(i)].name
}

/// Where the parser stands at a line's start.
#[derive(Clone)]
pub(crate) struct State {
    parse: ParseState,
    stack: ScopeStack,
}

impl State {
    pub(crate) fn new(i: u16) -> Self {
        Self {
            parse: ParseState::new(&set().syntaxes()[usize::from(i)]),
            stack: ScopeStack::new(),
        }
    }
}

/// Which token each scope is, looked up once per scope.
#[derive(Clone, Debug, Default)]
pub(crate) struct Tokens(HashMap<Scope, Option<Token>>);

impl Tokens {
    /// The token of the innermost scope that means one.
    fn of(&mut self, stack: &ScopeStack) -> Token {
        stack
            .scopes
            .iter()
            .rev()
            .find_map(|scope| *self.0.entry(*scope).or_insert_with(|| token(*scope)))
            .unwrap_or(Token::Plain)
    }
}

fn token(scope: Scope) -> Option<Token> {
    /// The longest matching prefix wins.
    const RULES: &[(&str, Token)] = &[
        ("comment", Token::Comment),
        ("comment.block.documentation", Token::DocComment),
        ("comment.line.documentation", Token::DocComment),
        ("constant", Token::Constant),
        ("constant.character.escape", Token::Escape),
        ("constant.numeric", Token::Number),
        ("constant.other.color", Token::Number),
        ("entity.name.function", Token::Function),
        ("entity.name.section", Token::Heading),
        ("entity.name.tag", Token::Tag),
        ("entity.name.tag.yaml", Token::Property),
        ("entity.name.tag.toml", Token::Property),
        ("entity.name.tag.localname", Token::Tag),
        ("entity.name.macro", Token::Macro),
        ("entity.name.label", Token::Constant),
        ("entity.name", Token::Type),
        ("entity.other.inherited-class", Token::Type),
        ("entity.other.attribute-name", Token::Attribute),
        ("keyword", Token::Keyword),
        ("keyword.operator", Token::Operator),
        ("keyword.operator.word", Token::Keyword),
        ("keyword.other.unit", Token::Number),
        ("markup.bold", Token::Emphasis),
        ("markup.italic", Token::Emphasis),
        ("markup.heading", Token::Heading),
        ("markup.raw", Token::String),
        ("markup.inserted", Token::Inserted),
        ("markup.deleted", Token::Deleted),
        ("markup.underline.link", Token::Function),
        ("meta.annotation", Token::Attribute),
        ("meta.diff.header", Token::Heading),
        ("punctuation", Token::Punctuation),
        ("punctuation.definition.comment", Token::Comment),
        ("punctuation.definition.deleted", Token::Deleted),
        ("punctuation.definition.from-file", Token::Heading),
        ("punctuation.definition.inserted", Token::Inserted),
        ("punctuation.definition.to-file", Token::Heading),
        ("punctuation.definition.string", Token::String),
        ("punctuation.definition.variable", Token::Property),
        ("storage", Token::Keyword),
        ("storage.type.c", Token::Type),
        ("storage.type.c++", Token::Type),
        ("storage.type.go", Token::Type),
        ("storage.type.numeric", Token::Type),
        ("storage.type.primitive", Token::Type),
        ("string", Token::String),
        ("support.class", Token::Type),
        ("support.constant", Token::Constant),
        ("support.function", Token::Function),
        ("support.macro", Token::Macro),
        ("support.type", Token::Type),
        ("support.type.property-name", Token::Property),
        ("variable.annotation", Token::Attribute),
        ("variable.function", Token::Function),
        ("variable.language", Token::Constant),
        ("variable.other.member", Token::Property),
        ("variable.other.readwrite.shell", Token::Property),
    ];
    static SCOPES: OnceLock<Vec<(Scope, Token)>> = OnceLock::new();
    SCOPES
        .get_or_init(|| {
            RULES
                .iter()
                .map(|(s, t)| (Scope::new(s).expect("a scope"), *t))
                .collect()
        })
        .iter()
        .filter(|(rule, _)| rule.is_prefix_of(scope))
        .max_by_key(|(rule, _)| rule.len())
        .map(|(_, t)| *t)
}

/// Colours a line, given with its line break. `None` when the grammar
/// fails, which leaves the rest of the text plain.
pub(crate) fn lex_line(state: &mut State, tokens: &mut Tokens, line: &str) -> Option<Vec<Span>> {
    let ops = state.parse.parse_line(line, set()).ok()?;
    let content = line.trim_end_matches('\n').len();
    let mut spans: Vec<Span> = Vec::new();
    let mut at = 0;
    let mut push = |from: usize, to: usize, token: Token| {
        let to = to.min(content);
        if from >= to || token == Token::Plain {
            return;
        }
        match spans.last_mut() {
            Some(last) if last.end == from as u32 && last.token == token => last.end = to as u32,
            _ => spans.push(Span {
                start: from as u32,
                end: to as u32,
                token,
            }),
        }
    };
    for (i, op) in ops {
        if i > at {
            push(at, i, tokens.of(&state.stack));
            at = i;
        }
        state.stack.apply(&op).ok()?;
    }
    push(at, content, tokens.of(&state.stack));
    Some(spans)
}
