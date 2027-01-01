//! Paint list (#58), nine-slice sprites (#62), pixel grid (#61), tooltips,
//! drag and drop and virtual lists (#63), and clipboard editing (#55).
use quasar_ui::{
    ActionId, ButtonState, Clipboard, Color, DragPayload, DropTarget, Edges, Gradient, Layer,
    LayoutItem, Length, MemoryClipboard, Modifiers, MonospaceMeasure, NodeId, NodeStyle,
    PaintCommand, PanelLayout, PointerButton, Rect, SliceMode, SpriteSlice, SpriteStyle,
    StackDirection, TextMeasure, TextStyle, Theme, Tooltip, TooltipPlacement, Ui, UiEvent, UiFrame,
    UiInput, UiText, UiValue, Vec2, Widget, nine_slice,
};
use std::sync::{Arc, Mutex};

const DT: f32 = 1.0 / 60.0;
const VIEW: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);

fn update_with(ui: &mut Ui, input: UiInput, scale: f32, measure: &dyn TextMeasure) -> UiFrame {
    ui.update(&input, VIEW, scale, Edges::ZERO, measure, DT)
}

fn update_dt(ui: &mut Ui, input: UiInput, dt: f32) -> UiFrame {
    let view = Rect::new(0.0, 0.0, 400.0, 300.0);
    ui.update(&input, view, 1.0, Edges::ZERO, &MonospaceMeasure, dt)
}

fn update(ui: &mut Ui, input: UiInput) -> UiFrame {
    update_with(ui, input, 1.0, &MonospaceMeasure)
}

fn panel(scrollable: bool, padding: f32) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap: 3.0,
        },
        padding: Edges::all(padding),
        clip: true,
        scrollable,
    }
}

fn button(text: &str) -> Widget {
    Widget::Button {
        text: UiText::literal(text),
        action: Some(ActionId(1)),
    }
}

fn text_input(text: &str, password: bool) -> Widget {
    Widget::TextInput {
        text: text.into(),
        placeholder: UiText::literal("type"),
        cursor: text.chars().count(),
        anchor: text.chars().count(),
        max_len: 64,
        password,
        action: None,
    }
}

fn rect(ui: &Ui, id: NodeId) -> Rect {
    ui.layout_entries()
        .iter()
        .find(|entry| entry.id == id)
        .unwrap()
        .rect
}

fn center(ui: &Ui, id: NodeId) -> Vec2 {
    let r = rect(ui, id);
    Vec2::new(r.x + r.width / 2.0, r.y + r.height / 2.0)
}

fn texts(commands: &[PaintCommand]) -> Vec<(&str, Vec2)> {
    commands
        .iter()
        .filter_map(|command| match command {
            PaintCommand::Text { text, position, .. } => Some((text.as_str(), *position)),
            _ => None,
        })
        .collect()
}

/// A measure ten units per character, unlike the monospace one.
struct Wide;
impl TextMeasure for Wide {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        Vec2::new(text.chars().count() as f32 * 10.0, size)
    }
}

// ---- #58 paint list ----

#[test]
fn paint_list_balances_clips_and_lists_widgets_in_order() {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(panel(true, 4.0), LayoutItem::fill(), Layer::Normal, false);
    let first = ui
        .add_child(
            root,
            button("Play"),
            LayoutItem::size(Length::fixed(100.0), Length::fixed(30.0)),
        )
        .unwrap();
    ui.add_child(
        root,
        Widget::label(UiText::literal("Volume"), TextStyle::Body),
        LayoutItem::auto(),
    )
    .unwrap();
    update(&mut ui, UiInput::default());
    let list = ui.paint_list(&MonospaceMeasure);
    let mut depth = 0i32;
    for command in &list {
        match command {
            PaintCommand::PushClip(_) => depth += 1,
            PaintCommand::PopClip => {
                depth -= 1;
                assert!(depth >= 0, "pop without push");
            }
            _ => {}
        }
    }
    assert_eq!(depth, 0);
    assert!(list.iter().any(|c| matches!(c, PaintCommand::PushClip(_))));
    let names: Vec<_> = texts(&list).into_iter().map(|(t, _)| t).collect();
    assert_eq!(names, ["Play", "Volume"]);
    // The button background is a rect inside its layout rectangle.
    let r = rect(&ui, first);
    assert!(
        list.iter()
            .any(|c| matches!(c, PaintCommand::Rect { rect, .. } if *rect == r))
    );
}

#[test]
fn paint_list_places_text_with_the_games_measure() {
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        button("Go"),
        LayoutItem::size(Length::fixed(100.0), Length::fixed(30.0)),
        Layer::Normal,
        false,
    );
    update_with(&mut ui, UiInput::default(), 1.0, &Wide);
    let r = rect(&ui, id);
    let narrow = texts(&ui.paint_list(&MonospaceMeasure))[0].1;
    let wide = texts(&ui.paint_list(&Wide))[0].1;
    // Two characters, centred: the wide measure starts 10 units further left.
    assert!(
        (wide.x - (r.x + (r.width - 20.0) / 2.0)).abs() < 1.0,
        "{wide:?} {r:?}"
    );
    assert!(wide.x < narrow.x);
}

#[test]
fn custom_paint_sinks_receive_the_same_commands() {
    struct Count(usize);
    impl quasar_ui::PaintSink for Count {
        fn command(&mut self, _command: PaintCommand) {
            self.0 += 1;
        }
    }
    let mut ui = Ui::new(Theme::modern());
    ui.add_root(button("Ok"), LayoutItem::auto(), Layer::Normal, false);
    update(&mut ui, UiInput::default());
    let list = ui.paint_list(&MonospaceMeasure);
    let mut sink = Count(0);
    ui.paint_into(&MonospaceMeasure, &mut sink);
    assert_eq!(sink.0, list.len());
    assert!(!list.is_empty());
}

// ---- #62 nine-slice sprites ----

fn slice(image: u64) -> SpriteSlice {
    SpriteSlice::new(image, Rect::new(0.0, 0.0, 16.0, 16.0), Edges::all(4.0))
}

fn nine_slices(list: &[PaintCommand]) -> Vec<(u64, Rect, f32)> {
    list.iter()
        .filter_map(|c| match c {
            PaintCommand::NineSlice { rect, slice, scale } => Some((slice.image, *rect, *scale)),
            _ => None,
        })
        .collect()
}

#[test]
fn theme_sprites_switch_with_widget_state() {
    let mut theme = Theme::retro();
    theme.sprites.button = SpriteStyle::uniform(slice(1))
        .with_hovered(slice(2))
        .with_pressed(slice(3))
        .with_disabled(slice(4))
        .with_focused(slice(1));
    let mut ui = Ui::new(theme);
    let id = ui.add_root(
        button("Ok"),
        LayoutItem::size(Length::fixed(100.0), Length::fixed(30.0)),
        Layer::Normal,
        false,
    );
    update_with(&mut ui, UiInput::default(), 2.0, &MonospaceMeasure);
    let r = rect(&ui, id);
    assert_eq!(
        nine_slices(&ui.paint_list(&MonospaceMeasure)),
        [(1, r, 2.0)]
    );
    let c = center(&ui, id);
    update_with(
        &mut ui,
        UiInput::default().with_pointer(c.x, c.y),
        2.0,
        &MonospaceMeasure,
    );
    assert_eq!(nine_slices(&ui.paint_list(&MonospaceMeasure))[0].0, 2);
    update_with(
        &mut ui,
        UiInput::default().with_pointer(c.x, c.y).pressed(),
        2.0,
        &MonospaceMeasure,
    );
    assert_eq!(nine_slices(&ui.paint_list(&MonospaceMeasure))[0].0, 3);
    ui.set_enabled(id, false).unwrap();
    update_with(&mut ui, UiInput::default(), 2.0, &MonospaceMeasure);
    assert_eq!(nine_slices(&ui.paint_list(&MonospaceMeasure))[0].0, 4);
    // The label is still drawn on top of the sprite.
    assert_eq!(texts(&ui.paint_list(&MonospaceMeasure))[0].0, "Ok");
}

