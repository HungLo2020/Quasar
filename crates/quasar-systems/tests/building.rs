//! Pieces that snap together, in 3D and 2D.
use quasar_components::render::{Mesh, Sprite};
use quasar_components::{AssetRoot, ComponentsPlugin, Transform};
use quasar_math::{Quat, Vec3};
use quasar_runtime::prelude::*;
use quasar_systems::building::*;
use quasar_systems::physics::*;
use std::time::Duration;

const KINDS: &str = r#"{
    "floor": {
        "scene": "floor.scene.json", "size": [4, 0.2, 4],
        "sockets": [
            {"at": [0, 0.2, 2], "turn": 0, "kind": "edge", "takes": ["foot"], "spin": 180},
            {"at": [2, 0.2, 0], "turn": 90, "kind": "edge", "takes": ["foot"], "spin": 180},
            {"at": [0, 0.2, -2], "turn": 180, "kind": "edge", "takes": ["foot"], "spin": 180},
            {"at": [-2, 0.2, 0], "turn": 270, "kind": "edge", "takes": ["foot"], "spin": 180},
            {"at": [0, 0, 2], "turn": 0, "kind": "side", "takes": ["side"]},
            {"at": [2, 0, 0], "turn": 90, "kind": "side", "takes": ["side"]},
            {"at": [0, 0, -2], "turn": 180, "kind": "side", "takes": ["side"]},
            {"at": [-2, 0, 0], "turn": 270, "kind": "side", "takes": ["side"]}
        ]
    },
    "wall": {
        "scene": "wall.scene.json", "size": [3.7, 3, 0.2], "needs_socket": true,
        "sockets": [
            {"kind": "foot"},
            {"at": [0, 3, 0], "turn": 0, "takes": ["side"]},
            {"at": [0, 3, 0], "turn": 180, "takes": ["side"]}
        ]
    },
    "chest": {"scene": "chest.scene.json", "size": [1, 1, 1], "slope": 20, "support": true},
    "lamp": {"scene": "chest.scene.json", "size": [0.5, 0.5, 0.5], "on": ["wall", "ceiling"]},
    "block": {"size": [1, 1, 1], "on": ["floor", "wall", "ceiling"]},
    "broken": {"scene": "missing.scene.json"}
}"#;

fn scene(size: [f32; 3]) -> String {
    let [w, h, d] = size;
    format!(
        r#"{{"format": 1, "name": "piece", "nodes": [
            {{"id": "body", "components": {{
                "Transform": {{"translation": [0, {}, 0], "scale": [{w}, {h}, {d}]}},
                "Mesh": {{"shape": "cube", "color": [0.5, 0.4, 0.3, 1]}},
                "Collider": {{}} }} }},
            {{"id": "knob", "parent": "body", "components": {{
                "Transform": {{"scale": [0.1, 0.1, 0.1]}}, "Mesh": {{}} }} }}
        ]}}"#,
        h / 2.0
    )
}

struct Game {
    app: App,
    _assets: tempfile::TempDir,
}

#[derive(Resource, Default)]
struct Log(Vec<String>);

fn log(mut log: ResMut<Log>, mut built: MessageReader<Built>, mut gone: MessageReader<Unbuilt>) {
    let undo = |undo| if undo { " (undo)" } else { "" };
    log.0
        .extend(gone.read().map(|m| format!("-{}{}", m.kind, undo(m.undo))));
    let built = built.read();
    log.0
        .extend(built.map(|m| format!("+{}{}", m.kind, undo(m.undo))));
}

fn game(physics: PhysicsPlugin) -> Game {
    let assets = tempfile::tempdir().unwrap();
    for (name, size) in [
        ("floor", [4.0, 0.2, 4.0]),
        ("wall", [4.0, 3.0, 0.2]),
        ("chest", [1.0, 1.0, 1.0]),
    ] {
        let file = assets.path().join(format!("{name}.scene.json"));
        std::fs::write(file, scene(size)).unwrap();
    }
    let mut app = App::new();
    app.insert_resource(AssetRoot(assets.path().to_owned()))
        .add_plugins((ComponentsPlugin::default(), physics, BuildPlugin))
        .insert_resource(PieceKinds::from_json(KINDS).unwrap())
        .init_resource::<Log>()
        .add_systems(FixedTick, log.after(BuildSystems::Act));
    app.startup();
    Game {
        app,
        _assets: assets,
    }
}

