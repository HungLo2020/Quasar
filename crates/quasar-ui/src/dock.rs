//! Docking: panels in tab stacks, arranged by resizable splits.
//!
//! A [`DockLayout`] is plain data (serializable with the `serde` feature),
//! so a tool saves it, an agent sets it and tests compare it. Each frame
//! [`DockLayout::arrange`] turns it into rectangles ([`DockFrame`]): one
//! [`DockStack`] per tab stack (its tab bar, its tabs and the content area
//! of the active panel) and one [`DockSplitter`] per split. The host builds
//! its panels into those rectangles and feeds pointer positions back:
//! [`DockFrame::hit`] says what is under the pointer, [`DockLayout::drag_splitter`]
//! resizes, [`DockLayout::activate`] switches tabs, [`DockLayout::dock`]
//! moves a panel next to or into another stack (with
//! [`DockFrame::drop_side`] choosing the side), and [`DockLayout::remove`]
//! closes one, collapsing empty splits.
//!
//! Panels can also *float*: [`DockLayout::float`] takes a panel out of
//! the tree into a [`DockFloat`] (the host shows it in a window of its
//! own, such as a second OS window), remembering where it was, and
//! [`DockLayout::dock_back`] puts a float's panels back there. The tree
//! operations ([`DockLayout::dock`], [`DockLayout::insert_tab`],
//! [`DockLayout::dock_edge`], [`DockLayout::apply_drop`]) take a panel
//! out of a float when they move it into the tree.
//!
//! [`DockArea`] is the ready-made interactive dock built on this data: it
//! adds tab bars, splitters and drop previews to a [`crate::Ui`] and turns
//! pointer input into layout changes, so a game or tool gets resizable,
//! movable, closable and maximizable panels by calling `build`, `finish`,
//! `event` and `pointer` once a frame (see its docs).
use crate::math::{Rect, Vec2};
use crate::split::{PaneLimits, pane_edge, pane_sizes};

mod area;
pub use area::{DockArea, DockAreaEvent, DockCursor, DockStyle, TAB_SCROLL_BUTTON};

/// How a split divides its rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DockAxis {
    /// `first` on the left, `second` on the right.
    Horizontal,
    /// `first` above, `second` below.
    Vertical,
}

/// A node of the layout tree.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DockNode {
    /// Two children sharing a rectangle; `ratio` is `first`'s share (0..1).
    Split {
        axis: DockAxis,
        ratio: f32,
        first: Box<DockNode>,
        second: Box<DockNode>,
    },
    /// Panels shown one at a time behind a tab bar.
    Tabs { panels: Vec<String>, active: usize },
}

impl DockNode {
    /// A tab stack.
    pub fn tabs(panels: &[&str]) -> Self {
        Self::Tabs {
            panels: panels.iter().map(|p| (*p).to_owned()).collect(),
            active: 0,
        }
    }

    /// A split.
    pub fn split(axis: DockAxis, ratio: f32, first: DockNode, second: DockNode) -> Self {
        Self::Split {
            axis,
            ratio,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    /// The node's panels, in tree order.
    pub fn panels_into_vec(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.panels_into(&mut out);
        out
    }

    fn panels_into(&self, out: &mut Vec<String>) {
        match self {
            Self::Split { first, second, .. } => {
                first.panels_into(out);
                second.panels_into(out);
            }
            Self::Tabs { panels, .. } => out.extend(panels.iter().cloned()),
        }
    }

    fn at_mut(&mut self, path: &[u8]) -> Option<&mut DockNode> {
        match (path.split_first(), self) {
            (None, node) => Some(node),
            (Some((0, rest)), Self::Split { first, .. }) => first.at_mut(rest),
            (Some((1, rest)), Self::Split { second, .. }) => second.at_mut(rest),
            _ => None,
        }
    }

    fn stack_path(&self, panel: &str, path: &mut Vec<u8>) -> bool {
        match self {
            Self::Tabs { panels, .. } => panels.iter().any(|p| p == panel),
            Self::Split { first, second, .. } => {
                path.push(0);
                if first.stack_path(panel, path) {
                    return true;
                }
                path.pop();
                path.push(1);
                if second.stack_path(panel, path) {
                    return true;
                }
                path.pop();
                false
            }
        }
    }

    /// Removes `panel`; returns whether it was found. Empty stacks collapse
    /// into their sibling.
    fn remove(&mut self, panel: &str) -> bool {
        match self {
            Self::Tabs { panels, active } => {
                let Some(i) = panels.iter().position(|p| p == panel) else {
                    return false;
                };
                panels.remove(i);
                if *active > i || *active >= panels.len() {
                    *active = active.saturating_sub(1);
                }
                true
            }
            Self::Split { first, second, .. } => {
                let found = first.remove(panel) || second.remove(panel);
                if found {
                    if first.is_empty() {
                        *self = std::mem::replace(second.as_mut(), DockNode::tabs(&[]));
                    } else if second.is_empty() {
                        *self = std::mem::replace(first.as_mut(), DockNode::tabs(&[]));
                    }
                }
                found
            }
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Tabs { panels, .. } if panels.is_empty())
    }

    fn first_panel(&self) -> Option<&str> {
        match self {
            Self::Tabs { panels, .. } => panels.first().map(String::as_str),
            Self::Split { first, second, .. } => {
                first.first_panel().or_else(|| second.first_panel())
            }
        }
    }

    fn at(&self, path: &[u8]) -> Option<&DockNode> {
        match (path.split_first(), self) {
            (None, node) => Some(node),
            (Some((0, rest)), Self::Split { first, .. }) => first.at(rest),
            (Some((1, rest)), Self::Split { second, .. }) => second.at(rest),
            _ => None,
        }
    }
}

/// Where a panel goes relative to a stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DockSide {
    Left,
    Right,
    Top,
    Bottom,
    /// Into the stack as a new tab.
    Center,
}

/// Sizes used to arrange a layout, in the units of the rectangle given.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockMetrics {
    /// Width of the gap between split children (the splitter handle).
    pub splitter: f32,
    /// Height of a tab bar.
    pub tab_height: f32,
    /// Smallest size a splitter drag leaves either side.
    pub min_size: f32,
    /// Horizontal padding inside a tab, each side.
    pub tab_padding: f32,
}

