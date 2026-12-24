//! The standard renderer draws the UI components in front of the game.

use quasar_components::ui::*;
use quasar_components::{ComponentsPlugin, Transform, render::*};
use quasar_input::InputCommand;
use quasar_render_standard::{AssetRoot, StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;
use std::time::Duration;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
    app
}

fn camera(app: &mut App) {
    app.world_mut().spawn((
        Transform::from_xyz(0.0, 0.0, 6.0),
        Camera {
            clear_color: [0.0, 0.0, 1.0, 1.0],
            ..Camera::default()
        },
    ));
}

type Picture = ((u32, u32), Vec<u8>);

fn draw(app: &mut App, size: (u32, u32), name: &str) -> Picture {
    let rgba = screenshot(app, size).unwrap();
    // Set QUASAR_UI_SHOTS to a folder to look at the pictures.
    if let Some(dir) = std::env::var_os("QUASAR_UI_SHOTS") {
        let path = std::path::Path::new(&dir).join(name);
        let image = quasar_frame::Image::new(size.0, size.1, rgba.clone());
        image.unwrap().write_png(path).unwrap();
    }
    (size, rgba)
}

fn pixel(p: &Picture, x: u32, y: u32) -> [u8; 3] {
    let at = ((y * p.0.0 + x) * 4) as usize;
    [p.1[at], p.1[at + 1], p.1[at + 2]]
}

/// A picture with a red frame of 4 pixels around green.
fn frame_png(path: &std::path::Path) {
    let edge = |i: u32| !(4..12).contains(&i);
    let pixels: Vec<u8> = (0..16 * 16)
        .flat_map(|i| {
            if edge(i % 16) || edge(i / 16) {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            }
        })
        .collect();
    let image = quasar_frame::Image::new(16, 16, pixels).unwrap();
    image.write_png(path).unwrap();
}

#[test]
#[ignore = "needs a graphics device"]
fn panels_pictures_and_bars_are_where_they_should_be() {
    let dir = tempfile::tempdir().unwrap();
    frame_png(&dir.path().join("frame.png"));
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.path()))
        .add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
    camera(&mut app);
    let w = app.world_mut();
    let green = [0.0, 1.0, 0.0, 1.0];
    let box_of = |color| UiPanel {
        color,
        radius: 20.0,
        ..UiPanel::default()
    };
    let place = |x, y, width, height| {
        UiPlace::default()
            .with_offset(x, y)
            .with_size(width, height)
    };
    w.spawn((box_of(green), place(100.0, 100.0, 200.0, 100.0)));
    // In front of it, half see-through.
    let front = place(200.0, 100.0, 50.0, 100.0).with_order(1);
    w.spawn((box_of([1.0, 0.0, 0.0, 0.5]), front));
    let mut bar = UiBar::new(25.0, 100.0).with_color(green);
    bar.back_color = [1.0, 0.0, 0.0, 1.0];
    w.spawn((bar, place(400.0, 100.0, 200.0, 40.0)));
    let picture = UiPicture {
        slice: 4.0,
        ..UiPicture::new("frame.png")
    };
    w.spawn((picture, place(700.0, 100.0, 200.0, 100.0)));

    let p = draw(&mut app, (1280, 720), "boxes.png");
    let (red, green, blue) = ([255, 0, 0], [0, 255, 0], [0, 0, 255]);
    assert_eq!(pixel(&p, 120, 150), green);
    assert_eq!(pixel(&p, 99, 150), blue);
    assert_eq!(pixel(&p, 102, 102), blue, "the corner is round");
    let mixed = pixel(&p, 225, 150);
    assert!(mixed[0].abs_diff(128) < 3 && mixed[1].abs_diff(127) < 3);
    assert_eq!(pixel(&p, 440, 120), green);
    assert_eq!(pixel(&p, 460, 120), red);
    // The frame's edge keeps its width of 4, though the picture is large.
    assert_eq!(pixel(&p, 701, 150), red);
    assert_eq!(pixel(&p, 710, 150), green);
    assert_eq!(pixel(&p, 800, 110), green);

    // Half the size: everything is half as large.
    let p = draw(&mut app, (640, 360), "boxes-small.png");
    assert_eq!(pixel(&p, 60, 75), green);
    assert_eq!(pixel(&p, 160, 75), blue);
}

/// A white disc, and nothing around it.
fn disc_png(path: &std::path::Path) {
    let inside = |i: u32| (i % 64).abs_diff(32).pow(2) + (i / 64).abs_diff(32).pow(2) < 900;
    let pixels: Vec<u8> = (0..64 * 64)
        .flat_map(|i| [255, 255, 255, if inside(i) { 255 } else { 0 }])
        .collect();
    let image = quasar_frame::Image::new(64, 64, pixels).unwrap();
    image.write_png(path).unwrap();
}

