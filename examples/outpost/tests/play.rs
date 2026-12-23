//! Plays the game with the keys, the mouse and a gamepad.
use outpost::building::*;
use outpost::items::*;
use outpost::slots::*;
use outpost::{Door, Loot, Menu, Player, Source};
use quasar::math::{Quat, Vec3};
use quasar::prelude::*;

struct Game(App);

impl Game {
    fn new() -> Self {
        let mut app = outpost::app().unwrap();
        app.init_resource::<VirtualInput>();
        app.startup();
        let mut game = Self(app);
        game.ticks(5);
        game
    }

    fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            VirtualInput::fill(self.0.world_mut());
            let tick = self.0.world().resource::<Clock>().step_duration();
            self.0.frame(tick);
        }
    }

    /// Commands, separated by `;`, one frame each.
    fn play(&mut self, commands: &str) {
        for command in commands.split(';') {
            let mut input = self.0.world_mut().resource_mut::<VirtualInput>();
            input.apply(&command.trim().parse().unwrap());
            self.ticks(1);
        }
        self.ticks(3);
    }

    fn only<T: Component>(&mut self) -> Entity {
        let world = self.0.world_mut();
        let mut q = world.query_filtered::<Entity, With<T>>();
        q.single(world).unwrap()
    }

    fn count<T: Component>(&mut self) -> usize {
        let world = self.0.world_mut();
        world.query::<&T>().iter(world).count()
    }

    fn has(&mut self, item: &str) -> u32 {
        let player = self.only::<Player>();
        let items = self.0.world().get::<Inventory>(player).unwrap();
        items.count(item)
    }

    /// Goes somewhere and looks at a point, as a player would.
    fn look(&mut self, from: [f32; 3], to: [f32; 3]) {
        let (player, eyes) = (self.only::<Player>(), self.only::<Camera>());
        let way = Vec3::from(to) - (Vec3::from(from) + Vec3::Y * 0.7);
        let world = self.0.world_mut();
        let mut place = world.get_mut::<Transform>(player).unwrap();
        place.translation = from.into();
        place.rotation = Quat::from_rotation_y((-way.x).atan2(-way.z));
        let pitch = way.y.atan2(way.x.hypot(way.z));
        let mut place = world.get_mut::<Transform>(eyes).unwrap();
        place.rotation = Quat::from_rotation_x(pitch);
        self.ticks(3);
    }

    /// Clicks a slot of the UI, or presses a button on it.
    fn slot(&mut self, name: &str, index: u32, what: &str) {
        let world = self.0.world_mut();
        let mut q = world.query::<(Entity, &Name)>();
        let found = q.iter(world).find(|(_, n)| n.as_str() == name);
        let (entity, _) = found.unwrap();
        let r = world.resource::<UiScreen>().rect(entity).unwrap();
        let x = r.x + (index % 8) as f32 * 62.0 + 28.0;
        let y = r.y + (index / 8) as f32 * 62.0 + 28.0;
        self.play(&format!("cursor {x} {y}; {what}"));
    }

    fn click_button(&mut self, action: &str) {
        let world = self.0.world_mut();
        let mut q = world.query::<(Entity, &UiButton)>();
        let found = q.iter(world).find(|(_, s)| s.action == action);
        let (entity, _) = found.unwrap();
        let r = world.resource::<UiScreen>().rect(entity).unwrap();
        self.play(&format!("cursor {} {}; click left", r.x + 9.0, r.y + 9.0));
    }

    fn hint(&mut self) -> String {
        let world = self.0.world_mut();
        let mut q = world.query::<(&Name, &UiLabel)>();
        let hint = q.iter(world).find(|(n, _)| n.as_str() == "hint");
        hint.unwrap().1.text.clone()
    }
}

