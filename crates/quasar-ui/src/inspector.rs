//! An inspector: the values of one object, or of several at once, to look at
//! and change.
//!
//! The program describes what an object has as [`Field`]s with ids of its
//! own. An [`Inspector`] shows them in sections that open and close, with a
//! search, on the rows of [`crate::property`]. With several objects it shows
//! the fields that all of them have; where they differ the field stands
//! empty, and a change goes to all of them. Every change comes back as one
//! [`Edit`] with the values before and after, ready for an undo list.
//!
//! Each frame, after [`Ui::update`]: give every event to
//! [`Inspector::handle`], then call [`Inspector::refresh`], and
//! [`Ui::layout`] once more if it says so.
//!
//! ```
//! use quasar_ui::inspector::{Field, Inspector, InspectorEvent, InspectorOptions};
//! use quasar_ui::property::PropertyValue;
//! use quasar_ui::*;
//!
//! struct Engine { power: f64, turbo: bool }
//!
//! let fields = |engine: &Engine| vec![
//!     Field::new("power", "Power", PropertyValue::number(engine.power))
//!         .section("Engine").range(50.0, 400.0).default(PropertyValue::number(120.0)),
//!     Field::new("turbo", "Turbo", PropertyValue::Bool(engine.turbo)).section("Engine"),
//! ];
//! let mut engines = [Engine { power: 120.0, turbo: false }, Engine { power: 200.0, turbo: false }];
//!
//! let mut ui = Ui::new(Theme::modern());
//! let page = ui.add_root(Widget::Panel {
//!     layout: PanelLayout::default(),
//!     padding: Edges::ZERO,
//!     clip: true,
//!     scrollable: false,
//! }, LayoutItem::fill(), Layer::Normal, false);
//! let mut inspector = Inspector::new(InspectorOptions::default());
//! inspector.attach(&mut ui, page, LayoutItem::fill())?;
//! inspector.show(engines.iter().enumerate().map(|(i, engine)| (i, fields(engine))));
//! inspector.refresh(&mut ui)?;
//! assert!(inspector.field("power").unwrap().row.mixed[0]);
//!
//! // What `Inspector::handle` gives for each event of a frame.
//! let news = inspector.change("turbo", PropertyValue::Bool(true), true, &mut |_, _, _| Ok(()));
//! for news in news {
//!     if let InspectorEvent::Changed(edit) = news {
//!         for change in &edit.changes {
//!             if let ("turbo", PropertyValue::Bool(on)) = (edit.field.as_str(), &change.after) {
//!                 engines[change.object].turbo = *on;
//!             }
//!         }
//!         // Into the undo list: applying it takes the change back.
//!         let _undo = edit.inverse();
//!     }
//! }
//! assert!(engines.iter().all(|engine| engine.turbo));
//! # Ok::<(), UiError>(())
//! ```
use crate::property::{PropertyAsk, PropertyChange, PropertyGrid, PropertyRow, PropertyValue};
use crate::search::Search;
use crate::widget::*;
use crate::{Edges, TextStyle, Ui, UiResult};
use std::collections::{BTreeMap, BTreeSet};

/// A value of an object. Its id is [`PropertyRow::path`].
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    /// The heading it is under. Without one it comes before all headings.
    pub section: String,
    pub row: PropertyRow,
    /// Another value than this can be taken back to it. The inspector sets
    /// [`PropertyRow::modified`] from it.
    pub default: Option<PropertyValue>,
    /// More words that a search finds it by.
    pub keywords: String,
}

impl Field {
    pub fn new(id: impl Into<String>, label: impl Into<String>, value: PropertyValue) -> Self {
        Self {
            section: String::new(),
            row: PropertyRow::new(id, label, value),
            default: None,
            keywords: String::new(),
        }
    }

    pub fn section(mut self, section: impl Into<String>) -> Self {
        self.section = section.into();
        self
    }

    pub fn default(mut self, default: PropertyValue) -> Self {
        self.default = Some(default);
        self
    }

    /// The least and the most it can be, with a slider if both are finite.
    pub fn range(mut self, least: f64, most: f64) -> Self {
        self.row.range = Some((least, most));
        self
    }

    pub fn step(mut self, step: f64) -> Self {
        self.row.step = Some(step);
        self
    }

