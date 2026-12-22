//! The old game: one struct and one function, nothing of Quasar's plugins.
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Vec3};
use quasar_systems::check::{Parts, State};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};

pub const BLOCKS: &str = r##"
[[block]]
name = "stone"
color = "#808080"
[[block]]
name = "dirt"
color = "#604020"
[[block]]
name = "water"
color = "#4060c0"
solid = false
draw = "blend"
dims = 3
[[block]]
name = "lamp"
color = "#ffe0a0"
light = 14
"##;
pub const AIR: u16 = 0;
pub const STONE: u16 = 1;
const DIRT: u16 = 2;
pub const WATER: u16 = 3;
pub const LAMP: u16 = 4;
const NAMES: [&str; 5] = ["air", "stone", "dirt", "water", "lamp"];

pub const HEIGHT: i32 = 16;
/// Where the fox begins.
pub const START: Vec3 = Vec3::new(-6.5, 8.5, 2.5);
/// The chunks that are loaded.
const NEAR: i32 = 2;

/// The block of a cell before anyone built.
pub fn ground(cell: IVec3) -> u16 {
    let top = 4 + (cell.x.rem_euclid(7) * cell.z.rem_euclid(5)) % 4;
    match cell.y {
        y if y == 0 => STONE,
        y if y <= top => DIRT,
        y if y <= 5 => WATER,
        _ => AIR,
    }
}

pub fn step(steps: u32) -> Vec3 {
    let along = [Vec3::X, Vec3::Z, Vec3::NEG_X, Vec3::X][steps as usize / 8 % 4];
    along * 0.3
}

/// What the fox leaves in a cell after so many steps.
pub fn built_at(steps: u32) -> Option<&'static str> {
    match steps {
        s if s % 24 == 9 => Some("lamp"),
        s if s % 24 == 18 => Some("stone"),
        s if s % 24 == 21 => Some("air"),
        _ => None,
    }
}

/// The level of each cell.
type Light = HashMap<[i32; 3], u8>;

pub fn cells(a: IVec3, b: IVec3) -> impl Iterator<Item = (i32, i32, i32)> {
    (a.y..=b.y)
        .flat_map(move |y| (a.z..=b.z).flat_map(move |z| (a.x..=b.x).map(move |x| (x, y, z))))
}

#[derive(Resource)]
pub struct Game {
    steps: u32,
    fox: Vec3,
    chunks: Vec<IVec3>,
    blocks: BTreeMap<[i32; 3], u16>,
    /// From the sky and from lamps.
    light: [Light; 2],
}

impl Game {
    pub fn new() -> Self {
        let chunks = cells(IVec3::new(-NEAR, 0, -NEAR), IVec3::new(NEAR, 0, NEAR));
        let chunks = chunks.filter(|(x, _, z)| x * x + z * z < 8);
        let chunks: Vec<IVec3> = chunks.map(|(x, y, z)| IVec3::new(x, y, z)).collect();
        let mut blocks = BTreeMap::new();
        for chunk in &chunks {
            for (x, y, z) in cells(*chunk * 16, *chunk * 16 + 15) {
                blocks.insert([x, y, z], ground(IVec3::new(x, y, z)));
            }
        }
        let mut game = Self {
            steps: 0,
            fox: START,
            chunks,
            blocks,
            light: Default::default(),
        };
        game.light = [true, false].map(|sky| game.light(sky));
        game
    }

    pub fn tick(&mut self) {
        self.steps += 1;
        self.fox += step(self.steps);
        if let Some(name) = built_at(self.steps) {
            let block = NAMES.iter().position(|n| *n == name).unwrap();
            let cell = self.fox.floor().as_ivec3().to_array();
            self.blocks.insert(cell, block as u16);
            self.light = [true, false].map(|sky| self.light(sky));
        }
    }

    /// The light of all cells, the slow way: again and again until nothing
    /// gets brighter.
    fn light(&self, sky: bool) -> Light {
        let cost = |cell: &[i32; 3], falls: bool| match self.blocks.get(cell) {
            Some(&AIR) if falls => Some(0),
            Some(&AIR) => Some(2),
            Some(&WATER) => Some(5),
            _ => None,
        };
        let mut light = Light::new();
        let mut open = VecDeque::new();
        for (cell, block) in &self.blocks {
            let level = match sky {
                false => 14 * u8::from(*block == LAMP),
                true if cell[1] == HEIGHT - 1 => cost(cell, true).map_or(0, |c| 15 - c),
                true => 0,
            };
            light.insert(*cell, level);
            if level > 0 {
                open.push_back(*cell);
            }
        }
        while let Some(cell) = open.pop_front() {
            let level = light[&cell];
            for (axis, way) in [(0, 1), (0, -1), (1, 1), (1, -1), (2, 1), (2, -1)] {
                let mut to = cell;
                to[axis] += way;
                let falls = sky && level == 15 && (axis, way) == (1, -1);
                let Some(cost) = cost(&to, falls) else {
                    continue;
                };
                let level = level.saturating_sub(cost);
                if level > light[&to] {
                    light.insert(to, level);
                    open.push_back(to);
                }
            }
        }
        light
    }
}

/// Says what the old game is like in the words of the new one.
pub fn show(world: &mut World, state: &mut State) {
    let game = world.resource::<Game>();
    let at = json!({
        "translation": game.fox.to_array(),
        "rotation": [0.0, 0.0, 0.0, 1.0],
        "scale": [1.0, 1.0, 1.0],
    });
    let fox = [("Fox", json!({"steps": game.steps})), ("Transform", at)];
    state.insert("fox", fox.map(|(k, v)| (k.to_owned(), v)).into());
    let [sky, lamps] = &game.light;
    for chunk in &game.chunks {
        let all = || cells(*chunk * 16, *chunk * 16 + 15).map(|(x, y, z)| [x, y, z]);
        let name = |cell: [i32; 3]| NAMES[game.blocks[&cell] as usize].to_owned();
        let level = |light: &Light, cell| light[&cell].to_string();
        let nothing = || all().map(|_| "0".to_owned());
        let parts: [(&str, Value); 5] = [
            ("block", State::cells(all().map(name))),
            ("orientation", State::cells(nothing())),
            ("part", State::cells(nothing())),
            ("block_light", State::cells(all().map(|c| level(lamps, c)))),
            ("sky_light", State::cells(all().map(|c| level(sky, c)))),
        ];
        let parts: Parts = parts.map(|(k, v)| (k.to_owned(), v)).into();
        state.insert(State::chunk("land", chunk.to_array()), parts);
    }
}
