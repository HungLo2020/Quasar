//! Materials with shaders of their own: from the file to the picture.
use quasar_assets::drafts;
use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape};
use quasar_components::{AssetRoot, Lighting3d, Material, MaterialFile, ParameterValue, Transform};
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{Quat, Vec3};
use quasar_render_graph::Composer;
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_standard::StandardRenderPlugin;
use quasar_runtime::Extract;
use quasar_runtime::prelude::*;
use std::path::PathBuf;

const SIZE: (u32, u32) = (160, 120);

/// Glows in one color.
const PAINT: &str = "struct Parameters { color: vec3<f32>, more: f32 }
const defaults = Parameters(vec3<f32>(0.0, 1.0, 0.0), 0.0);
var<uniform> parameters: Parameters;
var spots: texture_2d<f32>;
fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    let spot = textureSample(spots, repeating, in.uv).rgb;
    (*out).color = vec3<f32>(0.0);
    (*out).glow = parameters.color * spot;
}
";
/// Goes up with time, and is half there.
const RISING: &str = "const reach = 2.0;
const see_through = true;
fn shape(in: ShapeInput, out: ptr<function, Shape>) { (*out).position.y += in.time; }
fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
    (*out).glow = vec3<f32>(1.0);
    (*out).opacity = 0.5;
}
";

struct Stage {
    app: App,
    gpu: Gpu,
    target: OffscreenTarget,
    composer: Composer,
    folder: tempfile::TempDir,
}

impl Stage {
    /// A black room without light, seen from 6 units away.
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in files {
            std::fs::write(folder.path().join(name), text).unwrap();
        }
        let mut app = App::new();
        app.insert_resource(AssetRoot::folder(folder.path()));
        app.add_plugins(StandardRenderPlugin::default());
        app.world_mut().spawn((
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ambient: [0.0; 3],
                ..Camera::default()
            },
            Transform::from_xyz(0.0, 0.0, 6.0),
        ));
        // Without any light there would be one to see by.
        app.world_mut().spawn(Light {
            intensity: 0.0,
            ..Light::default()
        });
        let gpu = Gpu::headless().unwrap();
        let setup = app.world().resource::<RenderSetup>().clone();
        Self {
            composer: setup.build(&gpu).unwrap(),
            target: OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap(),
            app,
            gpu,
            folder,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn card(&mut self, at: Vec3, material: Material) -> Entity {
        let mesh = Mesh {
            shape: Shape::Quad,
            ..Mesh::default()
        };
        let w = self.app.world_mut();
        w.spawn((mesh, Transform::from_translation(at), material))
            .id()
    }

    fn frame(&mut self) -> Vec<u8> {
        let world = self.app.world_mut();
        quasar_components::propagate_transforms(world);
        world.insert_resource(Extracted::default());
        world.run_schedule(Extract);
        let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
        let report = self
            .composer
            .render_offscreen(&self.gpu, &self.target, &snapshot.view());
        report.unwrap().rgba
    }

    fn problems(&self) -> Vec<String> {
        self.composer.problems().map(str::to_owned).collect()
    }
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * SIZE.0 + x) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn middle(rgba: &[u8]) -> [u8; 3] {
    pixel(rgba, SIZE.0 / 2, SIZE.1 / 2)
}

#[test]
#[ignore = "requires Vulkan"]
fn a_material_has_a_shader_with_settings() {
    let mut stage = Stage::new(&[
        ("paint.wgsl", PAINT),
        (
            "red.material.json",
            r#"{"shader": "paint.wgsl", "parameters": {"color": [1, 0, 0]}}"#,
        ),
    ]);
    let spots = quasar_frame::Image::new(1, 1, vec![255, 255, 0, 255]).unwrap();
    spots.write_png(stage.file("spots.png")).unwrap();
    let card = stage.card(Vec3::ZERO, Material::shader("paint.wgsl"));
    assert_eq!(middle(&stage.frame()), [0, 255, 0]);
    let set = |stage: &mut Stage, material: Material| {
        *stage.app.world_mut().get_mut::<Material>(card).unwrap() = material;
    };
    let white = Material::shader("paint.wgsl").with("color", [1.0, 1.0, 1.0]);
    set(&mut stage, white.clone());
    assert_eq!(middle(&stage.frame()), [255; 3]);
    set(&mut stage, white.with("spots", "spots.png"));
    assert_eq!(middle(&stage.frame()), [255, 255, 0]);
    set(&mut stage, Material::file("red.material.json"));
    assert_eq!(middle(&stage.frame()), [255, 0, 0]);
    assert_eq!(stage.problems(), [""; 0]);
    // What doesn't fit is named, and the rest counts.
    let odd = Material::shader("paint.wgsl")
        .with("color", [0.0, 0.0, 1.0])
        .with("colour", 1.0)
        .with("more", [1.0, 2.0])
        .with("dots", "spots.png");
    set(&mut stage, odd);
    assert_eq!(middle(&stage.frame()), [0, 0, 255]);
    let problems = stage.problems();
    assert_eq!(problems.len(), 3, "{problems:?}");
    assert!(problems.iter().all(|p| p.starts_with("paint.wgsl: ")));
    assert!(problems[0].contains("`colour`; it has color, more"));
    // Also while it rests.
    set(&mut stage, Material::file("red.material.json"));
    for _ in 0..40 {
        assert_eq!(middle(&stage.frame()), [255, 0, 0]);
    }
    assert_eq!(stage.problems(), [""; 0]);
}

