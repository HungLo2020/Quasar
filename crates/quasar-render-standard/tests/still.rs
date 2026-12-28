//! Things that rest stay on the graphics card, and look the same there.
use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape};
use quasar_components::{AssetRoot, Hidden, Lighting3d, Material, Transform};
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{Quat, Vec3};
use quasar_render_graph::Composer;
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_standard::{StandardFrame, StandardRenderPlugin};
use quasar_runtime::Extract;
use quasar_runtime::prelude::*;

const SIZE: (u32, u32) = (320, 200);
const THINGS: usize = 700;
/// Longer than something waits before it rests.
const LONG: usize = 25;

struct Yard {
    app: App,
    things: Vec<Entity>,
    drawing: Option<(Gpu, OffscreenTarget, Composer)>,
    folder: tempfile::TempDir,
}

impl Yard {
    fn new(realistic: bool, with_card: bool) -> Self {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join("brick.material.json"),
            r#"{"color": [0.9, 0.3, 0.2, 1], "roughness": 0.8}"#,
        )
        .unwrap();
        let mut app = App::new();
        app.insert_resource(AssetRoot::folder(folder.path()));
        app.add_plugins(StandardRenderPlugin::default());
        let w = app.world_mut();
        if realistic {
            w.spawn(Lighting3d {
                occlusion: 0.0,
                screen_reflections: 0.0,
                ..Lighting3d::default()
            });
        }
        let eye = Transform::from_xyz(0.0, 9.0, 14.0).looking_at(Vec3::new(0.0, 0.0, -6.0));
        w.spawn((eye, Camera::default()));
        w.spawn((
            Transform::default().looking_at(Vec3::new(-0.5, -1.0, -0.3)),
            Light {
                kind: LightKind::Directional,
                ..Light::default()
            },
        ));
        let ground = Transform {
            scale: Vec3::new(90.0, 1.0, 90.0),
            ..Transform::from_xyz(0.0, -1.0, 0.0)
        };
        w.spawn((ground, Mesh::default()));
        let mut things = Vec::new();
        for i in 0..THINGS {
            let at = Vec3::new((i % 28) as f32 * 1.6 - 22.0, 0.0, (i / 28) as f32 * -1.6);
            let place = Transform {
                rotation: Quat::from_rotation_y(i as f32),
                scale: Vec3::splat(0.8 + (i % 4) as f32 * 0.1),
                ..Transform::from_translation(at)
            };
            let shapes = [Shape::Cube, Shape::Sphere, Shape::Cylinder, Shape::Quad];
            let color = (i % 5) as f32 * 0.2;
            let mesh = Mesh {
                shape: shapes[i % 4].clone(),
                color: [color, 0.6, 1.0 - color, if i % 50 == 7 { 0.5 } else { 1.0 }],
                emissive: [if i % 11 == 0 { 0.4 } else { 0.0 }; 3],
                unlit: i % 31 == 0,
                shadows: i % 6 != 0,
                ..Mesh::default()
            };
            let mut thing = w.spawn((place, mesh));
            match i % 3 {
                0 => thing.insert(Material::file("brick.material.json")),
                1 => thing.insert(Material {
                    roughness: 0.2,
                    metal: 1.0,
                    ..Material::default()
                }),
                _ => &mut thing,
            };
            things.push(thing.id());
        }
        let drawing = with_card.then(|| {
            let gpu = Gpu::headless().unwrap();
            let setup = app.world().resource::<RenderSetup>().clone();
            let composer = setup.build(&gpu).unwrap();
            let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
            (gpu, target, composer)
        });
        Self {
            app,
            things,
            drawing,
            folder,
        }
    }

    /// How many things move and rest, and the picture.
    fn frame(&mut self) -> (usize, usize, Vec<u8>) {
        let world = self.app.world_mut();
        quasar_components::propagate_transforms(world);
        world.insert_resource(Extracted::default());
        world.run_schedule(Extract);
        let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
        let frame = snapshot.get::<StandardFrame>().unwrap();
        let counts = (frame.meshes.len(), frame.still.iter().count());
        let picture = self.drawing.as_mut().map(|(gpu, target, composer)| {
            let report = composer.render_offscreen(gpu, target, &snapshot.view());
            report.unwrap().rgba
        });
        (counts.0, counts.1, picture.unwrap_or_default())
    }

    fn rest(&mut self) -> Vec<u8> {
        for _ in 0..LONG {
            self.frame();
        }
        let (moving, _, picture) = self.frame();
        assert_eq!(moving, 0);
        picture
    }

    fn lift_all(&mut self, by: f32) {
        for e in self.things.clone() {
            if let Some(mut place) = self.app.world_mut().get_mut::<Transform>(e) {
                place.translation.y += by;
            }
        }
    }
}

