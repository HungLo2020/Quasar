//! Stacks in slots on the screen, moved with the mouse, keyboard and gamepad.
use quasar_components::AssetRoot;
use quasar_runtime::prelude::*;
use quasar_systems::ui::*;
use quasar_ui::Rect;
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

/// What was dragged out of the UI: the entity, the slot and how many.
#[derive(Resource, Default)]
struct Dropped(Vec<(Entity, u32, u32)>);

fn stack(item: &str, count: u32) -> UiStack {
    let (image, area) = match item {
        "axe" => ("axe.png", [0.0, 0.0, 16.0, 32.0]),
        _ => ("", [0.0; 4]),
    };
    UiStack {
        image: image.into(),
        area,
        count,
        tip: UiTip::new(item, format!("All about {item}.")),
        ..UiStack::default()
    }
}

fn stacks<const N: usize>(size: usize, stacks: [UiStack; N]) -> UiStacks {
    let mut all: Vec<_> = stacks.into_iter().map(Some).collect();
    all.resize(size, None);
    UiStacks(all)
}

fn limit(of: &UiStack) -> u32 {
    match of.tip.title.as_str() {
        "wood" => 20,
        "axe" => 1,
        _ => 99,
    }
}

/// The rules of a game: the same goes together, up to a limit.
fn carry(
    mut moves: MessageReader<UiStackMove>,
    mut all: Query<&mut UiStacks>,
    mut dropped: ResMut<Dropped>,
) {
    for wish in moves.read() {
        let Some(to) = wish.to else {
            dropped.0.push((wish.from, wish.slot, wish.count));
            continue;
        };
        let from = wish.slot as usize;
        let mut left = wish.count;
        for empty in [false, true] {
            for slot in wish.slots.clone().map(|s| s as usize) {
                let there = all.get(to).unwrap().0[slot].clone();
                let Some(mut stack) = all.get(wish.from).unwrap().0[from].clone() else {
                    continue;
                };
                if left == 0 || (to, slot) == (wish.from, from) || there.is_none() != empty {
                    continue;
                }
                let same = there.as_ref().is_none_or(|t| t.tip == stack.tip);
                let mut put = |of: Entity, slot: usize, stack: Option<UiStack>| {
                    all.get_mut(of).unwrap().0[slot] = stack.filter(|s| s.count > 0);
                };
                if !same {
                    if wish.swap && left >= stack.count {
                        put(to, slot, Some(stack));
                        put(wish.from, from, there);
                        left = 0;
                    }
                    continue;
                }
                let count = there.map_or(0, |t| t.count);
                let went = left.min(stack.count).min(limit(&stack) - count);
                left -= went;
                stack.count -= went;
                put(wish.from, from, Some(stack.clone()));
                stack.count = count + went;
                put(to, slot, Some(stack));
            }
        }
    }
}

