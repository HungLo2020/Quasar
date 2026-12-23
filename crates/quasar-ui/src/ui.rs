use crate::math::{Edges, Rect, Vec2};
use crate::pointer::{
    ActiveTooltip, Clipboard, DoubleClick, DragPayload, DragState, DropTarget, MemoryClipboard,
    PointerButton, Tooltip,
};
use crate::sprite::SpriteStyle;
use crate::theme::{Color, Theme};
use crate::widget::*;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UiError {
    UnknownNode,
    InvalidValue,
}

impl std::fmt::Display for UiError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::UnknownNode => "unknown UI node",
            Self::InvalidValue => "invalid UI value",
        })
    }
}
impl std::error::Error for UiError {}
pub type UiResult<T> = Result<T, UiError>;

#[derive(Clone, Debug)]
pub struct UiNode {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub widget: Widget,
    pub item: LayoutItem,
    pub layer: Layer,
    pub visible: bool,
    pub enabled: bool,
    pub modal: bool,
    pub state: WidgetState,
    pub scroll: Vec2,
    pub content_size: Vec2,
    /// Horizontal text offset for a text field, maintained by `Ui::update`.
    pub text_scroll: f32,
    /// Characters a text field accepts (see [`Ui::set_text_filter`]).
    pub text_filter: Option<crate::CharFilter>,
    /// `Ui` time of the text field's last edit or caret move, for blinking.
    pub caret_epoch: f64,
    /// Latest IME preedit for a focused text field.
    pub preedit: String,
    pub preedit_cursor: usize,
    /// The person changed this text field and has not submitted it.
    pub edited: bool,
    /// Optional per-node background/border/radius override. `None` keeps the
    /// theme's painting.
    pub style: Option<NodeStyle>,
    /// Optional per-node colour overrides for the widget itself.
    pub colors: Option<WidgetColors>,
    /// Report [`UiEvent::PointerPressed`] and the other pointer events for
    /// this node ([`Widget::Custom`] always does).
    pub pointer_events: bool,
    /// Sprite background replacing the widget's flat background.
    pub sprites: Option<SpriteStyle>,
    /// What it does with text that is too long ([`Ui::set_text_overflow`]).
    pub text_overflow: crate::TextOverflow,
    /// How a slider looks and takes keys ([`Ui::set_slider`]).
    pub slider: crate::SliderOptions,
    /// The scroll bar of its own ([`Ui::set_scroll_bar`]).
    pub scroll_bar: Option<crate::ScrollBar>,
    pub tooltip: Option<Tooltip>,
    /// Payload this node starts dragging with.
    pub drag_source: Option<DragPayload>,
    /// Payload kinds this node accepts as a drop target.
    pub drop_target: Option<DropTarget>,
    /// Paint clipped by the parent's clip instead of the node's own
    /// rectangle ([`Ui::set_paint_overflow`]). Hit testing is unchanged.
    pub paint_overflow: bool,
    /// Turns and scales the node and its children
    /// ([`Ui::set_paint_transform`]).
    pub paint_transform: Option<crate::PaintTransform>,
    /// The picture the node and its children show through
    /// ([`Ui::set_mask`]).
    pub mask: Option<crate::PaintMask>,
    /// Hovering this node also hovers the interactive nodes under it
    /// ([`Ui::set_hover_pass_through`]).
    pub hover_pass_through: bool,
    /// Body text size in logical units, instead of the theme's
    /// ([`Ui::set_text_size`]).
    pub text_size: Option<f32>,
    /// Drawn before the text ([`Ui::set_icon`]).
    pub icon: Option<crate::Icon>,
    /// The looks of a list's rows ([`Ui::set_list_rows`]).
    pub(crate) rows: Option<crate::list_rows::ListRows>,
    /// The file a [`Widget::Image`] shows ([`Ui::set_picture`]).
    pub picture: Option<crate::Picture>,
    pub(crate) picture_progress: crate::PictureProgress,
    /// The size its contents need, in logical units, instead of what the
    /// widget works out ([`Ui::set_content_size`]).
    pub needs: Option<Vec2>,
    /// The wrapped lines of a [`Widget::TextArea`].
    pub(crate) area: crate::text_area::AreaLines,
}

impl UiNode {
    fn new(
        id: NodeId,
        parent: Option<NodeId>,
        widget: Widget,
        item: LayoutItem,
        layer: Layer,
        modal: bool,
    ) -> Self {
        Self {
            id,
            parent,
            children: Vec::new(),
            widget,
            item,
            layer,
            visible: true,
            enabled: true,
            modal,
            state: WidgetState::default(),
            scroll: Vec2::ZERO,
            content_size: Vec2::ZERO,
            text_scroll: 0.0,
            text_filter: None,
            caret_epoch: 0.0,
            preedit: String::new(),
            preedit_cursor: 0,
            edited: false,
            style: None,
            colors: None,
            pointer_events: false,
            sprites: None,
            text_overflow: crate::TextOverflow::Keep,
            slider: crate::SliderOptions::default(),
            scroll_bar: None,
            tooltip: None,
            drag_source: None,
            drop_target: None,
            paint_overflow: false,
            paint_transform: None,
            mask: None,
            hover_pass_through: false,
            text_size: None,
            icon: None,
            rows: None,
            picture: None,
            picture_progress: Default::default(),
            needs: None,
            area: Default::default(),
        }
    }
}

/// How hovering and keyboard focus interact ([`Ui::set_hover_policy`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HoverPolicy {
    /// Hovering a focusable widget focuses it, and after keyboard
    /// navigation no widget reports `hovered` until the pointer moves
    /// again: one selection that mouse and keys both move (console and game
    /// menus).
    #[default]
    FocusFollowsHover,
    /// Hovering never changes focus (only clicks and keys do), and
    /// `hovered` always says whether the pointer is over the widget, so the
    /// hovered and the focused widget can both be highlighted (desktop
    /// style).
    Independent,
}

/// How arrow keys and d-pads move focus ([`Ui::set_focus_navigation`]).
/// Lists, selects, tabs, sliders and text fields keep using the arrows for
/// their own values either way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FocusNavigation {
    /// Up and Down move to the previous and next widget in tree order;
    /// Left and Right do not move focus.
    #[default]
    TreeOrder,
    /// Every arrow moves to the nearest focusable widget in that direction
    /// on screen (grids, two-column menus, toolbars above lists).
    Directional,
}

/// A game-defined rule for moving focus with arrow keys and d-pads
/// ([`Ui::set_focus_navigator`]). Quasar still walks the candidates, applies
/// modal scoping, skips hidden and disabled nodes and sends the focus events;
/// the navigator only picks the target.
pub trait FocusNavigator: Send + Sync {
    /// The node an arrow moves to from `from` (the focused node and its
    /// layout rectangle; `None` when nothing is focused), among `candidates`
    /// (visible, enabled, focusable nodes inside the open modal, with their
    /// layout rectangles, in tree order, the focused node left out).
    /// `viewport` is the laid-out area. `None` keeps focus where it is.
    fn next(
        &self,
        from: Option<(NodeId, Rect)>,
        candidates: &[(NodeId, Rect)],
        direction: FocusDirection,
        viewport: Rect,
    ) -> Option<NodeId>;
}

/// Quasar's built-in rule ([`FocusNavigation::Directional`]) as a
/// [`FocusNavigator`], for navigators that change only some cases and fall
/// back to it.
#[derive(Clone, Copy, Debug, Default)]
pub struct DirectionalNavigator;

impl FocusNavigator for DirectionalNavigator {
    fn next(
        &self,
        from: Option<(NodeId, Rect)>,
        candidates: &[(NodeId, Rect)],
        direction: FocusDirection,
        viewport: Rect,
    ) -> Option<NodeId> {
        // With nothing focused, start from the screen edge opposite the
        // arrow; ties go to the top-left (reading order).
        let edge = || {
            let v = viewport;
            match direction {
                FocusDirection::Down => Rect::new(v.x, v.y, v.width, 0.0),
                FocusDirection::Up => Rect::new(v.x, v.bottom(), v.width, 0.0),
                FocusDirection::Right => Rect::new(v.x, v.y, 0.0, v.height),
                FocusDirection::Left => Rect::new(v.right(), v.y, 0.0, v.height),
            }
        };
        let mut best: Option<((bool, f32, f32), NodeId)> = None;
        for &(id, rect) in candidates {
            let score = match from {
                Some((_, from)) => direction_score(from, rect, direction),
                None => direction_score(edge(), rect, direction).map(|(far, gap, _)| {
                    let lead = match direction {
                        FocusDirection::Up | FocusDirection::Down => rect.x,
                        FocusDirection::Left | FocusDirection::Right => rect.y,
                    };
                    (far, gap, lead)
                }),
            };
            let Some(score) = score else {
                continue;
            };
            if best.is_none_or(|(b, _)| score < b) {
                best = Some((score, id));
            }
        }
        best.map(|(_, id)| id)
    }
}

/// Where keyboard focus was when its node went away ([`Ui::remove`],
/// [`Ui::clear`]), or where a game says it was ([`Ui::set_focus_anchor`]).
///
/// While an anchor is set and nothing is focused:
/// * the next arrow moves from `rect`: the built-in directional rule and a
///   game's [`FocusNavigator`] get `from = Some((NodeId::DETACHED, rect))`;
/// * Tab, Shift+Tab and tree-order arrows move from `order`: the node that
///   took the removed node's place in [`Ui::focus_order`] (next) or the one
///   before it (previous), wrapping; without `order` they start from the
///   first (or last) node, as with nothing focused;
/// * at the next layout, a visible, enabled, focusable node with the same
///   `key` ([`Ui::set_key`]) takes focus with no input (keyed restore).
///
/// It clears once focus lands on a node (by key, keys, a click,
/// [`Ui::focus`] or [`Ui::set_modal`]) or the pointer moves, presses or
/// scrolls. Activation keys do nothing while anchored: a game that wants
/// Enter to act on the removed widget checks [`Ui::focus_anchor`] itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FocusAnchor {
    /// The focused node's last layout rectangle.
    pub rect: Rect,
    /// Its key ([`Ui::set_key`]), if it had one.
    pub key: Option<String>,
    /// Its index in [`Ui::focus_order`] when it went away.
    pub order: Option<usize>,
}

pub struct Ui {
    pub(crate) nodes: BTreeMap<NodeId, UiNode>,
    /// Game keys of nodes ([`Ui::set_key`]).
    pub(crate) keys: BTreeMap<NodeId, String>,
    /// Where focus was when its node went away ([`FocusAnchor`]).
    pub(crate) focus_anchor: Option<FocusAnchor>,
    /// Accessibility names and descriptions ([`Ui::set_access_name`]).
    pub(crate) access: BTreeMap<NodeId, crate::access::AccessText>,
    pub(crate) roots: Vec<NodeId>,
    pub(crate) next_id: u64,
    pub(crate) focus: Option<NodeId>,
    pub(crate) focus_initialized: bool,
    pub(crate) focus_navigator: Option<std::sync::Arc<dyn FocusNavigator>>,
    pub(crate) modal: Option<NodeId>,
    pub(crate) pointer_capture: Option<NodeId>,
    pub(crate) last_pointer: Option<Vec2>,
    pub(crate) pointer_active: bool,
    pub(crate) slider_drag: Option<NodeId>,
    pub(crate) slider_editing: Option<NodeId>,
    /// A text slides, so the next frame looks different.
    pub(crate) sliding: bool,
    pub(crate) scroll_held: Option<crate::scroll_bar::Held>,
    /// Whether any node has had a scroll bar of its own.
    pub(crate) own_scroll_bars: bool,
    pub(crate) text_drag: Option<NodeId>,
    pub(crate) capturing: Option<(NodeId, String)>,
    pub(crate) strings: BTreeMap<String, String>,
    pub(crate) locale_revision: u64,
    pub(crate) language: Option<String>,
    pub(crate) theme: Theme,
    pub(crate) layout: Vec<LayoutEntry>,
    pub(crate) content_sizes: BTreeMap<NodeId, Vec2>,
    pub(crate) focus_order: Vec<NodeId>,
    pub(crate) scale: f32,
    pub(crate) clipboard: Box<dyn Clipboard>,
    /// Seconds of `dt` summed over updates, for double-click timing.
    pub(crate) time: f64,
    pub(crate) double_click: DoubleClick,
    pub(crate) last_click: Option<crate::interact::ClickRecord>,
    /// Node and last pointer position per button, for pointer-event nodes.
    pub(crate) button_capture: [Option<(NodeId, Vec2)>; 5],
    pub(crate) pointer_hover: Option<NodeId>,
    pub(crate) tooltip_node: Option<NodeId>,
    pub(crate) tooltip_time: f32,
    pub(crate) active_tooltip: Option<ActiveTooltip>,
    pub(crate) drag: Option<DragState>,
    pub(crate) drag_candidate: Option<(NodeId, PointerButton, Vec2)>,
    pub(crate) pixel_grid: Option<u32>,
    pub(crate) viewport: Rect,
    /// Caret blink period in seconds (`None`: always shown).
    pub(crate) caret_blink: Option<f64>,
    /// Held pointer buttons and modifiers as of the last update, so
    /// [`Ui::apply_events`] can carry them between events.
    pub(crate) held_buttons: [bool; 5],
    pub(crate) last_modifiers: crate::Modifiers,
    pub(crate) hover_policy: HoverPolicy,
    pub(crate) focus_navigation: FocusNavigation,
    /// The [`Widget::Select`] whose option list is open.
    pub(crate) select_open: Option<NodeId>,
    /// The number box being typed in, and the step button held down.
    pub(crate) number_edit: Option<crate::number::NumberEdit>,
    pub(crate) number_hold: Option<crate::number::NumberHold>,
}

impl Ui {
    pub fn new(theme: Theme) -> Self {
        Self {
            nodes: BTreeMap::new(),
            access: BTreeMap::new(),
            keys: BTreeMap::new(),
            focus_anchor: None,
            roots: Vec::new(),
            next_id: 1,
            focus: None,
            focus_initialized: false,
            focus_navigator: None,
            modal: None,
            pointer_capture: None,
            last_pointer: None,
            pointer_active: false,
            slider_drag: None,
            slider_editing: None,
            sliding: false,
            scroll_held: None,
            own_scroll_bars: false,
            text_drag: None,
            capturing: None,
            strings: BTreeMap::new(),
            locale_revision: 0,
            language: None,
            theme,
            layout: Vec::new(),
            content_sizes: BTreeMap::new(),
            focus_order: Vec::new(),
            scale: 1.0,
            clipboard: Box::new(MemoryClipboard::default()),
            time: 0.0,
            double_click: DoubleClick::default(),
            last_click: None,
            button_capture: [None; 5],
            pointer_hover: None,
            tooltip_node: None,
            tooltip_time: 0.0,
            active_tooltip: None,
            drag: None,
            drag_candidate: None,
            pixel_grid: None,
            viewport: Rect::ZERO,
            caret_blink: None,
            held_buttons: [false; 5],
            last_modifiers: crate::Modifiers::NONE,
            hover_policy: HoverPolicy::FocusFollowsHover,
            focus_navigation: FocusNavigation::TreeOrder,
            select_open: None,
            number_edit: None,
            number_hold: None,
        }
    }

    /// Sets how hovering and focus interact (default
    /// [`HoverPolicy::FocusFollowsHover`]).
    pub fn set_hover_policy(&mut self, policy: HoverPolicy) {
        self.hover_policy = policy;
    }

    pub fn hover_policy(&self) -> HoverPolicy {
        self.hover_policy
    }

    /// Sets how arrow keys move focus (default
    /// [`FocusNavigation::TreeOrder`]).
    pub fn set_focus_navigation(&mut self, navigation: FocusNavigation) {
        self.focus_navigation = navigation;
    }

    pub fn focus_navigation(&self) -> FocusNavigation {
        self.focus_navigation
    }

    /// Lets the game pick where every arrow moves focus (all four arrows, as
    /// with [`FocusNavigation::Directional`], whatever
    /// [`focus_navigation`](Self::focus_navigation) says). `None` returns to
    /// the built-in rules. Lists, selects, tabs, sliders and text fields keep
    /// using the arrows for their own values.
    pub fn set_focus_navigator(&mut self, navigator: Option<std::sync::Arc<dyn FocusNavigator>>) {
        self.focus_navigator = navigator;
    }

    fn directional_focus(&self) -> bool {
        self.focus_navigation == FocusNavigation::Directional || self.focus_navigator.is_some()
    }

