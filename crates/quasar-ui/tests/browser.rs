//! Finding, grouping and choosing among any records.
use quasar_ui::browser::*;
use quasar_ui::data_list::ListOptions;
use quasar_ui::*;

const WINDOW: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);
const KINDS: [&str; 4] = ["Engines", "Wheels", "Doors", "Lamps"];

struct Page {
    ui: Ui,
    browser: Browser<u32>,
    news: Vec<BrowserEvent<u32>>,
}

/// 10,000 parts, of the four kinds in turn.
fn parts() -> Vec<Record<u32>> {
    let part = |id: u32| {
        let kind = KINDS[id as usize % 4];
        Record::new(id, format!("Part {id:05}"))
            .category(kind)
            .detail(format!("{} kg", id % 90))
            .keywords(if id == 777 { "spare" } else { "" })
    };
    (0..10_000).map(part).collect()
}

fn page(list: ListOptions) -> Page {
    let mut ui = Ui::new(Theme::modern());
    let panel = Widget::Panel {
        layout: PanelLayout::default(),
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    };
    let root = ui.add_root(panel, LayoutItem::fill(), Layer::Normal, false);
    let mut browser = Browser::new(BrowserOptions {
        actions: vec![("fit".into(), UiText::literal("Fit"))],
        ..BrowserOptions::new(list)
    });
    browser.set_records(parts());
    browser.attach(&mut ui, root, LayoutItem::fill()).unwrap();
    let mut page = Page {
        ui,
        browser,
        news: Vec::new(),
    };
    page.key(|_| {});
    page.key(|_| {});
    page
}

impl Page {
    fn frame(&mut self, input: UiInput) {
        self.news.clear();
        let measure = &MonospaceMeasure;
        let frame = (self.ui).update(&input, WINDOW, 1.0, Edges::ZERO, measure, 0.016);
        for event in &frame.events {
            self.news.extend(self.browser.handle(&self.ui, event));
        }
        if self.browser.refresh(&mut self.ui).unwrap() {
            self.ui.layout(WINDOW, 1.0, Edges::ZERO, measure);
        }
        assert!(self.browser.built_rows() < 25);
    }

    fn key(&mut self, set: impl FnOnce(&mut UiInput)) {
        let mut input = UiInput::default();
        set(&mut input);
        self.frame(input);
    }

    fn hold(&mut self, at: Vec2, pressed: bool, down: bool) {
        self.key(|input| {
            input.pointer = Some(at);
            input.primary_down = down;
            input.primary_pressed = pressed;
            input.primary_released = !down;
        });
    }

    fn click(&mut self, id: NodeId, set: impl Fn(&mut UiInput)) {
        let at = self.ui.rect(id).unwrap().center();
        let mut news = Vec::new();
        for down in [true, false] {
            self.key(|input| {
                input.pointer = Some(at);
                input.primary_down = down;
                input.primary_pressed = down;
                input.primary_released = !down;
                set(input);
            });
            news.append(&mut self.news);
        }
        for _ in 0..40 {
            self.key(|_| {});
        }
        self.news = news;
    }

    fn click_row(&mut self, id: u32, set: impl Fn(&mut UiInput)) {
        self.click(self.browser.row_node(&id).unwrap(), set);
    }

    fn shown(&mut self) -> Vec<u32> {
        self.browser.shown().copied().collect()
    }

    fn selected(&self) -> Vec<u32> {
        self.browser.selected().copied().collect()
    }

    fn says(&self, name: &str) -> bool {
        self.ui.access_tree().find(name).is_some()
    }
}

#[test]
fn it_groups_searches_and_filters() {
    let mut page = page(ListOptions::multiple(20.0));
    assert_eq!(page.browser.categories(), KINDS);
    assert_eq!(page.shown().len(), 10_000);
    assert_eq!(page.shown()[..3], [0, 4, 8]);
    assert!(page.says("Engines") && page.says("Part 00004") && page.says("8 kg"));

    page.click(page.browser.search_node().unwrap(), |_| {});
    page.key(|input| input.text = "wheels 0099".into());
    let found: Vec<u32> = page.shown();
    assert_eq!(found, [993, 997], "words from the name and the category");
    page.browser.set_search("spare");
    assert_eq!(page.shown(), [777]);
    page.browser.set_search("part 0000");
    assert_eq!(page.shown()[..4], [0, 1, 2, 3], "no groups in a search");
    page.browser.set_search("nothing like it");
    page.key(|_| {});
    assert!(page.shown().is_empty() && page.says("Nothing found"));

    page.browser.set_search("");
    page.browser.set_category(Some("Doors"));
    page.browser
        .set_filter(Some(|part: &Record<u32>| part.id < 20));
    let heavy = |a: &Record<u32>, b: &Record<u32>| b.id.cmp(&a.id);
    page.browser.set_order(Some(heavy));
    assert_eq!(page.shown(), [18, 14, 10, 6, 2]);
    page.browser.set_category(None);
    assert_eq!(page.shown()[..6], [16, 12, 8, 4, 0, 17]);
    page.browser.set_records([]);
    page.key(|_| {});
    assert!(page.says("Nothing here yet"));
}

