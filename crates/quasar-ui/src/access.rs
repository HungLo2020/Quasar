//! Accessibility: the UI as a tree of roles, names, values and states that
//! screen readers and other assistive technology (and tests and AI agents)
//! can read, plus the requests they send back.
//!
//! [`crate::Ui::access_tree`] describes the visible widgets: a button's
//! role is [`AccessRole::Button`] and its name is its (localised) text, a
//! slider carries its numeric range, a checkbox whether it is checked, a
//! text field its text and caret. Plain layout panels are left out and
//! their children lifted, so the tree has the shape a person perceives.
//! [`crate::Ui::set_access_name`] names what has no text (an icon button,
//! an image, a [`crate::Widget::Custom`] cell) and gives any node a
//! description; a tooltip's text is the default description.
//!
//! Requests come back as [`AccessRequest`]s in
//! [`crate::UiInput::access`]. They go through the same paths as keyboard
//! and pointer input, so a screen reader pressing a button produces the
//! same [`crate::UiEvent::Pressed`] a click does and the game handles both
//! alike.
//!
//! [`AccessTree::changes_since`] gives the nodes that changed between two
//! frames, which is what platform bridges send. With feature `accesskit`,
//! [`AccessTree::to_accesskit`] converts to an AccessKit tree update and
//! [`AccessRequest::from_accesskit`] converts its action requests;
//! `quasar-window`'s `accesskit` feature connects those to the platform's
//! screen reader (UI Automation, NSAccessibility, AT-SPI).
use crate::{NodeId, Rect, UiValue, Widget};
use std::collections::BTreeMap;

/// What a node is to assistive technology.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccessRole {
    /// A named panel, or a scrolling one.
    Group,
    /// A modal panel.
    Dialog,
    Label,
    Button,
    CheckBox,
    Slider,
    /// A [`crate::Widget::Select`]: one choice of several.
    ComboBox,
    TabList,
    TextInput,
    /// A text box of several lines.
    TextArea,
    /// The handle between two panes.
    Splitter,
    /// A number with step buttons.
    SpinButton,
    PasswordInput,
    ProgressIndicator,
    Image,
    List,
    /// A [`crate::tree::TreeList`].
    Tree,
    /// A row of a list or a tree made of widgets
    /// ([`crate::data_list::DataList`]).
    Row,
    /// A cell the game draws ([`crate::Widget::Custom`]).
    Custom,
}

impl AccessRole {
    fn name(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Dialog => "dialog",
            Self::Label => "label",
            Self::Button => "button",
            Self::CheckBox => "checkbox",
            Self::Slider => "slider",
            Self::ComboBox => "combobox",
            Self::TabList => "tablist",
            Self::TextInput => "textbox",
            Self::TextArea => "textarea",
            Self::Splitter => "splitter",
            Self::SpinButton => "spinbutton",
            Self::PasswordInput => "password",
            Self::ProgressIndicator => "progress",
            Self::Image => "image",
            Self::List => "list",
            Self::Tree => "tree",
            Self::Row => "row",
            Self::Custom => "custom",
        }
    }
}

/// A slider's or progress bar's numbers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AccessRange {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
}

/// One node of an [`AccessTree`].
#[derive(Clone, Debug, PartialEq)]
pub struct AccessNode {
    pub id: NodeId,
    pub role: AccessRole,
    /// What it is called: its text, label or [`crate::Ui::set_access_name`].
    pub name: String,
    /// Its current value as text (a text field's text, the chosen option,
    /// a slider's number). A password field's value is not exposed.
    pub value: Option<String>,
    pub description: Option<String>,
    /// Where it is on screen, in physical pixels, clipped to what shows.
    pub bounds: Rect,
    /// Scrolled or clipped entirely out of view.
    pub offscreen: bool,
    pub children: Vec<NodeId>,
    pub focusable: bool,
    pub focused: bool,
    pub disabled: bool,
    pub checked: Option<bool>,
    /// It stands for several values that differ ([`crate::Ui::set_mixed`]).
    pub mixed: bool,
    /// Whether a section is open.
    pub expanded: Option<bool>,
    pub range: Option<AccessRange>,
    /// The choices of a combo box, tab list or list.
    pub options: Vec<String>,
    pub selected: Option<usize>,
    /// Where a row is in its list.
    pub row: Option<AccessRow>,
    /// The row that the keys are on, of a list made of widgets.
    pub active: Option<NodeId>,
    /// A text field's caret and selection anchor (character indices).
    pub caret: Option<(usize, usize)>,
    /// The rows of a text cell ([`crate::Ui::set_access_text`]).
    pub text: Option<std::sync::Arc<AccessTextArea>>,
}

