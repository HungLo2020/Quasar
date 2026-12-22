//! The colours of a document's lines, kept while it is edited.
use crate::LineSpans;
use std::ops::Range;

/// Watermarks kept before stale lines are marked one by one.
const WATERMARKS: usize = 64;
/// Lines whose spans are kept before distant ones are dropped, and how far
/// from a view lines keep theirs. Dropped spans are recomputed from the
/// worker's checkpoints when their lines are shown again.
const SPAN_BUDGET: usize = 20_000;
const SPAN_KEEP: usize = 2_000;

/// The spans of a document's lines and whether they are current. Edits shift
/// them; stale ones stay until fresh ones arrive.
#[derive(Clone, Debug, Default)]
pub(crate) struct LineCache {
    /// Changes whenever spans change.
    pub revision: u64,
    /// Spans per line, with the edit count when they were stored current
    /// (`None`: stale when stored).
    lines: Vec<Option<(LineSpans, Option<u64>)>>,
    /// Edits since the last complete response, for mapping late responses:
    /// (version after the edit, first line, old line count, new line count).
    edits: Vec<(u64, usize, usize, usize)>,
    /// Answers for versions before this one can no longer be mapped.
    oldest: u64,
    /// The first line edited since the last request.
    pub dirty_from: usize,
    /// Edits applied so far.
    epoch: u64,
    /// (epoch, line): edit `epoch` made every line from `line` on stale.
    /// Both strictly increase, so the first entry after a line's epoch is
    /// the lowest watermark it has to respect.
    stale_from: Vec<(u64, usize)>,
    /// Lines stored since spans were last counted: an upper bound on how
    /// many lines hold spans beyond that count.
    stored: usize,
}
impl LineCache {
    pub fn new(lines: usize) -> Self {
        Self {
            revision: 0,
            lines: vec![None; lines],
            edits: vec![],
            oldest: 0,
            dirty_from: 0,
            epoch: 0,
            stale_from: vec![],
            stored: 0,
        }
    }

    /// Lines holding spans (stale or current).
    #[cfg(test)]
    pub fn retained(&self) -> usize {
        self.lines.iter().filter(|line| line.is_some()).count()
    }

    /// Once more than `SPAN_BUDGET` lines may hold spans, drop the spans of
    /// lines further than `SPAN_KEEP` from every range in view. Scrolling
    /// through a long file then keeps memory proportional to the view.
    pub fn evict_far(&mut self, ranges: &[Range<usize>]) {
        if self.stored <= SPAN_BUDGET {
            return;
        }
        let near = |line: usize| {
            ranges
                .iter()
                .any(|r| line + SPAN_KEEP >= r.start && line < r.end.saturating_add(SPAN_KEEP))
        };
        let mut kept = 0;
        for (line, entry) in self.lines.iter_mut().enumerate() {
            if entry.is_some() {
                if near(line) {
                    kept += 1;
                } else {
                    *entry = None;
                }
            }
        }
        self.stored = kept;
        self.revision += 1;
    }

    #[cfg(test)]
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Spans for a line (fresh or stale) and whether they are current.
    pub fn spans(&self, line: usize) -> Option<(LineSpans, bool)> {
        let (spans, _) = self.lines.get(line)?.as_ref()?;
        Some((spans.clone(), self.fresh(line)))
    }

    fn fresh(&self, line: usize) -> bool {
        let Some(Some((_, Some(stored)))) = self.lines.get(line) else {
            return false;
        };
        let later = self
            .stale_from
            .partition_point(|(epoch, _)| epoch <= stored);
        self.stale_from
            .get(later)
            .is_none_or(|(_, from)| line < *from)
    }

