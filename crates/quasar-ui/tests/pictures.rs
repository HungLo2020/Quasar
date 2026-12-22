//! Pictures from files on image nodes, without a GPU except for the last test.
use quasar_ui::*;

struct Mono;
impl TextMeasure for Mono {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        Vec2::new(text.chars().count() as f32 * size * 0.5, size)
    }
}

const SCREEN: Rect = Rect::new(0.0, 0.0, 200.0, 100.0);

/// A scrolling column of pictures, each 50 by 40.
fn column(pictures: &[Picture]) -> (Ui, NodeId, Vec<NodeId>) {
    let mut ui = Ui::new(Theme::modern());
    let layout = PanelLayout::Stack {
        direction: StackDirection::Vertical,
        gap: 0.0,
    };
    let panel = Widget::Panel {
        layout,
        padding: Edges::ZERO,
        clip: true,
        scrollable: true,
    };
    let root = ui.add_root(panel, LayoutItem::fill(), Layer::Hud, false);
    ui.set_style(root, Some(NodeStyle::filled(Color::BLACK)))
        .unwrap();
    let nodes = pictures
        .iter()
        .map(|picture| {
            let image = Widget::Image {
                image: 0,
                source: None,
                size: Vec2::new(50.0, 40.0),
                tint: Color::WHITE,
            };
            let id = ui.add_child(root, image, LayoutItem::default()).unwrap();
            ui.set_picture(id, Some(picture.clone())).unwrap();
            id
        })
        .collect();
    ui.layout(SCREEN, 1.0, Edges::ZERO, &Mono);
    (ui, root, nodes)
}

fn sprite(ui: &Ui, wanted: u64) -> (Rect, Option<Rect>) {
    ui.paint_list(&Mono)
        .into_iter()
        .find_map(|command| match command {
            PaintCommand::Sprite {
                image,
                rect,
                source,
                ..
            } if image == wanted => Some((rect, source)),
            _ => None,
        })
        .unwrap()
}

#[test]
fn only_pictures_in_view_are_wanted() {
    let names: Vec<_> = (0..1000).map(|i| Picture::new(i.to_string())).collect();
    let (mut ui, root, _) = column(&names);
    let wanted = |ui: &Ui| -> Vec<String> {
        let wanted = ui.pictures();
        assert!(wanted.iter().all(|wanted| wanted.size == (50, 40)));
        wanted.into_iter().map(|w| w.picture.source).collect()
    };
    assert_eq!(wanted(&ui), ["0", "1", "2"]);
    ui.set_scroll(root, Vec2::new(0.0, 4000.0)).unwrap();
    ui.layout(SCREEN, 1.0, Edges::ZERO, &Mono);
    assert_eq!(wanted(&ui), ["100", "101", "102"]);
    ui.set_visible(root, false).unwrap();
    ui.layout(SCREEN, 1.0, Edges::ZERO, &Mono);
    assert_eq!(wanted(&ui), [""; 0]);
}

#[test]
fn a_picture_fits_inside_or_covers_its_node() {
    let (mut ui, _, nodes) = column(&[Picture::new("a"), Picture::new("b").cover()]);
    let ready = |image, width, height| PictureProgress::Ready {
        image,
        width,
        height,
    };
    ui.set_picture_progress(nodes[0], ready(7, 20, 40)).unwrap();
    ui.set_picture_progress(nodes[1], ready(8, 100, 100))
        .unwrap();
    assert_eq!(sprite(&ui, 7), (Rect::new(15.0, 0.0, 20.0, 40.0), None));
    // Of another shape: its middle, 100 by 80.
    let middle = Rect::new(0.0, 10.0, 100.0, 80.0);
    let rect = Rect::new(0.0, 40.0, 50.0, 40.0);
    assert_eq!(sprite(&ui, 8), (rect, Some(middle)));
    ui.set_picture_progress(nodes[1], ready(8, 50, 40)).unwrap();
    assert_eq!(sprite(&ui, 8), (rect, None));
    // The same picture again keeps it; another one starts over.
    ui.set_picture(nodes[1], Some(Picture::new("b").cover()))
        .unwrap();
    assert_eq!(ui.picture_progress(nodes[1]), Some(ready(8, 50, 40)));
    ui.set_picture(nodes[1], Some(Picture::new("c"))).unwrap();
    assert_eq!(
        ui.picture_progress(nodes[1]),
        Some(PictureProgress::Loading)
    );
}

#[test]
fn only_images_take_pictures() {
    let mut ui = Ui::new(Theme::modern());
    let label = Widget::label(UiText::literal("a"), TextStyle::Body);
    let label = ui.add_root(label, LayoutItem::default(), Layer::Hud, false);
    let picture = Some(Picture::new("a"));
    assert_eq!(ui.set_picture(label, picture), Err(UiError::InvalidValue));
}

