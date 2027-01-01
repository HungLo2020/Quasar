//! Trees of any size: the hierarchy, which of it is shown, and a list that
//! shows it.
//!
//! A [`Tree`] keeps items under their parents, which are open, and what is
//! searched for. It is changed in place: adding, removing, moving or opening
//! an item changes the shown rows around it and not the rest. It works
//! without any widget. A [`TreeList`] shows one with a
//! [`DataList`](crate::data_list::DataList), so only the rows in view are nodes.
//!
//! ```
//! use quasar_ui::tree::Tree;
//!
//! let mut tree = Tree::new();
//! tree.add("car", None, "Car")?;
//! tree.add("wheel", Some("car"), "Front wheel")?;
//! tree.add("tyre", Some("wheel"), "Tyre")?;
//! tree.set_open(&"wheel", false);
//! assert_eq!(tree.shown().count(), 2);
//! assert!(tree.move_to(&["car"], Some(&"tyre"), None).is_err());
//! # Ok::<(), quasar_ui::tree::TreeError>(())
//! ```
use crate::search::Search;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

mod list;
pub use list::{TreeEvent, TreeList, TreeMove, TreeRowView};

/// One item, for [`Tree::sync`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeItem<Id> {
    pub id: Id,
    pub parent: Option<Id>,
    pub label: String,
}

impl<Id> TreeItem<Id> {
    pub fn new(id: Id, parent: Option<Id>, label: impl Into<String>) -> Self {
        Self {
            id,
            parent,
            label: label.into(),
        }
    }
}

/// A row that is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeRow<'a, Id> {
    pub id: &'a Id,
    pub label: &'a str,
    pub depth: usize,
    /// It has children, or may have ([`Tree::set_unloaded`]).
    pub has_children: bool,
    pub open: bool,
    /// What is searched for is in the label itself, and not only below.
    pub matched: bool,
}

/// Why a tree can't be changed that way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeError {
    /// There is no such item.
    Unknown,
    /// There is an item with this id already.
    Taken,
    /// An item would end up inside itself.
    InsideItself,
}

impl std::fmt::Display for TreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unknown => "the tree has no such item",
            Self::Taken => "the tree already has an item with this id",
            Self::InsideItself => "an item can't be inside itself",
        })
    }
}

impl std::error::Error for TreeError {}

/// An item that is not where its data says; it is shown at the top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeProblem<Id> {
    /// The parent is not there. The item goes to it once it is added.
    NoParent { id: Id, parent: Id },
    /// Its parents lead back to itself.
    Circle { id: Id },
}

#[derive(Clone, Debug)]
struct Item<Id> {
    /// Where it is.
    parent: Option<Id>,
    /// Where its data says it is.
    wanted: Option<Id>,
    children: Vec<Id>,
    label: String,
    unloaded: bool,
    /// Its place in the items of the last [`Tree::sync`].
    order: usize,
}

#[derive(Clone, Debug)]
struct Shown<Id> {
    id: Id,
    depth: usize,
}

/// How the shown rows changed since they were last asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum RowChanges {
    #[default]
    None,
    All,
    /// These rows were replaced by so many others, one after another.
    Some(Vec<(Range<usize>, usize)>),
}

/// The hierarchy. See the module docs.
#[derive(Clone, Debug)]
pub struct Tree<Id> {
    items: BTreeMap<Id, Item<Id>>,
    top: Vec<Id>,
    /// Those whose parent is not there, by that parent.
    waiting: BTreeMap<Id, BTreeSet<Id>>,
    circles: BTreeSet<Id>,
    starts_open: bool,
    /// Those that are not as they start.
    toggled: BTreeSet<Id>,
    search: Search,
    /// What a search shows, and whether it matches itself.
    found: BTreeMap<Id, bool>,
    /// What was closed among it.
    closed_found: BTreeSet<Id>,
    rows: Vec<Shown<Id>>,
    changes: RowChanges,
    /// Those whose looks changed since they were last asked for.
    touched: Vec<Id>,
    /// Items were removed since the list last asked.
    lost: bool,
}

impl<Id: Clone + Ord> Default for Tree<Id> {
    fn default() -> Self {
        Self::new()
    }
}

/// Not in the items of the last sync.
const NOWHERE: usize = usize::MAX;

