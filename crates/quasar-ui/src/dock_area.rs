//! [`DockArea`]: an interactive dock on top of [`DockLayout`].
//!
//! Each frame the host:
//!
//! 1. calls [`DockArea::build`] with an absolute-layout parent node, which
//!    adds the tab bars and returns where each visible panel draws;
//! 2. adds its panels' widgets into those rectangles;
//! 3. calls [`DockArea::finish`], which adds the splitters and, while a tab
//!    is dragged, the drop preview and the dragged tab (on top of the
//!    panels);
//! 4. after [`Ui::update`](crate::Ui::update), passes each event to
//!    [`DockArea::event`] and the pointer to [`DockArea::pointer`].
//!
//! Whenever those return a [`DockAreaEvent`] the host rebuilds its UI;
//! [`DockAreaEvent::Changed`] also means the layout changed and is worth
//! saving ([`DockLayout`] is plain data).
//!
//! What a person can do, out of the box:
//!
//! - drag a splitter to resize the panels either side;
//! - drag a tab to move its panel: onto another tab bar (between tabs) to
//!   join that stack, onto a side of a stack to split it, onto the middle
//!   of a stack to add it as a tab, or onto an outer edge of the dock to
//!   give it a whole column or row. A preview shows where it will land;
//!   Escape ([`DockArea::cancel_drag`]) or dropping outside cancels;
//! - click a tab to show it, middle-click or press its `×` to close it
//!   (panels marked fixed have no close button), double-click it to
//!   maximize its stack over the whole dock and again to restore;
//! - scroll a tab bar whose tabs don't fit: with the wheel over it or
//!   the arrow buttons at its right end ([`DockArea::wheel`]); a tab
//!   that is shown, moved or reopened scrolls into view;
//! - with [`DockArea::tear_off`] on, drag a tab out of the dock and let go
//!   to tear it off: [`DockAreaEvent::TornOff`] tells the host, which
//!   floats it ([`DockArea::float`]) in a window of its own; panels that
//!   float are listed by [`DockArea::floating`] and go back with
//!   [`DockArea::dock_back`] (or by dropping them on the dock again);
//! - reopen closed panels with [`DockArea::show`] (a host lists them in a
//!   menu with [`DockArea::is_open`]); they come back where they were.
use super::{
    DockAxis, DockDrop, DockFrame, DockLayout, DockMetrics, DockNode, DockSide, DockStack,
};
use crate::{
    Anchor, Border, Color, Edges, Layer, LayoutItem, Length, NodeId, NodeStyle, PanelLayout,
    PointerButton, Rect, TextStyle, Theme, Ui, UiEvent, UiText, Vec2, Widget,
};
use std::collections::BTreeMap;

/// Colours and sizes of a [`DockArea`]. [`DockStyle::from_theme`] derives
/// them from a [`Theme`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockStyle {
    /// Tab bar background.
    pub bar: Color,
    /// The shown tab, and the area behind panels.
    pub tab_active: Color,
    /// A hovered tab.
    pub tab_hover: Color,
    pub text: Color,
    pub dim_text: Color,
    /// The shown tab's top strip, splitters being dragged and drop previews.
    pub accent: Color,
    /// A hovered splitter's line.
    pub splitter_hover: Color,
    /// Drop preview fill.
    pub preview: Color,
    /// A hovered close button.
    pub close_hover: Color,
    /// How close to the dock's outer edge a dragged tab docks to that edge.
    pub edge_zone: f32,
    /// Size of a tab's close button.
    pub close_size: f32,
    /// Extra grab room either side of a splitter.
    pub splitter_grab: f32,
}

impl DockStyle {
    pub fn from_theme(theme: &Theme) -> Self {
        Self {
            bar: theme.background.lerp(Color::BLACK, 0.18),
            tab_active: theme.panel,
            tab_hover: theme.panel.lerp(theme.background, 0.5),
            text: theme.text,
            dim_text: theme.dim_text,
            accent: theme.accent,
            splitter_hover: theme.accent.with_alpha(200),
            preview: theme.accent.with_alpha(56),
            close_hover: theme.button_hover,
            edge_zone: 18.0,
            close_size: 16.0,
            splitter_grab: 3.0,
        }
    }
}

/// What a [`DockArea`] call changed. Rebuild the UI after any of them.
#[derive(Clone, Debug, PartialEq)]
pub enum DockAreaEvent {
    /// Only the look changed (hover, a drag in progress).
    Redraw,
    /// The layout changed (resized, moved, tab shown): save it.
    Changed,
    /// A panel was shown by clicking its tab (the layout changed too).
    Activated(String),
    /// A panel was closed (the layout changed too).
    Closed(String),
    /// A stack was maximized (the stack of this panel) or restored.
    Maximized(Option<String>),
    /// A tab was dragged out of the dock and let go at `at` (in the dock's
    /// units, outside its rectangle), with [`DockArea::tear_off`] on. The
    /// layout is unchanged: the host floats the panel
    /// ([`DockArea::float`]) or moves it elsewhere.
    TornOff { panel: String, at: Vec2 },
}

/// The pointer shape a [`DockArea`] asks for ([`DockArea::cursor`]): one
/// of `Default`, `ResizeHorizontal`, `ResizeVertical` and `Move`.
pub type DockCursor = crate::CursorHint;

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Tab(String),
    Close(String),
    Splitter(usize),
    /// A tab bar's scroll button: the stack's first panel, and the
    /// direction (-1 left, 1 right).
    Scroll(String, i8),
}

#[derive(Clone, Debug, PartialEq)]
enum Hover {
    Splitter(usize),
    Tab(String),
    Close(String),
    Scroll(String, i8),
}

#[derive(Clone, Debug, PartialEq)]
enum Drag {
    Splitter(usize),
    Tab {
        panel: String,
        /// The pointer when the drag was first seen.
        start: Option<Vec2>,
        at: Vec2,
        moving: bool,
        drop: Option<DockDrop>,
    },
}

/// Distance a tab must be dragged before it moves.
const TAB_DRAG_START: f32 = 6.0;

/// Width of each scroll button of an overflowing tab bar.
pub const TAB_SCROLL_BUTTON: f32 = 20.0;

/// Units one wheel line scrolls a tab bar.
const WHEEL_STEP: f32 = 40.0;

/// See the module docs.
#[derive(Clone, Debug)]
pub struct DockArea {
    layout: DockLayout,
    pub metrics: DockMetrics,
    /// Colours; `None` derives them from the UI's theme at build time.
    pub style: Option<DockStyle>,
    /// Whether dragging a tab out of the dock and letting go tears it off
    /// ([`DockAreaEvent::TornOff`]); off by default, for hosts that can't
    /// show another window.
    pub tear_off: bool,
    fixed: Vec<String>,
    titles: BTreeMap<String, String>,
    closed: Vec<(String, Option<(String, DockSide)>)>,
    maximized: Option<String>,
    rect: Rect,
    frame: DockFrame,
    parts: Vec<(NodeId, Part)>,
    close_rects: Vec<(String, Rect)>,
    drag: Option<Drag>,
    hover: Option<Hover>,
    /// How far each overflowing tab bar is scrolled, by its stack's first
    /// panel.
    tab_scroll: BTreeMap<String, f32>,
    /// A panel whose tab scrolls into view at the next arrange.
    reveal: Option<String>,
}