/// Where a row is in its list, most of which may not exist as nodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessRow {
    pub index: usize,
    pub count: usize,
    /// How deep it is in a tree, from 0.
    pub level: Option<usize>,
    pub selected: bool,
}

/// Text a [`crate::Widget::Custom`] cell shows, for screen readers: what a
/// large text view has on screen, and the cursor's row wherever it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessTextArea {
    pub runs: Vec<AccessTextRun>,
    /// The selection's fixed end and its cursor.
    pub selection: Option<(AccessTextPlace, AccessTextPlace)>,
}

impl AccessTextArea {
    /// The text of every run.
    pub fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }
}

/// A row of text or a part of one, with at most 255 characters: letters
/// with their accents, as the cursor steps over them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessTextRun {
    /// With the line break, which is one character, where a line ends.
    pub text: String,
    /// In physical pixels of the window.
    pub bounds: Rect,
    /// On the same row as the run before it.
    pub continues: bool,
    pub rtl: bool,
    /// Bytes in each character.
    pub lengths: Vec<u8>,
    /// Where each character starts and how wide it is, from the side the
    /// text starts at.
    pub positions: Vec<f32>,
    pub widths: Vec<f32>,
    /// The characters that start a word.
    pub words: Vec<u8>,
}

/// A place between two characters of an [`AccessTextArea`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessTextPlace {
    pub run: usize,
    pub character: usize,
}

impl AccessNode {
    /// Whether it can be clicked (by [`AccessRequest::Click`]).
    pub fn clickable(&self) -> bool {
        matches!(
            self.role,
            AccessRole::Button
                | AccessRole::CheckBox
                | AccessRole::ComboBox
                | AccessRole::TabList
                | AccessRole::Row
        ) && !self.disabled
    }

    /// Whether its value can be set (by [`AccessRequest::SetValue`]).
    pub fn editable(&self) -> bool {
        matches!(
            self.role,
            AccessRole::Slider
                | AccessRole::Splitter
                | AccessRole::CheckBox
                | AccessRole::ComboBox
                | AccessRole::TabList
                | AccessRole::TextInput
                | AccessRole::TextArea
                | AccessRole::SpinButton
                | AccessRole::PasswordInput
                | AccessRole::List
        ) && !self.disabled
    }
}

/// The accessible view of a [`crate::Ui`] (see the module docs).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessTree {
    /// Top-level nodes, back to front.
    pub roots: Vec<NodeId>,
    pub nodes: BTreeMap<NodeId, AccessNode>,
    pub focus: Option<NodeId>,
}

/// What changed between two [`AccessTree`]s.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccessUpdate {
    /// New and changed nodes (a parent whose children changed is changed).
    pub nodes: Vec<AccessNode>,
    pub removed: Vec<NodeId>,
    pub roots_changed: bool,
    pub focus: Option<NodeId>,
}

impl AccessUpdate {
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.removed.is_empty() && !self.roots_changed
    }
}

impl AccessTree {
    pub fn get(&self, id: NodeId) -> Option<&AccessNode> {
        self.nodes.get(&id)
    }

    /// The first node (depth first) with this name, such as a button's
    /// text.
    pub fn find(&self, name: &str) -> Option<&AccessNode> {
        let mut stack: Vec<NodeId> = self.roots.iter().rev().copied().collect();
        while let Some(id) = stack.pop() {
            let node = self.nodes.get(&id)?;
            if node.name == name {
                return Some(node);
            }
            stack.extend(node.children.iter().rev());
        }
        None
    }

    /// The changes from `old` to `self`.
    pub fn changes_since(&self, old: &AccessTree) -> AccessUpdate {
        AccessUpdate {
            nodes: self
                .nodes
                .values()
                .filter(|n| old.nodes.get(&n.id) != Some(*n))
                .cloned()
                .collect(),
            removed: old
                .nodes
                .keys()
                .filter(|id| !self.nodes.contains_key(id))
                .copied()
                .collect(),
            roots_changed: self.roots != old.roots,
            focus: self.focus,
        }
    }