impl<Id: Clone + Ord> Tree<Id> {
    /// An empty tree whose items start open.
    pub fn new() -> Self {
        Self {
            items: BTreeMap::new(),
            top: Vec::new(),
            waiting: BTreeMap::new(),
            circles: BTreeSet::new(),
            starts_open: true,
            toggled: BTreeSet::new(),
            search: Search::default(),
            found: BTreeMap::new(),
            closed_found: BTreeSet::new(),
            rows: Vec::new(),
            changes: RowChanges::None,
            touched: Vec::new(),
            lost: false,
        }
    }

    /// An empty tree whose items start closed, the better way for large ones.
    pub fn closed() -> Self {
        Self {
            starts_open: false,
            ..Self::new()
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn contains(&self, id: &Id) -> bool {
        self.items.contains_key(id)
    }

    pub fn label(&self, id: &Id) -> Option<&str> {
        Some(self.items.get(id)?.label.as_str())
    }

    /// The parent that an item is shown under.
    pub fn parent(&self, id: &Id) -> Option<&Id> {
        self.items.get(id)?.parent.as_ref()
    }

    /// The parents of an item, from the nearest up.
    pub fn parents(&self, id: &Id) -> impl Iterator<Item = &Id> {
        std::iter::successors(self.parent(id), |id| self.parent(id))
    }

    /// The items right below one, or at the top.
    pub fn children(&self, parent: Option<&Id>) -> &[Id] {
        match parent {
            None => &self.top,
            Some(id) => self.items.get(id).map_or(&[], |item| &item.children),
        }
    }

    /// Items whose data doesn't fit together.
    pub fn problems(&self) -> impl Iterator<Item = TreeProblem<Id>> {
        let missing = self.waiting.iter().flat_map(|(parent, ids)| {
            ids.iter().map(|id| TreeProblem::NoParent {
                id: id.clone(),
                parent: parent.clone(),
            })
        });
        let circles = self.circles.iter().cloned();
        missing.chain(circles.map(|id| TreeProblem::Circle { id }))
    }

    /// Adds an item as the last one below `parent`, or at the top. Below a
    /// parent that is not there it waits for it, at the top.
    pub fn add(
        &mut self,
        id: Id,
        parent: Option<Id>,
        label: impl Into<String>,
    ) -> Result<(), TreeError> {
        self.add_before(id, parent, None, label)
    }

    /// [`add`](Self::add), in front of a sibling.
    pub fn add_before(
        &mut self,
        id: Id,
        parent: Option<Id>,
        before: Option<&Id>,
        label: impl Into<String>,
    ) -> Result<(), TreeError> {
        if self.items.contains_key(&id) {
            return Err(TreeError::Taken);
        }
        if parent.as_ref() == Some(&id) {
            return Err(TreeError::InsideItself);
        }
        let found = parent.clone().filter(|parent| self.contains(parent));
        if let (Some(missing), None) = (&parent, &found) {
            let waiting = self.waiting.entry(missing.clone()).or_default();
            waiting.insert(id.clone());
        }
        let item = Item {
            parent: None,
            wanted: parent,
            children: Vec::new(),
            label: label.into(),
            unloaded: false,
            order: NOWHERE,
        };
        self.items.insert(id.clone(), item);
        self.link(&id, found, before);
        // Those that waited for it, unless it is below them.
        for child in self.waiting.remove(&id).unwrap_or_default() {
            if self.parents(&id).any(|above| *above == child) {
                self.circles.insert(child);
                continue;
            }
            self.unlink(&child);
            self.link(&child, Some(id.clone()), None);
        }
        Ok(())
    }

    /// Removes an item with everything below it. Returns their ids.
    pub fn remove(&mut self, id: &Id) -> Vec<Id> {
        if !self.contains(id) {
            return Vec::new();
        }
        self.lost = true;
        self.unlink(id);
        let mut gone = vec![id.clone()];
        let mut next = 0;
        while let Some(id) = gone.get(next) {
            next += 1;
            let Some(item) = self.items.remove(id) else {
                continue;
            };
            let id = id.clone();
            self.toggled.remove(&id);
            self.found.remove(&id);
            self.closed_found.remove(&id);
            self.circles.remove(&id);
            if let Some(parent) = &item.wanted
                && let Some(waiting) = self.waiting.get_mut(parent)
            {
                waiting.remove(&id);
                if waiting.is_empty() {
                    self.waiting.remove(parent);
                }
            }
            gone.extend(item.children);
        }
        gone
    }

    /// Moves items, each with everything below it, to `parent` (or the top),
    /// in front of `before` or to the end. Those below another one of `ids`
    /// stay there. Either all are moved or none.
    pub fn move_to(
        &mut self,
        ids: &[Id],
        parent: Option<&Id>,
        before: Option<&Id>,
    ) -> Result<(), TreeError> {
        if !ids.iter().chain(parent).all(|id| self.contains(id)) {
            return Err(TreeError::Unknown);
        }
        let moved: BTreeSet<&Id> = ids.iter().collect();
        let up = |id| std::iter::once(id).chain(self.parents(id));
        if parent.is_some_and(|parent| up(parent).any(|id| moved.contains(id))) {
            return Err(TreeError::InsideItself);
        }
        // The first sibling from `before` on that stays where it is.
        let siblings = self.children(parent);
        let before = before.and_then(|before| {
            let from = siblings.iter().position(|id| id == before)?;
            siblings[from..].iter().find(|id| !moved.contains(id))
        });
        let before = before.cloned();
        for id in self.outermost(ids) {
            self.unlink(&id);
            let item = self.items.get_mut(&id).expect("looked up before");
            let wanted = std::mem::replace(&mut item.wanted, parent.cloned());
            item.order = NOWHERE;
            self.circles.remove(&id);
            if let Some(wanted) = wanted
                && let Some(waiting) = self.waiting.get_mut(&wanted)
            {
                waiting.remove(&id);
                if waiting.is_empty() {
                    self.waiting.remove(&wanted);
                }
            }
            self.link(&id, parent.cloned(), before.as_ref());
        }
        Ok(())
    }

    /// `ids` without those that are below another one of them.
    pub fn outermost(&self, ids: &[Id]) -> Vec<Id> {
        let all: BTreeSet<&Id> = ids.iter().collect();
        let mut seen = BTreeSet::new();
        let outer = |id: &&Id| !self.parents(id).any(|above| all.contains(above));
        let outer = ids.iter().filter(outer).filter(|id| seen.insert(*id));
        outer.cloned().collect()
    }

    /// Changes what an item is called.
    pub fn set_label(&mut self, id: &Id, label: impl Into<String>) -> bool {
        let Some(item) = self.items.get_mut(id) else {
            return false;
        };
        let label = label.into();
        if item.label != label {
            item.label = label;
            self.touched.push(id.clone());
            if !self.search.is_empty() {
                self.find();
            }
        }
        true
    }

    /// Whether an item may have children that are not here yet. It has an
    /// arrow, and opening it sends [`TreeEvent::Load`].
    pub fn set_unloaded(&mut self, id: &Id, unloaded: bool) -> bool {
        let Some(item) = self.items.get_mut(id) else {
            return false;
        };
        if std::mem::replace(&mut item.unloaded, unloaded) != unloaded {
            self.touched.push(id.clone());
        }
        true
    }

    pub fn is_unloaded(&self, id: &Id) -> bool {
        self.items.get(id).is_some_and(|item| item.unloaded)
    }

    /// Makes the tree hold exactly these items, in this order, for programs
    /// that keep them elsewhere. What is open stays so. Costs little when
    /// nothing changed. Returns whether something did. Of two items with one
    /// id the first counts.
    pub fn sync(&mut self, items: impl IntoIterator<Item = TreeItem<Id>>) -> bool {
        let mut items = items.into_iter();
        let mut count = 0;
        let mut relabelled = false;
        let mut other = None;
        for item in items.by_ref() {
            match self.items.get_mut(&item.id) {
                Some(known) if known.order == count && known.wanted == item.parent => {
                    if known.label != item.label {
                        known.label = item.label;
                        self.touched.push(item.id);
                        relabelled = true;
                    }
                }
                // The same id for a second time.
                Some(known) if known.order < count => continue,
                _ => {
                    other = Some(item);
                    break;
                }
            }
            count += 1;
        }
        if other.is_none() && count == self.items.len() {
            if relabelled && !self.search.is_empty() {
                self.find();
            }
            return relabelled;
        }
        // From the first difference on it is all new.
        let mut new = BTreeMap::new();
        let mut order: Vec<Id> = Vec::with_capacity(count);
        let mut kept: Vec<(usize, Id)> = (self.items.iter())
            .filter(|(_, item)| item.order < count)
            .map(|(id, item)| (item.order, id.clone()))
            .collect();
        kept.sort_unstable_by_key(|(order, _)| *order);
        for (_, id) in kept {
            let mut item = self.items.remove(&id).expect("just listed");
            item.children.clear();
            item.parent = None;
            new.insert(id.clone(), item);
            order.push(id);
        }
        for item in other.into_iter().chain(items) {
            if new.contains_key(&item.id) {
                continue;
            }
            let old = self.items.get(&item.id);
            if old.is_none_or(|old| old.label != item.label) {
                self.touched.push(item.id.clone());
            }
            let entry = Item {
                parent: None,
                wanted: item.parent,
                children: Vec::new(),
                label: item.label,
                unloaded: old.is_some_and(|old| old.unloaded),
                order: order.len(),
            };
            new.insert(item.id.clone(), entry);
            order.push(item.id);
        }
        self.lost |= self.items.keys().any(|id| !new.contains_key(id));
        self.items = new;
        self.join(&order);
        self.toggled.retain(|id| self.items.contains_key(id));
        self.find();
        true
    }

    /// Puts all items below the parents that they want.
    fn join(&mut self, order: &[Id]) {
        self.top.clear();
        self.waiting.clear();
        self.circles.clear();
        for id in order {
            let wanted = self.items[id].wanted.clone();
            let parent = wanted.filter(|parent| {
                let there = self.items.contains_key(parent);
                if !there {
                    let waiting = self.waiting.entry(parent.clone()).or_default();
                    waiting.insert(id.clone());
                }
                there
            });
            match &parent {
                Some(parent) => {
                    let above = self.items.get_mut(parent).expect("just found");
                    above.children.push(id.clone());
                }
                None => self.top.push(id.clone()),
            }
            self.items.get_mut(id).expect("in the order").parent = parent;
        }
        // What can't be reached from the top goes in circles.
        let mut seen: BTreeSet<Id> = BTreeSet::new();
        let reach = |items: &BTreeMap<Id, Item<Id>>, seen: &mut BTreeSet<Id>, from: &Id| {
            let mut stack = vec![from.clone()];
            while let Some(id) = stack.pop() {
                if seen.insert(id.clone()) {
                    stack.extend(items[&id].children.iter().cloned());
                }
            }
        };
        for id in &self.top {
            reach(&self.items, &mut seen, id);
        }
        if seen.len() == self.items.len() {
            return;
        }
        for start in order {
            if seen.contains(start) {
                continue;
            }
            // Up until one comes again: that one is in the circle.
            let mut above = BTreeSet::new();
            let mut id = start.clone();
            while above.insert(id.clone()) {
                id = self.items[&id].parent.clone().expect("not at the top");
            }
            let item = self.items.get_mut(&id).expect("just found");
            let parent = item.parent.take().expect("not at the top");
            let siblings = &mut self.items.get_mut(&parent).expect("above it").children;
            siblings.retain(|child| *child != id);
            reach(&self.items, &mut seen, &id);
            self.top.push(id.clone());
            self.circles.insert(id);
        }
    }

    /// Puts an item that is nowhere below `parent`.
    fn link(&mut self, id: &Id, parent: Option<Id>, before: Option<&Id>) {
        let siblings = match &parent {
            Some(parent) => &mut self.items.get_mut(parent).expect("it is there").children,
            None => &mut self.top,
        };
        let place = before.and_then(|before| siblings.iter().position(|id| id == before));
        let place = place.unwrap_or(siblings.len());
        // The next one that has a row.
        let found = |id: &&Id| self.search.is_empty() || self.found.contains_key(id);
        let next = siblings[place..].iter().find(found).cloned();
        siblings.insert(place, id.clone());
        let first = siblings.len() == 1;
        self.items.get_mut(id).expect("it is there").parent = parent.clone();
        if !self.search.is_empty() {
            let item = &self.items[id];
            let alone = item.children.is_empty();
            if alone && !self.search.matches(&item.label) {
                return;
            }
            let seen = parent
                .as_ref()
                .is_none_or(|parent| self.found.contains_key(parent));
            if !alone || !seen {
                self.find();
                return;
            }
            self.found.insert(id.clone(), true);
        }
        if let Some(parent) = parent.as_ref().filter(|_| first) {
            self.touched.push(parent.clone());
        }
        let above = match &parent {
            None => None,
            Some(parent) => {
                let row = self.rows.iter().position(|row| row.id == *parent);
                let Some(row) = row.filter(|_| self.is_open(parent)) else {
                    return;
                };
                Some(row)
            }
        };
        let depth = above.map_or(0, |row| self.rows[row].depth + 1);
        let at = match next {
            Some(next) => self.rows.iter().position(|row| row.id == next),
            None => above.map(|row| self.below(row).end),
        };
        let at = at.unwrap_or(self.rows.len());
        let rows = self.rows_of(id, depth);
        self.replace(at..at, rows);
    }

    /// Takes an item out of its parent, with everything below it.
    fn unlink(&mut self, id: &Id) {
        let Some(item) = self.items.get_mut(id) else {
            return;
        };
        let parent = item.parent.take();
        let siblings = match &parent {
            Some(parent) => &mut self.items.get_mut(parent).expect("above it").children,
            None => &mut self.top,
        };
        siblings.retain(|child| child != id);
        if siblings.is_empty() {
            self.touched.extend(parent.clone());
        }
        if let Some(row) = self.rows.iter().position(|row| row.id == *id) {
            let below = self.below(row);
            self.replace(row..below.end, Vec::new());
        }
        // Its parent may have been found for this one only.
        if self.found.remove(id).is_some()
            && let Some(parent) = &parent
            && self.found.get(parent) == Some(&false)
            && !self.items[parent]
                .children
                .iter()
                .any(|c| self.found.contains_key(c))
        {
            self.find();
        }
    }

    /// The rows below the row `row`.
    fn below(&self, row: usize) -> Range<usize> {
        let depth = self.rows[row].depth;
        let rest = self.rows[row + 1..].iter();
        row + 1..row + 1 + rest.take_while(|row| row.depth > depth).count()
    }

    /// The rows that an item and what is open below it make.
    fn rows_of(&self, id: &Id, depth: usize) -> Vec<Shown<Id>> {
        let mut rows = Vec::new();
        let mut stack = vec![(id, depth)];
        let searching = !self.search.is_empty();
        while let Some((id, depth)) = stack.pop() {
            if searching && !self.found.contains_key(id) {
                continue;
            }
            rows.push(Shown {
                id: id.clone(),
                depth,
            });
            if self.is_open(id) {
                let children = self.items[id].children.iter().rev();
                stack.extend(children.map(|child| (child, depth + 1)));
            }
        }
        rows
    }

    fn replace(&mut self, range: Range<usize>, rows: Vec<Shown<Id>>) {
        if range.is_empty() && rows.is_empty() {
            return;
        }
        match &mut self.changes {
            RowChanges::All => {}
            // Rather all at once than one after another many times.
            RowChanges::Some(changes) if changes.len() >= 64 => self.changes = RowChanges::All,
            RowChanges::Some(changes) => changes.push((range.clone(), rows.len())),
            RowChanges::None => {
                self.changes = RowChanges::Some(vec![(range.clone(), rows.len())]);
            }
        }
        self.rows.splice(range, rows);
    }

    /// Shows only items with this in their label, and what they are below,
    /// open. Empty shows everything as it was.
    pub fn set_search(&mut self, typed: &str) -> bool {
        let search = Search::new(typed);
        if search == self.search {
            return false;
        }
        self.search = search;
        self.closed_found.clear();
        self.find();
        true
    }

    pub fn search(&self) -> &Search {
        &self.search
    }

    /// Works out all rows, and what the search finds.
    fn find(&mut self) {
        let before = std::mem::take(&mut self.found);
        if !self.search.is_empty() {
            let mut found = BTreeMap::new();
            for (id, item) in &self.items {
                if !self.search.matches(&item.label) {
                    continue;
                }
                found.insert(id.clone(), true);
                for above in self.parents(id) {
                    if found.contains_key(above) {
                        break;
                    }
                    found.insert(above.clone(), false);
                }
            }
            self.found = found;
        }
        let changed = |id: &&Id| before.get(id) != self.found.get(id);
        let both = before.keys().chain(self.found.keys());
        self.touched.extend(both.filter(changed).cloned());
        let mut rows = Vec::new();
        for id in &self.top {
            rows.extend(self.rows_of(id, 0));
        }
        self.rows = rows;
        self.changes = RowChanges::All;
    }

    /// Whether an item shows what is below it.
    pub fn is_open(&self, id: &Id) -> bool {
        if self.search.is_empty() {
            self.toggled.contains(id) != self.starts_open
        } else {
            !self.closed_found.contains(id)
        }
    }

    /// Opens or closes an item. During a search that lasts as long as the
    /// search. Returns whether it changed.
    pub fn set_open(&mut self, id: &Id, open: bool) -> bool {
        if !self.contains(id) || self.is_open(id) == open {
            return false;
        }
        let (set, there) = if self.search.is_empty() {
            (&mut self.toggled, open != self.starts_open)
        } else {
            (&mut self.closed_found, !open)
        };
        if there {
            set.insert(id.clone());
        } else {
            set.remove(id);
        }
        self.touched.push(id.clone());
        let Some(row) = self.rows.iter().position(|row| row.id == *id) else {
            return true;
        };
        if open {
            let mut rows = self.rows_of(id, self.rows[row].depth);
            rows.remove(0);
            self.replace(row + 1..row + 1, rows);
        } else {
            self.replace(self.below(row), Vec::new());
        }
        true
    }

    /// Opens or closes everything.
    pub fn set_all_open(&mut self, open: bool) {
        self.starts_open = open;
        self.toggled.clear();
        self.closed_found.clear();
        self.touched
            .extend(self.rows.iter().map(|row| row.id.clone()));
        self.find();
    }

    /// Opens what an item is below, so that it has a row. Returns whether it
    /// has one then: during a search it may not.
    pub fn reveal(&mut self, id: &Id) -> bool {
        let above: Vec<Id> = self.parents(id).cloned().collect();
        for id in above.iter().rev() {
            self.set_open(id, true);
        }
        self.contains(id) && (self.search.is_empty() || self.found.contains_key(id))
    }

    /// The rows from the top down.
    pub fn shown(&self) -> impl ExactSizeIterator<Item = TreeRow<'_, Id>> {
        self.rows.iter().map(|row| self.view(row))
    }

    /// The row at a place of [`shown`](Self::shown).
    pub fn row(&self, index: usize) -> Option<TreeRow<'_, Id>> {
        self.rows.get(index).map(|row| self.view(row))
    }

