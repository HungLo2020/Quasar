//! Lists of any length whose rows are made of widgets.
use quasar_ui::data_list::*;
use quasar_ui::tree::TreeDrop;
use quasar_ui::*;

const WINDOW: Rect = Rect::new(0.0, 0.0, 300.0, 200.0);

struct Page {
    ui: Ui,
    list: DataList<u32>,
    filled: Vec<u32>,
    news: Vec<ListEvent<u32>>,
    window: Rect,
    scale: f32,
}

fn label(text: String) -> Widget {
    Widget::label(UiText::literal(text), TextStyle::Body)
}

impl Page {
    fn new(options: ListOptions, rows: Vec<u32>) -> Self {
        let mut ui = Ui::new(Theme::modern());
        let panel = Widget::Panel {
            layout: PanelLayout::default(),
            padding: Edges::ZERO,
            clip: true,
            scrollable: false,
        };
        let page = ui.add_root(panel, LayoutItem::fill(), Layer::Normal, false);
        let mut list = DataList::new(options);
        list.set_rows(rows);
        list.attach(&mut ui, page, LayoutItem::fill()).unwrap();
        let mut page = Self {
            ui,
            list,
            filled: Vec::new(),
            news: Vec::new(),
            window: WINDOW,
            scale: 1.0,
        };
        page.frame(UiInput::default());
        page.frame(UiInput::default());
        page
    }

    fn frame(&mut self, input: UiInput) {
        let lay = |ui: &mut Ui, window, scale| {
            ui.layout(window, scale, Edges::ZERO, &MonospaceMeasure);
        };
        let (window, scale) = (self.window, self.scale);
        let frame = (self.ui).update(&input, window, scale, Edges::ZERO, &MonospaceMeasure, 0.016);
        for event in &frame.events {
            self.news.extend(self.list.handle(&self.ui, event));
        }
        let filled = &mut self.filled;
        let fill = |ui: &mut Ui, row: NodeId, record: RowView<'_, u32>| {
            filled.push(*record.id);
            ui.add_child(row, label(format!("Row {}", record.id)), LayoutItem::fill())?;
            let use_it = Widget::Button {
                text: UiText::literal("Use"),
                action: Some(ActionId::new(u64::from(*record.id))),
            };
            let button = ui.add_child(
                row,
                use_it,
                LayoutItem::size(Length::fixed(50.0), Length::Fill),
            )?;
            ui.set_key(button, Some(format!("use {}", record.id)))
        };
        if self.list.refresh(&mut self.ui, fill).unwrap() {
            lay(&mut self.ui, window, scale);
        }
    }

    fn press(&mut self, x: f32, y: f32, modifiers: Modifiers) {
        let down = UiInput {
            pointer: Some(Vec2::new(x, y)),
            primary_down: true,
            primary_pressed: true,
            modifiers,
            ..UiInput::default()
        };
        self.frame(down);
    }

    fn drag(&mut self, x: f32, y: f32) {
        let held = UiInput {
            pointer: Some(Vec2::new(x, y)),
            primary_down: true,
            ..UiInput::default()
        };
        self.frame(held);
    }

    fn release(&mut self, x: f32, y: f32) {
        let up = UiInput {
            pointer: Some(Vec2::new(x, y)),
            primary_released: true,
            ..UiInput::default()
        };
        self.frame(up);
    }

    fn click(&mut self, y: f32, modifiers: Modifiers) {
        self.press(20.0, y, modifiers);
        self.release(20.0, y);
    }

    fn wheel(&mut self, lines: f32) {
        self.frame(UiInput {
            pointer: Some(Vec2::new(20.0, 50.0)),
            scroll: Vec2::new(0.0, lines),
            ..UiInput::default()
        });
    }

    fn key(&mut self, set: impl FnOnce(&mut UiInput)) {
        let mut input = UiInput::default();
        set(&mut input);
        self.frame(input);
    }

    fn selected(&self) -> Vec<u32> {
        self.list.selection().iter().copied().collect()
    }

    /// Where a row is on the screen.
    fn y(&self, id: u32) -> f32 {
        let node = self.list.row_node(&id).expect("in view");
        self.ui.rect(node).expect("laid out").y
    }

    fn nodes(&self) -> usize {
        self.ui.layout_entries().len()
    }
}

fn many() -> Vec<u32> {
    (0..100_000).collect()
}