    /// An indented outline, one node per line (`role "name" = value
    /// [states]`), for tests, logs and agents.
    pub fn outline(&self) -> String {
        fn line(tree: &AccessTree, id: NodeId, depth: usize, out: &mut String) {
            let Some(n) = tree.nodes.get(&id) else {
                return;
            };
            out.push_str(&"  ".repeat(depth));
            out.push_str(n.role.name());
            if !n.name.is_empty() {
                out.push_str(&format!(" {:?}", n.name));
            }
            if let Some(v) = &n.value {
                out.push_str(&format!(" = {v:?}"));
            }
            let mut states = Vec::new();
            if n.focused {
                states.push("focused");
            }
            if n.disabled {
                states.push("disabled");
            }
            if n.row.is_some_and(|row| row.selected) {
                states.push("selected");
            }
            if n.mixed {
                states.push("mixed");
            }
            match n.checked {
                Some(true) => states.push("checked"),
                Some(false) => states.push("unchecked"),
                None => {}
            }
            match n.expanded {
                Some(true) => states.push("open"),
                Some(false) => states.push("closed"),
                None => {}
            }
            if n.offscreen {
                states.push("offscreen");
            }
            if !states.is_empty() {
                out.push_str(&format!(" [{}]", states.join(", ")));
            }
            out.push('\n');
            for c in &n.children {
                line(tree, *c, depth + 1, out);
            }
        }
        let mut out = String::new();
        for r in &self.roots {
            line(self, *r, 0, &mut out);
        }
        out
    }
}

/// A request from assistive technology, delivered in
/// [`crate::UiInput::access`].
#[derive(Clone, Debug, PartialEq)]
pub enum AccessRequest {
    Focus(NodeId),
    /// Activates the node as Enter or a click would. On a choice that opens
    /// or closes its list.
    Click(NodeId),
    /// Sets a slider (`Float`), checkbox (`Bool`), choice, tab or list row
    /// (`UInt`) or text field (`Text`).
    SetValue(NodeId, UiValue),
    /// One step up (a slider's step, the next choice).
    Increment(NodeId),
    Decrement(NodeId),
    /// Selects text in a cell with [`crate::Ui::set_access_text`]: from the
    /// fixed end to the cursor.
    SelectText(NodeId, AccessTextPlace, AccessTextPlace),
}

impl AccessRequest {
    pub fn target(&self) -> NodeId {
        match self {
            Self::Focus(id)
            | Self::Click(id)
            | Self::SetValue(id, _)
            | Self::Increment(id)
            | Self::Decrement(id)
            | Self::SelectText(id, ..) => *id,
        }
    }
}

/// Accessibility names and descriptions set on nodes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AccessText {
    pub name: Option<String>,
    pub description: Option<String>,
    pub text: Option<std::sync::Arc<AccessTextArea>>,
}

impl crate::Ui {
    /// Names a node for assistive technology (an icon button, an image, a
    /// custom cell), replacing the name its text would give.
    pub fn set_access_name(&mut self, id: NodeId, name: Option<String>) -> crate::UiResult<()> {
        if !self.nodes.contains_key(&id) {
            return Err(crate::UiError::UnknownNode);
        }
        self.access.entry(id).or_default().name = name;
        Ok(())
    }

    /// Describes a node for assistive technology (default: its tooltip's
    /// text).
    pub fn set_access_description(
        &mut self,
        id: NodeId,
        description: Option<String>,
    ) -> crate::UiResult<()> {
        if !self.nodes.contains_key(&id) {
            return Err(crate::UiError::UnknownNode);
        }
        self.access.entry(id).or_default().description = description;
        Ok(())
    }

    /// Gives a [`Widget::Custom`] cell that draws text the text itself, so
    /// that a screen reader reads it and follows its cursor. Set it each
    /// time what shows changes. Selecting text from the reader comes back as
    /// [`crate::UiEvent::TextSelected`].
    pub fn set_access_text(
        &mut self,
        id: NodeId,
        text: Option<AccessTextArea>,
    ) -> crate::UiResult<()> {
        if !self.nodes.contains_key(&id) {
            return Err(crate::UiError::UnknownNode);
        }
        let own = self.access.entry(id).or_default();
        if own.text.as_deref() != text.as_ref() {
            own.text = text.map(std::sync::Arc::new);
        }
        Ok(())
    }