    fn view<'a>(&'a self, row: &'a Shown<Id>) -> TreeRow<'a, Id> {
        self.look(&row.id, row.depth)
    }

    fn look<'a>(&'a self, id: &'a Id, depth: usize) -> TreeRow<'a, Id> {
        let item = &self.items[id];
        let has_children = item.unloaded || !item.children.is_empty();
        TreeRow {
            id,
            label: &item.label,
            depth,
            has_children,
            open: has_children && self.is_open(id),
            matched: self.found.get(id).copied().unwrap_or(false),
        }
    }

    /// Whether items were removed since this was last asked.
    pub(crate) fn take_lost(&mut self) -> bool {
        std::mem::take(&mut self.lost)
    }

    pub(crate) fn take_changes(&mut self) -> (RowChanges, Vec<Id>) {
        let changes = std::mem::take(&mut self.changes);
        (changes, std::mem::take(&mut self.touched))
    }

    fn shown_ids(&self, range: Range<usize>) -> impl Iterator<Item = Id> + '_ {
        self.rows[range].iter().map(|row| row.id.clone())
    }
}

/// Where a dragged row lands relative to the row under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeDrop {
    Before,
    Into,
    After,
}

/// The drop position for a pointer `offset` from the top of a row of
/// `row_height`: the top quarter is before, the bottom quarter after,
/// the middle into.
pub fn drop_position(offset: f32, row_height: f32) -> TreeDrop {
    let f = offset / row_height.max(1.0);
    if f < 0.25 {
        TreeDrop::Before
    } else if f > 0.75 {
        TreeDrop::After
    } else {
        TreeDrop::Into
    }
}