#[test]
fn only_the_rows_in_view_are_nodes() {
    let mut small = Page::new(ListOptions::multiple(20.0), (0..30).collect());
    let mut large = Page::new(ListOptions::multiple(20.0), many());
    // 10 rows in view and 3 to spare, each with a label and a button.
    assert_eq!((small.nodes(), large.nodes()), (2 + 13 * 3, 2 + 13 * 3));
    assert_eq!(large.filled.len(), 13);
    for page in [&mut small, &mut large] {
        page.filled.clear();
        page.frame(UiInput::default());
        page.key(|input| input.down = true);
        assert!(page.filled.is_empty(), "nothing to build again");
    }
    // The wheel builds as many as come into view.
    large.wheel(-2.0);
    assert!(large.filled.len() <= 4, "{:?}", large.filled);
    large.filled.clear();
    large.list.set_scroll(1_000_000.0);
    large.frame(UiInput::default());
    assert_eq!(large.list.in_view(), 50_000..50_010);
    assert_eq!((large.y(50_000), large.nodes()), (0.0, 2 + 16 * 3));
    // To the end, and no further.
    large.list.set_scroll(f64::MAX);
    large.frame(UiInput::default());
    assert_eq!(large.y(99_999), 180.0);
    // A larger window shows more.
    large.window.height = 400.0;
    large.frame(UiInput::default());
    large.frame(UiInput::default());
    assert_eq!(large.list.in_view(), 99_980..100_000);
    assert_eq!(large.y(99_999), 380.0);
}

#[test]
fn it_works_at_any_scale() {
    let mut page = Page::new(ListOptions::multiple(20.0), many());
    page.scale = 1.5;
    page.window = Rect::new(0.0, 0.0, 450.0, 300.0);
    page.frame(UiInput::default());
    page.list.set_scroll(200.0);
    page.frame(UiInput::default());
    assert_eq!(page.y(11), 30.0);
    page.click(35.0, Modifiers::NONE);
    assert_eq!(page.selected(), [11]);
}

#[test]
fn clicks_select_and_controls_in_rows_work() {
    let mut page = Page::new(ListOptions::multiple(20.0), many());
    page.click(25.0, Modifiers::NONE);
    page.click(85.0, Modifiers::SHIFT);
    assert_eq!(page.selected(), [1, 2, 3, 4]);
    page.click(45.0, Modifiers::CONTROL);
    assert_eq!(page.selected(), [1, 3, 4]);
    assert_eq!(page.news, [const { ListEvent::Selected }; 3]);
    // A click on one of several leaves that one.
    page.click(65.0, Modifiers::NONE);
    assert_eq!(page.selected(), [3]);
    // The button of a row is a button, and selects nothing.
    let button = Vec2::new(270.0, 110.0);
    page.press(button.x, button.y, Modifiers::NONE);
    let up = UiInput {
        pointer: Some(button),
        primary_released: true,
        ..UiInput::default()
    };
    let frame = (page.ui).update(&up, WINDOW, 1.0, Edges::ZERO, &MonospaceMeasure, 0.016);
    assert!(frame.events.contains(&UiEvent::Pressed(ActionId::new(5))));
    assert_eq!(page.selected(), [3]);
    // The secondary button chooses a row and asks for its menu.
    page.news.clear();
    let menu = UiInput {
        pointer: Some(Vec2::new(20.0, 145.0)),
        ..UiInput::default()
    };
    let pressed = ButtonState {
        down: true,
        pressed: true,
        released: false,
    };
    page.frame(menu.with_button(PointerButton::Secondary, pressed));
    let at = Vec2::new(20.0, 145.0);
    let id = Some(7);
    assert_eq!(page.news, [ListEvent::Selected, ListEvent::Menu { id, at }]);
}

#[test]
fn a_double_click_opens_and_a_click_beside_clears() {
    let mut page = Page::new(ListOptions::multiple(20.0), vec![4, 5, 6]);
    page.click(25.0, Modifiers::NONE);
    page.click(25.0, Modifiers::NONE);
    assert_eq!(page.news, [ListEvent::Selected, ListEvent::Opened(5)]);
    page.click(150.0, Modifiers::NONE);
    assert!(page.selected().is_empty());
}

