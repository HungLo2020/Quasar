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

#[test]
fn places_stay_the_same_while_an_order_is_walked() {
    let mut world = World::new();
    world.init_resource::<EntityOrder<Ticking>>();
    let all: Vec<Entity> = (0..300)
        .map(|_| world.spawn(InOrder::<Ticking>::new()).id())
        .collect();
    let mut at = 0;
    run_in_order::<Ticking>(&mut world, |world, entity| {
        if at == 0 {
            // So many that the gaps would be closed otherwise.
            all[1..250].iter().for_each(|e| _ = world.despawn(*e));
        }
        let order = world.resource::<EntityOrder<Ticking>>();
        let place = order.position(entity).unwrap();
        assert_eq!((all[place], order.get(place)), (entity, Some(entity)));
        assert_eq!((order.get(100), order.position(all[100])), (None, None));
        at += 1;
    });
    assert_eq!(at, 51);
    let order = world.resource::<EntityOrder<Ticking>>();
    assert_eq!(order.position(all[250]), Some(1));
}

#[test]
fn a_block_of_ids_is_given_out_once() {
    let mut ids = NetworkIds::default();
    assert_eq!(ids.allocate(), NetworkId(1));
    assert_eq!(ids.reserve(8), 2..10);
    assert_eq!(ids.reserve(0), 10..10);
    assert_eq!(ids.allocate(), NetworkId(10));
}

#[test]
fn the_next_holder_of_an_id_takes_over() {
    let mut world = World::new();
    world.init_resource::<NetworkIds>();
    world.init_resource::<Uuids>();
    let both = (NetworkId(7), GameUuid(1 << 100));
    let holds = |world: &World| {
        let (ids, uuids) = (world.resource::<NetworkIds>(), world.resource::<Uuids>());
        let holder = ids.get(both.0);
        assert_eq!(uuids.get(both.1), holder);
        assert_eq!(uuids.duplicates().len(), ids.duplicates().len());
        (holder, ids.duplicates().len())
    };
    let [a, b, c, d] = [(); 4].map(|()| world.spawn(both).id());
    world.spawn((NetworkId(8), GameUuid(8)));
    assert_eq!(holds(&world), (Some(a), 3));
    // One that waits leaves.
    world.despawn(c);
    assert_eq!(holds(&world), (Some(a), 2));
    world.despawn(a);
    assert_eq!(holds(&world), (Some(b), 1));
    // Another ID is as good as leaving.
    world.entity_mut(b).insert((NetworkId(9), GameUuid(9)));
    assert_eq!(holds(&world), (Some(d), 0));
    assert_eq!(world.resource::<NetworkIds>().get(NetworkId(9)), Some(b));
    world.entity_mut(d).remove::<(NetworkId, GameUuid)>();
    assert_eq!(holds(&world), (None, 0));
    assert_eq!(world.resource::<NetworkIds>().len(), 2);
}

#[test]
fn replacing_a_marker_keeps_its_slot_but_removing_then_readding_waits_until_next_walk() {
    let mut world = World::new();
    world.init_resource::<EntityOrder<Ticking>>();
    let [a, b, c, d] =
        [0, 1, 2, 3].map(|i| world.spawn((Value(i), InOrder::<Ticking>::new())).id());
    let mut seen = Vec::new();
    let visited = run_in_order::<Ticking>(&mut world, |world, entity| {
        seen.push(entity);
        if entity == a {
            // Replacing a marker already present is not a new insertion.
            world.entity_mut(b).insert(InOrder::<Ticking>::new());
            // An entity removed before its turn and then added again is new to this order.
            world.entity_mut(c).remove::<InOrder<Ticking>>();
            world.entity_mut(c).insert(InOrder::<Ticking>::new());
        }
    });
    assert_eq!(visited, 3);
    assert_eq!(seen, [a, b, d]);
    assert_eq!(
        world.resource::<EntityOrder<Ticking>>().to_vec(),
        [a, b, d, c]
    );
    seen.clear();
    assert_eq!(run_in_order::<Ticking>(&mut world, |_, e| seen.push(e)), 4);
    assert_eq!(seen, [a, b, d, c]);
}

