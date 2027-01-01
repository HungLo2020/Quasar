//! Trees: the hierarchy and the list that shows it.
use quasar_ui::data_list::ListOptions;
use quasar_ui::tree::*;
use quasar_ui::*;

type Items = Vec<TreeItem<String>>;

fn item(id: &str, parent: Option<&str>, label: &str) -> TreeItem<String> {
    TreeItem::new(id.to_owned(), parent.map(str::to_owned), label)
}

fn house() -> Items {
    vec![
        item("world", None, "World"),
        item("room", Some("world"), "Room"),
        item("lamp", Some("room"), "Lamp"),
        item("door", Some("world"), "Door"),
    ]
}

fn synced(items: Items) -> Tree<String> {
    let mut tree = Tree::new();
    tree.sync(items);
    tree
}

fn rows<Id: Clone + Ord + ToString>(tree: &Tree<Id>) -> Vec<String> {
    let row = |row: TreeRow<'_, Id>| format!("{}{}", "  ".repeat(row.depth), row.id.to_string());
    tree.shown().map(row).collect()
}

#[test]
fn rows_follow_parents_and_open() {
    let mut tree = synced(house());
    assert_eq!(rows(&tree), ["world", "  room", "    lamp", "  door"]);
    assert!(tree.set_open(&"room".into(), false));
    assert!(!tree.set_open(&"room".into(), false));
    assert_eq!(rows(&tree), ["world", "  room", "  door"]);
    let room = tree.row(1).unwrap();
    assert!(room.has_children && !room.open && room.label == "Room");
    assert!(tree.set_open(&"world".into(), false));
    assert!(tree.reveal(&"lamp".into()));
    assert_eq!(tree.shown().len(), 4);
    tree.set_all_open(false);
    assert_eq!(rows(&tree), ["world"]);
}

#[test]
fn a_search_shows_what_is_found_and_what_it_is_below() {
    let mut tree = synced(house());
    tree.set_open(&"room".into(), false);
    assert!(tree.set_search("LAMP") && !tree.set_search(" lamp "));
    assert_eq!(rows(&tree), ["world", "  room", "    lamp"]);
    let matched: Vec<bool> = tree.shown().map(|row| row.matched).collect();
    assert_eq!(matched, [false, false, true]);
    // Changes show up in what is searched.
    let lamp = |tree: &mut Tree<String>, id: &str, parent: &str| {
        let parent = Some(parent.to_owned());
        tree.add(id.into(), parent, "Large lamp").unwrap();
    };
    lamp(&mut tree, "lamp2", "room");
    lamp(&mut tree, "lamp3", "door");
    tree.add("chair".into(), Some("room".into()), "Chair")
        .unwrap();
    let all = [
        "world",
        "  room",
        "    lamp",
        "    lamp2",
        "  door",
        "    lamp3",
    ];
    assert_eq!(rows(&tree), all);
    tree.remove(&"lamp3".into());
    tree.set_label(&"lamp2".into(), "Candle");
    assert_eq!(rows(&tree), all[..3]);
    tree.set_open(&"world".into(), false);
    assert_eq!(rows(&tree), ["world"]);
    tree.set_search("nothing");
    assert_eq!(tree.shown().len(), 0);
    // It was only closed for the search.
    tree.set_search("");
    assert_eq!(rows(&tree), ["world", "  room", "  door"]);
}

