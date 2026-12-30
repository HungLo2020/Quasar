//! Values of one object or several, to look at and change.
use quasar_ui::inspector::*;
use quasar_ui::property::*;
use quasar_ui::*;

const WINDOW: Rect = Rect::new(0.0, 0.0, 420.0, 600.0);

struct Page {
    ui: Ui,
    inspector: Inspector<u32>,
    news: Vec<InspectorEvent<u32>>,
    /// No object may have a mass above this.
    most: f64,
}

fn car(mass: f64, position: [f64; 3], on: bool, name: &str) -> Vec<Field> {
    let mode = usize::from(on);
    vec![
        Field::new("name", "Name", PropertyValue::Text(name.into())),
        Field::new("mass", "Mass", PropertyValue::number(mass))
            .section("Body")
            .range(0.0, f64::INFINITY)
            .default(PropertyValue::number(10.0)),
        Field::new("at", "Position", PropertyValue::numbers(position)).section("Body"),
        Field::new("on", "On", PropertyValue::Bool(on)).section("Engine"),
        Field::new("power", "Power", PropertyValue::number(5.0))
            .section("Engine")
            .range(0.0, 10.0)
            .step(0.5)
            .keywords("kilowatt"),
        Field::new(
            "drive",
            "Drive",
            PropertyValue::choice(["Front", "Rear"], mode),
        )
        .section("Engine"),
    ]
}

impl Page {
    fn new(objects: Vec<(u32, Vec<Field>)>) -> Self {
        let mut ui = Ui::new(Theme::modern());
        let panel = Widget::Panel {
            layout: PanelLayout::default(),
            padding: Edges::ZERO,
            clip: true,
            scrollable: false,
        };
        let page = ui.add_root(panel, LayoutItem::fill(), Layer::Normal, false);
        let mut inspector = Inspector::new(InspectorOptions::default());
        inspector.attach(&mut ui, page, LayoutItem::fill()).unwrap();
        inspector.show(objects);
        let mut page = Self {
            ui,
            inspector,
            news: Vec::new(),
            most: f64::INFINITY,
        };
        page.frame(UiInput::default());
        page
    }

    fn two() -> Self {
        Self::new(vec![
            (1, car(10.0, [1.0, 2.0, 3.0], true, "a")),
            (2, car(20.0, [1.0, 5.0, 3.0], false, "b")),
        ])
    }

    fn frame(&mut self, input: UiInput) {
        self.news.clear();
        let measure = &MonospaceMeasure;
        let frame = (self.ui).update(&input, WINDOW, 1.0, Edges::ZERO, measure, 0.016);
        let most = self.most;
        let mut check = |_: &u32, field: &str, value: &PropertyValue| match value {
            PropertyValue::Number { value, .. } if field == "mass" && *value > most => {
                Err(format!("At most {most}"))
            }
            _ => Ok(()),
        };
        for event in &frame.events {
            let news = self.inspector.handle(&mut self.ui, event, &mut check);
            self.news.extend(news);
        }
        if self.inspector.refresh(&mut self.ui).unwrap() {
            self.ui.layout(WINDOW, 1.0, Edges::ZERO, measure);
        }
        assert!(!self.inspector.refresh(&mut self.ui).unwrap());
    }

    fn key(&mut self, set: impl FnOnce(&mut UiInput)) {
        let mut input = UiInput::default();
        set(&mut input);
        self.frame(input);
    }

    fn pointer(&mut self, at: Vec2, down: bool, pressed: bool) {
        self.frame(UiInput {
            pointer: Some(at),
            primary_down: down,
            primary_pressed: pressed,
            primary_released: !down,
            ..UiInput::default()
        });
    }

    fn click(&mut self, id: NodeId) {
        let at = self.ui.rect(id).unwrap().center();
        self.pointer(at, true, true);
        let news = std::mem::take(&mut self.news);
        self.pointer(at, false, false);
        self.news.splice(0..0, news);
    }

    fn enter(&mut self, field: &str, text: &str) {
        self.ui.focus(self.inspector.editor_node(field));
        self.key(|input| input.select_all = true);
        self.key(|input| input.text = text.into());
        self.key(|input| input.activate = true);
    }

    fn text(&self, id: NodeId) -> &str {
        match &self.ui.node(id).unwrap().widget {
            Widget::TextInput { text, .. } => text,
            _ => panic!("no text"),
        }
    }

    fn field_text(&self, field: &str) -> &str {
        self.text(self.inspector.editor_node(field).unwrap())
    }