    /// What it is for, shown under the pointer.
    pub fn about(mut self, about: impl Into<String>) -> Self {
        self.row.about = Some(about.into());
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.row.enabled = enabled;
        self
    }

    pub fn keywords(mut self, keywords: impl Into<String>) -> Self {
        self.keywords = keywords.into();
        self
    }
}

/// What a change does to one object.
#[derive(Clone, Debug, PartialEq)]
pub struct Change<Id> {
    pub object: Id,
    pub before: PropertyValue,
    pub after: PropertyValue,
}

/// A change of one field in every object shown: one step to undo.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit<Id> {
    pub field: String,
    /// What the field is called, for a list of changes.
    pub label: String,
    pub changes: Vec<Change<Id>>,
}

impl<Id: Clone> Edit<Id> {
    /// The edit that takes this one back.
    pub fn inverse(&self) -> Self {
        let changes = self.changes.iter().map(|change| Change {
            object: change.object.clone(),
            before: change.after.clone(),
            after: change.before.clone(),
        });
        Self {
            field: self.field.clone(),
            label: self.label.clone(),
            changes: changes.collect(),
        }
    }
}

/// What the person did in an [`Inspector`]. It shows a change at once; the
/// program puts each [`Change::after`] in its own objects.
#[derive(Clone, Debug, PartialEq)]
pub enum InspectorEvent<Id> {
    /// A handle, a slider or a picker is held: show it, but don't save it.
    /// `before` is what it was when that began.
    Trying(Edit<Id>),
    /// The change is final.
    Changed(Edit<Id>),
    /// Escape ended what was tried: the values are back at what they were.
    Cancelled(Edit<Id>),
    /// The change was not a value for this field, or the program's check
    /// refused it. Nothing changed, and the row says why.
    Refused { field: String, problem: String },
    /// A button that the program answers: open a [`crate::ColorPicker`], or
    /// choose a file, then call [`Inspector::change`].
    Asked { field: String, ask: PropertyAsk },
}

/// Whether an object's field can have a value; `Err` says why not.
pub type Check<'a, Id> = dyn FnMut(&Id, &str, &PropertyValue) -> Result<(), String> + 'a;

/// How an [`Inspector`] looks. Sizes are in logical units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InspectorOptions {
    pub label_width: f32,
    pub row_height: f32,
    /// A search field at the top. Without it there is still
    /// [`Inspector::set_search`].
    pub search: bool,
}

impl Default for InspectorOptions {
    fn default() -> Self {
        Self {
            label_width: 120.0,
            row_height: 22.0,
            search: true,
        }
    }
}

/// A change under way.
#[derive(Clone, Debug)]
struct Held<Id> {
    field: String,
    before: Vec<(Id, PropertyValue)>,
}

#[derive(Clone, Debug)]
struct Heading {
    section: String,
    node: NodeId,
    open: bool,
}

#[derive(Clone, Copy, Debug)]
struct Nodes {
    search: Option<NodeId>,
    body: NodeId,
    empty: NodeId,
}

/// See the module docs.
#[derive(Clone, Debug)]
pub struct Inspector<Id> {
    options: InspectorOptions,
    objects: Vec<(Id, Vec<Field>)>,
    /// What all objects have, with what they have in common.
    fields: Vec<Field>,
    closed: BTreeSet<String>,
    linked: BTreeMap<String, bool>,
    search: String,
    refused: Option<(String, String)>,
    held: Option<Held<Id>>,
    /// The field that is typed in, and its text.
    typed: Option<(NodeId, String)>,
    /// The field whose text was refused.
    fixing: Option<NodeId>,
    nodes: Option<Nodes>,
    headings: Vec<Heading>,
    grids: Vec<PropertyGrid>,
    stale: bool,
    /// The rows were built for these objects, so text left in a field is
    /// about them.
    built: bool,
}

impl<Id: Clone + PartialEq> Inspector<Id> {
    pub fn new(options: InspectorOptions) -> Self {
        Self {
            options,
            objects: Vec::new(),
            fields: Vec::new(),
            closed: BTreeSet::new(),
            linked: BTreeMap::new(),
            search: String::new(),
            refused: None,
            held: None,
            typed: None,
            fixing: None,
            nodes: None,
            headings: Vec::new(),
            grids: Vec::new(),
            stale: true,
            built: false,
        }
    }

