//! What lists, trees and browsers of 100,000 rows cost.
//!
//! ```sh
//! cargo run --release -p quasar-ui --example list_benchmark
//! ```
use quasar_ui::browser::{Browser, BrowserOptions, Record};
use quasar_ui::data_list::{DataList, ListOptions};
use quasar_ui::tree::{Tree, TreeItem, TreeList};
use quasar_ui::*;
use std::time::Instant;

#[global_allocator]
static ALLOCATOR: quasar_memory::CountingAllocator = quasar_memory::CountingAllocator::new();

const ROWS: u32 = 100_000;
const WINDOW: Rect = Rect::new(0.0, 0.0, 480.0, 720.0);

/// Runs `job` several times and prints its median time and allocations.
fn measure(name: &str, times: usize, mut job: impl FnMut(usize)) {
    let mut spent = Vec::with_capacity(times);
    let before = ALLOCATOR.stats().allocations;
    for time in 0..times {
        let start = Instant::now();
        job(time);
        spent.push(start.elapsed());
    }
    let made = (ALLOCATOR.stats().allocations - before) as f64 / times as f64;
    spent.sort_unstable();
    let median = spent[times / 2].as_secs_f64() * 1e6;
    println!("{name:<44} {median:>10.1} us {made:>10.1} allocations");
}

fn page(ui: &mut Ui) -> NodeId {
    let panel = Widget::Panel {
        layout: PanelLayout::default(),
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    };
    ui.add_root(panel, LayoutItem::fill(), Layer::Normal, false)
}

fn update(ui: &mut Ui) -> Vec<UiEvent> {
    let input = UiInput {
        pointer: Some(Vec2::new(100.0, 300.0)),
        ..UiInput::default()
    };
    let measure = &MonospaceMeasure;
    ui.update(&input, WINDOW, 1.0, Edges::ZERO, measure, 0.016)
        .events
}

fn relayout(ui: &mut Ui, moved: bool) {
    if moved {
        ui.layout(WINDOW, 1.0, Edges::ZERO, &MonospaceMeasure);
    }
}

fn label(ui: &mut Ui, row: NodeId, text: String) -> UiResult<()> {
    let text = Widget::label(UiText::literal(text), TextStyle::Body);
    ui.add_child(row, text, LayoutItem::fill())?;
    Ok(())
}

fn lists() {
    let mut ui = Ui::new(Theme::modern());
    let page = page(&mut ui);
    let mut list = DataList::<u32>::new(ListOptions::multiple(24.0));
    list.attach(&mut ui, page, LayoutItem::fill()).unwrap();
    list.set_rows((0..ROWS).collect());
    let mut frame = |list: &mut DataList<u32>| {
        for event in update(&mut ui) {
            list.handle(&ui, &event);
        }
        let moved = list.refresh(&mut ui, |ui, row, view| {
            label(ui, row, format!("Part {}", view.id))
        });
        relayout(&mut ui, moved.unwrap());
    };
    (0..5).for_each(|_| frame(&mut list));
    measure("list: a frame, nothing changes", 1000, |_| frame(&mut list));
    measure("list: a frame, scrolling 3 rows", 1000, |time| {
        list.set_scroll(time as f64 * 72.0);
        frame(&mut list);
    });
    measure("list: a frame, jumping anywhere", 1000, |time| {
        list.set_scroll((time * 7919 % ROWS as usize) as f64 * 24.0);
        frame(&mut list);
    });
    measure("list: all rows replaced, and a frame", 50, |time| {
        list.set_rows((time as u32..ROWS + time as u32).collect());
        frame(&mut list);
    });
    println!("  rows built: {}\n", list.built_rows().count());
}

/// Ten under each: five levels.
fn above(id: u32) -> Option<u32> {
    (id >= 10).then_some(id / 10)
}

fn trees() {
    let items = || (1..=ROWS).map(|id| TreeItem::new(id, above(id), format!("Part {id}")));
    let mut tree = Tree::new();
    measure("tree: filled the first time", 1, |_| {
        tree.sync(items());
    });
    measure("tree: compared with the same items", 20, |_| {
        tree.sync(items());
    });
    let mut ui = Ui::new(Theme::modern());
    let page = page(&mut ui);
    let mut list = TreeList::new(tree, ListOptions::multiple(24.0));
    list.attach(&mut ui, page, LayoutItem::fill()).unwrap();
    let mut frame = |list: &mut TreeList<u32>| {
        for event in update(&mut ui) {
            list.handle(&ui, &event, |_, _| true);
        }
        let moved = list.refresh(&mut ui, |ui, row, view| {
            label(ui, row, view.label.to_owned())
        });
        relayout(&mut ui, moved.unwrap());
    };
    (0..5).for_each(|_| frame(&mut list));
    measure("tree: a frame, nothing changes", 1000, |_| frame(&mut list));
    measure("tree: one item renamed, and a frame", 1000, |time| {
        list.tree_mut().set_label(&5000, format!("Part {time}"));
        frame(&mut list);
    });
    measure("tree: 11 rows opened or closed, and a frame", 100, |time| {
        list.tree_mut().set_open(&5000, time % 2 == 1);
        frame(&mut list);
    });
    measure("tree: 11,111 rows opened or closed", 100, |time| {
        list.tree_mut().set_open(&5, time % 2 == 1);
        frame(&mut list);
    });
    measure("tree: one item added and taken out", 100, |_| {
        let tree = list.tree_mut();
        tree.add(ROWS + 1, Some(5000), "New").unwrap();
        tree.remove(&(ROWS + 1));
        frame(&mut list);
    });
    measure("tree: searched", 20, |time| {
        list.tree_mut().set_search(["777", "42"][time % 2]);
        frame(&mut list);
    });
    println!("  rows built: {}\n", list.list().built_rows().count());
}

fn browsers() {
    let mut ui = Ui::new(Theme::modern());
    let page = page(&mut ui);
    let mut browser = Browser::<u32>::new(BrowserOptions::new(ListOptions::multiple(24.0)));
    browser.attach(&mut ui, page, LayoutItem::fill()).unwrap();
    let kinds = ["Doors", "Lamps", "Seats", "Tanks", "Wheels"];
    browser.set_records((0..ROWS).map(|id| {
        let kind = kinds[id as usize % kinds.len()];
        Record::new(id, format!("Part {id}")).category(kind)
    }));
    let mut frame = |browser: &mut Browser<u32>| {
        for event in update(&mut ui) {
            browser.handle(&ui, &event);
        }
        let moved = browser.refresh(&mut ui).unwrap();
        relayout(&mut ui, moved);
    };
    (0..5).for_each(|_| frame(&mut browser));
    measure("browser: a frame, nothing changes", 1000, |_| {
        frame(&mut browser)
    });
    measure("browser: searched", 20, |time| {
        browser.set_search(["777", "42"][time % 2]);
        frame(&mut browser);
    });
    println!("  rows built: {}", browser.built_rows());
}

fn main() {
    println!("{ROWS} rows each, a window of 720 units\n");
    lists();
    trees();
    browsers();
}
