//! The whole workshop without a window: the shop, the vehicle and the
//! inspector side by side, and an undo list.
use crate::parts::{Kind, Part, catalogue};
use crate::vehicle::Vehicle;
use quasar_ui::browser::{Browser, BrowserEvent, BrowserOptions, Record};
use quasar_ui::color_picker::{ColorPicker, shown};
use quasar_ui::data_list::ListOptions;
use quasar_ui::inspector::{Edit, Inspector, InspectorEvent, InspectorOptions};
use quasar_ui::property::{PropertyAsk, PropertyValue};
use quasar_ui::split::{Pane, Panes, SplitEvent, SplitPanes, SplitState};
use quasar_ui::tree::{Tree, TreeEvent, TreeList};
use quasar_ui::*;
use serde::{Deserialize, Serialize};

/// The kind of the widget that the program draws the vehicle in.
const PLAN: u64 = 1;
/// Pixels for each metre of the plan, at a scale of 1.
const METRE: f32 = 70.0;

const UNDO: ActionId = ActionId::new(1);
const REDO: ActionId = ActionId::new(2);
const REMOVE: ActionId = ActionId::new(3);
const PANES: ActionId = ActionId::new(4);
const PICKED: ActionId = ActionId::new(5);

/// What is kept between two visits.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Saved {
    pub vehicle: Option<Vehicle>,
    pub panes: SplitState,
}

/// A step to undo.
#[derive(Clone, Debug)]
enum Step {
    /// Values of pieces.
    Edit(Edit<u32>),
    /// Pieces came, went or moved: how the vehicle was.
    Pieces(Vehicle),
}

/// A shape of the plan, in the pixels of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub rect: Rect,
    pub color: Color,
    pub selected: bool,
}

pub struct App {
    ui: Ui,
    pub parts: Vec<Part>,
    pub vehicle: Vehicle,
    pub status: String,
    pub quit: bool,
    panes: SplitPanes,
    shop: Browser<u32>,
    tree: TreeList<u32>,
    inspector: Inspector<u32>,
    /// Open for the field with this id.
    picker: Option<(ColorPicker, NodeId)>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    plan: NodeId,
    totals: NodeId,
    status_line: NodeId,
}

fn stack(direction: StackDirection, gap: f32, padding: f32) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack { direction, gap },
        padding: Edges::all(padding),
        clip: true,
        scrollable: false,
    }
}

fn button(text: &str, action: ActionId) -> Widget {
    Widget::Button {
        text: UiText::literal(text),
        action: Some(action),
    }
}

fn layout() -> Panes {
    Panes::row([
        Pane::fixed("shop", 330.0).at_least(180.0).foldable(),
        Pane::share("vehicle", 1.0)
            .at_least(200.0)
            .with(Panes::column([
                Pane::share("pieces", 1.0).at_least(90.0),
                Pane::share("plan", 1.0).at_least(60.0).foldable(),
            ])),
        Pane::fixed("piece", 340.0).at_least(220.0).foldable(),
    ])
}