#[test]
fn ids_keep_the_next_waiter_on_replacement_and_do_not_recycle_high_water_marks() {
    let mut world = World::new();
    world.init_resource::<NetworkIds>();
    world.init_resource::<Uuids>();
    let low = (NetworkId(7), GameUuid(7));
    let high = (NetworkId(25), GameUuid(100));
    let a = world.spawn(low).id();
    let b = world.spawn(low).id();
    let c = world.spawn(low).id();
    let other = world.spawn(high).id();
    assert_eq!(
        world.resource::<NetworkIds>().duplicates(),
        &[(low.0, b), (low.0, c)]
    );
    assert_eq!(
        world.resource::<Uuids>().duplicates(),
        &[(low.1, b), (low.1, c)]
    );
    world.entity_mut(b).insert(high);
    assert_eq!(
        world.resource::<NetworkIds>().duplicates(),
        &[(low.0, c), (high.0, b)]
    );
    assert_eq!(
        world.resource::<Uuids>().duplicates(),
        &[(low.1, c), (high.1, b)]
    );
    world.despawn(a);
    world.despawn(other);
    assert_eq!(world.resource::<NetworkIds>().get(low.0), Some(c));
    assert_eq!(world.resource::<Uuids>().get(low.1), Some(c));
    assert_eq!(world.resource::<NetworkIds>().get(high.0), Some(b));
    assert_eq!(world.resource::<Uuids>().get(high.1), Some(b));
    world.despawn(b);
    world.despawn(c);
    assert!(world.resource::<NetworkIds>().is_empty());
    assert!(world.resource::<Uuids>().is_empty());
    assert!(world.resource::<NetworkIds>().duplicates().is_empty());
    assert!(world.resource::<Uuids>().duplicates().is_empty());
    assert_eq!(world.resource_mut::<NetworkIds>().allocate(), NetworkId(26));
    assert_eq!(world.resource_mut::<Uuids>().allocate(), GameUuid(101));
}

/// Everything goes, and a new order takes the place of the one being walked.
fn start_over(world: &mut World, old: &[Entity]) -> Vec<Entity> {
    for entity in old {
        world.despawn(*entity);
    }
    world.insert_resource(EntityOrder::<Ticking>::new());
    (10..13)
        .map(|i| world.spawn((Value(i), InOrder::<Ticking>::new())).id())
        .collect()
}

#[test]
fn a_walk_ends_when_another_order_takes_the_place_of_its_own() {
    let mut world = World::new();
    world.init_resource::<EntityOrder<Ticking>>();
    let old = [0, 1, 2].map(|i| world.spawn((Value(i), InOrder::<Ticking>::new())).id());
    let (mut seen, mut new) = (Vec::new(), Vec::new());
    let visited = run_in_order::<Ticking>(&mut world, |world, e| {
        seen.push(e);
        new = start_over(world, &old);
        // The new one can be walked meanwhile.
        assert_eq!(run_in_order::<Ticking>(world, |_, _| ()), 3);
    });
    assert_eq!((visited, &seen[..]), (1, &old[..1]));
    seen.clear();
    assert_eq!(run_in_order::<Ticking>(&mut world, |_, e| seen.push(e)), 3);
    assert_eq!(seen, new);

    // An order replaced by an inner walk ends the outer one too.
    let mut inner = 0;
    let visited = run_in_order::<Ticking>(&mut world, |world, _| {
        inner += run_in_order::<Ticking>(world, |world, _| {
            start_over(world, &new);
        });
    });
    assert_eq!((visited, inner), (1, 1));
}

#[test]
fn an_order_that_was_put_away_during_a_walk_still_closes_its_gaps() {
    let mut world = World::new();
    world.init_resource::<EntityOrder<Ticking>>();
    let all: Vec<_> = (0..200)
        .map(|i| world.spawn((Value(i), InOrder::<Ticking>::new())).id())
        .collect();
    let mut away = None;
    let visited = run_in_order::<Ticking>(&mut world, |world, _| {
        away = world.remove_resource::<EntityOrder<Ticking>>();
    });
    assert_eq!(visited, 1);
    world.insert_resource(away.unwrap());
    for entity in &all[..150] {
        world.despawn(*entity);
    }
    let order = world.resource::<EntityOrder<Ticking>>();
    assert!(order.position(all[199]).unwrap() < 150);
    assert_eq!(order.to_vec(), all[150..]);
}

#[test]
fn a_panicking_tick_does_not_leave_order_compaction_disabled() {
    let mut world = World::new();
    world.init_resource::<EntityOrder<Ticking>>();
    let all: Vec<_> = (0..200)
        .map(|i| world.spawn((Value(i), InOrder::<Ticking>::new())).id())
        .collect();

    // A caller that catches an entity tick failure must not leave the order in
    // a perpetual walking state. Test unwind recovery, not process aborts.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_in_order::<Ticking>(&mut world, |_, _| panic!("deliberate test tick failure"))
    }));
    assert!(result.is_err());

    for entity in &all[..150] {
        world.despawn(*entity);
    }
    let order = world.resource::<EntityOrder<Ticking>>();
    assert_eq!(order.to_vec(), all[150..]);
    assert!(
        order.position(all[199]).unwrap() < 150,
        "tombstones should compact after unwind"
    );
    let mut seen = Vec::new();
    assert_eq!(run_in_order::<Ticking>(&mut world, |_, e| seen.push(e)), 50);
    assert_eq!(seen, all[150..]);
}
