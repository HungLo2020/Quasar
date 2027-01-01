//! Lists of any length whose rows are made of widgets.
//!
//! A [`DataList`] shows ids of the program's own records in the order they
//! are given, already filtered and sorted. Only the rows in view, and a few
//! around them, exist as nodes; the program fills each with labels, icons or
//! controls when it comes into view. The list keeps the
//! [`Selection`], scrolls, and takes the pointer, the keyboard, a controller
//! and a screen reader. When the data changes, what the person had selected
//! and was looking at stays where it is.
//!
//! Each frame, after [`Ui::update`]:
//!
//! 1. give every event to [`DataList::handle`];
//! 2. change rows if the data changed ([`DataList::set_rows`]);
//! 3. call [`DataList::refresh`], and [`Ui::layout`] once more if it says so.
//!
//! ```
//! use quasar_ui::data_list::{DataList, ListOptions};
//! use quasar_ui::*;
//!
//! let mut ui = Ui::new(Theme::modern());
//! let page = ui.add_root(Widget::Panel {
//!     layout: PanelLayout::default(),
//!     padding: Edges::ZERO,
//!     clip: true,
//!     scrollable: false,
//! }, LayoutItem::fill(), Layer::Normal, false);
//!
//! let mut list = DataList::<u32>::new(ListOptions::multiple(24.0));
//! list.set_rows((0..100_000).collect());
//! list.attach(&mut ui, page, LayoutItem::fill())?;
//!
//! let window = Rect::new(0.0, 0.0, 400.0, 300.0);
//! for _ in 0..2 {
//!     let frame = ui.update(&UiInput::default(), window, 1.0, Edges::ZERO, &MonospaceMeasure, 0.016);
//!     for event in &frame.events {
//!         for news in list.handle(&ui, event) {
//!             println!("{news:?}");
//!         }
//!     }
//!     let moved = list.refresh(&mut ui, |ui, row, record| {
//!         let name = UiText::literal(format!("Part {}", record.id));
//!         ui.add_child(row, Widget::label(name, TextStyle::Body), LayoutItem::fill())?;
//!         Ok(())
//!     })?;
//!     if moved {
//!         ui.layout(window, 1.0, Edges::ZERO, &MonospaceMeasure);
//!     }
//! }
//! assert!(list.built_rows().count() < 20);
//! # Ok::<(), UiError>(())
//! ```
use crate::row_slots::{DropMark, FOLD, RowKey, RowSlot, RowSlots};
use crate::selection::{SelectHow, SelectKeys, Selection, SelectionMode, ShownRows};
use crate::tree::TreeDrop;
use crate::widget::*;
use crate::{Edges, PointerButton, Rect, Ui, UiError, UiResult, Vec2};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

mod heights;
use heights::Heights;

/// Rows built above and below those in view, so that a turn of the wheel
/// finds them there.
const SPARE: usize = 3;
/// The height assumed before the first layout, in logical units.
const UNKNOWN_HEIGHT: f32 = 600.0;

/// What moving with the keys does to the selection.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum KeySelect {
    /// It goes along, and Enter opens the row: a desktop list.
    #[default]
    Follow,
    /// It stays, and Enter, or the button of a controller that activates,
    /// adds a row or takes it out.
    Toggle,
}

/// How a [`DataList`] works.
#[derive(Clone, Debug, PartialEq)]
pub struct ListOptions {
    /// In logical units; [`DataList::set_row_heights`] gives rows others.
    pub row_height: f32,
    /// The space between what is in a row, and at both its ends.
    pub gap: f32,
    pub mode: SelectionMode,
    /// The modifiers that add to the selection.
    pub keys: SelectKeys,
    pub key_select: KeySelect,
    /// Rows can be dragged ([`ListEvent::Dragging`]).
    pub drag: bool,
    /// They can be let go on a row too, not only between two.
    pub drop_into: bool,
}

impl ListOptions {
    /// One row can be selected.
    pub fn single(row_height: f32) -> Self {
        Self {
            row_height,
            gap: 6.0,
            mode: SelectionMode::Single,
            keys: SelectKeys::default(),
            key_select: KeySelect::Follow,
            drag: false,
            drop_into: false,
        }
    }

    /// Several rows can be selected.
    pub fn multiple(row_height: f32) -> Self {
        Self {
            mode: SelectionMode::Multiple,
            ..Self::single(row_height)
        }
    }

    pub fn with_drag(mut self) -> Self {
        self.drag = true;
        self
    }
}

