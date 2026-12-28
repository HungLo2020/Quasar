//! Shadows of many lamps, and maps that are kept while nothing in them moves.
use quasar_components::render::{Animation, Camera, Light, LightKind, Mesh, Shape};
use quasar_components::{AssetRoot, ShadowQuality, Transform};
use quasar_frame::{Gpu, GraphicsResult, OffscreenTarget};
use quasar_math::{Mat4, Quat, Vec3};
use quasar_render_graph::Composer;
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_standard::{
    SceneView, StandardPart, StandardParts, StandardRenderPlugin, Step, StepContext,
};
use quasar_runtime::Extract;
use quasar_runtime::prelude::*;
use std::sync::{Arc, Mutex};

const SIZE: (u32, u32) = (320, 200);

/// Notes which maps are drawn again, and says what it would draw itself.
struct Watch {
    drawn: Arc<Mutex<Vec<usize>>>,
    stamp: Arc<Mutex<Option<u64>>>,
}

impl StandardPart for Watch {
    fn name(&self) -> &str {
        "watch"
    }

    fn casts_shadows(&self) -> bool {
        true
    }

    fn shadow_stamp(&self, _: Mat4, _: &SceneView) -> Option<u64> {
        *self.stamp.lock().unwrap()
    }

    fn draw(&mut self, _: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let maps = ctx.shadow_maps.iter().map(|m| m.light);
        self.drawn.lock().unwrap().extend(maps);
        Ok(())
    }
}

/// A game's window: frame after frame.
struct Window {
    gpu: Gpu,
    composer: Composer,
}

impl Window {
    fn new(app: &App) -> Self {
        let gpu = Gpu::headless().unwrap();
        let setup = app.world().resource::<RenderSetup>().clone();
        Self {
            composer: setup.build(&gpu).unwrap(),
            gpu,
        }
    }

    fn frame(&mut self, app: &mut App) -> Vec<u8> {
        let world = app.world_mut();
        quasar_components::propagate_transforms(world);
        world.insert_resource(Extracted::default());
        world.run_schedule(Extract);
        let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
        let target = OffscreenTarget::new(&self.gpu, SIZE.0, SIZE.1).unwrap();
        let composer = &mut self.composer;
        let report = composer.render_offscreen(&self.gpu, &target, &snapshot.view());
        report.unwrap().rgba
    }

    /// The picture once everything is loaded.
    #[cfg(any(feature = "terrain", feature = "voxel"))]
    fn settled(&mut self, app: &mut App) -> Vec<u8> {
        let mut last = self.frame(app);
        let mut same = 0;
        for _ in 0..400 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let now = self.frame(app);
            same = if now == last { same + 1 } else { 0 };
            if same == 6 {
                return now;
            }
            last = now;
        }
        panic!("it never comes to rest");
    }
}

/// How many pixels differ by more than rounding.
fn differ(a: &[u8], b: &[u8]) -> usize {
    let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
    let far = |(a, b): &(&[u8; 4], &[u8; 4])| (0..3).any(|i| a[i].abs_diff(b[i]) > 3);
    a.iter().zip(b).filter(far).count()
}

struct Hall {
    app: App,
    window: Window,
    drawn: Arc<Mutex<Vec<usize>>>,
    stamp: Arc<Mutex<Option<u64>>>,
}