#[test]
fn keys_move_page_and_select() {
    let mut page = Page::new(ListOptions::multiple(20.0), many());
    page.list.set_disabled([2]);
    page.ui.focus(page.list.node());
    let at = |page: &Page| page.list.selection().cursor().copied();
    page.key(|input| input.down = true);
    page.key(|input| input.down = true);
    page.key(|input| input.down = true);
    assert_eq!(page.selected(), [3], "past the disabled one");
    page.key(|input| (input.down, input.shift) = (true, true));
    assert_eq!(page.selected(), [3, 4]);
    page.key(|input| input.page_down = true);
    assert_eq!(page.selected(), [13]);
    assert_eq!(page.y(13), 180.0, "just in view");
    page.key(|input| input.end = true);
    assert_eq!((at(&page), page.y(99_999)), (Some(99_999), 180.0));
    page.key(|input| input.home = true);
    assert_eq!((at(&page), page.y(0)), (Some(0), 0.0));
    page.key(|input| (input.down, input.modifiers) = (true, Modifiers::CONTROL));
    assert_eq!((at(&page), page.selected()), (Some(1), vec![0]));
    page.key(|input| input.text = " ".into());
    assert_eq!(page.selected(), [0, 1]);
    page.news.clear();
    page.key(|input| input.activate = true);
    assert_eq!(page.news, [ListEvent::Opened(1)]);
    page.key(|input| input.select_all = true);
    assert_eq!(page.list.selection().len(), 99_999);
}

#[test]
fn a_controller_moves_and_chooses_apart() {
    let options = ListOptions {
        key_select: KeySelect::Toggle,
        ..ListOptions::multiple(20.0)
    };
    let mut page = Page::new(options, many());
    page.ui.focus(page.list.node());
    for _ in 0..3 {
        page.key(|input| input.down = true);
        page.key(|input| input.down = true);
        page.key(|input| input.activate = true);
    }
    assert_eq!(page.selected(), [1, 3, 5]);
    page.key(|input| input.activate = true);
    assert_eq!(page.selected(), [1, 3]);
}

#[test]
fn disabled_rows_do_nothing() {
    let mut page = Page::new(ListOptions::single(20.0), vec![1, 2, 3]);
    page.list.set_disabled([2]);
    page.frame(UiInput::default());
    page.click(25.0, Modifiers::NONE);
    page.click(25.0, Modifiers::NONE);
    assert!(page.news.is_empty());
    let row = page.list.row_node(&2).unwrap();
    let children = page.ui.node(row).unwrap().children.clone();
    assert!(
        children
            .iter()
            .all(|id| !page.ui.node(*id).unwrap().enabled)
    );
    // Enabled again its row is filled anew.
    page.list.set_disabled([]);
    page.frame(UiInput::default());
    page.click(25.0, Modifiers::NONE);
    assert_eq!(page.selected(), [2]);
}

#[test]
fn a_selected_row_that_gets_disabled_is_not_opened() {
    let mut page = Page::new(ListOptions::multiple(20.0), vec![1, 2, 3]);
    page.click(25.0, Modifiers::NONE);
    let open = |page: &mut Page| {
        page.ui.focus(page.list.node());
        page.news.clear();
        page.key(|input| input.activate = true);
        page.news.clone()
    };
    assert_eq!(open(&mut page), [ListEvent::Opened(2)]);
    page.list.set_disabled([2]);
    assert!(open(&mut page).is_empty());
    page.list.set_rows(vec![3, 2, 1]);
    assert!(open(&mut page).is_empty(), "sorted another way");
    assert_eq!(page.selected(), [2]);
    page.list.set_disabled([]);
    assert_eq!(open(&mut page), [ListEvent::Opened(2)]);

    // Only the keys are there.
    page.key(|input| (input.down, input.modifiers) = (true, Modifiers::CONTROL));
    page.list.set_disabled([1]);
    assert!(open(&mut page).is_empty());

    // It is disabled while the button is held.
    page.list.set_disabled([]);
    page.key(|input| input.select_all = true);
    page.news.clear();
    page.press(10.0, 25.0, Modifiers::NONE);
    page.list.set_disabled([2]);
    page.release(10.0, 25.0);
    assert!(page.news.is_empty());
}

