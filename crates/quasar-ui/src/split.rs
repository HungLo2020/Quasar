//! Panes side by side or above each other, with handles between them.
//!
//! [`SplitPanes`] is for a page of a few parts whose sizes the person sets:
//! a game's workshop, a map with a list beside it. For panels that are
//! dragged about, stacked and floated there is [`crate::dock`]; both work
//! out sizes with [`pane_sizes`].
//!
//! Each frame, after [`Ui::update`], give every event to
//! [`SplitPanes::handle`], then call [`SplitPanes::refresh`], and
//! [`Ui::layout`] once more if it says so. What a pane holds is the
//! program's: [`SplitPanes::pane`] is a node to add widgets to, and
//! [`Ui::rect`] says where it is, to draw something there.
//!
//! ```
//! use quasar_ui::split::{Pane, Panes, SplitPanes};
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
//! let mut panes = SplitPanes::new(Panes::row([
//!     Pane::fixed("parts", 240.0).at_least(160.0).foldable(),
//!     Pane::share("middle", 1.0).with(Panes::column([
//!         Pane::share("view", 3.0),
//!         Pane::share("stats", 1.0).at_least(60.0),
//!     ])),
//!     Pane::fixed("settings", 280.0).at_least(200.0),
//! ]));
//! panes.attach(&mut ui, page, LayoutItem::fill())?;
//! let title = Widget::label(UiText::literal("Parts"), TextStyle::Heading);
//! ui.add_child(panes.pane("parts").unwrap(), title, LayoutItem::auto())?;
//! # Ok::<(), UiError>(())
//! ```
use crate::math::{Edges, Rect, Vec2};
use crate::paint::PaintCommand;
use crate::paint_widgets::Painted;
use crate::widget::*;
use crate::{Modifiers, PointerButton, Ui, UiError, UiResult};
use std::collections::BTreeMap;

/// How large a pane wants to be.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum PaneSize {
    /// A part of what the fixed ones leave, by weight. It grows and shrinks
    /// with the window.
    Share(f32),
    /// In logical units, whatever the window's size.
    Fixed(f32),
}

/// What one pane asks of [`pane_sizes`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneLimits {
    pub size: PaneSize,
    pub min: f32,
    pub max: f32,
    /// It takes no room.
    pub folded: bool,
}

impl PaneLimits {
    pub const fn share(weight: f32) -> Self {
        Self {
            size: PaneSize::Share(weight),
            min: 0.0,
            max: f32::INFINITY,
            folded: false,
        }
    }

    fn clamp(&self, size: f32) -> f32 {
        if self.folded {
            return 0.0;
        }
        size.max(self.min).min(self.max.max(self.min))
    }
}

/// How large each pane is in `room`, which they fill between them, in whole
/// units. Fixed ones come first and the others share the rest. Where there
/// is too little room the least sizes give way too, in proportion.
pub fn pane_sizes(panes: &[PaneLimits], room: f32) -> Vec<f32> {
    let room = if room.is_finite() { room.max(0.0) } else { 0.0 };
    let weight = |pane: &PaneLimits| match pane.size {
        PaneSize::Share(weight) if weight.is_finite() && !pane.folded => weight.max(1e-6),
        _ => 0.0,
    };
    let mut sizes: Vec<f32> = (panes.iter())
        .map(|pane| match pane.size {
            PaneSize::Fixed(size) if size.is_finite() => pane.clamp(size),
            PaneSize::Fixed(_) => pane.clamp(0.0),
            PaneSize::Share(_) => 0.0,
        })
        .collect();
    // Shares that run into a limit get that, and the rest share again.
    let mut open: Vec<usize> = (0..panes.len())
        .filter(|i| weight(&panes[*i]) > 0.0)
        .collect();
    while !open.is_empty() {
        let weights: f32 = open.iter().map(|i| weight(&panes[*i])).sum();
        let taken: f32 = (0..panes.len())
            .filter(|i| !open.contains(i))
            .map(|i| sizes[i])
            .sum();
        let rest = (room - taken).max(0.0);
        let mut over = 0.0;
        for i in &open {
            let wants = rest * weight(&panes[*i]) / weights;
            sizes[*i] = panes[*i].clamp(wants);
            over += sizes[*i] - wants;
        }
        // Too much was given: those at their least size are settled, or else
        // those at their largest.
        let before = open.len();
        open.retain(|i| {
            let wants = rest * weight(&panes[*i]) / weights;
            let settled = if over > 0.0 {
                sizes[*i] > wants
            } else {
                sizes[*i] < wants
            };
            !settled
        });
        if open.len() == before {
            break;
        }
    }
    let total: f32 = sizes.iter().sum();
    if total > room {
        // Fixed ones shrink to their least size, then all of them.
        let spare: f32 = (sizes.iter().zip(panes))
            .map(|(size, pane)| (size - pane.clamp(0.0)).max(0.0))
            .sum();
        let part = if spare > 0.0 {
            ((total - room) / spare).min(1.0)
        } else {
            0.0
        };
        for (size, pane) in sizes.iter_mut().zip(panes) {
            *size -= (*size - pane.clamp(0.0)).max(0.0) * part;
        }
        let total: f32 = sizes.iter().sum();
        if total > room {
            sizes.iter_mut().for_each(|size| *size *= room / total);
        }
    } else if total < room
        && let Some(last) = panes.iter().rposition(|pane| !pane.folded)
    {
        // Somebody has to fill the window.
        let share = panes.iter().rposition(|pane| weight(pane) > 0.0);
        sizes[share.unwrap_or(last)] += room - total;
    }
    // Whole units, without the error adding up.
    let mut end = 0.0_f32;
    for size in &mut sizes {
        let start = end.round();
        end += *size;
        *size = end.round() - start;
    }
    sizes
}