fn game_3d() -> Game {
    let mut game = game(PhysicsPlugin::three_d());
    let land = Collider::cuboid(100.0, 1.0, 100.0);
    let place = Transform::from_xyz(0.0, -0.5, 0.0);
    game.app.world_mut().spawn((land, place));
    game.ticks(2);
    game
}

impl Game {
    fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            self.app.frame(Duration::from_millis(50));
        }
    }

    fn build(&mut self) -> Mut<'_, BuildMode> {
        self.app.world_mut().resource_mut::<BuildMode>()
    }

    /// Holds a piece at a place on a floor.
    fn hold(&mut self, piece: &str, x: f32, y: f32, z: f32) -> Option<Ghost> {
        self.hold_on(piece, Vec3::new(x, y, z), Vec3::Y)
    }

    fn hold_on(&mut self, piece: &str, point: Vec3, normal: Vec3) -> Option<Ghost> {
        let mut build = self.build();
        build.piece = Some(piece.into());
        build.aim = Aim::At { point, normal };
        self.ticks(1);
        self.build().ghost.clone()
    }

    fn send(&mut self, action: BuildAction) {
        self.app.world_mut().write_message(action);
        self.ticks(2);
    }

    #[track_caller]
    fn place(&mut self, piece: &str, x: f32, y: f32, z: f32) -> Entity {
        let ghost = self.hold(piece, x, y, z).unwrap();
        assert_eq!(ghost.problem, None);
        let before = self.pieces();
        self.send(BuildAction::Place);
        let mut now = self.pieces();
        now.retain(|e| !before.contains(e));
        assert_eq!(now.len(), 1);
        now[0]
    }

    fn pieces(&mut self) -> Vec<Entity> {
        let world = self.app.world_mut();
        let mut q = world.query_filtered::<Entity, With<Piece>>();
        q.iter(world).collect()
    }

    fn at(&self, entity: Entity) -> Vec3 {
        let place = self.app.world().get::<Transform>(entity).unwrap();
        place.translation
    }

    fn log(&mut self) -> String {
        let log = std::mem::take(&mut self.app.world_mut().resource_mut::<Log>().0);
        log.join(" ")
    }
}

#[track_caller]
fn near(a: Vec3, b: impl Into<Vec3>) {
    let b = b.into();
    assert!(a.distance(b) < 1e-3, "{a} is not {b}");
}

#[test]
fn a_small_base_snaps_together() {
    let mut game = game_3d();
    let first = game.place("floor", 0.0, 0.0, 0.0);
    near(game.at(first), [0.0, 0.0, 0.0]);
    // The next one joins its edge, a bit off or not.
    let ghost = game.hold("floor", 3.4, 0.0, 0.6).unwrap();
    assert_eq!(ghost.joins, Some(first));
    near(ghost.at, [4.0, 0.0, 0.0]);
    let second = game.place("floor", 3.4, 0.0, 0.6);
    // Four walls around the first, by looking at places near its edges.
    for (x, z) in [(1.5, 0.2), (-1.5, 0.2), (0.2, 1.5), (0.1, -1.4)] {
        let wall = game.place("wall", x, 0.2, z);
        let at = game.at(wall);
        let edge = if x.abs() > z.abs() {
            Vec3::new(x.signum() * 2.0, 0.2, 0.0)
        } else {
            Vec3::new(0.0, 0.2, z.signum() * 2.0)
        };
        near(at, edge);
        let turn = game.app.world().get::<Transform>(wall).unwrap().rotation;
        let along = turn * Vec3::X;
        assert!(along.dot(edge - at * Vec3::Y).abs() < 1e-3, "{along}");
    }
    // No wall fits twice; the next free edge is on the second floor.
    let ghost = game.hold("wall", 1.5, 0.2, 0.2).unwrap();
    assert_eq!((ghost.joins, ghost.problem), (Some(second), None));
    // A roof on the walls.
    let roof = game.place("floor", 1.9, 3.2, 0.0);
    near(game.at(roof), [0.0, 3.2, 0.0]);
    assert_eq!(game.pieces().len(), 7);
}