#[test]
fn enter_in_the_search_takes_the_best() {
    let mut page = page(ListOptions::single(20.0));
    page.click(page.browser.search_node().unwrap(), |_| {});
    page.key(|input| input.text = "0077".into());
    page.key(|input| input.activate = true);
    let best = 77;
    assert_eq!(page.shown()[0], best);
    assert_eq!(
        page.news,
        [BrowserEvent::Selected, BrowserEvent::Opened(best)]
    );
    assert_eq!(page.browser.main().unwrap().label, "Part 00077");
    page.key(|input| input.activate = true);
    assert_eq!(page.news, [BrowserEvent::Opened(best)]);
    // Down goes on to the list, whose keys skip the headings.
    page.browser.set_search("");
    page.browser.set_category(None);
    page.browser.select([9_996]);
    page.ui.focus(page.browser.list_node());
    page.key(|input| input.down = true);
    assert_eq!(page.selected(), [1]);
    page.key(|input| input.up = true);
    assert_eq!(page.selected(), [9_996]);
    assert!(page.browser.row_node(&9_996).is_some(), "in view");
}

#[test]
fn enter_in_the_search_opens_nothing_that_is_off() {
    let part = |id: u32, on: bool| {
        let part = Record::new(id, format!("Spare {id}")).category("Engines");
        part.enabled(on)
    };
    let mut page = page(ListOptions::single(20.0));
    page.browser.set_records([part(777, true)]);
    page.click(page.browser.search_node().unwrap(), |_| {});
    page.key(|input| input.text = "spare".into());
    page.key(|input| input.activate = true);
    assert_eq!(
        page.news,
        [BrowserEvent::Selected, BrowserEvent::Opened(777)]
    );
    page.browser.set_records([part(777, false)]);
    page.key(|input| input.activate = true);
    assert!(page.news.is_empty());
    assert_eq!(page.selected(), [777]);
    page.browser.set_records([part(777, true)]);
    page.key(|input| input.activate = true);
    assert_eq!(page.news, [BrowserEvent::Opened(777)]);
    // Another one that is on comes instead.
    page.browser
        .set_records([part(777, false), part(778, true)]);
    page.key(|input| input.activate = true);
    assert_eq!(
        page.news,
        [BrowserEvent::Selected, BrowserEvent::Opened(778)]
    );
    assert_eq!(page.selected(), [778]);
}

#[test]
fn several_are_selected_and_an_action_gets_them() {
    let mut page = page(ListOptions::multiple(20.0));
    let fit = page.browser.action_node("fit").unwrap();
    page.click(fit, |_| {});
    assert!(page.news.is_empty(), "nothing to fit");
    page.click_row(4, |_| {});
    assert_eq!(page.news, [BrowserEvent::Selected]);
    page.click_row(12, |input| input.shift = true);
    page.browser.set_category(Some("Lamps"));
    page.key(|_| {});
    page.click_row(3, |input| input.modifiers.control = true);
    assert_eq!(page.selected(), [3, 4, 8, 12], "also what is hidden");
    assert!(page.says("4 / 2500"));
    let fitted = BrowserEvent::Action {
        action: "fit".into(),
        ids: vec![3, 4, 8, 12],
    };
    page.click(fit, |_| {});
    assert_eq!(page.news, std::slice::from_ref(&fitted));
    page.ui.focus(Some(fit));
    page.key(|input| input.activate = true);
    assert_eq!(page.news, [fitted], "with a key too, once");
}

#[test]
fn new_records_keep_what_was_selected_and_in_view() {
    let mut page = page(ListOptions::multiple(20.0));
    page.browser.select([4_000, 4_004]);
    page.key(|_| {});
    page.ui.focus(page.browser.list_node());
    let before = page.ui.rect(page.browser.row_node(&4_004).unwrap());
    assert!(before.is_some());
    // Everything before it goes, one gets another name.
    let mut fewer = parts();
    fewer.retain(|part| part.id >= 2_000 && part.id != 4_000);
    let place = fewer.iter().position(|part| part.id == 4_004).unwrap();
    fewer[place].label = "Renamed".into();
    page.browser.set_records(fewer);
    page.key(|_| {});
    assert_eq!(page.selected(), [4_004]);
    assert_eq!(page.ui.rect(page.browser.row_node(&4_004).unwrap()), before);
    assert_eq!(page.ui.focused(), page.browser.list_node());
    assert!(page.says("Renamed"));
    page.browser
        .set_record(Record::new(4_004, "Again").category("Engines"));
    page.browser
        .set_record(Record::new(50_000, "New").category("Extras").enabled(false));
    page.key(|_| {});
    assert!(page.says("Again"));
    assert_eq!(page.browser.categories().last().unwrap(), "Extras");
    page.browser.set_category(Some("Extras"));
    page.key(|_| {});
    page.click_row(50_000, |_| {});
    assert_eq!(page.selected(), [4_004], "it is off");
}