/// Where the edge between two panes goes that together have `room`, when it
/// is dragged to `at` from the start of the first.
pub fn pane_edge(before: &PaneLimits, after: &PaneLimits, room: f32, at: f32) -> f32 {
    let least = before.min.max(room - after.max.max(after.min));
    let most = before.max.max(before.min).min(room - after.min);
    if least > most {
        // Too little room for both: as much for one as for the other.
        return room * 0.5;
    }
    at.clamp(least, most)
}

/// One pane of [`Panes`].
#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    name: String,
    size: PaneSize,
    /// The size it goes back to.
    start: PaneSize,
    min: f32,
    max: f32,
    foldable: bool,
    folded: bool,
    starts_folded: bool,
    inner: Option<Panes>,
}

impl Pane {
    fn new(name: impl Into<String>, size: PaneSize) -> Self {
        Self {
            name: name.into(),
            size,
            start: size,
            min: 40.0,
            max: f32::INFINITY,
            foldable: false,
            folded: false,
            starts_folded: false,
            inner: None,
        }
    }

    /// A part of the room that the fixed panes leave, by weight.
    pub fn share(name: impl Into<String>, weight: f32) -> Self {
        Self::new(name, PaneSize::Share(weight))
    }

    /// So many logical units, whatever the size of the window.
    pub fn fixed(name: impl Into<String>, size: f32) -> Self {
        Self::new(name, PaneSize::Fixed(size))
    }

    /// Its least size in logical units; 40 to start with.
    pub fn at_least(mut self, min: f32) -> Self {
        self.min = min.max(0.0);
        self
    }

    pub fn at_most(mut self, max: f32) -> Self {
        self.max = max;
        self
    }

    /// The person can fold it away: with Enter on the handle, or by dragging
    /// it far below its least size.
    pub fn foldable(mut self) -> Self {
        self.foldable = true;
        self
    }

    /// Folded to start with.
    pub fn folded(mut self) -> Self {
        self.foldable = true;
        self.folded = true;
        self.starts_folded = true;
        self
    }

    /// Splits it again.
    pub fn with(mut self, panes: Panes) -> Self {
        self.inner = Some(panes);
        self
    }

    fn limits(&self, scale: f32) -> PaneLimits {
        PaneLimits {
            size: match self.size {
                PaneSize::Fixed(size) => PaneSize::Fixed(size * scale),
                share => share,
            },
            min: self.min * scale,
            max: self.max * scale,
            folded: self.folded,
        }
    }
}

/// Panes in a row or a column.
#[derive(Clone, Debug, PartialEq)]
pub struct Panes {
    direction: StackDirection,
    panes: Vec<Pane>,
}

impl Panes {
    /// Side by side.
    pub fn row(panes: impl IntoIterator<Item = Pane>) -> Self {
        Self {
            direction: StackDirection::Horizontal,
            panes: panes.into_iter().collect(),
        }
    }

