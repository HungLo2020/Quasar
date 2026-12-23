//! Auto layout measures fixed-size children, and rich text lays out
//! words, key caps and inline images in wrapped rows.
use quasar_ui::{
    Edges, LabelWrap, Layer, LayoutItem, Length, MonospaceMeasure, PanelLayout, Rect, RichSpan,
    StackDirection, TextStyle, Theme, Ui, UiText, Widget,
};

fn stack() -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap: 0.0,
        },
        padding: Edges::all(5.0),
        clip: false,
        scrollable: false,
    }
}

fn rect(ui: &Ui, id: quasar_ui::NodeId) -> Rect {
    ui.layout_entries()
        .iter()
        .find(|e| e.id == id)
        .unwrap()
        .rect
}

#[test]
fn auto_panels_measure_fixed_size_children() {
    let mut ui = Ui::new(Theme::modern());
    let root = ui.add_root(stack(), LayoutItem::auto(), Layer::Normal, false);
    // An empty fixed-size holder, a spacer and a fixed-width button.
    ui.add_child(
        root,
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        },
        LayoutItem::size(Length::fixed(120.0), Length::fixed(30.0)),
    )
    .unwrap();
    ui.add_child(
        root,
        Widget::Spacer,
        LayoutItem::size(Length::Auto, Length::fixed(16.0)),
    )
    .unwrap();
    let button = ui
        .add_child(
            root,
            Widget::Button {
                text: UiText::literal("Go"),
                action: None,
            },
            LayoutItem::size(Length::fixed(200.0), Length::fixed(44.0)),
        )
        .unwrap();
    ui.layout(
        Rect::new(0.0, 0.0, 800.0, 600.0),
        1.0,
        Edges::ZERO,
        &MonospaceMeasure,
    );
    let panel = rect(&ui, root);
    assert_eq!(panel.width, 200.0 + 10.0, "widest fixed child plus padding");
    assert_eq!(panel.height, 30.0 + 16.0 + 44.0 + 10.0);
    assert_eq!(rect(&ui, button).width, 200.0);
    // Scale applies to fixed sizes too.
    ui.layout(
        Rect::new(0.0, 0.0, 800.0, 600.0),
        2.0,
        Edges::ZERO,
        &MonospaceMeasure,
    );
    assert_eq!(rect(&ui, root).width, (200.0 + 10.0) * 2.0);
}

#[test]
fn rich_text_wraps_words_key_caps_and_images() {
    let mut ui = Ui::new(Theme::modern());
    let root = ui.add_root(stack(), LayoutItem::fill(), Layer::Normal, false);
    let spans = vec![
        RichSpan::text("Press "),
        RichSpan::key("F"),
        RichSpan::text(" to open the hatch, or hold "),
        RichSpan::image(7, 24.0, 24.0),
        RichSpan::Text(UiText::keyed("prompt.skip", " to skip")),
    ];
    let single = ui
        .add_child(
            root,
            Widget::RichText {
                spans: spans.clone(),
                style: TextStyle::Body,
                wrap: LabelWrap::None,
                max_width: None,
            },
            LayoutItem::auto(),
        )
        .unwrap();
    let wrapped = ui
        .add_child(
            root,
            Widget::RichText {
                spans,
                style: TextStyle::Body,
                wrap: LabelWrap::Word,
                max_width: Some(160.0),
            },
            LayoutItem::auto(),
        )
        .unwrap();
    ui.layout(
        Rect::new(0.0, 0.0, 1000.0, 600.0),
        1.0,
        Edges::ZERO,
        &MonospaceMeasure,
    );
    let (one, many) = (rect(&ui, single), rect(&ui, wrapped));
    let font = ui.theme().font_size;
    assert!(
        one.height >= 24.0 && one.height < font * 2.0 + 1.0,
        "{one:?}"
    );
    assert!(one.width > 300.0, "one row: {one:?}");
    assert!(many.width <= 160.5, "{many:?}");
    assert!(many.height > one.height * 2.0, "wraps into rows: {many:?}");
    assert_eq!(ui.missing_keys(), vec!["prompt.skip".to_string()]);
}

fn panel_of(layout: PanelLayout, padding: f32, scrollable: bool) -> Widget {
    Widget::Panel {
        layout,
        padding: Edges::all(padding),
        clip: scrollable,
        scrollable,
    }
}

const fn column(gap: f32) -> PanelLayout {
    PanelLayout::Stack {
        direction: StackDirection::Vertical,
        gap,
    }
}

/// `count` spacers of 40 by 20 in an automatic panel at the top left.
fn spacers(
    layout: PanelLayout,
    padding: f32,
    count: usize,
) -> (Ui, quasar_ui::NodeId, Vec<quasar_ui::NodeId>) {
    let mut ui = Ui::new(Theme::modern());
    let widget = panel_of(layout, padding, false);
    let root = ui.add_root(widget, LayoutItem::auto(), Layer::Normal, false);
    let item = LayoutItem::size(Length::fixed(40.0), Length::fixed(20.0));
    let ids = (0..count)
        .map(|_| ui.add_child(root, Widget::Spacer, item).unwrap())
        .collect();
    (ui, root, ids)
}