impl Default for DockMetrics {
    fn default() -> Self {
        Self {
            splitter: 4.0,
            tab_height: 24.0,
            min_size: 60.0,
            tab_padding: 10.0,
        }
    }
}

/// One tab of a stack.
#[derive(Clone, Debug, PartialEq)]
pub struct DockTab {
    pub panel: String,
    pub rect: Rect,
    pub active: bool,
}

/// A tab stack's rectangles.
#[derive(Clone, Debug, PartialEq)]
pub struct DockStack {
    /// The stack's place in the tree (0 = first, 1 = second at each split).
    pub path: Vec<u8>,
    /// The whole stack.
    pub rect: Rect,
    pub tab_bar: Rect,
    /// The part of the tab bar the tabs show in: the whole bar, or less
    /// when the tabs overflow it and scroll buttons take its right end
    /// ([`crate::dock::DockArea`] scrolls them). Tabs outside it are hidden.
    pub tab_strip: Rect,
    pub tabs: Vec<DockTab>,
    /// Where the active panel draws.
    pub content: Rect,
    /// The active panel.
    pub active: Option<String>,
}

impl DockStack {
    /// The tab under `point`, if it shows there (not scrolled away).
    pub fn visible_tab_at(&self, point: Vec2) -> Option<&DockTab> {
        if !self.tab_strip.contains(point) {
            return None;
        }
        self.tabs.iter().find(|t| t.rect.contains(point))
    }

    /// Whether the tabs are wider than the bar (so they scroll).
    pub fn overflows(&self) -> bool {
        self.tab_strip.width < self.tab_bar.width
    }
}

/// A split's handle.
#[derive(Clone, Debug, PartialEq)]
pub struct DockSplitter {
    pub path: Vec<u8>,
    pub axis: DockAxis,
    /// The handle.
    pub rect: Rect,
    /// The split's whole rectangle (for converting a pointer to a ratio).
    pub span: Rect,
}

/// What is under a point.
#[derive(Clone, Debug, PartialEq)]
pub enum DockHit {
    Splitter(usize),
    Tab(String),
    Content(String),
}

/// A layout arranged in a rectangle.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DockFrame {
    pub stacks: Vec<DockStack>,
    pub splitters: Vec<DockSplitter>,
}

impl DockFrame {
    /// The stack showing `panel` (active or not).
    pub fn stack_of(&self, panel: &str) -> Option<&DockStack> {
        self.stacks
            .iter()
            .find(|s| s.tabs.iter().any(|t| t.panel == panel))
    }

    /// Where `panel` draws, if it is the active tab of its stack.
    pub fn content_of(&self, panel: &str) -> Option<Rect> {
        self.stacks
            .iter()
            .find(|s| s.active.as_deref() == Some(panel))
            .map(|s| s.content)
    }

    /// What is under `point`: splitters first, then tabs, then contents.
    pub fn hit(&self, point: Vec2) -> Option<DockHit> {
        if let Some(i) = self.splitters.iter().position(|s| s.rect.contains(point)) {
            return Some(DockHit::Splitter(i));
        }
        for stack in &self.stacks {
            if let Some(tab) = stack.visible_tab_at(point) {
                return Some(DockHit::Tab(tab.panel.clone()));
            }
            if stack.content.contains(point) || stack.tab_bar.contains(point) {
                return stack.active.clone().map(DockHit::Content);
            }
        }
        None
    }