#[test]
fn nothing_fits_inside_something_else() {
    let mut game = game_3d();
    let chest = game.place("chest", 0.0, 0.0, 0.0);
    let ghost = game.hold("chest", 0.6, 0.0, 0.0).unwrap();
    let Some(BuildProblem::Overlaps(what)) = ghost.problem else {
        panic!("{ghost:?}");
    };
    // The collider is a part of the piece.
    let parent = game.app.world().get::<ChildOf>(what).unwrap().parent();
    assert_eq!(parent, chest);
    game.send(BuildAction::Place);
    assert_eq!(game.pieces().len(), 1);
    // Side by side, and on top.
    game.place("chest", 1.0, 0.0, 0.0);
    game.place("chest", 0.5, 1.0, 0.0);
    // Two clicks in one tick build one.
    game.hold("chest", 0.0, 0.0, 5.0);
    game.app.world_mut().write_message(BuildAction::Place);
    game.send(BuildAction::Place);
    assert_eq!(game.pieces().len(), 4);
    // Nor inside someone.
    let someone = (Character::default(), Transform::from_xyz(9.0, 1.0, 0.0));
    let shape = Collider::capsule(0.4, 1.8);
    game.app.world_mut().spawn((someone, shape));
    game.ticks(2);
    let ghost = game.hold("chest", 9.0, 0.0, 0.3).unwrap();
    assert!(matches!(ghost.problem, Some(BuildProblem::Overlaps(_))));
}

#[test]
fn slopes_walls_and_what_holds_it_up() {
    let mut game = game_3d();
    let problem = |g: Option<Ghost>| g.unwrap().problem;
    let slope = |degrees: f32| Quat::from_rotation_z(degrees.to_radians()) * Vec3::Y;
    let point = Vec3::new(30.0, 0.0, 0.0);
    assert_eq!(problem(game.hold_on("chest", point, slope(15.0))), None);
    let steep = problem(game.hold_on("chest", point, slope(40.0)));
    assert_eq!(steep, Some(BuildProblem::TooSteep));
    let wrong = problem(game.hold_on("chest", point, Vec3::X));
    assert_eq!(wrong, Some(BuildProblem::WrongSurface));
    // In the air.
    let air = problem(game.hold("chest", 30.0, 5.0, 0.0));
    assert_eq!(air, Some(BuildProblem::NoSupport));
    let alone = problem(game.hold("wall", 30.0, 0.0, 0.0));
    assert_eq!(alone, Some(BuildProblem::NeedsSocket));
    // On a wall it faces away from it, and does not stand inside.
    let ghost = game.hold_on("lamp", Vec3::new(5.0, 2.0, 1.0), Vec3::X);
    let ghost = ghost.unwrap();
    assert_eq!(ghost.problem, None);
    near(ghost.at, [5.25, 2.0, 1.0]);
    near(ghost.turn * Vec3::Z, Vec3::X);
    let ghost = game.hold_on("lamp", Vec3::new(5.0, 4.0, 1.0), Vec3::NEG_Y);
    near(ghost.unwrap().at, [5.0, 3.5, 1.0]);
    let floor = problem(game.hold("lamp", 5.0, 0.0, 1.0));
    assert_eq!(floor, Some(BuildProblem::WrongSurface));
}

#[test]
fn a_grid_like_that_of_blocks() {
    let mut game = game_3d();
    let mut build = game.build();
    build.grid = Vec3::ONE;
    build.grid_offset = Vec3::new(0.5, 0.0, 0.5);
    // The cell in front of each face of the block at (3, 5, 7).
    for (point, normal, cell) in [
        ([3.2, 6.0, 7.9], Vec3::Y, [3, 6, 7]),
        ([3.2, 5.0, 7.9], Vec3::NEG_Y, [3, 4, 7]),
        ([4.0, 5.9, 7.1], Vec3::X, [4, 5, 7]),
        ([3.0, 5.1, 7.1], Vec3::NEG_X, [2, 5, 7]),
        ([3.3, 5.5, 8.0], Vec3::Z, [3, 5, 8]),
        ([3.3, 5.5, 7.0], Vec3::NEG_Z, [3, 5, 6]),
    ] {
        let ghost = game.hold_on("block", point.into(), normal).unwrap();
        let [x, y, z] = cell.map(|c| c as f32);
        near(ghost.at, [x + 0.5, y, z + 0.5]);
        assert_eq!(ghost.problem, None);
    }
    // The game puts its own block there.
    game.send(BuildAction::Place);
    assert_eq!((game.log().as_str(), game.pieces().len()), ("+block", 0));
    game.send(BuildAction::Undo);
    assert_eq!(game.log(), "-block (undo)");
}