    /// Accepts only typed or pasted characters for which `filter` returns
    /// true in text field `id` (`None`: everything but control characters).
    pub fn set_text_filter(
        &mut self,
        id: NodeId,
        filter: Option<crate::CharFilter>,
    ) -> UiResult<()> {
        self.node_mut(id)?.text_filter = filter;
        Ok(())
    }

    /// Blinks text field carets with this period in seconds, on for the
    /// first half and restarting at every edit or caret move. `None` (the default) keeps carets steady.
    pub fn set_caret_blink(&mut self, period: Option<f64>) {
        self.caret_blink = period.filter(|p| p.is_finite() && *p > 0.0);
    }

    /// Seconds since text field `id` was last edited or its caret moved,
    /// in `Ui` time (summed `dt`), for a game driving its own blink.
    pub fn caret_age(&self, id: NodeId) -> Option<f64> {
        let node = self.nodes.get(&id)?;
        matches!(
            node.widget,
            Widget::TextInput { .. } | Widget::TextArea { .. }
        )
        .then(|| (self.time - node.caret_epoch).max(0.0))
    }

    /// Whether text field `id`'s caret shows now under
    /// [`Self::set_caret_blink`].
    pub fn caret_visible(&self, id: NodeId) -> bool {
        match (self.caret_blink, self.caret_age(id)) {
            (Some(period), Some(age)) => crate::caret_blink_visible(age, period),
            _ => true,
        }
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }
    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
    }
    pub fn scale(&self) -> f32 {
        self.scale
    }
    pub fn node(&self, id: NodeId) -> Option<&UiNode> {
        self.nodes.get(&id)
    }
    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }
    pub fn layout_entries(&self) -> &[LayoutEntry] {
        &self.layout
    }
    pub fn focus_order(&self) -> &[NodeId] {
        &self.focus_order
    }
    pub fn focused(&self) -> Option<NodeId> {
        self.focus
    }

    /// Where the focused text field is, in physical pixels; `None` when no
    /// field has the focus. An input method's window belongs beside it
    /// (`quasar-window`'s `GameWindow::set_ime_area`).
    pub fn focused_text(&self) -> Option<Rect> {
        let id = self.focus?;
        let types = matches!(
            self.nodes.get(&id)?.widget,
            Widget::TextInput { .. } | Widget::TextArea { .. } | Widget::NumberInput { .. }
        );
        let entry = self.layout.iter().find(|e| e.id == id)?;
        types.then_some(entry.rect)
    }

    /// Where focus was when its node was removed, while nothing has taken
    /// focus since (see [`FocusAnchor`]).
    pub fn focus_anchor(&self) -> Option<&FocusAnchor> {
        self.focus_anchor.as_ref()
    }

    /// Sets (or clears) the focus anchor and leaves no node focused: for a
    /// game that builds a fresh `Ui` and carries the old one's
    /// [`focus_memory`](Self::focus_memory) over. The next layout applies
    /// keyed restore; the first focusable node is not focused by default.
    pub fn set_focus_anchor(&mut self, anchor: Option<FocusAnchor>) {
        self.focus_initialized = true;
        if anchor.is_some() {
            self.focus = None;
        }
        self.focus_anchor = anchor;
    }

    /// The anchor that removing the focused node now would leave: the
    /// focused node's rectangle, key and order index, or the current anchor
    /// when nothing is focused. Carry it into a rebuilt `Ui` with
    /// [`set_focus_anchor`](Self::set_focus_anchor).
    pub fn focus_memory(&self) -> Option<FocusAnchor> {
        match self.focus {
            Some(id) => Some(self.anchor_for(id)),
            None => self.focus_anchor.clone(),
        }
    }

    fn anchor_for(&self, id: NodeId) -> FocusAnchor {
        FocusAnchor {
            rect: self
                .layout
                .iter()
                .find(|entry| entry.id == id)
                .map_or(Rect::ZERO, |entry| entry.rect),
            key: self.keys.get(&id).cloned(),
            order: self.focus_order.iter().position(|o| *o == id),
        }
    }

    /// Gives `id` a game key that survives a rebuild: when the focused node
    /// is removed, a node built later with the same key takes focus (see
    /// [`FocusAnchor`]). Keys should be unique; the first node in tree order
    /// wins otherwise. `None` removes the key.
    pub fn set_key(&mut self, id: NodeId, key: Option<String>) -> UiResult<()> {
        if !self.nodes.contains_key(&id) {
            return Err(UiError::UnknownNode);
        }
        match key {
            Some(key) => self.keys.insert(id, key),
            None => self.keys.remove(&id),
        };
        Ok(())
    }

    /// `id`'s key ([`set_key`](Self::set_key)).
    pub fn key(&self, id: NodeId) -> Option<&str> {
        self.keys.get(&id).map(String::as_str)
    }

    /// The node with `key` (the lowest id if several share it).
    pub fn node_with_key(&self, key: &str) -> Option<NodeId> {
        self.keys
            .iter()
            .find(|(_, k)| k.as_str() == key)
            .map(|(id, _)| *id)
    }

    /// Removes `id` and everything under it. Removing the focused node (or
    /// an ancestor) leaves a [`FocusAnchor`] where it was, so the keyboard
    /// user's place survives a rebuild. Pointer captures, drags, open
    /// selects, rebinds and the modal that pointed into the removed nodes
    /// are dropped.
    pub fn remove(&mut self, id: NodeId) -> UiResult<()> {
        let node = self.nodes.get(&id).ok_or(UiError::UnknownNode)?;
        match node.parent {
            Some(parent) => {
                if let Some(parent) = self.nodes.get_mut(&parent) {
                    parent.children.retain(|c| *c != id);
                }
            }
            None => self.roots.retain(|r| *r != id),
        }
        let mut gone = std::collections::BTreeSet::new();
        let mut stack = vec![id];
        while let Some(next) = stack.pop() {
            if let Some(node) = self.nodes.get(&next) {
                stack.extend(node.children.iter().copied());
            }
            gone.insert(next);
        }
        self.forget(&gone);
        Ok(())
    }

    /// Removes every node (a rebuild in place). Settings (theme, strings,
    /// navigation, hover policy, pixel grid) stay; the focused node leaves
    /// a [`FocusAnchor`] like [`remove`](Self::remove).
    pub fn clear(&mut self) {
        let gone: std::collections::BTreeSet<NodeId> = self.nodes.keys().copied().collect();
        self.roots.clear();
        self.forget(&gone);
    }

    /// Drops every reference to the `gone` nodes.
    fn forget(&mut self, gone: &std::collections::BTreeSet<NodeId>) {
        if gone.is_empty() {
            return;
        }
        let dead = |id: &NodeId| gone.contains(id);
        if let Some(focus) = self.focus.filter(dead) {
            self.focus_anchor = Some(self.anchor_for(focus));
            self.focus = None;
            self.focus_initialized = true;
        }
        for id in gone {
            self.nodes.remove(id);
            self.access.remove(id);
            self.keys.remove(id);
            self.content_sizes.remove(id);
        }
        self.layout.retain(|entry| !dead(&entry.id));
        self.focus_order.retain(|id| !dead(id));
        for slot in [
            &mut self.modal,
            &mut self.pointer_capture,
            &mut self.slider_drag,
            &mut self.slider_editing,
            &mut self.text_drag,
            &mut self.pointer_hover,
            &mut self.tooltip_node,
            &mut self.select_open,
        ] {
            if slot.is_some_and(|id| dead(&id)) {
                *slot = None;
            }
        }
        self.number_edit = self.number_edit.take().filter(|edit| !dead(&edit.id));
        self.number_hold = self.number_hold.filter(|hold| !dead(&hold.id));
        if self.capturing.as_ref().is_some_and(|(id, _)| dead(id)) {
            self.capturing = None;
        }
        if self.scroll_held.is_some_and(|held| dead(&held.node)) {
            self.scroll_held = None;
        }
        for capture in &mut self.button_capture {
            if capture.is_some_and(|(id, _)| dead(&id)) {
                *capture = None;
            }
        }
        if self.active_tooltip.as_ref().is_some_and(|t| dead(&t.node)) {
            self.active_tooltip = None;
        }
        if self
            .drag
            .as_ref()
            .is_some_and(|d| dead(&d.source) || d.over.is_some_and(|o| dead(&o)))
        {
            self.drag = None;
        }
        if let Some(drag) = &mut self.drag {
            drag.path.retain(|id| !dead(id));
        }
        if self.drag_candidate.is_some_and(|(id, _, _)| dead(&id)) {
            self.drag_candidate = None;
        }
        if self.last_click.as_ref().is_some_and(|c| dead(&c.id)) {
            self.last_click = None;
        }
    }
    /// Marks a text field as holding text the person has not submitted, or
    /// (false) as settled. Typing sets it and submitting clears it.
    pub fn set_edited(&mut self, id: NodeId, edited: bool) {
        if let Some(node) = self.nodes.get_mut(&id) {
            node.edited = edited;
        }
    }

    /// Scrolls panels to where those with the same key
    /// ([`set_key`](Self::set_key)) are in `old`, for a UI that is rebuilt
    /// from scratch. Call it before the new tree's first
    /// [`layout`](Self::layout). Returns whether any is scrolled.
    pub fn carry_scroll(&mut self, old: &Self) -> bool {
        let mut any = false;
        for (id, key) in &old.keys {
            let from = old.nodes.get(id).map_or(Vec2::ZERO, |node| node.scroll);
            if from == Vec2::ZERO {
                continue;
            }
            let to = self.node_with_key(key);
            if let Some(node) = to.and_then(|id| self.nodes.get_mut(&id))
                && matches!(
                    node.widget,
                    Widget::Panel {
                        scrollable: true,
                        ..
                    }
                )
            {
                node.scroll = from;
                any = true;
            }
        }
        any
    }

    /// Continues what the person was doing in `old`, for a UI that is
    /// rebuilt from scratch while in use: keyboard focus, the caret and the
    /// text typed but not submitted, buttons held down, drags, hover,
    /// tooltips and the open select. Without it a rebuild between a press
    /// and its release loses the click, and one while typing loses the
    /// text.
    ///
    /// Call it after the new tree's first [`layout`](Self::layout). A node
    /// continues as the node with the same key ([`set_key`](Self::set_key)),
    /// or without a key as the node with the same id if it is the same kind
    /// of widget in the same place.
    pub fn carry_from(&mut self, old: &Self) {
        let rect = |ui: &Self, id| ui.layout.iter().find(|e| e.id == id).map(|e| e.rect);
        let same = |id: NodeId| -> Option<NodeId> {
            let from = old.nodes.get(&id)?;
            let to = match old.keys.get(&id) {
                Some(key) => self.node_with_key(key)?,
                None => Some(id).filter(|id| !self.keys.contains_key(id))?,
            };
            let node = self.nodes.get(&to)?;
            let same_kind =
                std::mem::discriminant(&node.widget) == std::mem::discriminant(&from.widget);
            (same_kind && (old.keys.contains_key(&id) || rect(self, to) == rect(old, id)))
                .then_some(to)
        };
        let focus = old.focus.and_then(same);
        let pointer_capture = old.pointer_capture.and_then(same);
        let slider_drag = old.slider_drag.and_then(same);
        let slider_editing = old.slider_editing.and_then(same);
        let text_drag = old.text_drag.and_then(same);
        let scroll_held = old.scroll_held.and_then(|mut held| {
            held.node = same(held.node)?;
            Some(held)
        });
        let pointer_hover = old.pointer_hover.and_then(same);
        let tooltip_node = old.tooltip_node.and_then(same);
        let select_open = old.select_open.and_then(same);
        let number_edit = old.number_edit.clone().and_then(|mut edit| {
            edit.id = same(edit.id)?;
            Some(edit)
        });
        let number_hold = old.number_hold.and_then(|mut hold| {
            hold.id = same(hold.id)?;
            Some(hold)
        });
        let button_capture = old
            .button_capture
            .map(|c| c.and_then(|(id, at)| Some((same(id)?, at))));
        let last_click = old.last_click.and_then(|mut click| {
            click.id = same(click.id)?;
            Some(click)
        });
        let active_tooltip = old.active_tooltip.clone().and_then(|mut tip| {
            tip.node = same(tip.node)?;
            Some(tip)
        });
        let drag = old.drag.clone().and_then(|mut drag| {
            drag.source = same(drag.source)?;
            drag.path = drag.path.into_iter().filter_map(same).collect();
            drag.over = drag.over.and_then(same);
            Some(drag)
        });
        let drag_candidate = old
            .drag_candidate
            .and_then(|(id, button, at)| Some((same(id)?, button, at)));
        let states: Vec<(NodeId, NodeId)> = old
            .nodes
            .values()
            .filter(|n| n.edited || n.state != WidgetState::default())
            .filter_map(|n| Some((n.id, same(n.id)?)))
            .collect();

        for (from, to) in states {
            let from = &old.nodes[&from];
            let node = self.nodes.get_mut(&to).expect("just found");
            node.state = from.state;
            if from.edited
                && let Some((old_text, old_cursor, old_anchor)) = typed_text(&from.widget)
                && let Some((text, cursor, anchor)) = typed_text_mut(&mut node.widget)
            {
                old_text.clone_into(text);
                (*cursor, *anchor) = (old_cursor, old_anchor);
                node.edited = true;
            }
        }
        // The caret stays put in a focused field whose text is the same.
        if let (Some(from), Some(to)) = (old.focus, focus)
            && let Some(from) = old.nodes.get(&from)
            && let Some((old_text, old_cursor, old_anchor)) = typed_text(&from.widget)
            && let Some(node) = self.nodes.get_mut(&to)
            && let Some((text, cursor, anchor)) = typed_text_mut(&mut node.widget)
            && text == old_text
        {
            (*cursor, *anchor) = (old_cursor, old_anchor);
            node.text_scroll = from.text_scroll;
            if matches!(node.widget, Widget::TextArea { .. }) {
                node.scroll = from.scroll;
            }
            node.caret_epoch = from.caret_epoch;
        }
        if focus.is_some() {
            self.focus = focus;
            self.focus_anchor = None;
        }
        self.focus_initialized |= old.focus_initialized;
        self.pointer_capture = pointer_capture;
        self.slider_drag = slider_drag;
        self.slider_editing = slider_editing;
        self.scroll_held = scroll_held;
        self.text_drag = text_drag;
        self.pointer_hover = pointer_hover;
        self.tooltip_node = tooltip_node;
        self.tooltip_time = old.tooltip_time;
        self.active_tooltip = active_tooltip;
        self.set_open_select(select_open);
        self.number_edit = number_edit;
        self.number_hold = number_hold;
        self.button_capture = button_capture;
        self.last_click = last_click;
        self.drag = drag;
        self.drag_candidate = drag_candidate;
        self.last_pointer = old.last_pointer;
        self.pointer_active = old.pointer_active;
        self.held_buttons = old.held_buttons;
        self.last_modifiers = old.last_modifiers;
        self.time = old.time;
    }

    pub fn modal(&self) -> Option<NodeId> {
        self.modal
    }
    pub fn is_capturing(&self) -> bool {
        self.capturing.is_some()
    }
    pub fn set_localized(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.strings.insert(key.into(), value.into());
        self.locale_revision += 1;
    }
    /// Replaces every localised string with `localization`'s merged chain
    /// and bumps [`Self::locale_revision`]. Keyed texts re-resolve and
    /// re-measure on the next layout.
    pub fn set_localization(&mut self, localization: &crate::Localization) {
        self.strings = localization.merged();
        self.language = localization.language().map(str::to_owned);
        self.locale_revision += 1;
    }
    /// Language tag of the installed localisation.
    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }
    /// Increments whenever localised strings change; compare it with a
    /// stored value to re-format dynamic text (scores, counters).
    pub fn locale_revision(&self) -> u64 {
        self.locale_revision
    }
    /// Keys used by widgets in this tree that have no localised string
    /// (they show their fallback). Sorted and deduplicated.
    pub fn missing_keys(&self) -> Vec<String> {
        let mut missing: Vec<String> = Vec::new();
        let mut check = |text: &UiText| {
            if let Some(key) = &text.key
                && !self.strings.contains_key(key)
            {
                missing.push(key.clone());
            }
        };
        for node in self.nodes.values() {
            match &node.widget {
                Widget::Label { text, .. } | Widget::Button { text, .. } => check(text),
                Widget::Slider { label, .. }
                | Widget::Checkbox { label, .. }
                | Widget::Progress { label, .. }
                | Widget::NumberInput { label, .. }
                | Widget::Section { title: label, .. }
                | Widget::Binding { label, .. } => check(label),
                Widget::Select { label, options, .. } => {
                    check(label);
                    options.iter().for_each(&mut check);
                }
                Widget::Tabs { tabs, .. } => tabs.iter().for_each(&mut check),
                Widget::TextInput { placeholder, .. } | Widget::TextArea { placeholder, .. } => {
                    check(placeholder)
                }
                Widget::List { items, .. } => items.iter().for_each(&mut check),
                Widget::RichText { spans, .. } => {
                    for span in spans {
                        if let RichSpan::Text(text)
                        | RichSpan::Run { text, .. }
                        | RichSpan::Key(text) = span
                        {
                            check(text);
                        }
                    }
                }
                Widget::Panel { .. }
                | Widget::Image { .. }
                | Widget::Spacer
                | Widget::Custom { .. }
                | Widget::VirtualList { .. } => {}
            }
        }
        missing.sort();
        missing.dedup();
        missing
    }
    /// Lays out a [`Widget::RichText`] node at `limit` physical width.
    pub(crate) fn rich_layout(
        &self,
        node: &UiNode,
        measure: &dyn TextMeasure,
        limit: f32,
        scale: f32,
    ) -> RichLayout {
        let Widget::RichText { spans, style, .. } = &node.widget else {
            return RichLayout::default();
        };
        let size = self.text_size(node, *style) * scale;
        layout_rich(
            spans,
            |text| self.resolve_text(text).to_owned(),
            |run, look| measure.measure_look(run, *style, look, size).x,
            &crate::widget::RichRoom::new(measure, *style, size, scale, limit),
        )
    }

    pub fn resolve_text<'a>(&'a self, text: &'a UiText) -> &'a str {
        text.key
            .as_ref()
            .and_then(|key| self.strings.get(key))
            .map_or(text.fallback.as_str(), String::as_str)
    }

    pub fn add_root(
        &mut self,
        widget: Widget,
        item: LayoutItem,
        layer: Layer,
        modal: bool,
    ) -> NodeId {
        let id = self.allocate_id();
        let node = UiNode::new(id, None, widget, item, layer, modal);
        self.nodes.insert(id, node);
        self.roots.push(id);
        id
    }

    pub fn add_child(
        &mut self,
        parent: NodeId,
        widget: Widget,
        item: LayoutItem,
    ) -> UiResult<NodeId> {
        let layer = self.nodes.get(&parent).ok_or(UiError::UnknownNode)?.layer;
        let id = self.allocate_id();
        let node = UiNode::new(id, Some(parent), widget, item, layer, false);
        self.nodes.insert(id, node);
        self.nodes
            .get_mut(&parent)
            .ok_or(UiError::UnknownNode)?
            .children
            .push(id);
        Ok(id)
    }

    fn allocate_id(&mut self) -> NodeId {
        let id = NodeId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Sets or clears a node's visual override. See [`NodeStyle`].
    pub fn set_style(&mut self, id: NodeId, style: Option<NodeStyle>) -> UiResult<()> {
        if let Some(style) = style {
            let finite = style.radius.is_finite()
                && style.radius >= 0.0
                && style
                    .border
                    .is_none_or(|border| border.width.is_finite() && border.width >= 0.0);
            if !finite {
                return Err(UiError::InvalidValue);
            }
        }
        self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.style = style;
        Ok(())
    }

    /// Sets the size of a node's body text in logical units, or returns it to
    /// the theme's. Its headings and small text grow in proportion. The
    /// height of rows and paddings stays the theme's: give a control with
    /// large text a larger [`LayoutItem`].
    pub fn set_text_size(&mut self, id: NodeId, size: Option<f32>) -> UiResult<()> {
        if size.is_some_and(|size| !size.is_finite() || size <= 0.0) {
            return Err(UiError::InvalidValue);
        }
        self.nodes
            .get_mut(&id)
            .ok_or(UiError::UnknownNode)?
            .text_size = size;
        Ok(())
    }

    /// Says how large a node's contents are, in logical units, for a game
    /// that draws the widget its own way. An [`Length::Auto`](crate::Length)
    /// size is this, and so is the least room a parent sized by its contents
    /// makes for it. `None` leaves it to the widget.
    pub fn set_content_size(&mut self, id: NodeId, size: Option<Vec2>) -> UiResult<()> {
        if size.is_some_and(|s| !s.finite()) {
            return Err(UiError::InvalidValue);
        }
        self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.needs = size;
        Ok(())
    }

    /// The size of a node's text in `style`, in logical units.
    pub(crate) fn text_size(&self, node: &UiNode, style: crate::TextStyle) -> f32 {
        let size = self.theme.size(style);
        match node.text_size {
            Some(body) => size * (body / self.theme.font_size.max(f32::EPSILON)),
            None => size,
        }
    }

    /// Replaces a node's layout item (size, margin, offset, alignment, anchor).
    pub fn set_layout_item(&mut self, id: NodeId, item: LayoutItem) -> UiResult<()> {
        self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.item = item;
        Ok(())
    }

    pub fn set_visible(&mut self, id: NodeId, visible: bool) -> UiResult<()> {
        self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.visible = visible;
        if !visible && self.focus == Some(id) {
            self.focus = None;
        }
        Ok(())
    }
    pub fn set_enabled(&mut self, id: NodeId, enabled: bool) -> UiResult<()> {
        self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.enabled = enabled;
        Ok(())
    }
    /// Sets the displayed binding of a [`Widget::Binding`] row.
    pub fn set_binding_value(&mut self, id: NodeId, value: impl Into<String>) -> UiResult<()> {
        match &mut self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.widget {
            Widget::Binding { value: current, .. } => *current = value.into(),
            _ => return Err(UiError::InvalidValue),
        }
        Ok(())
    }
    /// Overrides the colours `id`'s widget paints with (`None` restores the
    /// theme). See [`WidgetColors`].
    pub fn set_colors(&mut self, id: NodeId, colors: Option<WidgetColors>) -> UiResult<()> {
        self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.colors = colors;
        Ok(())
    }
    pub fn colors(&self, id: NodeId) -> Option<WidgetColors> {
        self.nodes.get(&id).and_then(|node| node.colors)
    }
    /// Sets only the text colour of `id` (labels of any style, button and
    /// control text), keeping its other colour overrides.
    pub fn set_text_color(&mut self, id: NodeId, color: Option<Color>) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        let mut colors = node.colors.unwrap_or_default();
        colors.text = color;
        node.colors = (colors != WidgetColors::default()).then_some(colors);
        Ok(())
    }

    pub fn set_text(&mut self, id: NodeId, text: UiText) -> UiResult<()> {
        match &mut self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.widget {
            Widget::Label { text: value, .. }
            | Widget::Button { text: value, .. }
            | Widget::Slider { label: value, .. }
            | Widget::Checkbox { label: value, .. }
            | Widget::Select { label: value, .. }
            | Widget::Progress { label: value, .. }
            | Widget::NumberInput { label: value, .. }
            | Widget::Section { title: value, .. }
            | Widget::Binding { label: value, .. } => *value = text,
            Widget::TextInput { placeholder, .. } | Widget::TextArea { placeholder, .. } => {
                *placeholder = text
            }
            _ => return Err(UiError::InvalidValue),
        }
        Ok(())
    }
    pub fn set_value(&mut self, id: NodeId, value: f32) -> UiResult<f32> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        match &mut node.widget {
            Widget::Slider {
                value: current,
                min,
                max,
                step,
                ..
            } => {
                if !value.is_finite() || !min.is_finite() || !max.is_finite() || *max < *min {
                    return Err(UiError::InvalidValue);
                }
                let value = value.clamp(*min, *max);
                let value = if *step > 0.0 {
                    (*min + ((value - *min) / *step).round() * *step).clamp(*min, *max)
                } else {
                    value
                };
                *current = value;
                Ok(value)
            }
            Widget::Progress {
                value: current,
                max,
                ..
            } => {
                if !value.is_finite() || !max.is_finite() {
                    return Err(UiError::InvalidValue);
                }
                // Without a total any amount goes.
                if *max <= 0.0 {
                    *current = value.max(0.0);
                    return Ok(*current);
                }
                *current = value.clamp(0.0, *max);
                Ok(*current)
            }
            _ => Err(UiError::InvalidValue),
        }
    }
    /// Fills a [`Widget::Progress`] to `fraction` of its length, or shows that
    /// the total is unknown with `None`.
    pub fn set_progress(&mut self, id: NodeId, fraction: Option<f32>) -> UiResult<()> {
        match &mut self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.widget {
            Widget::Progress { value, max, .. } if fraction.is_none_or(f32::is_finite) => {
                *value = fraction.unwrap_or(0.0).clamp(0.0, 1.0);
                *max = if fraction.is_some() { 1.0 } else { 0.0 };
                Ok(())
            }
            _ => Err(UiError::InvalidValue),
        }
    }
    pub fn set_checked(&mut self, id: NodeId, checked: bool) -> UiResult<()> {
        match &mut self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.widget {
            Widget::Checkbox { checked: value, .. } => {
                *value = checked;
                Ok(())
            }
            _ => Err(UiError::InvalidValue),
        }
    }
    pub fn set_selected(&mut self, id: NodeId, selected: usize) -> UiResult<()> {
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        match &mut node.widget {
            Widget::Select {
                options,
                selected: value,
                ..
            }
            | Widget::Tabs {
                tabs: options,
                selected: value,
                ..
            } => {
                if options.is_empty() {
                    return Err(UiError::InvalidValue);
                }
                *value = selected.min(options.len() - 1);
                Ok(())
            }
            Widget::List {
                items,
                selected: value,
                ..
            } => {
                if items.is_empty() {
                    return Err(UiError::InvalidValue);
                }
                *value = selected.min(items.len() - 1);
                Ok(())
            }
            _ => Err(UiError::InvalidValue),
        }
    }
    /// The [`Widget::Select`] whose option list is open, if any.
    pub fn open_select(&self) -> Option<NodeId> {
        self.select_open
    }

    /// Opens a [`Widget::Select`]'s option list, or closes it with `None`.
    /// Games that rebuild their UI carry it over with
    /// [`open_select`](Self::open_select) and this.
    pub fn set_open_select(&mut self, id: Option<NodeId>) {
        self.select_open = id.filter(|id| {
            matches!(
                self.nodes.get(id).map(|node| &node.widget),
                Some(Widget::Select { options, .. }) if !options.is_empty()
            )
        });
    }

    /// The open option list's rectangle and its option row height, in
    /// physical pixels.
    pub(crate) fn select_dropdown(&self) -> Option<(NodeId, Rect, f32)> {
        let id = self.select_open?;
        let node = self.nodes.get(&id)?;
        let Widget::Select { options, .. } = &node.widget else {
            return None;
        };
        let entry = self.layout.iter().find(|entry| entry.id == id)?;
        let row = self.theme.row_height * self.scale;
        let pad = 4.0 * self.scale;
        let width = entry.rect.width.max(120.0 * self.scale);
        let height = options.len() as f32 * row + pad * 2.0;
        let view = self.viewport;
        let below = entry.rect.y + entry.rect.height;
        let y = if below + height <= view.y + view.height || entry.rect.y - height < view.y {
            below.min((view.y + view.height - height).max(view.y))
        } else {
            entry.rect.y - height
        };
        let x = entry.rect.x.min(view.x + view.width - width).max(view.x);
        Some((id, Rect::new(x, y, width, height), row))
    }

    /// Where option `index` of the open option list is (physical pixels).
    pub fn select_option_rect(&self, id: NodeId, index: usize) -> Option<Rect> {
        let (open, rect, row) = self.select_dropdown()?;
        if open != id {
            return None;
        }
        let pad = 4.0 * self.scale;
        let y = rect.y + pad + index as f32 * row;
        (y + row <= rect.y + rect.height).then(|| Rect::new(rect.x, y, rect.width, row))
    }

    /// Input while a Select's option list is open. `true` when the list
    /// took the input (nothing else sees it this frame).
    fn select_dropdown_input(&mut self, input: &UiInput, frame: &mut UiFrame) -> bool {
        let Some((id, rect, row)) = self.select_dropdown() else {
            self.select_open = None;
            return false;
        };
        let visible = self
            .nodes
            .get(&id)
            .is_some_and(|node| node.visible && node.enabled);
        if !visible {
            self.select_open = None;
            return false;
        }
        if input.pointer.is_some() {
            self.last_pointer = input.pointer;
        }
        let any_button = crate::PointerButton::ALL
            .iter()
            .any(|button| input.button(*button).pressed);
        if input.cancel || input.activate {
            self.select_open = None;
        } else if any_button {
            self.select_open = None;
            if input.primary_pressed
                && let Some(pointer) = input.pointer
                && rect.contains(pointer)
            {
                let pad = 4.0 * self.scale;
                let index = ((pointer.y - rect.y - pad) / row).floor();
                if index >= 0.0 {
                    let index = index as usize;
                    let mut chosen = None;
                    if let Some(node) = self.nodes.get_mut(&id)
                        && let Widget::Select {
                            options,
                            selected,
                            action,
                            ..
                        } = &mut node.widget
                        && index < options.len()
                    {
                        *selected = index;
                        chosen = Some(*action);
                    }
                    if let Some(action) = chosen {
                        frame.events.push(UiEvent::Changed {
                            id,
                            value: UiValue::UInt(index as u32),
                        });
                        if let Some(action) = action {
                            frame.events.push(UiEvent::Pressed(action));
                        }
                    }
                }
            }
        } else if input.up || input.down {
            self.adjust_selection(id, if input.down { 1 } else { -1 }, frame);
        } else {
            // Pointer moves repaint the hover highlight; the rest waits.
            frame.consumed_pointer = input.pointer.is_some_and(|p| rect.contains(p));
            frame.consumed = frame.consumed_pointer;
            return true;
        }
        frame.consumed = true;
        frame.consumed_pointer = true;
        frame.consumed_keyboard = true;
        true
    }

    /// The first row a [`Widget::List`] shows.
    pub fn list_scroll(&self, id: NodeId) -> Option<usize> {
        match &self.nodes.get(&id)?.widget {
            Widget::List { scroll, .. } => Some(*scroll),
            _ => None,
        }
    }

    /// Sets the first row a [`Widget::List`] shows (clamped so the list
    /// stays full). Games that rebuild their UI carry the scroll over with
    /// [`list_scroll`](Self::list_scroll) and this.
    pub fn set_list_scroll(&mut self, id: NodeId, row: usize) -> UiResult<()> {
        let visible = self.list_visible(id);
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        let Widget::List { items, scroll, .. } = &mut node.widget else {
            return Err(UiError::InvalidValue);
        };
        *scroll = row.min(items.len().saturating_sub(visible.unwrap_or(1)));
        Ok(())
    }

    /// Whether a [`Widget::List`] shows its last row (for logs that follow
    /// new lines unless scrolled back).
    pub fn list_at_end(&self, id: NodeId) -> bool {
        let visible = self.list_visible(id).unwrap_or(1);
        match self.nodes.get(&id).map(|node| &node.widget) {
            Some(Widget::List { items, scroll, .. }) => *scroll + visible >= items.len(),
            _ => false,
        }
    }

    /// Scrolls a [`Widget::List`] the least amount that shows `row`.
    pub fn scroll_list_to(&mut self, id: NodeId, row: usize) -> UiResult<()> {
        let visible = self.list_visible(id).unwrap_or(1);
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        let Widget::List { items, scroll, .. } = &mut node.widget else {
            return Err(UiError::InvalidValue);
        };
        let row = row.min(items.len().saturating_sub(1));
        if row < *scroll {
            *scroll = row;
        } else if row >= *scroll + visible {
            *scroll = row + 1 - visible;
        }
        Ok(())
    }

    /// Whole rows a [`Widget::List`] shows at its last layout.
    /// Scrolls a list as little as it takes to have `row` in view.
    pub fn show_list_row(&mut self, id: NodeId, row: usize) -> UiResult<()> {
        let rows = self.list_visible(id).unwrap_or(1).max(1);
        let at = self.list_scroll(id).ok_or(UiError::UnknownNode)?;
        self.set_list_scroll(id, at.clamp((row + 1).saturating_sub(rows), row))
    }

    fn list_visible(&self, id: NodeId) -> Option<usize> {
        let entry = self.layout.iter().find(|entry| entry.id == id)?;
        Some(list_visible_rows(
            entry.rect.height,
            self.theme.row_height * self.scale,
        ))
    }

    pub fn set_scroll(&mut self, id: NodeId, offset: Vec2) -> UiResult<()> {
        let content = self.content_sizes.get(&id).copied().unwrap_or(Vec2::ZERO);
        let viewport = self
            .layout
            .iter()
            .find(|entry| entry.id == id)
            .map_or(Vec2::ZERO, |entry| {
                Vec2::new(entry.rect.width, entry.rect.height)
            });
        let node = self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?;
        node.scroll = Vec2::new(
            offset.x.clamp(0.0, (content.x - viewport.x).max(0.0)),
            offset.y.clamp(0.0, (content.y - viewport.y).max(0.0)),
        );
        Ok(())
    }
    pub fn set_modal(&mut self, modal: Option<NodeId>) {
        self.modal = modal;
        self.focus_initialized = true;
        if let Some(id) = modal {
            self.focus = self.first_focusable_in(id);
            if self.focus.is_some() {
                self.focus_anchor = None;
            }
        }
    }
    /// Focuses `id` (if visible, enabled and focusable) or nothing. Clears
    /// the [`FocusAnchor`] either way.
    pub fn focus(&mut self, id: Option<NodeId>) {
        self.focus_initialized = true;
        self.focus_anchor = None;
        self.focus = id.filter(|id| {
            self.nodes
                .get(id)
                .is_some_and(|node| node.visible && node.enabled && node.widget.focusable())
        });
    }
    pub fn begin_rebind(&mut self, id: NodeId) -> UiResult<()> {
        let node = self.nodes.get(&id).ok_or(UiError::UnknownNode)?;
        let Widget::Binding { action, .. } = &node.widget else {
            return Err(UiError::InvalidValue);
        };
        self.capturing = Some((id, action.clone()));
        Ok(())
    }
    pub fn finish_rebind(&mut self, value: impl Into<String>) -> Option<UiEvent> {
        let (id, action) = self.capturing.take()?;
        let value = value.into();
        match &mut self.nodes.get_mut(&id)?.widget {
            Widget::Binding { value: current, .. } => *current = value.clone(),
            _ => return None,
        }
        Some(UiEvent::RebindCaptured { id, action, value })
    }
    pub fn cancel_rebind(&mut self) {
        self.capturing = None;
    }

    pub fn layout(
        &mut self,
        viewport: Rect,
        scale: f32,
        safe_area: Edges,
        measure: &dyn TextMeasure,
    ) {
        let scale = self.pixel_grid.map_or(scale, |grid| grid as f32);
        let grid_measure = self.pixel_grid.map(|grid| crate::interact::GridMeasure {
            inner: measure,
            scale: grid as f32,
        });
        let measure: &dyn TextMeasure = match &grid_measure {
            Some(grid) => grid,
            None => measure,
        };
        if !viewport.valid()
            || !scale.is_finite()
            || scale <= 0.0
            || !safe_area.scaled(scale).left.is_finite()
        {
            self.layout.clear();
            return;
        }
        self.scale = scale;
        let safe = Edges {
            left: safe_area.left * scale,
            top: safe_area.top * scale,
            right: safe_area.right * scale,
            bottom: safe_area.bottom * scale,
        };
        self.viewport = viewport;
        let mut root_area = viewport.inset(safe);
        let grid = self.pixel_grid.map(|grid| grid as f32);
        let origin = Vec2::new(viewport.x, viewport.y);
        if let Some(grid) = grid {
            root_area = crate::interact::snap_rect(root_area, origin, grid);
        }
        let (entries, content_sizes) = {
            let mut pass = LayoutPass {
                ui: self,
                measure,
                scale,
                entries: Vec::new(),
                content_sizes: BTreeMap::new(),
                grid,
                origin,
            };
            let roots = self.roots.clone();
            for root in roots {
                if let Some(node) = pass.ui.nodes.get(&root) {
                    if !node.visible {
                        continue;
                    }
                } else {
                    continue;
                }
                let rect = pass.place_root(root, root_area);
                pass.layout_node(root, rect, root_area, root_area);
            }
            (pass.entries, pass.content_sizes)
        };
        self.layout = entries;
        for (id, content) in &content_sizes {
            if let Some(node) = self.nodes.get_mut(id) {
                node.content_size = *content;
            }
        }
        self.content_sizes = content_sizes;
        let areas: Vec<NodeId> = self
            .layout
            .iter()
            .map(|entry| entry.id)
            .filter(|id| {
                matches!(
                    self.nodes.get(id).map(|node| &node.widget),
                    Some(Widget::TextArea { .. })
                )
            })
            .collect();
        for id in areas {
            self.wrap_area(id, measure);
        }
        self.focus_order = self
            .layout
            .iter()
            .filter_map(|entry| {
                self.nodes.get(&entry.id).and_then(|node| {
                    (node.visible && node.enabled && node.widget.focusable()).then_some(entry.id)
                })
            })
            .collect();
        // Keyed restore: a rebuilt node with the removed node's key.
        if self.focus.is_none()
            && let Some(key) = self.focus_anchor.as_ref().and_then(|a| a.key.as_deref())
            && let Some(id) = self.focus_order.iter().copied().find(|id| {
                self.keys.get(id).is_some_and(|k| k == key)
                    && self
                        .modal
                        .is_none_or(|modal| self.is_descendant_or_self(*id, modal))
            })
        {
            self.focus = Some(id);
            self.focus_anchor = None;
        }
        if let Some(modal) = self.modal {
            if self
                .focus
                .is_none_or(|focus| !self.is_descendant_or_self(focus, modal))
                && self.focus_anchor.is_none()
            {
                self.focus = self.first_focusable_in(modal);
            }
        } else if !self.focus_initialized {
            self.focus = self.focus_order.first().copied();
            self.focus_initialized = true;
        }
    }

    pub fn update(
        &mut self,
        input: &UiInput,
        viewport: Rect,
        scale: f32,
        safe_area: Edges,
        measure_in: &dyn TextMeasure,
        dt: f32,
    ) -> UiFrame {
        self.update_with(input, viewport, scale, safe_area, measure_in, dt, true)
    }

    #[allow(clippy::collapsible_if, clippy::too_many_arguments)]
    pub(crate) fn update_with(
        &mut self,
        input: &UiInput,
        viewport: Rect,
        scale: f32,
        safe_area: Edges,
        measure_in: &dyn TextMeasure,
        dt: f32,
        relayout: bool,
    ) -> UiFrame {
        for button in crate::PointerButton::ALL {
            self.held_buttons[button.index()] = input.button(button).down;
        }
        self.last_modifiers = input.active_modifiers();
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let scale = self.pixel_grid.map_or(scale, |grid| grid as f32);
        let grid_measure = self.pixel_grid.map(|grid| crate::interact::GridMeasure {
            inner: measure_in,
            scale: grid as f32,
        });
        let measure: &dyn TextMeasure = match &grid_measure {
            Some(grid) => grid,
            None => measure_in,
        };
        if relayout || self.layout.is_empty() {
            self.layout(viewport, scale, safe_area, measure_in);
        }
        self.time += f64::from(dt);
        // Ends with the focus, however that went away.
        self.slider_editing = self.slider_editing();
        let mut frame = UiFrame {
            focus: self.focus,
            modifiers: input.active_modifiers(),
            ..UiFrame::default()
        };

        if self.capturing.is_some() {
            frame.consumed = true;
            frame.consumed_pointer = true;
            frame.consumed_keyboard = true;
            frame.consumed_text = true;
            frame.capturing = true;
            frame.modal = self.modal.is_some();
            if input.cancel {
                self.cancel_rebind();
                frame.events.push(UiEvent::Cancelled);
            }
            frame.focus = self.focus;
            self.animate(dt);
            return frame;
        }

        if self.select_open.is_some() && self.select_dropdown_input(input, &mut frame) {
            frame.focus = self.focus;
            self.animate(dt);
            return frame;
        }

        if let Some(scrolled) = self.drag_scroll_bar(input, &mut frame) {
            if scrolled {
                self.layout(viewport, scale, safe_area, measure_in);
            }
            self.last_pointer = input.pointer;
            frame.focus = self.focus;
            self.animate(dt);
            return frame;
        }

        if !input.scroll.x.is_finite() || !input.scroll.y.is_finite() {
            // Ignore malformed deltas below.
        } else if input.scroll.x != 0.0 || input.scroll.y != 0.0 {
            if let Some(pointer) = input.pointer
                && let Some(id) = self.scrollable_at(pointer)
            {
                let step = self.theme.row_height * scale;
                let list_height = self
                    .layout
                    .iter()
                    .find(|entry| entry.id == id)
                    .map_or(0.0, |entry| entry.rect.height);
                let node = self.nodes.get_mut(&id).unwrap();
                if let Widget::List { items, scroll, .. } = &mut node.widget {
                    // Lists scroll by whole rows: at least one per wheel
                    // notch, so small trackpad deltas still move.
                    let delta = -input.scroll.y;
                    let rows = if delta.abs() < 1.0 {
                        delta.signum() as i64
                    } else {
                        delta.round() as i64
                    };
                    let visible = list_visible_rows(list_height, step);
                    let max = items.len().saturating_sub(visible) as i64;
                    let next = (*scroll as i64 + rows).clamp(0, max.max(0)) as usize;
                    if next != *scroll {
                        *scroll = next;
                        frame.consumed = true;
                        frame.consumed_pointer = true;
                    }
                } else {
                    let content = self.content_sizes.get(&id).copied().unwrap_or(Vec2::ZERO);
                    let panel_size = self
                        .layout
                        .iter()
                        .find(|entry| entry.id == id)
                        .map_or(Vec2::ZERO, |entry| {
                            Vec2::new(entry.rect.width, entry.rect.height)
                        });
                    let before = node.scroll;
                    node.scroll.y = (node.scroll.y - input.scroll.y * step)
                        .clamp(0.0, (content.y - panel_size.y).max(0.0));
                    node.scroll.x = (node.scroll.x - input.scroll.x * step)
                        .clamp(0.0, (content.x - panel_size.x).max(0.0));
                    if node.scroll != before {
                        self.layout(viewport, scale, safe_area, measure_in);
                        frame.consumed = true;
                        frame.consumed_pointer = true;
                    }
                }
            }
        }

        // A stationary pointer must not reclaim selection after keyboard navigation.
        let pointer_moved = input.pointer.is_some() && input.pointer != self.last_pointer;
        self.last_pointer = input.pointer;
        if pointer_moved || input.primary_pressed || input.scroll != Vec2::ZERO {
            self.pointer_active = true;
            self.focus_anchor = None;
        }
        if input.next
            || input.previous
            || input.up
            || input.down
            || input.left
            || input.right
            || input.activate
            || input.cancel
            || !input.text.is_empty()
            || input.backspace
            || input.delete
            || input.home
            || input.end
            || input.select_all
        {
            self.pointer_active = false;
        }
        let hit = input
            .pointer
            .and_then(|pointer| self.interactive_at(pointer));
        let independent = self.hover_policy == HoverPolicy::Independent;
        let hovered = if self.pointer_active || independent {
            hit
        } else {
            None
        };
        // Nodes under a hovered pass-through node hover too.
        let mut also_hovered: Vec<NodeId> = Vec::new();
        if let (Some(_), Some(pointer)) = (hovered, input.pointer) {
            for id in self.interactive_stack_at(pointer) {
                let pass = self.nodes[&id].hover_pass_through;
                if Some(id) != hovered {
                    also_hovered.push(id);
                }
                if !pass {
                    break;
                }
            }
        }
        // Hover follows menu choices, but text fields acquire focus only on click,
        // and moving the mouse while typing must not steal editing focus.
        let editing = self.focus.is_some_and(|id| {
            self.nodes
                .get(&id)
                .is_some_and(|node| node.widget.takes_text())
        });
        if pointer_moved
            && self.pointer_active
            && !independent
            && !editing
            && let Some(id) = hovered
            && !self.nodes[&id].widget.takes_text()
        {
            self.set_focus_internal(Some(id), &mut frame);
        }
        if self.pointer_capture.is_some_and(|id| {
            !self.focus_order.contains(&id)
                || self
                    .modal
                    .is_some_and(|modal| !self.is_descendant_or_self(id, modal))
        }) || (!input.primary_down && !input.primary_pressed && !input.primary_released)
        {
            self.pointer_capture = None;
            self.slider_drag = None;
            self.text_drag = None;
        }
        for node in self.nodes.values_mut() {
            node.state.pressed = self.pointer_capture == Some(node.id)
                && (input.primary_down || input.primary_pressed)
                && (hit == Some(node.id) || !matches!(node.widget, Widget::Button { .. }));
        }
        if self.pointer_capture.is_some() {
            frame.consumed = true;
            frame.consumed_pointer = true;
        }
        for node in self.nodes.values_mut() {
            node.state.hovered = hovered == Some(node.id) || also_hovered.contains(&node.id);
            if !node.state.hovered {
                node.state.hover_t =
                    (node.state.hover_t - dt * self.theme.transition_rate).max(0.0);
            }
        }
        if let Some(id) = hovered {
            for id in std::iter::once(id).chain(also_hovered) {
                if let Some(node) = self.nodes.get_mut(&id) {
                    node.state.hover_t =
                        (node.state.hover_t + dt * self.theme.transition_rate).min(1.0);
                }
            }
            frame.consumed_pointer = true;
        }

        self.pointer_interactions(input, &mut frame);
        if let Some(id) = self.pointer_hover
            && self.reports_pointer(id)
            && let Some(node) = self.nodes.get_mut(&id)
        {
            if !node.state.hovered {
                // It faded above, before this hover was known.
                node.state.hover_t =
                    (node.state.hover_t + 2.0 * dt * self.theme.transition_rate).min(1.0);
            }
            node.state.hovered = true;
        }

        if input.primary_pressed {
            if let Some(pointer) = input.pointer
                && let Some(id) = self.interactive_at(pointer)
            {
                self.pointer_capture = Some(id);
                if let Some(node) = self.nodes.get_mut(&id) {
                    node.state.pressed = true;
                    node.state.press_t = 1.0;
                }
                if self
                    .nodes
                    .get(&id)
                    .is_some_and(|node| node.widget.focusable())
                {
                    self.set_focus_internal(Some(id), &mut frame);
                    self.focused_directly(id);
                }
                if !matches!(self.nodes[&id].widget, Widget::Button { .. }) {
                    self.press(
                        id,
                        pointer,
                        input.active_modifiers().shift,
                        measure,
                        &mut frame,
                    );
                }
                frame.consumed = true;
                frame.consumed_pointer = true;
            }
        }

        if input.primary_down
            && let (Some(id), Some(pointer)) = (self.slider_drag, input.pointer)
        {
            self.drag_slider(id, pointer, &mut frame);
            frame.consumed = true;
            frame.consumed_pointer = true;
        }

        if input.primary_down
            && let (Some(id), Some(pointer)) = (self.text_drag, input.pointer)
        {
            match self.nodes.get(&id).map(|node| &node.widget) {
                Some(Widget::NumberInput { .. }) => self.drag_number(id, pointer, measure),
                Some(Widget::TextArea { .. }) => {
                    if let Some(index) = self.area_index_at(id, pointer, measure) {
                        self.move_area_caret(id, index, true);
                        self.show_area_caret(id);
                    }
                }
                _ => {}
            }
        }
        if input.primary_down
            && let (Some(id), Some(pointer)) = (self.text_drag, input.pointer)
            && let Some(position) = self.text_position_at(id, pointer, measure)
            && let Some(node) = self.nodes.get_mut(&id)
            && let Widget::TextInput { cursor, .. } = &mut node.widget
        {
            if *cursor != position {
                *cursor = position;
                node.caret_epoch = self.time;
            }
            frame.consumed = true;
            frame.consumed_pointer = true;
        }

        if input.primary_released {
            if let Some(id) = self.pointer_capture
                && hit == Some(id)
                && matches!(self.nodes[&id].widget, Widget::Button { .. })
            {
                self.activate(id, &mut frame);
            }
            self.pointer_capture = None;
            self.slider_drag = None;
            self.text_drag = None;
            for node in self.nodes.values_mut() {
                node.state.pressed = false;
            }
        }
        self.drag_and_drop(input, &mut frame);

        if self.modal.is_some() {
            frame.modal = true;
            frame.consumed_keyboard = true;
        }

        for request in &input.access {
            self.access_request(request, &mut frame);
            frame.consumed = true;
        }

        self.sync_number_edit(&mut frame);
        self.hold_number(input, dt, &mut frame);
        // Text areas and number boxes take the editing keys; the rest of
        // this update sees the input without them.
        let rest;
        let input = match self.text_keys(input, measure, &mut frame) {
            Some(left) => {
                rest = left;
                &rest
            }
            None => input,
        };

        if input.next || input.previous {
            self.move_focus(if input.next { 1 } else { -1 }, true, &mut frame);
            frame.consumed = true;
            frame.consumed_keyboard = true;
        } else if (input.up || input.down)
            && let Some(id) = self.focus
            && matches!(
                self.nodes.get(&id).map(|node| &node.widget),
                Some(Widget::VirtualList { .. })
            )
        {
            let delta = if input.down { 1 } else { -1 };
            self.move_virtual_selection(id, crate::interact::VirtualMove::By(delta), &mut frame);
            frame.consumed = true;
            frame.consumed_keyboard = true;
        } else if input.up || input.down {
            if let Some(id) = self.focus
                && matches!(
                    self.nodes.get(&id).map(|node| &node.widget),
                    Some(Widget::List { .. } | Widget::Select { .. } | Widget::Tabs { .. })
                )
            {
                if input.up || input.down {
                    self.adjust_selection(id, if input.down { 1 } else { -1 }, &mut frame);
                }
            } else if self.directional_focus() {
                self.move_focus_directional(
                    if input.down {
                        FocusDirection::Down
                    } else {
                        FocusDirection::Up
                    },
                    &mut frame,
                );
            } else {
                self.move_focus(if input.down { 1 } else { -1 }, false, &mut frame);
            }
            frame.consumed = true;
            frame.consumed_keyboard = true;
        }

        if (input.page_up || input.page_down || input.home || input.end)
            && let Some(id) = self.focus
            && matches!(
                self.nodes.get(&id).map(|node| &node.widget),
                Some(Widget::VirtualList { .. })
            )
        {
            use crate::interact::VirtualMove;
            let target = if input.home {
                VirtualMove::First
            } else if input.end {
                VirtualMove::Last
            } else if input.page_down {
                VirtualMove::Page(1)
            } else {
                VirtualMove::Page(-1)
            };
            self.move_virtual_selection(id, target, &mut frame);
            frame.consumed = true;
            frame.consumed_keyboard = true;
        }

        if input.left || input.right {
            // A slider that is not being edited leaves the arrows alone.
            let idle = self
                .focus
                .is_some_and(|id| self.waits_for_editing(id) && self.slider_editing() != Some(id));
            if let Some(id) = self.focus.filter(|_| !idle) {
                if matches!(
                    self.nodes.get(&id).map(|node| &node.widget),
                    Some(
                        Widget::Slider { .. }
                            | Widget::Select { .. }
                            | Widget::Tabs { .. }
                            | Widget::Section { .. }
                    )
                ) {
                    self.adjust_selection(id, if input.right { 1 } else { -1 }, &mut frame);
                    frame.consumed = true;
                    frame.consumed_keyboard = true;
                }
            }
            let own_arrows = self.focus.filter(|_| !idle).is_some_and(|id| {
                matches!(
                    self.nodes.get(&id).map(|node| &node.widget),
                    Some(
                        Widget::Slider { .. }
                            | Widget::Select { .. }
                            | Widget::Tabs { .. }
                            | Widget::TextInput { .. }
                    )
                )
            });
            if self.directional_focus() && !own_arrows {
                self.move_focus_directional(
                    if input.right {
                        FocusDirection::Right
                    } else {
                        FocusDirection::Left
                    },
                    &mut frame,
                );
                frame.consumed = true;
                frame.consumed_keyboard = true;
            }
        }

        let edits = self.focus.filter(|id| self.waits_for_editing(*id));
        if (input.activate || input.text == " ")
            && let Some(id) = edits
        {
            self.set_slider_editing(self.slider_editing() != Some(id));
            frame.consumed = true;
            frame.consumed_keyboard = true;
        } else if input.activate {
            if let Some(id) = self.focus {
                // Enter opens a choice's list, as a click does.
                self.set_open_select(Some(id));
                if self.select_open.is_none() {
                    self.activate(id, &mut frame);
                }
                frame.consumed = true;
                frame.consumed_keyboard = true;
            }
        }

        if input.cancel {
            if let Some(id) = self.focus
                && self
                    .nodes
                    .get(&id)
                    .is_some_and(|node| node.widget.takes_text())
            {
                self.number_edit = None;
                self.focus = None;
                frame.events.push(UiEvent::FocusChanged(None));
            }
            frame.consumed = true;
            frame.consumed_keyboard = true;
            frame.events.push(UiEvent::Cancelled);
        }

        if let Some(id) = self.focus
            && matches!(
                self.nodes.get(&id).map(|node| &node.widget),
                Some(Widget::TextInput { .. })
            )
        {
            self.ensure_text_visible(id, measure);
        }
        for node in self.nodes.values_mut() {
            node.preedit.clear();
            node.preedit_cursor = 0;
        }
        if let Some(id) = self.focus
            && matches!(
                self.nodes.get(&id).map(|node| &node.widget),
                Some(Widget::TextInput { .. } | Widget::TextArea { .. })
            )
        {
            if !input.preedit.is_empty() {
                if let Some(node) = self.nodes.get_mut(&id) {
                    node.preedit.clone_from(&input.preedit);
                    node.preedit_cursor = input.preedit_cursor;
                }
                frame.consumed = true;
                frame.consumed_keyboard = true;
                frame.consumed_text = true;
            }
            if self
                .nodes
                .get(&id)
                .is_some_and(|node| matches!(node.widget, Widget::TextInput { .. }))
                && (input.select_all
                    || input.copy
                    || input.cut
                    || input.paste
                    || !input.text.is_empty()
                    || input.backspace
                    || input.delete
                    || input.home
                    || input.end
                    || input.left
                    || input.right)
            {
                frame.consumed = true;
                frame.consumed_keyboard = true;
                frame.consumed_text = true;
                self.edit_text(id, input, measure, &mut frame);
                self.ensure_text_visible(id, measure);
            }
        }

        self.sync_number_edit(&mut frame);
        self.sliding = self.text_slides(measure);
        self.update_tooltip(input, measure, dt);
        frame.focus = self.focus;
        self.animate(dt);
        frame
    }

    /// Gives the keyboard to a focused text area or number box. Returns the
    /// input that is left when it took some.
    fn text_keys(
        &mut self,
        input: &UiInput,
        measure: &dyn TextMeasure,
        frame: &mut UiFrame,
    ) -> Option<UiInput> {
        let keys = input.select_all
            || input.copy
            || input.cut
            || input.paste
            || !input.text.is_empty()
            || input.backspace
            || input.delete
            || input.home
            || input.end
            || input.left
            || input.right
            || input.up
            || input.down
            || input.page_up
            || input.page_down
            || input.activate;
        let id = self.focus.filter(|_| keys)?;
        match &self.nodes.get(&id)?.widget {
            Widget::TextArea { .. } => self.area_keys(id, input, measure, frame),
            Widget::NumberInput { .. } => self.number_keys(id, input, measure, frame),
            _ => return None,
        }
        frame.consumed = true;
        frame.consumed_keyboard = true;
        frame.consumed_text = true;
        Some(UiInput {
            select_all: false,
            copy: false,
            cut: false,
            paste: false,
            text: String::new(),
            backspace: false,
            delete: false,
            home: false,
            end: false,
            left: false,
            right: false,
            up: false,
            down: false,
            page_up: false,
            page_down: false,
            activate: false,
            ..input.clone()
        })
    }

    /// Seconds until this UI looks different with no more input: 0 while a
    /// hover or press fades, the time to the next caret blink, tooltip,
    /// repeat of a held button, or step of a progress bar without a total or
    /// of a text that slides, or `None` when nothing is under way. A program
    /// that sleeps between events (`AppConfig::for_program`) wakes
    /// itself after that long.
    pub fn next_change(&self) -> Option<f32> {
        let fading = self.nodes.values().any(|node| {
            let state = &node.state;
            let hover = if state.hovered { 1.0 } else { 0.0 };
            let press = if state.pressed { 1.0 } else { 0.0 };
            node.visible && (state.hover_t != hover || state.press_t != press)
        });
        if fading {
            return Some(0.0);
        }
        let caret = self.caret_blink.and_then(|period| {
            let age = self.caret_age(self.focus?)?;
            let half = period * 0.5;
            Some((half - age % half) as f32)
        });
        let tooltip = self
            .tooltip_node
            .filter(|_| self.active_tooltip.is_none())
            .and_then(|id| self.nodes.get(&id)?.tooltip.as_ref())
            .map(|tooltip| (tooltip.delay - self.tooltip_time).max(0.0));
        let hold = self.number_hold.map(|hold| hold.wait);
        let sliding = self.sliding.then_some(1.0 / 60.0);
        // A bar without a total moves about 30 times a second.
        let bar = self
            .painted_nodes()
            .any(
                |painted| matches!(painted.node.widget, Widget::Progress { max, .. } if max <= 0.0),
            )
            .then_some(1.0 / 30.0);
        [caret, tooltip, hold, bar, sliding]
            .into_iter()
            .flatten()
            .min_by(f32::total_cmp)
    }

    fn animate(&mut self, dt: f32) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let rate = (dt * self.theme.transition_rate).clamp(0.0, 1.0);
        for node in self.nodes.values_mut() {
            let focus_target = if self.focus == Some(node.id)
                && (self.hover_policy == HoverPolicy::Independent
                    || !self.pointer_active
                    || node.state.hovered
                    || node.widget.takes_text())
            {
                1.0
            } else {
                0.0
            };
            // Focus communicates the current selection and must change this frame.
            node.state.focus_t = focus_target;
            let press_target = if node.state.pressed { 1.0 } else { 0.0 };
            node.state.press_t += (press_target - node.state.press_t) * rate;
            // The fade only ever gets closer; settle it once it cannot be seen.
            if (press_target - node.state.press_t).abs() < 0.004 {
                node.state.press_t = press_target;
            }
        }
    }

    fn set_focus_internal(&mut self, id: Option<NodeId>, frame: &mut UiFrame) {
        self.focus_initialized = true;
        if id.is_some() {
            self.focus_anchor = None;
        }
        if self.focus != id {
            self.focus = id;
            self.slider_editing = None;
            frame.focus = id;
            frame.events.push(UiEvent::FocusChanged(id));
        }
    }

    /// `tab` says that Tab moved it, and not an arrow key.
    fn move_focus(&mut self, direction: i32, tab: bool, frame: &mut UiFrame) {
        let order: Vec<NodeId> = self
            .focus_order
            .iter()
            .copied()
            .filter(|id| {
                self.modal
                    .is_none_or(|modal| self.is_descendant_or_self(*id, modal))
            })
            .collect();
        if order.is_empty() {
            self.set_focus_internal(None, frame);
            return;
        }
        let index = self
            .focus
            .and_then(|focus| order.iter().position(|id| *id == focus));
        // Anchored: the removed node's place in the full order, mapped
        // into this (possibly modal-scoped) order.
        let anchored = match (self.focus, &self.focus_anchor) {
            (
                None,
                Some(FocusAnchor {
                    order: Some(at), ..
                }),
            ) => Some(
                order
                    .iter()
                    .position(|id| {
                        self.focus_order
                            .iter()
                            .position(|o| o == id)
                            .is_some_and(|p| p >= *at)
                    })
                    .unwrap_or(order.len()),
            ),
            _ => None,
        };
        let len = order.len() as i32;
        let next = match (index, anchored) {
            (Some(index), _) => ((index as i32 + direction).rem_euclid(len)) as usize,
            // The node now in the removed one's place is "next"; the one
            // before it is "previous".
            (None, Some(at)) if direction > 0 => (at as i32).rem_euclid(len) as usize,
            (None, Some(at)) => (at as i32 - 1).rem_euclid(len) as usize,
            (None, None) if direction < 0 => order.len() - 1,
            (None, None) => 0,
        };
        self.set_focus_internal(Some(order[next]), frame);
        if tab {
            self.focused_directly(order[next]);
        }
    }

    /// Moves focus in `direction` with the game's [`FocusNavigator`], or
    /// the built-in [`DirectionalNavigator`]: first among the widgets that
    /// overlap the focused rectangle across the direction (nearest edge
    /// first, then the smallest centre offset), otherwise the nearest by edge
    /// distance. With nothing focused it starts from the screen edge opposite
    /// the arrow. Focus stays put when nothing lies that way.
    fn move_focus_directional(&mut self, direction: FocusDirection, frame: &mut UiFrame) {
        let rect_of = |id: NodeId| {
            self.layout
                .iter()
                .find(|entry| entry.id == id)
                .map(|entry| entry.rect)
        };
        let from = match self.focus {
            Some(id) => rect_of(id).map(|rect| (id, rect)),
            None => self
                .focus_anchor
                .as_ref()
                .map(|anchor| (NodeId::DETACHED, anchor.rect)),
        };
        let candidates: Vec<(NodeId, Rect)> = self
            .focus_order
            .iter()
            .copied()
            .filter(|id| {
                Some(*id) != self.focus
                    && self
                        .modal
                        .is_none_or(|modal| self.is_descendant_or_self(*id, modal))
            })
            .filter_map(|id| rect_of(id).map(|rect| (id, rect)))
            .collect();
        let target = match &self.focus_navigator {
            Some(navigator) => navigator.next(from, &candidates, direction, self.viewport),
            None => DirectionalNavigator.next(from, &candidates, direction, self.viewport),
        };
        // Only a real candidate can take focus.
        if let Some(id) = target.filter(|id| candidates.iter().any(|(c, _)| c == id)) {
            self.set_focus_internal(Some(id), frame);
        }
    }

    fn first_focusable_in(&self, root: NodeId) -> Option<NodeId> {
        self.focus_order
            .iter()
            .copied()
            .find(|id| self.is_descendant_or_self(*id, root))
    }

    pub(crate) fn is_descendant_or_self(&self, id: NodeId, ancestor: NodeId) -> bool {
        let mut current = Some(id);
        while let Some(node) = current.and_then(|id| self.nodes.get(&id)) {
            if node.id == ancestor {
                return true;
            }
            current = node.parent;
        }
        false
    }

    /// The pointer shape for what is at `pointer` after the last update:
    /// an I-beam over a text field (and while selecting its text), left-right
    /// arrows while a slider is dragged, otherwise the arrow.
    pub fn cursor_at(&self, pointer: Option<Vec2>) -> crate::CursorHint {
        if self.slider_drag.is_some() {
            return crate::CursorHint::ResizeHorizontal;
        }
        if self.text_drag.is_some() {
            return crate::CursorHint::Text;
        }
        match pointer
            .and_then(|p| self.interactive_at(p))
            .and_then(|id| self.nodes.get(&id))
            .map(|n| &n.widget)
        {
            Some(Widget::TextInput { .. } | Widget::TextArea { .. }) => crate::CursorHint::Text,
            Some(Widget::NumberInput { .. })
                if pointer.is_some_and(|pointer| self.over_number_text(pointer)) =>
            {
                crate::CursorHint::Text
            }
            _ => crate::CursorHint::Default,
        }
    }

    fn interactive_at(&self, pointer: Vec2) -> Option<NodeId> {
        let id = self.interactive_stack_at(pointer).next()?;
        // A node that asked for the pointer takes it from what is behind it,
        // but not from the button that it is a part of.
        let covered = (self.layout.iter().rev())
            .take_while(|entry| entry.id != id)
            .filter(|e| e.clip.contains(pointer) && e.rect.contains(pointer))
            .filter_map(|entry| self.nodes.get(&entry.id))
            .any(|n| {
                (n.pointer_events && !n.hover_pass_through && n.visible && n.enabled)
                    && !self.is_descendant_or_self(n.id, id)
            });
        (!covered).then_some(id)
    }

    /// Interactive nodes under `pointer`, topmost first.
    fn interactive_stack_at(&self, pointer: Vec2) -> impl Iterator<Item = NodeId> + '_ {
        self.layout
            .iter()
            .rev()
            .filter(move |entry| {
                entry.clip.contains(pointer)
                    && entry.rect.contains(pointer)
                    && self.nodes.get(&entry.id).is_some_and(|node| {
                        node.visible
                            && node.enabled
                            && node.widget.focusable()
                            && self
                                .modal
                                .is_none_or(|modal| self.is_descendant_or_self(node.id, modal))
                    })
            })
            .map(|entry| entry.id)
    }

    pub(crate) fn scrollable_at(&self, pointer: Vec2) -> Option<NodeId> {
        self.layout
            .iter()
            .rev()
            .find(|entry| {
                entry.rect.contains(pointer)
                    && self.nodes.get(&entry.id).is_some_and(|node| {
                        node.visible
                            && matches!(
                                &node.widget,
                                Widget::Panel {
                                    scrollable: true,
                                    ..
                                } | Widget::VirtualList { .. }
                                    | Widget::TextArea { .. }
                                    | Widget::List { .. }
                            )
                            && self
                                .modal
                                .is_none_or(|modal| self.is_descendant_or_self(node.id, modal))
                    })
            })
            .map(|entry| entry.id)
    }

    fn press(
        &mut self,
        id: NodeId,
        pointer: Vec2,
        shift: bool,
        measure: &dyn TextMeasure,
        frame: &mut UiFrame,
    ) {
        let widget = self.nodes.get(&id).map(|node| node.widget.clone());
        match widget {
            Some(Widget::Button {
                action: Some(action),
                ..
            }) => frame.events.push(UiEvent::Pressed(action)),
            Some(Widget::Checkbox {
                label,
                checked,
                action,
            }) => {
                let checked = !checked;
                if let Some(node) = self.nodes.get_mut(&id)
                    && let Widget::Checkbox { checked: value, .. } = &mut node.widget
                {
                    *value = checked;
                }
                frame.events.push(UiEvent::Changed {
                    id,
                    value: UiValue::Bool(checked),
                });
                if let Some(action) = action {
                    frame.events.push(UiEvent::Pressed(action));
                }
                let _ = label;
            }
            Some(Widget::Slider { .. }) => {
                self.slider_drag = Some(id);
                self.drag_slider(id, pointer, frame);
            }
            Some(Widget::Select { ref options, .. }) => {
                // A click opens the option list (the arrow keys still step
                // through the options without it).
                if !options.is_empty() {
                    self.select_open = Some(id);
                    self.active_tooltip = None;
                    frame.consumed = true;
                }
            }
            Some(Widget::Tabs {
                tabs,
                selected,
                action,
            }) => {
                if !tabs.is_empty()
                    && let Some(entry) = self.layout.iter().find(|entry| entry.id == id)
                {
                    let index = (((pointer.x - entry.rect.x) / entry.rect.width)
                        * tabs.len() as f32)
                        .floor() as usize;
                    let index = index.min(tabs.len() - 1);
                    if index != selected {
                        if let Widget::Tabs { selected, .. } =
                            &mut self.nodes.get_mut(&id).unwrap().widget
                        {
                            *selected = index;
                        }
                        frame.events.push(UiEvent::Changed {
                            id,
                            value: UiValue::UInt(index as u32),
                        });
                        if let Some(action) = action {
                            frame.events.push(UiEvent::Pressed(action));
                        }
                    }
                }
            }
            Some(Widget::List {
                items,
                selected,
                action,
                ..
            }) => {
                if let Some(index) = self.list_index_at(id, pointer) {
                    if let Some(node) = self.nodes.get_mut(&id)
                        && let Widget::List { selected, .. } = &mut node.widget
                    {
                        *selected = index.min(items.len().saturating_sub(1));
                    }
                    frame.events.push(UiEvent::Changed {
                        id,
                        value: UiValue::UInt(index as u32),
                    });
                    if let Some(action) = action {
                        frame.events.push(UiEvent::Pressed(action));
                    }
                } else {
                    let _ = selected;
                }
            }
            Some(Widget::TextInput { .. }) => {
                let position = self
                    .text_position_at(id, pointer, measure)
                    .unwrap_or_else(|| {
                        self.nodes
                            .get(&id)
                            .and_then(|node| match &node.widget {
                                Widget::TextInput { text, .. } => Some(text.chars().count()),
                                _ => None,
                            })
                            .unwrap_or(0)
                    });
                // The click counter already ran for this press.
                let double = self.last_click.is_some_and(|click| {
                    click.id == id && click.clicks >= 2 && click.time == self.time
                });
                let time = self.time;
                if let Some(node) = self.nodes.get_mut(&id)
                    && let Widget::TextInput {
                        text,
                        cursor,
                        anchor,
                        ..
                    } = &mut node.widget
                {
                    if double && !shift {
                        let (start, end) = crate::word_at(text, position);
                        *anchor = start;
                        *cursor = end;
                    } else {
                        *cursor = position;
                        if !shift {
                            *anchor = position;
                        }
                    }
                    node.caret_epoch = time;
                }
                self.text_drag = (!double || shift).then_some(id);
                self.ensure_text_visible(id, measure);
            }
            Some(Widget::NumberInput { .. }) => {
                self.press_number(id, pointer, shift, measure, frame)
            }
            Some(Widget::TextArea { .. }) => {
                let double = self.last_click.is_some_and(|click| {
                    click.id == id && click.clicks >= 2 && click.time == self.time
                });
                self.press_area(id, pointer, shift, double, measure);
            }
            Some(Widget::Section { open, .. }) => self.change_section(id, !open, frame),
            Some(Widget::Binding { action, .. }) => {
                let _ = self.begin_rebind(id);
                frame.events.push(UiEvent::RebindRequested { id, action });
                frame.capturing = true;
            }
            Some(Widget::VirtualList { selected, .. }) => {
                if let Some(row) = self.virtual_row_at(id, pointer)
                    && selected != Some(row)
                {
                    if let Some(node) = self.nodes.get_mut(&id)
                        && let Widget::VirtualList { selected, .. } = &mut node.widget
                    {
                        *selected = Some(row);
                    }
                    frame.events.push(UiEvent::Changed {
                        id,
                        value: UiValue::UInt(row as u32),
                    });
                }
            }
            _ => {}
        }
    }

    /// Performs a request from assistive technology through the paths
    /// keyboard and pointer input use (see [`crate::access`]).
    fn access_request(&mut self, request: &crate::AccessRequest, frame: &mut UiFrame) {
        use crate::AccessRequest as R;
        let id = request.target();
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        if !node.visible || !node.enabled {
            return;
        }
        let focusable = node.widget.focusable();
        let in_modal = self
            .modal
            .is_none_or(|modal| self.is_descendant_or_self(id, modal));
        if !in_modal {
            return;
        }
        if focusable {
            self.set_focus_internal(Some(id), frame);
        }
        match request {
            R::Focus(_) => {}
            R::Click(_) => self.activate(id, frame),
            R::Increment(_) => self.adjust_selection(id, 1, frame),
            R::Decrement(_) => self.adjust_selection(id, -1, frame),
            R::SetValue(_, value) => self.set_access_value(id, value, frame),
            R::SelectText(_, anchor, focus) => frame.events.push(UiEvent::TextSelected {
                id,
                anchor: *anchor,
                focus: *focus,
            }),
        }
    }

    fn set_access_value(&mut self, id: NodeId, value: &UiValue, frame: &mut UiFrame) {
        let time = self.time;
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        let (changed, action) = match (&mut node.widget, value) {
            (
                Widget::Slider {
                    value: v,
                    min,
                    max,
                    action,
                    ..
                },
                _,
            ) => {
                let Some(new) = value.as_f32().filter(|f| f.is_finite()) else {
                    return;
                };
                *v = new.clamp(*min, *max);
                (UiValue::Float(*v), *action)
            }
            (Widget::NumberInput { .. }, _) => {
                if let Some(new) = value.as_f64() {
                    let before = self.number(id);
                    if let Ok(now) = self.set_number(id, new)
                        && before != Some(now)
                    {
                        frame.events.push(UiEvent::Changed {
                            id,
                            value: UiValue::Number(now),
                        });
                    }
                }
                return;
            }
            (Widget::Section { .. }, UiValue::Bool(open)) => {
                self.change_section(id, *open, frame);
                return;
            }
            (
                Widget::Checkbox {
                    checked, action, ..
                },
                UiValue::Bool(b),
            ) => {
                *checked = *b;
                (UiValue::Bool(*b), *action)
            }
            (
                Widget::Select {
                    options: items,
                    selected,
                    action,
                    ..
                },
                UiValue::UInt(i),
            )
            | (
                Widget::Tabs {
                    tabs: items,
                    selected,
                    action,
                },
                UiValue::UInt(i),
            )
            | (
                Widget::List {
                    items,
                    selected,
                    action,
                    ..
                },
                UiValue::UInt(i),
            ) => {
                if *i as usize >= items.len() {
                    return;
                }
                *selected = *i as usize;
                (UiValue::UInt(*i), *action)
            }
            (Widget::VirtualList { rows, selected, .. }, UiValue::UInt(i)) => {
                let row = (*i as i64).min(*rows as i64 - 1);
                let target = match *selected {
                    Some(current) => crate::interact::VirtualMove::By(row - current as i64),
                    None if row == 0 => crate::interact::VirtualMove::First,
                    None => crate::interact::VirtualMove::By(row),
                };
                if selected.is_none() && row > 0 {
                    // From no selection, `By` starts at the first row.
                    *selected = Some(0);
                }
                self.move_virtual_selection(id, target, frame);
                return;
            }
            (
                Widget::TextInput {
                    text,
                    cursor,
                    anchor,
                    max_len,
                    ..
                }
                | Widget::TextArea {
                    text,
                    cursor,
                    anchor,
                    max_len,
                    ..
                },
                UiValue::Text(new),
            ) => {
                let new: String = new.chars().take(*max_len).collect();
                *text = new.clone();
                *cursor = text.chars().count();
                *anchor = *cursor;
                node.caret_epoch = time;
                node.edited = true;
                frame.events.push(UiEvent::TextChanged { id, text: new });
                return;
            }
            _ => return,
        };
        frame.events.push(UiEvent::Changed { id, value: changed });
        if let Some(action) = action {
            frame.events.push(UiEvent::Pressed(action));
        }
    }

    fn activate(&mut self, id: NodeId, frame: &mut UiFrame) {
        let widget = self.nodes.get(&id).map(|node| node.widget.clone());
        match widget {
            Some(Widget::Button {
                action: Some(action),
                ..
            }) => frame.events.push(UiEvent::Pressed(action)),
            Some(Widget::Checkbox {
                checked, action, ..
            }) => {
                let checked = !checked;
                if let Some(node) = self.nodes.get_mut(&id)
                    && let Widget::Checkbox { checked: value, .. } = &mut node.widget
                {
                    *value = checked;
                }
                frame.events.push(UiEvent::Changed {
                    id,
                    value: UiValue::Bool(checked),
                });
                if let Some(action) = action {
                    frame.events.push(UiEvent::Pressed(action));
                }
            }
            Some(Widget::Slider {
                value,
                min,
                max,
                step,
                action,
                ..
            }) => {
                let next = (value + step.max(0.01)).min(max);
                let value = if next == value { min } else { next };
                if let Some(node) = self.nodes.get_mut(&id)
                    && let Widget::Slider { value: current, .. } = &mut node.widget
                {
                    *current = value;
                }
                frame.events.push(UiEvent::Changed {
                    id,
                    value: UiValue::Float(value),
                });
                if let Some(action) = action {
                    frame.events.push(UiEvent::Pressed(action));
                }
            }
            Some(Widget::Select {
                selected,
                options,
                action,
                ..
            }) => {
                let selected = (selected + 1) % options.len().max(1);
                if let Some(node) = self.nodes.get_mut(&id)
                    && let Widget::Select {
                        selected: value, ..
                    } = &mut node.widget
                {
                    *value = selected;
                }
                frame.events.push(UiEvent::Changed {
                    id,
                    value: UiValue::UInt(selected as u32),
                });
                if let Some(action) = action {
                    frame.events.push(UiEvent::Pressed(action));
                }
            }
            Some(Widget::Tabs {
                selected,
                tabs,
                action,
            }) => {
                let selected = (selected + 1) % tabs.len().max(1);
                if let Some(node) = self.nodes.get_mut(&id)
                    && let Widget::Tabs {
                        selected: value, ..
                    } = &mut node.widget
                {
                    *value = selected;
                }
                frame.events.push(UiEvent::Changed {
                    id,
                    value: UiValue::UInt(selected as u32),
                });
                if let Some(action) = action {
                    frame.events.push(UiEvent::Pressed(action));
                }
            }
            Some(Widget::List {
                action: Some(action),
                ..
            }) => frame.events.push(UiEvent::Pressed(action)),
            Some(Widget::TextInput { text, action, .. }) => {
                self.set_edited(id, false);
                frame.events.push(UiEvent::Submitted { id, text });
                if let Some(action) = action {
                    frame.events.push(UiEvent::Pressed(action));
                }
            }
            Some(Widget::Section { open, .. }) => self.change_section(id, !open, frame),
            Some(Widget::Binding { action, .. }) => {
                let _ = self.begin_rebind(id);
                frame.events.push(UiEvent::RebindRequested { id, action });
                frame.capturing = true;
            }
            Some(Widget::Custom { .. }) => frame.events.push(UiEvent::Activated { id }),
            Some(Widget::VirtualList {
                action: Some(action),
                selected: Some(_),
                ..
            }) => frame.events.push(UiEvent::Pressed(action)),
            _ => {}
        }
    }

    fn adjust_selection(&mut self, id: NodeId, direction: i32, frame: &mut UiFrame) {
        match self.nodes.get(&id).map(|node| &node.widget) {
            Some(Widget::NumberInput { .. }) => return self.step_number(id, direction, frame),
            Some(Widget::Section { .. }) => return self.change_section(id, direction > 0, frame),
            _ => {}
        }
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        let key_step = node.slider.key_step;
        match &mut node.widget {
            Widget::Slider {
                value,
                min,
                max,
                step,
                action,
                ..
            } => {
                // Without steps, a key moves it a twentieth of the way.
                let step = if let Some(step) = key_step {
                    step
                } else if *step > 0.0 {
                    *step
                } else {
                    (*max - *min) / 20.0
                } * direction as f32;
                let next = (*value + step).clamp(*min, *max);
                *value = next;
                frame.events.push(UiEvent::Changed {
                    id,
                    value: UiValue::Float(next),
                });
                if let Some(action) = *action {
                    frame.events.push(UiEvent::Pressed(action));
                }
            }
            Widget::Select {
                selected,
                options,
                action,
                ..
            } => {
                if !options.is_empty() {
                    *selected =
                        (*selected as i32 + direction).rem_euclid(options.len() as i32) as usize;
                    let value = *selected;
                    frame.events.push(UiEvent::Changed {
                        id,
                        value: UiValue::UInt(value as u32),
                    });
                    if let Some(action) = *action {
                        frame.events.push(UiEvent::Pressed(action));
                    }
                }
            }
            Widget::Tabs {
                selected,
                tabs,
                action,
            } => {
                if !tabs.is_empty() {
                    *selected =
                        (*selected as i32 + direction).rem_euclid(tabs.len() as i32) as usize;
                    let value = *selected;
                    frame.events.push(UiEvent::Changed {
                        id,
                        value: UiValue::UInt(value as u32),
                    });
                    if let Some(action) = *action {
                        frame.events.push(UiEvent::Pressed(action));
                    }
                }
            }
            Widget::List {
                selected,
                items,
                action,
                ..
            } if !items.is_empty() => {
                *selected = (*selected as i32 + direction).rem_euclid(items.len() as i32) as usize;
                frame.events.push(UiEvent::Changed {
                    id,
                    value: UiValue::UInt(*selected as u32),
                });
                if let Some(action) = *action {
                    frame.events.push(UiEvent::Pressed(action));
                }
                let row = *selected;
                let _ = self.scroll_list_to(id, row);
            }
            _ => {}
        }
    }

    fn drag_slider(&mut self, id: NodeId, pointer: Vec2, frame: &mut UiFrame) {
        let Some(entry) = self.layout.iter().find(|entry| entry.id == id) else {
            return;
        };
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        let t = self.slider_fraction_at(node, entry.rect, pointer.x);
        let Some(node) = self.nodes.get_mut(&id) else {
            return;
        };
        if let Widget::Slider {
            value,
            min,
            max,
            step,
            action,
            ..
        } = &mut node.widget
        {
            let raw = *min + (*max - *min) * t;
            let next = if *step > 0.0 {
                (*min + ((raw - *min) / *step).round() * *step).clamp(*min, *max)
            } else {
                raw
            };
            if (*value - next).abs() > f32::EPSILON {
                *value = next;
                frame.events.push(UiEvent::Changed {
                    id,
                    value: UiValue::Float(next),
                });
                if let Some(action) = *action {
                    frame.events.push(UiEvent::Pressed(action));
                }
            }
        }
    }

    pub(crate) fn list_index_at(&self, id: NodeId, pointer: Vec2) -> Option<usize> {
        let entry = self.layout.iter().find(|entry| entry.id == id)?;
        let node = self.nodes.get(&id)?;
        let Widget::List { items, scroll, .. } = &node.widget else {
            return None;
        };
        let row = self.theme.row_height * self.scale;
        let index = ((pointer.y - entry.rect.y) / row).floor() as usize + *scroll;
        (index < items.len()).then_some(index)
    }

    fn text_position_at(
        &self,
        id: NodeId,
        pointer: Vec2,
        measure: &dyn TextMeasure,
    ) -> Option<usize> {
        let entry = self.layout.iter().find(|entry| entry.id == id)?;
        let node = self.nodes.get(&id)?;
        let Widget::TextInput { text, .. } = &node.widget else {
            return None;
        };
        let size = self.text_size(node, crate::TextStyle::Body) * self.scale;
        let padding = self.theme.padding * self.scale;
        let x = pointer.x - (entry.rect.x + padding) + node.text_scroll;
        if let Some(index) = measure.caret_index(text, crate::TextStyle::Body, size, x) {
            return Some(index);
        }
        let mut best = 0;
        let mut best_distance = f32::MAX;
        let mut width = 0.0;
        for (index, ch) in text.chars().enumerate() {
            let distance = (width - x).abs();
            if distance < best_distance {
                best_distance = distance;
                best = index;
            }
            width += measure
                .measure_style(&ch.to_string(), crate::TextStyle::Body, size)
                .x;
        }
        if (width - x).abs() < best_distance {
            best = text.chars().count();
        }
        Some(best)
    }

    fn ensure_text_visible(&mut self, id: NodeId, measure: &dyn TextMeasure) {
        let Some(entry) = self.layout.iter().find(|entry| entry.id == id) else {
            return;
        };
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        let Widget::TextInput { text, cursor, .. } = &node.widget else {
            return;
        };
        let size = self.text_size(node, crate::TextStyle::Body) * self.scale;
        let caret = measure
            .caret_x(text, crate::TextStyle::Body, size, *cursor)
            .unwrap_or_else(|| {
                let prefix = &text[..crate::line::byte_index(text, *cursor)];
                measure
                    .measure_style(prefix, crate::TextStyle::Body, size)
                    .x
            });
        let padding = self.theme.padding * self.scale;
        let inner = (entry.rect.width - padding * 2.0).max(1.0);
        let total = measure.measure_style(text, crate::TextStyle::Body, size).x;
        let scroll = crate::line::scroll_for_caret(node.text_scroll, caret, total, inner);
        if let Some(node) = self.nodes.get_mut(&id) {
            node.text_scroll = scroll;
        }
    }

    fn edit_text(
        &mut self,
        id: NodeId,
        input: &UiInput,
        measure: &dyn TextMeasure,
        frame: &mut UiFrame,
    ) {
        let Ui {
            nodes, clipboard, ..
        } = self;
        let Some(node) = nodes.get_mut(&id) else {
            return;
        };
        let filter = node.text_filter;
        let Widget::TextInput {
            text,
            cursor,
            anchor,
            max_len,
            password,
            ..
        } = &mut node.widget
        else {
            return;
        };
        let before = (*cursor, *anchor);
        let changed = crate::line::edit_line(
            text,
            cursor,
            anchor,
            *max_len,
            filter,
            &crate::line::LineRules::DEFAULT,
            input,
            measure,
            Some((clipboard.as_mut(), *password)),
        );
        if changed || before != (*cursor, *anchor) {
            node.caret_epoch = self.time;
        }
        if changed {
            let value = text.clone();
            node.edited = true;
            frame.events.push(UiEvent::TextChanged { id, text: value });
        }
    }
}

