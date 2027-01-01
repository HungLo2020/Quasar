//! A browser of the program's own records: parts to pick from, files of a
//! catalogue, components to add.
//!
//! The program gives [`Record`]s; what they are is its own affair. A
//! [`Browser`] searches them (a name that starts with what is typed comes
//! first), shows one category or all, sorts and groups them, and lets the
//! person select, open and drag them on a [`DataList`], so ten thousand cost
//! as little as ten. Buttons below act on what is selected.
//!
//! Each frame, after [`Ui::update`]: give every event to
//! [`Browser::handle`], then call [`Browser::refresh`], and [`Ui::layout`]
//! once more if it says so.
//!
//! ```
//! use quasar_ui::browser::{Browser, BrowserEvent, BrowserOptions, Record};
//! use quasar_ui::data_list::ListOptions;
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
//! let mut parts = Browser::<u32>::new(BrowserOptions {
//!     actions: vec![("fit".into(), UiText::literal("Fit"))],
//!     ..BrowserOptions::new(ListOptions::multiple(22.0))
//! });
//! parts.set_records([
//!     Record::new(1, "Steel wheel").category("Wheels").detail("18 kg"),
//!     Record::new(2, "Spare wheel").category("Wheels").detail("9 kg"),
//!     Record::new(3, "Diesel").category("Engines").keywords("motor"),
//! ]);
//! parts.attach(&mut ui, page, LayoutItem::fill())?;
//!
//! parts.set_search("motor");
//! assert_eq!(parts.shown().collect::<Vec<_>>(), [&3]);
//! parts.select([3]);
//! parts.refresh(&mut ui)?;
//! // For each event of a frame:
//! # let event = UiEvent::Cancelled;
//! for news in parts.handle(&ui, &event) {
//!     if let BrowserEvent::Action { action, ids } = news {
//!         println!("{action} {ids:?}");
//!     }
//! }
//! # Ok::<(), UiError>(())
//! ```
use crate::data_list::{DataList, ListEvent, ListOptions, RowView};
use crate::search::Search;
use crate::selection::SelectHow;
use crate::widget::*;
use crate::{Align, Edges, Icon, TextStyle, Ui, UiResult, Vec2};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// Something to find in a [`Browser`].
#[derive(Clone, Debug, PartialEq)]
pub struct Record<Id> {
    pub id: Id,
    pub label: String,
    pub icon: Option<Icon>,
    /// The heading it is under, and what the person can choose to see only.
    pub category: String,
    /// Shown at the end of its row, for example its size.
    pub detail: String,
    /// More words that a search finds it by.
    pub keywords: String,
    /// One that isn't is shown, but can't be selected.
    pub enabled: bool,
}