/// Two floors, three walls and a door, a roof, and a chest inside.
fn hut(game: &mut Game) {
    // Floors.
    game.play("tap 1");
    game.look([0.0, 1.0, 5.0], [0.0, 0.0, 0.0]);
    game.play("click left");
    game.look([4.0, 1.0, 5.0], [3.8, 0.0, 0.2]);
    game.play("click left");
    assert_eq!((game.count::<Piece>(), game.has("floor")), (2, 2));
    // Walls, from inside.
    game.play("tap 2");
    for to in [[-1.8, 0.2, 0.0], [0.0, 0.2, -1.8], [4.0, 0.2, -1.8]] {
        game.look([to[0] * 0.2 + 0.6, 1.2, 1.0], to);
        game.play("click left");
    }
    assert_eq!((game.count::<Piece>(), game.has("wall")), (5, 3));
    game.play("tap 3");
    game.look([0.0, 1.2, -1.0], [0.0, 0.2, 1.7]);
    game.play("click left");
    assert_eq!(game.has("doorway"), 0);
    game.play("tap 4");
    game.look([0.0, 1.2, 0.5], [-1.0, 0.2, -1.2]);
    game.play("click left");
    assert_eq!((game.count::<Piece>(), game.has("chest")), (7, 0));
}

#[test]
fn a_hut_goes_up_and_its_door_opens() {
    let mut game = Game::new();
    hut(&mut game);
    // The wall is in the way.
    let player = game.only::<Player>();
    game.look([0.0, 1.2, 0.0], [0.0, 1.9, 2.0]);
    let door = game.only::<Door>();
    game.play("press KeyW");
    game.ticks(60);
    let z = |game: &Game| {
        let place = game.0.world().get::<Transform>(player).unwrap();
        place.translation.z
    };
    assert!(z(&game) < 1.8, "{}", z(&game));
    assert_eq!(game.hint(), "E: open or close");
    game.play("tap KeyE");
    assert!(game.0.world().get::<Door>(door).unwrap().open);
    game.ticks(60);
    assert!(z(&game) > 2.5, "{}", z(&game));
}

#[test]
fn pieces_come_back_and_chests_keep_their_things() {
    let mut game = Game::new();
    hut(&mut game);
    // From the backpack into the chest.
    game.look([0.0, 1.2, 0.5], [-1.0, 0.6, -1.2]);
    game.play("tap KeyE");
    assert!(game.0.world().resource::<Menu>().chest.is_some());
    game.slot("chest slots", 0, "release KeyE");
    let player = game.only::<Player>();
    let mut items = game.0.world_mut().get_mut::<Inventory>(player).unwrap();
    items.stacks.resize(9, None);
    items.stacks[8] = Some(ItemStack::new("stone", 7));
    game.slot(
        "backpack",
        0,
        "press ShiftLeft; click left; release ShiftLeft",
    );
    assert_eq!(game.has("stone"), 0);
    game.play("tap Escape");
    assert!(!game.0.world().resource::<Menu>().open);
    // Neither removed nor undone while there is something in it.
    game.play("click right; tap KeyZ");
    assert_eq!(game.count::<Piece>(), 7);
    game.play("tap KeyE");
    game.slot(
        "chest slots",
        0,
        "press ShiftLeft; click left; release ShiftLeft",
    );
    game.play("tap Escape");
    assert_eq!(game.has("stone"), 7);
    game.play("click right");
    assert_eq!((game.count::<Piece>(), game.has("chest")), (6, 1));
    // Back up, and down again.
    game.play("tap KeyZ");
    assert_eq!((game.count::<Piece>(), game.has("chest")), (7, 0));
    game.play("tap KeyZ");
    assert_eq!((game.count::<Piece>(), game.has("chest")), (6, 1));
}

