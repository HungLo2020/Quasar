//! [`TreeList`]: a [`Tree`] in a list.
use super::{RowChanges, Tree, TreeDrop};
use crate::data_list::{DataList, ListEvent, ListOptions, RowDrop, RowLook};
use crate::selection::{SelectHow, Selection};
use crate::widget::*;
use crate::{Ui, UiResult, Vec2};

/// Where dragged items would go.
#[derive(Clone, Debug, PartialEq)]
pub struct TreeMove<Id> {
    /// Without those that are below another one.
    pub ids: Vec<Id>,
    /// `None` is the top.
    pub parent: Option<Id>,
    /// The sibling that they come in front of; `None` is the end.
    pub before: Option<Id>,
}

/// What the person did with a [`TreeList`].
#[derive(Clone, Debug, PartialEq)]
pub enum TreeEvent<Id> {
    /// Something else is selected now ([`TreeList::selection`]).
    Selected,
    /// A double-click, or Enter.
    Opened(Id),
    /// An item was opened or closed.
    Folded { id: Id, open: bool },
    /// An item was opened whose children have to be added
    /// ([`Tree::set_unloaded`]).
    Load(Id),
    /// The secondary button went down at `at`, in physical pixels.
    Menu { id: Option<Id>, at: Vec2 },
    /// Items are dragged; `to` is where they would go.
    Dragging { to: Option<TreeMove<Id>>, at: Vec2 },
    /// They were let go. [`Tree::move_to`] makes the move, or the program
    /// does it to its own data.
    Dropped { to: Option<TreeMove<Id>>, at: Vec2 },
    /// Escape ended the drag, or none of the dragged items are left.
    DragCancelled,
}

/// A row to fill, for [`TreeList::refresh`].
#[derive(Clone, Copy, Debug)]
pub struct TreeRowView<'a, Id> {
    pub id: &'a Id,
    pub label: &'a str,
    pub depth: usize,
    pub has_children: bool,
    pub open: bool,
    /// See [`TreeRow::matched`](super::TreeRow::matched).
    pub matched: bool,
    pub index: usize,
    pub enabled: bool,
    pub selected: bool,
}

/// Shows a [`Tree`] with a [`DataList`], and works the same way: after each
/// [`Ui::update`] give it the events, change the tree, and call
/// [`refresh`](Self::refresh). Arrows, indents and the keys that open and
/// close are its own; the program fills the rest of each row.
#[derive(Debug)]
pub struct TreeList<Id> {
    tree: Tree<Id>,
    list: DataList<Id>,
    /// How far each level is set in, in logical units.
    pub indent: f32,
}

impl<Id: Clone + Ord> TreeList<Id> {
    pub fn new(tree: Tree<Id>, options: ListOptions) -> Self {
        let mut list = DataList::new(ListOptions {
            drop_into: true,
            ..options
        });
        list.folds = true;
        let mut new = Self {
            tree,
            list,
            indent: 14.0,
        };
        new.list
            .set_rows(new.tree.shown_ids(0..new.tree.rows.len()).collect());
        new.tree.take_changes();
        new
    }

    pub fn tree(&self) -> &Tree<Id> {
        &self.tree
    }

    /// For any change; the next [`refresh`](Self::refresh) shows it. Items
    /// that are removed are no longer selected or dragged then.
    pub fn tree_mut(&mut self) -> &mut Tree<Id> {
        &mut self.tree
    }

    /// The list that shows it, such as for [`DataList::scroll`] or
    /// [`DataList::row_node`].
    pub fn list(&self) -> &DataList<Id> {
        &self.list
    }

    /// For [`DataList::set_disabled`], [`DataList::touch`] and the like. Its
    /// rows are those of the tree: don't set them.
    pub fn list_mut(&mut self) -> &mut DataList<Id> {
        &mut self.list
    }

    pub fn selection(&self) -> &Selection<Id> {
        self.list.selection()
    }

    pub fn selection_mut(&mut self) -> &mut Selection<Id> {
        self.list.selection_mut()
    }

    /// See [`DataList::attach`].
    pub fn attach(&mut self, ui: &mut Ui, parent: NodeId, item: LayoutItem) -> UiResult<NodeId> {
        self.list.attach(ui, parent, item)
    }

    /// Opens what an item is below and scrolls to it.
    pub fn reveal(&mut self, id: &Id) {
        if self.tree.reveal(id) {
            self.list.reveal(id.clone());
        }
    }

    /// Removes an item with everything below it, also from the selection.
    pub fn remove(&mut self, id: &Id) -> Vec<Id> {
        let gone = self.tree.remove(id);
        self.forget_lost();
        gone
    }

    fn forget_lost(&mut self) {
        if self.tree.take_lost() {
            self.list.forget(|id| self.tree.contains(id));
        }
    }

    /// Gives the list the rows that changed in the tree.
    fn follow(&mut self) {
        self.forget_lost();
        let (changes, touched) = self.tree.take_changes();
        match changes {
            RowChanges::None => {}
            // The rows of an earlier change are not there to be given: only
            // the last one's are where it left them.
            RowChanges::Some(changes) if changes.len() == 1 => {
                let (range, count) = changes[0].clone();
                let new = range.start..range.start + count;
                self.list.splice(range, self.tree.shown_ids(new));
            }
            _ => {
                let rows = self.tree.shown_ids(0..self.tree.rows.len());
                self.list.set_rows(rows.collect());
            }
        }
        if touched.len() > 100 {
            self.list.touch_all();
        } else {
            for id in &touched {
                self.list.touch(id);
            }
        }
    }

