//! Block worlds in the standard renderer, together with everything else.
#![cfg(feature = "voxel")]

use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape};
use quasar_components::{AssetRoot, Projection, ShaderPack, Transform};
use quasar_math::{IVec3, Quat, Vec3};
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_standard::{StandardParts, StandardRenderPlugin, VoxelDrawing, screenshot};
use quasar_runtime::Extract;
use quasar_runtime::prelude::*;
use quasar_systems::voxel::{VoxelOutline, VoxelWorld, Voxels, placed};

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
    app.insert_resource(AssetRoot::folder(dir.path()));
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
    assert!(parts.names().iter().any(|n| n == "voxels"));
    parts.set_enabled("voxels", false);
    assert_eq!(red(game.picture()), 0);
    parts.set_enabled("voxels", true);
    assert!(red(game.picture()) > 100);
    game.app.world_mut().despawn(game.world);
    assert_eq!(red(game.picture()), 0);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_block_looks_like_a_cube_of_its_color() {
    let blocks = "[[block]]\nname = \"clay\"\ncolor = \"#804020\"\n";
    for sun in [false, true] {
        let mut game = game(blocks, sun);
        game.fill([-1, 0, 0], [-1, 0, 0], "clay");
        let color = [128.0 / 255.0, 64.0 / 255.0, 32.0 / 255.0, 1.0];
        game.cube(Vec3::new(0.5, 0.5, 0.5), color, false);
        let picture = game.picture();
        let block = picture.at(-0.5, 0.5, 1.0);
        let cube = picture.at(0.5, 0.5, 1.0);
        if !sun {
            assert_eq!(block, [128, 64, 32]);
        }
        for (a, b) in block.iter().zip(cube) {
            // A cube shines a little in the sun.
            let shine = if sun { 8 } else { 1 };
            assert!((b - a).abs() <= shine, "sun {sun}: {block:?}, {cube:?}");
        }
    }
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
    let file = game.dir.path().join("tile.png");
    write_tile(&file, &pixels);
    let picture = game.picture();
    assert_eq!(picture.at(0.25, 0.75, 1.0), [0, 0, 255]);
    assert_eq!(picture.at(0.75, 0.25, 1.0), [255, 255, 0]);
}

