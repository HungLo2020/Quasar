//! Particle effects in a running game.
use quasar_components::{AssetRoot, ComponentsPlugin, Transform};
use quasar_math::Vec3;
use quasar_runtime::prelude::*;
use quasar_systems::particles::*;
use std::time::Duration;

fn app() -> App {
    let mut app = App::new();
    app.add_plugins((ComponentsPlugin, ParticlePlugin));
    app
}

/// Frames as a window draws them.
fn frames(app: &mut App, n: u32, ms: u64) {
    for _ in 0..n {
        app.frame(Duration::from_millis(ms));
        app.world_mut().run_schedule(Extract);
    }
}

fn live(app: &App, e: Entity) -> Vec<Particle> {
    let state = app.world().get::<ParticleState>(e).unwrap();
    state
        .0
        .clouds()
        .iter()
        .flat_map(|p| p.live.clone())
        .collect()
}

fn still() -> ParticleEffect {
    ParticleEffect {
        rate: 0.0,
        burst: 10,
        life: [1.0; 2],
        speed: [0.0; 2],
        ..Default::default()
    }
}

#[test]
fn as_many_appear_as_asked_whatever_the_frame_rate() {
    for ms in [10, 50, 125] {
        let mut app = app();
        let effect = ParticleEffect {
            rate: 40.0,
            life: [2.0; 2],
            ..Default::default()
        };
        let e = app.world_mut().spawn(Particles::from(effect)).id();
        frames(&mut app, 1000 / ms as u32, ms);
        assert!(
            (39..=41).contains(&live(&app, e).len()),
            "{ms}: {}",
            live(&app, e).len()
        );
        frames(&mut app, 3000 / ms as u32, ms);
        assert!(
            (79..=81).contains(&live(&app, e).len()),
            "{ms}: {}",
            live(&app, e).len()
        );
    }
}

#[test]
fn a_moving_entity_leaves_an_even_trail() {
    let mut app = app();
    let effect = ParticleEffect {
        rate: 20.0,
        life: [5.0; 2],
        speed: [0.0; 2],
        ..Default::default()
    };
    let e = app.world_mut().spawn(Particles::from(effect.clone())).id();
    let with = app
        .world_mut()
        .spawn(Particles::from(ParticleEffect {
            follow: true,
            ..effect
        }))
        .id();
    app.insert_resource(quasar_components::SmoothMotion(false));
    frames(&mut app, 1, 50);
    for i in 1..=4 {
        for e in [e, with] {
            app.world_mut()
                .get_mut::<Transform>(e)
                .unwrap()
                .translation
                .x = i as f32 * 4.0;
        }
        frames(&mut app, 1, 200);
    }
    let mut x: Vec<f32> = live(&app, e).iter().map(|p| p.at.x).collect();
    x.sort_by(f32::total_cmp);
    // Four units in 0.2 seconds with 20 a second: one each unit.
    for pair in x.windows(2).filter(|p| p[0] > 0.1) {
        assert!((pair[1] - pair[0] - 1.0).abs() < 0.02, "{x:?}");
    }
    // Those that follow stay where the entity is.
    assert!(live(&app, with).iter().all(|p| p.at == Vec3::ZERO));
}

#[test]
fn a_burst_ends_and_takes_its_entity_with_it() {
    let mut app = app();
    let once = Particles {
        despawn: true,
        ..still().into()
    };
    let e = app.world_mut().spawn(once.clone()).id();
    let stays = app.world_mut().spawn(Particles::from(still())).id();
    frames(&mut app, 10, 50);
    assert_eq!(live(&app, e).len(), 10);
    frames(&mut app, 15, 50);
    assert!(app.world().get_entity(e).is_err());
    assert_eq!(live(&app, stays).len(), 0);
    // Turned off and on, it goes again.
    for playing in [false, true] {
        app.world_mut().get_mut::<Particles>(stays).unwrap().playing = playing;
        frames(&mut app, 2, 50);
    }
    assert_eq!(live(&app, stays).len(), 10);
    // A server draws nothing, and cleans up all the same.
    let e = app.world_mut().spawn(once).id();
    for _ in 0..25 {
        app.frame(Duration::from_millis(50));
    }
    assert!(app.world().get_entity(e).is_err());
}