    fn rich_text(&self, spans: &[crate::RichSpan]) -> String {
        let mut words: Vec<&str> = Vec::new();
        for s in spans {
            match s {
                crate::RichSpan::Text(t)
                | crate::RichSpan::Run { text: t, .. }
                | crate::RichSpan::Key(t) => words.push(self.resolve_text(t)),
                crate::RichSpan::Image { .. } | crate::RichSpan::Break => {}
            }
        }
        words
            .join(" ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The accessible tree of what the last layout shows (see
    /// [`crate::access`]).
    pub fn access_tree(&self) -> AccessTree {
        let rects: BTreeMap<NodeId, (Rect, Rect)> = self
            .layout
            .iter()
            .map(|e| (e.id, (e.rect, e.clip)))
            .collect();
        let mut tree = AccessTree {
            focus: self.focus,
            ..AccessTree::default()
        };
        let mut roots = Vec::new();
        for r in &self.roots {
            self.access_node(*r, &rects, &mut tree, &mut roots);
        }
        tree.roots = roots;
        if tree.focus.is_some_and(|f| !tree.nodes.contains_key(&f)) {
            tree.focus = None;
        }
        tree
    }

    /// The text of the labels under `id`.
    fn words_in(&self, id: NodeId, out: &mut Vec<String>) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        match &node.widget {
            Widget::Label { text, .. } => out.push(self.resolve_text(text).to_owned()),
            Widget::RichText { spans, .. } => out.push(self.rich_text(spans)),
            _ => {}
        }
        for child in &node.children {
            self.words_in(*child, out);
        }
    }

    /// Adds `id` (or, for a plain panel, its children) to `tree`; pushes
    /// what it added onto `out`.
    fn access_node(
        &self,
        id: NodeId,
        rects: &BTreeMap<NodeId, (Rect, Rect)>,
        tree: &mut AccessTree,
        out: &mut Vec<NodeId>,
    ) {
        let Some(node) = self.nodes.get(&id) else {
            return;
        };
        if !node.visible || !rects.contains_key(&id) {
            return;
        }
        let text = self.access.get(&id);
        let named = text.and_then(|t| t.name.clone());
        let t = |u: &crate::UiText| self.resolve_text(u).to_owned();
        let mut a = AccessNode {
            id,
            role: AccessRole::Group,
            name: String::new(),
            value: None,
            description: None,
            bounds: Rect::new(0.0, 0.0, 0.0, 0.0),
            offscreen: false,
            children: Vec::new(),
            focusable: self.takes_focus(node) && node.enabled,
            focused: self.focus == Some(id),
            disabled: !node.enabled,
            checked: None,
            mixed: node.mixed,
            expanded: None,
            range: None,
            options: Vec::new(),
            selected: None,
            row: None,
            active: None,
            caret: None,
            text: None,
        };
        let slot = self.slot_of(id);
        match &node.widget {
            Widget::Panel { .. } if slot.is_some() => {
                a.role = AccessRole::Row;
                if named.is_none() {
                    let mut words = Vec::new();
                    self.words_in(id, &mut words);
                    a.name = words.join(" ");
                }
                if let Some((list, slot)) = slot {
                    let rows = match self.nodes[&list].widget {
                        Widget::VirtualList { rows, .. } => rows,
                        _ => 0,
                    };
                    a.expanded = slot.open;
                    a.row = Some(AccessRow {
                        index: slot.row,
                        count: rows,
                        level: slot.level,
                        selected: slot.selected,
                    });
                }
            }
            Widget::Panel { scrollable, .. } => {
                if !(node.modal || *scrollable || named.is_some()) {
                    for c in &node.children {
                        self.access_node(*c, rects, tree, out);
                    }
                    return;
                }
                a.role = if node.modal {
                    AccessRole::Dialog
                } else {
                    AccessRole::Group
                };
            }
            Widget::Spacer => return,
            Widget::Label { text, .. } => {
                a.role = AccessRole::Label;
                a.name = t(text);
            }
            Widget::RichText { spans, .. } => {
                a.role = AccessRole::Label;
                a.name = self.rich_text(spans);
            }
            Widget::Button { text, .. } => {
                a.role = AccessRole::Button;
                a.name = t(text);
            }
            Widget::Slider {
                label,
                value,
                min,
                max,
                step,
                ..
            } => {
                a.role = AccessRole::Slider;
                a.name = t(label);
                a.value = Some(format!("{value}"));
                a.range = Some(AccessRange {
                    value: *value,
                    min: *min,
                    max: *max,
                    step: *step,
                });
            }
            Widget::Checkbox { label, checked, .. } => {
                a.role = AccessRole::CheckBox;
                a.name = t(label);
                a.checked = (!node.mixed).then_some(*checked);
            }
            Widget::Select {
                label,
                options,
                selected,
                ..
            } => {
                a.role = AccessRole::ComboBox;
                a.name = t(label);
                a.expanded = Some(self.select_open == Some(id));
                a.options = options.iter().map(t).collect();
                a.selected = (!node.mixed).then_some(*selected);
                a.value = a.selected.and_then(|i| a.options.get(i).cloned());
            }
            Widget::Tabs { tabs, selected, .. } => {
                a.role = AccessRole::TabList;
                a.options = tabs.iter().map(t).collect();
                a.selected = Some(*selected);
                a.value = a.options.get(*selected).cloned();
            }
            Widget::TextInput {
                text,
                placeholder,
                cursor,
                anchor,
                password,
                ..
            } => {
                a.role = if *password {
                    AccessRole::PasswordInput
                } else {
                    AccessRole::TextInput
                };
                a.name = t(placeholder);
                if !*password {
                    a.value = Some(text.clone());
                }
                a.caret = Some((*cursor, *anchor));
            }
            Widget::TextArea {
                text,
                placeholder,
                cursor,
                anchor,
                ..
            } => {
                a.role = AccessRole::TextArea;
                a.name = t(placeholder);
                a.value = Some(text.clone());
                a.caret = Some((*cursor, *anchor));
            }
            Widget::NumberInput {
                label,
                value,
                min,
                max,
                step,
                decimals,
                ..
            } => {
                a.role = AccessRole::SpinButton;
                a.name = t(label);
                a.value = Some(crate::number::format_number(*value, *decimals));
                a.range = Some(AccessRange {
                    value: *value as f32,
                    min: *min as f32,
                    max: *max as f32,
                    step: *step as f32,
                });
            }
            Widget::Section { title, open, .. } => {
                a.role = AccessRole::Button;
                a.name = t(title);
                a.expanded = Some(*open);
            }
            Widget::Progress { label, value, max } => {
                a.role = AccessRole::ProgressIndicator;
                a.name = t(label);
                // Without a total there is only the label to tell.
                if *max > 0.0 {
                    a.value = Some(format!("{value}"));
                    a.range = Some(AccessRange {
                        value: *value,
                        min: 0.0,
                        max: *max,
                        step: 0.0,
                    });
                }
            }
            Widget::Splitter {
                label,
                value,
                min,
                max,
                step,
                ..
            } => {
                a.role = AccessRole::Splitter;
                a.name = t(label);
                a.range = Some(AccessRange {
                    value: *value,
                    min: *min,
                    max: *max,
                    step: *step,
                });
            }
            Widget::Image { .. } => a.role = AccessRole::Image,
            Widget::List {
                items, selected, ..
            } => {
                a.role = AccessRole::List;
                a.options = items.iter().map(t).collect();
                a.selected = (!items.is_empty()).then_some(*selected);
                a.value = a.options.get(*selected).cloned();
            }
            Widget::Binding { label, value, .. } => {
                a.role = AccessRole::Button;
                a.name = t(label);
                a.value = Some(value.clone());
            }
            Widget::Custom { .. } => {
                a.text = text.and_then(|t| t.text.clone());
                a.role = if a.text.is_some() {
                    AccessRole::TextArea
                } else {
                    AccessRole::Custom
                };
            }
            Widget::VirtualList { rows, selected, .. } => {
                a.role = AccessRole::List;
                a.selected = *selected;
                let slots = node.slots.as_ref();
                if slots.is_some_and(|slots| slots.folds) {
                    a.role = AccessRole::Tree;
                }
                let slot = slots.and_then(|s| s.slots.iter().find(|s| s.cursor));
                a.active = slot.map(|slot| slot.node);
                a.value = selected.map(|s| format!("row {} of {rows}", s + 1));
            }
        }
        if let Some(name) = named {
            a.name = name;
        }
        a.description = text.and_then(|t| t.description.clone()).or_else(|| {
            node.tooltip
                .as_ref()
                .map(|tip| self.rich_text(&tip.content))
                .filter(|d| !d.is_empty())
        });
        let (rect, clip) = rects[&id];
        let x0 = rect.x.max(clip.x);
        let y0 = rect.y.max(clip.y);
        let x1 = (rect.x + rect.width).min(clip.x + clip.width);
        let y1 = (rect.y + rect.height).min(clip.y + clip.height);
        a.offscreen = x1 <= x0 || y1 <= y0;
        a.bounds = if a.offscreen {
            rect
        } else {
            Rect::new(x0, y0, x1 - x0, y1 - y0)
        };
        let mut children = Vec::new();
        for c in &node.children {
            self.access_node(*c, rects, tree, &mut children);
        }
        a.children = children;
        tree.nodes.insert(id, a);
        out.push(id);
    }
}

#[cfg(feature = "accesskit")]
mod kit {
    use super::*;
    use accesskit::{
        Action, Node, NodeId as KitId, Role, TextDirection, TextPosition, TextSelection, Toggled,
        TreeId, TreeInfo, TreeUpdate,
    };

