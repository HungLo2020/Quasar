//! Text that is too long for its widget (#294), and sliders that are edited
//! first, with one text in the middle (#295).
use quasar_ui::{
    Edges, FocusNavigation, Layer, LayoutItem, Length, MonospaceMeasure, NodeId, PaintCommand,
    PanelLayout, Rect, SliderKeys, SliderOptions, SpriteSlice, SpriteStyle, StackDirection,
    TextOverflow, Theme, Ui, UiError, UiEvent, UiFrame, UiInput, UiText, UiValue, Vec2, Widget,
    slide_back_and_forth,
};

const VIEW: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);
const LONG: &str = "A label that is far too long for this";

fn update(ui: &mut Ui, input: UiInput, dt: f32) -> UiFrame {
    ui.update(&input, VIEW, 1.0, Edges::ZERO, &MonospaceMeasure, dt)
}

fn text(value: &str) -> UiText {
    UiText::literal(value)
}

fn page(theme: Theme, widgets: Vec<Widget>) -> (Ui, Vec<NodeId>) {
    let mut ui = Ui::new(theme);
    let panel = Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap: 4.0,
        },
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    };
    let root = ui.add_root(panel, LayoutItem::fill(), Layer::Normal, false);
    let item = LayoutItem::size(Length::fixed(100.0), Length::fixed(20.0));
    let add = |w| ui.add_child(root, w, item).unwrap();
    let ids = widgets.into_iter().map(add).collect();
    (ui, ids)
}

fn button(label: &str) -> Widget {
    Widget::Button {
        text: text(label),
        action: None,
    }
}

fn slider(label: &str) -> Widget {
    Widget::Slider {
        label: text(label),
        value: 50.0,
        min: 0.0,
        max: 100.0,
        step: 1.0,
        action: None,
    }
}

fn value(ui: &Ui, id: NodeId) -> f32 {
    match ui.node(id).unwrap().widget {
        Widget::Slider { value, .. } => value,
        _ => panic!("not a slider"),
    }
}

fn rect(ui: &Ui, id: NodeId) -> Rect {
    let mut entries = ui.layout_entries().iter();
    entries.find(|e| e.id == id).unwrap().rect
}

/// Every text, where it starts, and the clip around it.
fn texts(ui: &Ui) -> Vec<(String, Vec2, Rect)> {
    let mut clips = Vec::new();
    let mut found = Vec::new();
    for command in ui.paint_list(&MonospaceMeasure) {
        match command {
            PaintCommand::PushClip(rect) => clips.push(rect),
            PaintCommand::PopClip => drop(clips.pop()),
            PaintCommand::Text { text, position, .. } => {
                found.push((text, position, *clips.last().unwrap()));
            }
            _ => {}
        }
    }
    found
}

#[test]
fn a_long_label_slides_to_its_end_and_back_inside_the_button() {
    let (mut ui, ids) = page(Theme::retro(), vec![button(LONG), button("Ok")]);
    for id in &ids {
        ui.set_text_overflow(*id, TextOverflow::slide(4.0)).unwrap();
    }
    update(&mut ui, UiInput::default(), 0.0);
    let r = rect(&ui, ids[0]);
    let inside = Rect::new(r.x + 4.0, r.y, r.width - 8.0, r.height);
    let first = texts(&ui);
    assert_eq!(first[0].0, LONG);
    assert_eq!(first[0].2, inside);
    assert_eq!(first[0].1.x, inside.x, "it starts with its start");
    assert!(ui.next_change().is_some_and(|s| s > 0.0 && s < 0.1));

    // What fits is painted as without the choice.
    let (mut plain, _) = page(Theme::retro(), vec![button(LONG), button("Ok")]);
    update(&mut plain, UiInput::default(), 0.0);
    assert_eq!(first[1], texts(&plain)[1]);

    let (mut least, mut nodes) = (0.0_f32, Vec::new());
    for _ in 0..800 {
        update(&mut ui, UiInput::default(), 1.0 / 60.0);
        let now = texts(&ui);
        least = least.min(now[0].1.x - inside.x);
        assert!(now[0].1.x <= inside.x + 0.01);
        assert_eq!(now[1], first[1]);
        nodes.push(ui.layout_entries().len());
    }
    let size = ui.theme().font_size;
    let width = quasar_ui::TextMeasure::measure(&MonospaceMeasure, LONG, size).x;
    let overflow = width - inside.width;
    assert!((least + overflow).abs() < 0.5, "{least} of {overflow}");
    assert!(nodes.iter().all(|n| *n == 3), "no extra nodes");

    ui.set_text(ids[0], text("Short")).unwrap();
    update(&mut ui, UiInput::default(), 1.0);
    update(&mut ui, UiInput::default(), 1.0);
    assert_eq!(ui.next_change(), None, "nothing moves any more");
}