    /// Shift the cache for an edit replacing `old` lines from `first` (the
    /// first included) with `new` lines. Touched lines keep their old spans
    /// as stale ones.
    pub fn edit(&mut self, version: u64, first: usize, old: usize, new: usize) {
        let first = first.min(self.lines.len());
        let end = (first + old).min(self.lines.len());
        let mut replacement: Vec<_> = self.lines[first..end]
            .iter()
            .take(new)
            .map(|entry| entry.as_ref().map(|(spans, _)| (spans.clone(), None)))
            .collect();
        replacement.resize(new, None);
        self.lines.splice(first..end, replacement);
        // A change can alter the state of everything below (e.g. an
        // unclosed comment): later lines stay visible but become stale.
        // Lines in between were replaced above, so watermarks need no
        // shifting; a lower one supersedes higher ones.
        self.epoch += 1;
        let watermark = first + new;
        while self
            .stale_from
            .last()
            .is_some_and(|(_, from)| *from >= watermark)
        {
            self.stale_from.pop();
        }
        self.stale_from.push((self.epoch, watermark));
        if self.stale_from.len() > WATERMARKS {
            for line in 0..self.lines.len() {
                if !self.fresh(line)
                    && let Some((_, stored)) = &mut self.lines[line]
                {
                    *stored = None;
                }
            }
            self.stale_from.clear();
        }
        self.dirty_from = self.dirty_from.min(first);
        self.revision += 1;
        self.edits.push((version, first, old, new));
        if self.edits.len() > 256 {
            self.oldest = self.edits[127].0;
            self.edits.drain(..128);
        }
    }

    /// Follow many edits at once: lines keep their spans as stale ones, by
    /// their number.
    pub fn edit_many(&mut self, version: u64, first: usize, lines: usize) {
        self.edit(version, first, 0, 0);
        self.lines.resize(lines, None);
        self.edits.clear();
        self.oldest = version;
    }

