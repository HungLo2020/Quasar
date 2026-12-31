//! Finding and replacing in documents of any size, without copying them.
use crate::document::Edit;
use regex_cursor::engines::meta::Regex;
use regex_cursor::regex_automata::{Anchored, util::captures::Captures};
use ropey::Rope;
use serde::{Deserialize, Serialize};
use std::ops::Range;

const MAX_PATTERN: usize = 64 * 1024;
const MAX_REPLACEMENT: usize = 16 * 1024 * 1024;

/// What to find.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Search {
    pub query: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    /// The query is a regular expression.
    pub regex: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchError {
    /// The regular expression is wrong, or the query is very long.
    BadPattern(String),
    /// The replacements would insert more than 16 MiB.
    TooLarge,
}

impl std::fmt::Display for SearchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadPattern(e) => write!(f, "cannot search for this: {e}"),
            Self::TooLarge => f.write_str("the replacements would insert more than 16 MiB"),
        }
    }
}

impl std::error::Error for SearchError {}

impl Search {
    /// Finds `query` as it is written, ignoring case.
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            ..Self::default()
        }
    }

    fn compile(&self) -> Result<Regex, SearchError> {
        if self.query.len() > MAX_PATTERN {
            return Err(SearchError::BadPattern("it is longer than 64 KiB".into()));
        }
        let mut pattern = if self.regex {
            self.query.clone()
        } else {
            regex::escape(&self.query)
        };
        if self.whole_word {
            pattern = format!(r"\b{{start-half}}(?:{pattern})\b{{end-half}}");
        }
        let flags = if self.case_sensitive { "(?m)" } else { "(?mi)" };
        Regex::new(&format!("{flags}{pattern}")).map_err(|e| {
            use std::error::Error;
            let detail = e.source().map_or_else(|| e.to_string(), |s| s.to_string());
            SearchError::BadPattern(detail)
        })
    }

    /// Every match in `range`, in order, empty ones left out. `keep_going`
    /// is asked at each match: a background search stops when it says no.
    pub fn find_all(
        &self,
        text: &Rope,
        range: Range<usize>,
        mut keep_going: impl FnMut(&Range<usize>) -> bool,
    ) -> Result<Vec<Range<usize>>, SearchError> {
        if self.query.is_empty() {
            return Ok(Vec::new());
        }
        let regex = self.compile()?;
        let mut found = Vec::new();
        for m in regex.find_iter(regex_cursor::Input::new(text).range(range)) {
            let m = m.start()..m.end();
            if m.is_empty() {
                continue;
            }
            if !keep_going(&m) {
                break;
            }
            found.push(m);
        }
        Ok(found)
    }

    /// The first match starting at or after `from`, else the first one in
    /// the text.
    pub fn find_next(&self, text: &Rope, from: usize) -> Result<Option<Range<usize>>, SearchError> {
        if self.query.is_empty() {
            return Ok(None);
        }
        let regex = self.compile()?;
        let first = |range: Range<usize>| {
            regex
                .find_iter(regex_cursor::Input::new(text).range(range))
                .map(|m| m.start()..m.end())
                .find(|m| !m.is_empty())
        };
        let from = from.min(text.len_bytes());
        Ok(first(from..text.len_bytes()).or_else(|| first(0..text.len_bytes())))
    }

    /// The last match ending at or before `to`, else the last one in the
    /// text.
    pub fn find_previous(
        &self,
        text: &Rope,
        to: usize,
    ) -> Result<Option<Range<usize>>, SearchError> {
        let all = self.find_all(text, 0..text.len_bytes(), |_| true)?;
        let before = all.partition_point(|m| m.end <= to);
        Ok(before
            .checked_sub(1)
            .map_or_else(|| all.last(), |i| all.get(i))
            .cloned())
    }

    /// The edits replacing every match in `range`. In a regular-expression
    /// search `$1` and `${name}` in `replacement` stand for its groups and
    /// `$$` for a dollar sign.
    pub fn replacements(
        &self,
        text: &Rope,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<Vec<Edit>, SearchError> {
        if self.query.is_empty() {
            return Ok(Vec::new());
        }
        let regex = self.compile()?;
        let mut edits = Vec::new();
        let mut size = 0;
        for found in regex.captures_iter(regex_cursor::Input::new(text).range(range)) {
            let Some(edit) = self.edit_of(text, &found, replacement) else {
                continue;
            };
            size += edit.text.len();
            if size > MAX_REPLACEMENT {
                return Err(SearchError::TooLarge);
            }
            edits.push(edit);
        }
        Ok(edits)
    }

    /// The edit replacing the match that is exactly `range`, or `None` when
    /// that isn't one. Only looks there, however long the text is, so it
    /// takes any match that [`find_next`](Self::find_next) returned.
    pub fn replacement(
        &self,
        text: &Rope,
        range: Range<usize>,
        replacement: &str,
    ) -> Result<Option<Edit>, SearchError> {
        if self.query.is_empty() || range.is_empty() || range.end > text.len_bytes() {
            return Ok(None);
        }
        let regex = self.compile()?;
        // To the end of the text: what follows can decide how far it goes.
        let mut input = regex_cursor::Input::new(text).range(range.start..text.len_bytes());
        input.set_anchored(Anchored::Yes);
        let edit = (regex.captures_iter(input).next())
            .filter(|found| found.get_match().is_some_and(|m| m.range() == range))
            .and_then(|found| self.edit_of(text, &found, replacement));
        match edit {
            Some(edit) if edit.text.len() > MAX_REPLACEMENT => Err(SearchError::TooLarge),
            edit => Ok(edit),
        }
    }

    /// `None` for an empty match.
    fn edit_of(&self, text: &Rope, found: &Captures, replacement: &str) -> Option<Edit> {
        let m = found.get_match().filter(|m| m.start() < m.end())?;
        let new = if self.regex {
            fill_groups(replacement, |name| {
                let group = match name.parse::<usize>() {
                    Ok(n) => found.get_group(n),
                    Err(_) => found.get_group_by_name(name),
                }?;
                Some(text.byte_slice(group.start..group.end).to_string())
            })
        } else {
            replacement.to_owned()
        };
        Some(Edit::new(m.start()..m.end(), new))
    }
}