#[test]
fn new_data_keeps_the_place_and_the_selection() {
    let mut page = Page::new(ListOptions::multiple(20.0), many());
    page.list.set_scroll(2010.0);
    page.frame(UiInput::default());
    assert_eq!(page.y(101), 10.0);
    page.filled.clear();
    // Rows in front of what is seen come and go.
    page.list.set_rows((50..100_000).collect());
    page.frame(UiInput::default());
    assert_eq!(page.y(101), 10.0);
    page.list.splice(0..0, [7, 8, 9]);
    page.frame(UiInput::default());
    assert_eq!((page.y(101), page.list.row_of(&101)), (10.0, Some(54)));
    page.list.splice(0..3, []);
    page.frame(UiInput::default());
    assert_eq!(page.y(101), 10.0);
    assert!(page.filled.is_empty(), "the same rows are in view");
    // The row the person is at stays, wherever sorting puts the others.
    page.click(75.0, Modifiers::NONE);
    assert_eq!((page.selected(), page.y(104)), (vec![104], 70.0));
    page.list.set_rows((50..100_000).rev().collect());
    page.frame(UiInput::default());
    assert_eq!((page.y(104), page.y(103)), (70.0, 90.0));
    // Filtered out, it stays selected and its neighbour holds the place.
    page.list
        .set_rows((50..100_000).filter(|id| id % 2 == 1).collect());
    page.frame(UiInput::default());
    assert!(page.list.row_node(&104).is_none());
    assert_eq!(page.selected(), [104]);
    assert!(page.list.forget(|id| *id != 104));
    assert!(page.selected().is_empty());
    // Too few to scroll.
    page.list.set_rows(vec![1, 2]);
    page.frame(UiInput::default());
    assert_eq!(page.y(1), 0.0);
    page.list.set_rows(Vec::new());
    page.frame(UiInput::default());
    assert_eq!(page.nodes(), 2);
}

#[test]
fn a_changed_record_is_filled_again_and_keeps_the_focus() {
    let mut page = Page::new(ListOptions::multiple(20.0), many());
    page.ui.focus(page.ui.node_with_key("use 3"));
    page.filled.clear();
    page.list.touch(&3);
    page.list.touch(&5_000);
    page.frame(UiInput::default());
    assert_eq!(page.filled, [3]);
    assert_eq!(page.ui.focused(), page.ui.node_with_key("use 3"));
    // The row that has the focus is not taken away by scrolling.
    page.list.set_scroll(5_000.0);
    page.frame(UiInput::default());
    assert!(page.ui.focused().is_some());
    assert_eq!(page.ui.focused(), page.ui.node_with_key("use 3"));
    page.ui.focus(None);
    page.frame(UiInput::default());
    assert!(page.ui.node_with_key("use 3").is_none());
}

#[test]
fn tab_goes_down_the_rows() {
    let mut page = Page::new(ListOptions::single(20.0), many());
    page.list.set_scroll(400.0);
    page.frame(UiInput::default());
    page.list.set_scroll(0.0);
    page.frame(UiInput::default());
    let first = page.list.node().unwrap();
    let order = page.ui.focus_order();
    assert_eq!(order[0], first);
    let rows: Vec<_> = order[1..]
        .iter()
        .map(|id| page.ui.key(*id).unwrap())
        .collect();
    assert_eq!(rows[..3], ["use 0", "use 1", "use 2"]);
}

#[test]
fn rows_have_heights_of_their_own() {
    let mut page = Page::new(ListOptions::single(20.0), (0..1000).collect());
    page.list.set_row_heights(Some(
        |id: &u32| if id.is_multiple_of(10) { 40.0 } else { 20.0 },
    ));
    page.frame(UiInput::default());
    assert_eq!((page.y(1), page.y(2)), (40.0, 60.0));
    page.click(50.0, Modifiers::NONE);
    assert_eq!(page.selected(), [1]);
    page.list.reveal(500);
    page.frame(UiInput::default());
    assert_eq!(page.y(500), 160.0);
    page.key(|_| {});
    page.list.set_scroll(f64::MAX);
    page.frame(UiInput::default());
    assert_eq!(page.y(999), 180.0);
}

#[test]
fn rows_are_dragged_to_another_place() {
    let mut page = Page::new(ListOptions::multiple(20.0).with_drag(), many());
    page.click(5.0, Modifiers::NONE);
    page.click(45.0, Modifiers::CONTROL);
    for _ in 0..40 {
        page.key(|_| {}); // Too long for a double-click.
    }
    page.news.clear();
    page.press(20.0, 45.0, Modifiers::NONE);
    page.drag(21.0, 45.0);
    assert!(!page.list.is_dragging() && page.news.is_empty());
    page.drag(20.0, 115.0);
    let after = |id| {
        Some(RowDrop {
            id,
            place: TreeDrop::After,
            below: false,
        })
    };
    assert_eq!(page.list.dragged(), [0, 2]);
    page.release(20.0, 115.0);
    let at = Vec2::new(20.0, 115.0);
    let over = after(5);
    let dragging = ListEvent::Dragging {
        over: over.clone(),
        at,
    };
    assert_eq!(page.news, [dragging, ListEvent::Dropped { over, at }]);
    assert_eq!(
        (page.list.dragged(), page.selected()),
        (vec![0, 2], vec![0, 2])
    );
    // Held at the lower edge the list scrolls; Escape ends it.
    page.press(20.0, 45.0, Modifiers::NONE);
    for _ in 0..20 {
        page.drag(20.0, 195.0);
    }
    assert!(page.list.scroll() > 80.0);
    page.news.clear();
    page.frame(UiInput {
        pointer: Some(Vec2::new(20.0, 195.0)),
        primary_down: true,
        cancel: true,
        ..UiInput::default()
    });
    assert_eq!(page.news, [ListEvent::DragCancelled]);
    // Outside, it goes nowhere in this list.
    page.window.width = 600.0;
    page.list.set_scroll(0.0);
    page.frame(UiInput::default());
    page.press(20.0, 45.0, Modifiers::NONE);
    page.news.clear();
    page.release(700.0, 45.0);
    let at = Vec2::new(700.0, 45.0);
    assert_eq!(page.news, [ListEvent::Dropped { over: None, at }]);
}