#[test]
fn node_sprites_override_the_theme_and_cut_into_nine_pieces() {
    let mut theme = Theme::retro();
    theme.sprites.button = SpriteStyle::uniform(slice(1));
    let mut ui = Ui::new(theme);
    let id = ui.add_root(
        button("Ok"),
        LayoutItem::size(Length::fixed(100.0), Length::fixed(30.0)),
        Layer::Normal,
        false,
    );
    ui.set_sprites(id, Some(SpriteStyle::uniform(slice(9).tiled())))
        .unwrap();
    update(&mut ui, UiInput::default());
    let list = ui.paint_list(&MonospaceMeasure);
    let [(image, r, scale)] = nine_slices(&list)[..] else {
        panic!("{list:?}")
    };
    assert_eq!(image, 9);
    let PaintCommand::NineSlice { slice: s, .. } = list
        .iter()
        .find(|c| matches!(c, PaintCommand::NineSlice { .. }))
        .unwrap()
    else {
        unreachable!()
    };
    assert_eq!(s.mode, SliceMode::Tile);
    let pieces = nine_slice(r, s, scale);
    // Tiled pieces exactly cover the destination.
    let area: f32 = pieces
        .iter()
        .map(|p| p.destination.width * p.destination.height)
        .sum();
    assert!((area - r.width * r.height).abs() < 0.01, "{area}");
    let stretch = nine_slice(r, &slice(1), 1.0);
    assert_eq!(stretch.len(), 9);
}

#[cfg(feature = "render2d")]
#[test]
fn the_2d_renderer_draws_nine_slices_from_the_atlas_texture() {
    let mut theme = Theme::retro();
    theme.sprites.button = SpriteStyle::uniform(slice(5));
    let mut ui = Ui::new(theme);
    ui.add_root(
        button("Ok"),
        LayoutItem::size(Length::fixed(100.0), Length::fixed(30.0)),
        Layer::Normal,
        false,
    );
    ui.update(
        &UiInput::default(),
        VIEW,
        1.0,
        Edges::ZERO,
        &quasar_ui::BitmapTextMeasure,
        DT,
    );
    let mut canvas = quasar_render_2d::Canvas::new(400, 300).unwrap();
    let mut renderer = quasar_ui::UiRenderer::new();
    let texture = quasar_render_2d::TextureId::WHITE;
    renderer.set_texture(5, texture);
    renderer.draw(&mut canvas, &ui);
    let sprite_quads = canvas
        .quads()
        .iter()
        .filter(|q| {
            q.texture == texture
                && q.source
                    .is_some_and(|s| s.width <= 16.0 && s.height <= 16.0)
        })
        .count();
    assert_eq!(sprite_quads, 9);
}

// ---- #61 pixel grid ----

fn grid_ui(scale: u32) -> (Ui, Vec<NodeId>) {
    let mut ui = Ui::new(Theme::retro());
    ui.set_pixel_grid(Some(scale));
    let root = ui.add_root(
        panel(false, 3.5),
        LayoutItem::size(Length::fixed(61.0), Length::fixed(47.0)).with_offset(Vec2::new(0.5, 1.5)),
        Layer::Normal,
        false,
    );
    let mut ids = vec![root];
    ids.push(
        ui.add_child(
            root,
            button("Done"),
            LayoutItem::size(Length::Fill, Length::fixed(13.3)),
        )
        .unwrap(),
    );
    ids.push(
        ui.add_child(
            root,
            Widget::label(UiText::literal("Hi"), TextStyle::Body),
            LayoutItem::auto(),
        )
        .unwrap(),
    );
    ui.update(
        &UiInput::default(),
        VIEW,
        1.7,
        Edges::ZERO,
        &MonospaceMeasure,
        DT,
    );
    (ui, ids)
}

#[test]
fn pixel_grid_layouts_scale_exactly_at_every_integer_scale() {
    let (base, ids) = grid_ui(1);
    let base_rects: Vec<_> = ids.iter().map(|id| rect(&base, *id)).collect();
    let base_text = texts(&base.paint_list(&MonospaceMeasure))
        .into_iter()
        .map(|(t, p)| (t.to_owned(), p))
        .collect::<Vec<_>>();
    for value in [&base_rects[0].x, &base_rects[0].y, &base_rects[1].height] {
        assert_eq!(value.fract(), 0.0);
    }
    for scale in 2..=6u32 {
        let s = scale as f32;
        let (ui, ids) = grid_ui(scale);
        assert_eq!(ui.pixel_grid(), Some(scale));
        for (id, base) in ids.iter().zip(&base_rects) {
            let r = rect(&ui, *id);
            assert_eq!(
                r,
                Rect::new(base.x * s, base.y * s, base.width * s, base.height * s),
                "scale {scale}"
            );
        }
        let list = ui.paint_list(&MonospaceMeasure);
        let scaled = texts(&list);
        assert_eq!(scaled.len(), base_text.len());
        for ((text, position), (base_text, base_position)) in scaled.iter().zip(&base_text) {
            assert_eq!(text, base_text);
            assert_eq!(position.x.fract(), 0.0, "{text} at scale {scale}");
            assert_eq!(position.y.fract(), 0.0, "{text} at scale {scale}");
            assert_eq!(
                *position,
                Vec2::new(base_position.x * s, base_position.y * s)
            );
        }
    }
}

#[test]
fn pixel_grid_can_be_turned_off() {
    let (mut ui, _) = grid_ui(3);
    ui.set_pixel_grid(None);
    assert_eq!(ui.pixel_grid(), None);
    ui.set_pixel_grid(Some(0));
    assert_eq!(ui.pixel_grid(), None);
}

/// A 176 x 60 panel in the middle of a `width` wide screen, holding one that
/// is 39 wide, top centre, which holds a third.
fn centred_panel(width: f32, grid: u32) -> (Ui, [NodeId; 3]) {
    let mut ui = Ui::new(Theme::retro());
    ui.set_pixel_grid(Some(grid));
    let size = |w, h| LayoutItem::size(Length::fixed(w), Length::fixed(h));
    let free = || Widget::Panel {
        layout: PanelLayout::Absolute,
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    };
    let outer = ui.add_root(
        free(),
        LayoutItem::size(Length::Fill, Length::Fill),
        Layer::Normal,
        false,
    );
    let middle = size(176.0, 60.0).with_anchor(quasar_ui::Anchor::Center);
    let middle = ui.add_child(outer, free(), middle).unwrap();
    let title = size(39.0, 9.0).with_anchor(quasar_ui::Anchor::Top);
    let title = ui.add_child(middle, free(), title).unwrap();
    let deep = size(10.0, 5.0).with_anchor(quasar_ui::Anchor::Center);
    let deep = ui.add_child(title, free(), deep).unwrap();
    let scale = grid as f32;
    ui.update(
        &UiInput::default(),
        Rect::new(0.0, 0.0, width * scale, 101.0 * scale),
        1.0,
        Edges::ZERO,
        &MonospaceMeasure,
        DT,
    );
    (ui, [middle, title, deep])
}

