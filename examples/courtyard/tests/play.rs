//! Walks around the yard, takes the stairs, and works the gate.
use courtyard::{Guard, Hero, Visitor};
use quasar::components::MovesBone;
use quasar::math::Vec3;
use quasar::prelude::*;
use quasar::systems::models::DrawnPoses;

struct Game(App);

impl Game {
    fn new(place: &str) -> Self {
        let mut app = courtyard::app().unwrap();
        app.init_resource::<VirtualInput>();
        app.startup();
        courtyard::go(&mut app, place).unwrap();
        let mut game = Self(app);
        game.ticks(5);
        game
    }

    fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            VirtualInput::fill(self.0.world_mut());
            let tick = self.0.world().resource::<Clock>().step_duration();
            self.0.frame(tick);
        }
    }

    fn play(&mut self, command: &str) {
        let mut input = self.0.world_mut().resource_mut::<VirtualInput>();
        input.apply(&command.parse().unwrap());
        self.ticks(1);
    }

    fn seconds(&mut self, seconds: f32) {
        let tick = self.0.world().resource::<Clock>().step_duration();
        self.ticks((seconds / tick.as_secs_f32()).round() as u32);
    }

    fn hero(&mut self) -> (Entity, Transform) {
        let world = self.0.world_mut();
        let mut heroes = world.query_filtered::<(Entity, &Transform), With<Hero>>();
        let (entity, at) = heroes.single(world).unwrap();
        (entity, *at)
    }

    /// Where a bone of the hero is drawn.
    fn bone(&mut self, name: &str) -> Vec3 {
        let (hero, at) = self.hero();
        let poses = self.0.world().resource::<DrawnPoses>();
        let pose = poses.get(hero).unwrap();
        let [x, y, z, _] = pose.model.node(&pose.matrices(), name).unwrap()[3];
        at.translation + at.rotation * Vec3::new(x, y, z)
    }

    fn named(&mut self, wanted: &str) -> Vec3 {
        let world = self.0.world_mut();
        let mut all = world.query::<(&Name, &GlobalTransform)>();
        let found = all.iter(world).find(|(name, _)| name.as_str() == wanted);
        found.unwrap().1.translation()
    }
}

/// Both the blend and motion matching, which M changes between.
#[test]
fn the_clips_carry_the_hero_as_fast_as_the_keys_ask() {
    for matching in [false, true] {
        let mut game = Game::new("guard");
        let world = game.0.world_mut();
        let mut cameras = world.query::<&mut ChaseCamera>();
        cameras.single_mut(world).unwrap().turn = Some(180.0);
        if matching {
            game.play("tap KeyM");
        }
        game.play("press KeyW");
        game.seconds(1.0);
        let mut speeds = Vec::new();
        for keys in ["release KeyW", "press KeyW", "press ShiftLeft"] {
            game.play(keys);
            game.seconds(0.9);
            let before = game.hero().1.translation;
            game.seconds(0.7);
            speeds.push((game.hero().1.translation - before) / 0.7);
        }
        // Away from the camera, which looks towards +Z.
        let close = |speed: Vec3, to: f32| speed.distance(Vec3::Z * to) < 0.15 * to.max(0.5);
        assert!(close(speeds[0], 0.0), "{matching}: {speeds:?}");
        assert!(close(speeds[1], 1.5), "{matching}: {speeds:?}");
        assert!(close(speeds[2], 4.5), "{matching}: {speeds:?}");
    }
}

/// How fast feet slide on the ground in a turn, and where the hero looks after
/// it.
fn turn(matching: bool) -> (f32, Vec3) {
    let mut game = Game::new("guard");
    let world = game.0.world_mut();
    let mut cameras = world.query::<&mut ChaseCamera>();
    cameras.single_mut(world).unwrap().turn = Some(180.0);
    if matching {
        game.play("tap KeyM");
    }
    game.play("press KeyW");
    game.seconds(2.0);
    game.play("release KeyW");
    game.play("press KeyD");
    let tick = game.0.world().resource::<Clock>().step_duration();
    let tick = tick.as_secs_f32();
    let mut slid = Vec::new();
    let mut before: Option<[Vec3; 2]> = None;
    for _ in 0..(1.5 / tick) as u32 {
        game.ticks(1);
        let feet = ["Foot.L", "Foot.R"].map(|bone| game.bone(bone));
        for (foot, before) in feet.iter().zip(before.unwrap_or(feet)) {
            if foot.y.max(before.y) < 0.105 {
                slid.push((*foot - before).with_y(0.0).length() / tick);
            }
        }
        before = Some(feet);
    }
    let mean = slid.iter().sum::<f32>() / slid.len() as f32;
    (mean, game.hero().1.rotation * Vec3::Z)
}

