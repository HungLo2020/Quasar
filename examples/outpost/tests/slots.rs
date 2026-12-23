//! The rules for dragging stacks, with the mouse, keyboard and gamepad.
use outpost::items::*;
use outpost::slots::*;
use quasar::prelude::*;
use std::time::Duration;

struct Game {
    app: App,
    bag: Entity,
    chest: Entity,
    /// The slots shown of them.
    bag_slots: Entity,
    chest_slots: Entity,
    bar_slots: Entity,
}

#[derive(Resource, Default)]
struct Dropped(Vec<ItemStack>);

fn stack(item: &str, count: u32) -> ItemStack {
    ItemStack::new(item, count)
}

/// A menu with a chest of 4 over a backpack of 6, whose last two slots are
/// the hotbar.
fn game(menu: bool) -> Game {
    let kinds = r#"{ "wood": {"stack": 20}, "axe": {"stack": 1} }"#;
    let mut app = App::new();
    app.add_plugins(UiPlugin)
        .init_resource::<VirtualInput>()
        .init_resource::<Dropped>()
        .init_resource::<Hand>()
        .add_message::<Thrown>()
        .insert_resource(ItemKinds::from_json(kinds).unwrap())
        .add_systems(InputSchedule, carry.after(UiSystems))
        .add_systems(Frame, (add_slots, show, drop_them).chain());
    fn drop_them(mut thrown: MessageReader<Thrown>, mut dropped: ResMut<Dropped>) {
        dropped.0.extend(thrown.read().map(|t| t.0.clone()));
    }
    let world = app.world_mut();
    let bag = Inventory::new(6).with([stack("wood", 15), stack("axe", 1), stack("ore", 7)]);
    let bag = world.spawn((Name::new("bag"), bag)).id();
    let chest = Inventory::new(4).with([stack("wood", 12)]);
    let chest = world.spawn(chest).id();
    let panel = UiPanel {
        menu,
        ..UiPanel::default()
    };
    let menu = world.spawn((panel, UiPlace::at(UiAnchor::Center))).id();
    let mut add = |slots: Slots| {
        let grid = UiPanel {
            columns: 4,
            gap: 6.0,
            ..UiPanel::invisible(UiLayout::Grid)
        };
        world.spawn((slots, grid, ChildOf(menu))).id()
    };
    let chest_slots = add(Slots {
        entity: Some(chest),
        ..Slots::default()
    });
    let mut of_bag = |first, count| {
        add(Slots {
            of: "bag".into(),
            first,
            count,
            ..Slots::default()
        })
    };
    let (bag_slots, bar_slots) = (of_bag(0, 4), of_bag(4, 0));
    app.startup();
    let mut game = Game {
        app,
        bag,
        chest,
        bag_slots,
        chest_slots,
        bar_slots,
    };
    game.play("cursor 1 1");
    game
}

impl Game {
    fn frame(&mut self) {
        VirtualInput::fill(self.app.world_mut());
        self.app.frame(Duration::from_millis(16));
    }

    /// Commands, separated by `;`, one frame each.
    fn play(&mut self, commands: &str) {
        for command in commands.split(';') {
            let mut input = self.app.world_mut().resource_mut::<VirtualInput>();
            input.apply(&command.trim().parse().unwrap());
            self.frame();
        }
        self.frame();
    }

    fn go(&mut self, slots: Entity, index: u32) {
        let world = self.app.world();
        let slot = world.get::<Children>(slots).unwrap()[index as usize];
        let middle = world.resource::<UiScreen>().rect(slot).unwrap().center();
        self.play(&format!("cursor {} {}", middle.x, middle.y));
    }

    fn drag(&mut self, button: &str, from: (Entity, u32), to: (Entity, u32)) {
        self.go(from.0, from.1);
        self.play(&format!("mousedown {button}"));
        self.go(to.0, to.1);
        self.play(&format!("mouseup {button}"));
    }

    fn held(&self) -> u32 {
        let hand = self.app.world().resource::<Hand>().0;
        let dragged = self.app.world().resource::<UiScreen>().dragged();
        assert_eq!(hand.is_some(), dragged.is_some());
        hand.map_or(0, |(_, count)| count)
    }

