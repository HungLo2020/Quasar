//! Liquid in tiles and blocks.
use quasar_liquid::*;
use std::collections::HashMap;

struct World {
    size: Cell,
    solid: Vec<bool>,
    liquid: Vec<Liquid>,
}

impl World {
    fn new(size: Cell, solid: impl Fn(Cell) -> bool) -> Self {
        let all = cells(size);
        Self {
            size,
            liquid: vec![Liquid::NONE; all.len()],
            solid: all.into_iter().map(solid).collect(),
        }
    }
    /// From rows of text: `#` is solid, `~` water, `=` lava.
    fn drawn(rows: &[&str]) -> Self {
        let size = [rows[0].len() as i32, rows.len() as i32, 1];
        let at = |[x, y, _]: Cell| rows[y as usize].as_bytes()[x as usize];
        let mut world = Self::new(size, |c| at(c) == b'#');
        for c in cells(size) {
            match at(c) {
                b'~' => world.set_liquid(c, Liquid::new(1, FULL)),
                b'=' => world.set_liquid(c, Liquid::new(2, FULL)),
                _ => {}
            }
        }
        world
    }
    fn index(&self, [x, y, z]: Cell) -> Option<usize> {
        let [w, h, d] = self.size;
        let inside = (0..w).contains(&x) && (0..h).contains(&y) && (0..d).contains(&z);
        inside.then(|| ((z * h + y) * w + x) as usize)
    }
    fn total(&self) -> u64 {
        self.liquid.iter().map(|l| u64::from(l.amount())).sum()
    }
    fn dig(&mut self, liquids: &mut Liquids, at: Cell) {
        let i = self.index(at).unwrap();
        self.solid[i] = false;
        liquids.wake(self, at);
    }
}

fn cells([w, h, d]: Cell) -> Vec<Cell> {
    let mut all = Vec::new();
    for z in 0..d {
        for y in 0..h {
            all.extend((0..w).map(|x| [x, y, z]));
        }
    }
    all
}

impl LiquidSpace for World {
    fn liquid(&self, at: Cell) -> Liquid {
        self.index(at).map_or(Liquid::NONE, |i| self.liquid[i])
    }
    fn set_liquid(&mut self, at: Cell, liquid: Liquid) {
        let i = self.index(at).unwrap();
        self.liquid[i] = liquid;
    }
    fn open(&self, at: Cell) -> bool {
        self.index(at).is_some_and(|i| !self.solid[i])
    }
}

/// Runs until all is still, and says how many ticks that took.
fn settle(world: &mut World, liquids: &mut Liquids, work: usize) -> usize {
    let total = world.total();
    for tick in 0..200_000 {
        if liquids.is_still() {
            return tick;
        }
        let done = liquids.tick(world, work);
        assert!(done.work <= work + 40, "{done:?}");
        if tick % 50 == 0 {
            assert_eq!(world.total(), total);
        }
    }
    panic!("{} cells never got still", liquids.awake());
}

fn water(layout: Layout) -> Liquids {
    Liquids::new(layout, vec![Flow::default(); 2])
}

/// Every liquid cell rests on something, and rows are level.
fn assert_level(world: &World, layout: Layout) {
    for at in cells(world.size) {
        let own = world.liquid(at);
        if own.is_none() {
            continue;
        }
        let below = layout.below(at);
        let rests = world.liquid(below).amount() == FULL;
        assert!(!world.open(below) || rests, "{at:?} hangs");
        if world.liquid(layout.above(at)).amount() > 0 {
            continue;
        }
        for side in layout.beside(at).filter(|s| world.open(*s)) {
            let other = world.liquid(side).amount();
            let apart = own.amount().abs_diff(other);
            // The edge of a puddle is as thin as it gets.
            assert!(
                apart <= 1 || (other == 0 && own.amount() <= 40),
                "{at:?}: {own:?}, {other}"
            );
        }
    }
}

#[test]
fn a_lake_that_is_opened_fills_the_cave_below() {
    opened_lake(1);
}

/// The time this takes, for a lake of 200 by 20.
#[test]
#[ignore = "measures; run with --release"]
fn how_long_a_flood_takes() {
    opened_lake(2);
}