#[test]
#[ignore = "needs a graphics device"]
fn a_round_map_turns_in_its_frame_under_an_inverting_mark() {
    let dir = tempfile::tempdir().unwrap();
    disc_png(&dir.path().join("disc.png"));
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.path()))
        .add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
    camera(&mut app);
    let w = app.world_mut();
    let of = |color| UiPanel {
        color,
        layout: UiLayout::Free,
        radius: 0.0,
        padding: 0.0,
        ..UiPanel::default()
    };
    let place = |x, y, width, height| {
        UiPlace::default()
            .with_offset(x, y)
            .with_size(width, height)
    };
    let frame = (of([0.0; 4]), place(100.0, 100.0, 200.0, 200.0));
    let frame = w.spawn((frame, UiEffect::masked("disc.png"))).id();
    // Green, and red on its left half.
    let map = (of([0.0, 1.0, 0.0, 1.0]), place(0.0, 0.0, 200.0, 200.0));
    let map = w.spawn((map, UiEffect::turned(0.0))).id();
    let left = (of([1.0, 0.0, 0.0, 1.0]), place(0.0, 0.0, 100.0, 200.0));
    let left = w.spawn(left).id();
    w.entity_mut(frame).add_child(map);
    w.entity_mut(map).add_child(left);
    let mark = (of([1.0; 4]), place(190.0, 190.0, 20.0, 20.0).with_order(1));
    w.spawn((mark, UiEffect::blended(UiBlend::Invert)));

    let (red, green, blue) = ([255, 0, 0], [0, 255, 0], [0, 0, 255]);
    let p = draw(&mut app, (1280, 720), "map.png");
    assert_eq!(pixel(&p, 140, 200), red);
    assert_eq!(pixel(&p, 260, 200), green);
    assert_eq!(pixel(&p, 104, 104), blue, "the frame is round");
    assert_eq!(pixel(&p, 195, 200), [0, 255, 255], "the opposite of red");
    assert_eq!(pixel(&p, 205, 200), [255, 0, 255], "the opposite of green");

    // A quarter turn clockwise: what was on the left is above.
    let w = app.world_mut();
    w.get_mut::<UiEffect>(map).unwrap().angle = 90.0;
    let p = draw(&mut app, (1280, 720), "map-turned.png");
    assert_eq!(pixel(&p, 200, 140), red);
    assert_eq!(pixel(&p, 200, 260), green);
    assert_eq!(pixel(&p, 104, 104), blue, "the frame doesn't turn");
}

#[test]
#[ignore = "needs a graphics device"]
fn a_menu_with_every_control() {
    let mut app = app();
    camera(&mut app);
    app.init_resource::<VirtualInput>();
    let w = app.world_mut();
    let score = UiLabel::new("Score 1200").with_size(32.0).with_shadow();
    w.spawn((score, UiPlace::at(UiAnchor::TopLeft).with_margin(20.0)));
    let health = UiBar::new(70.0, 100.0).with_color([0.85, 0.2, 0.2, 1.0]);
    let place = UiPlace::at(UiAnchor::BottomLeft).with_margin(20.0);
    w.spawn((health, place.with_size(300.0, 24.0)));
    let menu = (UiPanel::menu(), UiPlace::at(UiAnchor::Center));
    w.spawn(menu).with_children(|menu| {
        menu.spawn(UiLabel {
            align: UiAlign::Center,
            ..UiLabel::new("Options").with_size(36.0)
        });
        menu.spawn(UiLabel::new("Volume"));
        menu.spawn(UiSlider::new(0.6, 0.0, 1.0, "volume"));
        menu.spawn(UiToggle::new("Shadows", true, "shadows"));
        menu.spawn(UiToggle::new("Shake the camera", false, "shake"));
        menu.spawn(UiTextBox {
            text: "Matilda".into(),
            ..UiTextBox::new("Your name", "name")
        });
        menu.spawn(UiTextBox::new("Server address", "server"));
        menu.spawn(UiChoice::new(["Easy", "Normal", "Hard"], 1, "level"));
        let gray = [0.3, 0.33, 0.4, 1.0];
        menu.spawn(UiButton::new("Back", "back").with_color(gray));
        menu.spawn(UiButton {
            enabled: false,
            ..UiButton::new("Continue", "continue")
        });
        menu.spawn(UiButton::new("Play", "play"));
    });
    let play = |app: &mut App, commands: &[&str]| {
        for c in commands {
            let command: InputCommand = c.parse().unwrap();
            app.world_mut()
                .resource_mut::<VirtualInput>()
                .apply(&command);
            VirtualInput::fill(app.world_mut());
            app.frame(Duration::from_millis(16));
        }
    };
    play(&mut app, &["tap ArrowDown", "tap ArrowDown"]);
    let p = draw(&mut app, (1280, 720), "menu.png");
    let mut blue = 0;
    for y in 0..720 {
        for x in 0..1280 {
            blue += u32::from(pixel(&p, x, y) == [0, 0, 255]);
        }
    }
    assert!((400_000..800_000).contains(&blue), "{blue} pixels are free");
    // The list opens in front of the buttons.
    let down = "tap ArrowDown";
    play(&mut app, &[down, down, down, down]);
    let closed = draw(&mut app, (1280, 720), "menu-closed.png");
    play(&mut app, &["tap Enter"]);
    let open = draw(&mut app, (1280, 720), "menu-list.png");
    let changed = closed.1.chunks(4).zip(open.1.chunks(4));
    let changed = changed.filter(|(a, b)| a != b).count();
    // Three lines of the list, but not the whole menu.
    assert!((5_000..100_000).contains(&changed), "{changed} changed");
}