    /// The stack under `point` and the side a dropped panel would take:
    /// the middle third is the stack itself, otherwise the nearest edge.
    pub fn drop_side(&self, point: Vec2) -> Option<(String, DockSide)> {
        let stack = self.stacks.iter().find(|s| s.rect.contains(point))?;
        let target = stack.tabs.first()?.panel.clone();
        let r = stack.rect;
        let fx = (point.x - r.x) / r.width.max(1.0);
        let fy = (point.y - r.y) / r.height.max(1.0);
        let side = if (1.0 / 3.0..=2.0 / 3.0).contains(&fx) && (1.0 / 3.0..=2.0 / 3.0).contains(&fy)
            || stack.tab_bar.contains(point)
        {
            DockSide::Center
        } else {
            let d = [
                (fx, DockSide::Left),
                (1.0 - fx, DockSide::Right),
                (fy, DockSide::Top),
                (1.0 - fy, DockSide::Bottom),
            ];
            d.iter()
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, s)| *s)
                .unwrap_or(DockSide::Center)
        };
        Some((target, side))
    }
}

/// Where a dragged panel would land (see [`DockFrame::drop_at`] and
/// [`DockLayout::apply_drop`]).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum DockDrop {
    /// Beside the stack holding `target`, or into it ([`DockSide::Center`]).
    Stack { target: String, side: DockSide },
    /// Into the stack holding `target` as tab number `index`.
    Tab { target: String, index: usize },
    /// Along a whole edge of the dock area.
    Edge(DockSide),
}

/// Share of the dock area a panel dropped on an outer edge takes.
pub const EDGE_SHARE: f32 = 0.25;

impl DockFrame {
    /// Where a panel dropped at `point` would go: a tab bar (between
    /// tabs), an outer edge of `area` within `edge` units, or a side or
    /// the middle of the stack under the point.
    pub fn drop_at(&self, point: Vec2, area: Rect, edge: f32) -> Option<DockDrop> {
        if !area.contains(point) {
            return None;
        }
        // Tab bars win over the outer edge (the top row's bars touch it).
        for stack in &self.stacks {
            if stack.tab_bar.contains(point)
                && let Some(first) = stack.tabs.first()
            {
                let index = stack
                    .tabs
                    .iter()
                    .filter(|t| {
                        t.rect.x + t.rect.width / 2.0 < point.x.min(stack.tab_strip.right())
                    })
                    .count();
                return Some(DockDrop::Tab {
                    target: first.panel.clone(),
                    index,
                });
            }
        }
        let near = [
            (point.x - area.x, DockSide::Left),
            (area.x + area.width - point.x, DockSide::Right),
            (point.y - area.y, DockSide::Top),
            (area.y + area.height - point.y, DockSide::Bottom),
        ];
        if let Some((_, side)) = near
            .iter()
            .filter(|(d, _)| *d < edge)
            .min_by(|a, b| a.0.total_cmp(&b.0))
        {
            return Some(DockDrop::Edge(*side));
        }
        self.drop_side(point)
            .map(|(target, side)| DockDrop::Stack { target, side })
    }

    /// The rectangle a drop would fill, for drawing a preview: the half of
    /// a stack, its content area, an edge strip, or a thin insertion mark
    /// in a tab bar.
    pub fn drop_preview(&self, drop: &DockDrop, area: Rect) -> Option<Rect> {
        match drop {
            DockDrop::Edge(side) => {
                let w = area.width * EDGE_SHARE;
                let h = area.height * EDGE_SHARE;
                Some(match side {
                    DockSide::Left => Rect::new(area.x, area.y, w, area.height),
                    DockSide::Right => Rect::new(area.x + area.width - w, area.y, w, area.height),
                    DockSide::Top => Rect::new(area.x, area.y, area.width, h),
                    DockSide::Bottom => Rect::new(area.x, area.y + area.height - h, area.width, h),
                    DockSide::Center => area,
                })
            }
            DockDrop::Stack { target, side } => {
                let s = self.stack_of(target)?;
                let r = s.rect;
                Some(match side {
                    DockSide::Left => Rect::new(r.x, r.y, r.width / 2.0, r.height),
                    DockSide::Right => Rect::new(r.x + r.width / 2.0, r.y, r.width / 2.0, r.height),
                    DockSide::Top => Rect::new(r.x, r.y, r.width, r.height / 2.0),
                    DockSide::Bottom => {
                        Rect::new(r.x, r.y + r.height / 2.0, r.width, r.height / 2.0)
                    }
                    DockSide::Center => s.content,
                })
            }
            DockDrop::Tab { target, index } => {
                let s = self.stack_of(target)?;
                let x = match s.tabs.get(*index) {
                    Some(t) => t.rect.x,
                    None => s
                        .tabs
                        .last()
                        .map_or(s.tab_bar.x, |t| t.rect.x + t.rect.width),
                }
                .clamp(
                    s.tab_strip.x + 1.5,
                    (s.tab_strip.right() - 1.5).max(s.tab_strip.x + 1.5),
                );
                Some(Rect::new(
                    x - 1.5,
                    s.tab_bar.y + 2.0,
                    3.0,
                    s.tab_bar.height - 4.0,
                ))
            }
        }
    }
}