#[test]
fn missing_and_circular_parents_are_reported_and_shown() {
    let mut items = house();
    items.push(item("orphan", Some("gone"), "Orphan"));
    items.push(item("a", Some("c"), "A"));
    items.push(item("b", Some("a"), "B"));
    items.push(item("c", Some("b"), "C"));
    items.push(item("below", Some("b"), "Below the circle"));
    items.push(item("self", Some("self"), "Self"));
    let mut tree = synced(items.clone());
    let end = &rows(&tree)[4..];
    assert_eq!(end, ["orphan", "a", "  b", "    c", "    below", "self"]);
    let problems: Vec<_> = tree.problems().collect();
    let circle = |id: &str| TreeProblem::Circle { id: id.into() };
    let (id, parent) = ("orphan".to_owned(), "gone".to_owned());
    let orphan = TreeProblem::NoParent { id, parent };
    assert_eq!(problems, [orphan, circle("a"), circle("self")]);
    assert!(!tree.sync(items), "nothing new");
    // Its parent comes.
    tree.add("gone".into(), Some("door".into()), "Gone")
        .unwrap();
    assert_eq!(rows(&tree)[3..6], ["  door", "    gone", "      orphan"]);
    assert_eq!(tree.problems().count(), 2);
    tree.move_to(&["a".into()], Some(&"lamp".into()), None)
        .unwrap();
    assert_eq!(tree.problems().count(), 1);
    // One that waits for something below itself.
    let mut tree = Tree::new();
    tree.add(1, Some(2), "1").unwrap();
    tree.add(2, Some(1), "2").unwrap();
    assert_eq!(rows(&tree), ["1", "  2"]);
    assert_eq!(
        tree.problems().collect::<Vec<_>>(),
        [TreeProblem::Circle { id: 1 }]
    );
    assert_eq!(tree.add(3, Some(3), "3"), Err(TreeError::InsideItself));
    assert_eq!(tree.add(2, None, "2"), Err(TreeError::Taken));
}

#[test]
fn moves_keep_the_order_and_never_go_inside_themselves() {
    let mut tree = Tree::new();
    for id in 0..5 {
        tree.add(id, None, "").unwrap();
    }
    tree.add(10, Some(1), "").unwrap();
    assert_eq!(tree.move_to(&[0], Some(&99), None), Err(TreeError::Unknown));
    assert_eq!(
        tree.move_to(&[1], Some(&10), None),
        Err(TreeError::InsideItself)
    );
    assert_eq!(
        tree.move_to(&[1], Some(&1), None),
        Err(TreeError::InsideItself)
    );
    // 10 is below 1 and goes with it.
    tree.move_to(&[1, 10, 0], Some(&3), None).unwrap();
    assert_eq!(rows(&tree), ["2", "3", "  1", "    10", "  0", "4"]);
    // In front of one that moves too: in front of the next.
    tree.move_to(&[4, 1], Some(&3), Some(&1)).unwrap();
    assert_eq!(rows(&tree), ["2", "3", "  4", "  1", "    10", "  0"]);
    assert_eq!(tree.remove(&3), [3, 4, 1, 0, 10]);
    assert_eq!((rows(&tree), tree.len()), (vec!["2".to_owned()], 1));
}

#[test]
fn syncing_changes_only_what_differs() {
    let mut tree = synced(house());
    tree.set_open(&"room".into(), false);
    assert!(!tree.sync(house()));
    let mut items = house();
    items[2].label = "Candle".into();
    assert!(tree.sync(items.clone()));
    assert_eq!(tree.label(&"lamp".into()), Some("Candle"));
    items.swap(1, 3);
    items.push(item("lamp", None, "The same id again"));
    assert!(tree.sync(items.clone()));
    assert_eq!(rows(&tree), ["world", "  door", "  room"]);
    assert!(!tree.sync(items.clone()));
    items.truncate(2);
    assert!(tree.sync(items));
    assert_eq!(
        (rows(&tree), tree.len()),
        (vec!["world".into(), "  door".into()], 2)
    );
    // An item added by hand is not in the data.
    tree.add("extra".into(), None, "Extra").unwrap();
    assert!(tree.sync(house()));
    assert_eq!(tree.len(), 4);
}