#[test]
fn on_a_coarse_grid_it_still_stands_on_the_land() {
    let mut game = game_3d();
    let step = (
        Collider::cuboid(4.0, 1.0, 4.0),
        Transform::from_xyz(22.0, 0.5, 0.0),
    );
    game.app.world_mut().spawn(step);
    game.ticks(2);
    game.build().grid = Vec3::new(2.0, 0.0, 2.0);
    // The nearest place on the grid is up on the step.
    let ghost = game.hold("chest", 19.5, 0.0, 0.1).unwrap();
    near(ghost.at, [20.0, 1.0, 0.0]);
}

#[test]
fn remove_and_undo() {
    let mut game = game_3d();
    let chest = game.place("chest", 0.0, 0.0, 0.0);
    game.place("chest", 3.0, 0.0, 0.0);
    // Pointed at from above.
    game.build().aim = Aim::Ray {
        from: Vec3::new(0.0, 5.0, 0.0),
        way: Vec3::NEG_Y,
    };
    game.ticks(1);
    assert_eq!(game.build().target, Some(chest));
    game.send(BuildAction::Remove(chest));
    assert_eq!(game.log(), "+chest +chest -chest");
    let undo = game.build().undo.clone().unwrap();
    assert_eq!((undo.kind.as_str(), undo.builds), ("chest", true));
    assert_eq!(game.pieces().len(), 1);
    // Back, then the second away, then the first.
    game.send(BuildAction::Undo);
    let pieces = game.pieces();
    assert_eq!((game.log().as_str(), pieces.len()), ("+chest (undo)", 2));
    game.send(BuildAction::Undo);
    let pieces = game.pieces();
    assert_eq!(pieces.len(), 1);
    near(game.at(pieces[0]), [0.0, 0.0, 0.0]);
    game.send(BuildAction::Undo);
    game.send(BuildAction::Undo);
    assert_eq!(game.log(), "-chest (undo) -chest (undo)");
    // Something else took its place.
    let chest = game.place("chest", 0.0, 0.0, 0.0);
    game.send(BuildAction::Remove(chest));
    let body = (Collider::cuboid(1.0, 1.0, 1.0), Body::default());
    let place = Transform::from_xyz(0.0, 0.5, 0.0);
    game.app.world_mut().spawn((body, place));
    game.ticks(2);
    game.log();
    game.send(BuildAction::Undo);
    assert_eq!(game.pieces().len(), 0);
}

#[test]
fn the_game_has_a_say() {
    #[derive(Resource)]
    struct Wood(u32);
    fn enough(mut build: ResMut<BuildMode>, wood: Res<Wood>) {
        if wood.0 < 5 {
            build.refuse("Not enough wood");
        }
    }
    fn pay(mut built: MessageReader<Built>, mut wood: ResMut<Wood>) {
        wood.0 -= 5 * built.read().count() as u32;
    }
    let mut game = game_3d();
    game.app
        .insert_resource(Wood(8))
        .add_systems(
            FixedTick,
            enough.after(BuildSystems::Aim).before(BuildSystems::Act),
        )
        .add_systems(FixedTick, pay.after(BuildSystems::Act));
    game.place("chest", 0.0, 0.0, 0.0);
    let ghost = game.hold("chest", 3.0, 0.0, 0.0).unwrap();
    let why = ghost.problem.unwrap().to_string();
    assert_eq!(why, "Not enough wood");
    game.send(BuildAction::Place);
    assert_eq!(game.app.world().resource::<Wood>().0, 3);
}