/// Why a dock change was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DockError {
    UnknownPanel(String),
    /// A panel can't be docked relative to itself alone in its stack.
    SelfDock(String),
}

impl std::fmt::Display for DockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownPanel(p) => write!(f, "no panel '{p}' in the layout"),
            Self::SelfDock(p) => write!(f, "'{p}' can't be docked against itself"),
        }
    }
}

impl std::error::Error for DockError {}

/// See the module docs.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DockLayout {
    pub root: DockNode,
    /// Panels floating outside the tree, each group in a window of its
    /// own (see [`DockLayout::float`]).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub floating: Vec<DockFloat>,
}

/// Panels floating outside a layout's tree (see [`DockLayout::float`]).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DockFloat {
    /// Names the float for the host while it is open (unique in its
    /// layout).
    pub id: u32,
    /// The float's own panels, arranged like a layout's tree.
    pub root: DockNode,
    /// Where the host shows it, `[x, y, width, height]` in the host's units
    /// (the editor uses screen pixels); `None` until the host places it.
    #[cfg_attr(feature = "serde", serde(default))]
    pub rect: Option<[f32; 4]>,
    /// Where its first panel was in the tree: beside this panel, on this
    /// side ([`DockLayout::placement`]). [`DockLayout::dock_back`] returns
    /// it there.
    #[cfg_attr(feature = "serde", serde(default))]
    pub home: Option<(String, DockSide)>,
}

impl DockFloat {
    /// The float's panels, in tree order.
    pub fn panels(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.root.panels_into(&mut out);
        out
    }

    /// The float as a layout of its own (for a dock in its window).
    pub fn layout(&self) -> DockLayout {
        DockLayout::new(self.root.clone())
    }
}

impl DockLayout {
    pub fn new(root: DockNode) -> Self {
        Self {
            root,
            floating: Vec::new(),
        }
    }

    /// Every panel: the tree's in tree order, then floating ones.
    pub fn panels(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.root.panels_into(&mut out);
        for f in &self.floating {
            f.root.panels_into(&mut out);
        }
        out
    }

    /// Whether `panel` is open, in the tree or floating.
    pub fn contains(&self, panel: &str) -> bool {
        self.panels().iter().any(|p| p == panel)
    }

    /// Whether `panel` is in the tree (not floating).
    pub fn in_tree(&self, panel: &str) -> bool {
        let mut out = Vec::new();
        self.root.panels_into(&mut out);
        out.iter().any(|p| p == panel)
    }

    /// The index in [`DockLayout::floating`] of the float holding `panel`.
    pub fn float_of(&self, panel: &str) -> Option<usize> {
        self.floating
            .iter()
            .position(|f| f.panels().iter().any(|p| p == panel))
    }

    /// Takes `panel` out of the tree or its float (a float left empty
    /// goes).
    fn take(&mut self, panel: &str) -> bool {
        if self.root.remove(panel) {
            return true;
        }
        let Some(i) = self.float_of(panel) else {
            return false;
        };
        self.floating[i].root.remove(panel);
        if self.floating[i].root.is_empty() {
            self.floating.remove(i);
        }
        true
    }

    /// Moves `panel` out of the tree into a new float at `rect` (see
    /// [`DockFloat::rect`]), remembering where it was. A panel that is
    /// floating already moves to a new float of its own (or stays, alone
    /// in its float). Returns the float's index.
    pub fn float(&mut self, panel: &str, rect: Option<[f32; 4]>) -> Result<usize, DockError> {
        if let Some(i) = self.float_of(panel) {
            if self.floating[i].panels().len() == 1 {
                if rect.is_some() {
                    self.floating[i].rect = rect;
                }
                return Ok(i);
            }
            let home = self.floating[i].home.clone();
            self.take(panel);
            return Ok(self.push_float(panel, rect, home));
        }
        if !self.in_tree(panel) {
            return Err(DockError::UnknownPanel(panel.into()));
        }
        let home = self.placement(panel);
        self.take(panel);
        Ok(self.push_float(panel, rect, home))
    }