/// Many changes one after another leave the rows that starting afresh gives.
#[test]
fn changed_rows_are_the_same_as_new_ones() {
    let mut seed = 7_u32;
    let mut random = |below: u32| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) % below
    };
    let mut tree = Tree::new();
    for step in 0..3000 {
        let (a, b, c) = (random(60), random(60), random(60));
        match random(12) {
            0..5 => {
                let parent = (random(5) > 0).then_some(b);
                let _ = tree.add_before(a, parent, Some(&c), format!("{a}"));
            }
            5 => drop(tree.remove(&a)),
            6..8 => {
                let parent = (random(4) > 0).then_some(b);
                let _ = tree.move_to(&[a, c], parent.as_ref(), Some(&(c ^ 1)));
            }
            8 => drop(tree.set_search(["", "", "1", "2", "31"][random(5) as usize])),
            9 => drop(tree.set_label(&a, format!("{b}"))),
            _ => drop(tree.set_open(&a, random(2) == 0)),
        }
        let now: Vec<_> = tree.shown().map(|row| format!("{row:?}")).collect();
        // The same tree with its rows worked out from the start.
        let mut anew = tree.clone();
        let typed = ["", "1", "2", "31"];
        let typed = typed
            .iter()
            .find(|t| quasar_ui::search::Search::new(t) == *tree.search());
        if typed == Some(&"") {
            anew.set_search("x");
            anew.set_search("");
            let anew: Vec<_> = anew.shown().map(|row| format!("{row:?}")).collect();
            assert_eq!(now, anew, "step {step}");
        }
        for row in tree.shown() {
            assert_eq!(row.depth, tree.parents(row.id).count(), "step {step}");
            for child in tree.children(Some(row.id)) {
                assert_eq!(tree.parent(child), Some(row.id));
            }
        }
        if typed != Some(&"") {
            // Each match and what it is below, and nothing else.
            let there: std::collections::BTreeSet<u32> = tree.shown().map(|r| *r.id).collect();
            for row in tree.shown() {
                let below = tree
                    .children(Some(row.id))
                    .iter()
                    .any(|c| there.contains(c));
                assert!(row.matched || !row.open || below, "step {step}: {row:?}");
            }
        }
    }
}

#[test]
fn deep_and_wide_trees_of_a_hundred_thousand() {
    let mut deep = Tree::new();
    deep.sync((0..100_000).map(|i: u32| TreeItem::new(i, i.checked_sub(1), "")));
    assert_eq!(deep.row(99_999).unwrap().depth, 99_999);
    deep.set_open(&50_000, false);
    assert_eq!(deep.shown().len(), 50_001);
    assert!(deep.reveal(&99_999));
    let mut wide = Tree::closed();
    wide.sync((0..100_000).map(|i: u32| TreeItem::new(i, (i > 0).then_some(0), format!("{i}"))));
    assert_eq!(wide.shown().len(), 1);
    wide.set_open(&0, true);
    assert_eq!(wide.shown().len(), 100_000);
    wide.set_search("9999");
    assert_eq!(wide.shown().len(), 1 + 19);
}

const WINDOW: Rect = Rect::new(0.0, 0.0, 300.0, 200.0);

struct Page {
    ui: Ui,
    list: TreeList<String>,
    news: Vec<TreeEvent<String>>,
    filled: Vec<String>,
}

impl Page {
    fn new(tree: Tree<String>) -> Self {
        let mut ui = Ui::new(Theme::modern());
        // A tree in a page that scrolls itself.
        let panel = Widget::Panel {
            layout: PanelLayout::default(),
            padding: Edges::ZERO,
            clip: true,
            scrollable: true,
        };
        let page = ui.add_root(panel, LayoutItem::fill(), Layer::Normal, false);
        let mut list = TreeList::new(tree, ListOptions::multiple(20.0).with_drag());
        let item = LayoutItem::size(Length::Fill, Length::fixed(200.0));
        list.attach(&mut ui, page, item).unwrap();
        let more = LayoutItem::size(Length::Fill, Length::fixed(500.0));
        ui.add_child(page, Widget::Spacer, more).unwrap();
        let (news, filled) = Default::default();
        let mut page = Self {
            ui,
            list,
            news,
            filled,
        };
        page.frame(UiInput::default());
        page
    }

