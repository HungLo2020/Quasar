//! Moving positions across many replacements at once.
//!
//! Replacements are processed from the last in the text to the first, all
//! in the coordinates of the text before them, and a position follows each
//! in turn. A [`Batch`] gives the same result in O(log n) per position:
//! once a position lies beyond the next replacement down, every remaining
//! one only shifts it, which is a prefix sum. A position landing exactly on
//! a replacement's start continues from a result kept for that start.
use crate::document::Change;

/// One replacement: `start..end` became `len` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Moved {
    start: usize,
    end: usize,
    len: usize,
    /// For inserted text with a line break: where its last line starts.
    /// Line marks at the insertion point follow that line.
    pushed: Option<usize>,
}

impl Moved {
    pub(crate) fn new(start: usize, end: usize, text: &str) -> Self {
        Self {
            start,
            end,
            len: text.len(),
            pushed: text.rfind('\n').map(|i| start + i + 1),
        }
    }
}

/// How a position at (or inside) a replacement moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    /// Stays before text inserted or replaced at it.
    Before,
    /// Moves after text inserted or replaced at it, as a cursor does.
    After,
    /// Moves after text inserted at it, but stays before a replacement: a
    /// selection's or field's start.
    AfterInsertion,
    /// A mark on a line start (a fold): follows its line when lines are
    /// inserted above it, and is gone when the line's start is replaced.
    Line,
    /// Like [`Follow::Line`], but a replaced mark moves to where the
    /// replacement starts (a breakpoint).
    LineKept,
}

const MODES: usize = 5;

/// One replacement's effect on a position; `None` drops it.
fn step(e: &Moved, follow: Follow, p: usize) -> Option<usize> {
    let position = |p: usize| {
        if p <= e.start {
            p
        } else if p >= e.end {
            p - e.end + e.start + e.len
        } else {
            e.start + e.len
        }
    };
    let insertion = e.start == e.end;
    Some(match follow {
        Follow::Before => position(p),
        Follow::After if p == e.start => e.start + e.len,
        Follow::AfterInsertion if insertion && p == e.start => p + e.len,
        Follow::After | Follow::AfterInsertion => position(p),
        Follow::Line | Follow::LineKept => {
            if insertion && p == e.start {
                e.pushed.unwrap_or(p)
            } else if e.start <= p && p < e.end {
                if follow == Follow::Line {
                    return None;
                }
                e.start
            } else {
                position(p)
            }
        }
    })
}

/// Where a position ends up, once known (`Some(None)`: dropped).
type Known = Option<Option<usize>>;

#[derive(Clone, Debug)]
struct Batch {
    /// Ascending; processing runs from the last to the first.
    edits: Vec<Moved>,
    /// `shift[i]`: the size change of `edits[..i]`.
    shift: Vec<isize>,
    /// Per [`Follow`], per edit: where a position at that edit's start ends
    /// up once the edits before it are processed (filled on demand).
    collapsed: [Vec<Known>; MODES],
}

impl Batch {
    /// Edits in the order they are processed, each at or before the
    /// previous one.
    fn new(mut edits: Vec<Moved>) -> Self {
        edits.reverse();
        let mut shift = Vec::with_capacity(edits.len() + 1);
        shift.push(0);
        let mut total = 0;
        for e in &edits {
            total += e.len as isize - (e.end - e.start) as isize;
            shift.push(total);
        }
        Self {
            edits,
            shift,
            collapsed: std::array::from_fn(|_| Vec::new()),
        }
    }

    fn map(&mut self, follow: Follow, p: usize) -> Option<usize> {
        // Edits starting after `p` leave it alone however it follows.
        let i = self.edits.partition_point(|e| e.start <= p);
        let Some(j) = i.checked_sub(1) else {
            return Some(p);
        };
        let e = self.edits[j];
        if p > e.end {
            return Some(p.saturating_add_signed(self.shift[i]));
        }
        let q = step(&e, follow, p)?;
        if q == e.start {
            self.collapse(follow, j)
        } else {
            // Beyond the next edit down: only shifts remain.
            Some(q.saturating_add_signed(self.shift[j]))
        }
    }

    /// Where a position at the start of edit `j` ends up after the edits
    /// before it.
    fn collapse(&mut self, follow: Follow, j: usize) -> Option<usize> {
        let known = &mut self.collapsed[follow as usize];
        if known.is_empty() {
            known.resize(self.edits.len(), None);
        }
        let mut chain = vec![];
        let mut k = j;
        let result = loop {
            if let Some(result) = known[k] {
                break result;
            }
            chain.push(k);
            let q = self.edits[k].start;
            let Some(previous) = k.checked_sub(1) else {
                break Some(q);
            };
            let e = self.edits[previous];
            if q > e.end {
                break Some(q.saturating_add_signed(self.shift[k]));
            }
            match step(&e, follow, q) {
                None => break None,
                Some(r) if r == e.start => k = previous,
                Some(r) => break Some(r.saturating_add_signed(self.shift[previous])),
            }
        };
        for k in chain {
            known[k] = Some(result);
        }
        result
    }
}