#[test]
#[ignore = "requires Vulkan"]
fn a_shader_is_read_again_and_keeps_its_last_good_version() {
    let mut stage = Stage::new(&[("paint.wgsl", PAINT)]);
    let path = stage.file("paint.wgsl");
    let broken = PAINT.replace("parameters.color * spot", "parameters.colr");
    drafts::set(&path, Some(broken.clone().into_bytes()));
    stage.card(Vec3::ZERO, Material::shader("paint.wgsl"));
    // As if it had no shader: nothing lights it.
    assert_eq!(middle(&stage.frame()), [0; 3]);
    let problems = stage.problems();
    assert!(
        problems.len() == 1 && problems[0].starts_with("paint.wgsl: line 8"),
        "{problems:?}"
    );
    // The same material gets it once it is fine, also when it rests.
    for _ in 0..40 {
        stage.frame();
    }
    drafts::set(&path, None);
    assert_eq!(middle(&stage.frame()), [0, 255, 0]);
    assert_eq!(stage.problems(), [""; 0]);
    let other = PAINT.replace("(0.0, 1.0, 0.0), 0.0", "(0.0, 1.0, 1.0), 0.0");
    drafts::set(&path, Some(other.into_bytes()));
    assert_eq!(middle(&stage.frame()), [0, 255, 255]);
    drafts::set(&path, Some(broken.into_bytes()));
    assert_eq!(middle(&stage.frame()), [0, 255, 255]);
    assert_eq!(stage.problems().len(), 1);
    drafts::set(&path, None);
}

#[test]
#[ignore = "requires Vulkan"]
fn a_shader_moves_a_mesh_with_the_time_and_lets_what_is_behind_through() {
    for realistic in [false, true] {
        let mut stage = Stage::new(&[("rising.wgsl", RISING)]);
        if realistic {
            stage.app.world_mut().spawn(Lighting3d::default());
        }
        // It starts below what the camera sees.
        let low = Vec3::new(0.0, -5.0, 0.0);
        stage.card(low, Material::shader("rising.wgsl"));
        assert_eq!(middle(&stage.frame()), [0; 3]);
        let ticks = stage.app.world().resource::<Clock>().rate() as u64 * 5;
        stage.app.run_ticks(ticks);
        let gray = middle(&stage.frame());
        assert!((90..200).contains(&gray[0]), "{realistic}: {gray:?}");
        assert_eq!(stage.problems(), [""; 0]);
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn shadows_follow_the_shader() {
    let lift = "const reach = 3.0;
        struct Parameters { up: f32 }
        const defaults = Parameters(0.0);
        var<uniform> parameters: Parameters;
        fn shape(in: ShapeInput, out: ptr<function, Shape>) { (*out).position.y += parameters.up; }";
    let mut stage = Stage::new(&[("lift.wgsl", lift)]);
    let wall = Mesh {
        shape: Shape::Quad,
        ..Mesh::default()
    };
    let w = stage.app.world_mut();
    let place = Transform {
        scale: Vec3::splat(20.0),
        ..Transform::from_xyz(0.0, 0.0, -3.0)
    };
    w.spawn((wall, place));
    // From the side, so that a shadow falls beside the thing.
    w.spawn((
        Transform::default().with_rotation(Quat::from_rotation_y(0.6)),
        Light {
            kind: LightKind::Directional,
            shadows: true,
            ..Light::default()
        },
    ));
    let card = stage.card(
        Vec3::ZERO,
        Material::shader("lift.wgsl").with("up", ParameterValue::Number(0.0)),
    );
    let dark = |rgba: &[u8]| {
        let at = |x: u32, y: u32| pixel(rgba, x, y)[0] < 40;
        let all = (0..SIZE.1).flat_map(|y| (0..SIZE.0).map(move |x| (x, y)));
        let rows: Vec<u32> = all.filter(|(x, y)| at(*x, *y)).map(|(_, y)| y).collect();
        assert!(rows.len() > 50, "no shadow: {}", rows.len());
        rows.iter().sum::<u32>() / rows.len() as u32
    };
    let before = dark(&stage.frame());
    let mut material = stage.app.world_mut().get_mut::<Material>(card).unwrap();
    material.parameters.insert("up".into(), 1.0.into());
    let after = dark(&stage.frame());
    assert!(after + 10 < before, "{before} to {after}");
}

#[test]
fn settings_are_plain_in_files() {
    let text = r#"{"shader": "a.wgsl", "parameters": {"on": true, "size": 2.5, "tint": [1.0, 0.5, 0.0], "dots": "a.png"}}"#;
    let read: MaterialFile = serde_json::from_str(text).unwrap();
    let made = Material::shader("a.wgsl")
        .with("on", true)
        .with("size", 2.5)
        .with("tint", [1.0, 0.5, 0.0])
        .with("dots", "a.png");
    assert_eq!(read.material, made);
    let again = serde_json::to_string(&read).unwrap();
    assert_eq!(serde_json::from_str::<MaterialFile>(&again).unwrap(), read);
}
