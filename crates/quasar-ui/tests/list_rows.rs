//! Lists whose rows have an indent, an arrow and icons.
use quasar_ui::tree::TreeDrop;
use quasar_ui::*;

struct Measure;
impl TextMeasure for Measure {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        Vec2::new(text.chars().count() as f32 * size * 0.5, size)
    }
}

fn list(rows: Vec<ListRow>) -> (Ui, NodeId) {
    let mut ui = Ui::new(Theme::modern());
    let items = (0..rows.len()).map(|i| UiText::literal(format!("row{i}")));
    let widget = Widget::List {
        items: items.collect(),
        selected: 0,
        scroll: 0,
        action: None,
    };
    let id = ui.add_root(
        widget,
        LayoutItem::size(Length::Fixed(200.0), Length::Fixed(300.0)),
        Layer::Hud,
        false,
    );
    ui.set_list_rows(id, rows).unwrap();
    let screen = Rect::new(0.0, 0.0, 400.0, 300.0);
    ui.layout(screen, 1.0, Edges::ZERO, &Measure);
    (ui, id)
}

fn tree() -> Vec<ListRow> {
    vec![
        ListRow {
            open: Some(true),
            icon: Some(Icon::new("cube")),
            ..ListRow::default()
        },
        ListRow {
            indent: 16.0,
            icon: Some(Icon::new("light")),
            selected: true,
            color: Some(Color::rgb(1, 2, 3)),
            end: vec![Icon::new("hide"), Icon::new("lock")],
            ..ListRow::default()
        },
    ]
}

#[test]
fn rows_are_indented_and_have_icons() {
    let (ui, _) = list(tree());
    let out = ui.paint_list(&Measure);
    let text: Vec<(f32, Color)> = out
        .iter()
        .filter_map(|c| match c {
            PaintCommand::Text {
                position, color, ..
            } => Some((position.x, *color)),
            _ => None,
        })
        .collect();
    assert_eq!(text[1].0 - text[0].0, 16.0);
    assert_eq!(text[1].1, Color::rgb(1, 2, 3));
    // Both rows are selected: the list's own, and the second by its looks.
    let selection = ui.theme().selection;
    let bands = out
        .iter()
        .filter(|c| matches!(c, PaintCommand::Rect { color, .. } if *color == selection));
    assert_eq!(bands.count(), 2);
    let icons: Vec<String> = ui.icons().into_iter().map(|i| i.name).collect();
    for name in ["chevron-down", "cube", "light", "hide", "lock"] {
        assert!(icons.iter().any(|i| i == name), "{name} of {icons:?}");
    }
}

#[test]
fn only_the_icons_of_rows_in_view_are_asked_for() {
    let row = |name: &str| ListRow {
        icon: Some(Icon::new(name)),
        ..ListRow::default()
    };
    let (mut ui, id) = list((0..100).map(|i| row(&format!("icon{i:02}"))).collect());
    let names = |ui: &Ui| -> Vec<String> { ui.icons().into_iter().map(|i| i.name).collect() };
    let drawn = |ui: &Ui| {
        let list = ui.paint_list(&Measure);
        let sprite = |c: &&PaintCommand| matches!(c, PaintCommand::Sprite { .. });
        list.iter().filter(sprite).count()
    };
    assert_eq!(names(&ui)[0], "icon00");
    assert!(names(&ui).len() < 20);
    assert_eq!(names(&ui).len(), drawn(&ui));
    ui.set_list_scroll(id, 50).unwrap();
    assert_eq!(names(&ui)[0], "icon50");
    assert_eq!(names(&ui).len(), drawn(&ui));
    ui.set_visible(id, false).unwrap();
    assert_eq!(names(&ui), [String::new(); 0]);
}

#[test]
fn the_parts_of_a_row_are_told_apart() {
    let (ui, id) = list(tree());
    let row = ui.theme().row_height;
    let at = |x: f32, i: f32| ui.list_row_at(id, Vec2::new(x, row * (i + 0.5)));
    let start = ui.theme().padding + 7.0;
    assert_eq!(at(start, 0.0), Some((0, ListRowPart::Arrow)));
    assert_eq!(at(60.0, 0.0), Some((0, ListRowPart::Label)));
    // No arrow there.
    assert_eq!(at(start + 16.0, 1.0), Some((1, ListRowPart::Label)));
    let right = 200.0 - ui.theme().padding;
    assert_eq!(at(right - 4.0, 1.0), Some((1, ListRowPart::End(1))));
    assert_eq!(at(right - 24.0, 1.0), Some((1, ListRowPart::End(0))));
    assert_eq!(at(60.0, 5.0), None);
    assert_eq!(at(300.0, 0.0), None);
}

#[test]
fn a_drop_is_shown() {
    let (mut ui, id) = list(tree());
    let marks = |ui: &Ui| {
        let accent = ui.theme().accent;
        ui.paint_list(&Measure)
            .into_iter()
            .filter_map(|c| match c {
                PaintCommand::Rect { rect, color } | PaintCommand::Border { rect, color, .. }
                    if color == accent =>
                {
                    Some(rect)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(marks(&ui), []);
    let row = ui.theme().row_height;
    ui.set_list_drop(id, Some((1, TreeDrop::Into))).unwrap();
    assert_eq!(marks(&ui), [Rect::new(0.0, row, 200.0, row)]);
    ui.set_list_drop(id, Some((1, TreeDrop::After))).unwrap();
    let line = marks(&ui)[0];
    assert_eq!(line.y + line.height / 2.0, row * 2.0);
    ui.set_list_drop(id, None).unwrap();
    assert_eq!(marks(&ui), []);
}

#[test]
fn only_lists_have_rows() {
    let mut ui = Ui::new(Theme::modern());
    let label = Widget::label(UiText::literal("a"), TextStyle::Body);
    let id = ui.add_root(label, LayoutItem::default(), Layer::Hud, false);
    assert!(ui.set_list_rows(id, tree()).is_err());
    assert!(ui.set_list_drop(id, None).is_err());
}
