//! Walks through the house, works what is in it, and looks at the light.
use quasar::math::Vec3;
use quasar::prelude::*;
use sunroom::{Lamp, Shutter, Walker, Without};

struct Game(App);

impl Game {
    fn new() -> Self {
        let mut app = sunroom::app().unwrap();
        app.init_resource::<VirtualInput>();
        app.startup();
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

    fn walker(&mut self) -> Vec3 {
        let world = self.0.world_mut();
        let mut walkers = world.query_filtered::<&Transform, With<Walker>>();
        walkers.single(world).unwrap().translation
    }

    fn lamps_on(&mut self) -> usize {
        let world = self.0.world_mut();
        let mut lamps = world.query::<(&Lamp, &Light)>();
        let on = lamps.iter(world).filter(|(l, light)| {
            assert_eq!(l.off, light.intensity == 0.0);
            !l.off
        });
        on.count()
    }

    /// How bright the upper half of the picture is, from 0 to 1.
    fn brightness(&mut self) -> f32 {
        let size = (320, 180);
        let app = &mut self.0;
        let rgba = quasar::render_graph::standard::screenshot(app, size).unwrap();
        let seen = rgba[..320 * 90 * 4].as_chunks::<4>().0;
        let sum: f32 = seen
            .iter()
            .flat_map(|p| &p[..3])
            .map(|v| f32::from(*v))
            .sum();
        sum / (320.0 * 90.0 * 3.0 * 255.0)
    }
}

#[test]
fn one_walks_through_the_door_but_not_the_wall() {
    let mut game = Game::new();
    sunroom::go(&mut game.0, "floor").unwrap();
    // North, up to the wall.
    let world = game.0.world_mut();
    let mut walkers = world.query::<&mut Walker>();
    walkers.single_mut(world).unwrap().turn = 0.0;
    game.play("press KeyW");
    game.ticks(300);
    game.play("release KeyW");
    let at = game.walker();
    assert!(at.z < -3.0 && at.z > -4.0, "{at}");
    assert!((at.y - 1.0).abs() < 0.2, "{at}");
}

#[test]
fn lamps_and_the_shutter_work() {
    let mut game = Game::new();
    assert_eq!(game.lamps_on(), 2);
    game.play("tap KeyE");
    assert_eq!(game.lamps_on(), 1);
    sunroom::go(&mut game.0, "store").unwrap();
    game.ticks(2);
    game.play("tap KeyE");
    assert_eq!(game.lamps_on(), 0);
    game.play("tap KeyE");
    assert_eq!(game.lamps_on(), 1);

    game.play("tap KeyQ");
    game.ticks(200);
    let world = game.0.world_mut();
    let mut shutters = world.query::<(&Shutter, &Transform)>();
    let (shutter, at) = shutters.single(world).unwrap();
    assert!(shutter.shut && at.translation.x == 0.0);

    game.play("tap Digit1");
    game.play("tap Digit5");
    let world = game.0.world_mut();
    let mut bounced = world.query::<&BouncedLight>();
    assert_eq!(bounced.single(world).unwrap().strength, 0.0);
    assert_eq!(*world.resource::<EdgeSmoothing>(), EdgeSmoothing::Off);
    assert!(Without::parse("bounced,lamps").is_err());
}

/// With the shutter shut and the lamps off the room is dark, and what light
/// there is by day bounced.
#[test]
#[ignore = "needs a GPU"]
fn the_light_is_that_of_the_day_and_the_lamps() {
    let mut game = Game::new();
    sunroom::go(&mut game.0, "room").unwrap();
    game.ticks(3);
    let lit = game.brightness();
    game.play("tap KeyE");
    let day = game.brightness();
    game.play("tap Digit1");
    let flat = game.brightness();
    game.play("tap Digit1");
    // The lamp in the next room shines through the door.
    sunroom::go(&mut game.0, "store").unwrap();
    game.ticks(2);
    game.play("tap KeyE");
    sunroom::go(&mut game.0, "room").unwrap();
    game.play("tap KeyQ");
    game.ticks(200);
    let dark = game.brightness();
    assert!(lit > day + 0.03, "{lit} {day}");
    // Without it, light from the sky is everywhere, also in here.
    assert!(flat > day * 2.0, "{flat} {day}");
    assert!(dark < 0.03 && day > dark * 3.0, "{day} {dark}");
}