#[test]
fn take_make_and_throw_away() {
    let mut game = Game::new();
    let world = game.0.world_mut();
    let mut q = world.query::<(Entity, &Source, &Transform)>();
    let tree = q.iter(world).find(|(_, s, _)| s.item == "wood").unwrap();
    let (tree, place) = (tree.0, tree.2.translation);
    game.play("tap 8");
    game.look([place.x, 1.0, place.z + 2.0], [place.x, 1.7, place.z]);
    assert_eq!(game.hint(), "Click: take wood");
    game.play("click left; click left; click left; click left");
    assert_eq!(game.has("wood"), 12);
    assert!(game.0.world().get_entity(tree).is_err());
    game.play("tap Tab");
    game.click_button("make wall");
    assert_eq!((game.has("wood"), game.has("wall")), (6, 8));
    // Not enough for a chest.
    game.click_button("make chest");
    assert_eq!((game.has("wood"), game.has("chest")), (6, 1));
    // Dragged out of the menu, and picked up again.
    game.slot("hotbar", 4, "cursor 5 5");
    let player = game.only::<Player>();
    let items = game.0.world().get::<Inventory>(player).unwrap();
    let at = items.iter().find(|(_, s)| s.item == "wood").unwrap().0;
    assert!(at < outpost::BAR);
    let world = game.0.world_mut();
    let mut q = world.query::<(Entity, &Slots, &ChildOf)>();
    let belt = q.iter(world).find(|(_, s, _)| s.first == 0 && s.count == 8);
    let belt = belt.unwrap().0;
    let r = world.resource::<UiScreen>().rect(belt).unwrap();
    let x = r.x + at as f32 * 62.0 + 28.0;
    game.play(&format!(
        "cursor {x} {}; mousedown left; cursor 5 5; mouseup left",
        r.y + 28.0
    ));
    assert_eq!((game.has("wood"), game.count::<Loot>()), (0, 1));
    game.play("tap Escape");
    game.ticks(120);
    assert_eq!((game.has("wood"), game.count::<Loot>()), (6, 0));
}

#[test]
fn a_gamepad_is_enough() {
    let mut game = Game::new();
    game.look([0.0, 1.0, 5.0], [0.0, 0.0, 0.0]);
    game.play("padpress right_trigger; padrelease right_trigger");
    assert_eq!(game.count::<Piece>(), 1);
    game.play("padpress right_bumper; padrelease right_bumper");
    let player = game.only::<Player>();
    assert_eq!(game.0.world().get::<Player>(player).unwrap().slot, 1);
    // The floors go from the belt up to the backpack.
    game.play("padpress select; padrelease select");
    assert!(game.0.world().resource::<Menu>().open);
    let world = game.0.world_mut();
    let mut q = world.query::<(Entity, &Slots, &ChildOf)>();
    let belt = q.iter(world).find(|(_, s, _)| s.first == 0 && s.count == 8);
    let belt = belt.unwrap().0;
    world.resource_mut::<UiScreen>().focus(belt);
    game.play("padpress north; padrelease north");
    let items = game.0.world().get::<Inventory>(player).unwrap();
    assert_eq!(items.get(0), None);
    assert_eq!(items.get(8), Some(&ItemStack::new("floor", 3)));
    game.play("padpress start; padrelease start");
    assert!(!game.0.world().resource::<Menu>().open);
}

#[test]
#[ignore = "needs a GPU"]
fn it_is_drawn() {
    let mut game = Game::new();
    hut(&mut game);
    game.play("tap 1");
    game.look([7.0, 1.0, 9.0], [2.0, 1.4, 0.0]);
    let (w, h) = (640, 360);
    let shot = |game: &mut Game| {
        let rgba = quasar::render_standard::screenshot(&mut game.0, (w, h)).unwrap();
        if let Ok(folder) = std::env::var("OUTPOST_SHOTS") {
            let n = std::fs::read_dir(&folder).unwrap().count();
            let image = quasar::frame::Image::new(w, h, rgba.clone()).unwrap();
            let path = std::path::Path::new(&folder).join(format!("{n}.png"));
            image.write_png(path).unwrap();
        }
        rgba
    };
    let rgba = shot(&mut game);
    let wood = |rgba: &[u8]| {
        let pixels = rgba.as_chunks::<4>().0.iter();
        pixels
            .filter(|p| p[0] > p[2].saturating_add(40) && p[0] > p[1])
            .count()
    };
    assert!(wood(&rgba) > 5000, "{}", wood(&rgba));
    game.play("tap Tab");
    shot(&mut game);
}