#[test]
fn pixel_grid_content_keeps_its_place_in_a_panel_at_every_window_size() {
    let (ui, [middle, title, _]) = centred_panel(427.0, 3);
    assert_eq!(rect(&ui, middle).x, 125.0 * 3.0);
    assert_eq!(rect(&ui, title).x, 193.0 * 3.0);
    for grid in 1..=4 {
        for width in 200..=230 {
            let (ui, [middle, title, deep]) = centred_panel(width as f32, grid);
            let within = |inner, outer| {
                let (inner, outer) = (rect(&ui, inner), rect(&ui, outer));
                Vec2::new(inner.x - outer.x, inner.y - outer.y) * (1.0 / grid as f32)
            };
            assert_eq!(within(title, middle), Vec2::new(68.0, 0.0), "{width}");
            assert_eq!(within(deep, title), Vec2::new(14.0, 2.0), "{width}");
        }
    }
}

// ---- #63 tooltips ----

#[test]
fn tooltips_wait_for_the_delay_and_stay_on_screen() {
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        button("Sword"),
        LayoutItem::size(Length::fixed(60.0), Length::fixed(30.0))
            .with_offset(Vec2::new(330.0, 260.0)),
        Layer::Normal,
        false,
    );
    ui.set_tooltip(
        id,
        Some(Tooltip::text("A sharp sword that cuts things").with_delay(0.1)),
    )
    .unwrap();
    update(&mut ui, UiInput::default());
    let c = center(&ui, id);
    let hover = || UiInput::default().with_pointer(c.x, c.y);
    update(&mut ui, hover());
    assert!(ui.active_tooltip().is_none());
    for _ in 0..8 {
        update(&mut ui, hover());
    }
    let tip = ui.active_tooltip().expect("tooltip after delay").clone();
    assert_eq!(tip.node, id);
    assert!(
        tip.rect.x >= 0.0 && tip.rect.right() <= VIEW.right(),
        "{tip:?}"
    );
    assert!(
        tip.rect.y >= 0.0 && tip.rect.bottom() <= VIEW.bottom(),
        "{tip:?}"
    );
    assert!(
        ui.paint_list(&MonospaceMeasure)
            .iter()
            .any(|c| matches!(c, PaintCommand::Text { text, .. } if text.contains("sword")))
    );
    // Pressing a button hides it; leaving the node clears it.
    update(&mut ui, hover().pressed());
    assert!(ui.active_tooltip().is_none());
    update(&mut ui, UiInput::default().with_pointer(5.0, 5.0));
    assert!(ui.active_tooltip().is_none());
}

#[test]
fn tooltips_can_sit_below_their_node() {
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        button("Map"),
        LayoutItem::size(Length::fixed(60.0), Length::fixed(30.0))
            .with_offset(Vec2::new(20.0, 20.0)),
        Layer::Normal,
        false,
    );
    ui.set_tooltip(
        id,
        Some(
            Tooltip::text("Open the map")
                .with_delay(0.0)
                .with_placement(TooltipPlacement::Below { gap: 2.0 }),
        ),
    )
    .unwrap();
    update(&mut ui, UiInput::default());
    let c = center(&ui, id);
    update(&mut ui, UiInput::default().with_pointer(c.x, c.y));
    let tip = ui.active_tooltip().unwrap();
    assert_eq!(tip.rect.y, rect(&ui, id).bottom() + 2.0);
}

#[test]
fn a_tooltip_shows_for_the_focus_and_leaves_the_drawing_to_the_game() {
    let mut ui = Ui::new(Theme::modern());
    let root = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        },
        LayoutItem::fill(),
        Layer::Normal,
        false,
    );
    let button = |ui: &mut Ui, text: &str, y: f32| {
        let widget = Widget::Button {
            text: UiText::literal(text),
            action: None,
        };
        let mut item = LayoutItem::size(Length::Fixed(80.0), Length::Fixed(20.0));
        item.offset = Vec2::new(10.0, y);
        ui.add_child(root, widget, item).unwrap()
    };
    let one = button(&mut ui, "one", 10.0);
    let other = button(&mut ui, "other", 40.0);
    let size = Vec2::new(50.0, 30.0);
    let tip = Tooltip::text("Five apples").with_delay(0.0).with_size(size);
    let below = TooltipPlacement::Below { gap: 4.0 };
    ui.set_tooltip(one, Some(tip.clone().on_focus(below)))
        .unwrap();
    ui.set_tooltip(other, Some(tip)).unwrap();
    update(&mut ui, UiInput::default());
    ui.focus(Some(one));
    update(&mut ui, UiInput::default());
    let shown = ui.active_tooltip().unwrap();
    assert_eq!((shown.node, shown.is_own), (one, true));
    let at = rect(&ui, one);
    let expected = Rect::new(at.x, at.bottom() + 4.0, size.x, size.y);
    assert_eq!(shown.rect, expected);
    // The game draws it.
    let covers =
        |c: &PaintCommand| matches!(c, PaintCommand::Rect { rect, .. } if *rect == expected);
    assert!(!ui.paint_list(&MonospaceMeasure).iter().any(covers));

    // The other one has none for the focus.
    ui.focus(Some(other));
    update(&mut ui, UiInput::default());
    assert!(ui.active_tooltip().is_none());
    // With the mouse, what is under it counts.
    ui.focus(Some(one));
    let c = center(&ui, other);
    update(&mut ui, UiInput::default().with_pointer(c.x, c.y));
    let shown = ui.active_tooltip().unwrap();
    assert_eq!(shown.node, other);
    assert_eq!((shown.rect.x, shown.rect.y), (c.x + 12.0, c.y + 12.0));
}

#[test]
fn tooltips_flip_or_slide_at_the_edge() {
    let window = Rect::new(0.0, 0.0, 200.0, 100.0);
    let size = Vec2::new(60.0, 40.0);
    let offset = Vec2::new(6.0, -6.0);
    let place = |placement: TooltipPlacement, x: f32, y: f32| {
        let rect = placement.place(Vec2::new(x, y), Rect::ZERO, size, window, 2.0);
        (rect.x, rect.y)
    };
    let slides = TooltipPlacement::BesideCursor { offset };
    assert_eq!(place(slides, 50.0, 50.0), (62.0, 38.0));
    assert_eq!(place(slides, 50.0, 90.0), (62.0, 60.0));
    assert_eq!(place(slides, 180.0, 5.0), (108.0, 0.0));
    let flips = TooltipPlacement::FollowCursor {
        offset: Vec2::new(6.0, 6.0),
    };
    assert_eq!(place(flips, 50.0, 90.0), (62.0, 38.0));
}

// ---- #63 drag and drop ----

fn slot() -> Widget {
    Widget::Custom {
        kind: 1,
        size: Vec2::new(40.0, 40.0),
        focusable: false,
    }
}

fn inventory() -> (Ui, Vec<NodeId>) {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Stack {
                direction: StackDirection::Horizontal,
                gap: 0.0,
            },
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        },
        LayoutItem::fill(),
        Layer::Normal,
        false,
    );
    let slots: Vec<_> = (0..4)
        .map(|_| ui.add_child(root, slot(), LayoutItem::auto()).unwrap())
        .collect();
    ui.set_drag_source(slots[0], Some(DragPayload::new(7, 42)))
        .unwrap();
    for id in &slots[1..3] {
        ui.set_drop_target(*id, Some(DropTarget::kinds([7])))
            .unwrap();
    }
    ui.set_drop_target(slots[3], Some(DropTarget::kinds([8])))
        .unwrap();
    update(&mut ui, UiInput::default());
    (ui, slots)
}

fn held(button: PointerButton, x: f32, y: f32) -> UiInput {
    UiInput::default()
        .with_pointer(x, y)
        .with_button(button, ButtonState::HELD)
}