impl<Id> Record<Id> {
    pub fn new(id: Id, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            icon: None,
            category: String::new(),
            detail: String::new(),
            keywords: String::new(),
            enabled: true,
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn category(mut self, category: impl Into<String>) -> Self {
        self.category = category.into();
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }

    pub fn keywords(mut self, keywords: impl Into<String>) -> Self {
        self.keywords = keywords.into();
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// How a [`Browser`] looks and works.
#[derive(Clone, Debug, PartialEq)]
pub struct BrowserOptions {
    /// The height of rows, how many can be selected, and whether they can be
    /// dragged.
    pub list: ListOptions,
    /// A search field at the top. Without it there is still
    /// [`Browser::set_search`].
    pub search: bool,
    /// A choice of categories beside it.
    pub categories: bool,
    /// Headings between the categories, unless there is a search.
    pub grouped: bool,
    /// Buttons below the list, by an id of the program's own
    /// ([`BrowserEvent::Action`]).
    pub actions: Vec<(String, UiText)>,
}

impl BrowserOptions {
    pub fn new(list: ListOptions) -> Self {
        Self {
            list,
            search: true,
            categories: true,
            grouped: true,
            actions: Vec::new(),
        }
    }
}

/// What the person did in a [`Browser`].
#[derive(Clone, Debug, PartialEq)]
pub enum BrowserEvent<Id> {
    /// Something else is selected now ([`Browser::selected`]).
    Selected,
    /// A double-click, or Enter, also in the search field.
    Opened(Id),
    /// A button below the list, with what is selected.
    Action { action: String, ids: Vec<Id> },
    /// The secondary button went down at `at`, on a record or beside them.
    Menu { id: Option<Id>, at: Vec2 },
    /// These are dragged, with the pointer at `at` in physical pixels.
    Dragging { ids: Vec<Id>, at: Vec2 },
    /// They were let go there. Where that is, is for the program to say.
    Dropped { ids: Vec<Id>, at: Vec2 },
    /// Escape ended the drag, or none of the dragged records are left.
    DragCancelled,
}

/// A row: a heading, or a record by its id.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum BrowserRow<Id> {
    Heading(String),
    Record(Id),
}

type Filter<Id> = Box<dyn Fn(&Record<Id>) -> bool + Send + Sync>;
type Compare<Id> = Box<dyn Fn(&Record<Id>, &Record<Id>) -> Ordering + Send + Sync>;

#[derive(Clone, Debug, Default)]
struct Nodes {
    outer: Option<NodeId>,
    search: Option<NodeId>,
    category: Option<NodeId>,
    empty: Option<NodeId>,
    actions: Vec<NodeId>,
    /// "3 of 40 selected", beside the actions.
    count: Option<NodeId>,
}

/// See the module docs. Every record needs an id of its own.
pub struct Browser<Id> {
    options: BrowserOptions,
    records: Vec<Record<Id>>,
    places: BTreeMap<Id, usize>,
    categories: Vec<String>,
    list: DataList<BrowserRow<Id>>,
    search: String,
    category: Option<String>,
    filter: Option<Filter<Id>>,
    order: Option<Compare<Id>>,
    shown: usize,
    nodes: Nodes,
    /// What is shown has to be worked out again.
    stale: bool,
    /// The nodes around the list have to be brought up to date.
    dirty: bool,
}

impl<Id: std::fmt::Debug> std::fmt::Debug for Browser<Id> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Browser")
            .field("options", &self.options)
            .field("records", &self.records.len())
            .field("search", &self.search)
            .field("category", &self.category)
            .field("list", &self.list)
            .finish_non_exhaustive()
    }
}

impl<Id: Clone + Ord> Browser<Id> {
    pub fn new(options: BrowserOptions) -> Self {
        Self {
            list: DataList::new(options.list.clone()),
            options,
            records: Vec::new(),
            places: BTreeMap::new(),
            categories: Vec::new(),
            search: String::new(),
            category: None,
            filter: None,
            order: None,
            shown: 0,
            nodes: Nodes::default(),
            stale: true,
            dirty: true,
        }
    }

    pub fn options(&self) -> &BrowserOptions {
        &self.options
    }

    /// Adds the browser's nodes under `parent` and returns the outer one.
    pub fn attach(&mut self, ui: &mut Ui, parent: NodeId, item: LayoutItem) -> UiResult<NodeId> {
        let stack = |direction: StackDirection| Widget::Panel {
            layout: PanelLayout::Stack {
                direction,
                gap: 4.0,
            },
            padding: Edges::ZERO,
            clip: true,
            scrollable: false,
        };
        let height = Length::Fixed(ui.theme().row_height);
        let line = LayoutItem::size(Length::Fill, height);
        let outer = ui.add_child(parent, stack(StackDirection::Vertical), item)?;
        ui.set_style(outer, Some(NodeStyle::transparent()))?;
        let mut nodes = Nodes {
            outer: Some(outer),
            ..Nodes::default()
        };
        if self.options.search || self.options.categories {
            let top = ui.add_child(outer, stack(StackDirection::Horizontal), line)?;
            ui.set_style(top, Some(NodeStyle::transparent()))?;
            if self.options.search {
                let field = Widget::TextInput {
                    text: String::new(),
                    placeholder: UiText::keyed("browser.search", "Search"),
                    cursor: 0,
                    anchor: 0,
                    max_len: 200,
                    password: false,
                    action: None,
                };
                let field = ui.add_child(top, field, line)?;
                ui.set_field_text(field, &self.search)?;
                nodes.search = Some(field);
            }
            if self.options.categories {
                let choice = Widget::Select {
                    label: UiText::literal(""),
                    options: Vec::new(),
                    selected: 0,
                    action: None,
                };
                let choice = ui.add_child(top, choice, line)?;
                ui.set_access_name(choice, Some("Category".into()))?;
                nodes.category = Some(choice);
            }
        }
        let empty = Widget::label(UiText::literal(""), TextStyle::Small);
        let empty = ui.add_child(outer, empty, LayoutItem::auto())?;
        ui.set_text_color(empty, Some(ui.theme().dim_text))?;
        nodes.empty = Some(empty);
        self.list.attach(ui, outer, LayoutItem::fill())?;
        if !self.options.actions.is_empty() {
            let bar = ui.add_child(outer, stack(StackDirection::Horizontal), line)?;
            ui.set_style(bar, Some(NodeStyle::transparent()))?;
            let count = Widget::label(UiText::literal(""), TextStyle::Small);
            let count = ui.add_child(bar, count, line)?;
            ui.set_text_color(count, Some(ui.theme().dim_text))?;
            nodes.count = Some(count);
            for (_, text) in &self.options.actions {
                let button = Widget::Button {
                    text: text.clone(),
                    action: None,
                };
                let button = ui.add_child(bar, button, LayoutItem::size(Length::Auto, height))?;
                nodes.actions.push(button);
            }
        }
        self.nodes = nodes;
        self.dirty = true;
        Ok(outer)
    }