    /// The window's root node in AccessKit trees ([`NodeId`]s start at 1).
    pub const ROOT: KitId = KitId(0);

    fn role(r: AccessRole) -> Role {
        match r {
            AccessRole::Group => Role::Group,
            AccessRole::Dialog => Role::Dialog,
            AccessRole::Label => Role::Label,
            AccessRole::Button => Role::Button,
            AccessRole::CheckBox => Role::CheckBox,
            AccessRole::Slider => Role::Slider,
            AccessRole::ComboBox => Role::ComboBox,
            AccessRole::TabList => Role::TabList,
            AccessRole::TextInput => Role::TextInput,
            AccessRole::TextArea => Role::MultilineTextInput,
            AccessRole::Splitter => Role::Splitter,
            AccessRole::SpinButton => Role::SpinButton,
            AccessRole::PasswordInput => Role::PasswordInput,
            AccessRole::ProgressIndicator => Role::ProgressIndicator,
            AccessRole::Image => Role::Image,
            AccessRole::List => Role::List,
            AccessRole::Tree => Role::Tree,
            AccessRole::Row => Role::ListBoxOption,
            AccessRole::Custom => Role::GenericContainer,
        }
    }

    fn node(a: &AccessNode) -> Node {
        let mut n = Node::new(role(a.role));
        if !a.name.is_empty() {
            n.set_label(a.name.clone());
        }
        if let Some(v) = &a.value {
            n.set_value(v.clone());
        }
        if let Some(d) = &a.description {
            n.set_description(d.clone());
        }
        n.set_bounds(bounds(a.bounds));
        n.set_children(a.children.iter().map(|c| KitId(c.0)).collect::<Vec<_>>());
        if a.disabled {
            n.set_disabled();
        }
        if a.offscreen {
            n.set_hidden();
        }
        if a.mixed && a.role == AccessRole::CheckBox {
            n.set_toggled(Toggled::Mixed);
        }
        if let Some(c) = a.checked {
            n.set_toggled(if c { Toggled::True } else { Toggled::False });
        }
        if let Some(open) = a.expanded {
            n.set_expanded(open);
        }
        if let Some(r) = a.range {
            n.set_numeric_value(f64::from(r.value));
            n.set_min_numeric_value(f64::from(r.min));
            n.set_max_numeric_value(f64::from(r.max));
            if r.step > 0.0 {
                n.set_numeric_value_step(f64::from(r.step));
            }
        }
        if let Some(row) = a.row {
            n.set_position_in_set(row.index);
            n.set_size_of_set(row.count);
            n.set_selected(row.selected);
            if let Some(level) = row.level {
                n.set_level(level + 1);
                n.set_role(Role::TreeItem);
            }
        }
        if a.role == AccessRole::List && !a.children.is_empty() {
            n.set_role(Role::ListBox);
        }
        if let Some(row) = a.active {
            n.set_active_descendant(KitId(row.0));
        }
        if a.focusable {
            n.add_action(Action::Focus);
        }
        if a.clickable() {
            n.add_action(Action::Click);
        }
        if a.text.is_some() {
            n.add_action(Action::SetTextSelection);
        } else if a.editable() {
            n.add_action(Action::SetValue);
        }
        let steps = [
            AccessRole::Slider,
            AccessRole::SpinButton,
            AccessRole::Splitter,
        ];
        if steps.contains(&a.role) && !a.disabled {
            n.add_action(Action::Increment);
            n.add_action(Action::Decrement);
        }
        if let Some(text) = &a.text {
            let runs = (0..text.runs.len()).map(|i| run_id(a.id, i));
            n.set_children(runs.collect::<Vec<_>>());
            let place = |p: AccessTextPlace| TextPosition {
                node: run_id(a.id, p.run),
                character_index: p.character,
            };
            if let Some((anchor, focus)) = text.selection {
                n.set_text_selection(TextSelection {
                    anchor: place(anchor),
                    focus: place(focus),
                });
            }
        }
        n
    }

