//! Saved-state diffs.

use std::collections::BTreeMap;
use std::fmt;

/// First difference between two byte buffers (for example two saved chunks).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ByteDiff {
    /// Offset of the first differing byte.
    pub offset: usize,
    /// Expected length.
    pub expected_len: usize,
    /// Actual length.
    pub actual_len: usize,
    /// Number of differing bytes in the common prefix.
    pub differing: usize,
}

impl fmt::Display for ByteDiff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "first difference at byte {} ({} differing bytes; lengths {} and {})",
            self.offset, self.differing, self.expected_len, self.actual_len
        )
    }
}

/// Compares two buffers; `None` if identical.
pub fn diff_bytes(expected: &[u8], actual: &[u8]) -> Option<ByteDiff> {
    let common = expected.len().min(actual.len());
    let first = expected
        .iter()
        .zip(actual)
        .position(|(a, b)| a != b)
        .or((expected.len() != actual.len()).then_some(common))?;
    Some(ByteDiff {
        offset: first,
        expected_len: expected.len(),
        actual_len: actual.len(),
        differing: expected[..common]
            .iter()
            .zip(&actual[..common])
            .filter(|(a, b)| a != b)
            .count(),
    })
}

/// A keyed dump of game state (entity or block keys to printable values),
/// for readable saved-state diffs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StateDump {
    entries: BTreeMap<String, String>,
}

impl StateDump {
    /// An empty dump.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records `key = value`.
    pub fn insert(&mut self, key: impl Into<String>, value: impl fmt::Debug) {
        self.entries.insert(key.into(), format!("{value:?}"));
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the dump is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Lines describing every difference (missing, extra, changed), sorted
    /// by key; empty when the dumps match.
    pub fn diff(&self, actual: &StateDump) -> Vec<String> {
        let mut out = Vec::new();
        for (k, v) in &self.entries {
            match actual.entries.get(k) {
                None => out.push(format!("- {k} = {v}")),
                Some(a) if a != v => out.push(format!("~ {k}: {v} -> {a}")),
                _ => {}
            }
        }
        for (k, v) in &actual.entries {
            if !self.entries.contains_key(k) {
                out.push(format!("+ {k} = {v}"));
            }
        }
        out
    }
}
