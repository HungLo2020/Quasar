//! Named icons on buttons, labels and menu items, without a GPU.
use quasar_ui::menu::{ContextMenu, MenuItem};
use quasar_ui::*;

struct Mono;
impl TextMeasure for Mono {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        Vec2::new(text.chars().count() as f32 * size * 0.5, size)
    }
}

fn laid_out(scale: f32, build: impl FnOnce(&mut Ui, NodeId)) -> Ui {
    let mut ui = Ui::new(Theme::modern());
    let root = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Stack {
                direction: StackDirection::Vertical,
                gap: 4.0,
            },
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        },
        LayoutItem::fill(),
        Layer::Hud,
        false,
    );
    build(&mut ui, root);
    let screen = Rect::new(0.0, 0.0, 400.0 * scale, 300.0 * scale);
    ui.layout(screen, scale, Edges::ZERO, &Mono);
    ui
}

fn button(ui: &mut Ui, parent: NodeId, text: &str) -> NodeId {
    let widget = Widget::Button {
        text: UiText::literal(text),
        action: None,
    };
    ui.add_child(parent, widget, LayoutItem::default()).unwrap()
}

fn rect(ui: &Ui, id: NodeId) -> Rect {
    let mut entries = ui.layout_entries().iter();
    entries.find(|entry| entry.id == id).unwrap().rect
}

fn sprites(ui: &Ui) -> Vec<(u64, Rect, Color)> {
    ui.paint_list(&Mono)
        .into_iter()
        .filter_map(|command| match command {
            PaintCommand::Sprite {
                image, rect, tint, ..
            } => Some((image, rect, tint)),
            _ => None,
        })
        .collect()
}