#[test]
fn drags_report_the_path_and_drop_on_accepting_targets() {
    let (mut ui, slots) = inventory();
    let b = PointerButton::Secondary;
    update(
        &mut ui,
        UiInput::default()
            .with_pointer(20.0, 20.0)
            .with_button(b, ButtonState::PRESSED),
    );
    // Below the threshold nothing starts.
    let frame = update(&mut ui, held(b, 22.0, 20.0));
    assert!(
        !frame
            .events
            .iter()
            .any(|e| matches!(e, UiEvent::DragStarted { .. }))
    );
    let frame = update(&mut ui, held(b, 30.0, 20.0));
    assert!(frame.events.contains(&UiEvent::DragStarted {
        source: slots[0],
        payload: DragPayload::new(7, 42),
        button: b,
        modifiers: Modifiers::NONE,
    }));
    let mut events = Vec::new();
    for x in [60.0, 100.0, 140.0, 100.0] {
        events.extend(update(&mut ui, held(b, x, 20.0)).events);
    }
    let entered: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            UiEvent::DragEntered { target, .. } => Some(*target),
            _ => None,
        })
        .collect();
    // Slot 3 refuses kind 7, so it is never entered.
    assert_eq!(entered, [slots[1], slots[2], slots[2]]);
    assert_eq!(ui.drag().unwrap().path, [slots[1], slots[2]]);
    assert!(
        ui.paint_list(&MonospaceMeasure)
            .iter()
            .any(|c| matches!(c, PaintCommand::DragPreview { .. }))
    );
    let frame = update(
        &mut ui,
        UiInput::default()
            .with_pointer(100.0, 20.0)
            .with_button(b, ButtonState::RELEASED),
    );
    assert!(frame.events.contains(&UiEvent::Dropped {
        source: slots[0],
        target: Some(slots[2]),
        payload: DragPayload::new(7, 42),
        button: b,
        path: vec![slots[1], slots[2]],
        position: Vec2::new(100.0, 20.0),
        modifiers: Modifiers::NONE,
        carried: false,
    }));
    assert!(ui.drag().is_none());
}

#[test]
fn drags_can_be_cancelled() {
    let (mut ui, slots) = inventory();
    let b = PointerButton::Primary;
    update(
        &mut ui,
        UiInput::default().with_pointer(20.0, 20.0).pressed(),
    );
    update(&mut ui, held(b, 60.0, 20.0));
    assert!(ui.drag().is_some());
    assert_eq!(
        ui.cancel_drag(),
        Some(UiEvent::DragCancelled {
            source: slots[0],
            payload: DragPayload::new(7, 42)
        })
    );
    let frame = update(
        &mut ui,
        UiInput::default()
            .with_pointer(60.0, 20.0)
            .with_button(b, ButtonState::RELEASED),
    );
    assert!(
        !frame
            .events
            .iter()
            .any(|e| matches!(e, UiEvent::Dropped { .. }))
    );
}

#[test]
fn a_drag_ends_with_its_source_but_not_with_a_target() {
    let (mut ui, slots) = inventory();
    let b = PointerButton::Primary;
    let start = |ui: &mut Ui| {
        let press = UiInput::default().with_pointer(20.0, 20.0).pressed();
        update(ui, press);
        update(ui, held(b, 60.0, 20.0));
        assert_eq!(ui.drag().unwrap().over, Some(slots[1]));
    };
    start(&mut ui);
    // The slot under the pointer goes; what is behind it takes its place.
    ui.remove(slots[1]).unwrap();
    update(&mut ui, held(b, 60.0, 20.0));
    assert_eq!(ui.drag().unwrap().over, Some(slots[2]));
    ui.remove(slots[0]).unwrap();
    let frame = update(&mut ui, held(b, 60.0, 20.0));
    let cancelled = UiEvent::DragCancelled {
        source: slots[0],
        payload: DragPayload::new(7, 42),
    };
    assert!(frame.events.contains(&cancelled), "{:?}", frame.events);
    assert!(ui.drag().is_none());
}

// ---- #63 virtual lists ----

fn virtual_list(rows: usize) -> (Ui, NodeId) {
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        Widget::VirtualList {
            rows,
            row_height: 20.0,
            selected: None,
            action: Some(ActionId(5)),
        },
        LayoutItem::size(Length::fixed(200.0), Length::fixed(100.0)),
        Layer::Normal,
        false,
    );
    update(&mut ui, UiInput::default());
    ui.focus(Some(id));
    (ui, id)
}

fn rows_painted(ui: &Ui) -> Vec<usize> {
    ui.paint_list(&MonospaceMeasure)
        .iter()
        .filter_map(|c| match c {
            PaintCommand::ListRow { index, .. } => Some(*index),
            _ => None,
        })
        .collect()
}

#[test]
fn virtual_lists_paint_only_visible_rows_and_follow_the_keyboard() {
    let (mut ui, id) = virtual_list(10_000);
    assert_eq!(ui.visible_rows(id), Some(0..5));
    assert_eq!(rows_painted(&ui), [0, 1, 2, 3, 4]);
    let frame = update(
        &mut ui,
        UiInput {
            down: true,
            ..UiInput::default()
        },
    );
    assert!(frame.events.contains(&UiEvent::Changed {
        id,
        value: UiValue::UInt(0)
    }));
    update(
        &mut ui,
        UiInput {
            page_down: true,
            ..UiInput::default()
        },
    );
    let frame = update(
        &mut ui,
        UiInput {
            end: true,
            ..UiInput::default()
        },
    );
    assert!(frame.events.contains(&UiEvent::Changed {
        id,
        value: UiValue::UInt(9_999)
    }));
    update(&mut ui, UiInput::default());
    assert_eq!(ui.visible_rows(id), Some(9_995..10_000));
    assert_eq!(rows_painted(&ui), (9_995..10_000).collect::<Vec<_>>());
    let frame = update(
        &mut ui,
        UiInput {
            home: true,
            ..UiInput::default()
        },
    );
    assert!(frame.events.contains(&UiEvent::Changed {
        id,
        value: UiValue::UInt(0)
    }));
    ui.scroll_to_row(id, 500).unwrap();
    update(&mut ui, UiInput::default());
    assert!(ui.visible_rows(id).unwrap().contains(&500));
    // Enter fires the action.
    let frame = update(
        &mut ui,
        UiInput {
            activate: true,
            ..UiInput::default()
        },
    );
    assert!(frame.events.contains(&UiEvent::Pressed(ActionId(5))));
}

#[test]
fn virtual_lists_select_rows_on_click() {
    let (mut ui, id) = virtual_list(100);
    let r = rect(&ui, id);
    let frame = update(
        &mut ui,
        UiInput::default()
            .with_pointer(r.x + 5.0, r.y + 45.0)
            .pressed(),
    );
    assert!(frame.events.contains(&UiEvent::Changed {
        id,
        value: UiValue::UInt(2)
    }));
    let painted = ui.paint_list(&MonospaceMeasure);
    assert!(painted.iter().any(|c| matches!(
        c,
        PaintCommand::ListRow {
            index: 2,
            selected: true,
            ..
        }
    )));
}

#[test]
fn only_a_primary_double_click_on_the_chosen_row_opens_it() {
    // Three rows of 20 in a list of 100.
    let (mut ui, id) = virtual_list(3);
    let r = rect(&ui, id);
    let mut double = |button, y| {
        // Later than a double-click with what was before.
        let rest = UiInput::default().with_pointer(r.x + 5.0, r.y + y);
        update_dt(&mut ui, rest.clone(), 1.0);
        let mut opened = 0;
        for state in [ButtonState::PRESSED, ButtonState::RELEASED].repeat(2) {
            let frame = update(&mut ui, rest.clone().with_button(button, state));
            let action = UiEvent::Pressed(ActionId(5));
            opened += frame.events.iter().filter(|e| **e == action).count();
        }
        opened
    };
    assert_eq!(double(PointerButton::Primary, 30.0), 1);
    assert_eq!(double(PointerButton::Secondary, 30.0), 0, "another button");
    assert_eq!(double(PointerButton::Primary, 90.0), 0, "below the rows");
}

