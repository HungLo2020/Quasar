//! Engine Phase 5: the shooter's script fixture runs in the hosted VM,
//! spawning and moving pool entities with waits and notifies, and replays
//! exactly.

use nightwatch::script::TinyVm;
use nightwatch::server::{GEnt, GEntities, Kind, ServerLog, scripted_server_app};
use quasar_ecs::slots::SlotPool;
use quasar_script::ScriptHost;
use std::time::Duration;

const WAVE: &str = include_str!("../scripts/wave.nws");

struct Run {
    console: Vec<String>,
    hashes: Vec<u64>,
    entities: Vec<(u32, GEnt)>,
    threads: usize,
    steps: u64,
}

fn run(frames: u64) -> Run {
    let mut app = scripted_server_app(0x005c_4197, 0, WAVE).unwrap();
    for _ in 0..frames {
        app.frame(Duration::from_millis(nightwatch::server::FRAME_MS));
    }
    let world = app.world();
    let host = world.resource::<ScriptHost<TinyVm>>();
    assert_eq!(host.last_error(), None, "{:?}", host.console.lines());
    let pool = world.resource::<SlotPool<GEntities>>();
    Run {
        console: host.console.lines().to_vec(),
        hashes: world
            .resource::<ServerLog>()
            .snapshots
            .iter()
            .map(|s| s.hash)
            .collect(),
        entities: pool
            .iter()
            .map(|(slot, e)| (slot, *world.get::<GEnt>(e).unwrap()))
            .collect(),
        threads: host.vm.threads(),
        steps: host.stats().steps,
    }
}

#[test]
fn script_spawns_and_moves_entities_with_waits_and_notifies() {
    let r = run(40);
    println!("{:#?}", r.console);
    assert_eq!(r.steps, 40, "one script step per server frame");
    // Six walkers arrive 100 ms apart (each spawned 100 ms after the last,
    // then eight 50 ms steps), the counter sees each one, and the wave ends.
    let arrived: Vec<&String> = r
        .console
        .iter()
        .filter(|l| l.contains("] arrived"))
        .collect();
    assert_eq!(arrived.len(), 6, "{:?}", r.console);
    for i in 0..6u64 {
        let at = format!("[{}] walker {i} at ({i}, 0, 8)", 450 + 100 * i);
        assert!(r.console.contains(&at), "{at} missing: {:?}", r.console);
    }
    for (i, line) in arrived.iter().enumerate() {
        assert_eq!(**line, format!("[{}] arrived {i}", 450 + 100 * i as u64));
    }
    assert!(
        r.console.contains(&"[950] all arrived 6".to_string()),
        "{:?}",
        r.console
    );
    assert!(r.console.contains(&"[950] prize health 1000".to_string()));
    // Walkers were moved 8 steps along z; their patrols ended with the
    // wave (endon), so only main's work remains: no threads left.
    assert_eq!(r.threads, 0);
    let walkers: Vec<_> = r
        .entities
        .iter()
        .filter(|(_, g)| g.kind == Kind::Zombie)
        .collect();
    // The prize (dying zombies also drop pickups, by the server's rules).
    let prize: Vec<_> = r
        .entities
        .iter()
        .filter(|(_, g)| g.kind == Kind::Pickup && g.spawned_at == 950)
        .collect();
    assert_eq!(prize.len(), 1, "{:?}", r.entities);
    assert_eq!(prize[0].1.health, 5, "field written through reflection");
    // Arrived walkers had their health set to 7 by script: they bleed out
    // one point a frame, so by now every walker is gone.
    assert!(walkers.is_empty(), "{walkers:?}");
}

#[test]
fn scripted_levels_replay_exactly() {
    let a = run(60);
    let b = run(60);
    assert_eq!(a.console, b.console);
    assert_eq!(a.hashes, b.hashes);
    assert_eq!(a.entities, b.entities);
}

#[test]
fn script_errors_name_the_line() {
    let err = scripted_server_app(1, 0, "thread main\n  bogus 1\nend\n")
        .err()
        .unwrap();
    assert_eq!(err.0, "line 2: unknown statement 'bogus' in main");
    let err = scripted_server_app(1, 0, "thread other\nend\n")
        .err()
        .unwrap();
    assert_eq!(err.0, "no 'main' thread");
}