    /// Runs of text are nodes too. The top bit keeps their ids apart from
    /// widgets', which count up from one.
    fn run_id(cell: NodeId, run: usize) -> KitId {
        KitId(1 << 63 | (cell.0 & 0xFFFF_FFFF) << 24 | (run as u64 & 0xFF_FFFF))
    }

    fn run_of(id: KitId) -> Option<(NodeId, usize)> {
        (id.0 >> 63 == 1).then_some((
            NodeId(id.0 >> 24 & 0xFFFF_FFFF),
            (id.0 & 0xFF_FFFF) as usize,
        ))
    }

    /// A widget's node, and those of its text.
    fn nodes(a: &AccessNode) -> impl Iterator<Item = (KitId, Node)> + '_ {
        let runs = a.text.iter().flat_map(move |text| {
            let row = move |(i, r): (usize, &AccessTextRun)| {
                let mut n = Node::new(Role::TextRun);
                n.set_value(r.text.clone());
                n.set_bounds(bounds(r.bounds));
                n.set_text_direction(if r.rtl {
                    TextDirection::RightToLeft
                } else {
                    TextDirection::LeftToRight
                });
                n.set_character_lengths(r.lengths.clone());
                n.set_character_positions(r.positions.clone());
                n.set_character_widths(r.widths.clone());
                n.set_word_starts(r.words.clone());
                if r.continues && i > 0 {
                    n.set_previous_on_line(run_id(a.id, i - 1));
                }
                if text.runs.get(i + 1).is_some_and(|next| next.continues) {
                    n.set_next_on_line(run_id(a.id, i + 1));
                }
                (run_id(a.id, i), n)
            };
            text.runs.iter().enumerate().map(row)
        });
        std::iter::once((KitId(a.id.0), node(a))).chain(runs)
    }