    fn push_float(
        &mut self,
        panel: &str,
        rect: Option<[f32; 4]>,
        home: Option<(String, DockSide)>,
    ) -> usize {
        let id = self
            .floating
            .iter()
            .map(|f| f.id)
            .max()
            .map_or(1, |m| m + 1);
        self.floating.push(DockFloat {
            id,
            root: DockNode::tabs(&[panel]),
            rect,
            home,
        });
        self.floating.len() - 1
    }

    /// Takes floating `panel` out of its float and puts it back in the
    /// tree where its float came from.
    pub fn unfloat_panel(&mut self, panel: &str) -> bool {
        let Some(i) = self.float_of(panel) else {
            return false;
        };
        let home = self.floating[i].home.clone();
        self.take(panel);
        self.restore(panel, home.as_ref());
        true
    }

    /// Puts float `index`'s panels back in the tree: the first where it
    /// was before it floated, the rest as tabs beside it. Returns them.
    pub fn dock_back(&mut self, index: usize) -> Vec<String> {
        if index >= self.floating.len() {
            return Vec::new();
        }
        let float = self.floating.remove(index);
        let panels = float.panels();
        let mut near = float.home;
        for panel in &panels {
            self.restore(panel, near.as_ref());
            near = Some((panel.clone(), DockSide::Center));
        }
        if let Some(first) = panels.first() {
            self.activate(first);
        }
        panels
    }

    /// Arranges the layout in `rect`. `tab_width` measures a tab title.
    pub fn arrange(
        &self,
        rect: Rect,
        metrics: DockMetrics,
        tab_width: &dyn Fn(&str) -> f32,
    ) -> DockFrame {
        let mut frame = DockFrame::default();
        arrange(
            &self.root,
            rect,
            metrics,
            tab_width,
            &mut Vec::new(),
            &mut frame,
        );
        frame
    }

    /// Sets a split's ratio (clamped to 0.05..0.95).
    pub fn set_ratio(&mut self, path: &[u8], value: f32) -> bool {
        match self.root.at_mut(path) {
            Some(DockNode::Split { ratio, .. }) => {
                *ratio = value.clamp(0.05, 0.95);
                true
            }
            _ => false,
        }
    }

    /// Moves splitter `index` of `frame` to `pointer`, keeping at least
    /// `metrics.min_size` either side.
    pub fn drag_splitter(
        &mut self,
        frame: &DockFrame,
        index: usize,
        pointer: Vec2,
        metrics: DockMetrics,
    ) -> bool {
        let Some(s) = frame.splitters.get(index) else {
            return false;
        };
        let (pos, start, len) = match s.axis {
            DockAxis::Horizontal => (pointer.x, s.span.x, s.span.width),
            DockAxis::Vertical => (pointer.y, s.span.y, s.span.height),
        };
        let usable = (len - metrics.splitter).max(1.0);
        let side = PaneLimits {
            min: metrics.min_size,
            ..PaneLimits::share(1.0)
        };
        let edge = pane_edge(&side, &side, usable, pos - start - metrics.splitter / 2.0);
        self.set_ratio(&s.path.clone(), edge / usable)
    }

    /// Shows `panel` in its stack (in the tree or a float).
    pub fn activate(&mut self, panel: &str) -> bool {
        let float = self.float_of(panel);
        let root = match float {
            Some(i) => &mut self.floating[i].root,
            None => &mut self.root,
        };
        let mut path = Vec::new();
        if !root.stack_path(panel, &mut path) {
            return false;
        }
        if let Some(DockNode::Tabs { panels, active }) = root.at_mut(&path) {
            *active = panels.iter().position(|p| p == panel).unwrap_or(0);
        }
        true
    }

    /// Closes `panel` (in the tree or a float).
    pub fn remove(&mut self, panel: &str) -> bool {
        self.take(panel)
    }