impl Hall {
    /// Looks down on what is around the origin.
    fn new(height: f32) -> Self {
        let mut app = App::new();
        let fixtures = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../quasar-assets/tests/fixtures"
        );
        app.insert_resource(AssetRoot::folder(fixtures));
        app.add_plugins(StandardRenderPlugin::default());
        let (drawn, stamp) = (Arc::default(), Arc::new(Mutex::new(Some(0))));
        let w = app.world_mut();
        let (d, s) = (Arc::clone(&drawn), Arc::clone(&stamp));
        StandardParts::of(w).add(1, "watch", move |_| {
            let (drawn, stamp) = (Arc::clone(&d), Arc::clone(&s));
            Ok(Box::new(Watch { drawn, stamp }))
        });
        w.spawn((
            Transform::from_xyz(0.0, height, height * 0.3).looking_at(Vec3::ZERO),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ambient: [0.05; 3],
                ..Camera::default()
            },
        ));
        Self {
            window: Window::new(&app),
            app,
            drawn,
            stamp,
        }
    }

    fn cube(&mut self, at: Vec3, size: Vec3) -> Entity {
        let mesh = Mesh {
            shape: Shape::Cube,
            ..Mesh::default()
        };
        let at = Transform::from_translation(at).with_scale(size);
        self.app.world_mut().spawn((mesh, at)).id()
    }

    fn lamp(&mut self, kind: LightKind, at: Vec3, range: f32) -> Entity {
        let light = Light {
            kind,
            range,
            intensity: 2.0,
            ..Light::default()
        };
        let at = Transform::from_translation(at).looking_at(at - Vec3::Y);
        self.app.world_mut().spawn((light, at)).id()
    }

    /// A picture, and how many lights had a map drawn for it.
    fn frame(&mut self) -> (Vec<u8>, usize) {
        self.drawn.lock().unwrap().clear();
        let picture = self.window.frame(&mut self.app);
        let mut lights = std::mem::take(&mut *self.drawn.lock().unwrap());
        lights.sort_unstable();
        lights.dedup();
        (picture, lights.len())
    }

    /// The same frame drawn without anything from before.
    fn fresh(&mut self) -> Vec<u8> {
        Window::new(&self.app).frame(&mut self.app)
    }

    /// Whether what was kept looks right.
    fn check(&mut self, what: &str) -> usize {
        let (picture, drawn) = self.frame();
        let off = differ(&picture, &self.fresh());
        assert!(off == 0, "{what}: {off} pixels are not what they should be");
        drawn
    }

    fn at(&mut self, thing: Entity) -> Mut<'_, Transform> {
        self.app.world_mut().get_mut::<Transform>(thing).unwrap()
    }
}

/// 60 lamps, each with a post that casts a shadow.
fn market() -> (Hall, Vec<Entity>, Vec<Entity>) {
    let mut hall = Hall::new(26.0);
    hall.cube(Vec3::Y * -0.5, Vec3::new(60.0, 1.0, 40.0));
    let (mut lamps, mut posts) = (Vec::new(), Vec::new());
    for i in 0..60 {
        let at = Vec3::new(
            (i % 10) as f32 * 4.0 - 18.0,
            0.0,
            (i / 10) as f32 * 4.0 - 10.0,
        );
        posts.push(hall.cube(at + Vec3::X * 0.4, Vec3::new(0.3, 2.0, 0.3)));
        let kind = [LightKind::Point, LightKind::Spot][i % 2];
        lamps.push(hall.lamp(kind, at + Vec3::Y * 2.5, 4.0));
    }
    (hall, lamps, posts)
}

#[test]
#[ignore = "needs a graphics device"]
fn sixty_lamps_all_have_shadows() {
    let (mut hall, lamps, posts) = market();
    let with = hall.frame().0;
    for lamp in &lamps {
        let world = hall.app.world_mut();
        world.get_mut::<Light>(*lamp).unwrap().shadows = false;
    }
    let without = hall.frame().0;
    // Around every post something is darker.
    let world = hall.app.world_mut();
    let eye = Vec3::new(0.0, 26.0, 7.8);
    let view = quasar_math::look_at(eye, Vec3::ZERO, Vec3::Y).unwrap();
    let aspect = SIZE.0 as f32 / SIZE.1 as f32;
    let view =
        quasar_math::perspective(std::f32::consts::FRAC_PI_3, aspect, 0.1, 100.0).unwrap() * view;
    for post in posts {
        let mut at = world.get::<Transform>(post).unwrap().translation;
        at.y = 0.0;
        let p = view.project_point3(at + Vec3::X * 0.5);
        let x = SIZE.0 as f32 * (p.x + 1.0) / 2.0;
        let y = SIZE.1 as f32 * (1.0 - p.y) / 2.0;
        let around = (-3..=3).flat_map(|dx| (-3..=3).map(move |dy| (dx, dy)));
        let darker = around.filter(|(dx, dy)| {
            let i = (((y as i32 + dy) * SIZE.0 as i32 + x as i32 + dx) * 4) as usize;
            i32::from(without[i]) - i32::from(with[i]) > 12
        });
        assert!(darker.count() > 2, "the post at {at}");
    }
}