impl Default for DockArea {
    fn default() -> Self {
        Self::new(DockLayout::new(DockNode::tabs(&[])))
    }
}

impl DockArea {
    pub fn new(layout: DockLayout) -> Self {
        Self {
            layout,
            metrics: DockMetrics::default(),
            style: None,
            tear_off: false,
            fixed: Vec::new(),
            titles: BTreeMap::new(),
            closed: Vec::new(),
            maximized: None,
            rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            frame: DockFrame::default(),
            parts: Vec::new(),
            close_rects: Vec::new(),
            drag: None,
            hover: None,
            tab_scroll: BTreeMap::new(),
            reveal: None,
        }
    }

    /// Panels that can't be closed (no `×`, middle-click does nothing).
    pub fn set_fixed(&mut self, panels: &[&str]) {
        self.fixed = panels.iter().map(|p| (*p).to_owned()).collect();
    }

    /// The text a panel's tab shows (its name by default).
    pub fn set_title(&mut self, panel: &str, title: impl Into<String>) {
        self.titles.insert(panel.to_owned(), title.into());
    }

    fn title<'a>(&'a self, panel: &'a str) -> &'a str {
        self.titles.get(panel).map_or(panel, String::as_str)
    }

    pub fn layout(&self) -> &DockLayout {
        &self.layout
    }

    /// Replaces the layout (one loaded from settings, or set by an agent).
    /// Ends any drag and forgets the closed places of panels it contains.
    pub fn set_layout(&mut self, layout: DockLayout) {
        if layout == self.layout {
            return;
        }
        self.closed.retain(|(p, _)| !layout.contains(p));
        if let Some(m) = &self.maximized
            && !layout.contains(m)
        {
            self.maximized = None;
        }
        self.layout = layout;
        self.drag = None;
    }

    /// Scrolls `panel`'s tab into view at the next arrange (a host that
    /// shows a panel itself, by [`DockLayout::activate`], calls this).
    pub fn reveal(&mut self, panel: &str) {
        self.reveal = Some(panel.to_owned());
    }

    /// How far the tab bar holding `panel` is scrolled (0 when its tabs
    /// fit).
    pub fn tab_scroll(&self, panel: &str) -> f32 {
        self.frame
            .stack_of(panel)
            .and_then(|s| s.tabs.first())
            .and_then(|t| self.tab_scroll.get(&t.panel))
            .copied()
            .unwrap_or(0.0)
    }

    /// The rectangles of the last [`DockArea::arrange`] or build.
    pub fn frame(&self) -> &DockFrame {
        &self.frame
    }

    /// The panel whose stack is maximized.
    pub fn maximized(&self) -> Option<&str> {
        self.maximized.as_deref()
    }

