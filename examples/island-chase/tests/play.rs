//! Plays the game from its scene file.
use island_chase::{Beacon, Player, Quest, Warden};
use quasar::math::Vec3;
use quasar::prelude::*;
use quasar::test::{InputScript, ScriptedInputPlugin};

fn started() -> App {
    let mut app = island_chase::app().unwrap();
    app.startup();
    app
}

fn step(app: &mut App) {
    let tick = app.world().resource::<Clock>().step_duration();
    app.frame(tick);
}

fn only<T: Component>(app: &mut App) -> Entity {
    let world = app.world_mut();
    let mut q = world.query_filtered::<Entity, With<T>>();
    q.single(world).unwrap()
}

fn at(app: &App, entity: Entity) -> Vec3 {
    app.world().get::<Transform>(entity).unwrap().translation
}

/// An `Agent` on the player finds its way around the lake and the ruins.
#[test]
fn the_quest_can_be_won() {
    let mut app = started();
    let player = only::<Player>(&mut app);
    let warden = only::<Warden>(&mut app);
    // Too short-sighted to be in the way.
    app.world_mut().get_mut::<Warden>(warden).unwrap().sees = 0.0;
    let mut agent = Agent {
        speed: 12.0,
        stop_distance: 0.2,
        ..Default::default()
    };
    let goals = {
        let world = app.world_mut();
        let mut q = world.query_filtered::<&Transform, With<Beacon>>();
        let mut goals: Vec<Vec3> = q.iter(world).map(|t| t.translation).collect();
        goals.sort_by(|a, b| b.y.total_cmp(&a.y));
        goals.push(Vec3::new(116.5, -82.5, 0.0));
        goals
    };
    assert_eq!(goals.len(), 4);
    for goal in goals {
        agent.go_to(goal);
        app.world_mut().entity_mut(player).insert(agent.clone());
        let mut ticks = 0;
        while at(&app, player).distance(goal) > 0.6 {
            step(&mut app);
            ticks += 1;
            assert!(
                ticks < 3000,
                "stuck at {} on the way to {goal}",
                at(&app, player)
            );
        }
        step(&mut app);
    }
    let quest = *app.world().resource::<Quest>();
    let won = Quest {
        found: 3,
        caught: 0,
        won: true,
    };
    assert_eq!(quest, won);
}

#[test]
fn keys_walk_and_water_stops() {
    let mut app = island_chase::app().unwrap();
    let script = InputScript::parse("1 press KeyA").unwrap();
    app.add_plugins(ScriptedInputPlugin(script));
    app.startup();
    let player = only::<Player>(&mut app);
    for _ in 0..60 {
        step(&mut app);
    }
    let x = at(&app, player).x;
    assert!((x - 8.5).abs() < 0.3, "{x}");
    let animation = app.world().get::<Animation>(player).unwrap();
    assert_eq!(animation.clip, "walk");
    // Every step leaves a little dust (and the fire burns).
    let world = app.world_mut();
    let mut effects = world.query::<&Particles>();
    let dust = effects
        .iter(world)
        .filter(|p| p.file.contains("dust"))
        .count();
    assert!((1..=4).contains(&dust), "{dust}");
    for _ in 0..180 {
        step(&mut app);
    }
    // The sea begins at 3.
    let x = at(&app, player).x;
    assert!((x - 3.35).abs() < 0.1, "{x}");
    assert!(app.world().get::<Sprite>(player).unwrap().flip_x);
}

/// Out of the ruins through their only door, and up to the player.
#[test]
fn the_warden_comes_around_walls() {
    let mut app = started();
    let player = only::<Player>(&mut app);
    let warden = only::<Warden>(&mut app);
    // Right behind the wall.
    let mut place = app.world_mut().get_mut::<Transform>(player).unwrap();
    place.translation = Vec3::new(41.0, -17.5, 0.0);
    let den = at(&app, warden);
    let mut lowest = den.y;
    for _ in 0..1200 {
        step(&mut app);
        lowest = lowest.min(at(&app, warden).y);
        if app.world().resource::<Quest>().caught > 0 {
            break;
        }
    }
    assert_eq!(app.world().resource::<Quest>().caught, 1);
    assert!(lowest < -21.5, "it went through the wall: {lowest}");
    assert_eq!(at(&app, player), Vec3::new(14.5, -16.5, 0.0));
}

#[test]
#[ignore = "needs a GPU"]
fn it_is_drawn() {
    let mut app = started();
    for _ in 0..60 {
        step(&mut app);
    }
    let (w, h) = (320, 180);
    let rgba = quasar::render_graph::standard::screenshot(&mut app, (w, h)).unwrap();
    let pixels = || rgba.as_chunks::<4>().0.iter();
    // Grass all around, and a fire.
    let green = pixels().filter(|p| p[1] > p[0] && p[1] > p[2]).count();
    assert!(green > (w * h / 2) as usize, "{green}");
    let fire = pixels().filter(|p| p[0] > 200 && p[0] - 60 > p[2]).count();
    assert!(fire > 20, "{fire}");
}