#[test]
#[ignore = "needs a graphics device"]
fn letters_of_a_picture_are_sharp_and_where_they_should_be() {
    const FNT: &str = "info size=8\n\
        common lineHeight=10 base=7\n\
        page id=0 file=\"letters.png\"\n\
        char id=32 x=0 y=0 width=0 height=0 xoffset=0 yoffset=0 xadvance=4\n\
        char id=105 x=0 y=0 width=1 height=7 xoffset=0 yoffset=0 xadvance=2\n\
        char id=109 x=2 y=0 width=5 height=7 xoffset=0 yoffset=0 xadvance=6\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("letters.fnt"), FNT).unwrap();
    // The legs of the m are its first, third and fifth column.
    let pixels = (0..64).flat_map(|i| match (i % 8, i / 8) {
        (0 | 2 | 4 | 6, 0..7) | (_, 0) => [255; 4],
        _ => [0; 4],
    });
    let sheet = quasar_frame::Image::new(8, 8, pixels.collect::<Vec<u8>>());
    let file = dir.path().join("letters.png");
    sheet.unwrap().write_png(file).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.path()))
        .add_plugins((ComponentsPlugin, StandardRenderPlugin::default()));
    camera(&mut app);
    let w = app.world_mut();
    let label = UiLabel {
        size: 32.0,
        color: [0.0, 1.0, 0.0, 1.0],
        ..UiLabel::new("i mi")
    };
    w.spawn((label, UiPlace::default().with_offset(100.0, 40.0)));
    let mut button = UiButton::new("m", "press");
    (button.size, button.color) = (32.0, [0.0, 0.0, 0.0, 1.0]);
    let place = UiPlace::default().with_offset(100.0, 200.0);
    w.spawn((button, place.with_size(60.0, 60.0)));
    draw(&mut app, (1280, 720), "letters.png");
    app.world_mut().resource_mut::<UiSettings>().font = "letters.fnt".into();
    let p = draw(&mut app, (1280, 720), "letters.png");
    let (green, blue) = ([0, 255, 0], [0, 0, 255]);
    // Four pixels for each of the sheet's; the third row has only legs.
    let row = |y: u32, x: std::ops::Range<u32>| x.map(|x| pixel(&p, x, y)).collect::<Vec<_>>();
    let mut wanted = Vec::new();
    for on in [1, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0] {
        wanted.extend([if on == 1 { green } else { blue }; 4]);
    }
    assert_eq!(row(50, 100..156), wanted);
    assert_eq!(pixel(&p, 128, 41), green, "the top of the m");
    assert_eq!(pixel(&p, 100, 68), blue, "below the i");
    // In the middle of the button: (60 - 24) / 2, and a line of 40 in 60.
    assert_eq!(pixel(&p, 117, 220), [0, 0, 0]);
    assert_eq!(pixel(&p, 118, 220), [255; 3]);
    assert_eq!(pixel(&p, 122, 220), [0, 0, 0]);
}

/// The UI stays on the graphics card while it is the same, and what changes it
/// shows in the next frame.
#[test]
#[ignore = "needs a graphics device"]
fn a_change_shows_after_frames_without_one() {
    let mut app = app();
    camera(&mut app);
    let [red, green] = [[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0]];
    let panel = |color| UiPanel {
        color,
        ..UiPanel::default()
    };
    let place = UiPlace::default().with_offset(10.0, 10.0);
    let place = place.with_size(100.0, 100.0);
    let first = app.world_mut().spawn((panel(red), place)).id();
    let size = (1280, 720);
    let at = |app: &mut App| {
        let p = draw(app, size, "same.png");
        [pixel(&p, 40, 40), pixel(&p, 350, 40)]
    };
    let (blue, red_pixel, green_pixel) = ([0, 0, 255], [255, 0, 0], [0, 255, 0]);
    for _ in 0..3 {
        assert_eq!(at(&mut app), [red_pixel, blue]);
    }
    app.world_mut().entity_mut(first).insert(panel(green));
    assert_eq!(at(&mut app), [green_pixel, blue]);
    let beside = UiPlace::default()
        .with_offset(300.0, 10.0)
        .with_size(100.0, 100.0);
    let more = app.world_mut().spawn((panel(red), beside)).id();
    assert_eq!(at(&mut app), [green_pixel, red_pixel]);
    app.world_mut().despawn(more);
    app.world_mut().despawn(first);
    assert_eq!(at(&mut app), [blue, blue], "nothing is left");
}