    pub fn is_open(&self, panel: &str) -> bool {
        self.layout.contains(panel)
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// The dock's nodes from the last build, named for hosts and tests:
    /// `tab:PANEL`, `close:PANEL` and `splitter:N`.
    pub fn part_nodes(&self) -> Vec<(String, NodeId)> {
        self.parts
            .iter()
            .map(|(n, p)| {
                let name = match p {
                    Part::Tab(t) => format!("tab:{t}"),
                    Part::Close(t) => format!("close:{t}"),
                    Part::Splitter(i) => format!("splitter:{i}"),
                    Part::Scroll(t, d) => {
                        format!("scroll-{}:{t}", if *d < 0 { "left" } else { "right" })
                    }
                };
                (name, *n)
            })
            .collect()
    }

    /// The panel whose tab or content is under `point`.
    pub fn panel_at(&self, point: Vec2) -> Option<String> {
        match self.frame.hit(point)? {
            super::DockHit::Tab(p) | super::DockHit::Content(p) => Some(p),
            super::DockHit::Splitter(_) => None,
        }
    }

    /// Where a dragged tab would land now.
    pub fn pending_drop(&self) -> Option<(&str, &DockDrop)> {
        match &self.drag {
            Some(Drag::Tab {
                panel,
                moving: true,
                drop: Some(d),
                ..
            }) => Some((panel, d)),
            _ => None,
        }
    }

    /// The pointer shape for what is hovered or dragged.
    pub fn cursor(&self) -> DockCursor {
        let splitter = match (&self.drag, &self.hover) {
            (Some(Drag::Tab { moving: true, .. }), _) => return DockCursor::Move,
            (Some(Drag::Splitter(i)), _) | (None, Some(Hover::Splitter(i))) => *i,
            _ => return DockCursor::Default,
        };
        match self.frame.splitters.get(splitter).map(|s| s.axis) {
            Some(DockAxis::Horizontal) => DockCursor::ResizeHorizontal,
            Some(DockAxis::Vertical) => DockCursor::ResizeVertical,
            None => DockCursor::Default,
        }
    }

    /// Arranges the layout in `rect` (honouring a maximized stack);
    /// `text_width` measures a tab title.
    pub fn arrange(&mut self, rect: Rect, text_width: &dyn Fn(&str) -> f32) -> &DockFrame {
        let close = self.style.map_or(16.0, |s| s.close_size) + 4.0;
        let width = |panel: &str| {
            text_width(self.title(panel)) + if self.closable(panel) { close } else { 0.0 }
        };
        let shown = self
            .maximized
            .as_deref()
            .and_then(|m| self.layout.stack_alone(m));
        self.frame = shown
            .as_ref()
            .unwrap_or(&self.layout)
            .arrange(rect, self.metrics, &width);
        self.rect = rect;
        self.scroll_tabs();
        &self.frame
    }

    /// Narrows overflowing tab bars to their scroll strip and shifts their
    /// tabs by the bar's scroll.
    fn scroll_tabs(&mut self) {
        let reveal = self.reveal.take();
        let mut kept = BTreeMap::new();
        for stack in &mut self.frame.stacks {
            let Some(key) = stack.tabs.first().map(|t| t.panel.clone()) else {
                continue;
            };
            let bar = stack.tab_bar;
            let total: f32 = stack.tabs.iter().map(|t| t.rect.width).sum();
            if total <= bar.width + 0.5 {
                continue;
            }
            let strip = Rect::new(
                bar.x,
                bar.y,
                (bar.width - 2.0 * TAB_SCROLL_BUTTON).max(0.0),
                bar.height,
            );
            stack.tab_strip = strip;
            let mut scroll = self.tab_scroll.get(&key).copied().unwrap_or(0.0);
            if let Some(tab) = stack
                .tabs
                .iter()
                .find(|t| Some(&t.panel) == reveal.as_ref())
            {
                let start = tab.rect.x - bar.x;
                let end = start + tab.rect.width;
                if start < scroll {
                    scroll = start;
                } else if end > scroll + strip.width {
                    scroll = end - strip.width;
                }
            }
            scroll = scroll.clamp(0.0, (total - strip.width).max(0.0));
            for tab in &mut stack.tabs {
                tab.rect.x -= scroll;
            }
            kept.insert(key, scroll);
        }
        self.tab_scroll = kept;
    }

    /// Scrolls the tab bar under `pointer` by a wheel movement (`scroll`
    /// in lines, as [`crate::UiInput::scroll`]): down or right shows later
    /// tabs.
    pub fn wheel(&mut self, pointer: Option<Vec2>, scroll: Vec2) -> Option<DockAreaEvent> {
        let p = pointer?;
        let amount = -(scroll.y + scroll.x) * WHEEL_STEP;
        if amount == 0.0 {
            return None;
        }
        let key = self
            .frame
            .stacks
            .iter()
            .find(|s| s.tab_bar.contains(p) && s.overflows())?
            .tabs
            .first()?
            .panel
            .clone();
        self.scroll_bar(&key, amount)
    }

    /// Scrolls the tab bar whose first tab is `key` by `amount` units.
    fn scroll_bar(&mut self, key: &str, amount: f32) -> Option<DockAreaEvent> {
        let stack = self
            .frame
            .stacks
            .iter()
            .find(|s| s.tabs.first().is_some_and(|t| t.panel == key))?;
        let total: f32 = stack.tabs.iter().map(|t| t.rect.width).sum();
        let max = (total - stack.tab_strip.width).max(0.0);
        let now = self.tab_scroll.get(key).copied().unwrap_or(0.0);
        let next = (now + amount).clamp(0.0, max);
        if (next - now).abs() < 0.01 {
            return None;
        }
        self.tab_scroll.insert(key.to_owned(), next);
        // Arrange again so hit tests match what the next build shows.
        let shift = next - now;
        if let Some(stack) = self
            .frame
            .stacks
            .iter_mut()
            .find(|s| s.tabs.first().is_some_and(|t| t.panel == key))
        {
            for tab in &mut stack.tabs {
                tab.rect.x -= shift;
            }
        }
        Some(DockAreaEvent::Redraw)
    }

    fn closable(&self, panel: &str) -> bool {
        !self.fixed.iter().any(|f| f == panel)
    }

    /// Arranges the dock in `rect` and adds its tab bars to `parent` (a
    /// [`PanelLayout::Absolute`] panel whose top-left corner is at
    /// `origin`). Returns each visible panel and where it draws.
    pub fn build(
        &mut self,
        ui: &mut Ui,
        parent: NodeId,
        origin: Vec2,
        rect: Rect,
        text_width: &dyn Fn(&str) -> f32,
    ) -> Vec<(String, Rect)> {
        let style = self
            .style
            .unwrap_or_else(|| DockStyle::from_theme(ui.theme()));
        self.arrange(rect, text_width);
        self.parts.clear();
        self.close_rects.clear();
        let place = |r: Rect, within: Vec2| LayoutItem {
            width: Length::Fixed(r.width.max(0.0)),
            height: Length::Fixed(r.height.max(0.0)),
            offset: Vec2::new(r.x - within.x, r.y - within.y),
            ..LayoutItem::auto()
        };
        let mut out = Vec::new();
        for stack in self.frame.stacks.clone() {
            // The area behind the panel (shows for empty stacks too).
            let back = panel(ui, parent, place(stack.content, origin), false);
            let _ = ui.set_style(back, Some(NodeStyle::filled(style.tab_active)));
            if stack.tabs.is_empty() {
                let hint = ui.add_child(
                    back,
                    Widget::label(UiText::literal("Drag a panel's tab here"), TextStyle::Small),
                    LayoutItem::anchored(Anchor::Center),
                );
                if let Ok(hint) = hint {
                    let _ = ui.set_text_color(hint, Some(style.dim_text));
                }
            }
            self.build_bar(ui, parent, origin, &stack, &style);
            if let Some(active) = &stack.active {
                out.push((active.clone(), stack.content));
            }
        }
        out
    }

    fn build_bar(
        &mut self,
        ui: &mut Ui,
        parent: NodeId,
        origin: Vec2,
        stack: &DockStack,
        style: &DockStyle,
    ) {
        let bar_rect = stack.tab_bar;
        let bar_origin = Vec2::new(bar_rect.x, bar_rect.y);
        let bar = panel(ui, parent, place_in(bar_rect, origin), true);
        let _ = ui.set_style(bar, Some(NodeStyle::filled(style.bar)));
        let dragged = match &self.drag {
            Some(Drag::Tab {
                panel,
                moving: true,
                ..
            }) => Some(panel.as_str()),
            _ => None,
        };
        for tab in &stack.tabs {
            let hovered =
                matches!(&self.hover, Some(Hover::Tab(p) | Hover::Close(p)) if *p == tab.panel);
            let node = panel(ui, bar, place_in(tab.rect, bar_origin), false);
            let _ = ui.set_pointer_events(node, true);
            let fill = if tab.active {
                Some(style.tab_active)
            } else if hovered {
                Some(style.tab_hover)
            } else {
                None
            };
            let _ = ui.set_style(
                node,
                Some(NodeStyle {
                    background: fill,
                    border: None,
                    ..NodeStyle::default()
                }),
            );
            self.parts.push((node, Part::Tab(tab.panel.clone())));
            if tab.active {
                let strip = panel(
                    ui,
                    node,
                    LayoutItem {
                        width: Length::Fixed(tab.rect.width),
                        height: Length::Fixed(2.0),
                        ..LayoutItem::auto()
                    },
                    false,
                );
                let _ = ui.set_style(strip, Some(NodeStyle::filled(style.accent)));
            }
            if let Ok(label) = ui.add_child(
                node,
                Widget::label(
                    UiText::literal(self.title(&tab.panel).to_owned()),
                    TextStyle::Body,
                ),
                LayoutItem::anchored(Anchor::Left)
                    .with_offset(Vec2::new(self.metrics.tab_padding, 0.0)),
            ) {
                let color = if dragged == Some(tab.panel.as_str()) {
                    style.dim_text.with_alpha(120)
                } else if tab.active || hovered {
                    style.text
                } else {
                    style.dim_text
                };
                let _ = ui.set_text_color(label, Some(color));
            }
            if self.closable(&tab.panel) {
                let s = style.close_size;
                let r = Rect::new(
                    tab.rect.x + tab.rect.width - s - 6.0,
                    tab.rect.y + (tab.rect.height - s) / 2.0,
                    s,
                    s,
                );
                if r.x >= stack.tab_strip.x - 0.5 && r.right() <= stack.tab_strip.right() + 0.5 {
                    self.close_rects.push((tab.panel.clone(), r));
                }
                if tab.active || hovered {
                    let close = panel(
                        ui,
                        node,
                        place_in(r, Vec2::new(tab.rect.x, tab.rect.y)),
                        false,
                    );
                    let _ = ui.set_pointer_events(close, true);
                    let hot = matches!(&self.hover, Some(Hover::Close(p)) if *p == tab.panel);
                    let _ = ui.set_style(
                        close,
                        Some(NodeStyle {
                            background: hot.then_some(style.close_hover),
                            border: None,
                            radius: 3.0,
                            ..NodeStyle::default()
                        }),
                    );
                    if let Ok(x) = ui.add_child(
                        close,
                        Widget::label(UiText::literal("×"), TextStyle::Body),
                        LayoutItem::anchored(Anchor::Center),
                    ) {
                        let _ = ui
                            .set_text_color(x, Some(if hot { style.text } else { style.dim_text }));
                    }
                    self.parts.push((close, Part::Close(tab.panel.clone())));
                }
            }
        }
        if stack.overflows()
            && let Some(key) = stack.tabs.first().map(|t| t.panel.clone())
        {
            self.build_scroll_buttons(ui, bar, bar_origin, stack, &key, style);
        }
        if self.maximized.is_some()
            && let Ok(hint) = ui.add_child(
                bar,
                Widget::label(
                    UiText::literal("maximized · double-click a tab to restore"),
                    TextStyle::Small,
                ),
                LayoutItem::anchored(Anchor::Right).with_offset(Vec2::new(-8.0, 0.0)),
            )
        {
            let _ = ui.set_text_color(hint, Some(style.dim_text));
        }
    }

    /// The arrows at the right end of an overflowing tab bar.
    fn build_scroll_buttons(
        &mut self,
        ui: &mut Ui,
        bar: NodeId,
        bar_origin: Vec2,
        stack: &DockStack,
        key: &str,
        style: &DockStyle,
    ) {
        let total: f32 = stack.tabs.iter().map(|t| t.rect.width).sum();
        let scroll = self.tab_scroll.get(key).copied().unwrap_or(0.0);
        let max = (total - stack.tab_strip.width).max(0.0);
        // A divider-like backing so tabs don't show through.
        let back_rect = Rect::new(
            stack.tab_strip.right(),
            stack.tab_bar.y,
            stack.tab_bar.right() - stack.tab_strip.right(),
            stack.tab_bar.height,
        );
        let back = panel(ui, bar, place_in(back_rect, bar_origin), false);
        let _ = ui.set_style(back, Some(NodeStyle::filled(style.bar)));
        for (i, (dir, glyph, enabled)) in [(-1i8, "‹", scroll > 0.5), (1, "›", scroll < max - 0.5)]
            .into_iter()
            .enumerate()
        {
            let r = Rect::new(
                back_rect.x + i as f32 * TAB_SCROLL_BUTTON,
                back_rect.y,
                TAB_SCROLL_BUTTON,
                back_rect.height,
            );
            let node = panel(
                ui,
                back,
                place_in(r, Vec2::new(back_rect.x, back_rect.y)),
                false,
            );
            let _ = ui.set_pointer_events(node, true);
            let hot = enabled && self.hover == Some(Hover::Scroll(key.to_owned(), dir));
            let _ = ui.set_style(
                node,
                Some(NodeStyle {
                    background: hot.then_some(style.tab_hover),
                    border: None,
                    radius: 3.0,
                    ..NodeStyle::default()
                }),
            );
            if let Ok(label) = ui.add_child(
                node,
                Widget::label(UiText::literal(glyph), TextStyle::Body),
                LayoutItem::anchored(Anchor::Center),
            ) {
                let color = if !enabled {
                    style.dim_text.with_alpha(90)
                } else if hot {
                    style.text
                } else {
                    style.dim_text
                };
                let _ = ui.set_text_color(label, Some(color));
            }
            self.parts.push((node, Part::Scroll(key.to_owned(), dir)));
        }
    }

    /// Adds the splitters and, during a tab drag, the drop preview and the
    /// dragged tab to `parent`. Call after adding the panels, so these
    /// sit on top of them.
    pub fn finish(&mut self, ui: &mut Ui, parent: NodeId, origin: Vec2) {
        let style = self
            .style
            .unwrap_or_else(|| DockStyle::from_theme(ui.theme()));
        let g = style.splitter_grab;
        for (i, s) in self.frame.splitters.clone().iter().enumerate() {
            let grab = match s.axis {
                DockAxis::Horizontal => s.rect.inset(Edges::new(-g, 0.0, -g, 0.0)),
                DockAxis::Vertical => s.rect.inset(Edges::new(0.0, -g, 0.0, -g)),
            };
            let node = panel(ui, parent, place_in(grab, origin), false);
            let _ = ui.set_pointer_events(node, true);
            let _ = ui.set_style(node, Some(NodeStyle::transparent()));
            self.parts.push((node, Part::Splitter(i)));
            let hot = matches!(self.drag, Some(Drag::Splitter(d)) if d == i)
                || (self.drag.is_none() && self.hover == Some(Hover::Splitter(i)));
            if hot {
                let line = panel(ui, node, place_in(s.rect, Vec2::new(grab.x, grab.y)), false);
                let color = if self.drag.is_some() {
                    style.accent
                } else {
                    style.splitter_hover
                };
                let _ = ui.set_style(line, Some(NodeStyle::filled(color)));
            }
        }
        let Some(Drag::Tab {
            panel: dragged,
            at,
            moving: true,
            drop,
            ..
        }) = self.drag.clone()
        else {
            return;
        };
        if let Some(preview) = drop
            .as_ref()
            .and_then(|d| self.frame.drop_preview(d, self.rect))
        {
            let node = panel(ui, parent, place_in(preview, origin), false);
            let _ = ui.set_style(
                node,
                Some(NodeStyle {
                    background: Some(style.preview),
                    border: Some(Border {
                        width: 2.0,
                        color: style.accent,
                    }),
                    radius: 3.0,
                    ..NodeStyle::default()
                }),
            );
        }
        // The tab under the pointer.
        let title = self.title(&dragged).to_owned();
        let width = self
            .frame
            .stacks
            .iter()
            .flat_map(|s| &s.tabs)
            .find(|t| t.panel == dragged)
            .map_or(120.0, |t| t.rect.width);
        let ghost_rect = Rect::new(at.x + 10.0, at.y + 8.0, width, self.metrics.tab_height);
        let ghost = panel(ui, parent, place_in(ghost_rect, origin), false);
        let _ = ui.set_style(
            ghost,
            Some(NodeStyle {
                background: Some(style.tab_active.with_alpha(235)),
                border: Some(Border {
                    width: 1.0,
                    color: style.accent,
                }),
                radius: 3.0,
                ..NodeStyle::default()
            }),
        );
        if let Ok(label) = ui.add_child(
            ghost,
            Widget::label(UiText::literal(title), TextStyle::Body),
            LayoutItem::anchored(Anchor::Left)
                .with_offset(Vec2::new(self.metrics.tab_padding, 0.0)),
        ) {
            let _ = ui.set_text_color(label, Some(style.text));
        }
    }

    /// Handles a UI event; `Some` when it was the dock's.
    pub fn event(&mut self, event: &UiEvent) -> Option<DockAreaEvent> {
        match event {
            UiEvent::PointerPressed {
                id, button, clicks, ..
            } => {
                let part = self.parts.iter().find(|(n, _)| n == id)?.1.clone();
                match (part, button) {
                    (Part::Close(panel), PointerButton::Primary)
                    | (Part::Tab(panel), PointerButton::Middle) => {
                        if self.close(&panel) {
                            Some(DockAreaEvent::Closed(panel))
                        } else {
                            Some(DockAreaEvent::Redraw)
                        }
                    }
                    (Part::Tab(panel), PointerButton::Primary) if *clicks >= 2 => {
                        self.drag = None;
                        self.toggle_maximize(&panel);
                        Some(DockAreaEvent::Maximized(self.maximized.clone()))
                    }
                    (Part::Tab(panel), PointerButton::Primary) => {
                        self.drag = Some(Drag::Tab {
                            panel: panel.clone(),
                            start: None,
                            at: Vec2::ZERO,
                            moving: false,
                            drop: None,
                        });
                        let was = self
                            .frame
                            .stacks
                            .iter()
                            .any(|s| s.active.as_deref() == Some(panel.as_str()));
                        self.reveal = Some(panel.clone());
                        if !was && self.layout.activate(&panel) {
                            Some(DockAreaEvent::Activated(panel))
                        } else {
                            Some(DockAreaEvent::Redraw)
                        }
                    }
                    (Part::Splitter(i), PointerButton::Primary) => {
                        self.drag = Some(Drag::Splitter(i));
                        Some(DockAreaEvent::Redraw)
                    }
                    (Part::Scroll(key, dir), PointerButton::Primary) => {
                        let step = self
                            .frame
                            .stacks
                            .iter()
                            .find(|s| s.tabs.first().is_some_and(|t| t.panel == key))
                            .map_or(80.0, |s| (s.tab_strip.width * 0.6).max(60.0));
                        Some(
                            self.scroll_bar(&key, step * f32::from(dir))
                                .unwrap_or(DockAreaEvent::Redraw),
                        )
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Follows the pointer (in the units of the rectangle given to
    /// [`DockArea::build`]) and the primary button: resizes, moves tabs,
    /// drops them, and tracks hover.
    pub fn pointer(&mut self, pointer: Option<Vec2>, primary_down: bool) -> Option<DockAreaEvent> {
        // The pointer can leave the window as a drag ends outside it
        // (platforms report the release, then the leave): finish the drag
        // where the pointer was last seen.
        let p = match (pointer, &self.drag) {
            (Some(p), _) => p,
            (
                None,
                Some(Drag::Tab {
                    at, moving: true, ..
                }),
            ) if !primary_down => *at,
            (None, Some(_)) if !primary_down => {
                self.drag = None;
                return Some(DockAreaEvent::Changed);
            }
            (None, _) => return self.set_hover(None),
        };
        match self.drag.clone() {
            Some(Drag::Splitter(i)) => {
                if primary_down {
                    let frame = self.frame.clone();
                    self.layout
                        .drag_splitter(&frame, i, p, self.metrics)
                        .then_some(DockAreaEvent::Redraw)
                } else {
                    self.drag = None;
                    Some(DockAreaEvent::Changed)
                }
            }
            Some(Drag::Tab {
                panel,
                start,
                moving,
                drop,
                ..
            }) => {
                if !primary_down {
                    self.drag = None;
                    if moving
                        && let Some(drop) = drop
                        && self.layout.apply_drop(&panel, &drop).is_ok()
                    {
                        self.maximized = None;
                        self.reveal = Some(panel);
                        return Some(DockAreaEvent::Changed);
                    }
                    if moving && self.tears_off(&panel, p) {
                        return Some(DockAreaEvent::TornOff { panel, at: p });
                    }
                    return moving.then_some(DockAreaEvent::Redraw);
                }
                let start = start.unwrap_or(p);
                let d = p - start;
                if !moving && d.x.hypot(d.y) < TAB_DRAG_START {
                    self.drag = Some(Drag::Tab {
                        panel,
                        start: Some(start),
                        at: p,
                        moving: false,
                        drop: None,
                    });
                    return None;
                }
                let edge = self.style.map_or(18.0, |s| s.edge_zone);
                let drop = self
                    .frame
                    .drop_at(p, self.rect, edge)
                    .filter(|d| self.drop_changes(&panel, d));
                self.drag = Some(Drag::Tab {
                    panel,
                    start: Some(start),
                    at: p,
                    moving: true,
                    drop,
                });
                Some(DockAreaEvent::Redraw)
            }
            None => {
                let g = self.style.map_or(3.0, |s| s.splitter_grab);
                let hover =
                    if let Some(i) = self.frame.splitters.iter().position(|s| {
                        let r = match s.axis {
                            DockAxis::Horizontal => s.rect.inset(Edges::new(-g, 0.0, -g, 0.0)),
                            DockAxis::Vertical => s.rect.inset(Edges::new(0.0, -g, 0.0, -g)),
                        };
                        r.contains(p)
                    }) {
                        Some(Hover::Splitter(i))
                    } else if let Some((panel, _)) =
                        self.close_rects.iter().find(|(_, r)| r.contains(p))
                    {
                        Some(Hover::Close(panel.clone()))
                    } else if let Some(stack) = self.frame.stacks.iter().find(|s| {
                        s.overflows() && s.tab_bar.contains(p) && !s.tab_strip.contains(p)
                    }) {
                        let dir = if p.x < stack.tab_strip.right() + TAB_SCROLL_BUTTON {
                            -1
                        } else {
                            1
                        };
                        stack
                            .tabs
                            .first()
                            .map(|t| Hover::Scroll(t.panel.clone(), dir))
                    } else {
                        self.frame
                            .stacks
                            .iter()
                            .find_map(|s| s.visible_tab_at(p))
                            .map(|t| Hover::Tab(t.panel.clone()))
                    };
                self.set_hover(hover)
            }
        }
    }

    fn set_hover(&mut self, hover: Option<Hover>) -> Option<DockAreaEvent> {
        if self.hover == hover {
            return None;
        }
        self.hover = hover;
        Some(DockAreaEvent::Redraw)
    }

    /// Whether letting `panel` go at `p` tears it off.
    fn tears_off(&self, panel: &str, p: Vec2) -> bool {
        self.tear_off && self.closable(panel) && !self.rect.contains(p)
    }

    /// Whether a dragged tab would tear off where it is now.
    pub fn pending_tear_off(&self) -> Option<&str> {
        match &self.drag {
            Some(Drag::Tab {
                panel,
                moving: true,
                at,
                ..
            }) if self.tears_off(panel, *at) => Some(panel),
            _ => None,
        }
    }

    /// Panels floating outside the dock, each group in a window of the
    /// host's.
    pub fn floating(&self) -> &[super::DockFloat] {
        &self.layout.floating
    }

    /// Takes `panel` out of the dock into a float at `rect` (see
    /// [`super::DockFloat::rect`]); returns the float's id. Fixed panels
    /// stay.
    pub fn float(&mut self, panel: &str, rect: Option<[f32; 4]>) -> Option<u32> {
        if !self.closable(panel) {
            return None;
        }
        let i = self.layout.float(panel, rect).ok()?;
        if self.maximized.as_deref() == Some(panel) {
            self.maximized = None;
        }
        self.drag = None;
        self.hover = None;
        Some(self.layout.floating[i].id)
    }

    /// Puts the panels of float `id` back where they were; returns them.
    pub fn dock_back(&mut self, id: u32) -> Vec<String> {
        let Some(i) = self.layout.floating.iter().position(|f| f.id == id) else {
            return Vec::new();
        };
        let panels = self.layout.dock_back(i);
        if let Some(first) = panels.first() {
            self.reveal = Some(first.clone());
        }
        self.maximized = None;
        panels
    }

    /// Drops `panel` (from anywhere, such as another window's dock) where
    /// a dragged tab let go at `point` would land, in this dock's units.
    /// False when nothing there takes it.
    pub fn drop_panel_at(&mut self, panel: &str, point: Vec2) -> bool {
        let edge = self.style.map_or(18.0, |s| s.edge_zone);
        let Some(drop) = self.frame.drop_at(point, self.rect, edge) else {
            return false;
        };
        if self.layout.apply_drop(panel, &drop).is_err() {
            return false;
        }
        self.maximized = None;
        self.reveal = Some(panel.to_owned());
        true
    }

    /// Puts floating `panel` back in the dock, where its float came from.
    pub fn unfloat_panel(&mut self, panel: &str) -> bool {
        let done = self.layout.unfloat_panel(panel);
        if done {
            self.reveal = Some(panel.to_owned());
        }
        done
    }

    /// Records where the host shows float `id` (no layout change worth
    /// saving on its own).
    pub fn set_float_rect(&mut self, id: u32, rect: [f32; 4]) -> bool {
        match self.layout.floating.iter_mut().find(|f| f.id == id) {
            Some(f) if f.rect != Some(rect) => {
                f.rect = Some(rect);
                true
            }
            _ => false,
        }
    }

    /// Replaces float `id`'s panels and arrangement (a host's dock in the
    /// float's window changed them). An empty one goes.
    pub fn set_float_root(&mut self, id: u32, root: super::DockNode) -> bool {
        let Some(i) = self.layout.floating.iter().position(|f| f.id == id) else {
            return false;
        };
        if self.layout.floating[i].root == root {
            return false;
        }
        if root.panels_into_vec().is_empty() {
            self.layout.floating.remove(i);
        } else {
            self.layout.floating[i].root = root;
        }
        true
    }

    /// Whether dropping `panel` there would change the layout.
    fn drop_changes(&self, panel: &str, drop: &DockDrop) -> bool {
        let mut after = self.layout.clone();
        after.apply_drop(panel, drop).is_ok() && after != self.layout
    }

    /// Ends a drag without changing anything; true if one was going.
    pub fn cancel_drag(&mut self) -> bool {
        self.drag.take().is_some()
    }

    /// Closes `panel`, remembering where it was for [`DockArea::show`].
    /// Fixed panels stay.
    pub fn close(&mut self, panel: &str) -> bool {
        if !self.closable(panel) || !self.layout.contains(panel) {
            return false;
        }
        let place = self.layout.placement(panel);
        self.layout.remove(panel);
        self.closed.retain(|(p, _)| p != panel);
        self.closed.push((panel.to_owned(), place));
        if self.maximized.as_deref() == Some(panel) {
            self.maximized = None;
        }
        self.hover = None;
        true
    }

    /// Shows `panel`: brings its tab to the front, or reopens it where it
    /// was before it closed (or as a tab of the first stack).
    pub fn show(&mut self, panel: &str) -> bool {
        let near = self
            .closed
            .iter()
            .find(|(p, _)| p == panel)
            .and_then(|(_, n)| n.clone());
        let before = self.layout.clone();
        self.layout.restore(panel, near.as_ref());
        self.closed.retain(|(p, _)| p != panel);
        self.reveal = Some(panel.to_owned());
        if let Some(m) = &self.maximized
            && self.layout.stack_alone(m) != self.layout.stack_alone(panel)
        {
            self.maximized = None;
        }
        before != self.layout
    }

    /// Maximizes the stack of `panel` over the whole dock, or restores it.
    pub fn toggle_maximize(&mut self, panel: &str) {
        let same = self
            .maximized
            .as_deref()
            .is_some_and(|m| self.layout.stack_alone(m) == self.layout.stack_alone(panel));
        self.maximized = if same || !self.layout.contains(panel) {
            None
        } else {
            Some(panel.to_owned())
        };
    }
}

fn place_in(r: Rect, within: Vec2) -> LayoutItem {
    LayoutItem {
        width: Length::Fixed(r.width.max(0.0)),
        height: Length::Fixed(r.height.max(0.0)),
        offset: Vec2::new(r.x - within.x, r.y - within.y),
        ..LayoutItem::auto()
    }
}

fn panel(ui: &mut Ui, parent: NodeId, item: LayoutItem, clip: bool) -> NodeId {
    ui.add_child(
        parent,
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip,
            scrollable: false,
        },
        item,
    )
    .unwrap_or_else(|_| ui.add_root(Widget::Spacer, LayoutItem::auto(), Layer::Normal, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Modifiers;
    use crate::dock::DockError;

    fn layout() -> DockLayout {
        DockLayout::new(DockNode::split(
            DockAxis::Horizontal,
            0.25,
            DockNode::tabs(&["scene"]),
            DockNode::split(
                DockAxis::Vertical,
                0.7,
                DockNode::tabs(&["viewport"]),
                DockNode::tabs(&["console", "terminal"]),
            ),
        ))
    }

    const RECT: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 1000.0,
        height: 600.0,
    };

    fn width(s: &str) -> f32 {
        s.len() as f32 * 7.0
    }

    fn build(dock: &mut DockArea) -> Ui {
        let mut ui = Ui::new(Theme::modern());
        let root = ui.add_root(
            Widget::Panel {
                layout: PanelLayout::Absolute,
                padding: Edges::ZERO,
                clip: true,
                scrollable: false,
            },
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        let shown = dock.build(&mut ui, root, Vec2::ZERO, RECT, &width);
        assert!(!shown.is_empty());
        dock.finish(&mut ui, root, Vec2::ZERO);
        ui
    }

    fn press(
        dock: &mut DockArea,
        part: Part,
        button: PointerButton,
        clicks: u32,
    ) -> Option<DockAreaEvent> {
        let id = dock
            .parts
            .iter()
            .find(|(_, p)| *p == part)
            .expect("part built")
            .0;
        dock.event(&UiEvent::PointerPressed {
            id,
            button,
            position: Vec2::ZERO,
            modifiers: Modifiers::default(),
            clicks,
        })
    }

    fn tab_center(dock: &DockArea, panel: &str) -> Vec2 {
        let r = dock
            .frame()
            .stack_of(panel)
            .unwrap()
            .tabs
            .iter()
            .find(|t| t.panel == panel)
            .unwrap()
            .rect;
        Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
    }

    #[test]
    fn dragging_a_tab_to_another_stack_moves_the_panel() {
        let mut dock = DockArea::new(layout());
        build(&mut dock);
        let from = tab_center(&dock, "terminal");
        press(
            &mut dock,
            Part::Tab("terminal".into()),
            PointerButton::Primary,
            1,
        );
        assert_eq!(
            dock.layout().stack_alone("terminal").unwrap(),
            dock.layout().stack_alone("console").unwrap()
        );
        assert_eq!(dock.pointer(Some(from), true), None, "no move yet");
        // To the right half of the Scene stack.
        let scene = dock.frame().stack_of("scene").unwrap().rect;
        let to = Vec2::new(scene.x + scene.width * 0.9, scene.y + scene.height * 0.5);
        assert_eq!(dock.pointer(Some(to), true), Some(DockAreaEvent::Redraw));
        assert_eq!(
            dock.pending_drop(),
            Some((
                "terminal",
                &DockDrop::Stack {
                    target: "scene".into(),
                    side: DockSide::Right
                }
            ))
        );
        build(&mut dock); // the preview and ghost build without trouble
        assert_eq!(dock.pointer(Some(to), false), Some(DockAreaEvent::Changed));
        assert_eq!(
            dock.layout().placement("terminal"),
            Some(("scene".into(), DockSide::Right))
        );
        assert!(!dock.is_dragging());
    }

    #[test]
    fn edge_drop_tab_reorder_and_cancel() {
        let mut dock = DockArea::new(layout());
        build(&mut dock);
        // To the right edge of the whole dock.
        press(
            &mut dock,
            Part::Tab("console".into()),
            PointerButton::Primary,
            1,
        );
        dock.pointer(Some(tab_center(&dock, "console")), true);
        dock.pointer(Some(Vec2::new(995.0, 300.0)), true);
        assert_eq!(
            dock.pending_drop().unwrap().1,
            &DockDrop::Edge(DockSide::Right)
        );
        dock.pointer(Some(Vec2::new(995.0, 300.0)), false);
        let DockNode::Split {
            axis,
            ratio,
            second,
            ..
        } = &dock.layout().root
        else {
            panic!()
        };
        assert_eq!(*axis, DockAxis::Horizontal);
        assert!((ratio - 0.75).abs() < 1e-6);
        assert_eq!(**second, DockNode::tabs(&["console"]));
        build(&mut dock);
        // Reorder: viewport's stack gets terminal before viewport.
        press(
            &mut dock,
            Part::Tab("terminal".into()),
            PointerButton::Primary,
            1,
        );
        dock.pointer(Some(tab_center(&dock, "terminal")), true);
        let v = dock.frame().stack_of("viewport").unwrap().tabs[0].rect;
        let at = Vec2::new(v.x + 2.0, v.y + v.height / 2.0);
        dock.pointer(Some(at), true);
        dock.pointer(Some(at), false);
        let frame = dock.arrange(RECT, &width).clone();
        let names: Vec<_> = frame
            .stack_of("viewport")
            .unwrap()
            .tabs
            .iter()
            .map(|t| t.panel.as_str())
            .collect();
        assert_eq!(names, ["terminal", "viewport"]);
        build(&mut dock);
        // Escape cancels.
        press(
            &mut dock,
            Part::Tab("scene".into()),
            PointerButton::Primary,
            1,
        );
        dock.pointer(Some(tab_center(&dock, "scene")), true);
        dock.pointer(Some(Vec2::new(500.0, 300.0)), true);
        let before = dock.layout().clone();
        assert!(dock.cancel_drag());
        dock.pointer(Some(Vec2::new(500.0, 300.0)), false);
        assert_eq!(dock.layout(), &before);
    }

    #[test]
    fn splitters_close_reopen_and_maximize() {
        let mut dock = DockArea::new(layout());
        dock.set_fixed(&["viewport"]);
        build(&mut dock);
        // Hover then drag the first splitter.
        let s = dock.frame().splitters[0].rect;
        assert_eq!(
            dock.pointer(Some(Vec2::new(s.x + 1.0, 300.0)), false),
            Some(DockAreaEvent::Redraw)
        );
        assert_eq!(dock.cursor(), DockCursor::ResizeHorizontal);
        build(&mut dock);
        press(&mut dock, Part::Splitter(0), PointerButton::Primary, 1);
        assert_eq!(
            dock.pointer(Some(Vec2::new(400.0, 300.0)), true),
            Some(DockAreaEvent::Redraw)
        );
        assert_eq!(
            dock.pointer(Some(Vec2::new(400.0, 300.0)), false),
            Some(DockAreaEvent::Changed)
        );
        let frame = dock.arrange(RECT, &width).clone();
        assert!((frame.stack_of("scene").unwrap().rect.width - 398.0).abs() < 2.0);
        build(&mut dock);
        // Close the terminal with its × (it is not the shown tab: hover it).
        dock.pointer(Some(tab_center(&dock, "terminal")), false);
        build(&mut dock);
        assert_eq!(
            press(
                &mut dock,
                Part::Close("terminal".into()),
                PointerButton::Primary,
                1
            ),
            Some(DockAreaEvent::Closed("terminal".into()))
        );
        assert!(!dock.is_open("terminal"));
        // Middle-click closes the scene; fixed panels stay.
        build(&mut dock);
        assert_eq!(
            press(
                &mut dock,
                Part::Tab("scene".into()),
                PointerButton::Middle,
                1
            ),
            Some(DockAreaEvent::Closed("scene".into()))
        );
        assert!(!dock.close("viewport"));
        assert!(
            dock.parts
                .iter()
                .all(|(_, p)| *p != Part::Close("viewport".into()))
        );
        // Both come back where they were.
        assert!(dock.show("scene"));
        assert_eq!(dock.layout().placement("scene").unwrap().1, DockSide::Left);
        assert!(dock.show("terminal"));
        assert_eq!(
            dock.layout().placement("terminal"),
            Some(("console".into(), DockSide::Center))
        );
        // Double-click maximizes and restores.
        build(&mut dock);
        assert_eq!(
            press(
                &mut dock,
                Part::Tab("viewport".into()),
                PointerButton::Primary,
                2
            ),
            Some(DockAreaEvent::Maximized(Some("viewport".into())))
        );
        build(&mut dock);
        assert_eq!(dock.frame().stacks.len(), 1);
        assert_eq!(
            dock.frame().content_of("viewport").unwrap().width,
            RECT.width
        );
        assert_eq!(
            press(
                &mut dock,
                Part::Tab("viewport".into()),
                PointerButton::Primary,
                2
            ),
            Some(DockAreaEvent::Maximized(None))
        );
        build(&mut dock);
        assert_eq!(dock.frame().stacks.len(), 3);
    }

    #[test]
    fn clicking_a_tab_shows_it() {
        let mut dock = DockArea::new(layout());
        build(&mut dock);
        assert_eq!(
            press(
                &mut dock,
                Part::Tab("terminal".into()),
                PointerButton::Primary,
                1
            ),
            Some(DockAreaEvent::Activated("terminal".into()))
        );
        assert_eq!(dock.pointer(Some(Vec2::new(1.0, 1.0)), false), None);
        let frame = dock.arrange(RECT, &width).clone();
        assert!(frame.content_of("terminal").is_some());
    }

    #[test]
    fn overflowing_tab_bars_scroll() {
        // A narrow left column holding many tabs.
        let names = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"];
        let mut dock = DockArea::new(DockLayout::new(DockNode::split(
            DockAxis::Horizontal,
            0.2,
            DockNode::tabs(&names),
            DockNode::tabs(&["viewport"]),
        )));
        build(&mut dock);
        let stack = dock.frame().stack_of("alpha").unwrap().clone();
        assert!(stack.overflows());
        assert_eq!(
            stack.tab_strip.width,
            stack.tab_bar.width - 2.0 * TAB_SCROLL_BUTTON
        );
        assert!(!dock.frame().stack_of("viewport").unwrap().overflows());
        assert_eq!(dock.tab_scroll("alpha"), 0.0);
        let names_built: Vec<_> = dock.part_nodes().into_iter().map(|(n, _)| n).collect();
        assert!(names_built.contains(&"scroll-right:alpha".to_owned()));
        // A hidden tab is not under the pointer where it would be.
        let last = stack.tabs.last().unwrap().rect;
        assert!(last.x > stack.tab_strip.right());
        assert_eq!(
            dock.frame()
                .hit(Vec2::new(last.x + 2.0, last.y + 2.0))
                .filter(|h| matches!(h, super::super::DockHit::Tab(_))),
            None
        );
        // The wheel over the bar scrolls it, the arrows too.
        let over = Vec2::new(stack.tab_bar.x + 5.0, stack.tab_bar.y + 5.0);
        assert_eq!(
            dock.wheel(Some(over), Vec2::new(0.0, -1.0)),
            Some(DockAreaEvent::Redraw)
        );
        assert_eq!(dock.tab_scroll("alpha"), WHEEL_STEP);
        assert_eq!(
            dock.wheel(Some(Vec2::new(900.0, 300.0)), Vec2::new(0.0, -1.0)),
            None
        );
        build(&mut dock);
        assert_eq!(dock.tab_scroll("alpha"), WHEEL_STEP, "kept across builds");
        press(
            &mut dock,
            Part::Scroll("alpha".into(), -1),
            PointerButton::Primary,
            1,
        );
        assert_eq!(dock.tab_scroll("alpha"), 0.0);
        // Far right ends at the last tab.
        for _ in 0..20 {
            dock.wheel(Some(over), Vec2::new(0.0, -1.0));
        }
        build(&mut dock);
        let stack = dock.frame().stack_of("alpha").unwrap().clone();
        let last = stack.tabs.last().unwrap().rect;
        assert!((last.right() - stack.tab_strip.right()).abs() < 0.5);
        // Showing a panel scrolls its tab into view.
        dock.reveal("alpha");
        build(&mut dock);
        assert_eq!(dock.tab_scroll("alpha"), 0.0);
        let first = dock.frame().stack_of("alpha").unwrap().tabs[0].rect;
        assert_eq!(
            dock.frame().hit(Vec2::new(first.x + 2.0, first.y + 2.0)),
            Some(super::super::DockHit::Tab("alpha".into()))
        );
    }

    #[test]
    fn tabs_tear_off_float_and_dock_back() {
        let mut dock = DockArea::new(layout());
        dock.set_fixed(&["viewport"]);
        build(&mut dock);
        // Off by default: letting go outside just cancels.
        press(
            &mut dock,
            Part::Tab("terminal".into()),
            PointerButton::Primary,
            1,
        );
        dock.pointer(Some(tab_center(&dock, "terminal")), true);
        let outside = Vec2::new(1200.0, 300.0);
        dock.pointer(Some(outside), true);
        assert_eq!(
            dock.pointer(Some(outside), false),
            Some(DockAreaEvent::Redraw)
        );
        assert!(dock.layout().in_tree("terminal"));
        // On: the host hears where it was let go.
        dock.tear_off = true;
        build(&mut dock);
        press(
            &mut dock,
            Part::Tab("terminal".into()),
            PointerButton::Primary,
            1,
        );
        dock.pointer(Some(tab_center(&dock, "terminal")), true);
        dock.pointer(Some(outside), true);
        assert_eq!(dock.pending_tear_off(), Some("terminal"));
        assert_eq!(
            dock.pointer(Some(outside), false),
            Some(DockAreaEvent::TornOff {
                panel: "terminal".into(),
                at: outside
            })
        );
        let id = dock
            .float("terminal", Some([10.0, 20.0, 300.0, 200.0]))
            .unwrap();
        assert!(dock.is_open("terminal"));
        assert!(!dock.layout().in_tree("terminal"));
        assert_eq!(dock.floating().len(), 1);
        assert_eq!(
            dock.floating()[0].home,
            Some(("console".into(), DockSide::Center))
        );
        build(&mut dock);
        assert!(
            dock.frame().stack_of("terminal").is_none(),
            "not in the dock"
        );
        // The fixed viewport never floats.
        assert_eq!(dock.float("viewport", None), None);
        // A second panel joins the float (as its window's dock would).
        assert!(dock.set_float_root(
            id,
            DockNode::Tabs {
                panels: vec!["terminal".into(), "scene".into()],
                active: 1
            }
        ));
        dock.set_layout({
            let mut l = dock.layout().clone();
            l.root.remove("scene");
            l
        });
        assert!(dock.set_float_rect(id, [50.0, 60.0, 300.0, 200.0]));
        assert!(!dock.set_float_rect(id, [50.0, 60.0, 300.0, 200.0]));
        // Docking back returns both, the first where it was.
        assert_eq!(dock.dock_back(id), ["terminal", "scene"]);
        assert!(dock.floating().is_empty());
        let frame = dock.arrange(RECT, &width).clone();
        let names: Vec<_> = frame
            .stack_of("console")
            .unwrap()
            .tabs
            .iter()
            .map(|t| t.panel.as_str())
            .collect();
        assert_eq!(names, ["console", "terminal", "scene"]);
    }

    #[test]
    fn floating_panels_move_back_by_drop_and_close() {
        let mut l = layout();
        l.float("scene", None).unwrap();
        l.float("console", None).unwrap();
        assert_eq!(l.floating.len(), 2);
        assert_eq!(l.floating[1].id, 2);
        assert_eq!(l.panels().len(), 4);
        // A tree drop takes it out of its float.
        l.dock("scene", "viewport", DockSide::Left).unwrap();
        assert_eq!(l.floating.len(), 1);
        assert!(l.in_tree("scene"));
        // Closing a floating panel empties and drops its float.
        assert!(l.remove("console"));
        assert!(l.floating.is_empty());
        assert!(!l.contains("console"));
        // Only tree panels are docking targets.
        l.float("terminal", None).unwrap();
        assert_eq!(
            l.dock("scene", "terminal", DockSide::Left),
            Err(DockError::UnknownPanel("terminal".into()))
        );
        assert!(l.activate("terminal"));
    }

    #[test]
    fn a_drag_let_go_after_the_pointer_left_ends_where_it_was_last_seen() {
        let mut dock = DockArea::new(layout());
        dock.tear_off = true;
        build(&mut dock);
        press(
            &mut dock,
            Part::Tab("console".into()),
            PointerButton::Primary,
            1,
        );
        dock.pointer(Some(tab_center(&dock, "console")), true);
        let outside = Vec2::new(1300.0, 200.0);
        dock.pointer(Some(outside), true);
        // The platform reports the release with no pointer (it left).
        assert_eq!(
            dock.pointer(None, false),
            Some(DockAreaEvent::TornOff {
                panel: "console".into(),
                at: outside
            })
        );
        assert!(!dock.is_dragging());
    }
}
