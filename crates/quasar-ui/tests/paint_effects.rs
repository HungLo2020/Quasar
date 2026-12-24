//! Turned and masked nodes (#289), and blend modes of fills, pictures,
//! selections and carets (#290).
use quasar_ui::{
    Blend, Color, Edges, Layer, LayoutItem, Length, MonospaceMeasure, NodeId, NodeStyle,
    PaintCommand, PaintMask, PaintTransform, PanelLayout, Rect, SelectionStyle, Theme, Ui, UiError,
    UiInput, UiText, Vec2, Widget,
};
use std::f32::consts::FRAC_PI_2;

const VIEW: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);

fn settle(ui: &mut Ui) {
    for _ in 0..30 {
        ui.update(
            &UiInput::default(),
            VIEW,
            1.0,
            Edges::ZERO,
            &MonospaceMeasure,
            1.0 / 30.0,
        );
    }
}

fn panel(clip: bool) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Absolute,
        padding: Edges::ZERO,
        clip,
        scrollable: false,
    }
}

fn picture(image: u64) -> Widget {
    Widget::Image {
        image,
        source: None,
        size: Vec2::new(1.0, 1.0),
        tint: Color::WHITE,
    }
}

fn at(x: f32, y: f32, width: f32, height: f32) -> LayoutItem {
    LayoutItem {
        offset: Vec2::new(x, y),
        ..LayoutItem::size(Length::fixed(width), Length::fixed(height))
    }
}

/// A frame of 40 x 40 at (30, 30) that cuts off a ground of 80 x 80 around
/// the same middle, with a mark near the ground's corner, outside the frame.
struct Map {
    ui: Ui,
    frame: NodeId,
    ground: NodeId,
    mark: NodeId,
}

fn map() -> Map {
    let mut ui = Ui::new(Theme::modern());
    let root = ui.add_root(panel(false), LayoutItem::fill(), Layer::Normal, false);
    let clear = Some(NodeStyle::transparent());
    ui.set_style(root, clear).unwrap();
    let frame = ui
        .add_child(root, panel(true), at(30.0, 30.0, 40.0, 40.0))
        .unwrap();
    ui.set_style(frame, clear).unwrap();
    let ground = ui
        .add_child(frame, panel(false), at(-20.0, -20.0, 80.0, 80.0))
        .unwrap();
    ui.set_style(ground, Some(NodeStyle::filled(Color::rgb(0, 0, 200))))
        .unwrap();
    // Its middle is (40, -35) from that of the map.
    let mark = ui
        .add_child(ground, picture(7), at(35.0, 0.0, 10.0, 10.0))
        .unwrap();
    settle(&mut ui);
    Map {
        ui,
        frame,
        ground,
        mark,
    }
}

fn sprites(list: &[PaintCommand]) -> usize {
    let sprite = |c: &&PaintCommand| matches!(c, PaintCommand::Sprite { .. });
    list.iter().filter(sprite).count()
}

/// Every push has its pop, in order.
fn balanced(list: &[PaintCommand]) {
    let mut open = Vec::new();
    for command in list {
        match command {
            PaintCommand::PushClip(_) => open.push("clip"),
            PaintCommand::PushTransform(_) => open.push("transform"),
            PaintCommand::PushMask { .. } => open.push("mask"),
            PaintCommand::PushBlend(_) => open.push("blend"),
            PaintCommand::PopClip => assert_eq!(open.pop(), Some("clip")),
            PaintCommand::PopTransform => assert_eq!(open.pop(), Some("transform")),
            PaintCommand::PopMask => assert_eq!(open.pop(), Some("mask")),
            PaintCommand::PopBlend => assert_eq!(open.pop(), Some("blend")),
            _ => {}
        }
    }
    assert!(open.is_empty(), "{open:?}");
}