#[test]
#[ignore = "needs a graphics device"]
fn only_lamps_that_see_a_change_draw_their_maps_again() {
    let (mut hall, lamps, posts) = market();
    assert_eq!(hall.frame().1, 60);
    assert_eq!(hall.check("nothing moved"), 0);
    hall.at(posts[33]).translation.x += 0.3;
    let drawn = hall.check("a post moved");
    assert!((1..=9).contains(&drawn), "{drawn}");
    hall.at(lamps[7]).translation.x += 0.3;
    assert_eq!(hall.check("a lamp moved"), 1);
    // Light alone doesn't change shadows.
    let world = hall.app.world_mut();
    world.get_mut::<Light>(lamps[8]).unwrap().color = [1.0, 0.2, 0.1];
    assert_eq!(hall.check("a lamp turned red"), 0);
    hall.app.world_mut().despawn(posts[20]);
    let drawn = hall.check("a post went away");
    assert!((1..=9).contains(&drawn), "{drawn}");
    hall.app.world_mut().despawn(lamps[2]);
    assert_eq!(hall.check("a lamp went away"), 0);
    hall.cube(Vec3::new(2.4, 1.0, 1.0), Vec3::splat(0.5));
    assert!(hall.check("a cube came") > 0);
    // What a part of the game's own would draw.
    *hall.stamp.lock().unwrap() = Some(1);
    assert_eq!(hall.frame().1, 59);
    assert_eq!(hall.frame().1, 0);
    *hall.stamp.lock().unwrap() = None;
    assert_eq!(hall.frame().1, 59);
    assert_eq!(hall.frame().1, 59);
}

#[test]
#[ignore = "needs a graphics device"]
fn a_little_memory_makes_shadows_coarse_but_right() {
    let (mut hall, _, posts) = market();
    let quality = ShadowQuality {
        size: 1024,
        memory: 8,
    };
    hall.app.insert_resource(quality);
    let coarse = hall.frame().0;
    assert!(hall.check("with little memory") == 0);
    hall.app.insert_resource(ShadowQuality::default());
    let fine = hall.frame().0;
    assert!(fine != coarse);
    hall.at(posts[5]).translation.z += 0.2;
    hall.check("with more again");
}

#[test]
#[ignore = "needs a graphics device"]
fn an_animated_model_moves_in_kept_maps() {
    let mut hall = Hall::new(8.0);
    hall.cube(Vec3::Y * -0.5, Vec3::new(20.0, 1.0, 20.0));
    hall.lamp(LightKind::Spot, Vec3::new(0.0, 6.0, 0.0), 12.0);
    let model = Mesh {
        shape: Shape::Model("skinned_bar.gltf".into()),
        ..Mesh::default()
    };
    let lies = Transform::from_xyz(0.0, 1.5, 0.0).with_rotation(Quat::from_rotation_z(-1.2));
    let world = hall.app.world_mut();
    world.spawn((model, lies, Animation::new("bend")));
    hall.app.startup();
    let first = hall.frame().0;
    for _ in 0..4 {
        hall.app.run_ticks(7);
        assert_eq!(hall.check("the model bends"), 1);
    }
    assert!(differ(&first, &hall.frame().0) > 15);
    assert_eq!(hall.check("time stands still"), 0);
}

/// While the camera flies, maps of the sun stay for a while. That may not be
/// seen.
#[test]
#[ignore = "needs a graphics device"]
fn a_suns_shadows_stay_right_while_the_camera_moves() {
    let mut hall = Hall::new(10.0);
    hall.cube(Vec3::Y * -0.5, Vec3::new(200.0, 1.0, 200.0));
    for i in 0..60 {
        let at = Vec3::new((i * 7 % 30) as f32 - 15.0, 1.0, (i * 11 % 40) as f32 - 30.0);
        hall.cube(at, Vec3::new(0.5, 2.0, 0.5));
    }
    let sun = Light {
        kind: LightKind::Directional,
        ..Light::default()
    };
    let to = Transform::default().looking_at(Vec3::new(-0.5, -1.0, -0.3));
    let world = hall.app.world_mut();
    world.spawn((sun, to));
    let camera = world.query_filtered::<Entity, With<Camera>>();
    let camera = { camera }.single(world).unwrap();
    let mut maps = 0;
    for i in 0..20 {
        let eye = Vec3::new(i as f32 * 0.3 - 3.0, 4.0, 10.0);
        *hall.at(camera) = Transform::from_translation(eye).looking_at(Vec3::NEG_Z * 10.0);
        maps += hall.check("the camera moves");
        let maps_now = hall.drawn.lock().unwrap().len();
        assert!(maps_now <= 3, "{maps_now}");
    }
    assert!(maps < 20, "{maps}");
}