fn text_x(ui: &Ui, wanted: &str) -> f32 {
    ui.paint_list(&Mono)
        .into_iter()
        .find_map(|command| match command {
            PaintCommand::Text { text, position, .. } if text == wanted => Some(position.x),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_button_shows_its_icon_before_the_text_at_every_scale() {
    for scale in [1.0, 1.25, 2.0] {
        let mut save = None;
        let mut plain = None;
        let ui = laid_out(scale, |ui, root| {
            let id = button(ui, root, "Save");
            ui.set_icon(id, Some(Icon::new("save"))).unwrap();
            save = Some(id);
            plain = Some(button(ui, root, "Save"));
        });
        let pixels = (16.0 * scale).round();
        let image = IconImage::new("save", pixels as u32);
        assert_eq!(ui.icons(), std::slice::from_ref(&image));
        let [(id, icon, tint)] = sprites(&ui)[..] else {
            panic!("one icon");
        };
        assert_eq!(id, image.image);
        assert_eq!((icon.width, icon.height), (pixels, pixels));
        assert_eq!((icon.x.fract(), icon.y.fract()), (0.0, 0.0), "whole pixels");
        assert_eq!(tint, ui.theme().text);
        let (save, plain) = (rect(&ui, save.unwrap()), rect(&ui, plain.unwrap()));
        let extra = save.width - plain.width;
        assert!((extra - pixels - 6.0 * scale).abs() < 0.01, "{extra}");
        // Icon, gap and text sit together in the middle.
        let text = text_x(&ui, "Save");
        assert!((text - icon.x - pixels - 6.0 * scale).abs() <= 0.5);
        let width = 4.0 * ui.theme().font_size * scale * 0.5;
        let (left, right) = (icon.x - save.x, save.x + save.width - text - width);
        assert!((left - right).abs() <= 1.0, "{left} {right}");
    }
}

#[test]
fn icons_stand_alone_and_follow_the_text_colour() {
    let mut id = None;
    let mut ui = laid_out(1.0, |ui, root| {
        let play = button(ui, root, "");
        ui.set_icon(play, Some(Icon::new("play").sized(20.0)))
            .unwrap();
        ui.set_access_name(play, Some("Play".into())).unwrap();
        id = Some(play);
    });
    let id = id.unwrap();
    let rect = rect(&ui, id);
    let (_, icon, _) = sprites(&ui)[0];
    assert!((icon.x + 10.0 - rect.x - rect.width / 2.0).abs() <= 0.5);
    ui.set_enabled(id, false).unwrap();
    assert_eq!(sprites(&ui)[0].2, ui.theme().disabled);
    ui.set_icon(id, Some(Icon::new("play").tinted(Color::WHITE)))
        .unwrap();
    assert_eq!(sprites(&ui)[0].2, Color::WHITE);
    ui.set_icon(id, None).unwrap();
    assert!(sprites(&ui).is_empty() && ui.icon(id).is_none());
}

#[test]
fn a_label_leaves_room_for_its_icon() {
    let long = "a folder with a name that is much too long for its row";
    let ui = laid_out(1.0, |ui, root| {
        let label = |wrap| Widget::Label {
            text: UiText::literal(long),
            style: TextStyle::Body,
            wrap,
            max_width: Some(120.0),
        };
        for wrap in [LabelWrap::Word, LabelWrap::Shorten { lines: 1 }] {
            let id = ui
                .add_child(root, label(wrap), LayoutItem::default())
                .unwrap();
            ui.set_icon(id, Some(Icon::new("folder"))).unwrap();
        }
    });
    assert_eq!(sprites(&ui).len(), 2);
    assert_eq!(ui.icons().len(), 1, "one picture for both");
    let size = ui.theme().font_size;
    let mut lines = 0;
    for command in ui.paint_list(&Mono) {
        if let PaintCommand::Text { text, position, .. } = command {
            lines += 1;
            assert_eq!(position.x, 22.0, "{text}");
            let right = position.x + Mono.measure(&text, size).x;
            assert!(right <= 120.5, "{text} ends at {right}");
        }
    }
    assert!(lines > 3, "{lines}");
}

#[test]
fn a_menu_item_shows_its_icon_or_its_tick() {
    let items = vec![
        MenuItem::new("Save", "save")
            .icon("save")
            .shortcut("Ctrl+S"),
        MenuItem::new("Lines", "lines").icon("list").checked(true),
        MenuItem::new("Close", "close").icon("close").enabled(false),
    ];
    let menu = ContextMenu::new(items, Vec2::new(10.0, 10.0));
    let ui = laid_out(1.0, |ui, _| {
        let window = Rect::new(0.0, 0.0, 400.0, 300.0);
        menu.build(ui, 28.0, window, &Mono).unwrap();
    });
    let names: Vec<_> = ui.icons().into_iter().map(|icon| icon.name).collect();
    assert_eq!(names, ["close", "save"]);
    let tints: Vec<_> = sprites(&ui).into_iter().map(|s| s.2).collect();
    assert_eq!(tints, [ui.theme().text, ui.theme().disabled]);
}

#[test]
fn only_buttons_and_labels_take_icons() {
    laid_out(1.0, |ui, root| {
        let icon = Some(Icon::new("save"));
        assert_eq!(ui.set_icon(root, icon.clone()), Err(UiError::InvalidValue));
        let id = button(ui, root, "x");
        let bad = Some(Icon::new("save").sized(0.0));
        assert_eq!(ui.set_icon(id, bad), Err(UiError::InvalidValue));
        assert_eq!(ui.set_icon(id, icon), Ok(()));
    });
}

/// Straight lines land on whole pixels at 1x and 2x, through the real
/// renderer.
#[cfg(feature = "icons")]
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn icons_are_sharp_on_the_gpu() {
    use quasar_render_2d::{Canvas, DisplayOptions, RenderState2D, Textures};
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let mut state = RenderState2D::new(&gpu).unwrap();
    let mut textures = Textures::default();
    let mut icons = quasar_icons::IconSet::builtin();
    let mut renderer = UiRenderer::new();
    for scale in [1u32, 2] {
        let mut id = None;
        let ui = laid_out(scale as f32, |ui, root| {
            let label = Widget::label(UiText::literal(""), TextStyle::Body);
            let menu = ui.add_child(root, label, LayoutItem::default()).unwrap();
            ui.set_style(root, Some(NodeStyle::filled(Color::BLACK)))
                .unwrap();
            ui.set_icon(menu, Some(Icon::new("menu").tinted(Color::rgb(255, 0, 0))))
                .unwrap();
            id = Some(menu);
        });
        renderer
            .prepare_icons(&mut state, &gpu, &mut textures, &ui, &mut icons)
            .unwrap();
        assert_eq!(state.dynamic_texture_count(), 1, "the old size is freed");
        let (width, height) = (400 * scale, 300 * scale);
        let mut canvas = Canvas::new(width, height).unwrap();
        renderer.draw(&mut canvas, &ui);
        let target = quasar_frame::OffscreenTarget::new(&gpu, width, height).unwrap();
        let options = DisplayOptions::default();
        let image = target
            .render(&gpu, |gpu, target| {
                let load = quasar_render_2d::LoadOp::Clear;
                let drawn = state.prepare(gpu, &canvas, &textures, target, options, load)?;
                Ok(vec![drawn.commands])
            })
            .unwrap();
        let icon = rect(&ui, id.unwrap());
        let x = (icon.x + icon.width / 2.0) as u32;
        let column: Vec<u8> = (0..16 * scale)
            .map(|y| image.rgba[(((icon.y as u32 + y) * width + x) * 4) as usize])
            .collect();
        let lines = column.iter().filter(|&&red| red == 255).count() as u32;
        assert_eq!(lines, 3 * scale, "{column:?}");
        assert!(
            column.iter().all(|&red| red == 0 || red == 255),
            "{column:?}"
        );
    }
    renderer
        .release_icons(&mut state, &gpu, &mut textures)
        .unwrap();
    assert_eq!(state.dynamic_texture_count(), 0);
    state.release(&gpu).unwrap();
}