fn lay_out(ui: &mut Ui) {
    let view = Rect::new(0.0, 0.0, 800.0, 600.0);
    ui.layout(view, 1.0, Edges::ZERO, &MonospaceMeasure);
}

#[test]
fn a_grid_with_hidden_rows_measures_as_it_is_laid_out() {
    let layout = PanelLayout::Grid {
        columns: 1,
        gap: 4.0,
    };
    let (mut ui, root, ids) = spacers(layout, 0.0, 4);
    let row = ui.theme().row_height;
    assert!(row > 20.0, "rows are at least as high as the theme says");
    // The first row, and one in the middle.
    ui.set_visible(ids[0], false).unwrap();
    ui.set_visible(ids[2], false).unwrap();
    lay_out(&mut ui);
    assert_eq!(rect(&ui, root).height, row * 4.0 + 4.0 * 3.0);
    assert!(rect(&ui, ids[3]).bottom() <= rect(&ui, root).bottom());
}

#[test]
fn an_automatic_panel_has_room_for_margins() {
    let absolute = PanelLayout::Absolute;
    let grid = PanelLayout::Grid {
        columns: 1,
        gap: 0.0,
    };
    for layout in [column(0.0), absolute, grid] {
        let (mut ui, root, ids) = spacers(layout, 0.0, 1);
        let item = LayoutItem::size(Length::fixed(40.0), Length::fixed(50.0));
        ui.set_layout_item(ids[0], item.with_margin(Edges::all(8.0)))
            .unwrap();
        lay_out(&mut ui);
        assert_eq!(rect(&ui, ids[0]), Rect::new(8.0, 8.0, 40.0, 50.0));
        assert_eq!(
            rect(&ui, root),
            Rect::new(0.0, 0.0, 56.0, 66.0),
            "{layout:?}"
        );
    }
}

#[test]
fn hidden_children_leave_no_gaps_in_an_automatic_stack() {
    let (mut ui, root, ids) = spacers(column(8.0), 0.0, 5);
    for id in &ids[1..] {
        ui.set_visible(*id, false).unwrap();
    }
    lay_out(&mut ui);
    assert_eq!(rect(&ui, root).height, 20.0);
}

#[test]
fn a_panel_scrolls_until_its_last_child_is_at_the_inner_edge() {
    let grid = PanelLayout::Grid {
        columns: 1,
        gap: 6.0,
    };
    for (layout, padding) in [(column(0.0), 16.0), (column(8.0), 0.0), (grid, 10.0)] {
        let mut ui = Ui::new(Theme::modern());
        let root = ui.add_root(
            panel_of(layout, padding, true),
            LayoutItem::size(Length::fixed(200.0), Length::fixed(100.0)),
            Layer::Normal,
            false,
        );
        let item = LayoutItem::size(Length::Fill, Length::fixed(40.0));
        let ids: Vec<_> = (0..10)
            .map(|_| ui.add_child(root, Widget::Spacer, item).unwrap())
            .collect();
        lay_out(&mut ui);
        ui.set_scroll(root, quasar_ui::Vec2::new(0.0, 1e6)).unwrap();
        lay_out(&mut ui);
        let last = rect(&ui, ids[9]).bottom();
        assert_eq!(last, 100.0 - padding, "{layout:?}");
        // What fits exactly doesn't scroll.
        for id in &ids[2..] {
            ui.remove(*id).unwrap();
        }
        let two = 80.0 + if padding == 0.0 { 8.0 } else { 6.0 } + padding * 2.0;
        let item = LayoutItem::size(Length::fixed(200.0), Length::fixed(two));
        ui.set_layout_item(root, item).unwrap();
        lay_out(&mut ui);
        ui.set_scroll(root, quasar_ui::Vec2::new(0.0, 1e6)).unwrap();
        assert_eq!(ui.node(root).unwrap().scroll.y, 0.0, "{layout:?}");
    }
}

#[test]
fn only_fill_takes_what_is_left() {
    let mut ui = Ui::new(Theme::modern());
    let root = ui.add_root(
        panel_of(column(0.0), 0.0, false),
        LayoutItem::size(Length::fixed(200.0), Length::fixed(100.0)),
        Layer::Normal,
        false,
    );
    let mut add = |width, height| {
        ui.add_child(root, Widget::Spacer, LayoutItem::size(width, height))
            .unwrap()
    };
    let shut = add(Length::fixed(0.0), Length::fixed(0.0));
    let empty = add(Length::Auto, Length::Auto);
    let rest = add(Length::Fill, Length::Fill);
    let last = add(Length::fixed(50.0), Length::fixed(30.0));
    lay_out(&mut ui);
    assert_eq!(rect(&ui, shut), Rect::new(0.0, 0.0, 0.0, 0.0));
    assert_eq!(rect(&ui, empty).height, 0.0);
    assert_eq!(rect(&ui, rest), Rect::new(0.0, 0.0, 200.0, 70.0));
    assert_eq!(rect(&ui, last), Rect::new(0.0, 70.0, 50.0, 30.0));
}
