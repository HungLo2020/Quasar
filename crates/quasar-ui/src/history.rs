//! Undo and redo inside one text field.
//!
//! Every [`Widget::TextInput`](crate::Widget::TextInput),
//! [`Widget::TextArea`](crate::Widget::TextArea) and
//! [`LineEditor`](crate::LineEditor) keeps its own short history. It holds
//! what each edit took out and put in, never copies of the whole text, and
//! drops its oldest steps at the [`HistoryLimits`].
//!
//! A history knows the text it belongs to. When something else changed that
//! text, the steps no longer fit and are dropped.
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};

/// Typing without spaces, as in Japanese, starts a new step after this many
/// characters.
const LONGEST_RUN: usize = 40;

/// How much a text field remembers for undo.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryLimits {
    /// Steps kept, undone ones included.
    pub steps: usize,
    /// Bytes of text kept in all steps together. An edit larger than this
    /// can't be undone.
    pub bytes: usize,
}

impl HistoryLimits {
    /// 200 steps and 256 KiB.
    pub const DEFAULT: Self = Self {
        steps: 200,
        bytes: 256 * 1024,
    };
    /// Remembers nothing, for secrets.
    pub const NONE: Self = Self { steps: 0, bytes: 0 };
}

impl Default for HistoryLimits {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The cursor and the other end of the selection, in characters.
pub(crate) type Carets = (usize, usize);

/// What made an edit, which decides whether it joins the step before it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum EditKind {
    /// Letters typed one after another make one step for each word.
    Typing,
    /// Backspace or Delete, one character at a time.
    Erasing,
    /// A step of its own: cut, paste, a deleted word or selection.
    Whole,
}

/// One edit: at byte `at`, `removed` became `inserted`.
#[derive(Clone, Debug)]
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    before: Carets,
    after: Carets,
    kind: EditKind,
}

impl Step {
    fn bytes(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }

    /// Takes in `next` when a person would call both one edit.
    fn join(&mut self, next: &Step) -> bool {
        if self.kind != next.kind || self.after != next.before {
            return false;
        }
        match next.kind {
            EditKind::Whole => return false,
            EditKind::Typing => {
                let new_word = self.inserted.ends_with(char::is_whitespace)
                    && !next.inserted.starts_with(char::is_whitespace);
                if !next.removed.is_empty()
                    || self.at + self.inserted.len() != next.at
                    || new_word
                    || next.inserted.contains('\n')
                    || self.inserted.chars().count() >= LONGEST_RUN
                {
                    return false;
                }
                self.inserted.push_str(&next.inserted);
            }
            EditKind::Erasing => {
                if next.at + next.removed.len() == self.at {
                    self.removed.insert_str(0, &next.removed);
                    self.at = next.at;
                } else if next.at == self.at {
                    self.removed.push_str(&next.removed);
                } else {
                    return false;
                }
            }
        }
        self.after = next.after;
        true
    }
}

/// The edits of one text field.
#[derive(Clone, Debug, Default)]
pub(crate) struct TextHistory {
    limits: HistoryLimits,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    bytes: usize,
    /// The next edit starts a new step.
    sealed: bool,
    /// Fingerprint of the text after the newest step.
    stamp: u64,
}

fn fingerprint(text: &str) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

impl TextHistory {
    pub fn set_limits(&mut self, limits: HistoryLimits) {
        self.limits = limits;
        self.trim();
    }

    /// Goes on with the steps of `old`, within its own limits.
    pub fn take_over(&mut self, old: &Self) {
        let limits = self.limits;
        *self = old.clone();
        self.set_limits(limits);
    }

    pub fn is_empty(&self) -> bool {
        self.undo.is_empty() && self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo = VecDeque::new();
        self.redo = Vec::new();
        self.bytes = 0;
    }

    /// Ends the current step, so that later typing doesn't join it.
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    fn fits(&self, text: &str) -> bool {
        self.stamp == fingerprint(text)
    }

    pub fn can_undo(&self, text: &str) -> bool {
        !self.undo.is_empty() && self.fits(text)
    }

    pub fn can_redo(&self, text: &str) -> bool {
        !self.redo.is_empty() && self.fits(text)
    }

    /// Puts `new` in place of the bytes in `range` of `text` and remembers it.
    pub fn replace(
        &mut self,
        text: &mut String,
        range: std::ops::Range<usize>,
        new: &str,
        kind: EditKind,
        before: Carets,
        after: Carets,
    ) {
        if self.limits.steps == 0 {
            text.replace_range(range, new);
            return;
        }
        if !self.is_empty() && !self.fits(text) {
            self.clear();
        }
        self.bytes -= self.redo.drain(..).map(|step| step.bytes()).sum::<usize>();
        let step = Step {
            at: range.start,
            removed: text[range.clone()].to_owned(),
            inserted: new.to_owned(),
            before,
            after,
            kind,
        };
        text.replace_range(range, new);
        self.stamp = fingerprint(text);
        self.bytes += step.bytes();
        let joins = !std::mem::take(&mut self.sealed);
        let joined = joins && self.undo.back_mut().is_some_and(|last| last.join(&step));
        if !joined {
            self.undo.push_back(step);
        }
        self.trim();
    }

    fn trim(&mut self) {
        while self.undo.len() + self.redo.len() > self.limits.steps
            || self.bytes > self.limits.bytes
        {
            // The oldest goes first; of undone steps, the one furthest away.
            let gone = match self.undo.pop_front() {
                Some(step) => step,
                None if self.redo.is_empty() => break,
                None => self.redo.remove(0),
            };
            self.bytes -= gone.bytes();
        }
    }

    /// Takes the newest step back. Returns where the caret goes.
    pub fn undo(&mut self, text: &mut String) -> Option<Carets> {
        if !self.fits(text) {
            self.clear();
        }
        let step = self.undo.pop_back()?;
        text.replace_range(step.at..step.at + step.inserted.len(), &step.removed);
        self.stamp = fingerprint(text);
        self.sealed = true;
        let carets = step.before;
        self.redo.push(step);
        Some(carets)
    }

    /// Does the step taken back last again. Returns where the caret goes.
    pub fn redo(&mut self, text: &mut String) -> Option<Carets> {
        if !self.fits(text) {
            self.clear();
        }
        let step = self.redo.pop()?;
        text.replace_range(step.at..step.at + step.removed.len(), &step.inserted);
        self.stamp = fingerprint(text);
        self.sealed = true;
        let carets = step.after;
        self.undo.push_back(step);
        Some(carets)
    }
}