    /// Store a response computed for `version`, mapping its lines through
    /// edits made since. Lines inside later edits are skipped.
    pub fn apply(&mut self, version: u64, current: u64, first: usize, lines: Vec<LineSpans>) {
        if version < self.oldest {
            return;
        }
        let later: Vec<_> = self
            .edits
            .iter()
            .filter(|(g, ..)| *g > version)
            .copied()
            .collect();
        let fresh = version == current && later.is_empty();
        self.revision += 1;
        'lines: for (index, spans) in lines.into_iter().enumerate() {
            let mut line = first + index;
            for (_, edit_first, old, new) in &later {
                if line < *edit_first {
                    continue;
                }
                if line < edit_first + old {
                    continue 'lines;
                }
                line = line + new - old;
            }
            if let Some(entry) = self.lines.get_mut(line) {
                *entry = Some((spans, fresh.then_some(self.epoch)));
                self.stored += 1;
            }
        }
        if fresh {
            self.edits.clear();
        }
    }

    /// The first line in a range without current spans.
    pub fn first_missing(&self, first: usize, last: usize) -> Option<usize> {
        (first..last.min(self.lines.len())).find(|line| !self.fresh(*line))
    }
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use crate::{Span, Token};
    use std::sync::Arc;

    fn spans() -> LineSpans {
        Arc::new(vec![Span {
            start: 0,
            end: 1,
            token: Token::Plain,
        }])
    }

    #[test]
    fn scrolling_keeps_spans_only_near_the_view() {
        let mut cache = LineCache::new(100_000);
        // Scroll from the top to the bottom, highlighting a screenful at a time.
        for first in (0..100_000).step_by(100) {
            cache.evict_far(&[first..first + 100]);
            cache.apply(1, 1, first, vec![spans(); 100]);
        }
        let view = 99_900..100_000;
        cache.evict_far(std::slice::from_ref(&view));
        assert!(
            cache.retained() <= SPAN_BUDGET + 100,
            "{}",
            cache.retained()
        );
        assert!(
            cache.first_missing(view.start, view.end).is_none(),
            "the view keeps its spans"
        );
        assert!(
            cache.spans(99_900 - SPAN_KEEP + 1).is_some(),
            "nearby lines are kept"
        );
        assert!(cache.spans(10).is_none(), "distant lines are dropped");
        assert_eq!(
            cache.first_missing(0, 100),
            Some(0),
            "dropped lines are highlighted again"
        );
        // Under the budget nothing is dropped.
        let mut small = LineCache::new(1_000);
        small.apply(1, 1, 0, vec![spans(); 1_000]);
        small.evict_far(&[0..10]);
        assert_eq!(small.retained(), 1_000);
    }

    #[test]
    fn edits_shift_the_cache_and_late_responses_map_through_them() {
        let spans = |n: u32| {
            Arc::new(vec![Span {
                start: 0,
                end: n,
                token: Token::Plain,
            }])
        };
        let mut cache = LineCache::new(5);
        cache.apply(1, 1, 0, (0..5).map(|i| spans(i + 1)).collect());
        // Sending a request resets the dirty marker.
        cache.dirty_from = usize::MAX;
        assert!((0..5).all(|l| cache.spans(l).unwrap().1));
        // Line 1 becomes three lines.
        cache.edit(2, 1, 1, 3);
        assert_eq!(cache.line_count(), 7);
        assert!(cache.spans(0).unwrap().1, "lines above stay current");
        assert!(
            !cache.spans(1).unwrap().1,
            "the edited line is stale but kept"
        );
        assert!(cache.spans(2).is_none());
        assert_eq!(cache.spans(4).unwrap().0[0].end, 3, "later lines shift");
        assert!(!cache.spans(4).unwrap().1);
        assert_eq!(cache.dirty_from, 1);
        // A response for version 1 arriving after the edit: old line 3 maps
        // to line 5, the edited line 1 is skipped, and nothing is current.
        cache.apply(1, 2, 0, (0..5).map(|i| spans(10 + i)).collect());
        assert_eq!(cache.spans(5).unwrap().0[0].end, 13);
        assert!(!cache.spans(5).unwrap().1);
        assert_eq!(cache.first_missing(0, 7), Some(0));
        cache.apply(2, 2, 0, (0..7).map(|i| spans(20 + i)).collect());
        assert_eq!(cache.first_missing(0, 7), None);
    }

    #[test]
    fn stale_watermarks_match_marking_every_later_line() {
        let spans = || Arc::new(Vec::new());
        // The cache against a direct model: (has spans, current) per line.
        let mut cache = LineCache::new(200);
        let mut model = vec![(false, false); 200];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let mut version = 0;
        for round in 0..3000 {
            if round % 7 == 0 {
                // A current response for a window of lines.
                let first = next(model.len());
                let count = next(40).min(model.len() - first);
                cache.apply(version, version, first, vec![spans(); count]);
                for entry in &mut model[first..first + count] {
                    *entry = (true, true);
                }
            } else {
                version += 1;
                // Runs of edits moving down the document raise the
                // watermark each time, past the number kept.
                let first = if round > 2000 {
                    (round - 2000) % model.len()
                } else {
                    next(model.len())
                };
                let old = 1 + next(3).min(model.len() - first - 1);
                let new = 1 + next(3);
                cache.edit(version, first, old, new);
                let mut replacement: Vec<_> = model[first..first + old]
                    .iter()
                    .take(new)
                    .map(|(has, _)| (*has, false))
                    .collect();
                replacement.resize(new, (false, false));
                model.splice(first..first + old, replacement);
                for entry in &mut model[first + new..] {
                    entry.1 = false;
                }
                if model.len() < 20 {
                    cache.edit(version, 0, 0, 20);
                    model.splice(0..0, vec![(false, false); 20]);
                }
            }
            assert_eq!(cache.line_count(), model.len());
            for (line, (has, current)) in model.iter().enumerate() {
                let entry = cache.spans(line);
                assert_eq!(entry.is_some(), *has, "round {round} line {line}");
                assert_eq!(
                    entry.is_some_and(|(_, c)| c),
                    *current,
                    "round {round} line {line}"
                );
            }
        }
    }
}
