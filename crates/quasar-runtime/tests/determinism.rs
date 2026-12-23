use quasar_core::Rng;
use quasar_runtime::determinism::{Divergence, state_hash};
use quasar_runtime::prelude::*;
use quasar_sim::StateHasher;
use std::time::Duration;

struct Mobs;

#[derive(Component, Clone, Copy)]
struct Pos([f64; 2]);
impl StableHash for Pos {
    fn stable_hash(&self, h: &mut StateHasher) {
        self.0.stable_hash(h);
    }
}

#[derive(Component)]
struct Visual(f32);

#[derive(Resource, Default)]
struct Sabotage(bool);

fn build(seed: u64, sabotage: bool) -> App {
    let mut app = App::new();
    app.add_plugins(Determinism { seed })
        .init_resource::<EntityOrder<Mobs>>()
        .init_resource::<NetworkIds>()
        .insert_resource(Sabotage(sabotage))
        .hash_component::<Pos>()
        .hash_component::<EntityRng<Rng>>()
        .hash_resource::<RngStreams>()
        .add_systems(
            Startup,
            |mut c: Commands, mut ids: ResMut<NetworkIds>, streams: Res<RngStreams>| {
                for _ in 0..200 {
                    let id = ids.allocate();
                    let rng = Rng::seed_from_u64(entity_seed(streams.seed(), u64::from(id.0)));
                    c.spawn((
                        id,
                        Pos([0.0, 0.0]),
                        EntityRng(rng),
                        Visual(0.0),
                        InOrder::<Mobs>::new(),
                    ));
                }
            },
        )
        // Entity-major parity tick.
        .add_systems(FixedTick, |world: &mut World| {
            let tick = world.resource::<Clock>().tick();
            let sabotage = world.resource::<Sabotage>().0;
            run_in_order::<Mobs>(world, |world, e| {
                let mut em = world.entity_mut(e);
                let (dx, dy, die) = {
                    let mut rng = em.get_mut::<EntityRng<Rng>>().unwrap();
                    (
                        rng.0.range_f64(-1.0..1.0),
                        rng.0.range_f64(-1.0..1.0),
                        rng.0.chance(0.01),
                    )
                };
                let mut p = em.get_mut::<Pos>().unwrap();
                p.0[0] += dx;
                p.0[1] += dy;
                if sabotage && tick == 37 {
                    p.0[0] += 1e-9;
                }
                if die {
                    em.despawn();
                }
            });
        })
        // A spawner using a per-system stream, still in the ordered tick.
        .add_systems(
            FixedTick,
            |mut c: Commands, mut streams: ResMut<RngStreams>, mut ids: ResMut<NetworkIds>| {
                let rng = streams.get("spawner");
                if rng.chance(0.5) {
                    let id = ids.allocate();
                    let seed = rng.next_u64();
                    c.spawn((
                        id,
                        Pos([0.0, 0.0]),
                        EntityRng(Rng::seed_from_u64(seed)),
                        Visual(0.0),
                        InOrder::<Mobs>::new(),
                    ));
                }
            },
        )
        // Parallel presentation work that must not affect the simulation.
        .add_systems(
            Frame,
            (
                |mut q: Query<(&Pos, &mut Visual)>| {
                    q.par_iter_mut()
                        .for_each(|(p, mut v)| v.0 = (p.0[0] as f32).sin())
                },
                |q: Query<&Visual>| {
                    let _ = q.iter().map(|v| v.0).sum::<f32>();
                },
            ),
        );
    app
}

fn run(seed: u64, sabotage: bool) -> (TickJournal, quasar_sim::StateHash) {
    let mut app = build(seed, sabotage);
    for _ in 0..120 {
        app.frame(Duration::from_millis(25)); // 60 ticks
    }
    let journal = app.world().resource::<TickJournal>().clone();
    let hash = state_hash(app.world_mut());
    (journal, hash)
}

/// Child mode: print the final hash with the worker pool at a given size.
#[test]
fn child_print_hash() {
    let Ok(threads) = std::env::var("QUASAR_DET_THREADS") else {
        return;
    };
    quasar_runtime::init_worker_pool(threads.parse().unwrap());
    let (journal, hash) = run(7, false);
    println!("HASH {} {}", hash, journal.last().unwrap().total);
}

#[test]
fn replays_are_bit_identical_across_runs_and_thread_counts() {
    let (a, ha) = run(7, false);
    let (b, hb) = run(7, false);
    assert_eq!(a.records().len(), 60);
    assert_eq!(a.first_divergence(&b), None);
    assert_eq!(ha, hb);
    let mut outputs = Vec::new();
    for threads in [1, 2, 4] {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "child_print_hash",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("QUASAR_DET_THREADS", threads.to_string())
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let at = text
            .find("HASH ")
            .unwrap_or_else(|| panic!("no hash: {text}"));
        outputs.push(text[at..].lines().next().unwrap().to_string());
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(outputs[1], outputs[2]);
    assert_eq!(
        outputs[0],
        format!("HASH {} {}", ha, a.last().unwrap().total)
    );
}

#[test]
fn different_seeds_differ() {
    let (a, _) = run(7, false);
    let (b, _) = run(8, false);
    assert!(a.first_divergence(&b).is_some());
}

#[test]
fn divergence_names_first_tick_and_part() {
    let (good, _) = run(7, false);
    let (bad, _) = run(7, true);
    let d: Divergence = good.first_divergence(&bad).expect("diverges");
    assert_eq!(d.tick, 37);
    assert!(d.parts.iter().any(|p| p.contains("Pos")), "{d}");
    assert!(!d.parts.iter().any(|p| p.contains("RngStreams")), "{d}");
}

#[test]
fn the_hash_of_now_is_the_one_in_the_journal() {
    let (journal, hash) = run(7, false);
    assert_eq!(journal.last().unwrap().total, hash);
}

#[test]
fn a_journal_keeps_its_last_ticks() {
    let hash = quasar_sim::StateHash::new(0);
    let mut journal = TickJournal::with_limit(3);
    for tick in 1..=20 {
        let parts = Vec::new();
        journal.push(quasar_runtime::determinism::TickHash {
            tick,
            total: hash,
            parts,
        });
        let kept: Vec<u64> = journal.records().iter().map(|r| r.tick).collect();
        let expected: Vec<u64> = (tick.saturating_sub(2).max(1)..=tick).collect();
        assert_eq!(kept, expected);
    }
}

#[derive(Component)]
struct Asleep;

#[test]
fn what_rests_is_hashed_too() {
    let hash = |x| {
        let mut app = App::new();
        app.add_plugins(Determinism { seed: 1 })
            .hash_component::<Pos>();
        app.world_mut().register_disabling_component::<Asleep>();
        app.world_mut().spawn((Pos([x, 0.0]), Asleep));
        app.world_mut().spawn(Pos([1.0, 1.0]));
        state_hash(app.world_mut())
    };
    assert_eq!(hash(1.0), hash(1.0));
    assert_ne!(hash(1.0), hash(2.0));
}