    /// See [`DataList::refresh`].
    pub fn refresh(
        &mut self,
        ui: &mut Ui,
        mut fill: impl FnMut(&mut Ui, NodeId, TreeRowView<'_, Id>) -> UiResult<()>,
    ) -> UiResult<bool> {
        self.follow();
        let (tree, indent) = (&self.tree, self.indent);
        // The list has the rows that the tree has.
        let look = |index| {
            tree.row(index).map_or(RowLook::default(), |row| RowLook {
                indent: row.depth as f32 * indent,
                level: Some(row.depth),
                open: row.has_children.then_some(row.open),
            })
        };
        self.list.refresh_with(ui, look, |ui, node, view| {
            let Some(row) = tree.row(view.index) else {
                return Ok(());
            };
            let row = TreeRowView {
                id: view.id,
                label: row.label,
                depth: row.depth,
                has_children: row.has_children,
                open: row.open,
                matched: row.matched,
                index: view.index,
                enabled: view.enabled,
                selected: view.selected,
            };
            fill(ui, node, row)
        })
    }

    /// What `event` means for the tree. While items are dragged, `allow` says
    /// whether they may go somewhere; into themselves they never can.
    pub fn handle(
        &mut self,
        ui: &Ui,
        event: &UiEvent,
        mut allow: impl FnMut(&Tree<Id>, &TreeMove<Id>) -> bool,
    ) -> Vec<TreeEvent<Id>> {
        self.forget_lost();
        let mut news = Vec::new();
        for event in self.list.handle(ui, event) {
            match event {
                ListEvent::Selected => news.push(TreeEvent::Selected),
                ListEvent::Opened(id) => news.push(TreeEvent::Opened(id)),
                ListEvent::Menu { id, at } => news.push(TreeEvent::Menu { id, at }),
                ListEvent::DragCancelled => news.push(TreeEvent::DragCancelled),
                ListEvent::Dragging { over, at } => {
                    let to = self
                        .landing(over.as_ref())
                        .filter(|to| allow(&self.tree, to));
                    self.list.show_drop(over.filter(|_| to.is_some()));
                    news.push(TreeEvent::Dragging { to, at });
                }
                ListEvent::Dropped { over, at } => {
                    let to = self
                        .landing(over.as_ref())
                        .filter(|to| allow(&self.tree, to));
                    news.push(TreeEvent::Dropped { to, at });
                }
                ListEvent::Fold { id, open } => self.fold(id, open, &mut news),
            }
        }
        news
    }

    fn fold(&mut self, id: Id, open: bool, news: &mut Vec<TreeEvent<Id>>) {
        let item = self.tree.look(&id, 0);
        if item.has_children && item.open != open {
            self.tree.set_open(&id, open);
            if open && self.tree.is_unloaded(&id) {
                news.push(TreeEvent::Load(id.clone()));
            }
            self.follow();
            // Keys go on from what is still there.
            let cursor = self.list.selection().cursor();
            let hidden = cursor.is_some_and(|c| self.tree.parents(c).any(|above| *above == id));
            if !open && hidden {
                self.list.selection_mut().go_to(Some(id.clone()));
            }
            news.push(TreeEvent::Folded { id, open });
            return;
        }
        // To the first child, or up.
        let next = if open {
            self.tree
                .children(Some(&id))
                .iter()
                .find(|c| self.list.row_of(c).is_some())
        } else {
            self.tree.parent(&id)
        };
        let row = next.and_then(|next| self.list.row_of(next));
        if let Some(row) = row
            && self.list.go_to_row(row, SelectHow::Only)
        {
            news.push(TreeEvent::Selected);
        }
    }

    /// What letting go at `over` means.
    fn landing(&self, over: Option<&RowDrop<Id>>) -> Option<TreeMove<Id>> {
        let over = over.filter(|over| self.tree.contains(&over.id))?;
        let ids = self.tree.outermost(&self.list.dragged());
        let parent = self.tree.parent(&over.id).cloned();
        let next_of = |id: &Id| {
            let siblings = self.tree.children(self.tree.parent(id));
            let place = siblings.iter().position(|s| s == id)?;
            siblings.get(place + 1).cloned()
        };
        let (parent, before) = match over.place {
            _ if over.below => (None, None),
            TreeDrop::Into => (Some(over.id.clone()), None),
            TreeDrop::Before => (parent, Some(over.id.clone())),
            // Under an open one comes its first child.
            TreeDrop::After => match self.tree.children(Some(&over.id)).first() {
                Some(first) if self.tree.is_open(&over.id) => {
                    (Some(over.id.clone()), Some(first.clone()))
                }
                _ => (parent, next_of(&over.id)),
            },
        };
        // In front of the next one that stays.
        let before = std::iter::successors(before, next_of).find(|id| !ids.contains(id));
        let inside = parent.as_ref().is_some_and(|parent| {
            ids.contains(parent) || self.tree.parents(parent).any(|above| ids.contains(above))
        });
        (!inside).then_some(TreeMove {
            ids,
            parent,
            before,
        })
    }
}