#[test]
fn the_preview_shows_but_does_nothing() {
    let mut game = game_3d();
    game.hold("chest", 0.0, 0.0, 0.0);
    game.ticks(2);
    let colors = game.build().colors;
    let color = |game: &mut Game| {
        let world = game.app.world_mut();
        let mut q = world.query::<(&Mesh, Option<&Collider>)>();
        let shown: Vec<_> = q.iter(world).filter(|(_, c)| c.is_none()).collect();
        // The body and its knob.
        assert_eq!(shown.len(), 2);
        shown[0].0.color
    };
    assert_eq!(color(&mut game), colors[0]);
    let preview = |game: &mut Game| {
        let world = game.app.world_mut();
        let mut q = world.query::<(Entity, &Preview, &Transform)>();
        q.iter(world).next().map(|(e, _, t)| (e, t.translation))
    };
    let (first, _) = preview(&mut game).unwrap();
    let someone = (Collider::cuboid(1.0, 1.0, 1.0), Body::default());
    let place = Transform::from_xyz(3.0, 0.5, 0.0);
    game.app.world_mut().spawn((someone, place));
    game.ticks(1);
    game.hold("chest", 3.0, 0.0, 0.0);
    assert_eq!(color(&mut game), colors[1]);
    // The same one moves along.
    let (same, at) = preview(&mut game).unwrap();
    near(at, [3.0, 0.0, 0.0]);
    assert_eq!(first, same);
    game.build().piece = None;
    game.ticks(1);
    assert_eq!(preview(&mut game), None);
    // A piece whose scene is missing.
    game.hold("broken", 0.0, 0.0, 9.0);
    game.send(BuildAction::Place);
    assert_eq!(preview(&mut game), None);
    assert_eq!(game.pieces().len(), 0);
}

#[test]
fn a_piece_someone_looks_at_through_a_camera() {
    use quasar_components::render::Camera;
    let mut game = game_3d();
    let place = Transform::from_xyz(0.0, 2.0, 6.0);
    let look = place.with_rotation(Quat::from_rotation_x(-0.5));
    game.app.world_mut().spawn((Camera::default(), look));
    game.ticks(1);
    let mut build = game.build();
    build.piece = Some("chest".into());
    build.reach = 5.0;
    game.ticks(1);
    // Two metres high, 0.5 radians down.
    let ghost = game.build().ghost.clone().unwrap();
    near(ghost.at, [0.0, 0.0, 6.0 - 2.0 / 0.5_f32.tan()]);
    game.build().reach = 3.0;
    game.ticks(1);
    assert_eq!(game.build().ghost, None);
}

#[test]
fn a_flat_game_builds_on_a_grid() {
    let mut game = game(PhysicsPlugin::two_d());
    let mut kinds = game.app.world_mut().resource_mut::<PieceKinds>();
    let hut = r#"{ "hut": {"size": [2, 2, 1], "scene": "hut.scene.json"},
        "beam": {"size": [3, 1, 1], "sockets": [
            {"at": [1.5, 0, 0], "turn": 0, "kind": "end", "takes": ["end"]},
            {"at": [-1.5, 0, 0], "turn": 180, "kind": "end", "takes": ["end"]}]} }"#;
    *kinds = PieceKinds::from_json(hut).unwrap();
    let scene = r#"{"format": 1, "name": "hut", "nodes": [{"id": "hut", "components": {
        "Transform": {}, "Sprite": {"size": [2, 2]}, "Collider": {} }}]}"#;
    let root = game.app.world().resource::<AssetRoot>().0.clone();
    std::fs::write(root.join("hut.scene.json"), scene).unwrap();
    game.build().grid = Vec3::ONE;
    let hut = game.place("hut", 5.2, 2.8, 0.0);
    near(game.at(hut), [5.0, 3.0, 0.0]);
    assert_eq!(game.build().target, Some(hut));
    let ghost = game.hold("hut", 5.9, 3.0, 0.0).unwrap();
    assert!(matches!(ghost.problem, Some(BuildProblem::Overlaps(_))));
    assert_eq!(game.hold("hut", 7.1, 3.0, 0.0).unwrap().problem, None);
    // Turned by a quarter, a beam takes up another box.
    let fits = |g: Option<Ghost>| g.unwrap().problem.is_none();
    assert!(!fits(game.hold("beam", 7.0, 3.0, 0.0)));
    game.build().turn = 90.0;
    assert!(fits(game.hold("beam", 7.0, 3.0, 0.0)));
    let world = game.app.world_mut();
    let shown = world.query::<&Sprite>().iter(world).count();
    assert_eq!(shown, 2);
    // A beam that stands there already; the next goes on where it ends.
    let beam = Piece {
        kind: "beam".into(),
    };
    let up = Transform::from_xyz(20.0, 0.0, 0.0)
        .with_rotation(Quat::from_rotation_z(90_f32.to_radians()));
    game.app.world_mut().spawn((beam, up));
    game.ticks(1);
    let ghost = game.hold("beam", 20.3, 1.9, 0.0).unwrap();
    near(ghost.at, [20.0, 3.0, 0.0]);
}