fn opened_lake(scale: i32) {
    // A lake of 100 by 10 over a cave of 150 by 40 with pillars.
    let mut world = World::new([160 * scale, 100, 1], |[x, y, _]| {
        let lake = (30 * scale..130 * scale).contains(&x) && (5..30).contains(&y);
        let cave = (5 * scale..155 * scale).contains(&x)
            && (50..90).contains(&y)
            && !(x % 37 == 0 && y > 60);
        !lake && !cave
    });
    for c in cells([160 * scale, 30, 1]) {
        if world.open(c) && c[1] >= 30 - 10 * scale {
            world.set_liquid(c, Liquid::new(1, FULL));
        }
    }
    let total = world.total();
    let mut liquids = water(Layout::Tiles);
    for c in cells(world.size) {
        liquids.check(&world, c);
    }
    assert!(liquids.is_still(), "a level lake is still");
    for y in 30..50 {
        world.dig(&mut liquids, [80 * scale, y, 0]);
    }
    if scale > 1 {
        time(&mut world, &mut liquids);
    }
    settle(&mut world, &mut liquids, 4000);
    assert_eq!(world.total(), total);
    assert_level(&world, Layout::Tiles);
    let above: u64 = (0..30)
        .flat_map(|y| (0..160 * scale).map(move |x| [x, y, 0]))
        .map(|c| u64::from(world.liquid(c).amount()))
        .sum();
    assert!(above < total / 500, "{above} of {total} are left above");
}

fn time(world: &mut World, liquids: &mut Liquids) {
    let mut times = Vec::new();
    let mut work = 0;
    while !liquids.is_still() {
        let start = std::time::Instant::now();
        work += liquids.tick(world, 4000).work;
        times.push(start.elapsed().as_secs_f64() * 1e3);
        if times.len() % 1000 == 0 {
            let down: u64 = cells([world.size[0], 100, 1])
                .into_iter()
                .filter(|c| c[1] >= 50)
                .map(|c| u64::from(world.liquid(c).amount()))
                .sum();
            let part = down as f64 / world.total() as f64;
            println!(
                "tick {}: {part:.4} is down, {} awake",
                times.len(),
                liquids.awake()
            );
        }
    }
    let ns = times.iter().sum::<f64>() * 1e6 / work as f64;
    let count = times.len();
    times.sort_by(f64::total_cmp);
    println!(
        "still after {count} ticks, {ns:.0} ns a cell; ms a tick: median {:.3}, 99% {:.3}, worst {:.3}",
        times[count / 2],
        times[count * 99 / 100],
        times[count - 1],
    );
}

#[test]
fn blocks_fill_the_same_way() {
    // A tank above a bowl.
    let mut world = World::new([30, 24, 30], |[x, y, z]| {
        let tank = (8..22).contains(&x) && (8..22).contains(&z) && (14..22).contains(&y);
        let bowl = (1..29).contains(&x) && (1..29).contains(&z) && (1..12).contains(&y);
        !tank && !bowl
    });
    for c in cells(world.size) {
        if c[1] >= 14 && world.open(c) {
            world.set_liquid(c, Liquid::new(1, FULL));
        }
    }
    let total = world.total();
    let mut liquids = water(Layout::Voxels);
    for y in 12..14 {
        world.dig(&mut liquids, [15, y, 15]);
    }
    settle(&mut world, &mut liquids, 4000);
    assert_eq!(world.total(), total);
    assert_level(&world, Layout::Voxels);
    // 14 * 14 * 8 cells in a bowl of 28 * 28: two full layers.
    assert!(world.liquid([1, 2, 1]).amount() > FULL - 20);
    assert!(world.liquid([28, 3, 28]).amount() < FULL / 50);
}

#[test]
fn a_puddle_stops_spreading_and_a_ledge_runs_dry() {
    let mut world = World::new([100, 12, 1], |[x, y, _]| y == 11 || (y == 5 && x < 20));
    let mut liquids = water(Layout::Tiles);
    assert_eq!(liquids.pour(&mut world, [10, 4, 0], 1, FULL), 0);
    settle(&mut world, &mut liquids, 1000);
    assert_eq!(world.total(), u64::from(FULL));
    let left: u16 = (0..20).map(|x| world.liquid([x, 4, 0]).amount()).sum();
    assert!(left < 100, "{left} are left on the ledge");
    let wet = (0..100)
        .filter(|x| !world.liquid([*x, 10, 0]).is_none())
        .count();
    assert!((30..=50).contains(&wet), "{wet}");
}