/// Where dragged rows would go.
#[derive(Clone, Debug, PartialEq)]
pub struct RowDrop<Id> {
    pub id: Id,
    pub place: TreeDrop,
    /// Below all rows, of which `id` is the last.
    pub below: bool,
}

/// What the person did with a [`DataList`].
#[derive(Clone, Debug, PartialEq)]
pub enum ListEvent<Id> {
    /// Something else is selected now ([`DataList::selection`]).
    Selected,
    /// A double-click, or Enter.
    Opened(Id),
    /// The arrow of a row in a tree, or Left and Right.
    Fold { id: Id, open: bool },
    /// The secondary button went down at `at`, on a row or below them all. A
    /// row that wasn't selected is now.
    Menu { id: Option<Id>, at: Vec2 },
    /// Rows ([`DataList::dragged`]) are dragged. `over` is where
    /// in this list they would go, `at` the pointer, in physical pixels.
    Dragging { over: Option<RowDrop<Id>>, at: Vec2 },
    /// They were let go.
    Dropped { over: Option<RowDrop<Id>>, at: Vec2 },
    /// Escape ended the drag, or the records it was about are gone
    /// ([`DataList::forget`]).
    DragCancelled,
}

/// A row to fill, for [`DataList::refresh`].
#[derive(Clone, Copy, Debug)]
pub struct RowView<'a, Id> {
    pub id: &'a Id,
    /// Its place in the list as it is shown.
    pub index: usize,
    pub enabled: bool,
    /// Selected when it is filled; [`DataList::touch`] fills it again.
    pub selected: bool,
}

/// Fold arrows and levels, which a tree adds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RowLook {
    pub indent: f32,
    pub level: Option<usize>,
    pub open: Option<bool>,
}

#[derive(Clone, Debug)]
struct Built<Id> {
    id: Id,
    slot: RowSlot,
    /// It has to be filled again.
    stale: bool,
}

#[derive(Clone, Debug)]
struct Press<Id> {
    id: Id,
    at: Vec2,
    /// Past the distance that makes it a drag.
    drags: bool,
    /// Selects this row alone if it turns out to be a click.
    click: bool,
    /// What was dragged from the start, in the order of the rows then.
    ids: Vec<Id>,
}

type RowHeights<Id> = Box<dyn Fn(&Id) -> f32 + Send + Sync>;

/// See the module docs. Every row needs an id of its own.
pub struct DataList<Id> {
    options: ListOptions,
    rows: Vec<Id>,
    disabled: BTreeSet<Id>,
    row_heights: Option<RowHeights<Id>>,
    heights: Heights,
    selection: Selection<Id>,
    node: Option<NodeId>,
    built: Vec<Built<Id>>,
    /// The first unit in view, in logical units.
    scroll: f64,
    /// `scroll` was changed here and not by the person.
    scrolled: bool,
    /// Has to come into view.
    reveal: Option<Id>,
    /// The height of the view, in logical units.
    view: f32,
    press: Option<Press<Id>>,
    /// Nothing is left of what was dragged, and nobody was told yet.
    cancelled: bool,
    over: Option<RowDrop<Id>>,
    pub(crate) folds: bool,
}

impl<Id: std::fmt::Debug> std::fmt::Debug for DataList<Id> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataList")
            .field("rows", &self.rows.len())
            .field("built", &self.built.len())
            .field("scroll", &self.scroll)
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

/// The rows as [`Selection`] sees them.
struct Shown<'a, Id> {
    rows: &'a [Id],
    disabled: &'a BTreeSet<Id>,
}

impl<Id: Ord> ShownRows<Id> for Shown<'_, Id> {
    fn count(&self) -> usize {
        self.rows.len()
    }
    fn id(&self, row: usize) -> &Id {
        &self.rows[row]
    }
    fn selectable(&self, row: usize) -> bool {
        self.disabled.is_empty() || !self.disabled.contains(&self.rows[row])
    }
    fn row_of(&self, id: &Id) -> Option<usize> {
        self.rows.iter().position(|i| i == id)
    }
}

impl<Id: Clone + Ord> DataList<Id> {
    pub fn new(options: ListOptions) -> Self {
        Self {
            heights: Heights::new(options.row_height),
            selection: Selection::new(options.mode),
            options,
            rows: Vec::new(),
            disabled: BTreeSet::new(),
            row_heights: None,
            node: None,
            built: Vec::new(),
            scroll: 0.0,
            scrolled: false,
            reveal: None,
            view: UNKNOWN_HEIGHT,
            press: None,
            cancelled: false,
            over: None,
            folds: false,
        }
    }