    /// Adds the inspector's nodes under `parent` and returns the outer one.
    pub fn attach(&mut self, ui: &mut Ui, parent: NodeId, item: LayoutItem) -> UiResult<NodeId> {
        let stack = |gap: f32, scrollable: bool| Widget::Panel {
            layout: PanelLayout::Stack {
                direction: StackDirection::Vertical,
                gap,
            },
            padding: Edges::ZERO,
            clip: true,
            scrollable,
        };
        let outer = ui.add_child(parent, stack(4.0, false), item)?;
        ui.set_style(outer, Some(NodeStyle::transparent()))?;
        let search = if self.options.search {
            let end = self.search.chars().count();
            let field = Widget::TextInput {
                text: self.search.clone(),
                placeholder: UiText::keyed("inspector.search", "Search"),
                cursor: end,
                anchor: end,
                max_len: 200,
                password: false,
                action: None,
            };
            let height = Length::Fixed(self.options.row_height);
            let field = ui.add_child(outer, field, LayoutItem::size(Length::Fill, height))?;
            ui.set_key(field, Some("inspector:search".into()))?;
            Some(field)
        } else {
            None
        };
        let body = ui.add_child(outer, stack(2.0, true), LayoutItem::fill())?;
        ui.set_style(body, Some(NodeStyle::transparent()))?;
        let empty = Widget::label(UiText::literal(""), TextStyle::Small);
        let empty = ui.add_child(body, empty, LayoutItem::auto())?;
        ui.set_text_color(empty, Some(ui.theme().dim_text))?;
        self.nodes = Some(Nodes {
            search,
            body,
            empty,
        });
        self.headings.clear();
        self.grids.clear();
        self.built = false;
        self.stale = true;
        Ok(outer)
    }

    /// Shows these objects with their fields. Call it again when a value
    /// changes: only what differs is touched, and what the person is typing
    /// stays. Fields keep the order of the first object.
    pub fn show(&mut self, objects: impl IntoIterator<Item = (Id, Vec<Field>)>) {
        let objects: Vec<_> = objects.into_iter().collect();
        if objects == self.objects {
            return;
        }
        let same = objects.iter().map(|(id, _)| id);
        if !same.eq(self.objects.iter().map(|(id, _)| id)) {
            // Other objects: what was under way was not about them.
            self.refused = None;
            self.held = None;
            self.typed = None;
            self.fixing = None;
            self.built = false;
        }
        self.objects = objects;
        self.merge();
    }

    pub fn objects(&self) -> impl Iterator<Item = &Id> {
        self.objects.iter().map(|(id, _)| id)
    }

    /// The fields that all objects have. Each has the value of the first
    /// object, and [`PropertyRow::mixed`] says where the others differ.
    pub fn fields(&self) -> &[Field] {
        &self.fields
    }

    pub fn field(&self, id: &str) -> Option<&Field> {
        self.fields.iter().find(|field| field.row.path == id)
    }

    /// The value of one object.
    pub fn value(&self, object: &Id, field: &str) -> Option<&PropertyValue> {
        let (_, fields) = self.objects.iter().find(|(id, _)| id == object)?;
        let field = fields.iter().find(|f| f.row.path == field)?;
        Some(&field.row.value)
    }