#[test]
fn a_virtual_list_of_a_million_rows_paints_those_in_view() {
    let (mut ui, id) = virtual_list(1_000_000);
    ui.scroll_to_row(id, 654_321).unwrap();
    update(&mut ui, UiInput::default());
    // A row of 20 each, in a list of 100.
    assert_eq!(rows_painted(&ui), (654_317..654_322).collect::<Vec<_>>());
}

// ---- #55 clipboard ----

fn field(password: bool) -> (Ui, NodeId, Arc<Mutex<Option<String>>>) {
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        text_input("hello world", password),
        LayoutItem::size(Length::fixed(200.0), Length::fixed(24.0)),
        Layer::Normal,
        false,
    );
    let store = Arc::new(Mutex::new(None));
    let (get, set) = (store.clone(), store.clone());
    ui.set_clipboard(Box::new(quasar_ui::FnClipboard::new(
        move || get.lock().unwrap().clone(),
        move |text| *set.lock().unwrap() = Some(text),
    )));
    update(&mut ui, UiInput::default());
    ui.focus(Some(id));
    (ui, id, store)
}

fn field_text(ui: &Ui, id: NodeId) -> String {
    match &ui.node(id).unwrap().widget {
        Widget::TextInput { text, .. } => text.clone(),
        _ => unreachable!(),
    }
}

#[test]
fn text_fields_copy_cut_and_paste_through_the_clipboard() {
    let (mut ui, id, store) = field(false);
    update(
        &mut ui,
        UiInput {
            select_all: true,
            ..UiInput::default()
        },
    );
    update(
        &mut ui,
        UiInput {
            copy: true,
            ..UiInput::default()
        },
    );
    assert_eq!(store.lock().unwrap().as_deref(), Some("hello world"));
    assert_eq!(field_text(&ui, id), "hello world");
    let frame = update(
        &mut ui,
        UiInput {
            cut: true,
            ..UiInput::default()
        },
    );
    assert_eq!(field_text(&ui, id), "");
    assert!(frame.events.contains(&UiEvent::TextChanged {
        id,
        text: String::new()
    }));
    *store.lock().unwrap() = Some("two\nlines\r\n\tand tab".into());
    update(
        &mut ui,
        UiInput {
            paste: true,
            ..UiInput::default()
        },
    );
    assert_eq!(field_text(&ui, id), "two lines  and tab");
    // Paste lands at the caret, before text typed in the same frame.
    update(
        &mut ui,
        UiInput {
            home: true,
            ..UiInput::default()
        },
    );
    *store.lock().unwrap() = Some("A".into());
    update(
        &mut ui,
        UiInput {
            paste: true,
            text: "B".into(),
            ..UiInput::default()
        },
    );
    assert_eq!(field_text(&ui, id), "ABtwo lines  and tab");
}

#[test]
fn password_fields_paste_but_never_copy_or_cut() {
    let (mut ui, id, store) = field(true);
    update(
        &mut ui,
        UiInput {
            select_all: true,
            ..UiInput::default()
        },
    );
    update(
        &mut ui,
        UiInput {
            copy: true,
            ..UiInput::default()
        },
    );
    update(
        &mut ui,
        UiInput {
            cut: true,
            ..UiInput::default()
        },
    );
    assert_eq!(*store.lock().unwrap(), None);
    assert_eq!(field_text(&ui, id), "hello world");
    *store.lock().unwrap() = Some("secret".into());
    update(
        &mut ui,
        UiInput {
            paste: true,
            ..UiInput::default()
        },
    );
    assert_eq!(field_text(&ui, id), "secret");
}

#[test]
fn the_default_clipboard_works_inside_the_game() {
    let mut ui = Ui::new(Theme::retro());
    let a = ui.add_root(
        text_input("copy me", false),
        LayoutItem::auto(),
        Layer::Normal,
        false,
    );
    let b = ui.add_root(
        text_input("", false),
        LayoutItem::auto().with_offset(Vec2::new(0.0, 40.0)),
        Layer::Normal,
        false,
    );
    update(&mut ui, UiInput::default());
    ui.focus(Some(a));
    update(
        &mut ui,
        UiInput {
            select_all: true,
            ..UiInput::default()
        },
    );
    update(
        &mut ui,
        UiInput {
            copy: true,
            ..UiInput::default()
        },
    );
    ui.focus(Some(b));
    update(
        &mut ui,
        UiInput {
            paste: true,
            ..UiInput::default()
        },
    );
    assert_eq!(field_text(&ui, b), "copy me");
    assert_eq!(ui.clipboard_mut().get().as_deref(), Some("copy me"));
    let mut memory = MemoryClipboard::default();
    memory.set("x".into());
    assert_eq!(memory.get().as_deref(), Some("x"));
}

// ---- quasar-input adapter: other buttons, modifiers, repeats, clipboard keys ----

#[cfg(feature = "input")]
#[test]
fn input_adapter_maps_buttons_modifiers_repeats_and_clipboard_keys() {
    use quasar_input::{InputState, Key, KeyState, MouseButton};
    use quasar_ui::{UiBindings, from_frame_input};
    let bindings = UiBindings::default();
    let mut state = InputState::default();
    state.cursor_physical = Some((10.0, 20.0));
    state.mouse_button(MouseButton::Right, true);
    state.mouse_button(MouseButton::Middle, true);
    state.key_event(Some(Key::ControlLeft), KeyState::Pressed, None);
    state.key_event(Some(Key::KeyC), KeyState::Pressed, None);
    let input = from_frame_input(&state.frame(1), &bindings);
    assert_eq!(input.secondary, ButtonState::PRESSED);
    assert!(input.middle.pressed);
    assert!(input.modifiers.control);
    assert!(input.copy && !input.paste && !input.cut);
    assert_eq!(input.pointer, Some(Vec2::new(10.0, 20.0)));
    state.consume_edges();

    // Held keys repeat Backspace and arrows; Ctrl+V repeats paste.
    state.key_event(Some(Key::Backspace), KeyState::Pressed, None);
    state.consume_edges();
    state.key_event(Some(Key::Backspace), KeyState::Repeat, None);
    state.key_event(Some(Key::KeyV), KeyState::Pressed, None);
    let input = from_frame_input(&state.frame(2), &bindings);
    assert!(input.backspace && input.paste);
    assert!(input.secondary.down && !input.secondary.pressed);
    state.consume_edges();
    state.mouse_button(MouseButton::Right, false);
    let input = from_frame_input(&state.frame(3), &bindings);
    assert!(input.secondary.released);
}

fn plain_list(items: usize, height: f32) -> (Ui, NodeId) {
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        Widget::List {
            items: (0..items)
                .map(|i| UiText::literal(format!("item {i}")))
                .collect(),
            selected: 0,
            scroll: 0,
            action: None,
        },
        LayoutItem::size(Length::fixed(200.0), Length::fixed(height)),
        Layer::Normal,
        false,
    );
    update(&mut ui, UiInput::default());
    (ui, id)
}