    fn numbers(&self, field: &str) -> Vec<Vec<f64>> {
        let value = |id| match self.inspector.value(id, field).unwrap() {
            PropertyValue::Number { value, .. } => vec![*value],
            PropertyValue::Numbers { values, .. } => values.clone(),
            _ => panic!("no number"),
        };
        self.inspector.objects().map(value).collect()
    }

    fn shown(&self) -> Vec<&str> {
        let rows = self.inspector.grids().iter().flat_map(|g| g.rows());
        rows.map(|row| row.path.as_str()).collect()
    }

    fn edit(&self) -> &Edit<u32> {
        match self.news.as_slice() {
            [
                InspectorEvent::Changed(edit)
                | InspectorEvent::Trying(edit)
                | InspectorEvent::Cancelled(edit),
            ] => edit,
            news => panic!("{news:?}"),
        }
    }
}

#[test]
fn it_shows_what_all_objects_have_and_where_they_differ() {
    let mut second = car(20.0, [1.0, 5.0, 3.0], false, "b");
    second.remove(5);
    second.reverse();
    let mut page = Page::new(vec![
        (1, car(10.0, [1.0, 2.0, 3.0], true, "a")),
        (2, second),
    ]);
    assert_eq!(page.shown(), ["name", "mass", "at", "on", "power"]);
    assert_eq!(page.field_text("mass"), "");
    assert_eq!(page.field_text("power"), "5");
    let grid = &page.inspector.grids()[1];
    let at: Vec<&str> = (0..3)
        .map(|i| page.text(grid.element_node("at", i).unwrap()))
        .collect();
    assert_eq!(at, ["1", "", "3"]);
    let tree = page.ui.access_tree();
    let on = page.inspector.editor_node("on").unwrap();
    let on = &tree.nodes[&on];
    assert!(on.mixed && on.checked.is_none() && on.name == "On");
    assert!(tree.find("Mass").is_some() && tree.find("Position y").is_some());

    // Only the number that is typed goes to all, as one step.
    let y = page.inspector.grids()[1].element_node("at", 1);
    page.ui.focus(y);
    page.key(|input| input.text = "7".into());
    page.key(|input| input.activate = true);
    assert_eq!(page.edit().changes.len(), 2);
    assert_eq!(page.numbers("at"), [[1.0, 7.0, 3.0], [1.0, 7.0, 3.0]]);
    assert_eq!(page.text(y.unwrap()), "7");
    // An empty field that nobody typed in stays as it is.
    page.ui.focus(page.inspector.editor_node("mass"));
    page.key(|input| input.activate = true);
    assert!(page.news.is_empty());
    // A mixed checkbox is on after a click.
    let on = page.inspector.editor_node("on").unwrap();
    page.click(on);
    let on = PropertyValue::Bool(true);
    assert_eq!(page.edit().changes[0].object, 2, "the first was on");
    assert_eq!(page.inspector.value(&2, "on"), Some(&on));
}

#[test]
fn an_edit_can_be_taken_back() {
    let mut page = Page::two();
    page.enter("mass", "40");
    let edit = page.edit().clone();
    assert_eq!((edit.field.as_str(), edit.label.as_str()), ("mass", "Mass"));
    assert_eq!(page.numbers("mass"), [[40.0], [40.0]]);
    page.inspector.apply(&edit.inverse());
    page.key(|_| {});
    assert_eq!(page.numbers("mass"), [[10.0], [20.0]]);
    assert_eq!(page.field_text("mass"), "");
    assert_eq!(edit.inverse().inverse(), edit);
}