/// `$1`, `${name}` and `$$` replaced; a group that matched nothing is empty.
fn fill_groups(replacement: &str, group: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(replacement.len());
    let mut rest = replacement;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        if let Some(after) = rest.strip_prefix('$') {
            out.push('$');
            rest = after;
        } else if let Some((name, after)) = rest
            .strip_prefix('{')
            .and_then(|r| r.split_once('}'))
            .filter(|(name, _)| !name.is_empty())
        {
            out.push_str(&group(name).unwrap_or_default());
            rest = after;
        } else {
            let end = rest
                .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .unwrap_or(rest.len());
            if end == 0 {
                out.push('$');
            } else {
                out.push_str(&group(&rest[..end]).unwrap_or_default());
                rest = &rest[end..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    fn all(s: &Search, text: &str) -> Vec<Range<usize>> {
        let rope = Rope::from_str(text);
        s.find_all(&rope, 0..rope.len_bytes(), |_| true).unwrap()
    }

    #[test]
    fn case_words_and_wrapping() {
        let text = "Spin spin SPIN spinner a.c abc";
        let mut s = Search::new("spin");
        assert_eq!(all(&s, text).len(), 4);
        s.whole_word = true;
        assert_eq!(all(&s, text).len(), 3);
        s.case_sensitive = true;
        assert_eq!(all(&s, text), [5..9]);
        assert_eq!(all(&Search::new("a.c"), text), [23..26], "not a pattern");
        assert!(all(&Search::new(""), text).is_empty());
        let rope = Rope::from_str(text);
        let s = Search::new("spin");
        assert_eq!(s.find_next(&rope, 6).unwrap(), Some(10..14));
        assert_eq!(s.find_next(&rope, 16).unwrap(), Some(0..4), "wraps");
        assert_eq!(s.find_previous(&rope, 9).unwrap(), Some(5..9));
        assert_eq!(s.find_previous(&rope, 2).unwrap(), Some(15..19), "wraps");
    }

    #[test]
    fn regular_expressions_and_groups() {
        let s = Search {
            query: r"(?P<k>\w+)=(\d+)".into(),
            regex: true,
            ..Search::default()
        };
        let rope = Rope::from_str("a=1 bc=22");
        let edits = s
            .replacements(&rope, 0..rope.len_bytes(), "$2:${k}$$$9;")
            .unwrap();
        let new: Vec<&str> = edits.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(new, ["1:a$;", "22:bc$;"]);
        let bad = Search {
            query: "(".into(),
            regex: true,
            ..Search::default()
        };
        assert!(matches!(
            bad.find_next(&rope, 0),
            Err(SearchError::BadPattern(_))
        ));
        // Lines: `^` and `$` match at every line.
        let s = Search {
            query: "^b$".into(),
            regex: true,
            ..Search::default()
        };
        assert_eq!(all(&s, "a\nb\nc"), [2..3]);
        // Matches in text stored in many pieces.
        let long = "x".repeat(100_000) + "needle" + &"y".repeat(100_000);
        assert_eq!(all(&Search::new("needle"), &long), [100_000..100_006]);
    }
}