    fn bounds(r: Rect) -> accesskit::Rect {
        accesskit::Rect {
            x0: f64::from(r.x),
            y0: f64::from(r.y),
            x1: f64::from(r.x + r.width),
            y1: f64::from(r.y + r.height),
        }
    }

    fn root(roots: &[NodeId], title: &str) -> Node {
        let mut n = Node::new(Role::Window);
        n.set_label(title.to_owned());
        n.set_children(roots.iter().map(|c| KitId(c.0)).collect::<Vec<_>>());
        n
    }

    impl AccessTree {
        /// The whole tree as an AccessKit update, under a window node
        /// labelled `title` (the first update a bridge sends).
        pub fn to_accesskit(&self, title: &str) -> TreeUpdate {
            let mut nodes = vec![(ROOT, root(&self.roots, title))];
            nodes.extend(self.nodes.values().flat_map(self::nodes));
            TreeUpdate {
                nodes,
                tree: Some(TreeInfo {
                    toolkit_name: Some("quasar-ui".into()),
                    toolkit_version: Some(env!("CARGO_PKG_VERSION").into()),
                    ..TreeInfo::new(ROOT)
                }),
                tree_id: TreeId::ROOT,
                focus: self.focus.map_or(ROOT, |f| KitId(f.0)),
            }
        }

        /// Only what changed since `old`, as an AccessKit update.
        pub fn accesskit_changes(&self, old: &AccessTree, title: &str) -> TreeUpdate {
            let changes = self.changes_since(old);
            let mut nodes = Vec::new();
            if changes.roots_changed {
                nodes.push((ROOT, root(&self.roots, title)));
            }
            nodes.extend(changes.nodes.iter().flat_map(self::nodes));
            TreeUpdate {
                nodes,
                tree: None,
                tree_id: TreeId::ROOT,
                focus: self.focus.map_or(ROOT, |f| KitId(f.0)),
            }
        }
    }

