use quasar_ecs::prelude::*;

struct Ticking;

#[derive(Component)]
struct Seq(u64);

#[derive(Component)]
struct Value(i64);

/// Tiny deterministic generator so the test needs no dependencies.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn insertion_order_survives_arbitrary_churn() {
    for seed in 0..20 {
        let mut rng = Lcg(seed);
        let mut world = World::new();
        world.init_resource::<EntityOrder<Ticking>>();
        let mut model: Vec<(Entity, u64)> = Vec::new();
        let mut seq = 0;
        for _ in 0..3000 {
            if model.is_empty() || !rng.next().is_multiple_of(3) {
                let e = world.spawn((Seq(seq), InOrder::<Ticking>::new())).id();
                model.push((e, seq));
                seq += 1;
            } else {
                let i = (rng.next() as usize) % model.len();
                let (e, _) = model.remove(i);
                if rng.next().is_multiple_of(2) {
                    world.despawn(e);
                } else {
                    world.entity_mut(e).remove::<InOrder<Ticking>>();
                }
            }
        }
        let order = world.resource::<EntityOrder<Ticking>>();
        let got: Vec<Entity> = order.iter().collect();
        let want: Vec<Entity> = model.iter().map(|(e, _)| *e).collect();
        assert_eq!(got, want, "seed {seed}");
        assert_eq!(order.len(), model.len());
        let seqs: Vec<u64> = got
            .iter()
            .map(|e| world.get::<Seq>(*e).unwrap().0)
            .collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]));
    }
}

#[test]
fn ordered_query_walk_with_iter_many_mut() {
    let mut world = World::new();
    world.init_resource::<EntityOrder<Ticking>>();
    let es: Vec<Entity> = (0..10)
        .map(|i| world.spawn((Value(i), InOrder::<Ticking>::new())).id())
        .collect();
    world.despawn(es[3]);
    let order = world.resource::<EntityOrder<Ticking>>().to_vec();
    let mut q = world.query::<&mut Value>();
    let mut seen = Vec::new();
    let mut it = q.iter_many_mut(&mut world, order.iter().copied());
    while let Some(Ok(v)) = it.fetch_next() {
        seen.push(v.0);
    }
    assert_eq!(seen, vec![0, 1, 2, 4, 5, 6, 7, 8, 9]);
}

#[test]
fn entity_major_walk_sees_earlier_changes_and_follows_tick_list_rules() {
    let mut world = World::new();
    world.init_resource::<EntityOrder<Ticking>>();
    let es: Vec<Entity> = (0..5)
        .map(|i| world.spawn((Value(i), InOrder::<Ticking>::new())).id())
        .collect();
    let mut log = Vec::new();
    let visited = run_in_order::<Ticking>(&mut world, |world, e| {
        let v = world.get::<Value>(e).unwrap().0;
        log.push(v);
        if v == 0 {
            // Entity 0 changes entity 1 before 1 ticks: 1 must see it.
            world.get_mut::<Value>(es[1]).unwrap().0 = 100;
            // Despawning an entity not yet reached skips it.
            world.despawn(es[3]);
            // Spawned during the walk: ticks next pass, not this one.
            world.spawn((Value(50), InOrder::<Ticking>::new()));
        }
    });
    assert_eq!(log, vec![0, 100, 2, 4]);
    assert_eq!(visited, 4);
    let mut next = Vec::new();
    run_in_order::<Ticking>(&mut world, |world, e| {
        next.push(world.get::<Value>(e).unwrap().0)
    });
    assert_eq!(next, vec![0, 100, 2, 4, 50]);
}

#[test]
fn compaction_keeps_order() {
    let mut world = World::new();
    world.init_resource::<EntityOrder<Ticking>>();
    let es: Vec<Entity> = (0..1000)
        .map(|i| world.spawn((Value(i), InOrder::<Ticking>::new())).id())
        .collect();
    for (i, e) in es.iter().enumerate() {
        if i % 3 != 0 {
            world.despawn(*e);
        }
    }
    let vals: Vec<i64> = world
        .resource::<EntityOrder<Ticking>>()
        .to_vec()
        .iter()
        .map(|e| world.get::<Value>(*e).unwrap().0)
        .collect();
    assert_eq!(vals, (0..1000).filter(|i| i % 3 == 0).collect::<Vec<_>>());
}

#[test]
fn network_ids_are_never_reused() {
    let mut world = World::new();
    world.init_resource::<NetworkIds>();
    let mut seen = std::collections::HashSet::new();
    let mut live = Vec::new();
    for i in 0..500 {
        let id = world.resource_mut::<NetworkIds>().allocate();
        assert!(seen.insert(id), "id reused");
        live.push(world.spawn(id).id());
        if i % 2 == 1 {
            let e = live.remove(0);
            world.despawn(e);
        }
    }
    assert_eq!(world.resource::<NetworkIds>().peek(), NetworkId(501));
    for e in &live {
        let id = *world.get::<NetworkId>(*e).unwrap();
        assert_eq!(world.resource::<NetworkIds>().get(id), Some(*e));
    }
    assert_eq!(world.resource::<NetworkIds>().len(), live.len());
}

#[test]
fn uuids_lookup_and_duplicates() {
    let mut world = World::new();
    world.init_resource::<Uuids>();
    let u = GameUuid(42);
    let a = world.spawn(u).id();
    let b = world.spawn(u).id();
    let uuids = world.resource::<Uuids>();
    assert_eq!(uuids.get(u), Some(a));
    assert_eq!(uuids.duplicates(), &[(u, b)]);
    world.despawn(b);
    assert_eq!(world.resource::<Uuids>().get(u), Some(a));
    world.despawn(a);
    assert!(!world.resource::<Uuids>().contains(u));
}

#[test]
fn an_order_cleared_in_the_middle_of_a_walk_ends_it() {
    let mut world = World::new();
    world.init_resource::<EntityOrder<Ticking>>();
    for _ in 0..3 {
        world.spawn(InOrder::<Ticking>::new());
    }
    let visited = run_in_order::<Ticking>(&mut world, |world, _| {
        world.resource_mut::<EntityOrder<Ticking>>().clear();
        world.spawn(InOrder::<Ticking>::new());
    });
    assert_eq!(visited, 1);
    assert_eq!(world.resource::<EntityOrder<Ticking>>().len(), 1);
    assert_eq!(run_in_order::<Ticking>(&mut world, |_, _| ()), 1);
}