#[test]
fn they_fall_and_fly_the_way_the_entity_is_turned() {
    let mut app = app();
    let effect = ParticleEffect {
        speed: [2.0; 2],
        spread: 0.0,
        ..still()
    };
    let turned = Transform::IDENTITY.with_rotation(quasar_math::Quat::from_rotation_z(
        -std::f32::consts::FRAC_PI_2,
    ));
    let flies = app
        .world_mut()
        .spawn((Particles::from(effect.clone()), turned))
        .id();
    let falls = app
        .world_mut()
        .spawn(Particles::from(ParticleEffect {
            speed: [0.0; 2],
            pull: [0.0, -10.0, 0.0],
            ..effect
        }))
        .id();
    frames(&mut app, 50, 10);
    let at = live(&app, flies)[0].at;
    assert!(at.abs_diff_eq(Vec3::X, 0.03), "{at}");
    let at = live(&app, falls)[0].at;
    assert!((at.y + 1.25).abs() < 0.05, "{at}");
}

#[test]
fn files_hold_one_effect_or_several_and_are_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fire.particles.json");
    std::fs::write(
        &file,
        r#"[{"burst": 3, "rate": 0}, {"burst": 4, "rate": 0}]"#,
    )
    .unwrap();
    let mut app = app();
    app.insert_resource(AssetRoot::folder(dir.path()));
    let e = app
        .world_mut()
        .spawn(Particles::new("fire.particles.json"))
        .id();
    let missing = app
        .world_mut()
        .spawn(Particles::new("smoke.particles.json"))
        .id();
    frames(&mut app, 2, 50);
    assert_eq!(live(&app, e).len(), 7);
    assert_eq!(live(&app, missing).len(), 0);
    let files = app.world().resource::<ParticleFiles>();
    let wrong: Vec<_> = files.problems().map(|(name, _)| name).collect();
    assert_eq!(wrong, ["smoke.particles.json"]);
    std::thread::sleep(Duration::from_millis(1100));
    std::fs::write(&file, r#"{"burst": 5, "rate": 0}"#).unwrap();
    frames(&mut app, 2, 50);
    assert_eq!(live(&app, e).len(), 5);
}

#[test]
fn an_editor_sees_effects_going_without_playing() {
    let mut app = app();
    let e = app.world_mut().spawn(Particles::default()).id();
    app.world_mut().run_schedule(Extract);
    // As if it had been going for a while: 20 a second for a second.
    assert!(live(&app, e).len() >= 15, "{}", live(&app, e).len());
}

#[test]
fn a_stopped_effect_ends_when_the_last_of_it_is_gone() {
    let mut app = app();
    let smoke = ParticleEffect {
        rate: 20.0,
        life: [1.0; 2],
        ..Default::default()
    };
    let effect = |effect: ParticleEffect, playing| Particles {
        effect,
        playing,
        despawn: true,
        ..Default::default()
    };
    let e = app.world_mut().spawn(effect(smoke, true)).id();
    // To be set off later.
    let waits = app.world_mut().spawn(effect(still(), false)).id();
    frames(&mut app, 60, 50);
    app.world_mut().get_mut::<Particles>(e).unwrap().playing = false;
    frames(&mut app, 10, 50);
    assert!(live(&app, e).len() > 5);
    frames(&mut app, 15, 50);
    assert!(app.world().get_entity(e).is_err());
    app.world_mut().get_mut::<Particles>(waits).unwrap().playing = true;
    frames(&mut app, 10, 50);
    assert_eq!(live(&app, waits).len(), 10);
    frames(&mut app, 15, 50);
    assert!(app.world().get_entity(waits).is_err());
}