/// A menu with a chest of 4 over a backpack of 6, whose last two slots are
/// the hotbar.
fn game(menu: bool) -> Game {
    let mut app = App::new();
    app.add_plugins(UiPlugin)
        .init_resource::<VirtualInput>()
        .init_resource::<Dropped>()
        .add_systems(Frame, carry);
    let world = app.world_mut();
    let bag = stacks(6, [stack("wood", 15), stack("axe", 1), stack("ore", 7)]);
    let bag = world.spawn((Name::new("bag"), bag)).id();
    let chest = stacks(4, [stack("wood", 12)]);
    let chest = world.spawn(chest).id();
    let panel = UiPanel {
        menu,
        ..UiPanel::default()
    };
    let menu = world.spawn((panel, UiPlace::at(UiAnchor::Center))).id();
    let mut add = |slots: UiSlots| world.spawn((slots, ChildOf(menu))).id();
    let chest_slots = add(UiSlots::of(chest, 4));
    let bag_slots = add(UiSlots::new("bag", 4).with_range(0, 4));
    let bar_slots = add(UiSlots::new("bag", 4).with_range(4, 2));
    app.startup();
    let mut game = Game {
        app,
        bag,
        chest,
        bag_slots,
        chest_slots,
        bar_slots,
    };
    game.frame();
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

    /// The middle of a slot, counted in what `slots` shows.
    fn place(&self, slots: Entity, index: u32) -> (f32, f32) {
        let r = self.screen().rect(slots).expect("it is on the screen");
        let (column, row) = (index % 4, index / 4);
        let middle = |i: u32| i as f32 * 62.0 + 28.0;
        (r.x + middle(column), r.y + middle(row))
    }

    fn go(&mut self, slots: Entity, index: u32) {
        let (x, y) = self.place(slots, index);
        self.play(&format!("cursor {x} {y}"));
    }

    fn drag(&mut self, button: &str, from: (Entity, u32), to: (Entity, u32)) {
        self.go(from.0, from.1);
        self.play(&format!("mousedown {button}"));
        self.go(to.0, to.1);
        self.play(&format!("mouseup {button}"));
    }

    fn screen(&self) -> &UiScreen {
        self.app.world().resource::<UiScreen>()
    }

    fn held(&self) -> u32 {
        self.screen().held().map_or(0, |h| h.count)
    }

    /// What is in the slots of an entity: "wood 15, axe 1, -".
    fn list(&self, of: Entity) -> String {
        let all = self.app.world().get::<UiStacks>(of).unwrap();
        let slots = all.0.iter().map(|s| match s {
            Some(s) => format!("{} {}", s.tip.title, s.count),
            None => "-".into(),
        });
        slots.collect::<Vec<_>>().join(", ")
    }

    fn drawn(&mut self) -> UiDrawing {
        #[derive(Resource)]
        struct Drawing(UiDrawing);
        fn draw(
            mut screen: ResMut<UiScreen>,
            entities: UiEntities,
            settings: Res<UiSettings>,
            root: Res<AssetRoot>,
            mut commands: Commands,
        ) {
            let drawing = screen.draw(&entities, &settings, &root, [1280, 720]);
            commands.insert_resource(Drawing(drawing));
        }
        self.app.world_mut().run_system_cached(draw).unwrap();
        let drawing = self.app.world_mut().remove_resource::<Drawing>();
        drawing.unwrap().0
    }

    /// Where a text is drawn last.
    fn text(&mut self, wanted: &str) -> Option<Rect> {
        let shapes = self.drawn().shapes;
        shapes.iter().rev().find_map(|s| match &s.shape {
            UiShape::Text { rect, text, .. } if text == wanted => Some(*rect),
            _ => None,
        })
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
fn a_click_picks_up_and_the_next_puts_down() {
    let mut game = game(true);
    let (bag, chest) = (game.bag_slots, game.chest_slots);
    game.go(bag, 0);
    game.play("click left");
    assert_eq!(game.held(), 15);
    // They are still the bag's.
    assert_eq!(game.list(game.bag), "wood 15, axe 1, ore 7, -, -, -");
    // One at a time with the right button.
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
    // Back where they came from.
    game.go(bag, 0);
    game.play("click left");
    assert_eq!(game.held(), 0);
    assert_eq!(game.list(game.bag), "wood 12, axe 1, ore 7, -, -, -");
    // Escape lets go too, and does not close the menu.
    game.play("click left; tap Escape");
    assert_eq!(game.held(), 0);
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
    // To the first slot of the bag, below the chest's.
    game.play("tap ArrowDown; tap ArrowDown; tap ArrowDown");
    let mut screen = game.app.world_mut().resource_mut::<UiScreen>();
    screen.focus(game.bag_slots);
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
fn dragged_out_is_for_the_game() {
    let mut game = game(false);
    let bag = game.bag_slots;
    game.go(bag, 2);
    game.play("mousedown left; cursor 5 5; mouseup left");
    let dropped = (game.bag, 2, 7);
    assert_eq!(game.app.world().resource::<Dropped>().0, [dropped]);
    // The game has not taken them, so they are still there.
    assert_eq!(game.list(game.bag), "wood 15, axe 1, ore 7, -, -, -");
    // Onto the panel between the slots is no throw.
    let r = game.screen().rect(bag).unwrap();
    game.go(bag, 2);
    game.play(&format!(
        "mousedown left; cursor {} {}; mouseup left",
        r.x - 8.0,
        r.y
    ));
    assert_eq!(game.app.world().resource::<Dropped>().0.len(), 1);
    assert_eq!(game.held(), 0);
}

#[test]
fn slots_beside_a_menu_do_not_throw_things_away() {
    let mut game = game(true);
    let slots = game.app.world().get::<UiSlots>(game.bag_slots).unwrap();
    let hotbar = (UiPlace::at(UiAnchor::BottomLeft), slots.clone());
    let hotbar = game.app.world_mut().spawn(hotbar).id();
    game.frame();
    game.drag("left", (game.bag_slots, 2), (hotbar, 0));
    assert_eq!(game.held(), 0);
    assert!(game.app.world().resource::<Dropped>().0.is_empty());
    assert_eq!(game.list(game.bag), "wood 15, axe 1, ore 7, -, -, -");
}

#[test]
fn what_is_gone_can_not_be_held() {
    let mut game = game(true);
    game.go(game.bag_slots, 0);
    game.play("click left");
    let mut bag = game.app.world_mut().get_mut::<UiStacks>(game.bag).unwrap();
    bag.0[0] = Some(stack("wood", 5));
    game.frame();
    assert_eq!(game.held(), 5);
    game.app.world_mut().despawn(game.bag_slots);
    game.frame();
    assert_eq!(game.held(), 0);
}

#[test]
fn tips_stay_on_the_screen() {
    let mut game = game(true);
    let (bag, bar) = (game.bag_slots, game.bar_slots);
    game.go(bag, 0);
    assert_eq!(game.text("All about wood."), None);
    for _ in 0..30 {
        game.frame();
    }
    let tip = game.text("All about wood.").expect("there is a tip");
    let (x, y) = game.place(bag, 0);
    assert!(tip.x > x && tip.y > y, "{tip:?}");
    // On to the next without a wait; an empty slot has none.
    game.go(bag, 1);
    assert!(game.text("axe").is_some());
    game.go(bar, 0);
    assert_eq!(game.text("axe"), None);
    // In the corner of the screen.
    let long = "word ".repeat(40);
    let button = (UiButton::new("Craft", "craft"), UiTip::new("Craft", &long));
    let place = UiPlace::at(UiAnchor::BottomRight);
    game.app.world_mut().despawn(game.chest_slots);
    let panel = UiPanel {
        menu: true,
        ..UiPanel::default()
    };
    let world = game.app.world_mut();
    let corner = world.spawn((panel, place.with_order(1))).id();
    let button = world.spawn((button, ChildOf(corner))).id();
    game.frame();
    let r = game.screen().rect(button).unwrap();
    game.play(&format!("cursor {} {}", r.right() - 2.0, r.bottom() - 2.0));
    for _ in 0..30 {
        game.frame();
    }
    let tip = game.text(&long).expect("there is a tip");
    assert!(tip.right() <= 1280.0 && tip.bottom() <= 720.0, "{tip:?}");
    assert!(tip.height > 50.0 && tip.width < 341.0, "{tip:?}");
}

#[test]
fn slots_are_drawn_with_what_is_left_in_them() {
    let mut game = game(true);
    let axe = |game: &mut Game| {
        let shapes = game.drawn().shapes;
        shapes.iter().rev().find_map(|s| match &s.shape {
            UiShape::Picture { rect, area, .. } => Some((*rect, *area)),
            _ => None,
        })
    };
    // As high as the slot allows, and half as wide.
    let (rect, area) = axe(&mut game).unwrap();
    assert_eq!(area, [0.0, 0.0, 16.0, 32.0]);
    assert!((rect.width * 2.0 - rect.height).abs() < 0.01, "{rect:?}");
    assert!(game.text("15").is_some() && game.text("1").is_none());
    game.go(game.bag_slots, 0);
    game.play("click right");
    assert!(game.text("15").is_none() && game.text("7").is_some());
    // The other eight are at the mouse.
    game.play("cursor 300 300");
    let held = game.text("8").unwrap();
    assert!((250.0..350.0).contains(&held.x), "{held:?}");
}

#[test]
fn a_slot_of_its_own_is_a_button() {
    #[derive(Resource, Default)]
    struct Crafted(u32);
    let mut game = game(true);
    game.app.init_resource::<Crafted>().add_systems(
        Frame,
        |mut actions: MessageReader<UiAction>, mut crafted: ResMut<Crafted>| {
            crafted.0 += actions.read().filter(|a| a.clicked("craft")).count() as u32;
        },
    );
    let menu = game.app.world().get::<ChildOf>(game.bag_slots).unwrap();
    let menu = menu.parent();
    let slot = UiSlot::new("axe.png", 1, "craft");
    let slot = game.app.world_mut().spawn((slot, ChildOf(menu))).id();
    game.frame();
    let r = game.screen().rect(slot).unwrap();
    game.play(&format!("cursor {} {}; click left", r.x + 9.0, r.y + 9.0));
    assert_eq!(game.app.world().resource::<Crafted>().0, 1);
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
    for _ in 0..1500 {
        let (slots, count) = groups[random(3) as usize];
        let (x, y) = game.place(slots, random(count));
        let button = ["left", "right"][random(2) as usize];
        let how = ["click", "click", "mousedown", "mouseup"][random(4) as usize];
        let shift = ["release", "release", "press"][random(3) as usize];
        game.play(&format!(
            "cursor {x} {y}; {shift} ShiftLeft; {how} {button}"
        ));
        let world = game.app.world();
        let all = [game.bag, game.chest].map(|e| world.get::<UiStacks>(e).unwrap());
        let total = |item| {
            let stacks = all.iter().flat_map(|s| s.0.iter().flatten());
            let same = stacks.filter(|s| s.tip.title == item);
            same.map(|s| s.count).sum::<u32>()
        };
        assert_eq!([total("wood"), total("axe"), total("ore")], [27, 1, 7]);
        seen.insert(game.list(game.bag));
    }
    assert!(seen.len() > 100, "{}", seen.len());
}
