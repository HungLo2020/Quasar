//! Changes that change nothing, and kinds of state that share a name.
use quasar_ecs::prelude::*;
use quasar_ecs::states::{self, Ask, StateKinds, ask};

mod one {
    #[derive(quasar_ecs::states::States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum Screen {
        Menu,
        Playing,
    }
}

mod two {
    #[derive(quasar_ecs::states::States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum Screen {
        Menu,
        Playing,
    }
}

#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Mood {
    Playing,
    Sad,
}

/// It has fields, so it can't list its states.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Level(u32);
impl States for Level {}

fn set<S: States>(world: &mut World, state: S) {
    world.resource_mut::<NextState<S>>().set(state);
}

/// Both plugins' screens, in `Playing`, added in either order.
fn two_screens() -> [World; 2] {
    [false, true].map(|swapped| {
        let mut world = World::new();
        world.init_resource::<Messages<StateChanged>>();
        if swapped {
            states::add(&mut world, two::Screen::Playing);
            states::add(&mut world, one::Screen::Playing);
        } else {
            states::add(&mut world, one::Screen::Playing);
            states::add(&mut world, two::Screen::Playing);
        }
        states::apply(&mut world);
        world.resource_mut::<Messages<StateChanged>>().clear();
        world
    })
}

#[test]
fn apply_tells_whether_the_state_changed() {
    let mut world = World::new();
    assert!(!states::apply(&mut world));
    states::add(&mut world, one::Screen::Playing);
    states::add(&mut world, Mood::Sad);
    assert!(states::apply(&mut world));
    assert!(!states::apply(&mut world));

    for _ in 0..3 {
        set(&mut world, one::Screen::Playing);
        set(&mut world, Mood::Sad);
    }
    assert!(!states::apply(&mut world), "it was in those already");
    assert!(!states::apply(&mut world), "nothing is left to do");

    set(&mut world, one::Screen::Playing);
    set(&mut world, one::Screen::Playing);
    set(&mut world, one::Screen::Menu);
    assert!(states::apply(&mut world), "the last one counts");
    let screen = world.resource::<State<one::Screen>>();
    assert_eq!(*screen.get(), one::Screen::Menu);

    set(&mut world, one::Screen::Menu);
    let mut next = world.resource_mut::<NextState<one::Screen>>();
    next.restart(one::Screen::Menu);
    assert!(states::apply(&mut world), "a new start is a change");
}

#[test]
fn entities_go_only_with_the_state_of_their_own_enum() {
    for mut world in two_screens() {
        let mine = world.spawn(OnlyIn::state(one::Screen::Playing)).id();
        let other = world.spawn(OnlyIn::state(two::Screen::Playing)).id();
        let written = world.spawn(OnlyIn("one::Screen::Playing".into())).id();
        let unclear = world.spawn(OnlyIn("Screen::Playing".into())).id();
        let bare = world.spawn(OnlyIn("Playing".into())).id();
        set(&mut world, one::Screen::Menu);
        states::apply(&mut world);
        assert!(world.get_entity(mine).is_err());
        assert!(world.get_entity(written).is_err());
        for kept in [other, unclear, bare] {
            assert!(world.get_entity(kept).is_ok());
        }
        set(&mut world, two::Screen::Menu);
        states::apply(&mut world);
        assert!(world.get_entity(other).is_err());
        assert!(world.get_entity(unclear).is_ok(), "it could be either");
    }
}

#[test]
fn short_names_do_where_only_one_state_has_them() {
    let mut world = World::new();
    states::add(&mut world, one::Screen::Menu);
    states::add(&mut world, Mood::Playing);
    states::add(&mut world, Level(1));
    states::apply(&mut world);
    let mut spawn = |name: &str| world.spawn(OnlyIn(name.into())).id();
    let gone = ["Menu", "Screen::Menu", "one::Screen::Menu"].map(&mut spawn);
    let kept = ["een::Menu", "two::Screen::Menu", "::Menu", "Mood::Menu"].map(&mut spawn);
    let levels = ["Level(1)", "Level::Level(1)"].map(&mut spawn);
    let next_level = spawn("Level(2)");
    set(&mut world, one::Screen::Playing);
    states::apply(&mut world);
    assert!(gone.iter().all(|e| world.get_entity(*e).is_err()));
    assert!(kept.iter().all(|e| world.get_entity(*e).is_ok()));
    set(&mut world, Level(2));
    states::apply(&mut world);
    assert!(levels.iter().all(|e| world.get_entity(*e).is_err()));
    assert!(world.get_entity(next_level).is_ok());
}

#[test]
fn tools_name_the_kind_they_mean() {
    for mut world in two_screens() {
        states::add(&mut world, Mood::Sad);
        states::apply(&mut world);
        world.resource_mut::<Messages<StateChanged>>().clear();
        let kinds = world.resource::<StateKinds>().clone();
        let names: Vec<_> = kinds.iter().map(|k| kinds.name_of(k).to_owned()).collect();
        let (first, second) = (concat!(module_path!(), "::one::Screen"), "two::Screen");
        assert!(names.iter().any(|n| n == first), "{names:?}");
        assert!(names.iter().any(|n| n == "Mood"), "{names:?}");

        for unclear in ["Menu", "Screen::Menu"] {
            let e = ask(&mut world, unclear, Ask::Set).unwrap_err();
            assert!(e.contains(first) && e.contains(second), "{e}");
        }
        assert!(!states::apply(&mut world), "nothing was asked for");

        ask(&mut world, "two::Screen::Menu", Ask::Set).unwrap();
        ask(&mut world, "Sad", Ask::Set).unwrap();
        assert!(states::apply(&mut world));
        let screen = world.resource::<State<one::Screen>>();
        assert_eq!(*screen.get(), one::Screen::Playing);
        let screen = world.resource::<State<two::Screen>>();
        assert_eq!(*screen.get(), two::Screen::Menu);
        let changed = world
            .resource_mut::<Messages<StateChanged>>()
            .drain()
            .last();
        assert!(changed.unwrap().kind.ends_with("::two::Screen"));
        // What a tool is shown can be asked for.
        ask(&mut world, &format!("{first}::Menu"), Ask::Set).unwrap();
        assert!(states::apply(&mut world));
    }
}

#[test]
fn a_batch_of_noops_preserves_the_queued_transition_across_the_round_limit() {
    let mut world = World::new();
    world.init_resource::<Messages<StateChanged>>();
    states::add(&mut world, one::Screen::Playing);
    assert!(states::apply(&mut world));
    world.resource_mut::<Messages<StateChanged>>().clear();

    // The current apply implementation is bounded to 16 rounds. Consuming only
    // no-ops must report no transition, without losing the real one behind them.
    for _ in 0..17 {
        set(&mut world, one::Screen::Playing);
    }
    set(&mut world, one::Screen::Menu);
    assert!(!states::apply(&mut world));
    assert_eq!(
        *world.resource::<State<one::Screen>>().get(),
        one::Screen::Playing
    );
    assert!(world.resource::<Messages<StateChanged>>().is_empty());

    assert!(states::apply(&mut world));
    assert_eq!(
        *world.resource::<State<one::Screen>>().get(),
        one::Screen::Menu
    );
    let changes: Vec<_> = world
        .resource_mut::<Messages<StateChanged>>()
        .drain()
        .collect();
    assert_eq!(
        changes,
        [StateChanged {
            kind: "Screen".into(),
            from: vec!["Playing".into()],
            to: vec!["Menu".into()],
        }]
    );
    assert!(!states::apply(&mut world));
    assert!(world.resource::<Messages<StateChanged>>().is_empty());
}
