//! Builds with the mouse and the keys, and checks what comes off the belts.
use gearworks::factory::*;
use gearworks::measure::build;
use quasar::prelude::*;
use std::path::Path;

struct Game(App);

impl Game {
    fn new(saves: Option<&Path>) -> Self {
        let mut app = gearworks::app(saves).unwrap();
        app.init_resource::<VirtualInput>();
        app.startup();
        let mut game = Self(app);
        game.ticks(3);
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

    /// Clicks at a place on the ground.
    fn click(&mut self, x: f32, y: f32) {
        let dot = 720.0 / 26.0;
        let (x, y) = (640.0 + x * dot, 360.0 - y * dot);
        self.play(&format!("cursor {x} {y}"));
        self.play("click left");
        self.ticks(2);
    }

    fn tool(&mut self, key: u32) {
        self.play(&format!("tap Digit{key}"));
        self.ticks(1);
    }

    fn factory(&mut self) -> &Factory {
        let world = self.0.world_mut();
        world.query::<&Factory>().single(world).unwrap()
    }

    fn says(&mut self, label: &str) -> String {
        let world = self.0.world_mut();
        let mut all = world.query::<(&Name, &UiLabel)>();
        let found = all.iter(world).find(|(n, _)| n.as_str() == label);
        found.unwrap().1.text.clone()
    }
}

#[test]
fn a_second_generator_ends_the_shortage() {
    let mut game = Game::new(None);
    game.ticks(1800);
    let gears = game.factory().made_and_used("gear").0;
    assert!(gears > 5, "{gears}");
    let before = game.factory().len();
    let belts = game.factory().belts().count();
    // A drill on coal, a generator next to a pole, and a belt.
    game.tool(1);
    game.click(0.0, 0.0);
    assert_eq!(game.factory().len(), before, "there is nothing to dig for");
    game.click(14.0, -6.0);
    game.tool(4);
    game.click(9.0, -2.0);
    assert_eq!(game.factory().len(), before + 2);
    game.tool(8);
    game.click(14.0, -6.0);
    game.click(9.0, -2.0);
    game.ticks(400);
    let factory = game.factory();
    let pole = factory
        .iter()
        .find(|m| factory.kind(*m) == Some("pole"))
        .unwrap();
    let power = factory.power(pole).unwrap();
    assert_eq!((power.supply, power.speed), (120, 1.0));
    assert!(
        game.says("state").contains("Power 120 of"),
        "{}",
        game.says("state")
    );
    // And away again.
    game.tool(9);
    game.click(9.0, -2.0);
    game.click(14.0, -6.0);
    assert_eq!(game.factory().len(), before);
    assert_eq!(game.factory().belts().count(), belts);
}

#[test]
fn it_goes_on_where_it_was() {
    let folder = tempfile::tempdir().unwrap();
    let mut game = Game::new(Some(folder.path()));
    game.ticks(900);
    game.tool(5);
    game.click(-1.0, 8.0);
    quasar::systems::saves::save_now(game.0.world_mut()).unwrap();
    let was = game.factory().fingerprint();
    let mut again = Game::new(Some(folder.path()));
    let ticks = again.factory().now() - game.factory().now();
    game.ticks(ticks as u32);
    assert_eq!(again.factory().fingerprint(), game.factory().fingerprint());
    assert_ne!(again.factory().fingerprint(), was);
    let world = again.0.world_mut();
    let pictures = world.query::<(&Machine, &Sprite)>().iter(world).count();
    assert_eq!(pictures, again.factory().len());
}

#[test]
fn a_big_one_makes_the_same_unwatched() {
    let mut game = Game::new(None);
    let world = game.0.world_mut();
    let mut factory = world.query::<&mut Factory>().single_mut(world).unwrap();
    build(&mut factory, 3000).unwrap();
    let mut away = factory.clone();
    game.ticks(3000);
    away.run(3000, u64::MAX);
    assert_eq!(game.factory().fingerprint(), away.fingerprint());
    assert!(away.made_and_used("gear").0 > 1000);
}

#[test]
#[ignore = "needs a graphics card"]
fn it_draws() {
    let mut game = Game::new(None);
    game.ticks(600);
    let rgba = quasar::render_graph::standard::screenshot(&mut game.0, (320, 180)).unwrap();
    let colors: std::collections::HashSet<_> = rgba.as_chunks::<4>().0.iter().collect();
    assert!(colors.len() > 60, "{}", colors.len());
}