    /// Above each other.
    pub fn column(panes: impl IntoIterator<Item = Pane>) -> Self {
        Self {
            direction: StackDirection::Vertical,
            panes: panes.into_iter().collect(),
        }
    }

    fn find(&self, name: &str) -> Option<&Pane> {
        self.panes.iter().find_map(|pane| {
            if pane.name == name {
                return Some(pane);
            }
            pane.inner.as_ref()?.find(name)
        })
    }

    fn each(&mut self, change: &mut impl FnMut(&mut Pane)) {
        for pane in &mut self.panes {
            change(pane);
            if let Some(inner) = &mut pane.inner {
                inner.each(change);
            }
        }
    }

    fn at_mut(&mut self, path: &[usize]) -> Option<&mut Panes> {
        match path {
            [] => Some(self),
            [first, rest @ ..] => self.panes.get_mut(*first)?.inner.as_mut()?.at_mut(rest),
        }
    }
}

/// The size of a pane that the person set.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PaneState {
    pub size: PaneSize,
    #[cfg_attr(feature = "serde", serde(default))]
    pub folded: bool,
}

/// The sizes of all panes by their names, to save and to put back
/// ([`SplitPanes::state`]).
pub type SplitState = BTreeMap<String, PaneState>;

/// What the person did with [`SplitPanes`].
#[derive(Clone, Debug, PartialEq)]
pub enum SplitEvent {
    /// Sizes changed, maybe while a handle is still held.
    Resized,
    /// The person is done: worth saving.
    Settled,
    Folded {
        pane: String,
        folded: bool,
    },
}

/// How wide handles are, in logical units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HandleSize {
    /// The room between two panes.
    pub gap: f32,
    /// How far a handle can be taken past the gap, on both sides.
    pub grab: f32,
    /// How far one press of an arrow moves it; five times as far with Shift.
    pub step: f32,
}

impl Default for HandleSize {
    fn default() -> Self {
        Self {
            gap: 6.0,
            grab: 3.0,
            step: 10.0,
        }
    }
}

#[derive(Clone, Debug)]
struct Handle {
    node: NodeId,
    /// The panes it is in, and which it follows.
    path: Vec<usize>,
    index: usize,
    direction: StackDirection,
    /// Where the pane before it starts, in physical units of the whole.
    start: f32,
    /// How large both panes beside it are together, and the first.
    room: f32,
    at: f32,
}

/// Panes with handles. See the module docs.
#[derive(Clone, Debug)]
pub struct SplitPanes {
    panes: Panes,
    pub handles: HandleSize,
    root: Option<NodeId>,
    nodes: BTreeMap<String, NodeId>,
    laid: Vec<Handle>,
    /// The handle that is held, and how far from its edge.
    held: Option<(NodeId, f32)>,
}

impl SplitPanes {
    pub fn new(panes: Panes) -> Self {
        Self {
            panes,
            handles: HandleSize::default(),
            root: None,
            nodes: BTreeMap::new(),
            laid: Vec::new(),
            held: None,
        }
    }

    pub fn with_handles(mut self, handles: HandleSize) -> Self {
        self.handles = handles;
        self
    }

    /// Adds the panes under `parent`. A program that builds its interface
    /// anew attaches them again.
    pub fn attach(&mut self, ui: &mut Ui, parent: NodeId, item: LayoutItem) -> UiResult<NodeId> {
        let root = holder(ui, parent, PanelLayout::Absolute, item)?;
        self.nodes.clear();
        self.laid.clear();
        let panes = self.panes.clone();
        self.add(ui, root, &panes, &mut Vec::new())?;
        self.root = Some(root);
        self.refresh(ui)?;
        Ok(root)
    }

    fn add(
        &mut self,
        ui: &mut Ui,
        parent: NodeId,
        panes: &Panes,
        path: &mut Vec<usize>,
    ) -> UiResult<()> {
        for (i, pane) in panes.panes.iter().enumerate() {
            let layout = match pane.inner {
                Some(_) => PanelLayout::Absolute,
                None => PanelLayout::default(),
            };
            let node = holder(ui, parent, layout, LayoutItem::auto())?;
            self.nodes.insert(pane.name.clone(), node);
            if let Some(inner) = &pane.inner {
                path.push(i);
                self.add(ui, node, inner, path)?;
                path.pop();
            }
        }
        // Above the panes, so that they can be taken a little past the gap.
        for (index, pair) in panes.panes.windows(2).enumerate() {
            let label = format!("Between {} and {}", pair[0].name, pair[1].name);
            let handle = Widget::Splitter {
                label: UiText::keyed(format!("split.{}", pair[0].name), label),
                direction: panes.direction,
                value: 0.0,
                min: 0.0,
                max: 0.0,
                step: self.handles.step,
            };
            let node = ui.add_child(parent, handle, LayoutItem::auto())?;
            ui.set_key(node, Some(format!("split:{}", pair[0].name)))?;
            ui.set_pointer_events(node, true)?;
            self.laid.push(Handle {
                node,
                path: path.clone(),
                index,
                direction: panes.direction,
                start: 0.0,
                room: 0.0,
                at: 0.0,
            });
        }
        Ok(())
    }

