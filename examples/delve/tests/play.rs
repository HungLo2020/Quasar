//! Plays the game with the keys and the mouse.
use delve::items::*;
use delve::land::{Land, Shaft, Tile};
use delve::{BLOCKS, Crawler, Crawlers, Player, THINGS};
use quasar::math::Vec3;
use quasar::prelude::*;

struct Game(App);

impl Game {
    /// Without crawlers.
    fn new() -> Self {
        let mut app = delve::app().unwrap();
        app.init_resource::<VirtualInput>();
        app.world_mut().resource_mut::<Crawlers>().most = 0;
        app.startup();
        let mut game = Self(app);
        game.arrive();
        game
    }

    fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            VirtualInput::fill(self.0.world_mut());
            let tick = self.0.world().resource::<Clock>().step_duration();
            self.0.frame(tick);
        }
    }

    /// Until the world around the player is there.
    fn arrive(&mut self) {
        self.ticks(1);
        for _ in 0..2000 {
            self.ticks(1);
            let world = self.0.world_mut();
            let mut q = world.query::<&TileWorldState>();
            let stats = q.single(world).unwrap().stats();
            if stats.loading == 0 && stats.loaded > 0 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the world never came");
    }

    /// Commands, separated by `;`, one frame each.
    fn play(&mut self, commands: &str) {
        for command in commands.split(';') {
            let mut input = self.0.world_mut().resource_mut::<VirtualInput>();
            input.apply(&command.trim().parse().unwrap());
            self.ticks(1);
        }
    }

    fn player(&mut self) -> Entity {
        let world = self.0.world_mut();
        let mut q = world.query_filtered::<Entity, With<Player>>();
        q.single(world).unwrap()
    }

    fn at(&mut self) -> Vec3 {
        let player = self.player();
        self.0.world().get::<Transform>(player).unwrap().translation
    }

    /// Stands in a tile.
    fn go(&mut self, x: i32, y: i32) {
        let player = self.player();
        let mut place = self.0.world_mut().get_mut::<Transform>(player).unwrap();
        place.translation = Vec3::new(x as f32 + 0.5, -(y as f32) - 0.09, 0.0);
        self.arrive();
        self.ticks(10);
    }

    /// Points at a tile.
    fn point(&mut self, x: i32, y: i32) {
        let away = Vec3::new(x as f32 + 0.5, -(y as f32) - 0.5, 0.0) - self.at();
        let pixels = 720.0 / 27.0;
        let (x, y) = (away.x * pixels + 640.0, (2.0 - away.y) * pixels + 360.0);
        self.play(&format!("cursor {x} {y}"));
    }

    fn has(&mut self, item: &str) -> u32 {
        let player = self.player();
        let items = self.0.world().get::<Inventory>(player).unwrap();
        items.count(item)
    }

    fn grid<T>(&mut self, with: impl FnOnce(&mut TileGrid) -> T) -> T {
        let world = self.0.world_mut();
        let mut q = world.query::<&mut TileGrid>();
        with(&mut q.single_mut(world).unwrap())
    }

    fn tile(&mut self, layer: usize, x: i32, y: i32) -> u32 {
        self.grid(|g| g.tile(layer, x, y))
    }
}

fn land() -> Land {
    Land::new(5)
}

fn mine() -> Shaft {
    land().shaft(4200)
}

/// The middle of a lake near the start, on its surface.
fn lake(of: Tile) -> (i32, i32) {
    let land = land();
    for y in 260..2000 {
        for x in 3900..4500 {
            let tile = |x, y| land.tile(x, y, land.surface(x));
            let wide = (-5..=5).all(|dx| tile(x + dx, y) == of);
            if wide && tile(x, y - 1) == Tile::Open && tile(x, y + 3) == of {
                return (x, y);
            }
        }
    }
    panic!("no lake");
}