    pub fn options(&self) -> &ListOptions {
        &self.options
    }

    /// Adds the list's node under `parent` and returns it. A program that
    /// builds its interface anew attaches the list again; its place, its
    /// selection and a drag go on, and [`Ui::set_key`] keeps its focus.
    pub fn attach(&mut self, ui: &mut Ui, parent: NodeId, item: LayoutItem) -> UiResult<NodeId> {
        let list = Widget::VirtualList {
            rows: self.rows.len(),
            row_height: self.options.row_height,
            selected: None,
            action: None,
        };
        let node = ui.add_child(parent, list, item)?;
        ui.set_pointer_events(node, true)?;
        ui.node_mut(node)?.slots = Some(Box::default());
        self.node = Some(node);
        self.built.clear();
        self.scrolled = true;
        Ok(node)
    }

    /// The list's node, once it is attached.
    pub fn node(&self) -> Option<NodeId> {
        self.node
    }

    /// What is shown, from the top down.
    pub fn rows(&self) -> &[Id] {
        &self.rows
    }

    pub fn row_of(&self, id: &Id) -> Option<usize> {
        self.rows.iter().position(|row| row == id)
    }

    /// Shows these rows, in this order. The row that the person is at, or
    /// else the first in view that is still there, keeps its place on the
    /// screen. Selected rows that are no longer shown stay selected: those
    /// of removed records go with [`forget`](Self::forget). Rows that were
    /// already built are not filled again.
    pub fn set_rows(&mut self, rows: Vec<Id>) {
        if rows == self.rows {
            return;
        }
        // What is in view, the best to hold on to first.
        let mut held: Vec<(Id, f64)> = Vec::new();
        if self.scroll > 0.0 {
            let view = self.in_view();
            let cursor = self.selection.cursor();
            let cursor = view.clone().find(|row| Some(&self.rows[*row]) == cursor);
            for row in cursor.into_iter().chain(view) {
                let offset = self.heights.top(row) - self.scroll;
                held.push((self.rows[row].clone(), offset));
            }
        }
        self.rows = rows;
        self.measure();
        if held.is_empty() {
            return;
        }
        let wanted: BTreeMap<&Id, usize> = (held.iter().enumerate().rev())
            .map(|(rank, (id, _))| (id, rank))
            .collect();
        let mut best: Option<(usize, usize)> = None;
        for (row, id) in self.rows.iter().enumerate() {
            if let Some(rank) = wanted.get(id)
                && best.is_none_or(|(least, _)| *rank < least)
            {
                best = Some((*rank, row));
                if *rank == 0 {
                    break;
                }
            }
        }
        if let Some((rank, row)) = best {
            self.scroll = self.heights.top(row) - held[rank].1;
        }
        self.scrolled = true;
        self.clamp_scroll();
    }

    /// Puts `ids` in the place of the rows `range`, which costs less than
    /// all rows anew. What is in view stays there.
    pub fn splice(&mut self, range: Range<usize>, ids: impl IntoIterator<Item = Id>) {
        let end = range.end.min(self.rows.len());
        let range = range.start.min(end)..end;
        let (top, bottom) = (self.heights.top(range.start), self.heights.top(range.end));
        let rest = self.rows.len() - range.end;
        self.rows.splice(range, ids);
        self.measure();
        if self.scroll > top {
            let now = self.heights.top(self.rows.len() - rest);
            self.scroll = if self.scroll >= bottom {
                self.scroll + now - bottom
            } else {
                self.scroll.min(now)
            };
            self.scrolled = true;
        }
        self.clamp_scroll();
    }

    /// Asks `height` for the height of each row, in logical units, instead of
    /// giving all the same. `None` goes back to that.
    pub fn set_row_heights(&mut self, height: Option<impl Fn(&Id) -> f32 + Send + Sync + 'static>) {
        self.row_heights = height.map(|height| Box::new(height) as RowHeights<Id>);
        self.measure();
    }

    /// Asks for the height of one row again. Rows in view don't move for one
    /// above them.
    pub fn row_resized(&mut self, id: &Id) {
        let (Some(row), Some(height)) = (self.row_of(id), &self.row_heights) else {
            return;
        };
        let bottom = self.heights.top(row + 1);
        self.heights.set(row, height(id));
        if bottom <= self.scroll {
            self.scroll += self.heights.top(row + 1) - bottom;
            self.scrolled = true;
        }
        self.clamp_scroll();
    }

