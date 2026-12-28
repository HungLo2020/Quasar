//! Fog, bloom and colors from a component, with no game code.
use quasar_components::render::{Camera, Light, Mesh, Shape};
use quasar_components::{Fog, Look, LookQuality, ToneCurve, Transform};
use quasar_math::{Quat, Vec3};
use quasar_render_standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;

const SIZE: (u32, u32) = (160, 120);
const SKY: [f32; 4] = [0.1, 0.2, 0.4, 1.0];

/// A red cube nearby at the left, a green one far away at the right, and a
/// glowing one in the middle.
fn app() -> App {
    let mut app = App::new();
    app.add_plugins(StandardRenderPlugin::default());
    let w = app.world_mut();
    w.spawn((
        Camera {
            clear_color: SKY,
            ambient: [0.3; 3],
            ..Default::default()
        },
        Transform::from_xyz(0.0, 0.0, 6.0),
    ));
    w.spawn((
        Light {
            shadows: true,
            ..Default::default()
        },
        Transform::IDENTITY.with_rotation(Quat::from_rotation_x(-0.6)),
    ));
    let mut cube = |x: f32, z: f32, size: f32, color: [f32; 4], emissive: [f32; 3]| {
        w.spawn((
            Mesh {
                shape: Shape::Cube,
                color,
                emissive,
                ..Default::default()
            },
            Transform::from_xyz(x, 0.0, z).with_scale(Vec3::splat(size)),
        ));
    };
    cube(-2.5, 0.0, 1.5, [0.8, 0.1, 0.1, 1.0], [0.0; 3]);
    cube(20.0, -40.0, 11.0, [0.1, 0.8, 0.1, 1.0], [0.0; 3]);
    cube(0.0, 0.0, 0.6, [0.0, 0.0, 0.0, 1.0], [4.0, 3.0, 1.0]);
    app
}

fn picture(app: &mut App, name: &str) -> Vec<u8> {
    let rgba = screenshot(app, SIZE).unwrap();
    if let Some(folder) = std::env::var_os("QUASAR_TEST_PICTURES") {
        quasar_frame::Image::new(SIZE.0, SIZE.1, rgba.clone())
            .unwrap()
            .write_png(std::path::Path::new(&folder).join(format!("look-{name}.png")))
            .unwrap();
    }
    rgba
}