    /// Replaces the records. The same ids stay selected, and what the person
    /// is looking at keeps its place; what is gone is no longer selected or
    /// dragged.
    pub fn set_records(&mut self, records: impl IntoIterator<Item = Record<Id>>) {
        let old = std::mem::take(&mut self.records);
        self.records = records.into_iter().collect();
        let places = (self.records.iter().enumerate()).map(|(i, record)| (record.id.clone(), i));
        let before = std::mem::replace(&mut self.places, places.collect());
        for (id, _) in self
            .list
            .built_rows()
            .map(|(id, node)| (id.clone(), node))
            .collect::<Vec<_>>()
        {
            if let BrowserRow::Record(key) = &id
                && before.get(key).map(|i| &old[*i]) != self.record(key)
            {
                self.list.touch(&id);
            }
        }
        let places = &self.places;
        self.list.forget(|row| match row {
            BrowserRow::Heading(_) => false,
            BrowserRow::Record(id) => places.contains_key(id),
        });
        let mut seen = BTreeSet::new();
        let new = |record: &&Record<Id>| !record.category.is_empty();
        self.categories = (self.records.iter().filter(new))
            .filter(|record| seen.insert(record.category.as_str()))
            .map(|record| record.category.clone())
            .collect();
        let off = self.records.iter().filter(|record| !record.enabled);
        let off = off.map(|record| BrowserRow::Record(record.id.clone()));
        let headings = self.categories.iter().cloned().map(BrowserRow::Heading);
        self.list
            .set_disabled(off.chain(headings).collect::<Vec<_>>());
        if self
            .category
            .as_ref()
            .is_some_and(|c| !self.categories.contains(c))
        {
            self.category = None;
        }
        self.stale = true;
    }

    /// Changes one record, or adds it at the end.
    pub fn set_record(&mut self, record: Record<Id>) {
        let same =
            |old: &Record<Id>| old.category == record.category && old.enabled == record.enabled;
        match self.places.get(&record.id) {
            Some(place) if same(&self.records[*place]) => {
                self.list.touch(&BrowserRow::Record(record.id.clone()));
                self.records[*place] = record;
                self.stale = true;
            }
            place => {
                let mut records = self.records.clone();
                match place {
                    Some(place) => records[*place] = record,
                    None => records.push(record),
                }
                self.set_records(records);
            }
        }
    }

    pub fn records(&self) -> &[Record<Id>] {
        &self.records
    }

    pub fn record(&self, id: &Id) -> Option<&Record<Id>> {
        self.records.get(*self.places.get(id)?)
    }

    /// The categories, in the order in which the records name them.
    pub fn categories(&self) -> &[String] {
        &self.categories
    }

    pub fn search(&self) -> &str {
        &self.search
    }

    /// Shows only records with all of these words in the label, the category
    /// or the keywords; the best ones first.
    pub fn set_search(&mut self, text: impl Into<String>) {
        let text = text.into();
        if text != self.search {
            self.search = text;
            self.stale = true;
            self.update();
            // The best are at the top.
            self.list.set_scroll(0.0);
        }
    }

    pub fn category(&self) -> Option<&str> {
        self.category.as_deref()
    }

    /// Shows one category, or all.
    pub fn set_category(&mut self, category: Option<&str>) {
        if self.category() != category {
            self.category = category.map(str::to_owned);
            self.stale = true;
            self.update();
            self.list.set_scroll(0.0);
        }
    }