    fn measure(&mut self) {
        match &self.row_heights {
            Some(height) => self.heights.set_all(self.rows.iter().map(height)),
            None => {
                self.heights = Heights::new(self.options.row_height);
                self.heights.set_count(self.rows.len());
            }
        }
    }

    /// Rows that can't be selected or used. One that is selected already stays
    /// so, but can't be opened.
    pub fn set_disabled(&mut self, ids: impl IntoIterator<Item = Id>) {
        let ids: BTreeSet<Id> = ids.into_iter().collect();
        for built in &mut self.built {
            built.stale |= ids.contains(&built.id) != self.disabled.contains(&built.id);
        }
        let holds = self.press.take();
        self.press = holds.filter(|press| press.drags || !ids.contains(&press.id));
        self.disabled = ids;
    }

    pub fn is_enabled(&self, id: &Id) -> bool {
        !self.disabled.contains(id)
    }

    pub fn selection(&self) -> &Selection<Id> {
        &self.selection
    }

    /// For changes from outside; [`reveal`](Self::reveal) scrolls to them.
    pub fn selection_mut(&mut self) -> &mut Selection<Id> {
        &mut self.selection
    }

    /// Selects all rows that are shown.
    pub fn select_all(&mut self) -> bool {
        let shown = Shown {
            rows: &self.rows,
            disabled: &self.disabled,
        };
        self.selection.select_all(&shown)
    }

    /// Drops what is known of records for which `exists` doesn't hold.
    /// Returns whether that changed the selection.
    ///
    /// A drag goes on with the records that are left. Without any it ends,
    /// and the next [`handle`](Self::handle) says
    /// [`ListEvent::DragCancelled`]. Rows that [`set_rows`](Self::set_rows)
    /// only hides are still dragged.
    pub fn forget(&mut self, mut exists: impl FnMut(&Id) -> bool) -> bool {
        self.disabled.retain(&mut exists);
        if self.over.as_ref().is_some_and(|over| !exists(&over.id)) {
            self.over = None;
        }
        if let Some(press) = &mut self.press {
            let dragged = !press.ids.is_empty();
            press.ids.retain(&mut exists);
            if press.ids.is_empty() && (dragged || !exists(&press.id)) {
                self.cancelled |= press.drags;
                self.press = None;
            }
        }
        self.selection.retain(exists)
    }

    /// Scrolls to `id` at the next refresh if it is out of view.
    pub fn reveal(&mut self, id: Id) {
        self.reveal = Some(id);
    }

    /// How far the list is scrolled, in logical units.
    pub fn scroll(&self) -> f64 {
        self.scroll
    }

    pub fn set_scroll(&mut self, scroll: f64) {
        self.scroll = if scroll.is_finite() { scroll } else { 0.0 };
        self.scrolled = true;
        self.clamp_scroll();
    }

    /// Fills the row of `id` again at the next refresh, if it exists: its
    /// record changed. Controls in it keep the focus if they have keys
    /// ([`Ui::set_key`]).
    pub fn touch(&mut self, id: &Id) {
        for built in self.built.iter_mut().filter(|built| built.id == *id) {
            built.stale = true;
        }
    }

    /// Fills all rows in view again at the next refresh.
    pub fn touch_all(&mut self) {
        for built in &mut self.built {
            built.stale = true;
        }
    }

    /// The rows that have nodes, with their ids.
    pub fn built_rows(&self) -> impl Iterator<Item = (&Id, NodeId)> {
        self.built.iter().map(|built| (&built.id, built.slot.node))
    }

    /// The node of a row, if it is in view.
    pub fn row_node(&self, id: &Id) -> Option<NodeId> {
        self.built_rows().find(|row| row.0 == id).map(|row| row.1)
    }

    /// What is dragged, in the order the rows had when the drag began: the
    /// row that was pressed, or all selected ones in the list if it is one of
    /// them. Until the next press it is still there after a drop.
    pub fn dragged(&self) -> Vec<Id> {
        match &self.press {
            Some(press) if press.ids.is_empty() => self.taken_with(&press.id),
            Some(press) => press.ids.clone(),
            None => Vec::new(),
        }
    }

    /// The rows that a drag from the row `id` takes along.
    fn taken_with(&self, id: &Id) -> Vec<Id> {
        if !self.selection.contains(id) {
            return vec![id.clone()];
        }
        let shown = self.rows.iter().filter(|id| self.selection.contains(id));
        let all: Vec<Id> = shown.cloned().collect();
        if all.is_empty() {
            return vec![id.clone()];
        }
        all
    }

