# Lists, trees and inspectors

`quasar-ui` has ready-made parts for showing a program's own data: an inventory, a
catalog of parts, the pieces of a vehicle and their settings. You keep your data as
you like. The parts work with ids that you choose, and tell you what the person did.

![A parts browser, a tree of a buggy's pieces, a plan and an inspector for three selected lamps](assets/workshop.png)

[Workshop](https://github.com/HungLo2020/Quasar/tree/main/examples/workshop), in the
picture, uses all of them. They belong to the [UI library](ui.md), and need neither
the ECS nor the editor. The UI components of [Game UI](game-ui.md) don't include them,
since what they show is your program's data and not part of a scene.

| To show | Use |
|---|---|
| Rows with any content, such as an inventory | [`DataList`](#lists) |
| Things inside other things | [`TreeList`](#trees) |
| Records to search, sort by category and pick from | [`Browser`](#browsers) |
| The values of one or several things, to edit | [`Inspector`](#inspectors) |
| Parts of a page that the person resizes | [`SplitPanes`](#split-panes) |

All of them work the same way. After `Ui::update`, give every event to `handle` and
act on what it returns. Then call `refresh`, and `Ui::layout` once more if that
returns `true`.

## Lists

A `DataList` shows rows made of widgets. Only the rows in view exist as widgets, so a
list of 100,000 costs as much per frame as one of a hundred:

<!-- sample: use quasar_ui::*; let mut ui = Ui::new(Theme::modern()); let window = Rect::new(0.0, 0.0, 400.0, 300.0); let input = UiInput::default();
let page = ui.add_root(Widget::Spacer, LayoutItem::fill(), Layer::Normal, false); struct Item { name: String } let items: std::collections::HashMap<u32, Item> = Default::default(); -->
```rust
use quasar_ui::data_list::{DataList, ListEvent, ListOptions};

let mut list = DataList::<u32>::new(ListOptions::multiple(24.0)); // rows 24 units high
list.set_rows(items.keys().copied().collect());
list.attach(&mut ui, page, LayoutItem::fill())?;

// Every frame:
let frame = ui.update(&input, window, 1.0, Edges::ZERO, &MonospaceMeasure, 0.016);
for event in &frame.events {
    for news in list.handle(&ui, event) {
        if let ListEvent::Opened(id) = news {
            println!("use {}", items[&id].name);
        }
    }
}
let moved = list.refresh(&mut ui, |ui, row, record| {
    // Add any widgets to `row`, a panel that puts them side by side.
    let name = UiText::literal(&items[record.id].name);
    ui.add_child(row, Widget::label(name, TextStyle::Body), LayoutItem::fill())?;
    Ok(())
})?;
if moved {
    ui.layout(window, 1.0, Edges::ZERO, &MonospaceMeasure);
}
```

`set_rows` takes the ids in the order to show them, filtered and sorted by you. What
was selected stays selected, and the rows in view stay where they are. For small
changes to a long list use `splice`. When a row's content changes, call `touch` with
its id to have it filled again.

Rows can have different heights with `set_row_heights`, and `set_disabled` makes some
of them unusable: they can't be selected or opened, but one that was selected
before stays so. With `ListOptions::with_drag` they can be dragged; the events say
where they would land, and moving them in your data is up to you.

### Selection

`list.selection()` is a `Selection`, a set of ids. Click, Ctrl+click, Shift+click,
the arrow keys, Home, End, Page Up, Page Down, Space and Ctrl+A work as in a desktop
program. For a gamepad, set `ListOptions::key_select` to `KeySelect::Toggle`:
moving then selects nothing, and the button that activates adds or removes a row.

A selection holds ids and not rows, so it survives sorting and filtering. After
deleting records, call `forget` to drop those that no longer exist. A `TreeList` and a
`Browser` do that themselves.

What is dragged is decided when the drag starts and goes by id too: renaming, sorting or
filtering doesn't change it. If some of the dragged records are deleted meanwhile, the
drag goes on with the rest, also if the one under the pointer was among them. If none
are left, you get `DragCancelled` with the next event, and no `Dropped`. Whether a record
may still be dropped somewhere is for you to check when it lands.

`Selection` also works without a list, for example for units on a map. `click` takes the
things in the order you show them, and `SelectKeys` says which keys add to it.

## Trees

A `Tree` holds what is inside what, which items are open, and a search. A `TreeList`
shows it:

<!-- sample: use quasar_ui::*; let mut ui = Ui::new(Theme::modern()); let event = UiEvent::Cancelled;
let page = ui.add_root(Widget::Spacer, LayoutItem::fill(), Layer::Normal, false); -->
```rust
use quasar_ui::data_list::ListOptions;
use quasar_ui::tree::{Tree, TreeEvent, TreeList};

let mut tree = Tree::new();
tree.add("car", None, "Car")?;
tree.add("wheel", Some("car"), "Front wheel")?;

let mut list = TreeList::new(tree, ListOptions::multiple(24.0).with_drag());
list.attach(&mut ui, page, LayoutItem::fill())?;

// For every event of a frame:
let allowed = |_: &Tree<&str>, _: &_| true; // may these items go there?
for news in list.handle(&ui, &event, allowed) {
    if let TreeEvent::Dropped { to: Some(to), .. } = news {
        list.tree_mut().move_to(&to.ids, to.parent.as_ref(), to.before.as_ref())?;
    }
}
list.refresh(&mut ui, |ui, row, item| {
    let label = Widget::label(UiText::literal(item.label), TextStyle::Body);
    ui.add_child(row, label, LayoutItem::fill())?;
    Ok(())
})?;
```

The arrows, the indents and the Left and Right keys are done for you. An item can
never be moved into itself.

`add`, `remove`, `move_to` and `set_label` change the tree in place. If your data
lives elsewhere and you don't track what changed, give `sync` all items: it finds the
differences, and what is open stays open.

`set_search` shows only the items that match and what they are in. `reveal` opens
everything above an item and scrolls to it. For children that you load when needed,
mark the parent with `set_unloaded`; `TreeEvent::Load` asks for them.

Items may arrive in any order. One whose parent is missing waits at the top level, and
`problems()` lists it.

## Browsers

A `Browser` is a list with a search field, a choice of category, headings and
buttons. Fill it with `Record`s:

<!-- sample: use quasar_ui::*; let mut ui = Ui::new(Theme::modern()); let event = UiEvent::Cancelled;
let page = ui.add_root(Widget::Spacer, LayoutItem::fill(), Layer::Normal, false); -->
```rust
use quasar_ui::browser::{Browser, BrowserEvent, BrowserOptions, Record};
use quasar_ui::data_list::ListOptions;

let mut parts = Browser::<u32>::new(BrowserOptions {
    actions: vec![("fit".into(), UiText::literal("Fit"))],
    ..BrowserOptions::new(ListOptions::multiple(22.0).with_drag())
});
parts.set_records([
    Record::new(1, "Steel wheel").category("Wheels").detail("18 kg"),
    Record::new(2, "Diesel").category("Engines").keywords("motor"),
]);
parts.attach(&mut ui, page, LayoutItem::fill())?;

// For every event of a frame:
for news in parts.handle(&ui, &event) {
    match news {
        BrowserEvent::Opened(id) => println!("fit {id}"),
        BrowserEvent::Action { ids, .. } => println!("fit {ids:?}"),
        BrowserEvent::Dropped { ids, at } => println!("{ids:?} let go at {at:?}"),
        _ => {}
    }
}
parts.refresh(&mut ui)?;
```

The search looks at names, categories and keywords. Names that start with what is typed
come first. `set_filter` hides records by a rule of your own, and `set_order` sorts them.
To draw the rows yourself, for example with a price, call `refresh_with` in place of
`refresh`.

`quasar_ui::search::Search` is the same search for lists of your own.

## Inspectors

An `Inspector` shows and edits values. Describe what a thing has as `Field`s; how they
are stored is up to you:

<!-- sample: use quasar_ui::*; let mut ui = Ui::new(Theme::modern()); let event = UiEvent::Cancelled;
let page = ui.add_root(Widget::Spacer, LayoutItem::fill(), Layer::Normal, false); -->
```rust
use quasar_ui::inspector::{Field, Inspector, InspectorEvent, InspectorOptions};
use quasar_ui::property::PropertyValue;

struct Lamp { name: String, level: f64 }

let mut lamps = vec![
    Lamp { name: "Left".into(), level: 80.0 },
    Lamp { name: "Right".into(), level: 80.0 },
];
let fields = |lamp: &Lamp| vec![
    Field::new("name", "Name", PropertyValue::Text(lamp.name.clone())),
    Field::new("level", "Level (%)", PropertyValue::number(lamp.level))
        .section("Power")
        .range(0.0, 100.0) // a slider
        .step(5.0),
];

let mut inspector = Inspector::new(InspectorOptions::default());
inspector.attach(&mut ui, page, LayoutItem::fill())?;
inspector.show(lamps.iter().enumerate().map(|(i, lamp)| (i, fields(lamp))));

// For every event of a frame. The check runs before anything changes:
let mut check = |_: &usize, field: &str, value: &PropertyValue| match (field, value) {
    ("name", PropertyValue::Text(name)) if name.is_empty() => Err("It needs a name".to_owned()),
    _ => Ok(()),
};
let mut undo = Vec::new();
for news in inspector.handle(&mut ui, &event, &mut check) {
    if let InspectorEvent::Changed(edit) = news {
        for change in &edit.changes {
            let lamp = &mut lamps[change.object];
            match &change.after {
                PropertyValue::Text(name) => lamp.name = name.clone(),
                PropertyValue::Number { value, .. } => lamp.level = *value,
                _ => {}
            }
        }
        undo.push(edit.inverse());
    }
}
inspector.refresh(&mut ui)?;
```

Give `show` one thing or several. With several, it shows the fields that they all have.
A field in which they differ shows "—". Typing a value sets it for all of them, and
dragging its label adds the same amount to each.

While a slider or label is dragged, `InspectorEvent::Trying` reports each value, for a
live preview. `Changed` comes once at the end, so one drag makes one undo step. Escape
puts back the old values. An `Edit` holds the values before and after; after applying an
undo step to your data, give it to `inspector.apply` too.

Other `PropertyValue`s are check boxes, vectors, colors, choices and files. For a color
or file button, `InspectorEvent::Asked` tells you to open a `ColorPicker` or a file
dialog; pass the result to `change`. For anything else, `PropertyValue::Custom` keeps a
row free, and `custom_node` is the panel to fill.

`property::PropertyGrid` is one section without the search, the sections and the
handling of several things. Use it if you want full control.

## Split panes

`SplitPanes` divides a page into parts with handles between them:

<!-- sample: use quasar_ui::*; let mut ui = Ui::new(Theme::modern()); let event = UiEvent::Cancelled;
let page = ui.add_root(Widget::Spacer, LayoutItem::fill(), Layer::Normal, false); -->
```rust
use quasar_ui::split::{Pane, Panes, SplitEvent, SplitPanes};

let mut panes = SplitPanes::new(Panes::row([
    Pane::fixed("parts", 240.0).at_least(160.0).foldable(),
    Pane::share("middle", 1.0).with(Panes::column([
        Pane::share("view", 3.0),
        Pane::share("stats", 1.0).at_least(60.0),
    ])),
]));
panes.attach(&mut ui, page, LayoutItem::fill())?;
let title = Widget::label(UiText::literal("Parts"), TextStyle::Heading);
ui.add_child(panes.pane("parts").unwrap(), title, LayoutItem::auto())?;

// For every event of a frame:
if panes.handle(&ui, &event).contains(&SplitEvent::Settled) {
    let _state = panes.state(); // save it; `set_state` restores it
}
panes.refresh(&mut ui)?;
```

A `fixed` pane keeps its size when the window changes, and `share` panes divide the rest
by weight. Handles also work with the keyboard: the arrow keys move one, Enter folds a
`foldable` pane, and Delete resets the two panes beside it. To draw in a pane yourself,
add a `Widget::Custom` and ask `Ui::rect` where it is.

For panels that people drag around, stack as tabs and float in windows, use
[docking](ui.md#docking).

## Cost

Measured with 100,000 rows and about 35 in view, on one core of a cloud server:

| What happens in the frame | Time |
|---|---|
| Nothing changes | 0.02 ms |
| The list scrolls by 3 rows, or by many | 0.04 ms, 0.12 ms |
| A tree item opens with 10 rows, or 11,000 | 0.07 ms, 0.9 ms |
| All 100,000 rows are replaced | 0.13 ms |
| A tree of 100,000 is compared with new data (`sync`) | 15 ms |
| A tree or a browser of 100,000 is searched | 6 ms, 11 ms |

Prefer `add`, `remove` and `move_to` to `sync` for large trees that change often. To
measure on your computer:

```sh
cargo run --release -p quasar-ui --example list_benchmark
```