#[test]
fn a_drag_goes_on_with_what_is_left() {
    let mut page = Page::new(ListOptions::multiple(20.0).with_drag(), many());
    page.list.selection_mut().set([0, 2, 4]);
    page.press(20.0, 45.0, Modifiers::NONE);
    page.drag(20.0, 115.0);
    // Hidden rows and a new selection change nothing, deleted records do.
    page.list.set_rows((3..100).collect());
    page.list.selection_mut().set([50]);
    assert_eq!(page.list.dragged(), [0, 2, 4]);
    page.list.forget(|id| *id != 2);
    assert!(page.list.is_dragging());
    assert_eq!(page.list.dragged(), [0, 4]);
    page.news.clear();
    page.list.forget(|id| *id > 4);
    page.list.forget(|id| *id > 4);
    assert!(!page.list.is_dragging() && page.list.dragged().is_empty());
    page.drag(20.0, 95.0);
    page.release(20.0, 95.0);
    assert_eq!(page.news, [ListEvent::DragCancelled], "told once");

    // After a drop nothing is left to cancel.
    page.press(20.0, 45.0, Modifiers::NONE);
    page.release(20.0, 115.0);
    assert_eq!(page.list.dragged().len(), 1);
    page.news.clear();
    page.list.forget(|_| false);
    page.frame(UiInput::default());
    page.press(20.0, 45.0, Modifiers::NONE);
    assert!(!page.news.contains(&ListEvent::DragCancelled));
}

#[test]
fn a_screen_reader_finds_the_rows() {
    let mut page = Page::new(ListOptions::multiple(20.0), many());
    page.click(25.0, Modifiers::NONE);
    let tree = page.ui.access_tree();
    let row = tree.find("Row 1").unwrap();
    let place = row.row.unwrap();
    assert_eq!(
        (row.role, place.index, place.count),
        (AccessRole::Row, 1, 100_000)
    );
    assert!(place.selected);
    let list = tree.get(page.list.node().unwrap()).unwrap();
    assert_eq!((list.role, list.active), (AccessRole::List, Some(row.id)));
    let other = tree.find("Row 4").unwrap().id;
    page.key(|input| input.access = vec![AccessRequest::Click(other)]);
    assert_eq!(page.selected(), [4]);
    assert_eq!(page.ui.focused(), page.list.node());
}

#[test]
fn a_rebuilt_interface_goes_on_where_it_was() {
    let mut page = Page::new(ListOptions::multiple(20.0), many());
    page.list.set_scroll(500.0);
    page.click(25.0, Modifiers::NONE);
    let selected = page.selected();
    let mut ui = Ui::new(Theme::modern());
    let root = Widget::Panel {
        layout: PanelLayout::default(),
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    };
    let root = ui.add_root(root, LayoutItem::fill(), Layer::Normal, false);
    page.list.attach(&mut ui, root, LayoutItem::fill()).unwrap();
    page.ui = ui;
    page.frame(UiInput::default());
    page.frame(UiInput::default());
    assert_eq!((page.selected(), page.list.scroll()), (selected, 500.0));
    assert_eq!(page.list.in_view().start, 25);
}

#[test]
fn a_program_may_fail_to_fill_a_row() {
    let mut page = Page::new(ListOptions::multiple(20.0), vec![1, 2, 3]);
    page.list.touch(&2);
    let list = &mut page.list;
    let bad = list.refresh(&mut page.ui, |_, _, _| Err(UiError::InvalidValue));
    assert_eq!(bad, Err(UiError::InvalidValue));
    page.frame(UiInput::default());
    assert_eq!(page.list.built_rows().count(), 3);
    assert_eq!(page.nodes(), 2 + 9);
}
