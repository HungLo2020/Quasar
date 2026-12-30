//! What is selected in a list, a tree, an inventory or a viewport.
//!
//! A [`Selection`] holds ids and nothing about widgets, so it stays the same
//! when rows are sorted, filtered or scrolled away. Whatever depends on what
//! the person sees, such as a range or a step down, takes the shown rows as
//! an argument ([`ShownRows`]; a slice of ids will do).
//!
//! ```
//! use quasar_ui::Modifiers;
//! use quasar_ui::selection::{SelectKeys, Selection};
//!
//! let shown = ["axe", "bow", "cloak", "dagger"];
//! let keys = SelectKeys::default();
//! let mut chosen = Selection::multiple();
//! chosen.click(&shown[..], 1, keys.how(Modifiers::NONE));
//! chosen.click(&shown[..], 3, keys.how(Modifiers::SHIFT));
//! assert_eq!(chosen.iter().copied().collect::<Vec<_>>(), ["bow", "cloak", "dagger"]);
//! ```
use crate::Modifiers;
use std::collections::BTreeSet;

/// How many things can be selected at once.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SelectionMode {
    #[default]
    Single,
    Multiple,
}

/// What a click or a key does to the selection.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SelectHow {
    /// Selects this one alone.
    #[default]
    Only,
    /// Adds it, or takes it out.
    Toggle,
    /// Selects everything from the anchor to here, and nothing else.
    Range,
    /// Adds everything from the anchor to here.
    AddRange,
    /// Goes there and selects nothing.
    Move,
}

/// The modifier keys that add to a selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectKeys {
    /// Adds one or takes it out. Ctrl stands for the Command key too.
    pub toggle: Modifiers,
    /// Selects a range.
    pub range: Modifiers,
}

impl Default for SelectKeys {
    fn default() -> Self {
        Self {
            toggle: Modifiers::CONTROL,
            range: Modifiers::SHIFT,
        }
    }
}

impl SelectKeys {
    /// What a click with `held` does.
    pub fn how(&self, held: Modifiers) -> SelectHow {
        match (self.toggles(held), holds(held, self.range)) {
            (true, true) => SelectHow::AddRange,
            (false, true) => SelectHow::Range,
            (true, false) => SelectHow::Toggle,
            (false, false) => SelectHow::Only,
        }
    }

    /// What going to another row with `held` does.
    pub fn how_to_move(&self, held: Modifiers) -> SelectHow {
        match self.how(held) {
            SelectHow::Toggle => SelectHow::Move,
            how => how,
        }
    }

    fn toggles(&self, held: Modifiers) -> bool {
        holds(held, self.toggle)
            || self.toggle.control
                && holds(
                    held,
                    Modifiers {
                        control: false,
                        super_key: true,
                        ..self.toggle
                    },
                )
    }
}

/// Whether all of `wanted` are held, and there are any.
fn holds(held: Modifiers, wanted: Modifiers) -> bool {
    !wanted.is_empty() && held | wanted == held
}

/// A step from one row to another.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowMove {
    /// So many rows down, or up if it is negative.
    By(i64),
    /// So many pages.
    Page(i64),
    First,
    Last,
}

/// The rows as the person sees them, from the top down.
pub trait ShownRows<Id> {
    fn count(&self) -> usize;
    /// The id of a row that is there.
    fn id(&self, row: usize) -> &Id;
    /// Whether the row can be selected.
    fn selectable(&self, _row: usize) -> bool {
        true
    }
    /// The row that shows `id`.
    fn row_of(&self, id: &Id) -> Option<usize>;
}

impl<Id: PartialEq> ShownRows<Id> for [Id] {
    fn count(&self) -> usize {
        self.len()
    }
    fn id(&self, row: usize) -> &Id {
        &self[row]
    }
    fn row_of(&self, id: &Id) -> Option<usize> {
        self.iter().position(|i| i == id)
    }
}