#[test]
fn dragging_adds_to_each_and_escape_takes_it_back() {
    let mut page = Page::two();
    let handle = page.inspector.grids()[1].handle_node("mass", 0).unwrap();
    let at = page.ui.rect(handle).unwrap().center();
    page.pointer(at, true, true);
    page.pointer(at + Vec2::new(20.0, 0.0), true, false);
    assert!(matches!(page.news[0], InspectorEvent::Trying(_)));
    assert_eq!(page.numbers("mass"), [[12.0], [22.0]]);
    page.pointer(at + Vec2::new(50.0, 0.0), true, false);
    page.pointer(at + Vec2::new(50.0, 0.0), false, false);
    let InspectorEvent::Changed(edit) = &page.news[0] else {
        panic!("{:?}", page.news);
    };
    // One step, from where the drag began.
    assert_eq!(edit.changes[1].before, PropertyValue::number(20.0));
    assert_eq!(edit.changes[1].after, PropertyValue::number(25.0));

    page.pointer(at, true, true);
    page.pointer(at + Vec2::new(-400.0, 0.0), true, false);
    assert_eq!(page.numbers("mass"), [[0.0], [0.0]], "not below the least");
    page.frame(UiInput {
        pointer: Some(at),
        primary_down: true,
        cancel: true,
        ..UiInput::default()
    });
    assert!(matches!(
        page.news.last(),
        Some(InspectorEvent::Cancelled(_))
    ));
    assert_eq!(page.numbers("mass"), [[15.0], [25.0]]);
    page.pointer(at + Vec2::new(90.0, 0.0), true, false);
    page.pointer(at, false, false);
    assert_eq!(
        (page.news.len(), page.numbers("mass")),
        (0, vec![vec![15.0], vec![25.0]])
    );
}

#[test]
fn a_slider_is_one_change_on_a_step() {
    let mut page = Page::two();
    let slider = page.inspector.grids()[2].slider_node("power").unwrap();
    let rect = page.ui.rect(slider).unwrap();
    let mut steps = 0;
    page.pointer(rect.center(), true, true);
    for x in [0.6, 0.7, 0.82] {
        let at = Vec2::new(rect.x + rect.width * x, rect.center().y);
        page.pointer(at, true, false);
        steps += usize::from(matches!(page.news.as_slice(), [InspectorEvent::Trying(_)]));
    }
    page.pointer(rect.center(), false, false);
    assert_eq!(steps, 3);
    let edit = page.edit();
    assert!(matches!(page.news[0], InspectorEvent::Changed(_)));
    assert_eq!(edit.changes[0].before, PropertyValue::number(5.0));
    let PropertyValue::Number { value, .. } = edit.changes[0].after else {
        panic!();
    };
    assert!(
        value > 7.0 && value * 2.0 == (value * 2.0).round(),
        "{value}"
    );
    // With a key, at once.
    page.ui.focus(Some(slider));
    page.key(|input| input.left = true);
    assert!(matches!(page.news.last(), Some(InspectorEvent::Changed(_))));
    assert_eq!(page.numbers("power")[0], [value - 0.5]);
    page.enter("power", "99");
    assert_eq!(page.numbers("power")[0], [10.0]);
}

#[test]
fn a_refused_value_changes_nothing_and_says_why() {
    let mut page = Page::two();
    page.most = 30.0;
    page.enter("mass", "50");
    let refused = |problem: &str| InspectorEvent::Refused {
        field: "mass".into(),
        problem: problem.into(),
    };
    assert_eq!(page.news, [refused("At most 30")]);
    assert_eq!(page.numbers("mass"), [[10.0], [20.0]]);
    assert_eq!(page.field_text("mass"), "50", "to be corrected");
    assert!(page.ui.access_tree().find("At most 30").is_some());
    page.enter("mass", "heavy");
    assert_eq!(page.news, [refused("'heavy' is not a number")]);
    page.enter("mass", "25");
    assert_eq!(page.numbers("mass"), [[25.0], [25.0]]);
    assert!(page.ui.access_tree().find("At most 30").is_none());
    // Leaving a refused field shows what it is.
    page.enter("mass", "99");
    page.click(page.inspector.editor_node("name").unwrap());
    assert_eq!(page.field_text("mass"), "25");
}

#[test]
fn a_default_is_one_click_away() {
    let mut page = Page::two();
    let button = |page: &Page| page.inspector.grids()[1].button_node("mass", PropertyAsk::Reset);
    page.click(button(&page).unwrap());
    let edit = page.edit();
    assert_eq!(edit.changes.len(), 1, "one had it already");
    assert_eq!(edit.changes[0].object, 2);
    assert_eq!(page.numbers("mass"), [[10.0], [10.0]]);
    assert_eq!(button(&page), None);
}

#[test]
fn leaving_a_field_finishes_it_and_escape_does_not() {
    let mut page = Page::two();
    let (mass, name) = (
        page.inspector.editor_node("mass").unwrap(),
        page.inspector.editor_node("name").unwrap(),
    );
    page.click(mass);
    page.key(|input| input.text = "3".into());
    page.click(name);
    assert_eq!(page.numbers("mass"), [[3.0], [3.0]]);
    page.click(mass);
    page.key(|input| input.text = "8".into());
    page.key(|input| input.cancel = true);
    assert!(page.news.is_empty());
    assert_eq!(page.numbers("mass"), [[3.0], [3.0]]);
    assert_eq!(page.field_text("mass"), "3");
}