fn write_tile(file: &std::path::Path, pixels: &[[u8; 4]; 16]) {
    let image = quasar_frame::Image::new(4, 4, pixels.concat()).unwrap();
    image.write_png(file).unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_changed_picture_shows_while_the_game_runs() {
    let mut game = game(BLOCKS, false);
    let file = game.dir.path().join("tile.png");
    write_tile(&file, &[[0, 0, 255, 255]; 16]);
    game.fill([-1, -1, 0], [0, 0, 0], "picture");
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let setup = game.app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).unwrap();
    let target = quasar_frame::OffscreenTarget::new(&gpu, 64, 64).unwrap();
    // Draws until the middle of the picture has the colour.
    let mut shows = |color: [u8; 3]| {
        (0..200).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(20));
            let world = game.app.world_mut();
            quasar_components::propagate_transforms(world);
            world.run_schedule(Extract);
            let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
            let report = composer.render_offscreen(&gpu, &target, &snapshot.view());
            let i = (32 * 64 + 32) * 4;
            report.unwrap().rgba[i..i + 3] == color
        })
    };
    assert!(shows([0, 0, 255]));
    write_tile(&file, &[[255, 255, 0, 255]; 16]);
    assert!(shows([255, 255, 0]));
    composer.release(&gpu).unwrap();
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_ground_goes_on_beyond_the_loaded_chunks() {
    let mut game = game(BLOCKS, false);
    // Look out over it from above.
    let world = game.app.world_mut();
    let camera = world.query_filtered::<Entity, With<Camera>>().single(world);
    world.entity_mut(camera.unwrap()).insert((
        Transform::from_xyz(0.0, 20.0, 0.0),
        Camera {
            clear_color: [0.0, 0.0, 0.0, 1.0],
            ambient: [1.0; 3],
            projection: Projection::Perspective {
                fov_y: 60.0,
                near: 0.1,
                far: 4000.0,
            },
            ..Camera::default()
        },
    ));
    let mut world = world.get_mut::<VoxelWorld>(game.world).unwrap();
    world.terrain = "flat".into();
    let ground = |p: Picture| p.count(|c| c[0] > 0);
    let near = ground(game.picture());
    let set = |game: &mut Game, far| {
        let world = game.app.world_mut();
        world.get_mut::<VoxelWorld>(game.world).unwrap().far = far;
    };
    set(&mut game, 5);
    let picture = game.picture();
    let half = (SIZE.0 * SIZE.1 / 2) as usize;
    let all = ground(picture);
    assert!(near < half * 9 / 10, "{near} of {half}");
    assert!(all > half * 19 / 20 && all <= half, "{all} of {half}");
    let stats = VoxelDrawing::of(game.app.world_mut()).stats();
    assert!(stats.far.tiles > 20 && stats.far.pending == 0, "{stats:?}");
    set(&mut game, 0);
    assert_eq!(ground(game.picture()), near);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn outlines_go_around_blocks() {
    let mut game = game(BLOCKS, false);
    game.fill([-2, -2, 0], [1, 1, 0], "white");
    let blue = |p: &Picture| p.count(|c| c == [0, 0, 255]);
    assert_eq!(blue(&game.picture()), 0);
    let mut mark = VoxelOutline::around([0, 0, 0]);
    mark.color = [0.0, 0.0, 1.0, 1.0];
    let of_world = ChildOf(game.world);
    let mark = game.app.world_mut().spawn((mark, of_world)).id();
    let one = blue(&game.picture());
    assert!(one > 20, "{one}");
    let mut outline = game.app.world_mut().get_mut::<VoxelOutline>(mark).unwrap();
    outline.from = [-2, -2, 0];
    let four = blue(&game.picture());
    assert!(four > one * 3 / 2, "{four} and {one}");
}

/// A pack that shows where the sun's shadows are, in red, and where solid
/// blocks face up, in green, with a number of its own in blue.
const PACK: &str = r#"{
    "format": 1,
    "name": "test",
    "shadow": { "size": 512, "extent": 16.0, "depth": 64.0 },
    "gbuffers": [{ "name": "normal", "format": "rgba16float" }],
    "buffers": [{ "name": "own", "values": [0.0, 0.0, 0.0, 0.0] }],
    "passes": [{
        "name": "show",
        "inputs": ["scene", "depth", "normal", "shadow"],
        "buffers": ["own"],
        "output": "output",
        "shader": { "path": "show.wgsl" }
    }]
}"#;

const SHOW: &str = r#"
@fragment
fn fs(in: QuasarVertex) -> @location(0) vec4<f32> {
    let texel = vec2<i32>(in.uv * vec2<f32>(textureDimensions(depth)));
    let d = textureLoad(depth, texel, 0);
    if (d >= 1.0) { return vec4<f32>(0.0, 0.0, 0.0, 1.0); }
    let up = textureLoad(normal, texel, 0).y;
    let dark = 1.0 - quasar_shadow(quasar_world(in.uv, d), 0.01);
    return vec4<f32>(dark, up, own.v[0].x, 1.0);
}"#;

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_shader_pack_draws_the_scene_with_its_own_shader() {
    let mut game = game(BLOCKS, true);
    // The sun straight above a floor, with a block and a cube over it.
    let world = game.app.world_mut();
    let sun = world.query_filtered::<Entity, With<Light>>().single(world);
    let down = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    world
        .entity_mut(sun.unwrap())
        .insert(Transform::default().with_rotation(down));
    game.fill([-6, -3, -6], [5, -3, 3], "white");
    game.fill([-3, 1, 0], [-2, 1, 1], "red");
    game.cube(Vec3::new(2.0, 1.0, 1.0), [1.0; 4], false);
    let dir = game.dir.path().join("pack");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("pipeline.json"), PACK).unwrap();
    std::fs::write(dir.join("show.wgsl"), SHOW).unwrap();
    let pack = ShaderPack::new("pack/pipeline.json");
    let pack = game.app.world_mut().spawn(pack).id();
    let picture = game.picture();
    let floor = |x: f32, z: f32| {
        // Down to the floor's top along the line of sight.
        let t = 6.0 - z;
        picture.at(x * 1.0, -2.0, 6.0 - t)
    };
    assert_eq!(floor(0.0, 1.0), [0, 255, 0], "in the sun");
    assert_eq!(floor(-2.0, 1.0), [255, 255, 0], "below the block");
    assert_eq!(floor(2.0, 1.0), [255, 255, 0], "below the cube");
    // Its numbers can be changed from the component.
    let mut settings = game.app.world_mut().get_mut::<ShaderPack>(pack).unwrap();
    settings
        .buffers
        .insert("own".into(), vec![1.0, 0.0, 0.0, 0.0]);
    assert_eq!(game.picture().at(0.0, -2.0, 1.0), [0, 255, 255]);
    // One that the pack doesn't have leaves the others as they are.
    let mut settings = game.app.world_mut().get_mut::<ShaderPack>(pack).unwrap();
    settings.buffers.insert("a missing one".into(), vec![1.0]);
    assert_eq!(game.picture().at(0.0, -2.0, 1.0), [0, 255, 255]);
    let mut settings = game.app.world_mut().get_mut::<ShaderPack>(pack).unwrap();
    settings.buffers.clear();
    // A shader that can't run doesn't stop the game.
    let broken = SHOW.replace("quasar_shadow", "no_such_function");
    std::fs::write(dir.join("show.wgsl"), broken).unwrap();
    assert!(game.picture().at(0.0, -2.0, 1.0)[0] > 200);
    // A mistake is told, and the scene is drawn without the pack.
    let mut settings = game.app.world_mut().get_mut::<ShaderPack>(pack).unwrap();
    settings.file = "pack/other.json".into();
    let picture = game.picture();
    assert!(picture.at(0.0, -2.0, 1.0)[0] > 200);
}