#[test]
fn stacks_change_places_in_the_bar() {
    let mut game = Game::new();
    game.ticks(3);
    let player = game.player();
    let items = |game: &Game| {
        let bag = game.0.world().get::<Inventory>(player).unwrap();
        [0, 5].map(|slot| bag.get(slot).cloned())
    };
    let [first, sixth] = items(&game);
    assert!(first.is_some() && first != sixth);
    let world = game.0.world_mut();
    let mut slots = world.query::<(Entity, &Slot)>();
    let slots = [0, 5].map(|i| slots.iter(world).find(|(_, s)| s.index == i).unwrap().0);
    let [from, to] = slots.map(|slot| {
        let rect = game.0.world().resource::<UiScreen>().rect(slot).unwrap();
        let middle = rect.center();
        format!("cursor {} {}", middle.x, middle.y)
    });
    game.play(&format!("{from}; mousedown left; {to}; mouseup left"));
    assert_eq!(items(&game), [sixth, first]);
}

#[test]
fn what_is_dug_up_can_be_put_down() {
    let mut game = Game::new();
    let ground = land().surface(4200);
    game.ticks(30);
    assert!((game.at().y - (0.9 - ground as f32)).abs() < 0.1);
    let (x, y) = (4201, ground);
    assert_ne!(game.tile(BLOCKS, x, y), 0);
    game.point(x, y);
    game.play("mousedown left");
    game.ticks(30);
    game.play("mouseup left");
    assert_eq!((game.tile(BLOCKS, x, y), game.has("dirt")), (0, 21));
    game.play("tap 2; mousedown right");
    game.ticks(5);
    game.play("mouseup right");
    assert_ne!(game.tile(BLOCKS, x, y), 0);
    assert_eq!(game.has("dirt"), 20);
    // Not where they stand.
    let feet = ground - 1;
    game.point(4200, feet);
    game.play("click right");
    assert_eq!(game.tile(BLOCKS, 4200, feet), 0);
    // The tiles beside the hole know that it was there.
    game.point(x, y);
    let before = game.tile(BLOCKS, x + 1, y);
    game.play("mousedown left");
    game.ticks(30);
    game.play("mouseup left");
    assert_ne!(game.tile(BLOCKS, x + 1, y), before);
}

#[test]
fn the_mine_leads_down_and_up_again() {
    let mut game = Game::new();
    let mine = mine();
    game.go(mine.x, mine.top - 1);
    let top = game.at().y;
    // It stands on the end of the ladder.
    assert!((top - (0.9 - mine.top as f32)).abs() < 0.1, "{top}");
    game.play("press S");
    game.ticks(60 * 4);
    let down = game.at().y;
    assert!(down < top - 15.0, "{down}");
    game.play("release S; press W");
    game.ticks(60 * 5);
    game.play("release W");
    game.ticks(30);
    assert!((game.at().y - top).abs() < 0.2, "{}", game.at().y);
    // Beside the ladder it falls through the platforms, one by one.
    game.go(mine.x + 1, mine.top - 1);
    game.play("press S");
    game.ticks(12);
    game.play("release S");
    game.ticks(60);
    let y = 0.9 - (mine.top + 8) as f32;
    assert!((game.at().y - y).abs() < 0.1, "{}", game.at().y);
}

#[test]
fn a_dug_lake_floods_the_place_and_puts_out_the_torch() {
    let mut game = Game::new();
    let (x, y) = lake(Tile::Water);
    // Someone swims there.
    game.go(x, y - 1);
    game.play("press Space");
    game.ticks(120);
    game.play("release Space");
    let up = game.at().y;
    assert!(up > -(y as f32) - 1.5, "{up} in a lake at {y}");
    // A room under the lake, with a torch.
    let deep = (y..).find(|y| game.grid(|g| g.is_solid(x, *y))).unwrap();
    let torch = game.grid(|g| {
        let torch = g.tilesets().iter().find(|s| s.name == "things").unwrap();
        let torch = torch.first_gid + 2;
        let stone = g.terrain("stone").unwrap();
        for a in x - 2..=x + 2 {
            for b in deep + 2..=deep + 4 {
                g.set_tile(BLOCKS, a, b, 0).unwrap();
            }
            g.set_tile(BLOCKS, a, deep + 5, stone).unwrap();
        }
        g.set_tile(THINGS, x + 2, deep + 4, torch).unwrap();
        torch
    });
    game.ticks(60);
    assert_eq!(game.tile(THINGS, x + 2, deep + 4), torch);
    game.grid(|g| (0..2).for_each(|i| drop(g.set_tile(BLOCKS, x, deep + i, 0))));
    game.ticks(60 * 4);
    assert_eq!(game.tile(THINGS, x + 2, deep + 4), 0);
    let low = game.grid(|g| g.liquid(x - 2, deep + 4).amount());
    assert!(low > 900, "{low}");
}