/// See the module docs. Every method that can change what is selected
/// returns whether it did.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "serde",
    serde(bound(deserialize = "Id: Ord + serde::Deserialize<'de>"))
)]
pub struct Selection<Id> {
    mode: SelectionMode,
    ids: BTreeSet<Id>,
    /// Where a range starts.
    anchor: Option<Id>,
    /// Where the keys are.
    cursor: Option<Id>,
}

impl<Id> Default for Selection<Id> {
    fn default() -> Self {
        Self::new(SelectionMode::Single)
    }
}

impl<Id> Selection<Id> {
    pub const fn new(mode: SelectionMode) -> Self {
        Self {
            mode,
            ids: BTreeSet::new(),
            anchor: None,
            cursor: None,
        }
    }

    pub const fn single() -> Self {
        Self::new(SelectionMode::Single)
    }

    pub const fn multiple() -> Self {
        Self::new(SelectionMode::Multiple)
    }

    pub fn mode(&self) -> SelectionMode {
        self.mode
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// What is selected, in the order of the ids.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &Id> {
        self.ids.iter()
    }

    /// The one that was clicked or gone to last: the main one of several
    /// while it is selected.
    pub fn cursor(&self) -> Option<&Id> {
        self.cursor.as_ref()
    }

    /// Where the next range starts.
    pub fn anchor(&self) -> Option<&Id> {
        self.anchor.as_ref()
    }
}

impl<Id: Clone + Ord> Selection<Id> {
    pub fn contains(&self, id: &Id) -> bool {
        self.ids.contains(id)
    }

    /// The main one: the last one clicked, or the first if that one is not
    /// selected.
    pub fn main(&self) -> Option<&Id> {
        let cursor = self.cursor.as_ref().filter(|id| self.ids.contains(id));
        cursor.or_else(|| self.ids.first())
    }

    /// Puts the keys at `id` and changes nothing else.
    pub fn go_to(&mut self, id: Option<Id>) {
        self.cursor = id;
    }

    /// Changes how many can be selected. Of several only the main one stays
    /// in [`SelectionMode::Single`].
    pub fn set_mode(&mut self, mode: SelectionMode) -> bool {
        self.mode = mode;
        if mode == SelectionMode::Multiple || self.ids.len() < 2 {
            return false;
        }
        let main = self.main().cloned();
        self.replace(main)
    }

    /// Selects these and nothing else; the last one becomes the main one. In
    /// [`SelectionMode::Single`] only that one counts.
    pub fn set(&mut self, ids: impl IntoIterator<Item = Id>) -> bool {
        let mut last = None;
        let mut all = BTreeSet::new();
        for id in ids {
            if self.mode == SelectionMode::Multiple {
                all.insert(id.clone());
            }
            last = Some(id);
        }
        if self.mode == SelectionMode::Single {
            all.extend(last.clone());
        }
        self.anchor.clone_from(&last);
        self.cursor = last;
        self.put(all)
    }

    /// Selects `id` alone.
    pub fn select(&mut self, id: Id) -> bool {
        self.set([id])
    }

    /// Selects nothing. The keys go on from where they were.
    pub fn clear(&mut self) -> bool {
        self.put(BTreeSet::new())
    }

    /// Forgets those that `keep` doesn't hold for, for records that were
    /// removed. Rows that are only filtered out can stay selected.
    pub fn retain(&mut self, mut keep: impl FnMut(&Id) -> bool) -> bool {
        let before = self.ids.len();
        self.ids.retain(&mut keep);
        self.anchor = self.anchor.take().filter(&mut keep);
        self.cursor = self.cursor.take().filter(&mut keep);
        self.ids.len() != before
    }

    /// Selects all shown rows that can be, besides what is selected already.
    pub fn select_all(&mut self, rows: &(impl ShownRows<Id> + ?Sized)) -> bool {
        if self.mode == SelectionMode::Single {
            return false;
        }
        let before = self.ids.len();
        let all = (0..rows.count()).filter(|row| rows.selectable(*row));
        self.ids.extend(all.map(|row| rows.id(row).clone()));
        self.ids.len() != before
    }