    /// The node of a pane: a vertical stack that cuts off what is too large.
    /// It is hidden while the pane is folded.
    pub fn pane(&self, name: &str) -> Option<NodeId> {
        self.nodes.get(name).copied()
    }

    /// The handle after a pane.
    pub fn handle_after(&self, name: &str) -> Option<NodeId> {
        let handle = self.laid.iter().find(|handle| {
            let mut panes = &self.panes;
            for i in &handle.path {
                match panes.panes.get(*i).and_then(|pane| pane.inner.as_ref()) {
                    Some(inner) => panes = inner,
                    None => return false,
                }
            }
            panes.panes[handle.index].name == name
        });
        handle.map(|handle| handle.node)
    }

    pub fn is_folded(&self, name: &str) -> bool {
        self.panes.find(name).is_some_and(|pane| pane.folded)
    }

    /// Folds a pane or brings it back, whether or not the person can.
    pub fn set_folded(&mut self, name: &str, folded: bool) {
        self.panes.each(&mut |pane| {
            if pane.name == name {
                pane.folded = folded;
            }
        });
    }

    pub fn set_size(&mut self, name: &str, size: PaneSize) {
        self.panes.each(&mut |pane| {
            if pane.name == name {
                pane.size = size;
            }
        });
    }

    /// Every pane as it was to start with: its size, and folded or not.
    pub fn reset(&mut self) {
        self.panes.each(&mut |pane| {
            pane.size = pane.start;
            pane.folded = pane.starts_folded;
        });
    }

    /// What to save.
    pub fn state(&self) -> SplitState {
        let mut state = SplitState::new();
        let mut all = self.panes.clone();
        all.each(&mut |pane| {
            let (size, folded) = (pane.size, pane.folded);
            state.insert(pane.name.clone(), PaneState { size, folded });
        });
        state
    }

    /// Puts back what [`state`](Self::state) gave. Panes that it doesn't
    /// name, and sizes that make no sense, change nothing.
    pub fn set_state(&mut self, state: &SplitState) {
        self.panes.each(&mut |pane| {
            let Some(saved) = state.get(&pane.name) else {
                return;
            };
            let sound = match saved.size {
                PaneSize::Share(size) | PaneSize::Fixed(size) => size.is_finite() && size > 0.0,
            };
            let same = std::mem::discriminant(&saved.size) == std::mem::discriminant(&pane.size);
            if sound && same {
                pane.size = saved.size;
            }
            pane.folded = saved.folded;
        });
    }

    /// Gives the panes and handles their places. Returns whether the
    /// interface has to be laid out again before it is painted.
    pub fn refresh(&mut self, ui: &mut Ui) -> UiResult<bool> {
        let root = self.root.ok_or(UiError::UnknownNode)?;
        let rect = ui.rect(root).unwrap_or(ui.viewport());
        let mut moved = false;
        let panes = std::mem::replace(&mut self.panes, Panes::row([]));
        let size = Vec2::new(rect.width, rect.height);
        let placed = self.place(ui, &panes, size, Vec2::ZERO, &mut Vec::new(), &mut moved);
        self.panes = panes;
        placed.map(|()| moved)
    }