    /// What is in the slots of an entity: "wood 15, axe 1, -".
    fn list(&self, of: Entity) -> String {
        let all = self.app.world().get::<Inventory>(of).unwrap();
        let slots = (0..all.size).map(|i| match all.get(i) {
            Some(s) => format!("{} {}", s.item, s.count),
            None => "-".into(),
        });
        slots.collect::<Vec<_>>().join(", ")
    }
}

#[test]
fn stacks_are_dragged_with_the_mouse() {
    let mut game = game(true);
    let (bag, chest) = (game.bag_slots, game.chest_slots);
    // Onto the same: they fill it up, and the rest stays.
    game.drag("left", (bag, 0), (chest, 0));
    assert_eq!(game.list(game.chest), "wood 20, -, -, -");
    assert_eq!(game.list(game.bag), "wood 7, axe 1, ore 7, -, -, -");
    // To an empty slot, and onto something else.
    game.drag("left", (bag, 1), (chest, 3));
    game.drag("left", (bag, 2), (chest, 3));
    assert_eq!(game.list(game.chest), "wood 20, -, -, ore 7");
    assert_eq!(game.list(game.bag), "wood 7, -, axe 1, -, -, -");
    // The right button takes half.
    game.drag("right", (chest, 3), (bag, 3));
    assert_eq!(game.list(game.chest), "wood 20, -, -, ore 3");
    assert_eq!(game.list(game.bag), "wood 7, -, axe 1, ore 4, -, -");
    assert_eq!(game.held(), 0);
}

#[test]
fn one_at_a_time_with_the_right_button() {
    let mut game = game(true);
    let (bag, chest) = (game.bag_slots, game.chest_slots);
    game.go(bag, 0);
    game.play("click left");
    assert_eq!(game.held(), 15);
    // They are still the bag's.
    assert_eq!(game.list(game.bag), "wood 15, axe 1, ore 7, -, -, -");
    game.go(chest, 1);
    game.play("click right; click right");
    game.go(chest, 2);
    game.play("click right");
    assert_eq!(game.held(), 12);
    assert_eq!(game.list(game.chest), "wood 12, wood 2, wood 1, -");
    // None on something else.
    game.go(bag, 1);
    game.play("click right");
    assert_eq!(game.held(), 12);
    // Back where they came from, one and then the rest.
    game.go(bag, 0);
    game.play("click right");
    assert_eq!(game.held(), 11);
    game.play("click left");
    assert_eq!(game.held(), 0);
    assert_eq!(game.list(game.bag), "wood 12, axe 1, ore 7, -, -, -");
    game.play("click left; tap Escape");
    assert_eq!(game.held(), 0);
}

#[test]
fn half_a_stack_stays_in_its_slot() {
    let mut game = game(true);
    game.go(game.bag_slots, 0);
    game.play("click right");
    let world = game.app.world_mut();
    let mut parts = world.query::<(&Shows, &UiPlace, Has<UiDrag>)>();
    let mut wood = Vec::new();
    for (shows, place, dragged) in parts.iter(world) {
        if let Some(stack) = shows.0.as_ref().filter(|s| s.item == "wood")
            && !place.hidden
        {
            wood.push((dragged, stack.count));
        }
    }
    // The chest's 12, and the two halves of the bag's 15.
    wood.sort();
    assert_eq!(wood, [(false, 7), (true, 8), (true, 12)]);
}

#[test]
fn shift_click_sends_a_stack_across() {
    let mut game = game(true);
    let (bag, chest, bar) = (game.bag_slots, game.chest_slots, game.bar_slots);
    game.go(bag, 0);
    game.play("press ShiftLeft; click left");
    assert_eq!(game.list(game.chest), "wood 20, wood 7, -, -");
    assert_eq!(game.list(game.bag), "-, axe 1, ore 7, -, -, -");
    game.go(chest, 0);
    game.play("click left");
    assert_eq!(game.list(game.bag), "wood 20, axe 1, ore 7, -, -, -");
    // Without a chest, between the backpack and the hotbar.
    game.app.world_mut().despawn(game.chest_slots);
    game.frame();
    game.go(bag, 1);
    game.play("click left");
    assert_eq!(game.list(game.bag), "wood 20, -, ore 7, -, axe 1, -");
    game.go(bar, 0);
    game.play("click left");
    assert_eq!(game.list(game.bag), "wood 20, axe 1, ore 7, -, -, -");
}