    /// Adds `panel` (taking it out of its current place, if any) next to
    /// the stack holding `target`, or into it with [`DockSide::Center`].
    /// New splits take half the stack's room.
    pub fn dock(&mut self, panel: &str, target: &str, side: DockSide) -> Result<(), DockError> {
        if !self.in_tree(target) {
            return Err(DockError::UnknownPanel(target.into()));
        }
        if panel == target {
            let mut path = Vec::new();
            self.root.stack_path(target, &mut path);
            let alone = matches!(self.root.at_mut(&path), Some(DockNode::Tabs { panels, .. }) if panels.len() == 1);
            if alone || side == DockSide::Center {
                return Err(DockError::SelfDock(panel.into()));
            }
        }
        let before = self.clone();
        self.take(panel);
        let mut path = Vec::new();
        if !self.root.stack_path(target, &mut path) {
            // `target` was the only other panel of a collapsed stack.
            *self = before;
            return Err(DockError::SelfDock(panel.into()));
        }
        let node = self.root.at_mut(&path).expect("stack path");
        match side {
            DockSide::Center => {
                if let DockNode::Tabs { panels, active } = node {
                    panels.push(panel.to_owned());
                    *active = panels.len() - 1;
                }
            }
            side => {
                let new = DockNode::tabs(&[panel]);
                let old = std::mem::replace(node, DockNode::tabs(&[]));
                let (axis, first, second) = match side {
                    DockSide::Left => (DockAxis::Horizontal, new, old),
                    DockSide::Right => (DockAxis::Horizontal, old, new),
                    DockSide::Top => (DockAxis::Vertical, new, old),
                    _ => (DockAxis::Vertical, old, new),
                };
                *node = DockNode::split(axis, 0.5, first, second);
            }
        }
        Ok(())
    }

    /// Moves `panel` to a whole edge of the layout, taking `share` (0..1)
    /// of the room.
    pub fn dock_edge(&mut self, panel: &str, side: DockSide, share: f32) -> Result<(), DockError> {
        let mut tree = Vec::new();
        self.root.panels_into(&mut tree);
        if tree.iter().all(|p| p == panel) {
            if self.in_tree(panel) {
                return Err(DockError::SelfDock(panel.into()));
            }
            self.take(panel);
            self.root = DockNode::tabs(&[panel]);
            return Ok(());
        }
        self.take(panel);
        if self.root.is_empty() {
            self.root = DockNode::tabs(&[panel]);
            return Ok(());
        }
        let new = DockNode::tabs(&[panel]);
        let old = std::mem::replace(&mut self.root, DockNode::tabs(&[]));
        let share = share.clamp(0.05, 0.95);
        self.root = match side {
            DockSide::Left => DockNode::split(DockAxis::Horizontal, share, new, old),
            DockSide::Right => DockNode::split(DockAxis::Horizontal, 1.0 - share, old, new),
            DockSide::Top => DockNode::split(DockAxis::Vertical, share, new, old),
            DockSide::Bottom => DockNode::split(DockAxis::Vertical, 1.0 - share, old, new),
            DockSide::Center => {
                self.root = old;
                return self.dock_center_anywhere(panel);
            }
        };
        Ok(())
    }

    fn dock_center_anywhere(&mut self, panel: &str) -> Result<(), DockError> {
        match self.root.first_panel().map(str::to_owned) {
            Some(first) => self.dock(panel, &first, DockSide::Center),
            None => {
                self.root = DockNode::tabs(&[panel]);
                Ok(())
            }
        }
    }

    /// Puts `panel` into the stack holding `target` as tab `index` (moving
    /// it within that stack when it is already there) and shows it.
    pub fn insert_tab(&mut self, panel: &str, target: &str, index: usize) -> Result<(), DockError> {
        if !self.in_tree(target) {
            return Err(DockError::UnknownPanel(target.into()));
        }
        let mut path = Vec::new();
        self.root.stack_path(target, &mut path);
        let same = matches!(self.root.at(&path), Some(DockNode::Tabs { panels, .. }) if panels.iter().any(|p| p == panel));
        let mut index = index;
        if same {
            if let Some(DockNode::Tabs { panels, .. }) = self.root.at(&path)
                && let Some(old) = panels.iter().position(|p| p == panel)
                && old < index
            {
                index -= 1;
            }
        } else if panel == target {
            return Err(DockError::SelfDock(panel.into()));
        }
        let before = self.clone();
        self.take(panel);
        let mut path = Vec::new();
        if !self.root.stack_path(target, &mut path) {
            *self = before;
            return Err(DockError::SelfDock(panel.into()));
        }
        if let Some(DockNode::Tabs { panels, active }) = self.root.at_mut(&path) {
            let i = index.min(panels.len());
            panels.insert(i, panel.to_owned());
            *active = i;
        }
        Ok(())
    }

    /// Applies a drop (see [`DockFrame::drop_at`]); edges take
    /// [`EDGE_SHARE`] of the room.
    pub fn apply_drop(&mut self, panel: &str, drop: &DockDrop) -> Result<(), DockError> {
        match drop {
            DockDrop::Stack { target, side } => self.dock(panel, target, *side),
            DockDrop::Tab { target, index } => self.insert_tab(panel, target, *index),
            DockDrop::Edge(side) => self.dock_edge(panel, *side, EDGE_SHARE),
        }
    }

