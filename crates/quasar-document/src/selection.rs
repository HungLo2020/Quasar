use serde::{Deserialize, Serialize};
use std::ops::Range;

/// The most cursors an editor keeps.
pub const MAX_SELECTIONS: usize = 10_000;

/// A selection in byte offsets: `anchor` stays, `head` is the cursor.
/// Empty (just a cursor) when they are equal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub const fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }

    /// Selects `range` with the cursor at its end.
    pub const fn of(range: Range<usize>) -> Self {
        Self {
            anchor: range.start,
            head: range.end,
        }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

/// Sorts selections by position and joins the ones that overlap or that
/// are the same cursor, keeping the primary one (the last given) last.
pub fn merge_selections(selections: &mut Vec<Selection>) {
    if selections.len() < 2 {
        return;
    }
    let primary = selections.len() - 1;
    let mut order: Vec<usize> = (0..selections.len()).collect();
    order.sort_by_key(|&i| (selections[i].range().start, selections[i].range().end));
    let mut out: Vec<(Selection, bool)> = Vec::with_capacity(order.len());
    for i in order {
        let s = selections[i];
        let (b, is_primary) = (s.range(), i == primary);
        if let Some((last, has_primary)) = out.last_mut() {
            let a = last.range();
            // Two selections may touch; a cursor touching one joins it.
            if b.start < a.end || (b.start == a.end && (a.is_empty() || b.is_empty())) {
                let range = a.start..a.end.max(b.end);
                let forward = if is_primary {
                    s.head >= s.anchor
                } else {
                    last.head >= last.anchor
                };
                *last = if forward {
                    Selection::of(range)
                } else {
                    Selection {
                        anchor: range.end,
                        head: range.start,
                    }
                };
                *has_primary |= is_primary;
                continue;
            }
        }
        out.push((s, is_primary));
    }
    let at = out.iter().position(|(_, p)| *p).unwrap_or(out.len() - 1);
    let keep = out.remove(at).0;
    out.truncate(MAX_SELECTIONS - 1);
    *selections = out.into_iter().map(|(s, _)| s).collect();
    selections.push(keep);
}