#[test]
fn a_gamepad_and_the_keyboard_work_them() {
    let mut game = game(true);
    let bag = game.bag_slots;
    let mut screen = game.app.world_mut().resource_mut::<UiScreen>();
    screen.focus(bag);
    game.frame();
    game.play("padpress south; padrelease south");
    assert_eq!(game.held(), 15);
    game.play(
        "padpress d_pad_up; padrelease d_pad_up; padpress d_pad_right; padrelease d_pad_right",
    );
    game.play("padpress west; padrelease west");
    assert_eq!(game.list(game.chest), "wood 12, wood 1, -, -");
    game.play("padpress south; padrelease south");
    assert_eq!(game.list(game.chest), "wood 12, wood 15, -, -");
    game.play("padpress north; padrelease north");
    assert_eq!(game.list(game.chest), "wood 12, -, -, -");
    assert_eq!(game.list(game.bag), "wood 15, axe 1, ore 7, -, -, -");
    // B lets go.
    game.play("tap ArrowLeft; tap Enter");
    assert_eq!(game.held(), 12);
    game.play("padpress east; padrelease east");
    assert_eq!(game.held(), 0);
    game.play("press ControlLeft; tap Enter; release ControlLeft");
    assert_eq!(game.held(), 6);
}

#[test]
fn things_are_thrown_away_outside_the_menu() {
    let mut game = game(true);
    let bag = game.bag_slots;
    // Onto the panel between the slots is no throw.
    let r = game.app.world().resource::<UiScreen>().rect(bag).unwrap();
    game.go(bag, 2);
    let beside = r.x - 8.0;
    game.play(&format!(
        "mousedown left; cursor {beside} {}; mouseup left",
        r.y
    ));
    // Nor onto slots beside the menu, which only wait for it to close.
    let slots = game.app.world().get::<Slots>(bag).unwrap().clone();
    let place = UiPlace::at(UiAnchor::BottomLeft);
    let hotbar = (place, slots, UiPanel::invisible(UiLayout::Row));
    let hotbar = game.app.world_mut().spawn(hotbar).id();
    game.play("cursor 1 1");
    game.drag("left", (bag, 2), (hotbar, 0));
    assert_eq!(game.held(), 0);
    assert!(game.app.world().resource::<Dropped>().0.is_empty());
    assert_eq!(game.list(game.bag), "wood 15, axe 1, ore 7, -, -, -");
    // One, and then the others.
    game.go(bag, 2);
    game.play("click left; cursor 5 5; click right; click left");
    let dropped = &game.app.world().resource::<Dropped>().0;
    assert_eq!(dropped, &[stack("ore", 1), stack("ore", 6)]);
    assert_eq!(game.list(game.bag), "wood 15, axe 1, -, -, -, -");
}

/// Whatever someone clicks, nothing is lost or copied.
#[test]
fn random_clicks_keep_the_total() {
    let mut game = game(true);
    let mut seed = 7_u64;
    let mut random = |below: u32| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        ((seed >> 33) as u32) % below
    };
    let groups = [
        (game.bag_slots, 4),
        (game.chest_slots, 4),
        (game.bar_slots, 2),
    ];
    let mut seen = std::collections::HashSet::new();
    for _ in 0..800 {
        let (slots, count) = groups[random(3) as usize];
        game.go(slots, random(count));
        let button = ["left", "right"][random(2) as usize];
        let how = ["click", "click", "mousedown", "mouseup"][random(4) as usize];
        let shift = ["release", "release", "press"][random(3) as usize];
        game.play(&format!("{shift} ShiftLeft; {how} {button}"));
        let world = game.app.world();
        let all = [game.bag, game.chest].map(|e| world.get::<Inventory>(e).unwrap());
        let total = |item| all.iter().map(|i| i.count(item)).sum::<u32>();
        assert_eq!([total("wood"), total("axe"), total("ore")], [27, 1, 7]);
        game.held();
        seen.insert(game.list(game.bag));
    }
    assert!(seen.len() > 100, "{}", seen.len());
}