    /// Keeps a [`crate::Ui`] and a screen reader in step: call
    /// [`AccessBridge::requests`] with what the reader asked for before the
    /// UI's update (put them in [`crate::UiInput::access`]), and
    /// [`AccessBridge::update`] after it for what to send back.
    #[derive(Clone, Debug, Default)]
    pub struct AccessBridge {
        last: Option<AccessTree>,
        scale: Option<f64>,
    }

    impl AccessBridge {
        /// Window pixels per unit the UI is laid out in, for one that is
        /// drawn larger than it lays itself out (1 to start with).
        pub fn set_scale(&mut self, scale: f32) {
            let scale = Some(f64::from(scale)).filter(|s| *s != 1.0);
            if scale != self.scale {
                self.scale = scale;
                self.last = None;
            }
        }

        /// The update to send for `ui` now: the whole tree when `full` (the
        /// reader just connected) or the first time, otherwise only what
        /// changed; `None` when nothing did.
        pub fn update(&mut self, ui: &crate::Ui, title: &str, full: bool) -> Option<TreeUpdate> {
            let tree = ui.access_tree();
            let mut update = match (&self.last, full) {
                (Some(old), false) => {
                    if *old == tree {
                        return None;
                    }
                    tree.accesskit_changes(old, title)
                }
                _ => tree.to_accesskit(title),
            };
            if let Some(scale) = self.scale
                && let Some((_, root)) = update.nodes.iter_mut().find(|(id, _)| *id == ROOT)
            {
                root.set_transform(accesskit::Affine::scale(scale));
            }
            self.last = Some(tree);
            Some(update)
        }

        /// The reader's requests as UI requests, against the tree it last
        /// saw (unknown targets are dropped).
        pub fn requests(&self, requests: &[accesskit::ActionRequest]) -> Vec<AccessRequest> {
            let Some(tree) = &self.last else {
                return Vec::new();
            };
            requests
                .iter()
                .filter_map(|r| AccessRequest::from_accesskit(r, tree))
                .collect()
        }

        /// Forgets the last tree (the reader disconnected).
        pub fn reset(&mut self) {
            self.last = None;
        }
    }

    impl AccessRequest {
        /// An AccessKit action request as a request for the UI (`None` for
        /// actions the UI doesn't take, or the window node).
        pub fn from_accesskit(
            request: &accesskit::ActionRequest,
            tree: &AccessTree,
        ) -> Option<Self> {
            // Asked of a run of text, it is meant for the cell.
            let id = run_of(request.target_node).map_or(NodeId(request.target_node.0), |r| r.0);
            let node = tree.get(id)?;
            Some(match request.action {
                Action::Focus => Self::Focus(id),
                Action::Click => Self::Click(id),
                Action::Increment => Self::Increment(id),
                Action::Decrement => Self::Decrement(id),
                Action::SetValue => {
                    let value = match request.data.as_ref()? {
                        accesskit::ActionData::Value(v) => match node.role {
                            AccessRole::CheckBox => UiValue::Bool(matches!(&**v, "true" | "1")),
                            AccessRole::Slider | AccessRole::Splitter => {
                                UiValue::Float(v.parse().ok()?)
                            }
                            AccessRole::ComboBox | AccessRole::TabList | AccessRole::List => {
                                match node.options.iter().position(|o| **o == **v) {
                                    Some(i) => UiValue::UInt(i as u32),
                                    None => UiValue::UInt(v.parse().ok()?),
                                }
                            }
                            _ => UiValue::Text(v.to_string()),
                        },
                        accesskit::ActionData::NumericValue(n) => UiValue::Float(*n as f32),
                        _ => return None,
                    };
                    Self::SetValue(id, value)
                }
                Action::SetTextSelection => {
                    let Some(accesskit::ActionData::SetTextSelection(s)) = &request.data else {
                        return None;
                    };
                    let place = |p: &TextPosition| {
                        let (cell, run) = run_of(p.node)?;
                        let character = p.character_index;
                        (cell == id).then_some(AccessTextPlace { run, character })
                    };
                    Self::SelectText(id, place(&s.anchor)?, place(&s.focus)?)
                }
                _ => return None,
            })
        }
    }
}

#[cfg(feature = "accesskit")]
pub use kit::{AccessBridge, ROOT as ACCESSKIT_ROOT};