/// Ground, plants and blocks say what they would draw into a map.
#[cfg(any(feature = "terrain", feature = "voxel"))]
mod land {
    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(StandardRenderPlugin::default());
        let world = app.world_mut();
        world.spawn((
            Transform::from_xyz(0.0, 9.0, 16.0).looking_at(Vec3::ZERO),
            Camera {
                ambient: [0.2; 3],
                ..Camera::default()
            },
        ));
        world.spawn((
            Transform::default().looking_at(Vec3::new(-0.6, -0.5, -0.35)),
            Light {
                kind: LightKind::Directional,
                ..Light::default()
            },
        ));
        world.spawn((
            Transform::from_xyz(-3.0, 4.0, 2.0),
            Light {
                kind: LightKind::Point,
                color: [1.0, 0.5, 0.2],
                intensity: 3.0,
                range: 12.0,
                ..Light::default()
            },
        ));
        app
    }

    /// What was kept looks like what is drawn anew.
    fn check(window: &mut Window, app: &mut App, what: &str) -> Vec<u8> {
        let kept = window.settled(app);
        let fresh = Window::new(app).settled(app);
        let off = differ(&kept, &fresh);
        assert!(off < 8, "{what}: {off} pixels are not what they should be");
        kept
    }

    #[cfg(feature = "terrain")]
    #[test]
    #[ignore = "needs a graphics device"]
    fn hills_and_plants_change_in_kept_maps() {
        use quasar_components::Foliage;
        use quasar_systems::foliage::TerrainPlants;
        use quasar_systems::terrain::{Brush, Stroke, Terrain, TerrainLand};
        let mut app = app();
        let bare = ["pine", "stone"].map(|n| (n.into(), 0.0));
        let foliage = Foliage {
            amounts: bare.into(),
            ..Foliage::default()
        };
        let land = (Terrain::default(), foliage, Transform::default());
        let land = app.world_mut().spawn(land).id();
        app.startup();
        let mut window = Window::new(&app);
        let flat = check(&mut window, &mut app, "flat");
        let mut ground = app.world_mut().get_mut::<TerrainLand>(land).unwrap();
        let brush = Brush {
            at: [3.0, 0.0],
            radius: 4.0,
            soft: 0.5,
        };
        ground.apply(&brush, &Stroke::Raise(3.0));
        let hill = check(&mut window, &mut app, "a hill");
        assert!(differ(&flat, &hill) > 500);
        let mut plants = app.world_mut().get_mut::<TerrainPlants>(land).unwrap();
        let pine = plants.kinds().find("pine").unwrap();
        let id = plants.add(pine, [-5.0, -1.0], 0.4, 1.0).unwrap();
        let tree = check(&mut window, &mut app, "a tree");
        assert!(differ(&tree, &hill) > 500);
        let mut plants = app.world_mut().get_mut::<TerrainPlants>(land).unwrap();
        assert!(plants.remove(id));
        let felled = check(&mut window, &mut app, "no tree");
        assert!(differ(&felled, &hill) < 8);
    }

    #[cfg(feature = "voxel")]
    #[test]
    #[ignore = "needs a graphics device"]
    fn blocks_change_in_kept_maps() {
        use quasar_math::IVec3;
        use quasar_systems::voxel::{VoxelWorld, Voxels};
        let dir = tempfile::tempdir().unwrap();
        let blocks = "[[block]]\nname = \"white\"\ncolor = \"#ffffff\"\n";
        std::fs::write(dir.path().join("blocks.toml"), blocks).unwrap();
        let mut app = app();
        app.insert_resource(AssetRoot::folder(dir.path()));
        let world = VoxelWorld {
            terrain: String::new(),
            distance: 2,
            ..VoxelWorld::new("blocks.toml")
        };
        let world = app.world_mut().spawn((world, Transform::default())).id();
        app.startup();
        app.run_ticks(1);
        let fill = |app: &mut App, a: [i32; 3], b: [i32; 3], name: &str| {
            let mut voxels = app.world_mut().get_mut::<Voxels>(world).unwrap();
            voxels.fill(IVec3::from(a), IVec3::from(b), name).unwrap();
        };
        fill(&mut app, [-12, -1, -12], [12, -1, 12], "white");
        let mut window = Window::new(&app);
        let flat = check(&mut window, &mut app, "flat");
        fill(&mut app, [0, 0, -2], [1, 4, -1], "white");
        let wall = check(&mut window, &mut app, "a wall");
        assert!(differ(&flat, &wall) > 500);
        app.world_mut()
            .get_mut::<Transform>(world)
            .unwrap()
            .translation
            .y = -1.5;
        check(&mut window, &mut app, "all of it lower");
    }
}