    pub fn is_dragging(&self) -> bool {
        self.press.as_ref().is_some_and(|press| press.drags)
    }

    /// Shows where dragged rows would go, or that they can't go there
    /// (`None`), until the pointer moves on.
    pub fn show_drop(&mut self, over: Option<RowDrop<Id>>) {
        self.over = over;
    }

    /// The rows in view.
    pub fn in_view(&self) -> Range<usize> {
        let end = self.scroll + f64::from(self.view);
        let first = self.heights.row_at(self.scroll);
        let last = self.heights.row_at(end - 0.001).saturating_add(1);
        first.min(self.rows.len())..last.min(self.rows.len()).max(first.min(self.rows.len()))
    }

    fn clamp_scroll(&mut self) {
        let end = self.heights.total() - f64::from(self.view);
        self.scroll = self.scroll.clamp(0.0, end.max(0.0));
    }

    /// Reads where the person scrolled to.
    fn look(&mut self, ui: &Ui) {
        let Some(node) = self.node.and_then(|id| ui.node(id)) else {
            return;
        };
        let scale = ui.scale().max(1e-3);
        if let Some(rect) = ui.rect(node.id) {
            self.view = rect.height / scale;
        } else if ui.viewport().height > 0.0 {
            self.view = ui.viewport().height / scale;
        }
        let now = f64::from(node.scroll.y / scale);
        // The same, but for what a smaller number format leaves out.
        if !self.scrolled && (now - self.scroll).abs() > 0.01 + now.abs() * 1e-6 {
            self.scroll = now;
        }
    }

