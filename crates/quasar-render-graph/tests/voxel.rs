//! Block worlds in the standard renderer, together with everything else.
#![cfg(feature = "voxel")]

use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape};
use quasar_components::{AssetRoot, Transform};
use quasar_math::{IVec3, Quat, Vec3};
use quasar_render_graph::standard::{StandardParts, StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;
use quasar_systems::voxel::{VoxelWorld, Voxels, placed};

const SIZE: (u32, u32) = (320, 200);

const BLOCKS: &str = r##"
[[block]]
name = "red"
color = "#ff0000"
[[block]]
name = "white"
color = "#ffffff"
[[block]]
name = "glass"
color = "#00ff0080"
draw = "blend"
[[block]]
name = "picture"
texture = "tile.png"
"##;

struct Game {
    app: App,
    world: Entity,
    dir: tempfile::TempDir,
}

/// A camera 6 units in front of the origin, and a voxel world with nothing
/// in it. `sun` lights it from the upper right.
fn game(blocks: &str, sun: bool) -> Game {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blocks.toml"), blocks).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot(dir.path().to_owned()));
    app.add_plugins(StandardRenderPlugin::default());
    let world = app.world_mut();
    world.spawn((
        Transform::from_xyz(0.0, 0.0, 6.0),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            // All the light there is, unless there is a sun.
            ambient: if sun { [0.2; 3] } else { [1.0; 3] },
            ..Camera::default()
        },
    ));
    world.spawn((
        Transform::default()
            .with_rotation(Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.6)),
        Light {
            kind: LightKind::Directional,
            intensity: if sun { 1.0 } else { 0.0 },
            ..Light::default()
        },
    ));
    let world = world
        .spawn((
            VoxelWorld {
                terrain: String::new(),
                distance: 2,
                corner_shade: 0.0,
                ..VoxelWorld::new("blocks.toml")
            },
            Transform::default(),
        ))
        .id();
    app.startup();
    app.run_ticks(1);
    Game { app, world, dir }
}

impl Game {
    fn fill(&mut self, a: [i32; 3], b: [i32; 3], name: &str) {
        let mut voxels = self.app.world_mut().get_mut::<Voxels>(self.world).unwrap();
        voxels.fill(IVec3::from(a), IVec3::from(b), name).unwrap();
    }

    fn cube(&mut self, at: Vec3, color: [f32; 4], unlit: bool) {
        self.app.world_mut().spawn((
            Transform::from_translation(at),
            Mesh {
                shape: Shape::Cube,
                color,
                unlit,
                ..Mesh::default()
            },
        ));
    }

    fn picture(&mut self) -> Picture {
        Picture(screenshot(&mut self.app, SIZE).unwrap())
    }
}

struct Picture(Vec<u8>);

impl Picture {
    /// The colour at a place in the plane z = `z`.
    fn at(&self, x: f32, y: f32, z: f32) -> [i32; 3] {
        // The camera sees 60 degrees from top to bottom.
        let scale = SIZE.1 as f32 / 2.0 / (Camera::default().fov() / 2.0).tan() / (6.0 - z);
        let px = (SIZE.0 as f32 / 2.0 + x * scale) as u32;
        let py = (SIZE.1 as f32 / 2.0 - y * scale) as u32;
        let i = ((py * SIZE.0 + px) * 4) as usize;
        [0, 1, 2].map(|c| i32::from(self.0[i + c]))
    }

    fn count(&self, is: impl Fn([u8; 3]) -> bool) -> usize {
        let pixels = self.0.chunks(4);
        pixels.filter(|p| is([p[0], p[1], p[2]])).count()
    }
}

trait Fov {
    fn fov(&self) -> f32;
}