    /// Places `panes` in `size`; `origin` is where they start in the whole.
    fn place(
        &mut self,
        ui: &mut Ui,
        panes: &Panes,
        size: Vec2,
        origin: Vec2,
        path: &mut Vec<usize>,
        moved: &mut bool,
    ) -> UiResult<()> {
        let scale = ui.scale().max(1e-3);
        let flat = panes.direction == StackDirection::Horizontal;
        let (along, across) = if flat {
            (size.x, size.y)
        } else {
            (size.y, size.x)
        };
        let gap = (self.handles.gap * scale).round();
        let grab = self.handles.grab * scale;
        let limits: Vec<PaneLimits> = panes.panes.iter().map(|p| p.limits(scale)).collect();
        let gaps = gap * panes.panes.len().saturating_sub(1) as f32;
        let sizes = pane_sizes(&limits, along - gaps);
        // A rectangle from numbers along and across the panes.
        let item = |at: f32, length: f32| {
            let (x, y, w, h) = if flat {
                (at, 0.0, length, across)
            } else {
                (0.0, at, across, length)
            };
            LayoutItem {
                offset: Vec2::new(x / scale, y / scale),
                ..LayoutItem::size(Length::Fixed(w / scale), Length::Fixed(h / scale))
            }
        };
        let mut put = |ui: &mut Ui, id: NodeId, item: LayoutItem, visible: bool| {
            let node = ui.node_mut(id)?;
            if node.item != item || node.visible != visible {
                node.item = item;
                node.visible = visible;
                *moved = true;
            }
            Ok::<(), UiError>(())
        };
        let mut at = 0.0;
        let mut starts = Vec::new();
        for (pane, length) in panes.panes.iter().zip(&sizes) {
            starts.push(at);
            let node = self.nodes[&pane.name];
            put(ui, node, item(at, *length), !pane.folded)?;
            at += length + gap;
        }
        let start = if flat { origin.x } else { origin.y };
        for handle in self.laid.iter_mut().filter(|handle| handle.path == *path) {
            let i = handle.index;
            handle.start = start + starts[i];
            handle.at = sizes[i];
            handle.room = sizes[i] + sizes[i + 1];
            let from = starts[i] + sizes[i] - grab;
            put(ui, handle.node, item(from, gap + grab * 2.0), true)?;
            let (before, after) = (&limits[i], &limits[i + 1]);
            let least = pane_edge(before, after, handle.room, 0.0);
            let most = pane_edge(before, after, handle.room, handle.room);
            let name = &mut ui.node_mut(handle.node)?.widget;
            if let Widget::Splitter {
                value, min, max, ..
            } = name
            {
                *value = handle.at / scale;
                (*min, *max) = (least.min(handle.at) / scale, most.max(handle.at) / scale);
            }
        }
        for (i, pane) in panes.panes.iter().enumerate() {
            let Some(inner) = pane.inner.as_ref().filter(|_| !pane.folded) else {
                continue;
            };
            let (size, origin) = if flat {
                let origin = Vec2::new(origin.x + starts[i], origin.y);
                (Vec2::new(sizes[i], across), origin)
            } else {
                let origin = Vec2::new(origin.x, origin.y + starts[i]);
                (Vec2::new(across, sizes[i]), origin)
            };
            path.push(i);
            self.place(ui, inner, size, origin, path, moved)?;
            path.pop();
        }
        Ok(())
    }