    /// Builds the rows that came into view, with `fill` adding what is in
    /// them, and drops those that left. A row is a horizontal stack. One with
    /// the keyboard focus, or a button held, stays until that ends. Returns
    /// whether the interface has to be laid out again before it is painted.
    pub fn refresh(
        &mut self,
        ui: &mut Ui,
        fill: impl FnMut(&mut Ui, NodeId, RowView<'_, Id>) -> UiResult<()>,
    ) -> UiResult<bool> {
        self.refresh_with(ui, |_| RowLook::default(), fill)
    }

    pub(crate) fn refresh_with(
        &mut self,
        ui: &mut Ui,
        look: impl Fn(usize) -> RowLook,
        mut fill: impl FnMut(&mut Ui, NodeId, RowView<'_, Id>) -> UiResult<()>,
    ) -> UiResult<bool> {
        let list = self.node.ok_or(UiError::UnknownNode)?;
        self.look(ui);
        self.scroll_under_drag(ui);
        if let Some(row) = self.reveal.take().and_then(|id| self.row_of(&id)) {
            let (top, bottom) = (self.heights.top(row), self.heights.top(row + 1));
            let least = (bottom - f64::from(self.view)).min(top);
            let scroll = self.scroll.clamp(least, top);
            self.scrolled |= scroll != self.scroll;
            self.scroll = scroll;
        }
        let before = self.scroll;
        self.clamp_scroll();
        self.scrolled |= before != self.scroll;

        let view = self.in_view();
        let end = (view.end + SPARE).min(self.rows.len());
        let mut wanted: Vec<usize> = (view.start.saturating_sub(SPARE)..end).collect();
        self.keep_used(ui, &mut wanted);

        let mut old = std::mem::take(&mut self.built);
        let mut moved = self.scrolled;
        for row in wanted {
            let id = &self.rows[row];
            let enabled = !self.disabled.contains(id);
            let selected = self.selection.contains(id);
            let known = old.iter().position(|built| built.id == *id);
            let known = known.map(|at| old.swap_remove(at));
            let before = known.as_ref().map(|built| built.slot);
            let node = match before {
                Some(slot) => slot.node,
                None => self.add_row(ui, list)?,
            };
            if known.as_ref().is_none_or(|built| built.stale) {
                for child in ui.node(node).map_or(Vec::new(), |n| n.children.clone()) {
                    ui.remove(child)?;
                }
                let view = RowView {
                    id,
                    index: row,
                    enabled,
                    selected,
                };
                let filled = fill(ui, node, view);
                enable(ui, node, enabled);
                moved = true;
                if filled.is_err() {
                    // Its node is still known, so that it can go.
                    self.built.push(Built {
                        id: id.clone(),
                        slot: before.unwrap_or(RowSlot {
                            node,
                            row,
                            top: 0.0,
                            height: 0.0,
                            indent: 0.0,
                            open: None,
                            level: None,
                            selected: false,
                            cursor: false,
                        }),
                        stale: true,
                    });
                    self.built.extend(old);
                    return filled.map(|()| true);
                }
            }
            let look = look(row);
            let slot = RowSlot {
                node,
                row,
                top: self.heights.top(row),
                height: self.heights.height(row),
                indent: look.indent + if self.folds { FOLD } else { 0.0 },
                open: look.open,
                level: look.level,
                selected,
                cursor: self.selection.cursor() == Some(id),
            };
            moved |= before.is_none_or(|before| slot.moved_from(&before));
            self.built.push(Built {
                id: id.clone(),
                slot,
                stale: false,
            });
        }
        for gone in old {
            moved = true;
            // The program may have removed it with the rest of its page.
            let _ = ui.remove(gone.slot.node);
        }

        let cursor = self.built.iter().find(|built| built.slot.cursor);
        let cursor = cursor.map(|built| built.slot.row);
        let slots = RowSlots {
            slots: self.built.iter().map(|built| built.slot).collect(),
            height: self.heights.total(),
            folds: self.folds,
            drop: self.drop_mark(),
        };
        let scale = ui.scale();
        let (count, scroll) = (self.rows.len(), self.scroll);
        let node = ui.node_mut(list)?;
        // Tab goes down the rows.
        node.children.clear();
        node.children.extend(slots.slots.iter().map(|s| s.node));
        if self.scrolled {
            node.scroll.y = (scroll * f64::from(scale)) as f32;
        }
        if let Widget::VirtualList { rows, selected, .. } = &mut node.widget {
            moved |= *rows != count;
            (*rows, *selected) = (count, cursor);
        }
        node.slots = Some(Box::new(slots));
        self.scrolled = false;
        Ok(moved)
    }

    /// Adds rows out of view that the person is using to `wanted`.
    fn keep_used(&self, ui: &Ui, wanted: &mut Vec<usize>) {
        let held = ui.button_capture.iter().flatten().map(|(id, _)| *id);
        let used = ui.focus.into_iter().chain(ui.pointer_capture).chain(held);
        for id in used {
            let row = self.built.iter().find(|built| {
                built.slot.node != id && ui.is_descendant_or_self(id, built.slot.node)
            });
            let row = row.and_then(|built| match self.rows.get(built.slot.row) {
                Some(id) if *id == built.id => Some(built.slot.row),
                _ => self.row_of(&built.id),
            });
            if let Some(row) = row
                && let Err(at) = wanted.binary_search(&row)
            {
                wanted.insert(at, row);
            }
        }
    }

    fn add_row(&self, ui: &mut Ui, list: NodeId) -> UiResult<NodeId> {
        let gap = self.options.gap;
        let row = Widget::Panel {
            layout: PanelLayout::Stack {
                direction: StackDirection::Horizontal,
                gap,
            },
            padding: Edges {
                left: gap,
                right: gap,
                ..Edges::ZERO
            },
            clip: true,
            scrollable: false,
        };
        let row = ui.add_child(list, row, LayoutItem::fill())?;
        ui.set_style(row, Some(NodeStyle::transparent()))?;
        Ok(row)
    }

    fn drop_mark(&self) -> Option<DropMark> {
        let over = self.over.as_ref().filter(|_| self.is_dragging())?;
        let built = self.built.iter().find(|built| built.id == over.id)?;
        Some(DropMark {
            top: built.slot.top,
            height: built.slot.height,
            indent: built.slot.indent,
            place: over.place,
        })
    }

    /// Scrolls while something is dragged at the upper or the lower edge.
    fn scroll_under_drag(&mut self, ui: &Ui) {
        let rect = self.node.and_then(|node| ui.rect(node));
        let (true, Some(rect), Some(at)) = (self.is_dragging(), rect, ui.pointer()) else {
            return;
        };
        let height = self.options.row_height;
        let edge = height * ui.scale() * 0.75;
        if at.x < rect.x || at.x > rect.right() {
            return;
        }
        let step = if at.y < rect.y + edge {
            -0.25
        } else if at.y > rect.bottom() - edge {
            0.25
        } else {
            return;
        };
        self.scroll += step * f64::from(height);
        self.scrolled = true;
    }

    /// What `event` means for the list. It has to see every event of a
    /// frame, in order.
    pub fn handle(&mut self, ui: &Ui, event: &UiEvent) -> Vec<ListEvent<Id>> {
        let mut news = Vec::new();
        if std::mem::take(&mut self.cancelled) {
            news.push(ListEvent::DragCancelled);
        }
        self.look(ui);
        match event {
            UiEvent::RowKey { id, key, modifiers } if Some(*id) == self.node => {
                self.key(*key, *modifiers, &mut news);
            }
            UiEvent::PointerPressed {
                id,
                button,
                position,
                modifiers,
                ..
            } if Some(*id) == self.node => {
                self.pressed(ui, *button, *position, *modifiers, &mut news);
            }
            UiEvent::DoubleClicked {
                id,
                button: PointerButton::Primary,
                position,
                modifiers,
            } if Some(*id) == self.node && modifiers.is_empty() => {
                if let Some((row, false)) = self.row_at(ui, *position)
                    && self.is_enabled(&self.rows[row])
                {
                    news.push(ListEvent::Opened(self.rows[row].clone()));
                }
            }
            UiEvent::Dragged {
                id,
                button: PointerButton::Primary,
                position,
                ..
            } if Some(*id) == self.node && self.options.drag => {
                self.pulled(ui, *position);
                if self.is_dragging() {
                    self.over = self.drop_at(ui, *position);
                    news.push(ListEvent::Dragging {
                        over: self.over.clone(),
                        at: self.on_screen(ui, *position),
                    });
                }
            }
            UiEvent::PointerReleased {
                id,
                button: PointerButton::Primary,
                position,
                ..
            } if Some(*id) == self.node => {
                self.pulled(ui, *position);
                let over = self.drop_at(ui, *position);
                self.over = None;
                match self.press.take() {
                    Some(press) if press.drags => {
                        // Those let go are still to be asked for.
                        self.press = Some(Press {
                            drags: false,
                            click: false,
                            ..press
                        });
                        let at = self.on_screen(ui, *position);
                        news.push(ListEvent::Dropped { over, at });
                    }
                    Some(press) if press.click && self.selection.select(press.id.clone()) => {
                        news.push(ListEvent::Selected);
                    }
                    _ => {}
                }
            }
            UiEvent::Cancelled if self.is_dragging() => {
                self.press = None;
                self.over = None;
                news.push(ListEvent::DragCancelled);
            }
            _ => {}
        }
        news
    }

    /// Does `how` at a row and scrolls to it. Returns whether that changed
    /// the selection.
    pub(crate) fn go_to_row(&mut self, row: usize, how: SelectHow) -> bool {
        let toggles = self.options.key_select == KeySelect::Toggle;
        let how = if toggles { SelectHow::Move } else { how };
        let shown = Shown {
            rows: &self.rows,
            disabled: &self.disabled,
        };
        let changed = self.selection.click(&shown, row, how);
        self.reveal = self.selection.cursor().cloned();
        changed
    }

    fn key(&mut self, key: RowKey, held: crate::Modifiers, news: &mut Vec<ListEvent<Id>>) {
        let toggles = self.options.key_select == KeySelect::Toggle;
        let page = self.in_view().len().saturating_sub(1).max(1);
        let shown = Shown {
            rows: &self.rows,
            disabled: &self.disabled,
        };
        let cursor = self.selection.cursor().cloned();
        let changed = match key {
            RowKey::Move(to) => {
                let how = match self.options.keys.how_to_move(held) {
                    SelectHow::Only if toggles => SelectHow::Move,
                    how => how,
                };
                let changed = self.selection.step(&shown, to, page, how);
                self.reveal = self.selection.cursor().cloned();
                changed
            }
            RowKey::SelectAll => self.selection.select_all(&shown),
            RowKey::Toggle | RowKey::Open if toggles || key == RowKey::Toggle => {
                let row = cursor.and_then(|id| shown.row_of(&id));
                row.is_some_and(|row| {
                    let how = SelectHow::Toggle;
                    self.selection.click(&shown, row, how)
                })
            }
            RowKey::Open => {
                let can = |id: &Id| shown.row_of(id).is_some_and(|row| shown.selectable(row));
                let id = cursor.filter(can);
                news.extend(id.map(ListEvent::Opened));
                false
            }
            RowKey::Fold(open) => {
                news.extend(cursor.map(|id| ListEvent::Fold { id, open }));
                false
            }
            RowKey::Click(row) => self.selection.click(&shown, row, SelectHow::Only),
            RowKey::Toggle => false,
        };
        if changed {
            news.push(ListEvent::Selected);
        }
    }

    fn pressed(
        &mut self,
        ui: &Ui,
        button: PointerButton,
        position: Vec2,
        held: crate::Modifiers,
        news: &mut Vec<ListEvent<Id>>,
    ) {
        if !matches!(button, PointerButton::Primary | PointerButton::Secondary) {
            return;
        }
        let secondary = button == PointerButton::Secondary;
        if !secondary {
            self.press = None;
        }
        let how = self.options.keys.how(held);
        let Some((row, arrow)) = self.row_at(ui, position) else {
            // Beside them all.
            if how == SelectHow::Only && self.selection.clear() {
                news.push(ListEvent::Selected);
            }
            if secondary {
                let at = self.on_screen(ui, position);
                news.push(ListEvent::Menu { id: None, at });
            }
            return;
        };
        let id = self.rows[row].clone();
        if arrow && !secondary {
            let built = self.built.iter().find(|built| built.id == id);
            let open = built.and_then(|built| built.slot.open) != Some(true);
            news.push(ListEvent::Fold { id, open });
            return;
        }
        let shown = Shown {
            rows: &self.rows,
            disabled: &self.disabled,
        };
        if !shown.selectable(row) {
            return;
        }
        let selected = self.selection.contains(&id);
        // All of several may be dragged, or get a menu.
        let whole = selected && self.selection.len() > 1;
        let keeps = whole && (secondary || how == SelectHow::Only);
        let how = if secondary { SelectHow::Only } else { how };
        let how = if keeps { SelectHow::Move } else { how };
        if self.selection.click(&shown, row, how) {
            news.push(ListEvent::Selected);
        }
        if secondary {
            let at = self.on_screen(ui, position);
            let id = Some(id);
            news.push(ListEvent::Menu { id, at });
        } else {
            self.press = Some(Press {
                id,
                at: position,
                drags: false,
                click: keeps,
                ids: Vec::new(),
            });
        }
    }

    /// Makes a press that got far enough a drag.
    fn pulled(&mut self, ui: &Ui, position: Vec2) {
        let Some(press) = self.press.as_ref().filter(|_| self.options.drag) else {
            return;
        };
        let way = position - press.at;
        if press.drags || way.x.hypot(way.y) < crate::DRAG_THRESHOLD * ui.scale() {
            return;
        }
        let ids = self.taken_with(&press.id);
        if let Some(press) = &mut self.press {
            press.drags = true;
            press.ids = ids;
        }
    }

    fn on_screen(&self, ui: &Ui, position: Vec2) -> Vec2 {
        let rect = self.node.and_then(|node| ui.rect(node));
        let rect = rect.unwrap_or(Rect::ZERO);
        Vec2::new(rect.x + position.x, rect.y + position.y)
    }

    /// The row at a place in the list's node, and whether it is on the arrow.
    fn row_at(&self, ui: &Ui, position: Vec2) -> Option<(usize, bool)> {
        let scale = ui.scale().max(1e-3);
        let y = self.scroll + f64::from(position.y / scale);
        if y < 0.0 || y >= self.heights.total() {
            return None;
        }
        let row = self.heights.row_at(y);
        let built = self.built.iter().find(|built| built.slot.row == row);
        let arrow = built.is_some_and(|built| {
            let x = built.slot.indent - position.x / scale;
            built.slot.open.is_some() && (0.0..=FOLD).contains(&x)
        });
        (row < self.rows.len()).then_some((row, arrow))
    }

    fn drop_at(&self, ui: &Ui, position: Vec2) -> Option<RowDrop<Id>> {
        let rect = ui.rect(self.node?)?;
        let inside = position.x >= 0.0
            && position.x < rect.width
            && position.y >= 0.0
            && position.y < rect.height;
        if !inside {
            return None;
        }
        let Some((row, _)) = self.row_at(ui, position) else {
            // Below them all.
            return Some(RowDrop {
                id: self.rows.last()?.clone(),
                place: TreeDrop::After,
                below: true,
            });
        };
        let y = self.scroll + f64::from(position.y / ui.scale().max(1e-3));
        let offset = (y - self.heights.top(row)) as f32;
        let height = self.heights.height(row);
        let place = if self.options.drop_into {
            crate::tree::drop_position(offset, height)
        } else if offset < height * 0.5 {
            TreeDrop::Before
        } else {
            TreeDrop::After
        };
        Some(RowDrop {
            id: self.rows[row].clone(),
            place,
            below: false,
        })
    }
}

/// Enables or disables everything in a row.
fn enable(ui: &mut Ui, row: NodeId, enabled: bool) {
    let mut stack = vec![row];
    while let Some(id) = stack.pop() {
        let Ok(node) = ui.node_mut(id) else { continue };
        if !enabled || id == row {
            node.enabled = enabled;
        }
        stack.extend(&node.children);
    }
}