#[test]
fn lava_burns_and_turns_to_stone_in_water() {
    let mut game = Game::new();
    let (x, y) = lake(Tile::Lava);
    let player = game.player();
    let hearts = |game: &Game| game.0.world().get::<Player>(player).unwrap().hearts;
    game.go(x, y - 1);
    game.ticks(120);
    assert!(hearts(&game) < 5);
    // Out of there.
    game.go(4200, land().surface(4200) - 1);
    game.go(x, y - 6);
    let obsidian = game.grid(|g| {
        let water = g.tilesets().iter().find(|s| s.name == "things").unwrap();
        let water = water.first_gid + 6;
        g.set_tile(BLOCKS, x, y - 1, water).unwrap();
        g.terrain("obsidian").unwrap()
    });
    game.ticks(60 * 3);
    let hard = game.grid(|g| {
        let is = |x: i32, y: i32| g.rules().unwrap().alike(g.tile(BLOCKS, x, y), obsidian);
        (x - 8..x + 8).filter(|x| is(*x, y)).count()
    });
    assert!(hard > 0);
}

#[test]
fn crawlers_come_out_of_the_dark() {
    let mut game = Game::new();
    let mine = mine();
    game.0.world_mut().resource_mut::<Crawlers>().most = 6;
    game.go(mine.x + 12, mine.bottom);
    let player = game.player();
    for _ in 0..60 {
        game.ticks(60);
        if game.0.world().get::<Player>(player).unwrap().hearts < 5 {
            break;
        }
    }
    assert!(game.0.world().get::<Player>(player).unwrap().hearts < 5);
    // It can be fought off.
    let world = game.0.world_mut();
    let mut q = world.query_filtered::<(Entity, &Transform), With<Crawler>>();
    let me = world.get::<Transform>(player).unwrap().translation;
    let near = |at: &Transform| (at.translation - me).length();
    let (crawler, _) = q
        .iter(world)
        .min_by(|a, b| near(a.1).total_cmp(&near(b.1)))
        .unwrap();
    for _ in 0..200 {
        let Some(at) = game.0.world().get::<Transform>(crawler) else {
            return;
        };
        let at = at.translation;
        game.point(at.x.floor() as i32, (-at.y).floor() as i32);
        game.play("click left");
        game.ticks(4);
    }
    panic!("it is still there");
}

/// Needs a GPU, or software Vulkan. Saves the pictures in the folder that
/// `DELVE_SHOTS` names.
#[test]
#[ignore = "needs a Vulkan driver"]
fn it_can_be_seen() {
    let mut game = Game::new();
    let mine = mine();
    let water = lake(Tile::Water);
    let lava = lake(Tile::Lava);
    let bright = |game: &mut Game, name: &str| {
        let (w, h) = (960, 540);
        let rgba = quasar::render_standard::screenshot(&mut game.0, (w, h)).unwrap();
        if let Ok(folder) = std::env::var("DELVE_SHOTS") {
            let image = quasar::frame::Image::new(w, h, rgba.clone()).unwrap();
            let path = std::path::Path::new(&folder).join(format!("{name}.png"));
            image.write_png(path).unwrap();
        }
        let sum: u64 = rgba.iter().map(|v| u64::from(*v)).sum();
        sum as f32 / rgba.len() as f32
    };
    let day = bright(&mut game, "day");
    game.go(mine.x + 12, mine.bottom);
    let mined = bright(&mut game, "mine");
    game.go(water.0 - 4, water.1 - 1);
    let wet = bright(&mut game, "water");
    game.go(lava.0, lava.1 - 5);
    let hot = bright(&mut game, "lava");
    assert!(
        day > 120.0 && mined < 90.0 && wet < 90.0,
        "{day} {mined} {wet} {hot}"
    );
}