    fn merge(&mut self) {
        self.stale = true;
        self.fields.clear();
        let Some(((_, first), others)) = self.objects.split_first() else {
            return;
        };
        let others: Vec<BTreeMap<&str, &Field>> = (others.iter())
            .map(|(_, fields)| fields.iter().map(|f| (f.row.path.as_str(), f)).collect())
            .collect();
        'fields: for field in first {
            let mut out = field.clone();
            let row = &mut out.row;
            let changed = |f: &Field| f.default.as_ref().is_some_and(|d| *d != f.row.value);
            row.modified = changed(field);
            if let Some(linked) = &mut row.linked {
                *linked = self.linked.get(&row.path).copied().unwrap_or(*linked);
            }
            for fields in &others {
                let Some(other) = fields.get(row.path.as_str()) else {
                    continue 'fields;
                };
                if !row.value.same_kind(&other.row.value) {
                    continue 'fields;
                }
                row.modified |= changed(other);
                row.enabled &= other.row.enabled;
                differences(&row.value, &other.row.value, &mut row.mixed);
                row.range = match (row.range, other.row.range) {
                    (Some(a), Some(b)) => Some((a.0.max(b.0), a.1.min(b.1))),
                    (a, b) => a.or(b),
                };
            }
            if let Some((_, problem)) = self.refused.as_ref().filter(|(id, _)| *id == row.path) {
                row.problem = Some(problem.clone());
            }
            self.fields.push(out);
        }
    }

    pub fn search(&self) -> &str {
        &self.search
    }

    /// Shows only the fields whose name, section or keywords have all of
    /// these words. Closed sections with one of them show it too.
    pub fn set_search(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.stale |= text != self.search;
        self.search = text;
    }

    pub fn is_open(&self, section: &str) -> bool {
        !self.closed.contains(section)
    }

    pub fn set_open(&mut self, section: &str, open: bool) {
        self.stale |= if open {
            self.closed.remove(section)
        } else {
            self.closed.insert(section.to_owned())
        };
    }

    /// The sections that are closed, to keep for the next time.
    pub fn closed(&self) -> impl Iterator<Item = &str> {
        self.closed.iter().map(String::as_str)
    }

    /// The rows shown, section by section, to find a row's nodes.
    pub fn grids(&self) -> &[PropertyGrid] {
        &self.grids
    }

    fn grid_with(&self, field: &str) -> Option<&PropertyGrid> {
        let has = |grid: &&PropertyGrid| grid.rows().any(|row| row.path == field);
        self.grids.iter().find(has)
    }

    /// The node to edit a field with ([`PropertyGrid::editor_node`]).
    pub fn editor_node(&self, field: &str) -> Option<NodeId> {
        self.grid_with(field)?.editor_node(field)
    }

    /// Where the program builds the editor of a [`PropertyValue::Custom`]. It
    /// is empty after a [`refresh`](Self::refresh) that built the rows anew.
    pub fn custom_node(&self, field: &str) -> Option<NodeId> {
        self.grid_with(field)?.custom_node(field)
    }

    /// The heading of a section.
    pub fn heading_node(&self, section: &str) -> Option<NodeId> {
        let heading = self.headings.iter().find(|h| h.section == section)?;
        Some(heading.node)
    }

    /// The search field.
    pub fn search_node(&self) -> Option<NodeId> {
        self.nodes?.search
    }

    /// Whether something is held or typed that isn't final yet.
    pub fn is_editing(&self) -> bool {
        self.held.is_some() || self.typed.is_some()
    }

    /// Brings the nodes up to date. Returns whether to call [`Ui::layout`]
    /// again. Values are put in the rows that are there; other fields,
    /// sections or a search build them anew.
    pub fn refresh(&mut self, ui: &mut Ui) -> UiResult<bool> {
        let Some(nodes) = self.nodes else {
            return Ok(false);
        };
        if !std::mem::take(&mut self.stale) {
            return Ok(false);
        }
        if let Some(node) = nodes.search
            && let Some(node) = ui.node(node)
            && let Widget::TextInput { text, .. } = &node.widget
            && *text != self.search
        {
            ui.set_field_text(node.id, &self.search)?;
        }
        let search = Search::new(&self.search);
        let mut parts: Vec<(&str, Vec<PropertyRow>)> = Vec::new();
        for field in &self.fields {
            let row = &field.row;
            let about = format!("{} {} {}", row.label, field.section, field.keywords);
            if !search.matches(&about) {
                continue;
            }
            let part = match parts.iter().position(|(name, _)| *name == field.section) {
                Some(part) => part,
                None => {
                    // Those without a heading come first.
                    let at = if field.section.is_empty() {
                        0
                    } else {
                        parts.len()
                    };
                    parts.insert(at, (&field.section, Vec::new()));
                    at
                }
            };
            parts[part].1.push(row.clone());
        }
        let wanted: Vec<(&str, bool)> = (parts.iter())
            .filter(|(name, _)| !name.is_empty())
            .map(|(name, _)| (*name, !search.is_empty() || !self.closed.contains(*name)))
            .collect();
        let have = self.headings.iter().map(|h| (h.section.as_str(), h.open));
        if self.built && parts.len() == self.grids.len() && have.eq(wanted.iter().copied()) {
            let mut all = true;
            for (grid, (_, rows)) in self.grids.iter_mut().zip(&parts) {
                all &= grid.update(ui, rows)?;
            }
            if all {
                return Ok(true);
            }
        }

        // The focus finds its field again by its key, and so does the text.
        self.fixing = None;
        let typed = self.typed.take().and_then(|(id, text)| {
            let key = ui.key(id)?.to_owned();
            Some((key, text))
        });
        for id in ui
            .node(nodes.body)
            .map_or(Vec::new(), |n| n.children.clone())
        {
            if id != nodes.empty {
                ui.remove(id)?;
            }
        }
        self.headings.clear();
        let old = std::mem::take(&mut self.grids);
        let empty = match (self.objects.is_empty(), parts.is_empty()) {
            (true, _) => UiText::keyed("inspector.nothing", "Nothing is selected"),
            (_, true) if search.is_empty() => {
                UiText::keyed("inspector.no_fields", "Nothing to change here")
            }
            _ => UiText::keyed("inspector.not_found", "Nothing matches the search"),
        };
        ui.set_text(nodes.empty, empty)?;
        ui.set_visible(nodes.empty, parts.is_empty())?;
        let mut wanted = wanted.into_iter();
        for (section, rows) in &parts {
            let panel = Widget::Panel {
                layout: PanelLayout::Stack {
                    direction: StackDirection::Vertical,
                    gap: 2.0,
                },
                padding: Edges::ZERO,
                clip: true,
                scrollable: false,
            };
            let item = LayoutItem::size(Length::Fill, Length::Auto);
            let place = if section.is_empty() {
                ui.add_child(nodes.body, panel, item)?
            } else {
                let open = wanted.next().is_some_and(|(_, open)| open);
                let title = UiText::literal(*section);
                let (node, place) = ui.add_section(nodes.body, title, open, panel, item)?;
                ui.set_key(node, Some(format!("section:{section}")))?;
                self.headings.push(Heading {
                    section: (*section).to_owned(),
                    node,
                    open,
                });
                place
            };
            ui.set_style(place, Some(NodeStyle::transparent()))?;
            let (label, height) = (self.options.label_width, self.options.row_height);
            let mut grid = PropertyGrid::build(ui, place, rows.clone(), label, height)?;
            old.iter().for_each(|old| grid.carry_from(old));
            self.grids.push(grid);
        }
        if let Some((key, text)) = typed
            && let Some(id) = ui.node_with_key(&key)
        {
            ui.set_field_text(id, &text)?;
            ui.set_edited(id, true);
            self.typed = Some((id, text));
        }
        self.built = true;
        Ok(true)
    }

    /// Takes an event of [`Ui::update`]. `check` says whether an object's
    /// field can have a value, before anything changes; with several objects
    /// all of them have to.
    pub fn handle(
        &mut self,
        ui: &mut Ui,
        event: &UiEvent,
        check: &mut Check<'_, Id>,
    ) -> Vec<InspectorEvent<Id>> {
        match event {
            UiEvent::TextChanged { id, text } => {
                if self.search_node() == Some(*id) {
                    self.set_search(text.clone());
                } else if let Some(row) = self.grids.iter().find_map(|g| g.row_of_text(*id)) {
                    let path = row.path.clone();
                    self.typed = Some((*id, text.clone()));
                    self.fixing = None;
                    self.clear_refused(&path);
                }
                return Vec::new();
            }
            UiEvent::Changed {
                id,
                value: UiValue::Bool(open),
            } => {
                if let Some(heading) = self.headings.iter_mut().find(|h| h.node == *id) {
                    heading.open = *open;
                    let section = heading.section.clone();
                    if *open {
                        self.closed.remove(&section);
                    } else {
                        self.closed.insert(section);
                    }
                    return Vec::new();
                }
            }
            UiEvent::FocusChanged(to) => {
                // Leaving a field finishes it, as Enter does.
                if let Some((id, text)) = self.typed.take_if(|(id, _)| Some(*id) != *to) {
                    ui.set_edited(id, false);
                    let event = UiEvent::Submitted { id, text };
                    let news = self.take_grids(&event, check);
                    self.refused = None;
                    self.merge();
                    return news;
                }
                if let Some(id) = self.fixing.take() {
                    ui.set_edited(id, false);
                    self.refused = None;
                    self.merge();
                }
                return Vec::new();
            }
            UiEvent::Submitted { id, .. } => {
                if self.typed.take_if(|(typed, _)| typed == id).is_none() {
                    // Enter in a field that nobody typed in.
                    return Vec::new();
                }
                let news = self.take_grids(event, check);
                if let [InspectorEvent::Refused { .. }] = news.as_slice() {
                    // It stays to be corrected.
                    ui.set_edited(*id, true);
                    self.fixing = Some(*id);
                }
                self.stale = true;
                return news;
            }
            UiEvent::Cancelled => {
                let typed = self.typed.take().map(|(id, _)| id);
                if let Some(id) = typed.or(self.fixing.take()) {
                    ui.set_edited(id, false);
                }
                self.refused = None;
                for grid in &mut self.grids {
                    let _ = grid.handle(event);
                }
                self.merge();
                return self.cancel().into_iter().collect();
            }
            _ => {}
        }
        let asked = self.grids.iter().find_map(|grid| {
            let (row, ask) = grid.asked(event)?;
            Some((row.path.clone(), row.linked, ask))
        });
        let Some((field, linked, ask)) = asked else {
            return self.take_grids(event, check);
        };
        match ask {
            PropertyAsk::Reset => self.reset(&field, check),
            PropertyAsk::Link => {
                self.linked.insert(field, linked != Some(true));
                self.merge();
                Vec::new()
            }
            PropertyAsk::Color | PropertyAsk::File => vec![InspectorEvent::Asked { field, ask }],
        }
    }

    fn take_grids(
        &mut self,
        event: &UiEvent,
        check: &mut Check<'_, Id>,
    ) -> Vec<InspectorEvent<Id>> {
        let of_text = match event {
            UiEvent::Submitted { id, .. } => self.grids.iter().find_map(|g| g.row_of_text(*id)),
            _ => None,
        };
        let of_text = of_text.map(|row| row.path.clone());
        let change = self.grids.iter_mut().find_map(|grid| grid.handle(event));
        match (change, of_text) {
            (Some(Ok(change)), _) => self.apply_change(&change, check),
            (Some(Err(problem)), Some(field)) => self.refuse(field, problem),
            _ => Vec::new(),
        }
    }

    fn clear_refused(&mut self, field: &str) {
        if self.refused.take_if(|(id, _)| id == field).is_some() {
            self.merge();
        }
    }

    fn refuse(&mut self, field: String, problem: String) -> Vec<InspectorEvent<Id>> {
        self.refused = Some((field.clone(), problem.clone()));
        self.merge();
        vec![InspectorEvent::Refused { field, problem }]
    }

    /// Gives a field a value in all objects, as the person would: for an
    /// editor of the program's own, a colour picker or a chosen file. Until
    /// the `last` change it is only tried.
    pub fn change(
        &mut self,
        field: &str,
        value: PropertyValue,
        last: bool,
        check: &mut Check<'_, Id>,
    ) -> Vec<InspectorEvent<Id>> {
        self.apply_change(&PropertyChange::new(field, value, last), check)
    }

    /// Gives a field its default in all objects.
    pub fn reset(&mut self, field: &str, check: &mut Check<'_, Id>) -> Vec<InspectorEvent<Id>> {
        self.held = None;
        let defaults: Vec<_> = (self.objects.iter())
            .filter_map(|(id, fields)| {
                let field = fields.iter().find(|f| f.row.path == field)?;
                let (value, default) = (field.row.value.clone(), field.default.clone()?);
                Some((id.clone(), value, default))
            })
            .collect();
        self.make(field, defaults, true, check)
    }

    fn apply_change(
        &mut self,
        change: &PropertyChange,
        check: &mut Check<'_, Id>,
    ) -> Vec<InspectorEvent<Id>> {
        let Some(shown) = self.field(&change.path) else {
            return Vec::new();
        };
        if !shown.row.enabled || !shown.row.value.same_kind(&change.value) {
            return Vec::new();
        }
        let shown = shown.row.clone();
        let held = self.held.take_if(|held| held.field != change.path);
        let before = match (held, &self.held) {
            (None, Some(held)) => held.before.clone(),
            _ => self.values_of(&change.path),
        };
        let values = before.into_iter().map(|(id, before)| {
            let after = shown.changed(change, &before);
            (id, before, after)
        });
        let values = values.collect();
        self.make(&change.path, values, change.commit, check)
    }

    fn values_of(&self, field: &str) -> Vec<(Id, PropertyValue)> {
        let objects = self.objects.iter().filter_map(|(id, fields)| {
            let field = fields.iter().find(|f| f.row.path == field)?;
            Some((id.clone(), field.row.value.clone()))
        });
        objects.collect()
    }

    /// Checks and puts in place what each object had and gets.
    fn make(
        &mut self,
        field: &str,
        values: Vec<(Id, PropertyValue, PropertyValue)>,
        last: bool,
        check: &mut Check<'_, Id>,
    ) -> Vec<InspectorEvent<Id>> {
        let problem = (values.iter()).find_map(|(id, _, after)| check(id, field, after).err());
        if let Some(problem) = problem {
            // The last of them takes back what was tried before.
            let mut news: Vec<_> = last.then(|| self.cancel()).flatten().into_iter().collect();
            news.extend(self.refuse(field.to_owned(), problem));
            return news;
        }
        self.refused.take_if(|(id, _)| id == field);
        let mut edit = self.edit(field, values);
        self.apply(&edit);
        if !last {
            let before = edit.changes.iter();
            self.held = Some(Held {
                field: field.to_owned(),
                before: before
                    .map(|c| (c.object.clone(), c.before.clone()))
                    .collect(),
            });
            return vec![InspectorEvent::Trying(edit)];
        }
        let tried = self.held.take().is_some();
        if edit
            .changes
            .iter()
            .any(|change| change.before != change.after)
        {
            edit.changes.retain(|change| change.before != change.after);
            return vec![InspectorEvent::Changed(edit)];
        }
        // It ended where it began.
        Vec::from_iter(tried.then_some(InspectorEvent::Cancelled(edit)))
    }

    fn edit(&self, field: &str, values: Vec<(Id, PropertyValue, PropertyValue)>) -> Edit<Id> {
        let changes = values.into_iter().map(|(object, before, after)| Change {
            object,
            before,
            after,
        });
        Edit {
            field: field.to_owned(),
            label: (self.field(field)).map_or(String::new(), |f| f.row.label.clone()),
            changes: changes.collect(),
        }
    }

    /// Takes back what is only tried, such as when a colour picker closes
    /// without an answer.
    pub fn cancel(&mut self) -> Option<InspectorEvent<Id>> {
        let held = self.held.take()?;
        let now = self.values_of(&held.field);
        let values: Vec<_> = (held.before.into_iter().zip(now))
            .map(|((id, before), (_, now))| (id, now, before))
            .collect();
        let edit = self.edit(&held.field, values);
        self.apply(&edit);
        Some(InspectorEvent::Cancelled(edit))
    }

    /// Puts [`Change::after`] in the objects shown, such as for an undo. The
    /// person's own changes are there already.
    pub fn apply(&mut self, edit: &Edit<Id>) {
        for (place, change) in edit.changes.iter().enumerate() {
            // Mostly all objects, in their order.
            let here = self
                .objects
                .get(place)
                .is_some_and(|(id, _)| *id == change.object);
            let place = if here {
                Some(place)
            } else {
                self.objects.iter().position(|(id, _)| *id == change.object)
            };
            let Some((_, fields)) = place.map(|place| &mut self.objects[place]) else {
                continue;
            };
            if let Some(field) = fields.iter_mut().find(|f| f.row.path == edit.field) {
                field.row.value.clone_from(&change.after);
            }
        }
        self.merge();
    }
}

/// Marks in `mixed` where two values of one kind differ.
fn differences(a: &PropertyValue, b: &PropertyValue, mixed: &mut Vec<bool>) {
    if let (PropertyValue::Numbers { values: a, .. }, PropertyValue::Numbers { values: b, .. }) =
        (a, b)
    {
        mixed.resize(a.len(), false);
        for ((a, b), mixed) in a.iter().zip(b).zip(mixed) {
            *mixed |= a != b;
        }
        return;
    }
    let same = match (a, b) {
        (PropertyValue::Number { value: a, .. }, PropertyValue::Number { value: b, .. }) => a == b,
        (PropertyValue::Choice { selected: a, .. }, PropertyValue::Choice { selected: b, .. }) => {
            a == b
        }
        _ => a == b,
    };
    mixed.resize(1, false);
    mixed[0] |= !same;
}