/// A world that is all there, made of `size` stone blocks, at `at`.
fn ship(game: &mut Game, at: Vec3, turned: Quat, size: IVec3) -> Entity {
    let world = game.app.world_mut();
    let ship = VoxelWorld {
        corner_shade: 0.0,
        ..VoxelWorld::grid("blocks.toml")
    };
    let at = Transform::from_translation(at).with_rotation(turned);
    let ship = world.spawn((ship, at)).id();
    game.app.run_ticks(1);
    let mut voxels = game.app.world_mut().get_mut::<Voxels>(ship).unwrap();
    voxels.fill(IVec3::ZERO, size - 1, "white").unwrap();
    ship
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn many_worlds_of_the_same_blocks_share_what_draws_them() {
    let mut game = game(BLOCKS, false);
    let drawing = VoxelDrawing::of(game.app.world_mut());
    // A red wall far back, and turned ships in front of it.
    game.fill([-16, -16, -8], [15, 15, -8], "red");
    let half = Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
    let ships: Vec<Entity> = (0..3)
        .map(|i| {
            let at = Vec3::new(i as f32 * 3.0 - 3.0, -0.7, 0.0);
            ship(&mut game, at, half, IVec3::ONE)
        })
        .collect();
    let white = |c: [i32; 3]| c.iter().all(|c| *c > 240);
    let red = |c: [i32; 3]| c[0] > 240 && c[1] < 10;
    let picture = game.picture();
    for x in [-3.0, 0.0, 3.0] {
        assert!(
            white(picture.at(x, 0.0, 1.0)),
            "{:?}",
            picture.at(x, 0.0, 1.0)
        );
        // It stands on its edge: nothing beside its middle at the bottom.
        assert!(red(picture.at(x + 0.5, -0.6, 1.0)));
    }
    let stats = drawing.stats();
    assert_eq!((stats.worlds, stats.renderers), (4, 1));

    // One moves, one goes, one gets dark.
    let world = game.app.world_mut();
    world.get_mut::<Transform>(ships[0]).unwrap().translation.y = 1.3;
    world.despawn(ships[1]);
    let mut dark = world.get_mut::<VoxelWorld>(ships[2]).unwrap();
    (dark.sky_brightness, dark.darkness) = (0.0, 0.25);
    game.app.run_ticks(1);
    let picture = game.picture();
    assert_eq!(drawing.stats().worlds, 3);
    assert!(red(picture.at(-3.0, 0.0, 1.0)) && white(picture.at(-3.0, 2.0, 1.0)));
    assert!(red(picture.at(0.0, 0.0, 1.0)));
    let [r, g, b] = picture.at(3.0, 0.0, 1.0);
    assert!(r == g && g == b && (30..200).contains(&r), "{r} {g} {b}");
    // The wall is as bright as before.
    assert!(red(picture.at(0.0, 2.0, 1.0)));
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_ship_turns_and_flies_with_its_light_and_shadow() {
    let mut game = game(BLOCKS, true);
    // The ground, seen from above at an angle, and a ship over it.
    game.fill([-16, -4, -16], [15, -4, 5], "white");
    let still = game.picture();
    // Beside the ground: over it, it would take some of its sky light.
    let far = Vec3::new(100.0, 0.0, 0.0);
    let ship = ship(&mut game, far, Quat::IDENTITY, IVec3::new(4, 1, 4));
    game.app.run_ticks(1);
    let without = game.picture();
    assert!(still.0 == without.0);
    let fly = |game: &mut Game, shadows: bool| {
        let world = game.app.world_mut();
        world.get_mut::<Transform>(ship).unwrap().translation = Vec3::new(-2.0, -1.0, -4.0);
        world.get_mut::<VoxelWorld>(ship).unwrap().shadows = shadows;
        game.app.run_ticks(1);
        game.picture()
    };
    let darker = |a: &Picture, b: &Picture| {
        let pairs = a.0.chunks(4).zip(b.0.chunks(4));
        pairs.filter(|(a, b)| a[1] + 40 < b[1]).count()
    };
    let (casts, does_not) = (fly(&mut game, true), fly(&mut game, false));
    let shadow = darker(&casts, &does_not);
    assert!(shadow > 200, "{shadow}");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_ship_carries_its_lamp_through_the_night() {
    let blocks = format!("{BLOCKS}\n[[block]]\nname = \"lamp\"\ncolor = \"#ffffff\"\nlight = 14\n");
    let mut game = game(&blocks, false);
    // A wall in the dark, and a ship with a lamp at one end before it.
    game.fill([-16, -16, -3], [15, 15, -3], "red");
    let ship = ship(
        &mut game,
        Vec3::new(-6.0, 0.0, -1.0),
        Quat::IDENTITY,
        IVec3::new(4, 1, 1),
    );
    let world = game.app.world_mut();
    let mut voxels = world.get_mut::<Voxels>(ship).unwrap();
    voxels.set(IVec3::new(0, 1, 0), "lamp").unwrap();
    for mut settings in world.query::<&mut VoxelWorld>().iter_mut(world) {
        (settings.sky_brightness, settings.darkness) = (0.0, 0.0);
    }
    game.app.run_ticks(2);
    let red = |p: &Picture, x: f32| p.at(x, 3.0, -2.0)[0];
    let picture = game.picture();
    let (left, right) = (red(&picture, -4.0), red(&picture, 4.0));
    assert!(left > right + 60, "{left} {right}");
    // The ship itself is brighter where the lamp is.
    let along = |p: &Picture, x: f32| p.at(x, 0.5, 0.0)[1];
    let (lamp, end) = (along(&picture, -4.7), along(&picture, -2.3));
    assert!(lamp > end + 10, "{lamp} {end}");

    // It moves with its light, and nothing new goes to who draws it.
    let readers = [ship, game.world].map(|e| {
        let voxels = game.app.world().get::<Voxels>(e).unwrap();
        voxels.feed().subscribe()
    });
    let frame = |game: &mut Game| {
        game.app.run_ticks(1);
        game.app.world_mut().run_schedule(Extract);
        let new = readers.each_ref();
        new.map(|r| (r.take().len(), r.take_light().len()))
    };
    while frame(&mut game) != [(0, 0); 2] {}
    let mut at = game.app.world_mut().get_mut::<Transform>(ship).unwrap();
    at.translation.x = 4.0;
    // The light of the world where it comes near other chunks.
    let [ship, (wall, _)] = frame(&mut game);
    assert_eq!((ship, wall), ((0, 0), 0));
    let picture = game.picture();
    let (left, right) = (red(&picture, -4.0), red(&picture, 4.0));
    assert!(right > left + 60, "{left} {right}");
}