/// Where positions in an older text are in the current one, from
/// [`Document::map_since`](crate::Document::map_since). Mapping many
/// positions through an edit made at thousands of cursors stays fast.
#[derive(Clone, Debug, Default)]
pub struct PositionMap {
    batches: Vec<Batch>,
}

impl PositionMap {
    /// Replacements in the order they were made.
    pub(crate) fn new(edits: impl IntoIterator<Item = Moved>) -> Self {
        let edits: Vec<Moved> = edits.into_iter().collect();
        let mut batches = Vec::new();
        let mut i = 0;
        while i < edits.len() {
            // Made from the last in the text to the first, as edits are.
            let mut end = i + 1;
            while end < edits.len() && edits[end].end <= edits[end - 1].start {
                end += 1;
            }
            if end > i + 1 {
                batches.push(Batch::new(edits[i..end].to_vec()));
                i = end;
                continue;
            }
            // From the first to the last without touching, as undo runs:
            // processing them the other way round moves positions the same,
            // once their coordinates are those of the text before them all.
            let mut common = vec![edits[i]];
            let mut shift = edits[i].len as isize - (edits[i].end - edits[i].start) as isize;
            for e in &edits[i + 1..] {
                let Some(start) = e.start.checked_add_signed(-shift) else {
                    break;
                };
                if common.last().is_some_and(|before| before.end >= start) {
                    break;
                }
                common.push(Moved {
                    start,
                    end: start + (e.end - e.start),
                    len: e.len,
                    pushed: e.pushed.map(|p| p - e.start + start),
                });
                shift += e.len as isize - (e.end - e.start) as isize;
            }
            i += common.len();
            common.reverse();
            batches.push(Batch::new(common));
        }
        Self { batches }
    }

    pub(crate) fn of_changes<'a>(changes: impl IntoIterator<Item = &'a Change>) -> Self {
        Self::new(
            changes
                .into_iter()
                .map(|c| Moved::new(c.range.start, c.range.end, &c.text)),
        )
    }

    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.batches.is_empty()
    }

    /// Where `position` is now; `None` when it marked a line that is gone
    /// (only [`Follow::Line`] does that).
    pub fn map(&mut self, follow: Follow, position: usize) -> Option<usize> {
        self.batches
            .iter_mut()
            .try_fold(position, |p, batch| batch.map(follow, p))
    }

    /// Where a selection is now: text inserted at either end stays outside
    /// it, and a cursor moves after text inserted at it.
    pub fn selection(&mut self, s: crate::Selection) -> crate::Selection {
        if s.is_empty() {
            let at = self.map(Follow::After, s.head).unwrap_or(s.head);
            return crate::Selection::caret(at);
        }
        let r = s.range();
        let start = self.map(Follow::AfterInsertion, r.start).unwrap_or(r.start);
        let end = self.map(Follow::Before, r.end).unwrap_or(r.end).max(start);
        if s.head >= s.anchor {
            crate::Selection {
                anchor: start,
                head: end,
            }
        } else {
            crate::Selection {
                anchor: end,
                head: start,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The reference: every replacement in the order made, one at a time.
    fn one_by_one(edits: &[Moved], follow: Follow, p: usize) -> Option<usize> {
        edits.iter().try_fold(p, |p, e| step(e, follow, p))
    }

    const ALL: [Follow; MODES] = [
        Follow::Before,
        Follow::After,
        Follow::AfterInsertion,
        Follow::Line,
        Follow::LineKept,
    ];

    #[test]
    fn mapping_matches_one_replacement_at_a_time() {
        let mut seed = 0x0123_4567_89ab_cdef_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let texts = ["", "x", "ab", "\n", "a\nb", "\n\n"];
        for round in 0..3000 {
            let mut edits = vec![];
            for _ in 0..1 + next(3) {
                // Dense, touching edits, from the last to the first or (as
                // undo runs them) from the first to the last.
                let mut run = vec![];
                let mut at = next(3);
                for _ in 0..1 + next(8) {
                    let end = at + next(3);
                    run.push(Moved::new(at, end, texts[next(texts.len())]));
                    at = end + next(3);
                }
                if next(2) == 0 {
                    run.reverse();
                } else {
                    let mut shift = 0isize;
                    for e in &mut run {
                        let by = |p: usize| p.saturating_add_signed(shift);
                        *e = Moved {
                            start: by(e.start),
                            end: by(e.end),
                            pushed: e.pushed.map(by),
                            ..*e
                        };
                        shift += e.len as isize - (e.end - e.start) as isize;
                    }
                }
                edits.extend(run);
            }
            let mut map = PositionMap::new(edits.iter().copied());
            for p in 0..40 {
                for follow in ALL {
                    assert_eq!(
                        map.map(follow, p),
                        one_by_one(&edits, follow, p),
                        "round {round}, position {p}, {follow:?}, {edits:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn ten_thousand_cursors_map_quickly() {
        let edits = (0..10_000).rev().map(|i| Moved::new(i * 4, i * 4, "ab"));
        let mut map = PositionMap::new(edits);
        assert_eq!(map.batches.len(), 1);
        for i in 0..10_000 {
            assert_eq!(map.map(Follow::Before, i * 4 + 1), Some(i * 6 + 3));
        }
    }
}