#[test]
fn new_values_leave_the_focus_and_the_text_alone() {
    let mut page = Page::two();
    page.ui.focus(page.inspector.editor_node("mass"));
    page.key(|input| input.text = "12".into());
    let nodes = page.inspector.editor_node("mass");
    let other = |on: bool| {
        vec![
            (1, car(11.0, [0.0; 3], on, "a")),
            (2, car(20.0, [1.0, 5.0, 3.0], on, "b")),
        ]
    };
    page.inspector.show(other(true));
    page.key(|_| {});
    assert_eq!(page.inspector.editor_node("mass"), nodes, "the same rows");
    assert_eq!(page.field_text("mass"), "12");
    // Other fields build them anew.
    let mut fields = other(true);
    fields
        .iter_mut()
        .for_each(|(_, fields)| drop(fields.remove(0)));
    page.inspector.show(fields);
    page.key(|_| {});
    page.key(|_| {});
    let mass = page.inspector.editor_node("mass");
    assert_ne!(mass, nodes);
    assert_eq!((page.ui.focused(), page.field_text("mass")), (mass, "12"));
    page.key(|input| input.activate = true);
    assert_eq!(page.numbers("mass"), [[12.0], [12.0]]);
    // Other objects: the text was not about them.
    page.key(|input| input.text = "77".into());
    page.inspector
        .show(vec![(3, car(1.0, [0.0; 3], true, "c"))]);
    page.key(|_| {});
    page.key(|input| input.activate = true);
    assert_eq!(page.numbers("mass"), [[1.0]]);
}

#[test]
fn sections_close_and_a_search_looks_into_them() {
    let mut page = Page::two();
    let engine = page.inspector.heading_node("Engine").unwrap();
    page.click(engine);
    assert!(!page.inspector.is_open("Engine"));
    let hidden = |page: &Page| {
        let on = page.inspector.editor_node("on").unwrap();
        page.ui.rect(on).is_none()
    };
    assert!(hidden(&page));
    page.click(page.inspector.search_node().unwrap());
    page.key(|input| input.text = "engine on".into());
    assert_eq!(page.shown(), ["on"]);
    assert!(!hidden(&page));
    assert_eq!(page.ui.focused(), page.inspector.search_node());
    page.inspector.set_search("KILOWATT");
    page.key(|_| {});
    assert_eq!(page.shown(), ["power"]);
    page.inspector.set_search("wheel");
    page.key(|_| {});
    assert!(
        page.ui
            .access_tree()
            .find("Nothing matches the search")
            .is_some()
    );
    page.inspector.set_search("");
    page.key(|_| {});
    assert!(hidden(&page), "closed as before");
    assert_eq!(page.inspector.closed().collect::<Vec<_>>(), ["Engine"]);
    page.inspector.show(Vec::new());
    page.key(|_| {});
    assert!(page.ui.access_tree().find("Nothing is selected").is_some());
}

#[test]
fn disabled_fields_and_editors_of_the_program() {
    let mut fields = car(10.0, [0.0; 3], true, "a");
    fields[1].row.enabled = false;
    let curve = PropertyValue::Custom("0 1".into());
    fields.push(Field::new("curve", "Curve", curve).section("Engine"));
    let mut page = Page::new(vec![(1, fields)]);
    let mass = page.inspector.editor_node("mass").unwrap();
    page.click(mass);
    assert_ne!(page.ui.focused(), Some(mass));
    let room = page.inspector.custom_node("curve").unwrap();
    assert!(page.ui.node(room).unwrap().children.is_empty());
    let new = PropertyValue::Custom("0 2".into());
    let news = page
        .inspector
        .change("curve", new.clone(), false, &mut |_, _, _| Ok(()));
    assert!(matches!(news.as_slice(), [InspectorEvent::Trying(_)]));
    assert!(matches!(
        page.inspector.cancel(),
        Some(InspectorEvent::Cancelled(_))
    ));
    let news = page
        .inspector
        .change("curve", new, true, &mut |_, _, _| Ok(()));
    assert!(matches!(news.as_slice(), [InspectorEvent::Changed(_)]));
    let none = page
        .inspector
        .change("mass", PropertyValue::number(1.0), true, &mut |_, _, _| {
            Ok(())
        });
    assert!(none.is_empty());
}