fn near(a: Vec2, b: Vec2) {
    assert!(
        (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01,
        "{a:?} {b:?}"
    );
}

#[test]
fn a_turned_node_takes_its_children_along_without_a_new_layout() {
    let Map {
        mut ui,
        ground,
        mark,
        ..
    } = map();
    let before = ui.layout_entries().to_vec();
    // The mark lies above the frame, which cuts it off.
    assert_eq!(sprites(&ui.paint_list(&MonospaceMeasure)), 0);

    ui.set_paint_transform(ground, Some(PaintTransform::turned(FRAC_PI_2)))
        .unwrap();
    let list = ui.paint_list(&MonospaceMeasure);
    assert_eq!(ui.layout_entries(), before);
    balanced(&list);
    let matrix = list
        .iter()
        .find_map(|c| match c {
            PaintCommand::PushTransform(matrix) => Some(*matrix),
            _ => None,
        })
        .unwrap();
    // Clockwise about the middle: up goes to the right.
    near(matrix.point(Vec2::new(50.0, 50.0)), Vec2::new(50.0, 50.0));
    near(matrix.point(Vec2::new(50.0, 15.0)), Vec2::new(85.0, 50.0));
    assert_eq!(sprites(&list), 0, "still outside, to the right");

    // Half as large, the mark is in the frame. Its layout never was.
    let small = PaintTransform::turned(FRAC_PI_2).with_scale(0.5, 0.5);
    ui.set_paint_transform(ground, Some(small)).unwrap();
    let list = ui.paint_list(&MonospaceMeasure);
    assert_eq!(sprites(&list), 1);
    let place = list
        .iter()
        .position(|c| matches!(c, PaintCommand::Sprite { .. }))
        .unwrap();
    // On the screen: 5 x 5 at (65, 47.5), up to the frame's edge at 70.
    let clip = list[..place]
        .iter()
        .rev()
        .find_map(|c| match c {
            PaintCommand::PushClip(clip) => Some(*clip),
            _ => None,
        })
        .unwrap();
    near(Vec2::new(clip.x, clip.y), Vec2::new(65.0, 47.5));
    near(
        Vec2::new(clip.right(), clip.bottom()),
        Vec2::new(70.0, 52.5),
    );

    // Transforms within each other add up; clicks don't follow.
    ui.set_paint_transform(mark, Some(PaintTransform::turned(1.0)))
        .unwrap();
    let list = ui.paint_list(&MonospaceMeasure);
    balanced(&list);
    let pushes = |c: &&PaintCommand| matches!(c, PaintCommand::PushTransform(_));
    assert_eq!(list.iter().filter(pushes).count(), 2);
    assert_eq!(ui.layout_entries(), before);

    ui.set_paint_transform(ground, None).unwrap();
    ui.set_paint_transform(mark, None).unwrap();
    let list = ui.paint_list(&MonospaceMeasure);
    assert!(!list.iter().any(|c| pushes(&c)));
    let bad = PaintTransform::turned(f32::NAN);
    assert_eq!(
        ui.set_paint_transform(ground, Some(bad)),
        Err(UiError::InvalidValue)
    );
}

#[test]
fn pictures_that_turn_into_view_are_wanted() {
    let Map {
        mut ui,
        ground,
        mark,
        ..
    } = map();
    ui.set_picture(mark, Some(quasar_ui::Picture::new("mark.png")))
        .unwrap();
    assert!(ui.pictures().is_empty());
    ui.set_paint_transform(ground, Some(PaintTransform::default().with_scale(0.5, 0.5)))
        .unwrap();
    assert_eq!(ui.pictures().len(), 1);
}

#[test]
fn masks_and_blends_enclose_what_they_are_for() {
    let Map {
        mut ui,
        frame,
        ground,
        ..
    } = map();
    let source = Some(Rect::new(1.0, 2.0, 3.0, 4.0));
    ui.set_mask(frame, Some(PaintMask { image: 9, source }))
        .unwrap();
    ui.set_paint_transform(ground, Some(PaintTransform::turned(0.3)))
        .unwrap();
    let style = NodeStyle::filled(Color::rgb(90, 90, 0)).with_blend(Blend::Add);
    ui.set_style(ground, Some(style)).unwrap();
    let list = ui.paint_list(&MonospaceMeasure);
    balanced(&list);
    let index = |want: &dyn Fn(&PaintCommand) -> bool| list.iter().position(want).unwrap();
    let mask = index(&|c| {
        *c == PaintCommand::PushMask {
            image: 9,
            rect: Rect::new(30.0, 30.0, 40.0, 40.0),
            source,
        }
    });
    let turn = index(&|c| matches!(c, PaintCommand::PushTransform(_)));
    let blend = index(&|c| *c == PaintCommand::PushBlend(Blend::Add));
    let turned_back = index(&|c| *c == PaintCommand::PopTransform);
    let unmasked = index(&|c| *c == PaintCommand::PopMask);
    assert!(mask < turn && turn < blend && blend < turned_back && turned_back < unmasked);
}

#[test]
fn a_game_that_paints_nodes_itself_gets_their_transform_mask_and_clip() {
    let Map {
        mut ui,
        frame,
        ground,
        mark,
    } = map();
    let of = |ui: &Ui, id: NodeId| {
        let mut nodes = ui.painted_nodes();
        let node = nodes.find(|painted| painted.node.id == id);
        node.map(|n| (n.matrix, n.mask, n.clip()))
    };
    let cut = Rect::new(30.0, 30.0, 40.0, 40.0);
    assert_eq!(of(&ui, ground), Some((None, None, cut)));
    assert!(of(&ui, mark).is_none(), "it is outside the frame");
    ui.set_mask(frame, Some(PaintMask::new(7))).unwrap();
    let eighth = PaintTransform::turned(FRAC_PI_2 / 2.0);
    ui.set_paint_transform(ground, Some(eighth)).unwrap();
    let (matrix, mask, clip) = of(&ui, ground).unwrap();
    assert!(matrix.is_some());
    assert_eq!(clip, cut);
    let mask = mask.unwrap();
    assert_eq!((mask.mask.image, mask.rect, mask.matrix), (7, cut, None));
    // A mask of its own turns with it.
    ui.set_mask(ground, Some(PaintMask::new(8))).unwrap();
    let (matrix, mask, _) = of(&ui, ground).unwrap();
    assert_eq!(mask.map(|m| (m.mask.image, m.matrix)), Some((8, matrix)));
}

#[test]
fn a_scroll_bar_does_not_turn_with_what_it_scrolls() {
    let mut theme = Theme::modern();
    theme.scroll_bar = 10.0;
    let mut ui = Ui::new(theme);
    let scrolls = Widget::Panel {
        layout: PanelLayout::Absolute,
        padding: Edges::ZERO,
        clip: true,
        scrollable: true,
    };
    let list = ui.add_root(scrolls, LayoutItem::fill(), Layer::Normal, false);
    let tall = ui
        .add_child(list, panel(false), at(0.0, 0.0, 50.0, 400.0))
        .unwrap();
    ui.set_paint_transform(tall, Some(PaintTransform::turned(0.5)))
        .unwrap();
    settle(&mut ui);
    let paint = ui.paint_list(&MonospaceMeasure);
    let turned = |c: &PaintCommand| matches!(c, PaintCommand::PopTransform);
    let bar = |c: &PaintCommand| matches!(c, PaintCommand::Rect { rect, .. } if rect.x > 90.0);
    let (turned, bar) = (paint.iter().position(turned), paint.iter().position(bar));
    assert!(turned.is_some() && turned < bar, "{turned:?} {bar:?}");
    balanced(&paint);
}

fn text_field(theme: Theme) -> Ui {
    let mut ui = Ui::new(theme);
    let field = ui.add_root(
        Widget::TextInput {
            text: "HELLO".into(),
            placeholder: UiText::literal(""),
            cursor: 4,
            anchor: 1,
            max_len: 64,
            password: false,
            action: None,
        },
        at(0.0, 0.0, 100.0, 40.0),
        Layer::Normal,
        false,
    );
    ui.focus(Some(field));
    settle(&mut ui);
    ui
}

#[test]
fn text_fields_paint_their_selection_as_the_theme_says() {
    let theme = Theme::modern();
    let usual = theme.selection.with_alpha(190);
    let place = |list: &[PaintCommand], color: Color| {
        list.iter()
            .position(|c| matches!(c, PaintCommand::Rect { color: c, .. } if *c == color))
    };
    let text = |list: &[PaintCommand]| {
        list.iter()
            .position(|c| matches!(c, PaintCommand::Text { .. }))
            .unwrap()
    };
    let list = text_field(theme.clone()).paint_list(&MonospaceMeasure);
    assert!(place(&list, usual).unwrap() < text(&list), "under the text");
    assert!(!list.iter().any(|c| matches!(c, PaintCommand::PushBlend(_))));

    let caret = Color::rgb(1, 2, 3);
    let theme = Theme {
        text_selection: SelectionStyle::INVERTED,
        caret: Some(caret),
        caret_blend: Blend::Invert,
        ..theme
    };
    let list = text_field(theme).paint_list(&MonospaceMeasure);
    balanced(&list);
    for color in [Color::WHITE, caret] {
        let at = place(&list, color).unwrap();
        assert!(at > text(&list), "over the text");
        assert_eq!(list[at - 1], PaintCommand::PushBlend(Blend::Invert));
        assert_eq!(list[at + 1], PaintCommand::PopBlend);
    }
}

#[cfg(feature = "render2d")]
mod drawn {
    use super::*;
    use quasar_render_2d::{Canvas, Color as RenderColor, Image, Textures, reference::rasterize};
    use quasar_ui::{BitmapTextMeasure, UiRenderer};

    const BACK: [u8; 4] = [40, 80, 120, 255];

    /// The same picture from the tree and from its paint list.
    fn draw(ui: &Ui, renderer: &mut UiRenderer, textures: &Textures) -> Vec<u8> {
        let canvas = |paint: &mut dyn FnMut(&mut Canvas)| {
            let mut canvas = Canvas::new(100, 100).unwrap();
            canvas.clear = RenderColor(BACK);
            paint(&mut canvas);
            rasterize(&canvas, textures).unwrap()
        };
        let direct = canvas(&mut |canvas| renderer.draw(canvas, ui));
        let list = ui.paint_list(&BitmapTextMeasure);
        let replayed = canvas(&mut |canvas| renderer.draw_commands(canvas, &list, |_, _| {}));
        assert!(direct == replayed, "the tree and its list look alike");
        direct
    }

    fn pixel(pixels: &[u8], x: usize, y: usize) -> [u8; 4] {
        let i = (y * 100 + x) * 4;
        pixels[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn a_round_minimap_turns_in_its_frame() {
        let Map {
            mut ui,
            frame,
            ground,
            ..
        } = map();
        let mut textures = Textures::default();
        // Opaque left of the middle only, so that a turned mask would show.
        let half = (0..64).flat_map(|i| [0, 0, 0, if i % 8 < 4 { 255 } else { 0 }]);
        let half = Image::new(8, 8, half.collect::<Vec<u8>>()).unwrap();
        let green = Image::new(1, 1, vec![0, 255, 0, 255]).unwrap();
        let mut renderer = UiRenderer::new();
        renderer.set_texture(9, textures.insert(half));
        renderer.set_texture(7, textures.insert(green));
        ui.set_mask(frame, Some(PaintMask::new(9))).unwrap();
        // Up goes to the left.
        let left = PaintTransform::turned(-FRAC_PI_2).with_scale(0.5, 0.5);
        ui.set_paint_transform(ground, Some(left)).unwrap();
        let pixels = draw(&ui, &mut renderer, &textures);
        let ground_color = [0, 0, 200, 255];
        assert_eq!(pixel(&pixels, 32, 50), [0, 255, 0, 255], "the mark");
        assert_eq!(pixel(&pixels, 40, 40), ground_color);
        assert_eq!(pixel(&pixels, 60, 40), BACK, "hidden by the mask");
        assert_eq!(pixel(&pixels, 25, 50), BACK, "outside the frame");
        // Turned on, the mark is where the mask hides it.
        let right = PaintTransform {
            angle: FRAC_PI_2,
            ..left
        };
        ui.set_paint_transform(ground, Some(right)).unwrap();
        let pixels = draw(&ui, &mut renderer, &textures);
        assert_eq!(pixel(&pixels, 32, 50), ground_color);
        assert_eq!(pixel(&pixels, 67, 50), BACK);
        // A picture that isn't there hides nothing.
        renderer.remove_texture(9);
        let pixels = draw(&ui, &mut renderer, &textures);
        assert_eq!(pixel(&pixels, 67, 50), [0, 255, 0, 255]);
    }

    #[test]
    fn a_rendered_preview_looks_like_the_same_picture_from_a_file() {
        let mut textures = Textures::default();
        // Half see-through red, as a file has it and as a graphics card
        // leaves it on a transparent background.
        let file = Image::new(1, 1, vec![255, 0, 0, 128]).unwrap();
        let drawn = Image::new(1, 1, vec![128, 0, 0, 128]).unwrap();
        let mask = Image::new(1, 1, vec![0, 0, 0, 128]).unwrap();
        let (file, drawn) = (textures.insert(file), textures.insert(drawn));
        let mut renderer = UiRenderer::new();
        renderer.set_texture(9, textures.insert(mask));
        for blend in [Blend::Alpha, Blend::Add] {
            let mut ui = Ui::new(Theme::modern());
            let tint = Color::rgba(200, 255, 255, 128);
            for (y, tint) in [(0.0, Color::WHITE), (20.0, tint), (40.0, tint)] {
                let widget = Widget::Image {
                    image: 7,
                    source: None,
                    size: Vec2::new(1.0, 1.0),
                    tint,
                };
                let id = ui.add_root(widget, at(0.0, y, 20.0, 20.0), Layer::Normal, false);
                let style = NodeStyle::default().with_blend(blend);
                ui.set_style(id, Some(style)).unwrap();
                if y == 40.0 {
                    ui.set_mask(id, Some(PaintMask::new(9))).unwrap();
                }
            }
            settle(&mut ui);
            renderer.set_texture(7, file);
            let straight = draw(&ui, &mut renderer, &textures);
            renderer.set_premultiplied_texture(7, drawn);
            let rendered = draw(&ui, &mut renderer, &textures);
            for y in [10, 30, 50] {
                let [a, b] = [&straight, &rendered].map(|p| pixel(p, 10, y));
                assert_ne!(a, BACK);
                let off = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max();
                assert!(off <= Some(2), "{blend:?} at {y}: {a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn an_inverted_selection_shows_letters_and_background_turned_around() {
        let theme = Theme {
            text_selection: SelectionStyle::INVERTED,
            ..Theme::modern()
        };
        let (track, text) = (theme.track, theme.text);
        let ui = text_field(theme.clone());
        let plain = text_field(Theme {
            text_selection: SelectionStyle {
                color: Some(Color::TRANSPARENT),
                ..SelectionStyle::default()
            },
            ..theme
        });
        let textures = Textures::default();
        let shown = draw(&ui, &mut UiRenderer::new(), &textures);
        let plain = draw(&plain, &mut UiRenderer::new(), &textures);
        let (mut letters, mut ground, mut kept) = (0, 0, 0);
        for (a, b) in shown.chunks(4).zip(plain.chunks(4)) {
            if a == b {
                kept += 1;
                continue;
            }
            let turned = [255 - b[0], 255 - b[1], 255 - b[2], 255];
            assert_eq!(a, turned);
            if b[..3] == [text.r, text.g, text.b] {
                letters += 1;
            } else if b[..3] == [track.r, track.g, track.b] {
                ground += 1;
            }
        }
        let counts = (letters, ground, kept);
        assert!(letters > 20 && ground > 100 && kept > 5000, "{counts:?}");
    }
}