fn with(look: Look, name: &str) -> Vec<u8> {
    let mut app = app();
    app.world_mut().spawn((look, Transform::IDENTITY));
    picture(&mut app, name)
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [i32; 3] {
    let i = ((y * SIZE.0 + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]].map(i32::from)
}

const NEAR: (u32, u32) = (36, 60);
const FAR: (u32, u32) = (123, 60);
const CORNER: (u32, u32) = (3, 3);
/// Just beside the glowing cube.
const BESIDE: (u32, u32) = (80, 47);

fn sum(p: [i32; 3]) -> i32 {
    p.iter().sum()
}

#[test]
#[ignore = "needs a GPU"]
fn a_look_that_changes_nothing_changes_nothing() {
    let plain = picture(&mut app(), "none");
    let [r, g, _] = pixel(&plain, NEAR.0, NEAR.1);
    assert!(r > g * 2);
    let [r, g, _] = pixel(&plain, FAR.0, FAR.1);
    assert!(g > r * 2);
    assert!(plain == with(Look::default(), "default"));
    // The HDR way there ends in the same picture, give or take rounding.
    let barely = Look {
        saturation: 0.999,
        ..Default::default()
    };
    let hdr = with(barely, "hdr");
    let most = plain.iter().zip(&hdr).map(|(a, b)| a.abs_diff(*b)).max();
    assert!(most <= Some(2), "{most:?}");
}

#[test]
#[ignore = "needs a GPU"]
fn fog_hides_what_is_far_and_the_sky() {
    let fog = Fog {
        color: [0.5, 0.5, 0.5],
        start: 5.0,
        end: 40.0,
        ..Default::default()
    };
    let foggy = with(
        Look {
            fog,
            ..Default::default()
        },
        "fog",
    );
    let sky = pixel(&foggy, CORNER.0, CORNER.1);
    let far = pixel(&foggy, FAR.0, FAR.1);
    assert!(sky.iter().all(|c| (c - 128).abs() <= 2), "{sky:?}");
    assert!((0..3).all(|i| (sky[i] - far[i]).abs() <= 2), "{far:?}");
    let [r, g, _] = pixel(&foggy, NEAR.0, NEAR.1);
    assert!(r > g + 60, "{r} {g}");
}

#[test]
#[ignore = "needs a GPU"]
fn bloom_and_colors_change_the_picture() {
    let plain = picture(&mut app(), "none");
    let bloom = Look {
        bloom: 0.6,
        tone: ToneCurve::Film,
        ..Default::default()
    };
    let glowing = with(bloom, "bloom");
    let (a, b) = (
        pixel(&plain, BESIDE.0, BESIDE.1),
        pixel(&glowing, BESIDE.0, BESIDE.1),
    );
    assert!(b[0] > a[0] + 40, "{a:?} {b:?}");

    let gray = Look {
        saturation: 0.0,
        vignette: 1.0,
        ..Default::default()
    };
    let gray = with(gray, "gray");
    let [r, g, b] = pixel(&gray, NEAR.0, NEAR.1);
    assert!((r - g).abs() <= 1 && (g - b).abs() <= 1 && r > 20);
    assert!(sum(pixel(&gray, 0, 0)) < 60, "{:?}", pixel(&gray, 0, 0));

    let mood = Look {
        bloom: 0.4,
        sun_rays: 0.5,
        outline: 1.5,
        tone: ToneCurve::Soft,
        tint: [1.1, 1.0, 0.85],
        fog: Fog {
            ground: 0.05,
            ground_height: -1.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mood = with(mood, "mood");
    let sky = pixel(&plain, CORNER.0, CORNER.1);
    let near = pixel(&plain, NEAR.0, NEAR.1);
    let now = pixel(&mood, NEAR.0, NEAR.1);
    // The tint takes from blue, and the red cube stays the red one.
    assert!(now != near && now[0] > now[2], "{near:?} {now:?}");
    assert_ne!(sky, pixel(&mood, CORNER.0, CORNER.1));
}

#[test]
#[ignore = "needs a GPU"]
fn an_area_has_a_look_of_its_own() {
    let cave = Look {
        area: [4.0; 3],
        blend: 2.0,
        ambient: [0.0; 3],
        saturation: 0.0,
        exposure: 0.5,
        ..Default::default()
    };
    let at = |x: f32| {
        let mut app = app();
        // Around the camera, or beside it.
        app.world_mut()
            .spawn((cave, Transform::from_xyz(x, 0.0, 6.0)));
        app
    };
    let plain = picture(&mut app(), "none");
    assert!(plain == picture(&mut at(9.0), "outside"));
    let inside = picture(&mut at(0.0), "inside");
    let half = picture(&mut at(3.0), "half");
    let red = |p: &[u8]| {
        let [r, g, _] = pixel(p, NEAR.0, NEAR.1);
        r - g
    };
    assert!(red(&inside).abs() <= 1);
    assert!(red(&half) > 5 && red(&half) < red(&plain) - 5);

    // A slow computer keeps the colors and leaves out the rest.
    let bloom = Look {
        bloom: 0.6,
        ..Default::default()
    };
    let mut app = app();
    app.world_mut().spawn((bloom, Transform::IDENTITY));
    app.insert_resource(LookQuality::Low);
    assert!(plain == picture(&mut app, "low"));
}

#[test]
#[ignore = "needs a GPU"]
fn each_step_of_a_frame_is_timed_and_shown_when_asked() {
    use quasar_render_graph::runtime::{LastFrame, RenderRequests, RenderSetup, Renderer};
    let mut app = app();
    let bloom = Look {
        bloom: 0.6,
        ..Default::default()
    };
    let world = app.world_mut();
    world.spawn((bloom, Transform::IDENTITY));
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let supported = gpu.gpu_timestamps_supported();
    let shared = gpu.clone();
    let composer = world.resource::<RenderSetup>().build(&gpu).unwrap();
    let renderer = Renderer::inline_offscreen(gpu, composer, SIZE.0, SIZE.1).unwrap();
    world.insert_non_send(renderer);
    world.resource_mut::<RenderRequests>().readback = true;
    let mut frame = |timed: bool| {
        app.world_mut().resource_mut::<RenderRequests>().gpu_times = timed;
        app.frame(std::time::Duration::from_millis(20));
        app.world().resource::<LastFrame>().clone()
    };
    let plain = frame(false);
    assert!(plain.compose.gpu_steps.is_none());
    let timed = frame(true);
    assert!(plain.rgba == timed.rgba, "timing changes no pixels");
    assert_eq!(timed.compose.gpu_steps.is_some(), supported);
    if let Some(times) = timed.compose.gpu_steps {
        let steps = times.get().expect("read back, so it is done");
        let names: Vec<_> = steps.iter().map(|s| s.name.as_str()).collect();
        // The shadow maps are still those of the first frame.
        let expected = ["clear", "solid: objects", "post: bloom", "post: colors"];
        assert_eq!(names, expected);
        let all: u64 = steps.iter().map(|s| s.nanos).sum();
        let whole = timed.report.gpu_frame_nanos.unwrap();
        assert!(0 < all && all <= whole, "{all} of {whole}");
    }

    // The same steps show what they drew, and the shadows are drawn again.
    let pictures = shared.picture_steps("");
    assert!(plain.rgba == frame(false).rgba, "pictures change no pixels");
    let pictures = pictures.get().expect("read back, so it is done");
    let mut drawn: Vec<(&str, usize)> = Vec::new();
    for picture in pictures {
        let image = picture.image.as_ref().unwrap();
        if let Some(folder) = std::env::var_os("QUASAR_TEST_PICTURES") {
            let file = format!("step-{}.png", picture.file_name());
            let path = std::path::Path::new(&folder).join(file);
            image.write_png(path).unwrap();
        }
        match drawn.last_mut() {
            Some((name, count)) if *name == picture.name => *count += 1,
            _ => drawn.push((&picture.name, 1)),
        }
    }
    let names: Vec<_> = drawn.iter().map(|(name, _)| *name).collect();
    let expected = [
        "shadows",
        "shadows: objects",
        "clear",
        "solid: objects",
        "post: bloom",
        "post: colors",
    ];
    assert_eq!(names, expected);
    let [clear, objects] = [2, 3].map(|i| drawn[i].1);
    assert_eq!((clear, objects), (2, 2), "color and depth");
    let last = pictures.last().unwrap().image.as_ref().unwrap();
    assert!(
        plain.rgba.as_deref() == Some(&last.rgba),
        "the frame itself"
    );
}
