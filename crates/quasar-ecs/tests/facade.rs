//! The facade's derives and Bevy's API work through `quasar_ecs` alone.

use quasar_ecs::prelude::*;

#[derive(Component, Debug, PartialEq)]
struct Pos(f32);

#[derive(Component)]
#[component(storage = "SparseSet")]
struct Tag;

#[derive(Component, Default)]
struct Needed;

#[derive(Component)]
#[require(Needed)]
struct Wants;

#[derive(Resource, Default)]
struct Counter(u32);

#[derive(Message)]
struct Hit(u32);

#[derive(Event)]
struct Boom;

#[derive(ScheduleLabel, Clone, Debug, PartialEq, Eq, Hash)]
struct Tick;

#[derive(SystemSet, Clone, Debug, PartialEq, Eq, Hash)]
struct Movement;

fn step(mut q: Query<&mut Pos>, mut c: ResMut<Counter>) {
    for mut p in &mut q {
        p.0 += 1.0;
    }
    c.0 += 1;
}

#[test]
fn derives_and_schedules_work_through_the_facade() {
    let mut world = World::new();
    world.init_resource::<Counter>();
    let e = world.spawn((Pos(0.0), Tag, Wants)).id();
    assert!(
        world.get::<Needed>(e).is_some(),
        "required component inserted"
    );

    let mut schedule = Schedule::new(Tick);
    schedule.add_systems(step.in_set(Movement));
    schedule.run(&mut world);
    schedule.run(&mut world);
    assert_eq!(world.get::<Pos>(e), Some(&Pos(2.0)));
    assert_eq!(world.resource::<Counter>().0, 2);

    world.init_resource::<Messages<Hit>>();
    world.write_message(Hit(3));
    assert_eq!(world.resource::<Messages<Hit>>().len(), 1);
    let _ = Hit(0).0;

    world.add_observer(|_: On<Boom>, mut c: ResMut<Counter>| c.0 += 10);
    world.trigger(Boom);
    assert_eq!(world.resource::<Counter>().0, 12);
}