    /// Where `panel` sits, as a place to put it back after closing it: a
    /// panel of its stack (with [`DockSide::Center`]), or the first panel
    /// beside its stack and the side it was on. `None` when it is alone
    /// or not in the layout.
    pub fn placement(&self, panel: &str) -> Option<(String, DockSide)> {
        let mut path = Vec::new();
        if !self.root.stack_path(panel, &mut path) {
            return None;
        }
        if let Some(DockNode::Tabs { panels, .. }) = self.root.at(&path)
            && let Some(other) = panels.iter().find(|p| *p != panel)
        {
            return Some((other.clone(), DockSide::Center));
        }
        let last = path.pop()?;
        let DockNode::Split {
            axis,
            first,
            second,
            ..
        } = self.root.at(&path)?
        else {
            return None;
        };
        let (sibling, side) = match (axis, last) {
            (DockAxis::Horizontal, 0) => (second, DockSide::Left),
            (DockAxis::Horizontal, _) => (first, DockSide::Right),
            (DockAxis::Vertical, 0) => (second, DockSide::Top),
            (DockAxis::Vertical, _) => (first, DockSide::Bottom),
        };
        sibling.first_panel().map(|p| (p.to_owned(), side))
    }

    /// The stack holding `panel`, alone (for showing it maximized).
    pub fn stack_alone(&self, panel: &str) -> Option<DockLayout> {
        // (Tree stacks only: a floating panel has a window of its own.)
        let mut path = Vec::new();
        if !self.root.stack_path(panel, &mut path) {
            return None;
        }
        self.root.at(&path).cloned().map(DockLayout::new)
    }

    /// Puts `panel` back: next to the panel and side given (when that
    /// panel is still there), otherwise as a tab of the first stack.
    /// Shows it if it is already in the layout.
    pub fn restore(&mut self, panel: &str, near: Option<&(String, DockSide)>) {
        if self.contains(panel) {
            self.activate(panel);
            return;
        }
        if let Some((target, side)) = near
            && self.in_tree(target)
            && self.dock(panel, target, *side).is_ok()
        {
            return;
        }
        let _ = self.dock_center_anywhere(panel);
    }
}

/// How much of `room` the first of two gets.
fn shared(ratio: f32, room: f32) -> f32 {
    let both = [PaneLimits::share(ratio), PaneLimits::share(1.0 - ratio)];
    pane_sizes(&both, room)[0]
}