impl Fov for Camera {
    fn fov(&self) -> f32 {
        match self.projection {
            quasar_components::Projection::Perspective { fov_y, .. } => fov_y.to_radians(),
            _ => unreachable!(),
        }
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn walls_hide_what_is_behind_them_and_the_other_way_round() {
    let mut game = game(BLOCKS, false);
    // A wall on the left half, in front of one cube and behind another.
    game.fill([-8, -8, 0], [-1, 7, 0], "red");
    game.cube(Vec3::new(0.0, 0.0, -1.5), [0.0, 0.0, 1.0, 1.0], true);
    game.cube(Vec3::new(-1.2, 1.0, 1.5), [0.0, 1.0, 0.0, 1.0], true);
    let picture = game.picture();
    assert_eq!(picture.at(-0.2, 0.0, 1.0), [255, 0, 0]);
    assert_eq!(
        picture.at(0.2, 0.0, -1.0),
        [0, 0, 255],
        "the half next to it"
    );
    assert_eq!(picture.at(-1.2, 1.0, 2.0), [0, 255, 0]);
    assert_eq!(picture.at(2.0, 0.0, 0.0), [0, 0, 0]);

    // A change is there in the next picture, and so is a moved world with
    // smaller blocks.
    game.fill([-1, -1, 0], [-1, 0, 0], "air");
    assert_eq!(game.picture().at(-0.2, 0.0, -1.0), [0, 0, 255]);
    let half = placed(Vec3::new(1.0, 0.0, 0.0), 0.5);
    game.app.world_mut().entity_mut(game.world).insert(half);
    let picture = game.picture();
    assert_eq!(picture.at(0.3, 0.0, 0.5), [255, 0, 0]);
    assert_eq!(picture.at(-2.8, 0.0, 0.5), [255, 0, 0]);
    assert_eq!(picture.at(0.8, 0.2, 0.5), [0, 0, 0], "the hole");

    // Turned off like any other part, and gone with its entity.
    let red = |p: Picture| p.count(|c| c == [255, 0, 0]);
    let parts = StandardParts::of(game.app.world_mut());
    assert_eq!(parts.names(), ["voxels", "objects"]);
    parts.set_enabled("voxels", false);
    assert_eq!(red(game.picture()), 0);
    parts.set_enabled("voxels", true);
    assert!(red(game.picture()) > 100);
    game.app.world_mut().despawn(game.world);
    assert_eq!(red(game.picture()), 0);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn blocks_and_models_cast_shadows_on_each_other() {
    // A wall of blocks with a cube in front of it, or a wall that is a mesh
    // with a block in front of it. The shadow is to the lower left.
    let shadow = |blocks_in_front: bool, shadows: bool| {
        let mut game = game(BLOCKS, true);
        let front = Vec3::new(1.5, 1.5, 0.5);
        if blocks_in_front {
            let cell = front.floor().as_ivec3().to_array();
            game.fill(cell, cell, "white");
            game.app.world_mut().spawn((
                Transform::from_xyz(0.0, 0.0, -2.0).with_scale(Vec3::new(20.0, 20.0, 1.0)),
                Mesh {
                    shape: Shape::Quad,
                    ..Mesh::default()
                },
            ));
        } else {
            game.fill([-15, -15, -3], [15, 15, -3], "white");
            game.cube(front, [1.0; 4], false);
        }
        let mut world = game
            .app
            .world_mut()
            .get_mut::<VoxelWorld>(game.world)
            .unwrap();
        world.shadows = shadows;
        let picture = game.picture();
        // Where the sun's ray through the middle of the thing meets the wall.
        let sun = Quat::from_rotation_y(0.7) * Quat::from_rotation_x(-0.6) * Vec3::NEG_Z;
        let hit = front + sun * ((-2.0 - front.z) / sun.z);
        let [shaded, ..] = picture.at(hit.x, hit.y, -2.0);
        let [lit, ..] = picture.at(hit.x, hit.y - 2.0, -2.0);
        (lit, shaded)
    };
    for blocks_in_front in [true, false] {
        let (lit, shaded) = shadow(blocks_in_front, true);
        assert!(lit > shaded + 60, "{blocks_in_front}: {lit}, {shaded}");
        let (lit, shaded) = shadow(blocks_in_front, false);
        assert!(
            (lit - shaded).abs() < 5,
            "{blocks_in_front}: {lit}, {shaded}"
        );
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn see_through_blocks_and_models_are_sorted_together() {
    let mut game = game(BLOCKS, false);
    // From far to near: red, glass in one chunk, blue, glass in another.
    game.cube(Vec3::new(0.0, 0.0, -40.0), [1.0, 0.0, 0.0, 0.5], true);
    game.app
        .world_mut()
        .get_mut::<Transform>(game.world)
        .unwrap()
        .translation
        .z = -20.0;
    game.fill([-16, -16, 0], [15, 15, 0], "glass");
    game.fill([-16, -16, 20], [15, 15, 20], "glass");
    let mut big = game.app.world_mut().query::<(&Mesh, &mut Transform)>();
    for (_, mut at) in big.iter_mut(game.app.world_mut()) {
        at.scale = Vec3::splat(20.0);
    }
    game.cube(Vec3::new(0.0, 0.0, -8.0), [0.0, 0.0, 1.0, 0.5], true);
    let [r, g, b] = game.picture().at(0.02, 0.02, 0.0);
    // Glass over blue over glass over red, each half see-through.
    for (got, want) in [(r, 255 / 16), (g, 255 * 5 / 8), (b, 255 / 4)] {
        assert!((got - want).abs() <= 4, "{r} {g} {b}");
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn lamps_color_what_is_around_them_and_caves_are_dark() {
    let blocks =
        format!("{BLOCKS}\n[[block]]\nname = \"lamp\"\ncolor = \"#ff2020\"\nlight = [14, 0, 0]\n");
    let mut game = game(&blocks, false);
    // A closed room with the camera in it.
    game.fill([-9, -9, -4], [9, 9, 9], "white");
    game.fill([-8, -8, -3], [8, 8, 8], "air");
    let dark = game.picture().at(1.5, 1.5, -3.0);
    assert!(dark.iter().all(|c| *c < 40), "{dark:?}");
    game.fill([0, 0, -3], [0, 0, -3], "lamp");
    let [r, g, b] = game.picture().at(1.5, 1.5, -3.0);
    assert!(r > 120 && g < 40 && b < 40, "{r} {g} {b}");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_missing_picture_is_told_and_shows_up_later() {
    let mut game = game(BLOCKS, false);
    game.fill([-1, -1, 0], [0, 0, 0], "picture");
    assert_eq!(game.picture().at(0.5, 0.5, 1.0), [255, 0, 255]);
    // The upper left quarter is blue.
    let mut pixels = [[255u8, 255, 0, 255]; 16];
    for i in [0, 1, 4, 5] {
        pixels[i] = [0, 0, 255, 255];
    }
    let file = std::fs::File::create(game.dir.path().join("tile.png")).unwrap();
    let mut png = png::Encoder::new(file, 4, 4);
    png.set_color(png::ColorType::Rgba);
    let mut png = png.write_header().unwrap();
    png.write_image_data(&pixels.concat()).unwrap();
    png.finish().unwrap();
    let picture = game.picture();
    assert_eq!(picture.at(0.25, 0.75, 1.0), [0, 0, 255]);
    assert_eq!(picture.at(0.75, 0.25, 1.0), [255, 255, 0]);
}
