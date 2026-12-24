//! Plays the game with the keys and the mouse.
use quasar::math::Vec3;
use quasar::prelude::*;
use std::path::Path;
use terra_nova::values::*;
use terra_nova::{MACHINE, Machine, Player, TerraNova, measure};

struct Game(App);

impl Game {
    fn new(saves: Option<&Path>) -> Self {
        let mut app = terra_nova::app(TerraNova {
            saves: saves.map(Path::to_owned),
        })
        .unwrap();
        app.init_resource::<VirtualInput>();
        app.startup();
        let mut game = Self(app);
        game.ticks(10);
        game
    }

    fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            VirtualInput::fill(self.0.world_mut());
            let tick = self.0.world().resource::<Clock>().step_duration();
            self.0.frame(tick);
        }
    }

    /// Commands, separated by `;`, one frame each.
    fn play(&mut self, commands: &str) {
        for command in commands.split(';') {
            let mut input = self.0.world_mut().resource_mut::<VirtualInput>();
            input.apply(&command.trim().parse().unwrap());
            self.ticks(1);
        }
    }

    fn one<C: Component + Clone>(&mut self) -> C {
        let world = self.0.world_mut();
        let mut all = world.query_filtered::<&C, Without<Machine>>();
        all.iter(world).next().unwrap().clone()
    }

    fn at(&mut self) -> Vec3 {
        let world = self.0.world_mut();
        let mut all = world.query_filtered::<&Transform, With<Player>>();
        all.single(world).unwrap().translation
    }

    fn life(&mut self) -> f64 {
        self.one::<WorldValues>().get("life")
    }

    /// Walks up to the nearest plant of a kind and takes it.
    fn take(&mut self, kind: &str) {
        let me = self.at();
        let world = self.0.world_mut();
        let mut lands = world.query::<(&TerrainLand, &TerrainPlants)>();
        let (land, plants) = lands.single(world).unwrap();
        let kind = plants.kinds().find(kind);
        let all = plants.near(land, me, 600.0, kind);
        let nearest = all
            .into_iter()
            .min_by(|a, b| a.at.distance(me).total_cmp(&b.at.distance(me)));
        let plant = nearest.expect("there is one");
        // Beside it, on the ground, looking at its foot.
        let beside = plant.at + Vec3::new(0.0, 0.0, 2.5);
        let ground = land.height(beside.x, beside.z).unwrap();
        let stand = Vec3::new(beside.x, ground + 0.95, beside.z);
        let look = plant.at + plant.turn * Vec3::Y * 0.3 * plant.size - (stand + Vec3::Y * 0.7);
        let mut players = world.query::<(&mut Transform, &mut Player)>();
        let (mut place, mut player) = players.single_mut(world).unwrap();
        place.translation = stand;
        player.turn = (-look.x).atan2(-look.z);
        player.up = (look.y / look.length()).asin();
        self.ticks(2);
        self.play("click left");
        self.ticks(1);
    }
}

#[test]
fn a_bare_planet_turns_green_and_is_saved() {
    let folder = tempfile::tempdir().unwrap();
    let mut game = Game::new(Some(folder.path()));
    let start = game.at();
    game.play("press w");
    game.ticks(60);
    game.play("release w");
    let walked = game.at().distance(start);
    assert!((3.0..6.5).contains(&walked), "{walked}");

    // Crystals for a machine, which goes down where one looks.
    for n in 1..=MACHINE {
        game.take("crystal");
        assert_eq!(game.one::<Player>().crystals, n);
    }
    game.play("tap e");
    game.ticks(2);
    assert_eq!(game.one::<Player>().crystals, 0);
    let before = game.life();
    game.ticks(600);
    let after = game.life();
    assert!((after - before - 10.0 / 300.0).abs() < 0.002, "{after}");

    // It would take a while.
    measure::set(&mut game.0, Some(1.0), None);
    game.ticks(5);
    let sky = game.one::<Sky>();
    assert!(sky.day.top[2] > sky.day.top[0]);
    game.take("tree");
    game.take("tree");
    assert_eq!(game.one::<Player>().wood, 2);
    game.play("tap f; tap r");
    assert_eq!(game.one::<Player>().wood, 0);

    let (life, hour) = (game.life(), game.one::<DayTime>().hour);
    quasar::systems::saves::save_now(game.0.world_mut()).unwrap();
    let count = |game: &mut Game| {
        let world = game.0.world_mut();
        let machines = world.query::<&Machine>().iter(world).count();
        let mut lands = world.query::<(&TerrainLand, &TerrainPlants)>();
        let (_, plants) = lands.single(world).unwrap();
        let changed: Vec<_> = plants.patches().map(|at| plants.to_json(at)).collect();
        (machines, changed)
    };
    let was = count(&mut game);
    assert!(was.0 == 1 && !was.1.is_empty());
    let mut again = Game::new(Some(folder.path()));
    assert_eq!(count(&mut again), was);
    assert!((again.life() - life).abs() < 0.01);
    assert!((again.one::<DayTime>().hour - hour).abs() < 0.1);
}