#[test]
fn feet_slide_less_with_motion_matching() {
    let (blended, one) = turn(false);
    let (matched, other) = turn(true);
    assert!(matched < blended * 0.8, "{matched} and {blended} m/s");
    // To the right of the camera.
    for ahead in [one, other] {
        assert!(ahead.distance(Vec3::NEG_X) < 0.15, "{ahead}");
    }
}

#[test]
fn feet_stand_on_the_steps_and_not_in_them() {
    let mut game = Game::new("stairs");
    game.seconds(1.0);
    // The steps are 0.35 deep and 0.15 high, and end where z is 0.4.
    let ground = |foot: Vec3| 0.15 * ((0.4 - foot.z) / 0.35).ceil().clamp(0.0, 5.0);
    let feet = ["Foot.L", "Foot.R"].map(|bone| game.bone(bone));
    for foot in feet {
        let above = foot.y - ground(foot);
        assert!((0.05..0.14).contains(&above), "{foot} is {above} above");
    }
}

#[test]
fn the_hand_stays_on_the_lever_that_opens_the_gate() {
    let mut game = Game::new("lever");
    assert!(game.named("stand").distance(game.hero().1.translation) > 0.3);
    game.play("tap KeyE");
    game.seconds(0.9);
    let mut held = 0;
    for _ in 0..90 {
        game.ticks(1);
        let world = game.0.world_mut();
        let mut bones = world.query::<(&Name, &MovesBone)>();
        let hand = bones.iter(world).find(|(name, _)| name.as_str() == "hand");
        if hand.unwrap().1.weight == 1.0 {
            held += 1;
            let apart = game.bone("Hand.R").distance(game.named("grip"));
            assert!(apart < 0.13, "{apart}");
        }
    }
    assert!(held > 10, "{held}");
    game.seconds(2.0);
    let world = game.0.world_mut();
    let mut gates = world.query_filtered::<(&Animation, &AnimationState), With<PropertyClips>>();
    let (gate, state) = gates.single(world).unwrap();
    assert!(gate.clip == "open" && state.finished());
    let mut lights = world.query::<(&Light, &Children)>();
    let green = |light: &Light| light.color[1] > light.color[0];
    assert!(lights.iter(world).any(|(light, _)| green(light)));
}

#[test]
fn the_guard_walks_their_round_and_waves() {
    let mut game = Game::new("lever");
    let guard = |game: &mut Game| {
        let world = game.0.world_mut();
        let mut guards = world.query::<(&Guard, &Transform, &AnimationLayers)>();
        let (guard, at, layers) = guards.single(world).unwrap();
        (
            guard.seen.len(),
            at.translation,
            layers.is_playing("r_collar"),
        )
    };
    let stand = |game: &mut Game, at: Vec3| {
        let world = game.0.world_mut();
        let mut heroes = world.query_filtered::<&mut Transform, With<Hero>>();
        heroes.single_mut(world).unwrap().translation = at;
    };
    stand(&mut game, Vec3::new(7.0, 0.0, 8.0));
    let before = guard(&mut game);
    game.seconds(11.0);
    let after = guard(&mut game);
    assert!(before.0 < after.0 && before.1.distance(after.1) > 2.0);
    assert!(!after.2);
    stand(&mut game, after.1 + Vec3::Z * 2.0);
    game.ticks(5);
    assert!(guard(&mut game).2);
}

/// They go up the stairs and step off the ledge. Whether the gate is open or not,
/// they get out and in again.
#[test]
fn the_guard_goes_out_through_the_gate_and_over_the_ledge() {
    for open in [false, true] {
        let mut game = Game::new("lever");
        if open {
            game.play("tap KeyE");
            game.seconds(4.0);
        }
        let world = game.0.world_mut();
        let mut heroes = world.query_filtered::<&mut Transform, With<Hero>>();
        heroes.single_mut(world).unwrap().translation = Vec3::new(7.0, 0.0, 8.0);
        let (mut farthest, mut highest) = (0.0_f32, 0.0_f32);
        let mut ledge = None;
        for _ in 0..200 {
            game.seconds(0.25);
            let world = game.0.world_mut();
            let mut guards = world.query_filtered::<&Transform, With<Guard>>();
            let at = guards.single(world).unwrap().translation;
            farthest = farthest.min(at.z);
            highest = highest.max(at.y);
            if highest > 0.7 && at.y < 0.3 {
                ledge.get_or_insert(at);
            }
        }
        assert!(farthest < -12.0, "{open}: {farthest}");
        let ledge = ledge.unwrap();
        assert!(ledge.x < 4.2 && ledge.z < -2.0, "{open}: {ledge}");
        assert!(highest > 0.7, "{open}: {highest}");
    }
}