impl App {
    pub fn new(saved: Saved) -> UiResult<Self> {
        let parts = catalogue();
        let vehicle = saved.vehicle.unwrap_or_else(|| Vehicle::buggy(&parts));
        let mut ui = Ui::new(Theme {
            scroll_bar: 8.0,
            ..Theme::modern()
        });
        let fill = LayoutItem::fill();
        let page = stack(StackDirection::Vertical, 6.0, 8.0);
        let page = ui.add_root(page, fill, Layer::Normal, false);
        let line = LayoutItem::size(Length::Fill, Length::Fixed(28.0));

        let high = LayoutItem::size(Length::Fill, Length::Fixed(34.0));
        let top = ui.add_child(page, stack(StackDirection::Horizontal, 6.0, 0.0), high)?;
        let title = Widget::label(UiText::literal("Workshop"), TextStyle::Heading);
        ui.add_child(top, title, fill)?;
        for (text, icon, action) in [
            ("Undo", "undo", UNDO),
            ("Redo", "redo", REDO),
            ("Remove", "delete", REMOVE),
            ("Reset panes", "refresh", PANES),
        ] {
            let item = LayoutItem::size(Length::Auto, Length::Fill);
            let id = ui.add_child(top, button(text, action), item)?;
            ui.set_icon(id, Some(Icon::new(icon)))?;
        }

        let mut panes = SplitPanes::new(layout());
        panes.set_state(&saved.panes);
        panes.attach(&mut ui, page, fill)?;
        let room = |ui: &mut Ui, name: &str, title: &str| -> UiResult<NodeId> {
            let pane = panes.pane(name).expect("a pane of the layout");
            let body = ui.add_child(pane, stack(StackDirection::Vertical, 6.0, 8.0), fill)?;
            let style = NodeStyle::filled(ui.theme().panel).with_radius(6.0);
            ui.set_style(body, Some(style))?;
            let text = Widget::label(UiText::literal(title), TextStyle::Small);
            let text = ui.add_child(body, text, LayoutItem::size(Length::Fill, Length::Auto))?;
            ui.set_text_color(text, Some(ui.theme().dim_text))?;
            Ok(body)
        };

        let place = room(&mut ui, "shop", "Parts")?;
        let mut shop = Browser::new(BrowserOptions {
            actions: vec![("fit".into(), UiText::literal("Fit"))],
            ..BrowserOptions::new(ListOptions::multiple(24.0).with_drag())
        });
        shop.set_records(parts.iter().map(|part| {
            let power = match part.power {
                0.0 => String::new(),
                power => format!("{power:+} kW   "),
            };
            Record::new(part.id, part.name.clone())
                .category(part.kind.name())
                .icon(Icon::new(part.kind.icon()))
                .detail(format!("{power}{} kg", part.mass))
        }));
        shop.attach(&mut ui, place, fill)?;

        let place = room(&mut ui, "pieces", "The buggy")?;
        let options = ListOptions::multiple(24.0).with_drag();
        let mut tree = TreeList::new(Tree::new(), options);
        tree.attach(&mut ui, place, fill)?;

        let place = room(&mut ui, "plan", "Plan")?;
        let plan = Widget::Custom {
            kind: PLAN,
            size: Vec2::ZERO,
            focusable: false,
        };
        let plan = ui.add_child(place, plan, fill)?;

        let place = room(&mut ui, "piece", "Selected pieces")?;
        let mut inspector = Inspector::new(InspectorOptions {
            label_width: 96.0,
            ..InspectorOptions::default()
        });
        inspector.attach(&mut ui, place, fill)?;

        let bottom = ui.add_child(page, stack(StackDirection::Horizontal, 12.0, 0.0), line)?;
        let empty = || Widget::label(UiText::literal(""), TextStyle::Small);
        let status_line = ui.add_child(bottom, empty(), fill)?;
        let auto = LayoutItem::size(Length::Auto, Length::Fill);
        let totals = ui.add_child(bottom, empty(), auto)?;
        let mut app = Self {
            ui,
            parts,
            vehicle,
            status: "Double-click a part to fit it, or drag it onto a piece".into(),
            quit: false,
            panes,
            shop,
            tree,
            inspector,
            picker: None,
            undo: Vec::new(),
            redo: Vec::new(),
            plan,
            totals,
            status_line,
        };
        app.follow();
        Ok(app)
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    pub fn shop(&mut self) -> &mut Browser<u32> {
        &mut self.shop
    }

    pub fn inspector(&self) -> &Inspector<u32> {
        &self.inspector
    }

    pub fn tree(&self) -> &TreeList<u32> {
        &self.tree
    }

    pub fn saved(&self) -> Saved {
        Saved {
            vehicle: Some(self.vehicle.clone()),
            panes: self.panes.state(),
        }
    }

    /// The selected pieces, from the top down.
    pub fn selected(&self) -> Vec<u32> {
        let chosen = self.tree.selection();
        let ids = self.vehicle.pieces.iter().map(|piece| piece.id);
        ids.filter(|id| chosen.contains(id)).collect()
    }

    /// Shows what the vehicle is now.
    fn follow(&mut self) {
        self.tree.tree_mut().sync(self.vehicle.items());
        let vehicle = &self.vehicle;
        self.tree
            .list_mut()
            .forget(|id| vehicle.piece(*id).is_some());
        self.tree.list_mut().touch_all();
        self.show_fields();
    }

    fn show_fields(&mut self) {
        let pieces = self.selected().into_iter().filter_map(|id| {
            let piece = self.vehicle.piece(id)?;
            let part = &self.parts[piece.part as usize];
            Some((id, Vehicle::fields(piece, part)))
        });
        let pieces: Vec<_> = pieces.collect();
        self.inspector.show(pieces);
    }

    fn step(&mut self, step: Step) {
        self.undo.push(step);
        self.redo.clear();
    }

    /// Does a step backwards and returns the step that does it again.
    fn back(&mut self, step: Step) -> Step {
        let again = match step {
            Step::Edit(edit) => {
                self.vehicle.apply(&edit.inverse());
                Step::Edit(edit.inverse())
            }
            Step::Pieces(before) => Step::Pieces(std::mem::replace(&mut self.vehicle, before)),
        };
        self.follow();
        again
    }

    fn fit(&mut self, parts: &[u32], parent: Option<u32>) {
        if parts.is_empty() {
            return;
        }
        let before = self.vehicle.clone();
        let parent = parent.or_else(|| self.selected().first().copied());
        let parent = parent.or_else(|| self.vehicle.pieces.first().map(|piece| piece.id));
        let mut new = Vec::new();
        for part in parts {
            new.push(self.vehicle.fit(&self.parts[*part as usize], parent));
        }
        self.step(Step::Pieces(before));
        self.follow();
        self.status = match new.len() {
            1 => format!("Fitted {}", self.parts[parts[0] as usize].name),
            count => format!("Fitted {count} parts"),
        };
        if let Some(last) = new.last() {
            self.tree.reveal(last);
        }
        self.tree.selection_mut().set(new);
        self.show_fields();
    }

    fn remove(&mut self) {
        let mut gone = self.selected();
        if gone.is_empty() {
            return;
        }
        let before = self.vehicle.clone();
        for id in gone.clone() {
            gone.extend(self.tree.remove(&id));
        }
        self.vehicle
            .pieces
            .retain(|piece| !gone.contains(&piece.id));
        self.status = format!(
            "Removed {}",
            before.pieces.len() - self.vehicle.pieces.len()
        );
        self.step(Step::Pieces(before));
        self.follow();
    }

    /// One command, from a button, a key or the command line. Returns false
    /// for one that it doesn't know.
    pub fn act(&mut self, command: &str) -> bool {
        let (word, rest) = command.split_once(' ').unwrap_or((command, ""));
        let ids = || -> Vec<u32> {
            rest.split(',')
                .filter_map(|id| id.trim().parse().ok())
                .collect()
        };
        match word {
            "search" => self.shop.set_search(rest),
            "kind" => {
                let kind = Kind::ALL
                    .into_iter()
                    .map(Kind::name)
                    .find(|name| *name == rest);
                self.shop.set_category(kind);
            }
            "part" => self.shop.select(ids()),
            "fit" => {
                let parts: Vec<u32> = self.shop.selected().copied().collect();
                self.fit(&parts, None);
            }
            "piece" => {
                let ids = ids();
                ids.iter().for_each(|id| self.tree.reveal(id));
                self.tree.selection_mut().set(ids);
                self.show_fields();
            }
            "find" => self.inspector.set_search(rest),
            "set" => {
                let Some((field, text)) = rest.split_once(' ') else {
                    return false;
                };
                let Some(value) = self.typed(field, text) else {
                    return false;
                };
                let news = self.inspector.change(field, value, true, &mut check);
                self.heed(news);
            }
            "remove" => self.remove(),
            "undo" => {
                if let Some(step) = self.undo.pop() {
                    let again = self.back(step);
                    self.redo.push(again);
                }
            }
            "redo" => {
                if let Some(step) = self.redo.pop() {
                    let again = self.back(step);
                    self.undo.push(again);
                }
            }
            "fold" => self.panes.set_folded(rest, !self.panes.is_folded(rest)),
            "panes" => self.panes.reset(),
            "paint" => self.open_picker("color"),
            "quit" => self.quit = true,
            _ => return false,
        }
        true
    }

    /// `text` as a value for a field.
    fn typed(&self, field: &str, text: &str) -> Option<PropertyValue> {
        let mut value = self.inspector.field(field)?.row.value.clone();
        match &mut value {
            PropertyValue::Text(now) => text.clone_into(now),
            PropertyValue::Bool(on) => *on = text == "on",
            PropertyValue::Number { value, .. } => *value = text.parse().ok()?,
            PropertyValue::Numbers { values, .. } => {
                let new: Vec<f64> = text
                    .split(',')
                    .filter_map(|v| v.trim().parse().ok())
                    .collect();
                *values = Some(new).filter(|new| new.len() == values.len())?;
            }
            PropertyValue::Choice { options, selected } => {
                *selected = options.iter().position(|option| option == text)?;
            }
            _ => return None,
        }
        Some(value)
    }

    /// Does what the person did in the inspector to the vehicle.
    fn heed(&mut self, news: Vec<InspectorEvent<u32>>) {
        for news in news {
            match news {
                InspectorEvent::Trying(edit) | InspectorEvent::Cancelled(edit) => {
                    self.vehicle.apply(&edit);
                }
                InspectorEvent::Changed(edit) => {
                    self.vehicle.apply(&edit);
                    self.status = format!("{} of {}", edit.label, edit.changes.len());
                    self.step(Step::Edit(edit));
                    self.follow();
                }
                InspectorEvent::Refused { problem, .. } => self.status = problem,
                InspectorEvent::Asked { field, ask } => {
                    if ask == PropertyAsk::Color {
                        self.open_picker(&field);
                    }
                }
            }
        }
    }

    fn open_picker(&mut self, field: &str) {
        self.close_picker();
        let row = self.inspector.field(field).map(|field| &field.row.value);
        let Some(PropertyValue::Numbers { values, .. }) = row else {
            return;
        };
        let color: Vec<f32> = values.iter().map(|v| *v as f32).collect();
        let mut picker = ColorPicker::new(&color);
        let height = picker.height(220.0, 24.0) + 24.0 + 36.0 + 16.0;
        let item = LayoutItem {
            width: Length::Fixed(236.0),
            height: Length::Fixed(height),
            anchor: Some(Anchor::BottomRight),
            offset: Vec2::new(-24.0, -52.0),
            ..LayoutItem::auto()
        };
        let panel = stack(StackDirection::Vertical, 6.0, 8.0);
        let panel = self.ui.add_root(panel, item, Layer::Overlay, false);
        let theme = self.ui.theme();
        let style = NodeStyle::filled(theme.panel_alt).with_radius(6.0);
        let style = style.with_border(1.0, theme.dim_text);
        let line = LayoutItem::size(Length::Fill, Length::Fixed(24.0));
        let built = (self.ui.set_style(panel, Some(style)))
            .and_then(|()| self.ui.set_pointer_events(panel, true))
            .and_then(|()| picker.build(&mut self.ui, panel, 220.0, 24.0))
            .and_then(|()| self.ui.add_child(panel, button("Done", PICKED), line));
        debug_assert!(built.is_ok(), "{built:?}");
        self.picker = Some((picker, panel));
    }

    fn close_picker(&mut self) {
        if let Some((_, panel)) = self.picker.take() {
            let _ = self.ui.remove(panel);
        }
    }

    /// The piece whose row is at a point.
    fn piece_at(&self, at: Vec2) -> Option<u32> {
        let mut rows = self.tree.list().built_rows();
        let row = rows.find(|(_, node)| self.ui.rect(*node).is_some_and(|rect| rect.contains(at)));
        row.map(|(id, _)| *id)
    }

    fn event(&mut self, event: &UiEvent) {
        match event {
            UiEvent::Pressed(UNDO) => drop(self.act("undo")),
            UiEvent::Pressed(REDO) => drop(self.act("redo")),
            UiEvent::Pressed(REMOVE) => self.remove(),
            UiEvent::Pressed(PANES) => self.panes.reset(),
            UiEvent::Pressed(PICKED) | UiEvent::Cancelled if self.picker.is_some() => {
                self.close_picker();
            }
            _ => {}
        }
        if let Some((picker, _)) = &mut self.picker
            && let Some(Ok(last)) = picker.handle(&self.ui, event)
        {
            let color = picker.color().into_iter().take(3);
            let color: Vec<f64> = color.map(|v| (f64::from(v) * 1e4).round() / 1e4).collect();
            let news =
                (self.inspector).change("color", PropertyValue::color(color), last, &mut check);
            self.heed(news);
            return;
        }
        for news in self.panes.handle(&self.ui, event) {
            if let SplitEvent::Folded { pane, folded } = news {
                self.status = format!("{pane} {}", if folded { "folded away" } else { "is back" });
            }
        }
        for news in self.shop.handle(&self.ui, event) {
            match news {
                BrowserEvent::Opened(part) => self.fit(&[part], None),
                BrowserEvent::Action { ids, .. } => self.fit(&ids, None),
                BrowserEvent::Dropped { ids, at } => {
                    if let Some(piece) = self.piece_at(at) {
                        self.fit(&ids, Some(piece));
                    }
                }
                BrowserEvent::Dragging { ids, at } => {
                    let over = self.piece_at(at).and_then(|id| self.vehicle.piece(id));
                    let over = over.map_or("a piece".into(), |piece| piece.name.clone());
                    self.status = format!("Fit {} to {over}", ids.len());
                }
                _ => {}
            }
        }
        // Everything is bolted to the frame, or to something on it.
        for news in self
            .tree
            .handle(&self.ui, event, |_, to| to.parent.is_some())
        {
            match news {
                TreeEvent::Selected => {
                    self.close_picker();
                    self.show_fields();
                }
                TreeEvent::Dropped { to: Some(to), .. } => {
                    let before = self.vehicle.clone();
                    self.vehicle.move_to(&to.ids, to.parent, to.before);
                    if self.vehicle != before {
                        self.step(Step::Pieces(before));
                        self.follow();
                    }
                }
                _ => {}
            }
        }
        let news = self.inspector.handle(&mut self.ui, event, &mut check);
        self.heed(news);
    }

    /// Takes what the person did and brings the interface up to date.
    pub fn update(
        &mut self,
        input: &UiInput,
        window: Rect,
        scale: f32,
        measure: &dyn TextMeasure,
        seconds: f32,
    ) -> UiResult<UiFrame> {
        let frame = (self.ui).update(input, window, scale, Edges::ZERO, measure, seconds);
        for event in &frame.events {
            self.event(event);
        }
        let (mass, gives, takes) = self.vehicle.totals(&self.parts);
        let totals = format!("{mass:.0} kg   {gives:.0} kW made   {takes:.1} kW used");
        self.ui.set_text(self.totals, UiText::literal(totals))?;
        let status = UiText::literal(self.status.clone());
        self.ui.set_text(self.status_line, status)?;
        self.ui.layout(window, scale, Edges::ZERO, measure);
        // Panes that change their size show more or fewer rows.
        for _ in 0..3 {
            let mut moved = self.panes.refresh(&mut self.ui)?;
            moved |= self.shop.refresh(&mut self.ui)?;
            let (vehicle, parts) = (&self.vehicle, &self.parts);
            moved |= self.tree.refresh(&mut self.ui, |ui, row, piece| {
                let Some(piece) = vehicle.piece(*piece.id) else {
                    return Ok(());
                };
                let part = &parts[piece.part as usize];
                let icon = Icon::new(part.kind.icon());
                let room = LayoutItem::size(Length::Fixed(icon.size), Length::Fill);
                let text =
                    |text: &str, style| Widget::shortened_label(UiText::literal(text), style, 1);
                let picture = ui.add_child(row, text("", TextStyle::Body), room)?;
                ui.set_icon(picture, Some(icon))?;
                let item = |width| LayoutItem::size(width, Length::Auto).with_align(Align::Center);
                let name = text(&piece.name, TextStyle::Body);
                let name = ui.add_child(row, name, item(Length::Fill))?;
                let dim = ui.theme().dim_text;
                if !piece.on {
                    ui.set_text_color(name, Some(dim))?;
                }
                let mass = Widget::label(
                    UiText::literal(format!("{} kg", part.mass)),
                    TextStyle::Small,
                );
                let mass = ui.add_child(row, mass, item(Length::Auto))?;
                ui.set_text_color(mass, Some(dim))
            })?;
            moved |= self.inspector.refresh(&mut self.ui)?;
            if !moved {
                break;
            }
            self.ui.layout(window, scale, Edges::ZERO, measure);
        }
        Ok(frame)
    }

    /// The vehicle from above, in its pane: the program draws it over the
    /// interface. Nothing while the pane is folded away.
    pub fn plan(&self) -> (Rect, Vec<Shape>) {
        let Some(room) = self.ui.rect(self.plan) else {
            return (Rect::ZERO, Vec::new());
        };
        let metre = METRE * self.ui.scale();
        let metre = metre.min(room.width / 4.6).min(room.height / 2.6);
        let (middle, chosen) = (room.center(), self.tree.selection());
        let shapes = self.vehicle.pieces.iter().map(|piece| {
            let size = self.parts[piece.part as usize].kind.size();
            let [width, height] = size.map(|side| side as f32 * metre);
            let [x, y] = piece.at.map(|place| place as f32 * metre);
            let color = shown(&piece.color.map(|v| v as f32));
            Shape {
                rect: Rect::new(
                    middle.x + x - width * 0.5,
                    middle.y + y - height * 0.5,
                    width,
                    height,
                ),
                color,
                selected: chosen.contains(&piece.id),
            }
        });
        (room, shapes.collect())
    }
}

fn check(_: &u32, field: &str, value: &PropertyValue) -> Result<(), String> {
    Vehicle::check(field, value)
}