fn arrange(
    node: &DockNode,
    rect: Rect,
    m: DockMetrics,
    tab_width: &dyn Fn(&str) -> f32,
    path: &mut Vec<u8>,
    frame: &mut DockFrame,
) {
    match node {
        DockNode::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let (a, handle, b) = match axis {
                DockAxis::Horizontal => {
                    let usable = (rect.width - m.splitter).max(0.0);
                    let w = shared(*ratio, usable);
                    (
                        Rect::new(rect.x, rect.y, w, rect.height),
                        Rect::new(rect.x + w, rect.y, m.splitter, rect.height),
                        Rect::new(rect.x + w + m.splitter, rect.y, usable - w, rect.height),
                    )
                }
                DockAxis::Vertical => {
                    let usable = (rect.height - m.splitter).max(0.0);
                    let h = shared(*ratio, usable);
                    (
                        Rect::new(rect.x, rect.y, rect.width, h),
                        Rect::new(rect.x, rect.y + h, rect.width, m.splitter),
                        Rect::new(rect.x, rect.y + h + m.splitter, rect.width, usable - h),
                    )
                }
            };
            frame.splitters.push(DockSplitter {
                path: path.clone(),
                axis: *axis,
                rect: handle,
                span: rect,
            });
            path.push(0);
            arrange(first, a, m, tab_width, path, frame);
            path.pop();
            path.push(1);
            arrange(second, b, m, tab_width, path, frame);
            path.pop();
        }
        DockNode::Tabs { panels, active } => {
            let tab_bar = Rect::new(rect.x, rect.y, rect.width, m.tab_height.min(rect.height));
            let mut x = rect.x;
            let tabs = panels
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let w = tab_width(p) + 2.0 * m.tab_padding;
                    let tab = DockTab {
                        panel: p.clone(),
                        rect: Rect::new(x, rect.y, w, tab_bar.height),
                        active: i == *active,
                    };
                    x += w;
                    tab
                })
                .collect();
            frame.stacks.push(DockStack {
                path: path.clone(),
                rect,
                tab_bar,
                tab_strip: tab_bar,
                tabs,
                content: Rect::new(
                    rect.x,
                    rect.y + tab_bar.height,
                    rect.width,
                    (rect.height - tab_bar.height).max(0.0),
                ),
                active: panels.get(*active).cloned(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> DockLayout {
        DockLayout::new(DockNode::split(
            DockAxis::Horizontal,
            0.2,
            DockNode::tabs(&["scene"]),
            DockNode::split(
                DockAxis::Horizontal,
                0.75,
                DockNode::split(
                    DockAxis::Vertical,
                    0.7,
                    DockNode::tabs(&["viewport"]),
                    DockNode::tabs(&["assets", "console"]),
                ),
                DockNode::tabs(&["inspector"]),
            ),
        ))
    }

    fn w(s: &str) -> f32 {
        s.len() as f32 * 7.0
    }

    #[test]
    fn arranges_without_overlap_and_fills_the_rect() {
        let rect = Rect::new(0.0, 0.0, 1000.0, 600.0);
        let frame = editor().arrange(rect, DockMetrics::default(), &w);
        assert_eq!(frame.stacks.len(), 4);
        assert_eq!(frame.splitters.len(), 3);
        let area: f32 = frame
            .stacks
            .iter()
            .map(|s| s.rect.width * s.rect.height)
            .sum::<f32>()
            + frame
                .splitters
                .iter()
                .map(|s| s.rect.width * s.rect.height)
                .sum::<f32>();
        assert!((area - 600_000.0).abs() < 1.0, "{area}");
        assert_eq!(
            frame.content_of("assets").unwrap().y,
            frame.stack_of("console").unwrap().tab_bar.y + 24.0
        );
        assert!(
            frame.content_of("console").is_none(),
            "behind the assets tab"
        );
    }

    #[test]
    fn splitter_drag_tabs_and_hits() {
        let rect = Rect::new(0.0, 0.0, 1000.0, 600.0);
        let m = DockMetrics::default();
        let mut layout = editor();
        let frame = layout.arrange(rect, m, &w);
        assert_eq!(
            frame.hit(Vec2::new(frame.splitters[0].rect.x + 1.0, 300.0)),
            Some(DockHit::Splitter(0))
        );
        assert!(layout.drag_splitter(&frame, 0, Vec2::new(300.0, 10.0), m));
        let frame = layout.arrange(rect, m, &w);
        assert!((frame.stack_of("scene").unwrap().rect.width - 298.0).abs() < 1.5);
        assert!(layout.drag_splitter(&frame, 0, Vec2::new(-50.0, 10.0), m));
        let frame = layout.arrange(rect, m, &w);
        assert!(frame.stack_of("scene").unwrap().rect.width >= m.min_size - 1.0);
        let console = frame.stack_of("console").unwrap().tabs[1].rect;
        assert_eq!(
            frame.hit(Vec2::new(console.x + 2.0, console.y + 2.0)),
            Some(DockHit::Tab("console".into()))
        );
        assert!(layout.activate("console"));
        let frame = layout.arrange(rect, m, &w);
        assert!(frame.content_of("console").is_some());
    }

    #[test]
    fn dock_and_remove_keep_the_tree_tidy() {
        let mut layout = editor();
        layout
            .dock("console", "inspector", DockSide::Bottom)
            .unwrap();
        assert_eq!(
            layout.panels(),
            ["scene", "viewport", "assets", "inspector", "console"]
        );
        layout
            .dock("console", "viewport", DockSide::Center)
            .unwrap();
        let frame = layout.arrange(
            Rect::new(0.0, 0.0, 1000.0, 600.0),
            DockMetrics::default(),
            &w,
        );
        assert!(
            frame.content_of("console").is_some(),
            "a docked tab becomes active"
        );
        assert_eq!(frame.stacks.len(), 4, "the emptied split collapsed");
        assert!(layout.remove("assets"));
        assert!(!layout.remove("assets"));
        assert_eq!(
            layout.panels(),
            ["scene", "viewport", "console", "inspector"]
        );
        assert_eq!(
            layout.dock("scene", "nope", DockSide::Left),
            Err(DockError::UnknownPanel("nope".into()))
        );
        assert_eq!(
            layout.dock("scene", "scene", DockSide::Left),
            Err(DockError::SelfDock("scene".into()))
        );
    }

    #[test]
    fn drop_side_picks_the_nearest_edge_or_centre() {
        let frame = DockLayout::new(DockNode::tabs(&["a"])).arrange(
            Rect::new(0.0, 0.0, 300.0, 300.0),
            DockMetrics::default(),
            &w,
        );
        assert_eq!(
            frame.drop_side(Vec2::new(150.0, 150.0)),
            Some(("a".into(), DockSide::Center))
        );
        assert_eq!(
            frame.drop_side(Vec2::new(10.0, 150.0)),
            Some(("a".into(), DockSide::Left))
        );
        assert_eq!(
            frame.drop_side(Vec2::new(150.0, 290.0)),
            Some(("a".into(), DockSide::Bottom))
        );
    }
}