#[test]
fn the_rover_crosses_the_hills() {
    let mut game = Game::new(None);
    game.ticks(60);
    game.play("press g");
    game.ticks(5);
    game.play("release g");
    let mut all = game.0.world_mut().query::<(&Transform, &VehicleState)>();
    let world = game.0.world_mut();
    let (start, state) = all.single(world).map(|(t, s)| (*t, *s)).unwrap();
    assert_eq!(state.on_ground, 4);
    game.play("press w");
    let (mut fastest, mut far, mut stuck) = (0f32, 0f32, 0);
    let (mut last, mut driven) = (start.translation, 0.0);
    for i in 0..1800 {
        game.ticks(1);
        let (at, state) = all.single(game.0.world()).unwrap();
        // It never rolls over, whatever it runs into.
        assert!((at.rotation * Vec3::Y).y > 0.3, "{i}: {at:?}");
        fastest = fastest.max(state.speed);
        far = far.max(at.translation.distance(start.translation));
        driven += at.translation.distance(last);
        last = at.translation;
        // Against a rock one backs up, turning, and goes on past it.
        stuck = if state.speed.abs() < 0.5 {
            stuck + 1
        } else {
            0
        };
        if stuck == 40 {
            game.play("release w; press s; press a");
            game.ticks(70);
            game.play("release s; release a; press w");
            stuck = 0;
        }
    }
    // How far away it gets is up to which rocks it meets, and the smallest
    // rounding changes that.
    let well = fastest > 12.0 && driven > 200.0 && far > 50.0;
    assert!(well, "{fastest} {driven} {far}");
    game.play("release w; press Space");
    game.ticks(240);
    game.play("release Space; press g");
    game.ticks(30);
    let (car, _) = all.single(game.0.world()).unwrap();
    let car = car.translation;
    let me = game.at().distance(car);
    assert!((1.0..6.0).contains(&me), "{me}");
}

#[test]
fn one_swims_in_the_sea_and_rafts_float() {
    let mut game = Game::new(None);
    measure::set(&mut game.0, Some(1.0), None);
    let world = game.0.world_mut();
    // Out where it is deep.
    let mut lands = world.query::<&TerrainLand>();
    let land = lands.single(world).unwrap();
    let deep = (0..4000).map(|i| i as f32 * 3.0).find(|x| {
        let around = [-20.0, 0.0, 20.0].map(|z| land.height(x + z, z).unwrap());
        around.iter().all(|h| *h < -8.0)
    });
    let x = deep.expect("there is a sea");
    let mut players = world.query::<(&mut Transform, &mut Player)>();
    let (mut place, mut player) = players.single_mut(world).unwrap();
    place.translation = Vec3::new(x, 1.0, 0.0);
    player.wood = 2;
    game.ticks(2);
    game.play("tap r");
    game.ticks(600);
    let me = game.at().y;
    assert!((-1.5..1.0).contains(&me), "{me}");
    let world = game.0.world_mut();
    let mut rafts = world.query_filtered::<&Transform, (With<Body>, Without<Vehicle>)>();
    let raft = rafts.single(world).unwrap().translation.y;
    assert!((-0.6..0.6).contains(&raft), "{raft}");
}

#[test]
#[ignore = "needs a graphics card"]
fn it_is_brown_first_and_green_and_blue_later() {
    let color = |life: f32| {
        let mut game = Game::new(None);
        measure::set(&mut game.0, Some(life), Some(12.0));
        game.ticks(5);
        let rgba = quasar::render_standard::screenshot(&mut game.0, (320, 180)).unwrap();
        // The top and the bottom of the picture, right of the panel.
        [40..50, 165..178].map(|rows: std::ops::Range<usize>| {
            let mut sum = [0u64; 3];
            for row in rows {
                for pixel in rgba[(row * 320 + 200) * 4..(row * 320 + 320) * 4]
                    .as_chunks::<4>()
                    .0
                {
                    for (s, p) in sum.iter_mut().zip(pixel) {
                        *s += u64::from(*p);
                    }
                }
            }
            sum
        })
    };
    let [sky, ground] = color(0.0);
    assert!(
        sky[0] > sky[2] && ground[0] > ground[1] * 5 / 4,
        "{sky:?} {ground:?}"
    );
    let [sky, ground] = color(1.0);
    assert!(
        sky[2] > sky[0] * 5 / 4 && ground[1] > ground[0],
        "{sky:?} {ground:?}"
    );
}

#[test]
fn weather_takes_turns_without_a_jump() {
    use terra_nova::weather::Weather;
    let mut game = Game::new(None);
    let world = game.0.world_mut();
    let mut all = world.query::<&mut Weather>();
    let mut weather = all.single_mut(world).unwrap();
    // Those of the scene come with `life`, which stays as it is here.
    weather.random = vec!["storm".into(), "dust".into(), "clear".into()];
    (weather.lasts, weather.left, weather.change) = ([4.0, 5.0], 0.0, 2.0);
    let (mut kinds, mut flashes) = (std::collections::BTreeSet::new(), 0);
    let mut before = game.one::<Atmosphere>();
    for _ in 0..60 * 60 {
        game.ticks(1);
        let air = game.one::<Atmosphere>();
        for (a, b) in [(before.clouds, air.clouds), (before.rain, air.rain)] {
            assert!((a - b).abs() < 0.02, "{a} {b}");
        }
        flashes += u32::from(air.flash > before.flash);
        assert_eq!(game.0.world().resource::<Wind>().velocity, air.wind);
        kinds.insert(game.one::<Weather>().kind);
        before = air;
    }
    assert_eq!(kinds.len(), 3, "{kinds:?}");
    assert!(flashes > 0);
}