struct LayoutPass<'a> {
    ui: &'a Ui,
    measure: &'a dyn TextMeasure,
    scale: f32,
    entries: Vec<LayoutEntry>,
    content_sizes: BTreeMap<NodeId, Vec2>,
    /// Pixel-grid scale, when the integer layout mode is on.
    grid: Option<f32>,
    origin: Vec2,
}

impl LayoutPass<'_> {
    /// Roots keep their historical top-left placement unless they set an
    /// anchor, margin or offset, all of which are now honoured.
    fn place_root(&self, id: NodeId, area: Rect) -> Rect {
        let node = &self.ui.nodes[&id];
        let margin = node.item.margin.scaled(self.scale);
        let inner = Rect::new(
            area.x + margin.left,
            area.y + margin.top,
            (area.width - margin.left - margin.right).max(0.0),
            (area.height - margin.top - margin.bottom).max(0.0),
        );
        let intrinsic = self.intrinsic(id, inner.width, inner.height);
        let width = resolve(node.item.width, inner.width, intrinsic.x, self.scale);
        let height = resolve(node.item.height, inner.height, intrinsic.y, self.scale);
        let anchor = node.item.anchor.unwrap_or(Anchor::TopLeft);
        anchored_rect(anchor, inner, width, height).translated(node.item.offset * self.scale)
    }

    fn layout_node(&mut self, id: NodeId, rect: Rect, clip: Rect, parent: Rect) {
        let Some(node) = self.ui.nodes.get(&id) else {
            return;
        };
        if !node.visible {
            return;
        }
        let own_clip = clip.intersection(rect);
        // On a pixel grid everything below works with the rectangle as drawn,
        // children included: a panel's content keeps its place in the panel
        // wherever the panel's own position is rounded to.
        let (rect, clip, own_clip) = match self.grid {
            Some(grid) => {
                let snap = |rect| crate::interact::snap_rect(rect, self.origin, grid);
                (snap(rect), snap(clip), snap(own_clip))
            }
            None => (rect, clip, own_clip),
        };
        let paint_clip = if node.paint_overflow { clip } else { own_clip };
        self.entries.push(LayoutEntry {
            id,
            rect,
            clip: own_clip,
            paint_clip,
            parent_clip: clip,
            layer: node.layer,
        });
        if let Widget::VirtualList {
            rows, row_height, ..
        } = &node.widget
        {
            self.content_sizes.insert(
                id,
                Vec2::new(rect.width, *rows as f32 * row_height * self.scale),
            );
        }
        let content_clip = if crate::paint_scope::clips_children(&node.widget) {
            own_clip
        } else {
            clip
        };
        let Widget::Panel {
            layout,
            padding,
            scrollable,
            ..
        } = &node.widget
        else {
            return;
        };
        let inner = rect.inset(padding.scaled(self.scale));
        let offset = if *scrollable {
            Vec2::new(-node.scroll.x, -node.scroll.y)
        } else {
            Vec2::ZERO
        };
        // Children are placed scrolled; measure their extent in the same
        // coordinates, then add the scroll back so the content size (and so
        // the scroll range) does not depend on the current scroll.
        let mut content = Vec2::new(f32::NEG_INFINITY, f32::NEG_INFINITY);
        match layout {
            PanelLayout::Stack { direction, gap } => {
                self.layout_stack(
                    &node.children,
                    inner,
                    content_clip,
                    *direction,
                    *gap * self.scale,
                    offset,
                    &mut content,
                );
            }
            PanelLayout::Grid { columns, gap } => {
                self.layout_grid(
                    &node.children,
                    inner,
                    content_clip,
                    *columns,
                    *gap * self.scale,
                    offset,
                    &mut content,
                );
            }
            PanelLayout::AutoGrid { min_width, gap } => {
                let gap = *gap * self.scale;
                self.layout_grid(
                    &node.children,
                    inner,
                    content_clip,
                    fitting_columns(inner.width, *min_width * self.scale, gap),
                    gap,
                    offset,
                    &mut content,
                );
            }
            PanelLayout::Absolute => {
                for child in &node.children {
                    self.layout_absolute(*child, inner, content_clip, offset, &mut content);
                }
            }
        }
        let content = Vec2::new(
            (content.x - offset.x).max(inner.width),
            (content.y - offset.y).max(inner.height),
        );
        self.content_sizes.insert(id, content);
        let _ = parent;
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_stack(
        &mut self,
        children: &[NodeId],
        area: Rect,
        clip: Rect,
        direction: StackDirection,
        gap: f32,
        offset: Vec2,
        content: &mut Vec2,
    ) {
        let visible: Vec<NodeId> = children
            .iter()
            .copied()
            .filter(|id| self.ui.nodes.get(id).is_some_and(|node| node.visible))
            .collect();
        if visible.is_empty() {
            return;
        }
        let vertical = direction == StackDirection::Vertical;
        let available_main = if vertical { area.height } else { area.width };
        let available_cross = if vertical { area.width } else { area.height };
        let mut sizes = Vec::with_capacity(visible.len());
        let mut main_total = 0.0;
        let mut fill_count = 0;
        for id in &visible {
            let node = &self.ui.nodes[id];
            let margin = node.item.margin.scaled(self.scale);
            let cross_available = available_cross
                - (if vertical {
                    margin.left + margin.right
                } else {
                    margin.top + margin.bottom
                });
            let intrinsic = if vertical {
                self.intrinsic(*id, cross_available, available_main)
            } else {
                self.intrinsic(*id, available_main, cross_available)
            };
            let length = if vertical {
                node.item.height
            } else {
                node.item.width
            };
            let resolved = match length {
                Length::Fill => {
                    fill_count += 1;
                    0.0
                }
                _ => resolve(
                    length,
                    available_main,
                    if vertical { intrinsic.y } else { intrinsic.x },
                    self.scale,
                ),
            };
            main_total += resolved
                + if vertical {
                    margin.top + margin.bottom
                } else {
                    margin.left + margin.right
                };
            sizes.push((*id, intrinsic, resolved, margin));
        }
        let remaining =
            (available_main - main_total - gap * (visible.len().saturating_sub(1)) as f32).max(0.0);
        let fill_size = if fill_count > 0 {
            remaining / fill_count as f32
        } else {
            0.0
        };
        let mut cursor =
            if vertical { area.y } else { area.x } + if vertical { offset.y } else { offset.x };
        for (id, intrinsic, resolved, margin) in sizes {
            let main = if resolved == 0.0 && fill_count > 0 {
                fill_size.max(0.0)
            } else {
                resolved
            };
            let node = &self.ui.nodes[&id];
            let cross = if vertical {
                resolve(
                    node.item.width,
                    available_cross - margin.left - margin.right,
                    intrinsic.x,
                    self.scale,
                )
            } else {
                resolve(
                    node.item.height,
                    available_cross - margin.top - margin.bottom,
                    intrinsic.y,
                    self.scale,
                )
            };
            let cross_area = if vertical { area.width } else { area.height };
            let cross_offset = if vertical { margin.left } else { margin.top };
            let cross_size = if cross == 0.0 {
                (cross_area
                    - cross_offset
                    - if vertical {
                        margin.right
                    } else {
                        margin.bottom
                    })
                .max(0.0)
            } else {
                cross
            };
            let start = if vertical {
                area.x + cross_offset
            } else {
                area.y + cross_offset
            };
            let align = node.item.align;
            let cross_position = match align {
                Align::Start | Align::Stretch => start,
                Align::Center => start + (cross_area - cross_offset - cross_size) * 0.5,
                Align::End if vertical => area.x + area.width - cross_size - margin.right,
                Align::End => area.y + area.height - cross_size - margin.bottom,
            };
            let rect = if vertical {
                Rect::new(
                    cross_position + node.item.offset.x * self.scale,
                    cursor + margin.top,
                    cross_size + offset.x * 0.0,
                    main,
                )
            } else {
                Rect::new(
                    cursor + margin.left,
                    cross_position + node.item.offset.y * self.scale,
                    main,
                    cross_size,
                )
            };
            let rect = rect.translated(if vertical {
                Vec2::new(offset.x, 0.0)
            } else {
                Vec2::new(0.0, offset.y)
            });
            self.layout_node(id, rect, clip, area);
            cursor += main
                + gap
                + if vertical {
                    margin.top + margin.bottom
                } else {
                    margin.left + margin.right
                };
            if vertical {
                content.y = content.y.max(cursor - area.y);
            } else {
                content.x = content.x.max(cursor - area.x);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_grid(
        &mut self,
        children: &[NodeId],
        area: Rect,
        clip: Rect,
        columns: u32,
        gap: f32,
        offset: Vec2,
        content: &mut Vec2,
    ) {
        let columns = columns.max(1) as usize;
        let gap_total = gap * (columns.saturating_sub(1)) as f32;
        let cell = ((area.width - gap_total) / columns as f32).max(0.0);
        let mut row = 0usize;
        let mut y = area.y + offset.y;
        while row * columns < children.len() {
            let mut row_height = 0.0f32;
            for column in 0..columns {
                if let Some(id) = children.get(row * columns + column)
                    && let Some(node) = self.ui.nodes.get(id)
                    && node.visible
                {
                    let intrinsic = self.intrinsic(*id, cell, area.height);
                    let height = resolve(node.item.height, area.height, intrinsic.y, self.scale);
                    row_height = row_height.max(
                        height
                            + node.item.margin.scaled(self.scale).top
                            + node.item.margin.scaled(self.scale).bottom,
                    );
                }
            }
            row_height = row_height.max(self.ui.theme.row_height * self.scale);
            for column in 0..columns {
                let Some(id) = children.get(row * columns + column).copied() else {
                    break;
                };
                let node = &self.ui.nodes[&id];
                if !node.visible {
                    continue;
                }
                let margin = node.item.margin.scaled(self.scale);
                let intrinsic = self.intrinsic(id, cell, row_height);
                let width = resolve(node.item.width, cell, intrinsic.x, self.scale);
                let height = resolve(node.item.height, row_height, intrinsic.y, self.scale);
                let rect = Rect::new(
                    area.x + offset.x + column as f32 * (cell + gap) + margin.left,
                    y + margin.top,
                    width.max(0.0),
                    height.max(0.0),
                );
                self.layout_node(id, rect, clip, area);
            }
            y += row_height + gap;
            content.y = content.y.max(y - area.y);
            row += 1;
        }
    }

    fn layout_absolute(
        &mut self,
        id: NodeId,
        area: Rect,
        clip: Rect,
        offset: Vec2,
        content: &mut Vec2,
    ) {
        let Some(node) = self.ui.nodes.get(&id) else {
            return;
        };
        if !node.visible {
            return;
        }
        let margin = node.item.margin.scaled(self.scale);
        if let Some(anchor) = node.item.anchor {
            let inner = Rect::new(
                area.x + margin.left,
                area.y + margin.top,
                (area.width - margin.left - margin.right).max(0.0),
                (area.height - margin.top - margin.bottom).max(0.0),
            );
            let intrinsic = self.intrinsic(id, inner.width, inner.height);
            let width = resolve(node.item.width, inner.width, intrinsic.x, self.scale);
            let height = resolve(node.item.height, inner.height, intrinsic.y, self.scale);
            let rect = anchored_rect(anchor, inner, width, height)
                .translated(offset + node.item.offset * self.scale);
            content.x = content.x.max(rect.right() - area.x);
            content.y = content.y.max(rect.bottom() - area.y);
            self.layout_node(id, rect, clip, area);
            return;
        }
        let intrinsic = self.intrinsic(id, area.width, area.height);
        let width = resolve(node.item.width, area.width, intrinsic.x, self.scale);
        let height = resolve(node.item.height, area.height, intrinsic.y, self.scale);
        let x = match node.item.align {
            Align::Center => area.x + (area.width - width).max(0.0) * 0.5,
            Align::End => area.x + area.width - width - margin.right,
            Align::Start | Align::Stretch => area.x + margin.left,
        };
        let y = match node.item.align {
            Align::Center => area.y + (area.height - height).max(0.0) * 0.5,
            Align::End => area.y + area.height - height - margin.bottom,
            Align::Start | Align::Stretch => area.y + margin.top,
        };
        let rect = Rect::new(
            x + offset.x + node.item.offset.x * self.scale,
            y + offset.y + node.item.offset.y * self.scale,
            width,
            height,
        );
        content.x = content.x.max(rect.right() - area.x);
        content.y = content.y.max(rect.bottom() - area.y);
        self.layout_node(id, rect, clip, area);
    }

    /// A node's natural size for its parent's auto layout: its content
    /// size, with fixed lengths taking precedence, so an empty panel,
    /// spacer, image holder or button with a fixed `LayoutItem` size
    /// measures as that size.
    fn intrinsic(&self, id: NodeId, available_width: f32, available_height: f32) -> Vec2 {
        let Some(node) = self.ui.nodes.get(&id) else {
            return Vec2::ZERO;
        };
        let (width, height) = (node.item.width, node.item.height);
        match (width, height) {
            (Length::Fixed(w), Length::Fixed(h)) => Vec2::new(w * self.scale, h * self.scale),
            _ => {
                let mut size = self.content_intrinsic(id, available_width, available_height);
                if let Length::Fixed(w) = width {
                    size.x = w * self.scale;
                }
                if let Length::Fixed(h) = height {
                    size.y = h * self.scale;
                }
                size
            }
        }
    }

    fn content_intrinsic(&self, id: NodeId, available_width: f32, available_height: f32) -> Vec2 {
        let Some(node) = self.ui.nodes.get(&id) else {
            return Vec2::ZERO;
        };
        if let Some(size) = node.needs {
            return size * self.scale;
        }
        let font = self.ui.text_size(node, crate::TextStyle::Body) * self.scale;
        match &node.widget {
            Widget::Panel {
                layout, padding, ..
            } => {
                // Children measure against the panel's own box when it has a
                // definite size, so a wrapped label in a fixed-width card wraps
                // at the card's width instead of the screen's.
                let own_width = definite(node.item.width, available_width, self.scale);
                let own_height = definite(node.item.height, available_height, self.scale);
                let inner = Vec2::new(
                    (own_width
                        - padding.scaled(self.scale).left
                        - padding.scaled(self.scale).right)
                        .max(0.0),
                    (own_height
                        - padding.scaled(self.scale).top
                        - padding.scaled(self.scale).bottom)
                        .max(0.0),
                );
                let mut size = Vec2::ZERO;
                match layout {
                    PanelLayout::Stack { direction, gap } => {
                        let vertical = *direction == StackDirection::Vertical;
                        for child in &node.children {
                            if let Some(child_node) = self.ui.nodes.get(child)
                                && child_node.visible
                            {
                                let child_size = self.intrinsic(*child, inner.x, inner.y);
                                if vertical {
                                    size.x = size.x.max(child_size.x);
                                    size.y += child_size.y;
                                } else {
                                    size.y = size.y.max(child_size.y);
                                    size.x += child_size.x;
                                }
                            }
                        }
                        if vertical {
                            size.y +=
                                gap * self.scale * node.children.len().saturating_sub(1) as f32;
                        } else {
                            size.x +=
                                gap * self.scale * node.children.len().saturating_sub(1) as f32;
                        }
                    }
                    PanelLayout::Grid { gap, .. } | PanelLayout::AutoGrid { gap, .. } => {
                        let columns = match layout {
                            PanelLayout::Grid { columns, .. } => *columns,
                            PanelLayout::AutoGrid { min_width, .. } => {
                                fitting_columns(inner.x, min_width * self.scale, gap * self.scale)
                            }
                            _ => 1,
                        }
                        .max(1) as usize;
                        let mut row_heights: Vec<f32> = Vec::new();
                        for (index, child) in node.children.iter().enumerate() {
                            if let Some(child_node) = self.ui.nodes.get(child)
                                && child_node.visible
                            {
                                let child_size =
                                    self.intrinsic(*child, inner.x / columns as f32, inner.y);
                                let row = index / columns;
                                if row_heights.len() <= row {
                                    row_heights.push(0.0);
                                }
                                row_heights[row] = row_heights[row].max(child_size.y);
                                size.x = size.x.max(
                                    child_size.x * columns as f32
                                        + gap * self.scale * (columns as f32 - 1.0),
                                );
                            }
                        }
                        size.y = row_heights.iter().sum::<f32>()
                            + gap * self.scale * row_heights.len().saturating_sub(1) as f32;
                    }
                    PanelLayout::Absolute => {
                        for child in &node.children {
                            if let Some(child_node) = self.ui.nodes.get(child)
                                && child_node.visible
                            {
                                let child_size = self.intrinsic(*child, inner.x, inner.y);
                                size.x = size.x.max(child_size.x);
                                size.y = size.y.max(child_size.y);
                            }
                        }
                    }
                }
                size.x += padding.scaled(self.scale).left + padding.scaled(self.scale).right;
                size.y += padding.scaled(self.scale).top + padding.scaled(self.scale).bottom;
                size
            }
            Widget::Label {
                text,
                style,
                wrap,
                max_width,
            } => {
                let size = self.ui.text_size(node, *style) * self.scale;
                let text = self.ui.resolve_text(text);
                let icon = self.ui.icon_room(node, text);
                let text_size = match wrap {
                    LabelWrap::None => self.measure.measure_style(text, *style, size),
                    LabelWrap::Word => {
                        let limit = label_wrap_limit(
                            node.item.width,
                            *max_width,
                            available_width,
                            self.scale,
                        ) - icon.x;
                        self.measure.measure_wrapped(text, *style, size, limit)
                    }
                    LabelWrap::Shorten { lines } => {
                        let limit = label_wrap_limit(
                            node.item.width,
                            *max_width,
                            available_width,
                            self.scale,
                        ) - icon.x;
                        let shown =
                            crate::shorten_lines(self.measure, text, *style, size, limit, *lines);
                        shown.iter().fold(Vec2::ZERO, |sum, line| {
                            let line = self.measure.measure_style(line, *style, size);
                            Vec2::new(sum.x.max(line.x), sum.y + line.y)
                        })
                    }
                };
                Vec2::new(text_size.x + icon.x, text_size.y.max(icon.y))
            }
            Widget::RichText {
                wrap, max_width, ..
            } => {
                let limit = match wrap {
                    LabelWrap::None => f32::INFINITY,
                    LabelWrap::Word | LabelWrap::Shorten { .. } => {
                        label_wrap_limit(node.item.width, *max_width, available_width, self.scale)
                    }
                };
                self.ui
                    .rich_layout(node, self.measure, limit, self.scale)
                    .size
            }
            Widget::Button { text, .. } => {
                let text = self.ui.resolve_text(text);
                let text_size = self
                    .measure
                    .measure_style(text, crate::TextStyle::Body, font);
                let icon = self.ui.icon_room(node, text);
                // A button with only an icon is square.
                let sides = if text.is_empty() && node.icon.is_some() {
                    font
                } else {
                    font * 2.0
                };
                Vec2::new(
                    text_size.x + icon.x + sides,
                    (text_size.y.max(icon.y) + font).max(self.ui.theme.row_height * self.scale),
                )
            }
            Widget::Slider { label, .. } => {
                let text_size = self.measure.measure_style(
                    self.ui.resolve_text(label),
                    crate::TextStyle::Body,
                    font,
                );
                Vec2::new(
                    text_size.x.max(220.0 * self.scale),
                    self.ui.theme.row_height * self.scale,
                )
            }
            Widget::Checkbox { label, .. } => {
                let text_size = self.measure.measure_style(
                    self.ui.resolve_text(label),
                    crate::TextStyle::Body,
                    font,
                );
                Vec2::new(
                    text_size.x + font * 1.8,
                    self.ui.theme.row_height * self.scale,
                )
            }
            Widget::Select {
                label,
                options,
                selected,
                ..
            } => {
                let text_size = self.measure.measure_style(
                    self.ui.resolve_text(label),
                    crate::TextStyle::Body,
                    font,
                );
                let option = options
                    .get(*selected)
                    .map(|text| {
                        self.measure
                            .measure_style(self.ui.resolve_text(text), crate::TextStyle::Body, font)
                            .x
                    })
                    .unwrap_or(0.0);
                Vec2::new(
                    text_size.x.max(180.0 * self.scale) + option,
                    self.ui.theme.row_height * self.scale,
                )
            }
            Widget::Tabs { tabs, .. } => {
                let width = tabs
                    .iter()
                    .map(|text| {
                        self.measure
                            .measure_style(self.ui.resolve_text(text), crate::TextStyle::Body, font)
                            .x
                            + font
                    })
                    .sum::<f32>();
                Vec2::new(width, self.ui.theme.row_height * self.scale)
            }
            Widget::TextInput {
                text, placeholder, ..
            } => {
                let value = if text.is_empty() {
                    self.ui.resolve_text(placeholder)
                } else {
                    text.as_str()
                };
                Vec2::new(
                    self.measure
                        .measure_style(value, crate::TextStyle::Body, font)
                        .x
                        .max(200.0 * self.scale),
                    self.ui.theme.row_height * self.scale,
                )
            }
            Widget::TextArea { rows, .. } => Vec2::new(
                200.0 * self.scale,
                self.ui.area_height(node, *rows, self.measure),
            ),
            Widget::NumberInput { label, .. } => {
                let label = self.ui.resolve_text(label);
                let row = self.ui.theme.row_height * self.scale;
                let mut width = 96.0 * self.scale + row * 2.0;
                if !label.is_empty() {
                    let text = self
                        .measure
                        .measure_style(label, crate::TextStyle::Body, font);
                    // The box takes at most 60% of a labelled row.
                    width = (text.x + self.ui.theme.padding * 3.0 * self.scale + width)
                        .max(width / 0.6);
                }
                Vec2::new(width, row)
            }
            Widget::Section { title, .. } => {
                let text = self.measure.measure_style(
                    self.ui.resolve_text(title),
                    crate::TextStyle::Body,
                    font,
                );
                Vec2::new(
                    text.x + font * 2.0,
                    (text.y + self.ui.theme.padding * self.scale)
                        .max(self.ui.theme.row_height * self.scale),
                )
            }
            Widget::Progress { label, .. } => Vec2::new(
                self.measure
                    .measure_style(self.ui.resolve_text(label), crate::TextStyle::Small, font)
                    .x
                    .max(200.0 * self.scale),
                self.ui.theme.row_height * self.scale,
            ),
            Widget::Image { size, .. } => *size * self.scale,
            Widget::List { items, .. } => Vec2::new(
                widest(items.iter().map(|text| self.ui.resolve_text(text)))
                    .into_iter()
                    .map(|text| {
                        self.measure
                            .measure_style(text, crate::TextStyle::Body, font)
                            .x
                    })
                    .fold(180.0 * self.scale, f32::max),
                self.ui.theme.row_height * self.scale * items.len().max(1) as f32,
            ),
            Widget::Binding { label, value, .. } => {
                let width = self
                    .measure
                    .measure_style(self.ui.resolve_text(label), crate::TextStyle::Body, font)
                    .x
                    + self
                        .measure
                        .measure_style(value, crate::TextStyle::Body, font)
                        .x;
                Vec2::new(width + font * 2.0, self.ui.theme.row_height * self.scale)
            }
            Widget::Spacer => Vec2::ZERO,
            Widget::Custom { size, .. } => *size * self.scale,
            Widget::VirtualList {
                rows, row_height, ..
            } => Vec2::new(
                180.0 * self.scale,
                row_height * self.scale * (*rows).clamp(1, 8) as f32,
            ),
        }
    }
}

/// Physical wrap width for a word-wrapped label: the narrowest of the
/// available width, a fixed or percent item width and `max_width`.
pub(crate) fn label_wrap_limit(
    width: Length,
    max_width: Option<f32>,
    available: f32,
    scale: f32,
) -> f32 {
    let mut limit = if available.is_finite() && available > 0.0 {
        available
    } else {
        f32::INFINITY
    };
    match width {
        Length::Fixed(value) => limit = limit.min(value * scale),
        Length::Percent(value) if available.is_finite() => {
            limit = limit.min(available * value.clamp(0.0, 1.0));
        }
        _ => {}
    }
    if let Some(max) = max_width.filter(|max| max.is_finite() && *max > 0.0) {
        limit = limit.min(max * scale);
    }
    limit
}

/// The text a [`Widget::TextInput`] or [`Widget::TextArea`] holds, with its
/// cursor and anchor.
fn typed_text(widget: &Widget) -> Option<(&String, usize, usize)> {
    match widget {
        Widget::TextInput {
            text,
            cursor,
            anchor,
            ..
        }
        | Widget::TextArea {
            text,
            cursor,
            anchor,
            ..
        } => Some((text, *cursor, *anchor)),
        _ => None,
    }
}

fn typed_text_mut(widget: &mut Widget) -> Option<(&mut String, &mut usize, &mut usize)> {
    match widget {
        Widget::TextInput {
            text,
            cursor,
            anchor,
            ..
        }
        | Widget::TextArea {
            text,
            cursor,
            anchor,
            ..
        } => Some((text, cursor, anchor)),
        _ => None,
    }
}

/// How many columns of at least `min_width` fit in `width`.
fn fitting_columns(width: f32, min_width: f32, gap: f32) -> u32 {
    if !width.is_finite() || min_width + gap <= 0.0 {
        return 1;
    }
    // A little slack, so rounding never drops a column that fits exactly.
    (((width + gap + 0.01) / (min_width + gap)).floor() as u32).max(1)
}

/// The rows of a list worth measuring for its width: all of a short one, and
/// the longest of a long one, which would take longer to measure than to show.
fn widest<'a>(rows: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    const MEASURED: usize = 48;
    let mut rows: Vec<&str> = rows.collect();
    if rows.len() > MEASURED {
        rows.select_nth_unstable_by_key(MEASURED, |r| std::cmp::Reverse(r.len()));
        rows.truncate(MEASURED);
    }
    rows
}

/// The size a fixed or percent length resolves to before content is known;
/// auto and fill lengths keep the available size.
fn definite(length: Length, available: f32, scale: f32) -> f32 {
    match length {
        Length::Fixed(value) => value * scale,
        Length::Percent(value) if available.is_finite() => available * value.clamp(0.0, 1.0),
        _ => available,
    }
}

fn anchored_rect(anchor: Anchor, area: Rect, width: f32, height: f32) -> Rect {
    let (fx, fy) = anchor.factors();
    let (x, width) = match fx {
        Some(f) => (area.x + (area.width - width) * f, width),
        None => (area.x, area.width),
    };
    let (y, height) = match fy {
        Some(f) => (area.y + (area.height - height) * f, height),
        None => (area.y, area.height),
    };
    Rect::new(x, y, width.max(0.0), height.max(0.0))
}

fn resolve(length: Length, available: f32, intrinsic: f32, scale: f32) -> f32 {
    match length {
        Length::Auto => intrinsic,
        Length::Fixed(value) => value * scale,
        Length::Percent(value) => available * value.clamp(0.0, 1.0),
        Length::Fill => available,
    }
}

/// An arrow direction on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusDirection {
    Up,
    Down,
    Left,
    Right,
}

/// How good `to` is as the next focus from `from` going `direction`
/// (smaller is better), or `None` when it does not lie that way. The key is
/// (does not overlap across the direction, edge gap along it, centre offset
/// across it).
fn direction_score(from: Rect, to: Rect, direction: FocusDirection) -> Option<(bool, f32, f32)> {
    // Along the direction: the edge `to` enters by and the edge `from`
    // leaves by, as distances that grow in the arrow's direction.
    let (gap, from_mid, to_mid, across_overlap, offset) = match direction {
        FocusDirection::Down | FocusDirection::Up => {
            let gap = if direction == FocusDirection::Down {
                to.y - from.bottom()
            } else {
                from.y - to.bottom()
            };
            let overlap = to.x < from.right() && to.right() > from.x;
            (
                gap,
                from.center().y,
                to.center().y,
                overlap,
                (to.center().x - from.center().x).abs(),
            )
        }
        FocusDirection::Left | FocusDirection::Right => {
            let gap = if direction == FocusDirection::Right {
                to.x - from.right()
            } else {
                from.x - to.right()
            };
            let overlap = to.y < from.bottom() && to.bottom() > from.y;
            (
                gap,
                from.center().x,
                to.center().x,
                overlap,
                (to.center().y - from.center().y).abs(),
            )
        }
    };
    let ahead = match direction {
        FocusDirection::Down | FocusDirection::Right => to_mid > from_mid,
        FocusDirection::Up | FocusDirection::Left => to_mid < from_mid,
    };
    // Widgets may overlap a little (borders); a centre behind the start or
    // an edge well behind it is not "that way".
    if !ahead || gap < -0.5 * (to_mid - from_mid).abs() {
        return None;
    }
    Some((!across_overlap, gap.max(0.0), offset))
}

/// Whole rows of `row` height that fit in `height` (at least one).
pub(crate) fn list_visible_rows(height: f32, row: f32) -> usize {
    if row <= 0.0 || !height.is_finite() {
        return 1;
    }
    ((height + 0.5) / row).floor().max(1.0) as usize
}