#[test]
fn slow_kinds_are_slow_and_different_ones_meet() {
    let mut world = World::drawn(&[
        "#~........=#", //
        "############",
    ]);
    let mut liquids = Liquids::new(
        Layout::Tiles,
        vec![
            Flow::default(),
            Flow {
                every: 10,
                thinnest: 100,
            },
        ],
    );
    for c in cells(world.size) {
        liquids.check(&world, c);
    }
    let mut met = Vec::new();
    for _ in 0..12 {
        liquids.tick(&mut world, 1000);
        met.extend(liquids.take_meetings());
    }
    let last = |kind| {
        (0..12)
            .filter(|x| world.liquid([*x, 0, 0]).kind() == kind)
            .count()
    };
    assert!(last(1) >= 7 && last(2) <= 3, "{:?}", world.liquid);
    assert!(
        met.iter()
            .any(|m| m.kind == 1 && m.other == 2 && m.at[0] + 1 == m.other_at[0])
    );
    settle(&mut world, &mut liquids, 1000);
    assert_eq!(world.total(), 2 * u64::from(FULL));
}

#[test]
fn building_in_water_pushes_it_aside_and_loses_none() {
    let mut world = World::drawn(&[
        "#....#", //
        "#~~~~#", "#~~~~#", "######",
    ]);
    let mut liquids = water(Layout::Tiles);
    let i = world.index([2, 2, 0]).unwrap();
    world.solid[i] = true;
    liquids.wake(&world, [2, 2, 0]);
    settle(&mut world, &mut liquids, 1000);
    assert_eq!(world.total(), 8 * u64::from(FULL));
    assert!(world.liquid([2, 2, 0]).is_none());
    assert_eq!(world.liquid([1, 0, 0]).amount(), FULL / 4);
}

#[test]
fn still_water_does_no_work() {
    let mut world = World::drawn(&["#~~~~#", "######"]);
    let mut liquids = water(Layout::Tiles);
    for c in cells(world.size) {
        liquids.check(&world, c);
    }
    assert_eq!(liquids.tick(&mut world, 1000), Ticked::default());
}

#[test]
fn boxes_know_how_deep_they_are_in() {
    let mut world = World::drawn(&["#..#", "#~~#", "####"]);
    world.set_liquid([1, 1, 0], Liquid::new(1, FULL / 2));
    let part = |least: [f32; 2], most: [f32; 2]| {
        let up = |v: [f32; 2]| [v[0], v[1], 0.0];
        Layout::Tiles.in_liquid(&world, up(least), up(most))
    };
    assert_eq!(part([1.0, 0.0], [2.0, 1.0]), None);
    assert_eq!(part([1.0, 1.0], [2.0, 2.0]), Some((1, 0.5)));
    assert_eq!(part([2.0, 0.0], [3.0, 2.0]), Some((1, 0.5)));
    assert_eq!(part([1.0, 1.5], [3.0, 2.0]), Some((1, 1.0)));
}

#[test]
fn any_mess_settles_without_losing_a_drop() {
    // The same numbers every time.
    let mut seed = 1u64;
    let mut random = |below: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % below
    };
    for (layout, size) in [(Layout::Tiles, [60, 60, 1]), (Layout::Voxels, [16, 16, 16])] {
        for _ in 0..8 {
            let mut solid = HashMap::new();
            for c in cells(size) {
                solid.insert(c, random(100) < 35);
            }
            let mut world = World::new(size, |c| solid[&c]);
            let mut liquids = water(layout);
            for c in cells(size) {
                if world.open(c) && random(3) == 0 {
                    let liquid = Liquid::new(1 + random(2) as u8, 1 + random(1000) as u16);
                    world.set_liquid(c, liquid);
                }
            }
            for c in cells(size) {
                liquids.check(&world, c);
            }
            for _ in 0..200 {
                liquids.tick(&mut world, 300);
                let at = cells(size)[random(3600) as usize % cells(size).len()];
                world.dig(&mut liquids, at);
            }
            settle(&mut world, &mut liquids, 300);
        }
    }
}