#[test]
fn a_progress_bar_without_a_total_moves() {
    let mut ui = Ui::new(Theme::modern());
    let bar = Widget::Progress {
        label: UiText::literal("Looking"),
        value: 0.0,
        max: 0.0,
    };
    let item = LayoutItem::size(Length::fixed(100.0), Length::fixed(20.0));
    let bar = ui.add_root(bar, item, Layer::Hud, false);
    let mut places = Vec::new();
    for _ in 0..4 {
        ui.update(&UiInput::default(), SCREEN, 1.0, Edges::ZERO, &Mono, 0.5);
        let fill = ui
            .paint_list(&Mono)
            .into_iter()
            .find_map(|command| match command {
                PaintCommand::Rect { rect, .. } if rect.width == 25.0 => Some(rect.x),
                _ => None,
            });
        places.push(fill.unwrap());
    }
    assert_eq!(places, [37.5, 75.0, 37.5, 0.0]);
    assert!(ui.next_change().unwrap() > 0.0);
    ui.set_progress(bar, Some(0.5)).unwrap();
    assert_eq!(ui.next_change(), None);
    let fill = Rect::new(0.0, 0.0, 50.0, 20.0);
    let filled = |command: &PaintCommand| matches!(command, PaintCommand::Rect { rect, .. } if *rect == fill);
    assert!(ui.paint_list(&Mono).iter().any(filled));
    assert_eq!(
        ui.set_progress(bar, Some(f32::NAN)),
        Err(UiError::InvalidValue)
    );
}

#[cfg(feature = "pictures")]
mod loaded {
    use super::*;
    use quasar_pictures::{PictureConfig, PictureLoader};

    fn loader() -> PictureLoader {
        let config = PictureConfig {
            workers: 0,
            memory: 50 * 40 * 4 * 3,
            ..Default::default()
        };
        PictureLoader::new(config)
            .unwrap()
            .with_reader(|name, _| match name {
                "broken" => Ok(b"not a picture".to_vec()),
                name => {
                    let red = image::Rgba([name.len() as u8, 0, 0, 255]);
                    let mut file = std::io::Cursor::new(Vec::new());
                    image::RgbaImage::from_pixel(500, 400, red)
                        .write_to(&mut file, image::ImageFormat::Png)
                        .map_err(std::io::Error::other)?;
                    Ok(file.into_inner())
                }
            })
    }

    #[test]
    fn a_broken_picture_keeps_its_placeholder() {
        let (mut ui, _, nodes) = column(&[Picture::new("broken"), Picture::new("good")]);
        let mut loader = loader();
        ui.load_pictures(&mut loader);
        loader.run();
        ui.load_pictures(&mut loader);
        let progress = |id| ui.picture_progress(id).unwrap();
        assert_eq!(progress(nodes[0]), PictureProgress::Failed);
        let PictureProgress::Ready {
            image,
            width,
            height,
        } = progress(nodes[1])
        else {
            panic!("ready");
        };
        assert_eq!((width, height), (50, 40));
        sprite(&ui, image);
    }

    #[cfg(feature = "pictures-gpu")]
    #[test]
    #[ignore = "requires a Vulkan-capable graphics device"]
    fn pictures_reach_the_gpu_and_leave_it() {
        use quasar_render_2d::{Canvas, DisplayOptions, RenderState2D, Textures};
        let gpu = quasar_frame::Gpu::headless().unwrap();
        let mut state = RenderState2D::new(&gpu).unwrap();
        let mut textures = Textures::default();
        let mut renderer = UiRenderer::new();
        let mut loader = loader();
        let names: Vec<_> = (0..100).map(|i| Picture::new("x".repeat(i + 1))).collect();
        let (mut ui, root, _) = column(&names);
        for page in 0..10u32 {
            ui.set_scroll(root, Vec2::new(0.0, page as f32 * 400.0))
                .unwrap();
            ui.layout(SCREEN, 1.0, Edges::ZERO, &Mono);
            ui.load_pictures(&mut loader);
            loader.run();
            ui.load_pictures(&mut loader);
            renderer
                .prepare_pictures(&mut state, &gpu, &mut textures, &mut loader)
                .unwrap();
            assert_eq!(state.dynamic_texture_count(), 3, "the old ones are freed");
            let mut canvas = Canvas::new(200, 100).unwrap();
            renderer.draw(&mut canvas, &ui);
            let target = quasar_frame::OffscreenTarget::new(&gpu, 200, 100).unwrap();
            let image = target
                .render(&gpu, |gpu, target| {
                    let load = quasar_render_2d::LoadOp::Clear;
                    let options = DisplayOptions::default();
                    let drawn = state.prepare(gpu, &canvas, &textures, target, options, load)?;
                    Ok(vec![drawn.commands])
                })
                .unwrap();
            for row in 0..2u32 {
                let at = ((row * 40 + 20) * 200 + 25) as usize * 4;
                let expected = (page * 10 + row + 1) as u8;
                assert_eq!(image.rgba[at], expected, "page {page}");
            }
        }
        loader.clear();
        renderer
            .prepare_pictures(&mut state, &gpu, &mut textures, &mut loader)
            .unwrap();
        assert_eq!(state.dynamic_texture_count(), 0);
        state.release(&gpu).unwrap();
    }
}