fn list_texts(ui: &Ui) -> Vec<String> {
    ui.paint_list(&MonospaceMeasure)
        .iter()
        .filter_map(|c| match c {
            PaintCommand::Text { text, .. } => Some(text.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn lists_fill_their_height_scroll_with_the_wheel_and_follow_the_keyboard() {
    let row = Theme::retro().row_height;
    let (mut ui, id) = plain_list(40, row * 20.0);
    // Every row that fits is painted (lists used to stop at 8).
    let texts = list_texts(&ui);
    assert_eq!(texts.len(), 20, "{texts:?}");
    assert_eq!(texts[19], "item 19");
    // The wheel scrolls by rows and stops with the list full.
    update(
        &mut ui,
        UiInput {
            pointer: Some(Vec2::new(10.0, 10.0)),
            scroll: Vec2::new(0.0, -3.0),
            ..UiInput::default()
        },
    );
    assert_eq!(ui.list_scroll(id), Some(3));
    for _ in 0..20 {
        update(
            &mut ui,
            UiInput {
                pointer: Some(Vec2::new(10.0, 10.0)),
                scroll: Vec2::new(0.0, -3.0),
                ..UiInput::default()
            },
        );
    }
    assert_eq!(ui.list_scroll(id), Some(20));
    assert_eq!(list_texts(&ui).last().map(String::as_str), Some("item 39"));
    // Keyboard selection scrolls the selected row into view.
    ui.set_list_scroll(id, 0).unwrap();
    ui.focus(Some(id));
    for _ in 0..25 {
        update(
            &mut ui,
            UiInput {
                down: true,
                ..UiInput::default()
            },
        );
    }
    let scroll = ui.list_scroll(id).unwrap();
    assert!((scroll..scroll + 20).contains(&25), "scroll {scroll}");
}

#[test]
fn selects_open_an_option_list_and_pick_from_it() {
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        Widget::Select {
            label: UiText::literal("Mode"),
            options: ["fast", "fancy", "fair"]
                .into_iter()
                .map(UiText::literal)
                .collect(),
            selected: 0,
            action: Some(ActionId(9)),
        },
        LayoutItem::size(Length::fixed(160.0), Length::fixed(24.0)),
        Layer::Normal,
        false,
    );
    update(&mut ui, UiInput::default());
    let click = |ui: &mut Ui, at: Vec2| {
        update(
            ui,
            UiInput {
                pointer: Some(at),
                primary_down: true,
                primary_pressed: true,
                ..UiInput::default()
            },
        )
    };
    // A click opens the list instead of stepping to the next option.
    let frame = click(&mut ui, Vec2::new(20.0, 12.0));
    assert!(
        !frame
            .events
            .iter()
            .any(|e| matches!(e, UiEvent::Changed { .. }))
    );
    assert_eq!(ui.open_select(), Some(id));
    let texts: Vec<String> = list_texts(&ui);
    assert!(texts.contains(&"fair".to_owned()), "{texts:?}");
    // Choosing an option sets it, fires the action and closes the list.
    let fair = ui.select_option_rect(id, 2).unwrap();
    let frame = click(&mut ui, Vec2::new(fair.x + 5.0, fair.y + fair.height / 2.0));
    assert!(frame.events.contains(&UiEvent::Changed {
        id,
        value: UiValue::UInt(2)
    }));
    assert!(frame.events.contains(&UiEvent::Pressed(ActionId(9))));
    assert_eq!(ui.open_select(), None);
    // A click outside closes it without a change; Escape does too.
    click(&mut ui, Vec2::new(20.0, 12.0));
    let frame = click(&mut ui, Vec2::new(390.0, 290.0));
    assert!(frame.events.is_empty());
    assert_eq!(ui.open_select(), None);
    click(&mut ui, Vec2::new(20.0, 12.0));
    update(
        &mut ui,
        UiInput {
            cancel: true,
            ..UiInput::default()
        },
    );
    assert_eq!(ui.open_select(), None);
}

#[test]
fn a_fade_ends_while_an_option_list_is_open() {
    for rate in [18.0, 0.0] {
        let mut theme = Theme::retro();
        theme.transition_rate = rate;
        let mut ui = Ui::new(theme);
        let id = ui.add_root(
            Widget::Select {
                label: UiText::literal("Mode"),
                options: vec![UiText::literal("fast"), UiText::literal("fair")],
                selected: 0,
                action: None,
            },
            LayoutItem::size(Length::fixed(160.0), Length::fixed(24.0)),
            Layer::Normal,
            false,
        );
        let at = UiInput::default().with_pointer(20.0, 12.0);
        update(&mut ui, at.clone().pressed());
        assert_eq!(ui.open_select(), Some(id));
        for _ in 0..60 {
            update(&mut ui, at.clone());
        }
        assert_eq!(ui.next_change(), None, "rate {rate}");
        assert_eq!(ui.node(id).unwrap().state.hover_t, 1.0);
    }
}

#[test]
fn paint_overflow_clips_a_node_to_its_parent_only() {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(panel(false, 10.0), LayoutItem::fill(), Layer::Normal, false);
    let row = ui
        .add_child(
            root,
            Widget::Button {
                text: UiText::literal("Row"),
                action: Some(ActionId(1)),
            },
            LayoutItem::size(Length::fixed(100.0), Length::fixed(30.0)),
        )
        .unwrap();
    update(&mut ui, UiInput::default());
    let clip_of = |ui: &Ui| {
        let paint = ui.paint_list(&MonospaceMeasure);
        let entry = ui
            .layout_entries()
            .iter()
            .find(|entry| entry.id == row)
            .cloned()
            .unwrap();
        let first = paint
            .iter()
            .position(|c| matches!(c, PaintCommand::PushClip(r) if *r == entry.paint_clip));
        (entry, first.is_some())
    };
    let (entry, found) = clip_of(&ui);
    assert!(found);
    assert_eq!(entry.paint_clip, entry.clip, "own rectangle by default");
    ui.set_paint_overflow(row, true).unwrap();
    update(&mut ui, UiInput::default());
    let (entry, found) = clip_of(&ui);
    assert!(found);
    let root_rect = ui
        .layout_entries()
        .iter()
        .find(|e| e.id == root)
        .unwrap()
        .clip;
    assert_eq!(entry.paint_clip, root_rect, "the parent's clip");
    assert_eq!(
        entry.clip,
        entry.rect.intersection(root_rect),
        "hit clip unchanged"
    );
}

// ---- #268 gradients, #269 tints and textures of unknown size ----

fn gradients(list: &[PaintCommand]) -> Vec<(Rect, Gradient)> {
    list.iter()
        .filter_map(|c| match c {
            PaintCommand::Gradient { rect, gradient } => Some((*rect, *gradient)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_gradient_is_one_command_between_the_background_and_the_border() {
    let (top, bottom) = (Color::rgba(0, 0, 0, 200), Color::TRANSPARENT);
    let (back, edge) = (Color::rgb(1, 2, 3), Color::rgb(9, 8, 7));
    let gradient = Gradient::vertical(top, bottom);
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        button("Ok"),
        LayoutItem::size(Length::fixed(100.0), Length::fixed(30.0)),
        Layer::Normal,
        false,
    );
    let style = NodeStyle::filled(back)
        .with_gradient(gradient)
        .with_border(1.0, edge);
    ui.set_style(id, Some(style)).unwrap();
    update_with(&mut ui, UiInput::default(), 2.0, &MonospaceMeasure);
    let r = rect(&ui, id);
    let list = ui.paint_list(&MonospaceMeasure);
    assert_eq!(gradients(&list), [(r, gradient)]);
    let place = |wanted: &dyn Fn(&PaintCommand) -> bool| list.iter().position(wanted).unwrap();
    let color = |wanted: Color| {
        place(&move |c| matches!(c, PaintCommand::Rect { color, .. } if *color == wanted))
    };
    let shade = place(&|c| matches!(c, PaintCommand::Gradient { .. }));
    assert!(place(&|c| matches!(c, PaintCommand::PushClip(_))) < color(back));
    assert!(color(back) < shade && shade < color(edge));
    // It is a background: a button on it has no fill of its own at rest.
    ui.set_style(id, Some(NodeStyle::shaded(gradient))).unwrap();
    let list = ui.paint_list(&MonospaceMeasure);
    let fill = ui.theme().button;
    let filled = |c: &PaintCommand| matches!(c, PaintCommand::Rect { color, .. } if *color == fill);
    assert!(!list.iter().any(filled));
    // One that cannot be seen is not painted.
    let nothing = Gradient::vertical(Color::TRANSPARENT, Color::rgba(5, 5, 5, 0));
    ui.set_style(id, Some(NodeStyle::shaded(nothing))).unwrap();
    assert!(gradients(&ui.paint_list(&MonospaceMeasure)).is_empty());
}

#[test]
fn a_gradient_follows_rounded_corners() {
    let gradient = Gradient {
        top_left: Color::rgba(0, 100, 0, 255),
        top_right: Color::rgba(200, 100, 0, 255),
        bottom_left: Color::rgba(0, 100, 200, 55),
        bottom_right: Color::rgba(200, 100, 200, 55),
    };
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        panel(false, 0.0),
        LayoutItem::size(Length::fixed(100.0), Length::fixed(50.0)),
        Layer::Normal,
        false,
    );
    let style = |style: NodeStyle| Some(style.with_radius(10.0));
    ui.set_style(id, style(NodeStyle::shaded(gradient)))
        .unwrap();
    update(&mut ui, UiInput::default());
    let r = rect(&ui, id);
    let parts = gradients(&ui.paint_list(&MonospaceMeasure));
    let rects: Vec<_> = parts.iter().map(|(rect, _)| *rect).collect();
    assert!(rects.len() > 1);
    assert_eq!(rects, quasar_ui::rounded_rect_spans(r, 10.0));
    // Each part has the colours the whole gradient has there.
    for (part, colors) in parts {
        let points = [
            (part.x, part.y),
            (part.right(), part.y),
            (part.x, part.bottom()),
            (part.right(), part.bottom()),
        ];
        for ((x, y), color) in points.into_iter().zip(colors.corners()) {
            let (across, down) = ((x - r.x) / r.width, (y - r.y) / r.height);
            let expected = [200.0 * across, 100.0, 200.0 * down, 255.0 - 200.0 * down];
            let got = [color.r, color.g, color.b, color.a].map(f32::from);
            for (got, expected) in got.into_iter().zip(expected) {
                assert!((got - expected).abs() <= 2.0, "{color:?} at {x}, {y}");
            }
        }
    }
    let sides = Gradient::horizontal(Color::BLACK, Color::WHITE);
    let middle = sides.part(r, Rect::new(r.x + 50.0, r.y, 50.0, 10.0));
    assert_eq!(middle.top_left, middle.bottom_left);
    assert!((126..=128).contains(&middle.top_left.r));
    assert_eq!(middle.top_right, Color::WHITE);
}

#[test]
fn images_have_a_tint_and_sprites_need_no_size() {
    let blue = Color::rgb(40, 90, 250);
    let whole = |list: &[PaintCommand]| -> Vec<(u64, Rect, Option<Rect>, Color)> {
        list.iter()
            .filter_map(|c| match c {
                PaintCommand::Sprite {
                    image,
                    rect,
                    source,
                    tint,
                } => Some((*image, *rect, *source, *tint)),
                _ => None,
            })
            .collect()
    };
    let mut ui = Ui::new(Theme::retro());
    let item = LayoutItem::size(Length::fixed(24.0), Length::fixed(24.0));
    let icon = Widget::Image {
        image: 5,
        source: None,
        size: Vec2::new(24.0, 24.0),
        tint: blue,
    };
    let icon = ui.add_root(icon, item, Layer::Normal, false);
    update(&mut ui, UiInput::default());
    let r = rect(&ui, icon);
    assert_eq!(
        whole(&ui.paint_list(&MonospaceMeasure)),
        [(5, r, None, blue)]
    );
    // A picture from a file has the tint too, once it is there.
    ui.set_picture(icon, Some(quasar_ui::Picture::new("a.png")))
        .unwrap();
    let loading = whole(&ui.paint_list(&MonospaceMeasure));
    assert_eq!(loading, [(5, r, None, blue)]);
    let ready = quasar_ui::PictureProgress::Ready {
        image: 77,
        width: 24,
        height: 24,
    };
    ui.set_picture_progress(icon, ready).unwrap();
    assert_eq!(
        whole(&ui.paint_list(&MonospaceMeasure)),
        [(77, r, None, blue)]
    );

    // The same as a background, and as a theme's sprite.
    let slice = SpriteSlice::whole(8).with_tint(blue);
    assert!(nine_slice(r, &slice, 1.0).is_empty());
    let mut theme = Theme::retro();
    theme.sprites.button = SpriteStyle::uniform(SpriteSlice::whole(3));
    theme.sprites.text_input = SpriteStyle::uniform(SpriteSlice::whole(4));
    let mut ui = Ui::new(theme);
    let root = ui.add_root(panel(false, 0.0), LayoutItem::fill(), Layer::Normal, false);
    ui.set_sprites(root, Some(SpriteStyle::uniform(slice)))
        .unwrap();
    let ok = ui.add_child(root, button("Ok"), item).unwrap();
    let name = ui.add_child(root, text_input("x", false), item).unwrap();
    update(&mut ui, UiInput::default());
    let list = ui.paint_list(&MonospaceMeasure);
    assert!(nine_slices(&list).is_empty());
    assert_eq!(
        whole(&list),
        [
            (8, rect(&ui, root), None, blue),
            (3, rect(&ui, ok), None, Color::WHITE),
            (4, rect(&ui, name), None, Color::WHITE),
        ]
    );
}

/// Letters of different widths, in lines higher than the font.
struct Letters;
impl TextMeasure for Letters {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        let width = |ch| if ch == 'i' { 0.2 } else { 1.0 };
        let sum: f32 = text.chars().map(width).sum();
        Vec2::new(sum * size, size * 1.5)
    }
}

fn single(widget: Widget, width: f32, height: f32) -> (Ui, NodeId) {
    let mut ui = Ui::new(Theme::modern());
    let item = LayoutItem::size(Length::fixed(width), Length::fixed(height));
    let id = ui.add_root(widget, item, Layer::Normal, false);
    update_with(&mut ui, UiInput::default(), 1.0, &Letters);
    (ui, id)
}

fn select() -> Widget {
    Widget::Select {
        label: UiText::literal("Mode"),
        options: vec![UiText::literal("Easy")],
        selected: 0,
        action: None,
    }
}

fn checkbox() -> Widget {
    Widget::Checkbox {
        label: UiText::literal("Sound"),
        checked: false,
        action: None,
    }
}

fn tabs() -> Widget {
    Widget::Tabs {
        tabs: vec![UiText::literal("One"), UiText::literal("Two")],
        selected: 0,
        action: None,
    }
}

fn binding() -> Widget {
    Widget::Binding {
        action: "jump".into(),
        label: UiText::literal("Jump"),
        value: "Space".into(),
    }
}

#[test]
fn text_stands_in_the_middle_by_the_height_of_its_line() {
    let label = Widget::label(UiText::literal("Hi"), TextStyle::Body);
    let input = text_input("Hi", false);
    for widget in [label, button("Hi"), checkbox(), tabs(), input] {
        let (ui, id) = single(widget, 200.0, 60.0);
        let line = Letters.measure("M", ui.theme().font_size).y;
        let list = ui.paint_list(&Letters);
        let texts = texts(&list);
        assert!(!texts.is_empty());
        for (text, at) in texts {
            assert_eq!(at.y + line * 0.5, rect(&ui, id).center().y, "{text}");
        }
    }
}

fn text_colors(ui: &Ui) -> Vec<Color> {
    let list = ui.paint_list(&Letters);
    let color = |command| match command {
        PaintCommand::Text { color, .. } => Some(color),
        _ => None,
    };
    list.into_iter().filter_map(color).collect()
}

#[test]
fn everything_that_can_be_disabled_shows_it() {
    let slider = Widget::Slider {
        label: UiText::literal("Volume"),
        value: 0.5,
        min: 0.0,
        max: 1.0,
        step: 0.1,
        action: None,
    };
    let list = Widget::List {
        items: vec![UiText::literal("One")],
        selected: 0,
        scroll: 0,
        action: None,
    };
    let input = text_input("Hi", false);
    let all = [
        button("Hi"),
        checkbox(),
        select(),
        tabs(),
        binding(),
        slider,
        list,
        input,
    ];
    for widget in all {
        let (mut ui, id) = single(widget, 200.0, 60.0);
        let disabled = ui.theme().disabled;
        assert!(!text_colors(&ui).contains(&disabled));
        ui.set_enabled(id, false).unwrap();
        update_with(&mut ui, UiInput::default(), 1.0, &Letters);
        let colors = text_colors(&ui);
        assert!(!colors.is_empty());
        assert!(colors.iter().all(|color| *color == disabled), "{colors:?}");
    }
    // Plain text has nothing to disable.
    let label = Widget::label(UiText::literal("Hi"), TextStyle::Body);
    let (mut ui, id) = single(label, 200.0, 60.0);
    ui.set_enabled(id, false).unwrap();
    assert_eq!(text_colors(&ui), [ui.theme().text]);
}

#[test]
fn selects_and_bindings_light_up_like_buttons() {
    for widget in [button("Hi"), select(), binding()] {
        let (mut ui, id) = single(widget, 200.0, 60.0);
        ui.set_hover_policy(quasar_ui::HoverPolicy::Independent);
        ui.focus(None);
        update_with(&mut ui, UiInput::default(), 1.0, &Letters);
        let fill = |ui: &Ui| {
            let list = ui.paint_list(&Letters);
            list.into_iter().find_map(|command| match command {
                PaintCommand::Rect { color, .. } => Some(color),
                _ => None,
            })
        };
        assert_eq!(fill(&ui), Some(ui.theme().button));
        let over = UiInput {
            pointer: Some(center(&ui, id)),
            ..UiInput::default()
        };
        update_with(&mut ui, over, 1.0, &Letters);
        assert_eq!(fill(&ui), Some(ui.theme().button_hover));
    }
}

#[test]
fn a_password_is_measured_as_the_asterisks_it_shows() {
    let (mut ui, id) = single(text_input("iiiiiiiiii", true), 80.0, 30.0);
    let (font, padding) = (ui.theme().font_size, ui.theme().padding);
    ui.focus(Some(id));
    // At the end of ten asterisks, the caret is in view.
    let end = UiInput {
        end: true,
        ..UiInput::default()
    };
    update_with(&mut ui, end, 1.0, &Letters);
    let scroll = ui.node(id).unwrap().text_scroll;
    assert!(scroll >= 10.0 * font - (80.0 - 2.0 * padding), "{scroll}");
    let home = UiInput {
        home: true,
        ..UiInput::default()
    };
    update_with(&mut ui, home, 1.0, &Letters);
    let at = rect(&ui, id);
    let click = UiInput {
        pointer: Some(Vec2::new(at.x + padding + 2.0 * font, at.center().y)),
        primary_down: true,
        primary_pressed: true,
        ..UiInput::default()
    };
    update_with(&mut ui, click, 1.0, &Letters);
    let Widget::TextInput { cursor, .. } = ui.node(id).unwrap().widget else {
        unreachable!()
    };
    assert_eq!(cursor, 2);
}

#[test]
fn what_an_input_method_composes_is_painted_at_the_caret() {
    let area = Widget::TextArea {
        text: String::new(),
        placeholder: UiText::literal("Notes"),
        cursor: 0,
        anchor: 0,
        max_len: usize::MAX,
        rows: 2,
        action: None,
    };
    let mut field = text_input("", false);
    if let Widget::TextInput { placeholder, .. } = &mut field {
        *placeholder = UiText::literal("Name");
    }
    for widget in [field, area] {
        let (mut ui, id) = single(widget, 200.0, 60.0);
        ui.focus(Some(id));
        let compose = UiInput {
            preedit: "ka".into(),
            ..UiInput::default()
        };
        update_with(&mut ui, compose, 1.0, &Letters);
        let list = ui.paint_list(&Letters);
        // It takes the place of the hint.
        let x = rect(&ui, id).x + ui.theme().padding;
        let shown = texts(&list);
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!((shown[0].0, shown[0].1.x), ("ka", x));
    }
    // At the end of a full field it moves back to be seen.
    let (mut ui, id) = single(text_input("aaaaaaaaaa", false), 80.0, 30.0);
    ui.focus(Some(id));
    let end = UiInput {
        end: true,
        preedit: "ka".into(),
        ..UiInput::default()
    };
    update_with(&mut ui, end, 1.0, &Letters);
    let list = ui.paint_list(&Letters);
    let (_, at) = *texts(&list).last().unwrap();
    let right = rect(&ui, id).right() - ui.theme().padding;
    assert_eq!(at.x + 2.0 * ui.theme().font_size, right);
}

#[test]
fn an_option_list_longer_than_the_window_scrolls() {
    let options = (0..40).map(|i| UiText::literal(format!("option {i}")));
    let mut languages = select();
    if let Widget::Select {
        options: list,
        selected,
        ..
    } = &mut languages
    {
        *list = options.collect();
        *selected = 30;
    }
    let (mut ui, id) = single(languages, 200.0, 30.0);
    ui.set_open_select(Some(id));
    let shown = |ui: &Ui| -> Vec<usize> {
        let shows = |i: &usize| ui.select_option_rect(id, *i).is_some();
        (0..40).filter(shows).collect()
    };
    let window = ui.viewport();
    let check = |ui: &Ui| {
        let shown = shown(ui);
        assert!(shown.len() > 3 && shown.len() < 40);
        assert!(shown.is_sorted_by(|a, b| a + 1 == *b), "{shown:?}");
        for option in &shown {
            let rect = ui.select_option_rect(id, *option).unwrap();
            assert!(rect.y >= window.y && rect.bottom() <= window.bottom());
        }
        let list = ui.paint_list(&Letters);
        let texts = texts(&list);
        let options = texts.iter().filter(|(t, _)| t.starts_with("option"));
        // Those of the list, and the one chosen in the widget itself.
        assert_eq!(options.count(), shown.len() + 1);
        shown
    };
    // It opens where the selection is.
    assert!(check(&ui).contains(&30));
    // The arrow keys keep it in view, from the end to the start too.
    let down = UiInput {
        down: true,
        ..UiInput::default()
    };
    for chosen in (31..40).chain([0, 1]) {
        update_with(&mut ui, down.clone(), 1.0, &Letters);
        assert!(check(&ui).contains(&chosen), "{chosen}");
    }
    // The wheel moves it, up to its end, and a click takes what is there.
    let over = ui.select_option_rect(id, 1).unwrap().center();
    let wheel = |rows: f32| UiInput {
        scroll: Vec2::new(0.0, -rows),
        pointer: Some(over),
        ..UiInput::default()
    };
    update_with(&mut ui, wheel(4.0), 1.0, &Letters);
    // A touchpad moves it by parts of a row.
    let row = ui.theme().row_height;
    for part in 1..=4 {
        let touch = UiInput {
            scroll_pixels: Vec2::new(0.0, -row / 4.0),
            ..wheel(0.0)
        };
        update_with(&mut ui, touch, 1.0, &Letters);
        assert_eq!(check(&ui)[0], 4 + part / 4);
    }
    update_with(&mut ui, wheel(100.0), 1.0, &Letters);
    assert_eq!(check(&ui).last(), Some(&39));
    let last = ui.select_option_rect(id, 39).unwrap().center();
    let click = UiInput::default().with_pointer(last.x, last.y).pressed();
    let frame = update_with(&mut ui, click, 1.0, &Letters);
    let value = UiValue::UInt(39);
    assert!(frame.events.contains(&UiEvent::Changed { id, value }));
}