#[test]
fn a_game_can_say_how_text_slides() {
    let (mut ui, ids) = page(Theme::retro(), vec![button(LONG)]);
    let slide = TextOverflow::Slide {
        margin: 0.0,
        offset: |seconds, _| seconds as f32 * 10.0,
    };
    ui.set_text_overflow(ids[0], slide).unwrap();
    update(&mut ui, UiInput::default(), 0.5);
    assert_eq!(texts(&ui)[0].1.x, rect(&ui, ids[0]).x - 5.0);
}

#[test]
fn long_text_of_every_kind_is_cut() {
    let (mut ui, ids) = page(
        Theme::retro(),
        vec![
            button(LONG),
            Widget::Tabs {
                tabs: vec![text(LONG), text(LONG)],
                selected: 0,
                action: None,
            },
            Widget::Checkbox {
                label: text(LONG),
                checked: true,
                action: None,
            },
            slider(LONG),
        ],
    );
    for id in &ids {
        ui.set_text_overflow(*id, TextOverflow::Shorten { margin: 2.0 })
            .unwrap();
    }
    update(&mut ui, UiInput::default(), 0.0);
    let texts = texts(&ui);
    let cut: Vec<_> = texts.iter().filter(|t| t.0.ends_with('…')).collect();
    assert_eq!(cut.len(), 5, "{texts:?}");
    assert!(cut.iter().all(|t| t.0.starts_with("A l") || t.0.len() < 8));
    // The slider's value still has its room.
    assert_eq!(texts.last().unwrap().0, "50");
    assert_eq!(ui.next_change(), None);
}

#[test]
fn sliding_back_and_forth_starts_slowly_and_reaches_both_ends() {
    assert_eq!(slide_back_and_forth(0.0, 40.0), 0.0);
    assert!((slide_back_and_forth(2.0, 40.0) - 40.0).abs() < 0.001);
    assert!(slide_back_and_forth(0.2, 40.0) < 2.0);
    assert!((slide_back_and_forth(1.5, 1.0) - 1.0).abs() < 0.001);
}

fn editing(on_focus: bool) -> SliderOptions {
    SliderOptions {
        centered: true,
        keys: SliderKeys::WhileEditing { on_focus },
        key_step: Some(5.0),
    }
}

/// Two sliders side by side below each other, the first one focused.
fn sliders(on_focus: bool) -> (Ui, Vec<NodeId>) {
    let mut theme = Theme::retro();
    theme.sprites.slider_track =
        SpriteStyle::uniform(SpriteSlice::whole(1)).with_focused(SpriteSlice::whole(2));
    theme.sprites.slider_handle =
        SpriteStyle::uniform(SpriteSlice::whole(3)).with_focused(SpriteSlice::whole(4));
    theme.sprites.slider_handle_size = Vec2::new(10.0, 0.0);
    let (mut ui, ids) = page(theme, vec![slider("Music: 50%"), slider("Sound: 50%")]);
    ui.set_focus_navigation(FocusNavigation::Directional);
    for id in &ids {
        ui.set_slider(*id, editing(on_focus)).unwrap();
    }
    update(&mut ui, UiInput::default(), 0.0);
    ui.focus(Some(ids[0]));
    update(&mut ui, UiInput::default(), 0.0);
    (ui, ids)
}

fn pictures(ui: &Ui) -> Vec<u64> {
    let list = ui.paint_list(&MonospaceMeasure).into_iter();
    list.filter_map(|c| match c {
        PaintCommand::Sprite { image, .. } => Some(image),
        _ => None,
    })
    .collect()
}