    /// Shows only the records that `keep` says yes to, besides the search and
    /// the category. Call it again when its answers change.
    pub fn set_filter(
        &mut self,
        keep: Option<impl Fn(&Record<Id>) -> bool + Send + Sync + 'static>,
    ) {
        self.filter = keep.map(|keep| Box::new(keep) as Filter<Id>);
        self.stale = true;
    }

    /// The order within a category, and of equally good matches. `None` is
    /// the order in which the records were given.
    pub fn set_order(
        &mut self,
        order: Option<impl Fn(&Record<Id>, &Record<Id>) -> Ordering + Send + Sync + 'static>,
    ) {
        self.order = order.map(|order| Box::new(order) as Compare<Id>);
        self.stale = true;
    }

    pub fn set_grouped(&mut self, grouped: bool) {
        self.stale |= self.options.grouped != grouped;
        self.options.grouped = grouped;
    }

    /// Works out what is shown.
    fn update(&mut self) {
        if !std::mem::take(&mut self.stale) {
            return;
        }
        self.dirty = true;
        let search = Search::new(&self.search);
        let mut found: Vec<(u32, usize)> = Vec::new();
        for (place, record) in self.records.iter().enumerate() {
            let wanted =
                (self.category.as_ref()).is_none_or(|category| record.category == *category);
            if !wanted || self.filter.as_ref().is_some_and(|keep| !keep(record)) {
                continue;
            }
            if search.is_empty() {
                found.push((0, place));
                continue;
            }
            let texts = [&*record.label, &record.category, &record.keywords];
            // Words can be in several of them.
            let rank = search.best(texts).or_else(|| {
                let all = texts.join(" ");
                search.matches(&all).then_some(texts.len() as u32 * 2)
            });
            found.extend(rank.map(|rank| (rank, place)));
        }
        let grouped = self.options.grouped && search.is_empty() && self.category.is_none();
        if grouped {
            let rank: BTreeMap<&str, u32> = (self.categories.iter().zip(1..))
                .map(|(name, rank)| (name.as_str(), rank))
                .collect();
            for (group, place) in &mut found {
                // Those without a category come first, without a heading.
                *group = rank
                    .get(self.records[*place].category.as_str())
                    .map_or(0, |r| *r);
            }
        }
        let records = &self.records;
        match &self.order {
            Some(order) => found
                .sort_by(|a, b| (a.0.cmp(&b.0)).then_with(|| order(&records[a.1], &records[b.1]))),
            None => found.sort_by_key(|(rank, _)| *rank),
        }
        self.shown = found.len();
        let mut rows = Vec::with_capacity(found.len());
        let mut last = 0;
        for (rank, place) in found {
            let record = &records[place];
            if grouped && rank != last {
                rows.push(BrowserRow::Heading(record.category.clone()));
                last = rank;
            }
            rows.push(BrowserRow::Record(record.id.clone()));
        }
        self.list.set_rows(rows);
    }

    /// What is shown, from the top down.
    pub fn shown(&mut self) -> impl Iterator<Item = &Id> {
        self.update();
        self.list.rows().iter().filter_map(of_record)
    }

    /// The selected ids in no special order, also those that a search or a
    /// category hides.
    pub fn selected(&self) -> impl Iterator<Item = &Id> {
        self.list.selection().iter().filter_map(of_record)
    }

    pub fn is_selected(&self, id: &Id) -> bool {
        (self.list.selection()).contains(&BrowserRow::Record(id.clone()))
    }

    /// The one to show details of: the last that was selected.
    pub fn main(&self) -> Option<&Record<Id>> {
        self.record(self.list.selection().main().and_then(of_record)?)
    }

    /// Selects these instead of what was, and brings the last into view.
    pub fn select(&mut self, ids: impl IntoIterator<Item = Id>) {
        let ids: Vec<_> = ids.into_iter().map(BrowserRow::Record).collect();
        if let Some(last) = ids.last() {
            self.update();
            self.list.reveal(last.clone());
        }
        self.list.selection_mut().set(ids);
        self.dirty = true;
    }

    /// The node with everything in it.
    pub fn node(&self) -> Option<NodeId> {
        self.nodes.outer
    }

    /// The list, to give it the focus.
    pub fn list_node(&self) -> Option<NodeId> {
        self.list.node()
    }