/// The browser with these selected, and the first one pressed. Returns where,
/// and where to go for a drag.
fn pressed(ids: &[u32]) -> (Page, Vec2, Vec2) {
    let mut page = page(ListOptions::multiple(20.0).with_drag());
    page.browser.select(ids.iter().copied());
    page.key(|_| {});
    let row = page.browser.row_node(&ids[0]).unwrap();
    let from = page.ui.rect(row).unwrap().center();
    page.hold(from, true, true);
    page.news.clear();
    (page, from, from + Vec2::new(0.0, 60.0))
}

#[test]
fn deleted_records_are_not_dropped() {
    let without = |gone: &'static [u32]| parts().into_iter().filter(|p| !gone.contains(&p.id));
    // (selected, deleted, dropped); the first one is under the pointer.
    for (ids, gone, left) in [
        (&[4][..], &[4][..], &[][..]),
        (&[4, 8, 12], &[4], &[8, 12]),
        (&[4, 8, 12], &[8], &[4, 12]),
        (&[4, 8, 12], &[4, 8, 12], &[]),
    ] {
        let (mut page, from, to) = pressed(ids);
        page.hold(to, false, true);
        assert_eq!(page.news.len(), 1);
        page.browser.set_records(without(gone));
        page.key(|input| {
            input.pointer = Some(to);
            input.primary_down = true;
        });
        page.hold(to, false, false);
        if left.is_empty() {
            assert_eq!(page.news, [BrowserEvent::DragCancelled]);
        } else {
            let ids = left.to_vec();
            assert_eq!(page.news, [BrowserEvent::Dropped { ids, at: to }]);
        }
        // The next one works as ever.
        let next = page.shown()[1];
        page.click_row(next, |_| {});
        let from = Vec2::new(
            from.x,
            (page.ui.rect(page.browser.row_node(&next).unwrap()))
                .unwrap()
                .center()
                .y,
        );
        let to = from + Vec2::new(0.0, 60.0);
        page.hold(from, true, true);
        page.hold(to, false, true);
        page.hold(to, false, false);
        let ids = vec![next];
        assert_eq!(page.news, [BrowserEvent::Dropped { ids, at: to }]);
    }

    // Gone before it was a drag: neither a drag nor a click.
    for ids in [&[4][..], &[4, 8]] {
        let (mut page, _, to) = pressed(ids);
        page.browser.set_records(without(&[4]));
        page.hold(to, false, true);
        assert_eq!(page.news, []);
        page.hold(to, false, false);
        assert_eq!(page.news, []);
        assert_eq!(page.selected(), ids[1..]);
    }
}

#[test]
fn a_drag_keeps_records_that_are_renamed_sorted_or_hidden() {
    let (mut page, _, to) = pressed(&[4, 8]);
    page.hold(to, false, true);
    let renamed = parts().into_iter().rev().map(|mut part| {
        part.label = format!("New {}", part.id);
        part
    });
    page.browser.set_records(renamed);
    page.browser.set_search("New 8");
    page.hold(to, false, true);
    assert!(!page.shown().contains(&4));
    page.hold(to, false, false);
    let ids = vec![4, 8];
    assert_eq!(page.news, [BrowserEvent::Dropped { ids, at: to }]);
}

#[test]
fn what_is_dragged_is_told_by_id() {
    let mut page = page(ListOptions::multiple(20.0).with_drag());
    page.click_row(4, |_| {});
    page.click_row(8, |input| input.modifiers.control = true);
    let from = page
        .ui
        .rect(page.browser.row_node(&4).unwrap())
        .unwrap()
        .center();
    let to = from + Vec2::new(0.0, 60.0);
    page.hold(from, true, true);
    page.hold(to, false, true);
    let ids = vec![4, 8];
    let dragging = BrowserEvent::Dragging {
        ids: ids.clone(),
        at: to,
    };
    assert_eq!(page.news, [dragging]);
    page.hold(to, false, false);
    assert_eq!(page.news, [BrowserEvent::Dropped { ids, at: to }]);
}
