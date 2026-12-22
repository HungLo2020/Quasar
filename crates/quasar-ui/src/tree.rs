//! Trees: a hierarchy flattened into rows for a [`crate::Widget::VirtualList`].
//!
//! The host gives its items (an ID, the parent's ID and a label) in display
//! order; [`TreeState`] keeps which rows are expanded and the search text;
//! [`TreeState::rows`] produces the visible rows with depth and an expander
//! flag, so a scene tree of any size only builds the rows on screen.
//! [`drop_position`] turns a pointer over a row into "before", "into" or
//! "after" for drag-to-reparent.
use std::collections::{BTreeMap, BTreeSet};

/// One item of the hierarchy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeItem {
    pub id: String,
    pub parent: Option<String>,
    pub label: String,
}

impl TreeItem {
    pub fn new(id: impl Into<String>, parent: Option<&str>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            parent: parent.map(str::to_owned),
            label: label.into(),
        }
    }
}

/// A visible row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeRow {
    pub id: String,
    pub label: String,
    pub depth: usize,
    pub has_children: bool,
    pub expanded: bool,
    /// The row matches the filter itself (not only shown as an ancestor).
    pub matched: bool,
}

/// Expanded rows and the filter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TreeState {
    /// Collapsed items (everything else with children is expanded, so new
    /// nodes show up).
    pub collapsed: BTreeSet<String>,
    /// Case-insensitive search text; empty shows everything.
    pub filter: String,
}

impl TreeState {
    /// Expands or collapses `id`.
    pub fn toggle(&mut self, id: &str) {
        if !self.collapsed.remove(id) {
            self.collapsed.insert(id.to_owned());
        }
    }

    pub fn set_expanded(&mut self, id: &str, expanded: bool) {
        if expanded {
            self.collapsed.remove(id);
        } else {
            self.collapsed.insert(id.to_owned());
        }
    }

    /// Expands every ancestor of `id` so its row is visible.
    pub fn reveal(&mut self, items: &[TreeItem], id: &str) {
        self.reveal_all(items, [id]);
    }

    /// [`reveal`](Self::reveal) for many items at once, which is much
    /// quicker than one after the other.
    pub fn reveal_all<'a>(&mut self, items: &[TreeItem], ids: impl IntoIterator<Item = &'a str>) {
        if self.collapsed.is_empty() {
            return;
        }
        let parents: BTreeMap<&str, Option<&str>> = items
            .iter()
            .map(|i| (i.id.as_str(), i.parent.as_deref()))
            .collect();
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for id in ids {
            let mut p = parents.get(id).copied().flatten();
            // The ancestors of a seen one are expanded already.
            while let Some(pid) = p.filter(|p| seen.insert(p)) {
                self.collapsed.remove(pid);
                p = parents.get(pid).copied().flatten();
            }
        }
    }

    /// The visible rows. Children follow their parent; items whose parent
    /// is missing are shown at the top level. With a filter, matching rows
    /// and their ancestors are shown, expanded.
    pub fn rows(&self, items: &[TreeItem]) -> Vec<TreeRow> {
        let mut children: BTreeMap<Option<&str>, Vec<&TreeItem>> = BTreeMap::new();
        let ids: BTreeSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
        for item in items {
            let parent = item.parent.as_deref().filter(|p| ids.contains(p));
            children.entry(parent).or_default().push(item);
        }
        let needle = self.filter.to_lowercase();
        let matches = |i: &TreeItem| {
            needle.is_empty()
                || i.label.to_lowercase().contains(&needle)
                || i.id.to_lowercase().contains(&needle)
        };
        // With a filter: which items are shown (matching or above a match).
        let mut shown: BTreeSet<&str> = BTreeSet::new();
        if !needle.is_empty() {
            let parents: BTreeMap<&str, Option<&str>> = items
                .iter()
                .map(|i| (i.id.as_str(), i.parent.as_deref()))
                .collect();
            for item in items.iter().filter(|i| matches(i)) {
                let mut id = Some(item.id.as_str());
                let mut guard = 0;
                while let Some(x) = id
                    && guard < 4096
                    && shown.insert(x)
                {
                    id = parents.get(x).copied().flatten();
                    guard += 1;
                }
            }
        }
        let mut out = Vec::new();
        let mut stack: Vec<(&TreeItem, usize)> = children
            .get(&None)
            .map(|v| v.iter().rev().map(|i| (*i, 0)).collect())
            .unwrap_or_default();
        let mut visited = BTreeSet::new();
        while let Some((item, depth)) = stack.pop() {
            if !visited.insert(item.id.as_str()) {
                continue;
            }
            if !needle.is_empty() && !shown.contains(item.id.as_str()) {
                continue;
            }
            let kids = children.get(&Some(item.id.as_str()));
            let has_children = kids.is_some_and(|k| !k.is_empty());
            let expanded =
                has_children && (!needle.is_empty() || !self.collapsed.contains(&item.id));
            out.push(TreeRow {
                id: item.id.clone(),
                label: item.label.clone(),
                depth,
                has_children,
                expanded,
                matched: !needle.is_empty() && matches(item),
            });
            if expanded && let Some(kids) = kids {
                for k in kids.iter().rev() {
                    stack.push((k, depth + 1));
                }
            }
        }
        out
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

/// The x offset of a row's label: `indent` per depth level plus room for
/// the expander.
pub fn row_indent(row: &TreeRow, indent: f32) -> f32 {
    indent * (row.depth as f32 + 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<TreeItem> {
        vec![
            TreeItem::new("world", None, "World"),
            TreeItem::new("room", Some("world"), "Room"),
            TreeItem::new("lamp", Some("room"), "Lamp"),
            TreeItem::new("door", Some("world"), "Door"),
            TreeItem::new("orphan", Some("gone"), "Orphan"),
        ]
    }

    #[test]
    fn rows_follow_parents_and_collapse() {
        let mut state = TreeState::default();
        let rows = state.rows(&items());
        let ids: Vec<(&str, usize)> = rows.iter().map(|r| (r.id.as_str(), r.depth)).collect();
        assert_eq!(
            ids,
            [
                ("world", 0),
                ("room", 1),
                ("lamp", 2),
                ("door", 1),
                ("orphan", 0)
            ]
        );
        state.toggle("room");
        let rows = state.rows(&items());
        assert_eq!(rows.len(), 4);
        assert!(rows[1].has_children && !rows[1].expanded);
        state.reveal(&items(), "lamp");
        assert_eq!(state.rows(&items()).len(), 5);
    }

    #[test]
    fn filter_shows_matches_and_their_ancestors() {
        let state = TreeState {
            filter: "LAMP".into(),
            collapsed: ["room".to_owned()].into(),
        };
        let rows = state.rows(&items());
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["world", "room", "lamp"]);
        assert!(rows[2].matched && !rows[1].matched);
    }

    #[test]
    fn many_rows_stay_cheap() {
        let items: Vec<TreeItem> = (0..100_000)
            .map(|i| {
                TreeItem::new(
                    format!("n{i}"),
                    (i > 0).then_some("n0"),
                    format!("Node {i}"),
                )
            })
            .collect();
        let rows = TreeState::default().rows(&items);
        assert_eq!(rows.len(), 100_000);
        assert_eq!(drop_position(2.0, 20.0), TreeDrop::Before);
        assert_eq!(drop_position(10.0, 20.0), TreeDrop::Into);
        assert_eq!(drop_position(19.0, 20.0), TreeDrop::After);
    }
}
