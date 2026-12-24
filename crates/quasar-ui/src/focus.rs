//! Which node has the keyboard, and where it goes from there: by tree order,
//! by direction, or by a rule of the game ([`FocusNavigator`]).
use crate::math::Rect;
use crate::widget::*;
use crate::{Ui, UiError, UiResult};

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
/// [`Ui::clear`]) or a layout found it hidden or disabled, or where a game
/// says it was ([`Ui::set_focus_anchor`]).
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

impl Ui {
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

    pub(crate) fn directional_focus(&self) -> bool {
        self.focus_navigation == FocusNavigation::Directional || self.focus_navigator.is_some()
    }

    pub fn focus_order(&self) -> &[NodeId] {
        &self.focus_order
    }

    pub fn focused(&self) -> Option<NodeId> {
        self.focus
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
            Some(id) => Some(self.anchor_for(id, &self.layout, &self.focus_order)),
            None => self.focus_anchor.clone(),
        }
    }

    /// The anchor of node `id` in a layout and its focus order.
    pub(crate) fn anchor_for(
        &self,
        id: NodeId,
        layout: &[LayoutEntry],
        order: &[NodeId],
    ) -> FocusAnchor {
        FocusAnchor {
            rect: layout
                .iter()
                .find(|entry| entry.id == id)
                .map_or(Rect::ZERO, |entry| entry.rect),
            key: self.keys.get(&id).cloned(),
            order: order.iter().position(|o| *o == id),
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

    /// Focuses `id` (if visible, enabled and focusable) or nothing. Clears
    /// the [`FocusAnchor`] either way.
    pub fn focus(&mut self, id: Option<NodeId>) {
        self.focus_initialized = true;
        self.focus_anchor = None;
        self.focus = id.filter(|id| {
            self.nodes
                .get(id)
                .is_some_and(|node| node.visible && node.enabled && self.takes_focus(node))
        });
    }

    pub(crate) fn set_focus_internal(&mut self, id: Option<NodeId>, frame: &mut UiFrame) {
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
    pub(crate) fn move_focus(&mut self, direction: i32, tab: bool, frame: &mut UiFrame) {
        let order: Vec<NodeId> = self
            .focus_order
            .iter()
            .copied()
            .filter(|id| self.modal_allows(*id) && self.is_focus_stop(*id))
            .collect();
        if order.is_empty() {
            // Nowhere to put down what is carried: it stays where it is.
            if self.drag.is_none() {
                self.set_focus_internal(None, frame);
            }
            return;
        }
        let index = self
            .focus
            .and_then(|focus| order.iter().position(|id| *id == focus));
        // Not in this order, or anchored: the place of the node, or of the
        // removed one, in the full order, mapped into this one.
        let anchor = self.focus_anchor.as_ref().and_then(|a| a.order);
        let place = match self.focus {
            Some(focus) => self.focus_order.iter().position(|id| *id == focus),
            None => anchor,
        };
        let anchored = match (index, place) {
            (None, Some(at)) => Some(
                order
                    .iter()
                    .position(|id| {
                        self.focus_order
                            .iter()
                            .position(|o| o == id)
                            .is_some_and(|p| p >= at)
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
            self.focused_directly(order[next], true);
        }
    }

    /// Moves focus in `direction` with the game's [`FocusNavigator`], or
    /// the built-in [`DirectionalNavigator`]: first among the widgets that
    /// overlap the focused rectangle across the direction (nearest edge
    /// first, then the smallest centre offset), otherwise the nearest by edge
    /// distance. With nothing focused it starts from the screen edge opposite
    /// the arrow. Focus stays put when nothing lies that way.
    pub(crate) fn move_focus_directional(
        &mut self,
        direction: FocusDirection,
        frame: &mut UiFrame,
    ) {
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
                Some(*id) != self.focus && self.modal_allows(*id) && self.is_focus_stop(*id)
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

    /// The first node in `root` that Tab gets to, `root` itself included, as
    /// of the last layout.
    pub fn first_focusable_in(&self, root: NodeId) -> Option<NodeId> {
        self.focus_order
            .iter()
            .copied()
            .find(|id| self.is_descendant_or_self(*id, root) && self.is_focus_stop(*id))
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