#[test]
fn arrows_change_a_slider_only_while_it_is_edited() {
    let right = || UiInput {
        right: true,
        ..UiInput::default()
    };
    let activate = || UiInput {
        activate: true,
        ..UiInput::default()
    };
    let (mut ui, ids) = sliders(false);
    assert_eq!(pictures(&ui), [2, 3, 1, 3]);
    update(&mut ui, right(), 0.0);
    assert_eq!(value(&ui, ids[0]), 50.0);
    assert_eq!(ui.slider_editing(), None);

    let frame = update(&mut ui, activate(), 0.0);
    assert!(frame.events.is_empty(), "Enter doesn't change the value");
    assert_eq!(ui.slider_editing(), Some(ids[0]));
    assert_eq!(pictures(&ui), [1, 4, 1, 3]);
    let frame = update(&mut ui, right(), 0.0);
    let changed = UiEvent::Changed {
        id: ids[0],
        value: UiValue::Float(55.0),
    };
    assert_eq!(frame.events, [changed, UiEvent::Settled { id: ids[0] }]);

    // Space ends it, and so does moving on.
    let space = UiInput {
        text: " ".into(),
        ..UiInput::default()
    };
    update(&mut ui, space, 0.0);
    assert_eq!(ui.slider_editing(), None);
    update(&mut ui, activate(), 0.0);
    let down = UiInput {
        down: true,
        ..UiInput::default()
    };
    update(&mut ui, down, 0.0);
    assert_eq!((ui.focused(), ui.slider_editing()), (Some(ids[1]), None));
    ui.focus(Some(ids[0]));
    assert_eq!(ui.slider_editing(), None);
}

#[test]
fn tab_and_clicks_start_editing_when_the_game_wants_it() {
    let tab = || UiInput {
        next: true,
        ..UiInput::default()
    };
    for on_focus in [false, true] {
        let (mut ui, ids) = sliders(on_focus);
        let wanted = on_focus.then_some(ids[1]);
        update(&mut ui, tab(), 0.0);
        assert_eq!((ui.focused(), ui.slider_editing()), (Some(ids[1]), wanted));

        let (mut ui, ids) = sliders(on_focus);
        let r = rect(&ui, ids[1]);
        let click = UiInput::default().with_pointer(r.x + 5.0, r.y + 5.0);
        update(&mut ui, click.pressed(), 0.0);
        let wanted = on_focus.then_some(ids[1]);
        assert_eq!((ui.focused(), ui.slider_editing()), (Some(ids[1]), wanted));
        // The middle of the handle, which is 10 wide, is at the pointer.
        assert_eq!(value(&ui, ids[1]), 0.0);

        // A page that is built again goes on with it.
        let (mut new, _) = sliders(on_focus);
        new.carry_from(&ui);
        assert_eq!(new.slider_editing(), wanted);
    }
}

#[test]
fn a_centered_slider_shows_only_the_games_text() {
    let (mut ui, ids) = sliders(false);
    ui.set_text(ids[0], text("Music: OFF")).unwrap();
    update(&mut ui, UiInput::default(), 0.0);
    let texts = texts(&ui);
    let words: Vec<_> = texts.iter().map(|t| t.0.as_str()).collect();
    assert_eq!(words, ["Music: OFF", "Sound: 50%"]);
    let size = ui.theme().font_size;
    let width = quasar_ui::TextMeasure::measure(&MonospaceMeasure, "Music: OFF", size).x;
    let r = rect(&ui, ids[0]);
    assert!((texts[0].1.x + width * 0.5 - (r.x + r.width * 0.5)).abs() < 0.01);
}

#[test]
fn slider_options_are_checked() {
    let (mut ui, ids) = page(Theme::retro(), vec![slider("A"), button("B")]);
    let set = |ui: &mut Ui, id, key_step| {
        let options = SliderOptions {
            key_step,
            ..SliderOptions::default()
        };
        ui.set_slider(id, options)
    };
    assert_eq!(set(&mut ui, ids[0], Some(0.5)), Ok(()));
    let bad = Err(UiError::InvalidValue);
    assert_eq!(set(&mut ui, ids[0], Some(0.0)), bad);
    assert_eq!(set(&mut ui, ids[0], Some(f32::NAN)), bad);
    assert_eq!(set(&mut ui, ids[1], None), bad);
}