    fn frame(&mut self, input: UiInput) {
        let measure = &MonospaceMeasure;
        let frame = (self.ui).update(&input, WINDOW, 1.0, Edges::ZERO, measure, 0.016);
        for event in &frame.events {
            // Nothing goes into a lamp.
            let allow =
                |_: &Tree<String>, to: &TreeMove<String>| to.parent.as_deref() != Some("lamp");
            self.news.extend(self.list.handle(&self.ui, event, allow));
        }
        let filled = &mut self.filled;
        let fill = |ui: &mut Ui, node: NodeId, row: TreeRowView<'_, String>| {
            filled.push(row.id.clone());
            let label = Widget::label(UiText::literal(row.label), TextStyle::Body);
            ui.add_child(node, label, LayoutItem::fill()).map(|_| ())
        };
        if self.list.refresh(&mut self.ui, fill).unwrap() {
            self.ui.layout(WINDOW, 1.0, Edges::ZERO, measure);
        }
    }

    fn at(&mut self, x: f32, y: f32, down: bool, pressed: bool) {
        self.frame(UiInput {
            pointer: Some(Vec2::new(x, y)),
            primary_down: down,
            primary_pressed: pressed,
            primary_released: !down,
            ..UiInput::default()
        });
    }

    fn click(&mut self, x: f32, y: f32) {
        self.at(x, y, true, true);
        self.at(x, y, false, false);
    }

    fn key(&mut self, set: impl FnOnce(&mut UiInput)) {
        let mut input = UiInput::default();
        set(&mut input);
        self.frame(input);
    }

    fn cursor(&self) -> &str {
        self.list.selection().cursor().unwrap()
    }

    fn drag(&mut self, from: f32, to: f32) -> Option<TreeMove<String>> {
        for _ in 0..40 {
            self.key(|_| {});
        }
        self.at(100.0, from, true, true);
        self.at(100.0, to, true, false);
        self.at(100.0, to, false, false);
        match self.news.pop() {
            Some(TreeEvent::Dropped { to, .. }) => to,
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn arrows_and_keys_open_and_close() {
    let mut page = Page::new(synced(house()));
    let folded = |id: &str, open| TreeEvent::Folded {
        id: id.into(),
        open,
    };
    // The arrow of the room is one level in.
    page.click(14.0 + 8.0, 30.0);
    assert_eq!(page.news, [folded("room", false)]);
    assert_eq!(page.list.list().rows().len(), 3);
    assert!(
        page.list.selection().is_empty(),
        "the arrow selects nothing"
    );
    page.click(100.0, 30.0);
    page.key(|input| input.right = true);
    assert_eq!(page.list.list().rows().len(), 4);
    page.key(|input| input.right = true);
    assert_eq!(page.cursor(), "lamp");
    page.key(|input| input.left = true);
    page.key(|input| input.left = true);
    page.key(|input| input.left = true);
    assert_eq!(page.cursor(), "world");
    page.key(|input| input.activate = true);
    assert_eq!(page.news.last(), Some(&TreeEvent::Opened("world".into())));
    // What had the keys is closed away.
    page.list.reveal(&"lamp".into());
    page.list.selection_mut().select("lamp".into());
    page.frame(UiInput::default());
    page.click(8.0, 10.0);
    assert_eq!((page.cursor(), page.list.list().rows().len()), ("world", 1));
    assert!(page.list.selection().contains(&"lamp".into()));
}

#[test]
fn only_changed_rows_are_filled_again() {
    let mut page = Page::new(synced(house()));
    page.filled.clear();
    page.key(|input| input.down = true);
    assert!(page.filled.is_empty());
    page.list.tree_mut().set_label(&"door".into(), "Gate");
    page.frame(UiInput::default());
    assert_eq!(page.filled, ["door"]);
    page.filled.clear();
    let tree = page.list.tree_mut();
    tree.add("key".into(), Some("door".into()), "Key").unwrap();
    tree.add("coat".into(), Some("door".into()), "Coat")
        .unwrap();
    page.frame(UiInput::default());
    assert_eq!(
        page.filled,
        ["door", "key", "coat"],
        "the door has an arrow now"
    );
}

#[test]
fn children_can_come_when_an_item_is_opened() {
    let mut tree = Tree::closed();
    tree.add("disk".to_owned(), None, "Disk").unwrap();
    tree.set_unloaded(&"disk".into(), true);
    let mut page = Page::new(tree);
    page.click(100.0, 10.0);
    page.news.clear();
    page.key(|input| input.right = true);
    let load = TreeEvent::Load("disk".into());
    assert_eq!(page.news[0], load);
    let tree = page.list.tree_mut();
    for i in 0..1000 {
        tree.add(format!("file {i}"), Some("disk".into()), "File")
            .unwrap();
    }
    tree.set_unloaded(&"disk".into(), false);
    page.frame(UiInput::default());
    assert_eq!(page.list.list().rows().len(), 1001);
    page.news.clear();
    page.key(|input| input.left = true);
    page.key(|input| input.right = true);
    assert!(!page.news.contains(&load));
}

#[test]
fn dragging_proposes_a_move() {
    let mut page = Page::new(synced(house()));
    let to = |ids: &[&str], parent: Option<&str>, before: Option<&str>| {
        Some(TreeMove {
            ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            parent: parent.map(str::to_owned),
            before: before.map(str::to_owned),
        })
    };
    // World, room, lamp, door: each 20 high.
    assert_eq!(page.drag(70.0, 30.0), to(&["door"], Some("room"), None));
    assert_eq!(
        page.drag(70.0, 22.0),
        to(&["door"], Some("world"), Some("room"))
    );
    assert_eq!(
        page.drag(70.0, 38.0),
        to(&["door"], Some("room"), Some("lamp"))
    );
    assert_eq!(page.drag(30.0, 78.0), to(&["room"], Some("world"), None));
    assert_eq!(
        page.drag(30.0, 150.0),
        to(&["room"], None, None),
        "below all"
    );
    assert_eq!(page.drag(10.0, 30.0), None, "into itself");
    assert_eq!(page.drag(70.0, 50.0), None, "the program says no");
    let door = page.drag(70.0, 30.0).unwrap();
    let tree = page.list.tree_mut();
    tree.move_to(&door.ids, door.parent.as_ref(), door.before.as_ref())
        .unwrap();
    page.frame(UiInput::default());
    assert_eq!(page.list.list().rows(), ["world", "room", "lamp", "door"]);
    assert_eq!(page.list.tree().parent(&"door".into()).unwrap(), "room");
}

#[test]
fn removed_items_are_not_dragged_or_selected() {
    for ids in [&["door"][..], &["door", "lamp"]] {
        let mut page = Page::new(synced(house()));
        let ids = ids.iter().map(|id| (*id).to_owned());
        page.list.selection_mut().set(ids.clone());
        page.at(100.0, 70.0, true, true);
        page.at(100.0, 30.0, true, false);
        page.news.clear();
        let left: Vec<_> = ids.filter(|id| id != "door").collect();
        // From outside, without a refresh in between.
        let items = house().into_iter().filter(|item| item.id != "door");
        assert!(page.list.tree_mut().sync(items));
        page.at(100.0, 30.0, false, false);
        match &page.news[..] {
            [TreeEvent::DragCancelled] => assert!(left.is_empty()),
            [TreeEvent::Dropped { to: Some(to), .. }] => assert_eq!(to.ids, left),
            other => panic!("{other:?}"),
        }
        let selected: Vec<_> = page.list.selection().iter().cloned().collect();
        assert_eq!(selected, left);
    }
}

#[test]
fn a_screen_reader_hears_levels() {
    let page = Page::new(synced(house()));
    let tree = page.ui.access_tree();
    let room = tree.find("Room").unwrap();
    assert_eq!(
        (room.row.unwrap().level, room.expanded),
        (Some(1), Some(true))
    );
    let list = tree.get(page.list.list().node().unwrap()).unwrap();
    assert_eq!(list.role, AccessRole::Tree);
}