/// How many pixels differ by more than rounding.
fn different(a: &[u8], b: &[u8]) -> usize {
    let pixels = a.chunks(4).zip(b.chunks(4));
    pixels
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 3))
        .count()
}

#[test]
fn only_what_changes_is_copied_again() {
    let mut yard = Yard::new(false, false);
    let all = THINGS + 1;
    // New things rest until they move.
    assert_eq!(yard.frame(), (0, all, Vec::new()));
    let still = |yard: &mut Yard| {
        let world = yard.app.world_mut();
        quasar_components::propagate_transforms(world);
        world.insert_resource(Extracted::default());
        world.run_schedule(Extract);
        let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
        snapshot.get::<StandardFrame>().unwrap().still.clone()
    };
    let (a, b) = (still(&mut yard), still(&mut yard));
    let both = || a.groups().iter().zip(b.groups());
    assert!(both().all(|(a, b)| std::sync::Arc::ptr_eq(a, b)));

    let [one, two, three, four] = [3, 300, 500, 699].map(|i| yard.things[i]);
    let w = yard.app.world_mut();
    w.get_mut::<Transform>(one).unwrap().translation.y = 2.0;
    // Written to, but the same.
    let mut place = w.get_mut::<Transform>(two).unwrap();
    place.translation.y += 0.0;
    w.despawn(three);
    w.entity_mut(four).insert(Hidden {});
    let c = still(&mut yard);
    let changed = b.groups().iter().zip(c.groups());
    let changed = changed.filter(|(b, c)| !std::sync::Arc::ptr_eq(b, c));
    assert!(changed.count() <= 3);
    assert_eq!(yard.frame(), (1, all - 3, Vec::new()));
    for _ in 0..LONG {
        yard.frame();
    }
    assert_eq!(yard.frame(), (0, all - 2, Vec::new()));
    // A material that goes is a change too.
    let w = yard.app.world_mut();
    w.entity_mut(one).remove::<Material>();
    w.entity_mut(four).remove::<Hidden>();
    assert_eq!(yard.frame(), (1, all - 2, Vec::new()));
    // Nothing is there twice.
    let still = still(&mut yard);
    let mut ids: Vec<_> = still.iter().map(|item| item.entity).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), all - 2);
}

#[test]
#[ignore = "requires a wgpu device"]
fn what_rests_looks_as_if_it_moved() {
    for realistic in [false, true] {
        let mut yard = Yard::new(realistic, true);
        let resting = yard.rest();
        yard.lift_all(1.0);
        let (.., above) = yard.frame();
        yard.lift_all(-1.0);
        let (moving, still, back) = yard.frame();
        assert_eq!((moving, still), (THINGS, 1));
        assert!(different(&above, &back) > 10_000);
        let off = different(&resting, &back);
        assert!(off < 100, "{off}, realistic: {realistic}");
        // Some move, some rest.
        for e in yard.things.iter().step_by(3) {
            let mut place = yard.app.world_mut().get_mut::<Transform>(*e).unwrap();
            place.translation.y += 0.5;
        }
        let (.., mixed) = yard.frame();
        assert!(different(&mixed, &back) > 3000);
        let off = different(&mixed, &yard.rest());
        assert!(off < 100, "{off}, realistic: {realistic}");
    }
}

#[test]
#[ignore = "requires a wgpu device"]
fn what_rests_follows_its_material_file_and_the_light() {
    let mut yard = Yard::new(false, true);
    let red = yard.rest();
    let file = yard.folder.path().join("brick.material.json");
    let text = r#"{"color": [0.1, 0.2, 0.9, 1], "roughness": 0.8}"#;
    quasar_assets::drafts::set(&file, Some(text.into()));
    let (moving, _, blue) = yard.frame();
    assert_eq!(moving, 0);
    assert!(different(&red, &blue) > 3000);
    quasar_assets::drafts::set(&file, None);
    assert_eq!(different(&red, &yard.frame().2), 0);
    let sky = yard.app.world_mut().spawn(Lighting3d::default()).id();
    assert!(different(&red, &yard.frame().2) > 10_000);
    yard.app.world_mut().despawn(sky);
    assert_eq!(different(&red, &yard.frame().2), 0);
}
