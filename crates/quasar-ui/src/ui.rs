//! The tree of nodes and what one update does with the input.
use crate::focus::{FocusAnchor, FocusDirection, FocusNavigation, FocusNavigator};
use crate::math::{Edges, Rect, Vec2};
use crate::pointer::{
    ActiveTooltip, Clipboard, DoubleClick, DragPayload, DragState, DropTarget, MemoryClipboard,
    Tooltip,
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
    /// How much a panel holds, its padding included, in physical units: at
    /// least the panel's own size.
    pub content_size: Vec2,
    /// Horizontal text offset for a text field, maintained by `Ui::update`.
    pub text_scroll: f32,
    /// Characters a text field accepts (see [`Ui::set_text_filter`]).
    pub text_filter: Option<crate::CharFilter>,
    /// See [`Ui::set_select_on_focus`].
    pub select_on_focus: bool,
    /// `Ui` time of the text field's last edit or caret move, for blinking.
    pub caret_epoch: f64,
    /// Latest IME preedit for a focused text field.
    pub preedit: String,
    pub preedit_cursor: usize,
    /// It stands for several values that differ ([`Ui::set_mixed`]).
    pub mixed: bool,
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
    /// The rows of widgets in a virtual list.
    pub(crate) slots: Option<Box<crate::row_slots::RowSlots>>,
    /// The file a [`Widget::Image`] shows ([`Ui::set_picture`]).
    pub picture: Option<crate::Picture>,
    pub(crate) picture_progress: crate::PictureProgress,
    /// The size its contents need, in logical units, instead of what the
    /// widget works out ([`Ui::set_content_size`]).
    pub needs: Option<Vec2>,
    /// What can be undone in a text field.
    pub(crate) history: crate::history::TextHistory,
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
            select_on_focus: false,
            caret_epoch: 0.0,
            history: Default::default(),
            preedit: String::new(),
            preedit_cursor: 0,
            mixed: false,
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
            slots: None,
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
    /// The last layout took the focus away, which the next update reports.
    pub(crate) focus_dropped: bool,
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
    pub(crate) drag_candidate: Option<crate::drag::Press>,
    pub(crate) click_to_carry: bool,
    /// What a key put down: the focus goes to it where it lands.
    pub(crate) dropped: Option<NodeId>,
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
    /// The first option that list shows.
    pub(crate) select_scroll: usize,
    /// The list that was scrolled last, and the part of a row still to come.
    pub(crate) wheel: (Option<NodeId>, crate::WheelSteps),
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
            focus_dropped: false,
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
            click_to_carry: false,
            dropped: None,
            pixel_grid: None,
            viewport: Rect::ZERO,
            caret_blink: None,
            held_buttons: [false; 5],
            last_modifiers: crate::Modifiers::NONE,
            hover_policy: HoverPolicy::FocusFollowsHover,
            focus_navigation: FocusNavigation::TreeOrder,
            select_open: None,
            select_scroll: 0,
            wheel: Default::default(),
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

    /// Whether a click or Tab that gives text field `id` the focus selects all
    /// of its text, so that typing replaces it. The next click puts the caret
    /// where it is. Off by default; a [`Widget::NumberInput`] always does it.
    pub fn set_select_on_focus(&mut self, id: NodeId, select: bool) -> UiResult<()> {
        self.node_mut(id)?.select_on_focus = select;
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

    /// How much can be undone in text field `id`. It starts with
    /// [`HistoryLimits::DEFAULT`](crate::HistoryLimits::DEFAULT); a password
    /// field never remembers anything.
    pub fn set_text_history(
        &mut self,
        id: NodeId,
        limits: crate::HistoryLimits,
    ) -> crate::UiResult<()> {
        self.node_mut(id)?.history.set_limits(limits);
        Ok(())
    }

    /// Takes the newest edit in text field `id` back, as Ctrl+Z does while it
    /// has the focus. Returns whether there was one. Like other calls that
    /// set values, it sends no event.
    pub fn undo_text(&mut self, id: NodeId) -> bool {
        self.step_history(id, crate::history::TextHistory::undo)
    }

    /// Does the edit taken back last in text field `id` again.
    pub fn redo_text(&mut self, id: NodeId) -> bool {
        self.step_history(id, crate::history::TextHistory::redo)
    }

    /// Whether text field `id` has an edit to take back.
    pub fn can_undo_text(&self, id: NodeId) -> bool {
        self.field_history(id)
            .is_some_and(|(history, text)| history.can_undo(text))
    }

    /// Whether text field `id` has an edit to do again.
    pub fn can_redo_text(&self, id: NodeId) -> bool {
        self.field_history(id)
            .is_some_and(|(history, text)| history.can_redo(text))
    }

    fn field_history(&self, id: NodeId) -> Option<(&crate::history::TextHistory, &str)> {
        let node = self.nodes.get(&id)?;
        if let Some(edit) = self.number_edit.as_ref().filter(|edit| edit.id == id) {
            return Some(edit.line.history());
        }
        let (text, ..) = crate::rebuild::typed_text(&node.widget)?;
        Some((&node.history, text))
    }

    fn step_history(
        &mut self,
        id: NodeId,
        step: fn(&mut crate::history::TextHistory, &mut String) -> Option<(usize, usize)>,
    ) -> bool {
        if let Some(edit) = self.number_edit.as_mut().filter(|edit| edit.id == id) {
            return edit.line.step_history(step);
        }
        let time = self.time;
        let Some(node) = self.nodes.get_mut(&id) else {
            return false;
        };
        let Some((text, cursor, anchor)) = crate::rebuild::typed_text_mut(&mut node.widget) else {
            return false;
        };
        let Some(carets) = step(&mut node.history, text) else {
            return false;
        };
        (*cursor, *anchor) = carets;
        node.caret_epoch = time;
        node.edited = true;
        true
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
    /// The lowest first, as they are painted: by [`Layer`], then by order of
    /// adding.
    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }
    pub fn layout_entries(&self) -> &[LayoutEntry] {
        &self.layout
    }

    /// Where the last layout put a node, in physical pixels.
    pub fn rect(&self, id: NodeId) -> Option<Rect> {
        self.entry_rect(id)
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

    /// Marks a text field as holding text the person has not submitted, or
    /// (false) as settled. Typing sets it and submitting clears it.
    pub fn set_edited(&mut self, id: NodeId, edited: bool) {
        if let Some(node) = self.nodes.get_mut(&id) {
            node.edited = edited;
        }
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
                | Widget::Splitter { label, .. }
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

    /// Adds a tree of its own, above the others of its [`Layer`].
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
        let above = |root: &NodeId| self.nodes[root].layer <= layer;
        let place = self.roots.partition_point(above);
        self.roots.insert(place, id);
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
        Ok(())
    }
    pub fn set_enabled(&mut self, id: NodeId, enabled: bool) -> UiResult<()> {
        self.nodes.get_mut(&id).ok_or(UiError::UnknownNode)?.enabled = enabled;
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
        let grid_measure = self.on_grid(measure_in);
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
        if std::mem::take(&mut self.focus_dropped) {
            frame.events.push(UiEvent::FocusChanged(self.focus));
        }
        let focus_before = self.focus;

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

        let put_down;
        let input = match self.put_down(input, &mut frame) {
            Some(left) => {
                put_down = left;
                &put_down
            }
            None => input,
        };

        // Each step sees what the ones before it did: what moves under the
        // pointer, the pointer, a screen reader, then the keys.
        if self.wheel(input, &mut frame) {
            self.layout(viewport, scale, safe_area, measure_in);
        }
        let hit = self.hover(input, &mut frame);
        self.primary_button(input, hit, measure, &mut frame);
        self.drag_and_drop(input, &mut frame);

        // A menu lets the focus stay where it was, so it is not `self.modal`.
        let is_modal = |id: &NodeId| self.nodes[id].modal && self.nodes[id].visible;
        frame.modal = self.modal.is_some() || self.roots.iter().any(is_modal);
        if self.modal.is_some() {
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

        let rest;
        let left = self.row_keys(input, &mut frame);
        let input = match left.or_else(|| self.splitter_keys(input, &mut frame)) {
            Some(left) => {
                rest = left;
                &rest
            }
            None => input,
        };

        self.keys(input, &mut frame);
        self.type_text(input, focus_before, measure, &mut frame);
        self.sync_number_edit(&mut frame);
        self.sliding = self.text_slides(measure);
        self.update_tooltip(input, measure, dt);
        frame.focus = self.focus;
        self.animate(dt);
        frame
    }

    /// Scrolls what is under the pointer. Returns whether a panel moved, so
    /// that what is in it has to be laid out again.
    fn wheel(&mut self, input: &UiInput, frame: &mut UiFrame) -> bool {
        let lines = self.scroll_lines(input);
        if lines == Vec2::ZERO {
            return false;
        }
        let Some(id) = input
            .pointer
            .and_then(|pointer| self.scrollable_at(pointer))
        else {
            return false;
        };
        let step = self.row_pixels();
        let list_height = self
            .layout
            .iter()
            .find(|entry| entry.id == id)
            .map_or(0.0, |entry| entry.rect.height);
        let rows = self.wheel_rows(id, lines.y);
        let node = self.nodes.get_mut(&id).unwrap();
        if let Widget::List { items, scroll, .. } = &mut node.widget {
            let visible = list_visible_rows(list_height, step);
            let max = items.len().saturating_sub(visible) as i64;
            let next = (*scroll as i64 + rows).clamp(0, max.max(0)) as usize;
            // Less than a row is used too: it counts for the next one.
            let goes_on = lines.y < 0.0 && (next as i64) < max || lines.y > 0.0 && next > 0;
            if next != *scroll || goes_on {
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
            node.scroll.y =
                (node.scroll.y - lines.y * step).clamp(0.0, (content.y - panel_size.y).max(0.0));
            node.scroll.x =
                (node.scroll.x - lines.x * step).clamp(0.0, (content.x - panel_size.x).max(0.0));
            if node.scroll != before {
                frame.consumed = true;
                frame.consumed_pointer = true;
                return true;
            }
        }
        false
    }

    /// Which nodes the pointer is over, and whether that moves the focus.
    /// Returns the one that a press goes to.
    fn hover(&mut self, input: &UiInput, frame: &mut UiFrame) -> Option<NodeId> {
        // A stationary pointer must not reclaim selection after keyboard navigation.
        let pointer_moved = input.pointer.is_some() && input.pointer != self.last_pointer;
        self.last_pointer = input.pointer;
        let scrolled = input.scroll != Vec2::ZERO || input.scroll_pixels != Vec2::ZERO;
        if pointer_moved || input.primary_pressed || scrolled {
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
            self.set_focus_internal(Some(id), frame);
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
        }
        if hovered.is_some() {
            frame.consumed_pointer = true;
        }

        self.pointer_interactions(input, frame);
        if let Some(id) = self.pointer_hover
            && (self.reports_pointer(id) || self.nodes[&id].drag_source.is_some())
            && let Some(node) = self.nodes.get_mut(&id)
        {
            node.state.hovered = true;
        }
        hit
    }

    /// A press, what it drags, and its release over the node `hit`.
    fn primary_button(
        &mut self,
        input: &UiInput,
        hit: Option<NodeId>,
        measure: &dyn TextMeasure,
        frame: &mut UiFrame,
    ) {
        if input.primary_pressed
            && let Some(pointer) = input.pointer
            && let Some(id) = self.interactive_at(pointer)
        {
            self.pointer_capture = Some(id);
            if let Some(node) = self.nodes.get_mut(&id) {
                node.state.pressed = true;
                node.state.press_t = 1.0;
            }
            let mut selected = false;
            if self
                .nodes
                .get(&id)
                .is_some_and(|node| node.widget.focusable())
            {
                let fresh = self.focus != Some(id);
                self.set_focus_internal(Some(id), frame);
                selected = self.focused_directly(id, fresh);
            }
            if !selected && !matches!(self.nodes[&id].widget, Widget::Button { .. }) {
                self.press(id, pointer, input.active_modifiers().shift, measure, frame);
            }
            frame.consumed = true;
            frame.consumed_pointer = true;
        }

        if input.primary_down
            && let (Some(id), Some(pointer)) = (self.slider_drag, input.pointer)
        {
            self.drag_slider(id, pointer, frame);
            frame.consumed = true;
            frame.consumed_pointer = true;
        }

        if input.primary_down
            && let (Some(id), Some(pointer)) = (self.text_drag, input.pointer)
        {
            match self.nodes.get(&id).map(|node| &node.widget) {
                Some(Widget::NumberInput { .. }) => self.drag_number(id, pointer, measure),
                Some(Widget::TextArea { .. }) => {
                    if let Some((index, row)) = self.area_index_at(id, pointer, measure) {
                        self.move_area_caret(id, index, row, true);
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
                self.activate(id, frame);
            }
            self.pointer_capture = None;
            if let Some(id) = self.slider_drag.take() {
                frame.events.push(UiEvent::Settled { id });
            }
            self.text_drag = None;
            for node in self.nodes.values_mut() {
                node.state.pressed = false;
            }
        }
    }

    /// The keys that move the focus, change the focused widget, activate it or
    /// leave it.
    fn keys(&mut self, input: &UiInput, frame: &mut UiFrame) {
        if input.next || input.previous {
            self.move_focus(if input.next { 1 } else { -1 }, true, frame);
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
            self.move_virtual_selection(id, crate::interact::VirtualMove::By(delta), frame);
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
                    self.adjust_selection(id, if input.down { 1 } else { -1 }, frame);
                }
            } else if self.directional_focus() {
                self.move_focus_directional(
                    if input.down {
                        FocusDirection::Down
                    } else {
                        FocusDirection::Up
                    },
                    frame,
                );
            } else {
                self.move_focus(if input.down { 1 } else { -1 }, false, frame);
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
            self.move_virtual_selection(id, target, frame);
            frame.consumed = true;
            frame.consumed_keyboard = true;
        }

        if input.left || input.right {
            // A slider that is not being edited leaves the arrows alone.
            let idle = self
                .focus
                .is_some_and(|id| self.waits_for_editing(id) && self.slider_editing() != Some(id));
            if let Some(id) = self.focus.filter(|_| !idle)
                && matches!(
                    self.nodes.get(&id).map(|node| &node.widget),
                    Some(
                        Widget::Slider { .. }
                            | Widget::Select { .. }
                            | Widget::Tabs { .. }
                            | Widget::Section { .. }
                    )
                )
            {
                self.adjust_selection(id, if input.right { 1 } else { -1 }, frame);
                frame.consumed = true;
                frame.consumed_keyboard = true;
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
                    frame,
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
        } else if input.activate
            && let Some(id) = self.focus
        {
            if !self.pick_up_with_key(id, input.active_modifiers(), frame) {
                self.open_or_activate(id, frame);
            }
            frame.consumed = true;
            frame.consumed_keyboard = true;
        }

        if input.cancel {
            // Before the focus goes, so that nobody takes the text for done.
            frame.events.push(UiEvent::Cancelled);
            self.slider_drag = None;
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
        }
    }

    /// Typing in the focused text field, and what an input method composes.
    /// `focus_before` had the focus when the update began.
    fn type_text(
        &mut self,
        input: &UiInput,
        focus_before: Option<NodeId>,
        measure: &dyn TextMeasure,
        frame: &mut UiFrame,
    ) {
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
            // A composition ends when the focus moves.
            if !input.preedit.is_empty() && self.focus == focus_before {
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
                    || input.undo
                    || input.redo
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
                self.edit_text(id, input, measure, frame);
                self.ensure_text_visible(id, measure);
            }
        }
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
            || input.undo
            || input.redo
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
            undo: false,
            redo: false,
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
        let rate = if self.theme.transition_rate > 0.0 {
            (dt * self.theme.transition_rate).min(1.0)
        } else {
            1.0
        };
        for node in self.nodes.values_mut() {
            node.state.hover_t = if node.state.hovered {
                (node.state.hover_t + rate).min(1.0)
            } else {
                (node.state.hover_t - rate).max(0.0)
            };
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
        let over = || pointer.and_then(|p| self.interactive_at(p));
        match (self.held_splitter().or_else(over))
            .and_then(|id| self.nodes.get(&id))
            .map(|n| &n.widget)
        {
            Some(Widget::Splitter { direction, .. }) => match direction {
                StackDirection::Horizontal => crate::CursorHint::ResizeHorizontal,
                StackDirection::Vertical => crate::CursorHint::ResizeVertical,
            },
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
                entry.clip.contains(pointer)
                    && entry.rect.contains(pointer)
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

    pub(crate) fn text_position_at(
        &self,
        id: NodeId,
        pointer: Vec2,
        measure: &dyn TextMeasure,
    ) -> Option<usize> {
        let entry = self.layout.iter().find(|entry| entry.id == id)?;
        let node = self.nodes.get(&id)?;
        let Widget::TextInput { text, password, .. } = &node.widget else {
            return None;
        };
        let text = &crate::line::shown_text(text, *password);
        let size = self.text_size(node, crate::TextStyle::Body) * self.scale;
        let padding = self.theme.padding * self.scale;
        let x = pointer.x - (entry.rect.x + padding) + node.text_scroll;
        Some(crate::line::index_at(
            measure,
            text,
            crate::TextStyle::Body,
            size,
            x,
        ))
    }

    pub(crate) fn ensure_text_visible(&mut self, id: NodeId, measure: &dyn TextMeasure) {
        let Some(entry) = self.layout.iter().find(|entry| entry.id == id) else {
            return;
        };
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        let Widget::TextInput {
            text,
            cursor,
            password,
            ..
        } = &node.widget
        else {
            return;
        };
        let text = &crate::line::shown_text(text, *password);
        let size = self.text_size(node, crate::TextStyle::Body) * self.scale;
        let caret = crate::line::line_caret_x(measure, text, crate::TextStyle::Body, size, *cursor);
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
            &mut node.history,
        );
        if *password {
            node.history.clear();
        }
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

/// Whole rows of `row` height that fit in `height` (at least one).
pub(crate) fn list_visible_rows(height: f32, row: f32) -> usize {
    if row <= 0.0 || !height.is_finite() {
        return 1;
    }
    ((height + 0.5) / row).floor().max(1.0) as usize
}
