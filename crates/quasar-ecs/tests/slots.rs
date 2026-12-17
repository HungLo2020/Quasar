use quasar_ecs::prelude::*;

struct GEntity;

#[derive(Component)]
struct Name2(&'static str);

fn world(capacity: u32, policy: SlotPolicy) -> World {
    let mut w = World::new();
    w.insert_resource(SlotPool::<GEntity>::new(capacity, policy));
    w
}

#[test]
fn lowest_free_slot_and_slot_order() {
    let mut w = world(
        8,
        SlotPolicy {
            first_dynamic: 2,
            ..Default::default()
        },
    );
    let (a, sa) = spawn_in_slot::<GEntity>(&mut w, Name2("a")).unwrap();
    let (_b, sb) = spawn_in_slot::<GEntity>(&mut w, Name2("b")).unwrap();
    let c = spawn_at_slot::<GEntity>(&mut w, 0, Name2("client")).unwrap();
    assert_eq!((sa, sb), (2, 3));
    assert!(spawn_at_slot::<GEntity>(&mut w, 0, Name2("dup")).is_err());
    w.despawn(a);
    let (_d, sd) = spawn_in_slot::<GEntity>(&mut w, Name2("d")).unwrap();
    assert_eq!(sd, 2, "lowest free slot reused");
    let names: Vec<&str> = w
        .resource::<SlotPool<GEntity>>()
        .entities()
        .iter()
        .map(|e| w.get::<Name2>(*e).unwrap().0)
        .collect();
    assert_eq!(names, vec!["client", "d", "b"]);
    assert_eq!(w.get::<Slot<GEntity>>(c).unwrap().index(), 0);
    assert_eq!(w.resource::<SlotPool<GEntity>>().len(), 3);
}

#[test]
fn reuse_delay_prefers_old_slots_then_relaxes() {
    let policy = SlotPolicy {
        first_dynamic: 0,
        reuse_delay: 1000,
        delay_after: 2000,
    };
    let mut w = world(3, policy);
    let es: Vec<Entity> = (0..3)
        .map(|_| spawn_in_slot::<GEntity>(&mut w, ()).unwrap().0)
        .collect();
    // Early in the level the delay is relaxed.
    w.resource_mut::<SlotPool<GEntity>>().set_time(500);
    w.despawn(es[0]);
    assert_eq!(spawn_in_slot::<GEntity>(&mut w, ()).unwrap().1, 0);
    // Later, a slot freed 100 units ago is skipped while an older one exists.
    w.resource_mut::<SlotPool<GEntity>>().set_time(5000);
    w.despawn(es[1]);
    w.resource_mut::<SlotPool<GEntity>>().set_time(5900);
    w.despawn(es[2]);
    w.resource_mut::<SlotPool<GEntity>>().set_time(6000);
    assert_eq!(w.resource::<SlotPool<GEntity>>().next_free(), Some(1));
    spawn_in_slot::<GEntity>(&mut w, ()).unwrap();
    // Only the fresh slot is left: it is used anyway.
    assert_eq!(spawn_in_slot::<GEntity>(&mut w, ()).unwrap().1, 2);
    assert!(spawn_in_slot::<GEntity>(&mut w, ()).is_err());
}

#[test]
fn removing_slot_component_frees_it() {
    let mut w = world(2, SlotPolicy::default());
    let (a, _) = spawn_in_slot::<GEntity>(&mut w, ()).unwrap();
    w.entity_mut(a).remove::<Slot<GEntity>>();
    assert_eq!(w.resource::<SlotPool<GEntity>>().get(0), None);
    assert_eq!(w.resource::<SlotPool<GEntity>>().freed_at(0), Some(0));
}