/// Twelve go in and twelve go out, through the same gate at the same time.
#[test]
fn a_crowd_gets_through_the_gate_both_ways() {
    let mut game = Game::new("stairs");
    let world = game.0.world_mut();
    // Each run goes the same.
    world.resource_mut::<NavigationSettings>().fixed_delay = 2;
    // Out of sight, or the guard stops to greet them in the middle of it.
    let mut heroes = world.query_filtered::<&mut Transform, With<Hero>>();
    heroes.single_mut(world).unwrap().translation = Vec3::new(7.0, 0.0, 8.0);
    game.play("tap KeyC");
    let mut there = 0;
    for _ in 0..200 {
        game.seconds(0.5);
        let world = game.0.world_mut();
        let mut visitors = world.query_filtered::<(&Transform, &AgentState), With<Visitor>>();
        let states: Vec<_> = visitors.iter(world).collect();
        assert_eq!(states.len(), 24);
        for (i, (at, _)) in states.iter().enumerate() {
            assert!(at.translation.y.abs() < 0.8, "{}", at.translation);
            for (other, _) in &states[..i] {
                let apart = at.translation.distance(other.translation);
                assert!(apart > 0.55, "{apart}");
            }
        }
        let arrived = |(_, state): &&(_, &AgentState)| state.status == AgentStatus::Arrived;
        there = states.iter().filter(arrived).count();
        if there == 24 {
            break;
        }
    }
    assert_eq!(there, 24);
}

/// The figures are seen, and neither of their models has a problem.
#[test]
#[ignore = "needs a GPU"]
fn it_looks_like_a_yard_with_people() {
    let mut game = Game::new("guard");
    let size = (320, 180);
    let rgba = quasar::render_standard::screenshot(&mut game.0, size).unwrap();
    let pixels = rgba.as_chunks::<4>().0;
    let shirt = |p: &&[u8; 4]| p[0] > 90 && p[0] > p[1].saturating_mul(2) && p[1] > p[2];
    let seen = pixels.iter().filter(shirt).count();
    assert!(seen > 100, "{seen}");
}

#[test]
#[ignore = "needs a GPU"]
fn it_looks_the_same_from_cooked_files() {
    let folder = tempfile::tempdir().unwrap();
    let project = concat!(env!("CARGO_MANIFEST_DIR"));
    let mut settings = quasar_cook::CookSettings::load(project).unwrap();
    settings.output = folder.path().join("yard.qbundle");
    settings.cache = folder.path().join("cache");
    let report = quasar_cook::Cooker::new().cook(&settings, &Default::default());
    let report = report.unwrap();
    assert!(report.failed().next().is_none(), "{:?}", report.files);

    let draw = |cooked: bool| {
        let mut app = courtyard::app().unwrap();
        if cooked {
            let files = quasar::assets::AssetFiles::open(&settings.output).unwrap();
            app.world().resource::<AssetRoot>().set(files.source());
        }
        app.startup();
        // As if everything had been there from the start: it is read beside
        // the game, and people start to move once they are there.
        let rgba = quasar::render_standard::screenshot(&mut app, (480, 270));
        rgba.unwrap()
    };
    let (raw, cooked) = (draw(false), draw(true));
    let apart = raw.iter().zip(&cooked).map(|(a, b)| a.abs_diff(*b));
    let sum: u64 = apart.map(u64::from).sum();
    let mean = sum as f64 / raw.len() as f64;
    assert!(mean > 0.0, "it drew the same files");
    assert!(mean < 1.0, "{mean}");
}

#[test]
fn who_is_run_into_falls_and_gets_up() {
    let mut game = Game::new("guard");
    let world = game.0.world_mut();
    let mut cameras = world.query::<&mut ChaseCamera>();
    cameras.single_mut(world).unwrap().turn = Some(-60.0);
    game.play("press ShiftLeft");
    game.play("press KeyW");
    let limp = |game: &mut Game| {
        let world = game.0.world_mut();
        let mut guards = world.query_filtered::<(&Ragdoll, Has<Limbs>), With<Guard>>();
        let (ragdoll, has_limbs) = guards.single(world).unwrap();
        assert_eq!(ragdoll.limp, has_limbs);
        has_limbs
    };
    let falls = (0..30).any(|_| {
        game.ticks(1);
        limp(&mut game)
    });
    assert!(falls, "nobody was thrown over");
    game.play("release KeyW");
    game.seconds(2.0);
    assert!(limp(&mut game));
    game.seconds(3.0);
    assert!(!limp(&mut game));
}

#[test]
fn the_hero_falls_down_the_stairs() {
    let mut game = Game::new("stairs");
    game.play("press KeyX");
    game.seconds(3.0);
    let head = game.bone("Head");
    assert!(head.y < 0.8, "{head}");
    game.play("release KeyX");
    game.play("press KeyX");
    game.seconds(1.0);
    let (head, feet) = (game.bone("Head"), game.hero().1.translation);
    assert!(head.y > feet.y + 1.4, "{head} above {feet}");
}