    /// A click on `row`, or a key that acts on it.
    pub fn click(
        &mut self,
        rows: &(impl ShownRows<Id> + ?Sized),
        row: usize,
        how: SelectHow,
    ) -> bool {
        if row >= rows.count() || !rows.selectable(row) {
            return false;
        }
        let id = rows.id(row).clone();
        let how = match self.mode {
            SelectionMode::Single if how != SelectHow::Move && how != SelectHow::Toggle => {
                SelectHow::Only
            }
            _ => how,
        };
        match how {
            SelectHow::Move => {
                self.cursor = Some(id);
                false
            }
            SelectHow::Only => self.select(id),
            SelectHow::Toggle => {
                self.anchor = Some(id.clone());
                self.cursor = Some(id.clone());
                if self.ids.remove(&id) {
                    return true;
                }
                if self.mode == SelectionMode::Single {
                    self.ids.clear();
                }
                self.ids.insert(id)
            }
            SelectHow::Range | SelectHow::AddRange => {
                // An anchor that is not shown can't start a range.
                let place = |id: &Option<Id>| id.as_ref().and_then(|id| rows.row_of(id));
                let from = place(&self.anchor).or_else(|| place(&self.cursor));
                let from = from.unwrap_or(row);
                self.anchor = Some(rows.id(from).clone());
                self.cursor = Some(id);
                let range = from.min(row)..=from.max(row);
                let range = range.filter(|row| rows.selectable(*row));
                let range = range.map(|row| rows.id(row).clone());
                if how == SelectHow::AddRange {
                    let before = self.ids.len();
                    self.ids.extend(range);
                    return self.ids.len() != before;
                }
                let range = range.collect();
                self.put(range)
            }
        }
    }

    /// Goes from the row the keys are on to another, past rows that can't be
    /// selected, and does `how` there. A page has `page` rows. Without a row
    /// to start from it goes to the first one, or with a step up to the last.
    pub fn step(
        &mut self,
        rows: &(impl ShownRows<Id> + ?Sized),
        to: RowMove,
        page: usize,
        how: SelectHow,
    ) -> bool {
        let Some(row) = self.target(rows, to, page) else {
            return false;
        };
        self.click(rows, row, how)
    }

    fn target(
        &self,
        rows: &(impl ShownRows<Id> + ?Sized),
        to: RowMove,
        page: usize,
    ) -> Option<usize> {
        let last = rows.count().checked_sub(1)?;
        let now = self.cursor.as_ref().and_then(|id| rows.row_of(id));
        let steps = match to {
            RowMove::By(by) => by,
            RowMove::Page(pages) => pages.saturating_mul(page.max(1) as i64),
            RowMove::First => i64::MIN,
            RowMove::Last => i64::MAX,
        };
        let row = match (now, to) {
            (_, RowMove::First) => 0,
            (_, RowMove::Last) => last,
            (None, _) if steps < 0 => last,
            (None, _) => 0,
            (Some(now), _) => (now as i64).saturating_add(steps).clamp(0, last as i64) as usize,
        };
        // Past it in the same direction, or else back to the nearest.
        let up = if to == RowMove::First || now.is_none() && steps > 0 {
            false
        } else {
            steps < 0 || to == RowMove::Last
        };
        let free = |row: &usize| rows.selectable(*row);
        if up {
            (0..=row)
                .rev()
                .find(free)
                .or_else(|| (row..=last).find(free))
        } else {
            (row..=last)
                .find(free)
                .or_else(|| (0..row).rev().find(free))
        }
    }

    fn put(&mut self, ids: BTreeSet<Id>) -> bool {
        let changed = ids != self.ids;
        self.ids = ids;
        changed
    }

    fn replace(&mut self, id: Option<Id>) -> bool {
        self.put(id.into_iter().collect())
    }
}