    /// What `event` means for the panes. Drags, the arrows, Home and End
    /// move a handle; Enter folds a pane that can be; a double-click, Delete
    /// or Backspace puts both panes back as they were to start with.
    pub fn handle(&mut self, ui: &Ui, event: &UiEvent) -> Vec<SplitEvent> {
        let id = match event {
            UiEvent::PointerPressed { id, .. }
            | UiEvent::Dragged { id, .. }
            | UiEvent::PointerReleased { id, .. }
            | UiEvent::DoubleClicked { id, .. }
            | UiEvent::Changed { id, .. }
            | UiEvent::Reset { id }
            | UiEvent::Activated { id } => *id,
            _ => return Vec::new(),
        };
        let Some(handle) = self.laid.iter().find(|handle| handle.node == id).cloned() else {
            return Vec::new();
        };
        let scale = ui.scale().max(1e-3);
        // Where the pointer is along the panes, from the start of the pane
        // before the handle.
        let along = |position: Vec2| {
            let root = self
                .root
                .and_then(|root| ui.rect(root))
                .unwrap_or(Rect::ZERO);
            let rect = ui.rect(id).unwrap_or(Rect::ZERO);
            let at = match handle.direction {
                StackDirection::Horizontal => rect.x + position.x - root.x,
                StackDirection::Vertical => rect.y + position.y - root.y,
            };
            at - handle.start
        };
        match event {
            UiEvent::PointerPressed {
                button: PointerButton::Primary,
                position,
                ..
            } => {
                self.held = Some((id, along(*position) - handle.at));
                Vec::new()
            }
            UiEvent::Dragged {
                button: PointerButton::Primary,
                position,
                ..
            } => match self.held {
                Some((held, grip)) if held == id => {
                    let at = along(*position) - grip;
                    self.move_edge(&handle, at, scale, true)
                }
                _ => Vec::new(),
            },
            UiEvent::PointerReleased {
                button: PointerButton::Primary,
                ..
            } => {
                self.held = None;
                vec![SplitEvent::Settled]
            }
            UiEvent::DoubleClicked {
                button: PointerButton::Primary,
                ..
            }
            | UiEvent::Reset { .. } => {
                self.held = None;
                if let Some(panes) = self.panes.at_mut(&handle.path) {
                    let shares = shares(&panes.panes);
                    for pane in &mut panes.panes[handle.index..handle.index + 2] {
                        pane.size = match (pane.start, shares) {
                            // In what the others count in by now.
                            (PaneSize::Share(weight), (now, start)) => {
                                PaneSize::Share(weight * now / start)
                            }
                            (fixed, _) => fixed,
                        };
                    }
                }
                vec![SplitEvent::Resized, SplitEvent::Settled]
            }
            UiEvent::Changed { value, .. } => {
                let at = value.as_f32().unwrap_or(0.0) * scale;
                let mut news = self.move_edge(&handle, at, scale, false);
                if !news.is_empty() {
                    news.push(SplitEvent::Settled);
                }
                news
            }
            UiEvent::Activated { .. } => {
                let Some(panes) = self.panes.at_mut(&handle.path) else {
                    return Vec::new();
                };
                let beside = &mut panes.panes[handle.index..handle.index + 2];
                let Some(pane) = beside.iter_mut().find(|pane| pane.foldable) else {
                    return Vec::new();
                };
                pane.folded = !pane.folded;
                let (pane, folded) = (pane.name.clone(), pane.folded);
                vec![SplitEvent::Folded { pane, folded }, SplitEvent::Settled]
            }
            _ => Vec::new(),
        }
    }

    /// Moves the edge at `handle` to `at`, in physical units from the start
    /// of the pane before it. A drag also folds panes and brings them back.
    fn move_edge(&mut self, handle: &Handle, at: f32, scale: f32, drags: bool) -> Vec<SplitEvent> {
        let mut news = Vec::new();
        let Some(panes) = self.panes.at_mut(&handle.path) else {
            return news;
        };
        let all = &mut panes.panes;
        let i = handle.index;
        if drags {
            for (pane, wants) in [(i, at), (i + 1, handle.room - at)] {
                let pane = &mut all[pane];
                let folds = pane.foldable && wants < pane.min * scale * 0.5;
                if folds != pane.folded && pane.foldable {
                    pane.folded = folds;
                    news.push(SplitEvent::Folded {
                        pane: pane.name.clone(),
                        folded: folds,
                    });
                }
            }
        }
        if all[i].folded || all[i + 1].folded {
            return news;
        }
        let (before, after) = (all[i].limits(scale), all[i + 1].limits(scale));
        let edge = pane_edge(&before, &after, handle.room, at).round();
        if edge == handle.at && news.is_empty() {
            return news;
        }
        // Everything that shares the room now counts in physical units, so
        // that the panes that did not move keep their size.
        let limits: Vec<PaneLimits> = all.iter().map(|pane| pane.limits(scale)).collect();
        let mut sizes: Vec<f32> = vec![0.0; all.len()];
        for other in &self.laid {
            if other.path == handle.path {
                sizes[other.index] = other.at;
                sizes[other.index + 1] = other.room - other.at;
            }
        }
        sizes[i] = edge;
        sizes[i + 1] = handle.room - edge;
        let shared: f32 = (sizes.iter().zip(&limits))
            .filter(|(_, l)| !l.folded && matches!(l.size, PaneSize::Share(_)))
            .map(|(size, _)| *size)
            .sum();
        let shared = shared.max(1.0);
        let weights: f32 = (limits.iter())
            .filter(|l| !l.folded)
            .map(|l| match l.size {
                PaneSize::Share(weight) => weight,
                PaneSize::Fixed(_) => 0.0,
            })
            .sum();
        for (pane, size) in all.iter_mut().zip(sizes) {
            pane.size = match pane.size {
                PaneSize::Fixed(_) if pane.folded => continue,
                PaneSize::Fixed(_) => PaneSize::Fixed(size / scale),
                PaneSize::Share(weight) if pane.folded => {
                    PaneSize::Share(weight / weights.max(1e-6))
                }
                PaneSize::Share(_) => PaneSize::Share(size.max(0.5) / shared),
            };
        }
        news.push(SplitEvent::Resized);
        news
    }
}