    pub fn search_node(&self) -> Option<NodeId> {
        self.nodes.search
    }

    pub fn category_node(&self) -> Option<NodeId> {
        self.nodes.category
    }

    /// The button of an action.
    pub fn action_node(&self, action: &str) -> Option<NodeId> {
        let place = self
            .options
            .actions
            .iter()
            .position(|(id, _)| id == action)?;
        self.nodes.actions.get(place).copied()
    }

    /// The node of a record's row, if it is in view.
    pub fn row_node(&self, id: &Id) -> Option<NodeId> {
        self.list.row_node(&BrowserRow::Record(id.clone()))
    }

    /// How many rows have nodes.
    pub fn built_rows(&self) -> usize {
        self.list.built_rows().count()
    }

    /// Fills all rows in view again at the next refresh.
    pub fn touch_all(&mut self) {
        self.list.touch_all();
    }

    /// Brings the nodes up to date, with the icon, the label and the detail
    /// in each row. Returns whether to call [`Ui::layout`] again.
    pub fn refresh(&mut self, ui: &mut Ui) -> UiResult<bool> {
        self.refresh_with(ui, |ui, row, record, _| {
            if let Some(icon) = &record.icon {
                let room = LayoutItem::size(Length::Fixed(icon.size), Length::Fill);
                let picture = Widget::label(UiText::literal(""), TextStyle::Body);
                let picture = ui.add_child(row, picture, room)?;
                ui.set_icon(picture, Some(icon.clone()))?;
            }
            let label =
                Widget::shortened_label(UiText::literal(record.label.clone()), TextStyle::Body, 1);
            let label = ui.add_child(row, label, middle(Length::Fill))?;
            let dim = ui.theme().dim_text;
            if !record.enabled {
                ui.set_text_color(label, Some(ui.theme().disabled))?;
            }
            if !record.detail.is_empty() {
                let text = UiText::literal(record.detail.clone());
                let detail = Widget::label(text, TextStyle::Small);
                let detail = ui.add_child(row, detail, middle(Length::Auto))?;
                ui.set_text_color(detail, Some(dim))?;
            }
            Ok(())
        })
    }