/// The weights of shares, as they are and as they were to start with.
fn shares(panes: &[Pane]) -> (f32, f32) {
    let weight = |size| match size {
        PaneSize::Share(weight) => weight,
        PaneSize::Fixed(_) => 0.0,
    };
    let now: f32 = panes.iter().map(|pane| weight(pane.size)).sum();
    let start: f32 = panes.iter().map(|pane| weight(pane.start)).sum();
    (now.max(1e-6), start.max(1e-6))
}

fn holder(ui: &mut Ui, parent: NodeId, layout: PanelLayout, item: LayoutItem) -> UiResult<NodeId> {
    let panel = Widget::Panel {
        layout,
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    };
    let node = ui.add_child(parent, panel, item)?;
    ui.set_style(node, Some(NodeStyle::transparent()))?;
    Ok(node)
}

impl Ui {
    /// Gives the keys to a focused [`Widget::Splitter`]. Returns what is left
    /// of the input when it took some.
    pub(crate) fn splitter_keys(
        &mut self,
        input: &UiInput,
        frame: &mut UiFrame,
    ) -> Option<UiInput> {
        let id = self.focus?;
        let Widget::Splitter {
            direction,
            value,
            min,
            max,
            step,
            ..
        } = &self.nodes.get(&id)?.widget
        else {
            return None;
        };
        let flat = *direction == StackDirection::Horizontal;
        let (less, more) = if flat {
            (input.left, input.right)
        } else {
            (input.up, input.down)
        };
        let far = input.active_modifiers() | Modifiers::SHIFT == input.active_modifiers();
        let step = if far { step * 5.0 } else { *step };
        let mut left = input.clone();
        let to = if less || more {
            Some(if more { value + step } else { value - step })
        } else if input.home {
            Some(*min)
        } else if input.end {
            Some(*max)
        } else {
            None
        };
        let to = to.map(|to| to.clamp(*min, max.max(*min)));
        if flat {
            (left.left, left.right) = (false, false);
        } else {
            (left.up, left.down) = (false, false);
        }
        (left.home, left.end) = (false, false);
        if let Some(to) = to {
            frame.events.push(UiEvent::Changed {
                id,
                value: UiValue::Float(to),
            });
        } else if input.activate {
            left.activate = false;
            frame.events.push(UiEvent::Activated { id });
        } else if input.backspace || input.delete {
            (left.backspace, left.delete) = (false, false);
            frame.events.push(UiEvent::Reset { id });
        } else {
            return None;
        }
        frame.consumed = true;
        frame.consumed_keyboard = true;
        Some(left)
    }

    pub(crate) fn paint_splitter(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node, entry, paint, ..
        } = at;
        let Widget::Splitter { direction, .. } = &node.widget else {
            return;
        };
        let (rect, scale) = (entry.rect, self.scale);
        if let Some(slice) = self.sprite_for(node, &Default::default()) {
            out.push(PaintCommand::slice(rect, slice, scale));
            return;
        }
        let held = self.held_splitter() == Some(node.id);
        let focused = node.state.focus_t > 0.5;
        let hot = held || focused || node.state.hovered;
        let width = (if hot { 2.0 } else { 1.0 } * scale).round().max(1.0);
        let color = if held || focused {
            self.theme.focus
        } else if hot {
            paint.accent
        } else {
            paint.track
        };
        let line = match direction {
            StackDirection::Horizontal => {
                let x = (rect.x + (rect.width - width) * 0.5).round();
                Rect::new(x, rect.y, width, rect.height)
            }
            StackDirection::Vertical => {
                let y = (rect.y + (rect.height - width) * 0.5).round();
                Rect::new(rect.x, y, rect.width, width)
            }
        };
        out.push(PaintCommand::Rect { rect: line, color });
    }

    /// The handle between panes that the primary button holds.
    pub(crate) fn held_splitter(&self) -> Option<NodeId> {
        let (id, _) = self.button_capture[PointerButton::Primary.index()]?;
        let widget = &self.nodes.get(&id)?.widget;
        matches!(widget, Widget::Splitter { .. }).then_some(id)
    }
}