    /// Like [`refresh`](Self::refresh), but the program fills the rows of
    /// records itself: a stack from left to right for each.
    pub fn refresh_with(
        &mut self,
        ui: &mut Ui,
        mut fill: impl FnMut(&mut Ui, NodeId, &Record<Id>, bool) -> UiResult<()>,
    ) -> UiResult<bool> {
        self.update();
        let changed = std::mem::take(&mut self.dirty) && self.nodes.outer.is_some();
        if changed {
            self.show_around(ui)?;
        }
        let (records, places) = (&self.records, &self.places);
        let moved = self
            .list
            .refresh(ui, |ui, row, view: RowView<'_, _>| match view.id {
                BrowserRow::Heading(name) => {
                    let text = UiText::literal(name.clone());
                    let label = Widget::label(text, TextStyle::Small);
                    let label = ui.add_child(row, label, middle(Length::Fill))?;
                    ui.set_text_color(label, Some(ui.theme().dim_text))
                }
                BrowserRow::Record(id) => match places.get(id) {
                    Some(place) => fill(ui, row, &records[*place], view.selected),
                    None => Ok(()),
                },
            })?;
        Ok(changed || moved)
    }

    /// What is around the list.
    fn show_around(&mut self, ui: &mut Ui) -> UiResult<()> {
        if let Some(id) = self.nodes.search
            && let Some(node) = ui.node(id)
            && let Widget::TextInput { text, .. } = &node.widget
            && *text != self.search
        {
            ui.set_field_text(id, &self.search)?;
        }
        if let Some(id) = self.nodes.category {
            let all = UiText::keyed("browser.all", "All categories");
            let names = self.categories.iter().map(UiText::literal);
            let names: Vec<UiText> = std::iter::once(all).chain(names).collect();
            let chosen = self.category.as_ref();
            let chosen = chosen.and_then(|name| self.categories.iter().position(|c| c == name));
            if let Widget::Select {
                options, selected, ..
            } = &mut ui.node_mut(id)?.widget
            {
                *options = names;
                *selected = chosen.map_or(0, |place| place + 1);
            }
        }
        if let Some(empty) = self.nodes.empty {
            let text = if self.records.is_empty() {
                UiText::keyed("browser.nothing", "Nothing here yet")
            } else {
                UiText::keyed("browser.not_found", "Nothing found")
            };
            ui.set_text(empty, text)?;
            ui.set_visible(empty, self.shown == 0)?;
        }
        let selected = self.list.selection().len();
        for button in &self.nodes.actions {
            ui.set_enabled(*button, selected > 0)?;
        }
        if let Some(count) = self.nodes.count {
            ui.set_text(
                count,
                UiText::literal(format!("{selected} / {}", self.shown)),
            )?;
        }
        Ok(())
    }

    /// Takes an event of [`Ui::update`].
    pub fn handle(&mut self, ui: &Ui, event: &UiEvent) -> Vec<BrowserEvent<Id>> {
        let id = match event {
            UiEvent::TextChanged { id, .. }
            | UiEvent::Submitted { id, .. }
            | UiEvent::Changed { id, .. } => Some(*id),
            _ => None,
        };
        if id.is_some() && id == self.nodes.search {
            match event {
                UiEvent::TextChanged { text, .. } => self.set_search(text.clone()),
                UiEvent::Submitted { .. } => {
                    // Enter takes what is selected, or the best one that is on.
                    self.update();
                    let rows = self.list.rows();
                    let here = self
                        .list
                        .selection()
                        .main()
                        .filter(|row| rows.contains(row) && self.list.is_enabled(row));
                    let mut best = rows.iter();
                    let best =
                        best.find(|row| of_record(row).is_some() && self.list.is_enabled(row));
                    let Some(id) = here.or(best).and_then(of_record).cloned() else {
                        return Vec::new();
                    };
                    if self.is_selected(&id) {
                        return vec![BrowserEvent::Opened(id)];
                    }
                    let row = self.list.row_of(&BrowserRow::Record(id.clone()));
                    self.list.go_to_row(row.unwrap_or(0), SelectHow::Only);
                    self.dirty = true;
                    return vec![BrowserEvent::Selected, BrowserEvent::Opened(id)];
                }
                _ => {}
            }
            return Vec::new();
        }
        if let UiEvent::Changed {
            value: UiValue::UInt(place),
            ..
        } = event
            && id == self.nodes.category
        {
            let name = (*place as usize).checked_sub(1);
            let name = name.and_then(|place| self.categories.get(place)).cloned();
            self.set_category(name.as_deref());
            return Vec::new();
        }
        let pressed = |button: NodeId| match event {
            UiEvent::Activated { id } => *id == button,
            _ => false,
        };
        if let Some(place) = self.nodes.actions.iter().position(|b| pressed(*b)) {
            let ids: Vec<Id> = self.selected().cloned().collect();
            let (action, _) = &self.options.actions[place];
            return vec![BrowserEvent::Action {
                action: action.clone(),
                ids,
            }];
        }
        let news = self.list.handle(ui, event);
        let ids = |rows: Vec<BrowserRow<Id>>| -> Vec<Id> {
            rows.iter().filter_map(of_record).cloned().collect()
        };
        let mut out = Vec::new();
        for news in news {
            out.push(match news {
                ListEvent::Selected => {
                    self.dirty = true;
                    BrowserEvent::Selected
                }
                ListEvent::Opened(BrowserRow::Record(id)) => BrowserEvent::Opened(id),
                ListEvent::Menu { id, at } => BrowserEvent::Menu {
                    id: id.as_ref().and_then(of_record).cloned(),
                    at,
                },
                ListEvent::Dragging { at, .. } => BrowserEvent::Dragging {
                    ids: ids(self.list.dragged()),
                    at,
                },
                ListEvent::Dropped { at, .. } => BrowserEvent::Dropped {
                    ids: ids(self.list.dragged()),
                    at,
                },
                ListEvent::DragCancelled => BrowserEvent::DragCancelled,
                ListEvent::Opened(_) | ListEvent::Fold { .. } => continue,
            });
        }
        // Rows have no order here that a drop could change.
        self.list.show_drop(None);
        out
    }
}

fn of_record<Id>(row: &BrowserRow<Id>) -> Option<&Id> {
    match row {
        BrowserRow::Record(id) => Some(id),
        BrowserRow::Heading(_) => None,
    }
}

fn middle(width: Length) -> LayoutItem {
    LayoutItem::size(width, Length::Auto).with_align(Align::Center)
}
