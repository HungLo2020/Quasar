//! What grows on a terrain: grass, trees, stones. Where each plant is
//! follows from rules, so that only what was changed has to be kept.
use crate::changes::Squares;
use crate::grounds::{TerrainError, problem};
use crate::land::{Brush, Land};
use quasar_assets::AssetFiles;
use quasar_core::Noise;
use quasar_math::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

/// Most kinds of plants in a file.
pub const MAX_PLANTS: usize = 64;
/// Changes are kept in squares of so many units.
pub const PLANT_PATCH: f32 = 128.0;
/// How far a plant grows from nothing to its size, of the amount that there
/// is of its kind.
const GROWS: f32 = 0.15;

/// What a plant looks like.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlantShape {
    /// A tuft of blades.
    #[default]
    Grass,
    /// A tuft with a flower.
    Flower,
    Bush,
    /// A tree with a round crown.
    Tree,
    /// A tree with a pointed one.
    Pine,
    Stone,
    /// A `.gltf` or `.glb` file in the asset folder.
    Model(String),
}

/// One kind of plant and where it grows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlantKind {
    pub name: String,
    pub shape: PlantShape,
    /// Of the leaves, or what a model is multiplied with. White for one that
    /// stays as it is; built-in shapes have colors of their own then.
    pub color: [f32; 3],
    /// How many there are on 10 by 10 units, where it grows well.
    pub density: f32,
    /// The kinds of ground it grows on. Empty is all.
    pub grounds: Vec<String>,
    /// The lowest and highest place it grows at.
    pub height: [f32; 2],
    /// The flattest and steepest ground, in degrees.
    pub slope: [f32; 2],
    /// How large the smallest and the largest are. 1 is as modeled.
    pub size: [f32; 2],
    /// How much they keep together: 0 is even, 1 leaves large gaps.
    pub clumps: f32,
    /// How wide such a group is.
    pub clump_size: f32,
    /// How much it leans with the ground, from 0 to 1.
    pub lean: f32,
    /// How much wind moves it.
    pub wind: f32,
    /// How far away it is seen.
    pub distance: f32,
    pub shadows: bool,
    /// The radius and height of what one bumps into. 0 is nothing.
    pub trunk: [f32; 2],
}

impl Default for PlantKind {
    fn default() -> Self {
        Self {
            name: String::new(),
            shape: PlantShape::Grass,
            color: [1.0; 3],
            density: 10.0,
            grounds: Vec::new(),
            height: [-1e6, 1e6],
            slope: [0.0, 35.0],
            size: [0.7, 1.3],
            clumps: 0.0,
            clump_size: 25.0,
            lean: 0.0,
            wind: 1.0,
            distance: 80.0,
            shadows: false,
            trunk: [0.0; 2],
        }
    }
}

/// A file with kinds of plants.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlantKinds {
    pub format: u32,
    pub plants: Vec<PlantKind>,
}

impl Default for PlantKinds {
    /// Grass, a few flowers, bushes, trees and stones.
    fn default() -> Self {
        let kind = |name: &str, shape, density, distance| PlantKind {
            name: name.into(),
            shape,
            density,
            distance,
            grounds: vec!["grass".into()],
            ..PlantKind::default()
        };
        let solid = |radius, height, kind| PlantKind {
            trunk: [radius, height],
            shadows: true,
            wind: 0.4,
            ..kind
        };
        Self {
            format: 1,
            plants: vec![
                PlantKind {
                    lean: 1.0,
                    ..kind("grass", PlantShape::Grass, 320.0, 55.0)
                },
                PlantKind {
                    clumps: 0.7,
                    ..kind("flower", PlantShape::Flower, 12.0, 60.0)
                },
                PlantKind {
                    shadows: true,
                    clumps: 0.4,
                    ..kind("bush", PlantShape::Bush, 0.8, 160.0)
                },
                solid(
                    0.3,
                    5.0,
                    PlantKind {
                        clumps: 0.75,
                        clump_size: 60.0,
                        slope: [0.0, 28.0],
                        ..kind("tree", PlantShape::Tree, 0.9, 700.0)
                    },
                ),
                solid(
                    0.3,
                    6.0,
                    PlantKind {
                        clumps: 0.8,
                        clump_size: 90.0,
                        ..kind("pine", PlantShape::Pine, 0.9, 700.0)
                    },
                ),
                solid(
                    0.5,
                    0.7,
                    PlantKind {
                        grounds: Vec::new(),
                        slope: [0.0, 60.0],
                        size: [0.4, 1.8],
                        lean: 0.8,
                        wind: 0.0,
                        ..kind("stone", PlantShape::Stone, 0.25, 250.0)
                    },
                ),
            ],
        }
    }
}

impl PlantKinds {
    pub fn from_json(text: &str) -> Result<Self, TerrainError> {
        let kinds: Self = serde_json::from_str(text).map_err(|e| TerrainError(e.to_string()))?;
        if kinds.format != 1 {
            return problem(format!("format {} is newer than this Quasar", kinds.format));
        }
        if kinds.plants.len() > MAX_PLANTS {
            return problem(format!("there are more than {MAX_PLANTS} plants"));
        }
        for (i, p) in kinds.plants.iter().enumerate() {
            if p.name.is_empty() || kinds.find(&p.name) != Some(i) {
                return problem(format!("plant {} needs a name of its own", i + 1));
            }
            let numbers = [p.density, p.clumps, p.clump_size, p.lean, p.wind];
            let all = numbers.iter().chain(&p.color).chain(&p.height);
            let all = all.chain(&p.slope).chain(&p.size).chain(&p.trunk);
            if all.chain([&p.distance]).any(|v| !v.is_finite())
                || p.size[0] <= 0.0
                || p.size[1] < p.size[0]
            {
                return problem(format!("{}: its size must be above 0", p.name));
            }
            if !(0.0..=10_000.0).contains(&p.density) {
                return problem(format!("{}: its density must be 0 to 10000", p.name));
            }
        }
        Ok(kinds)
    }

    pub fn find(&self, name: &str) -> Option<usize> {
        self.plants.iter().position(|p| p.name == name)
    }
}

/// Which plant of a terrain it is. It stays the same as long as the rules
/// do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PlantId {
    /// Its place in the file of kinds.
    pub kind: u32,
    /// Whether it was put there, and not grown by the rules.
    pub added: bool,
    /// Its cell, or its place in thousandths if it was added.
    pub at: (i32, i32),
}

/// A plant that stands somewhere.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plant {
    pub id: PlantId,
    /// Where it comes out of the ground, from the terrain's middle.
    pub at: Vec3,
    pub turn: Quat,
    /// How large it is when it has grown.
    pub size: f32,
    /// How much there has to be of its kind for it to be there, from 0 to 1.
    pub from: f32,
    /// A number of its own from 0 to 1.
    pub own: f32,
}

impl Plant {
    /// How large it is while there is `amount` of its kind: 0 is not there.
    pub fn grown(&self, amount: f32) -> f32 {
        if self.id.added {
            return self.size;
        }
        let t = ((amount * (1.0 + GROWS) - self.from) / GROWS).clamp(0.0, 1.0);
        self.size * t * t * (3.0 - 2.0 * t)
    }
}

/// Plants that were taken away or put somewhere.
#[derive(Clone, Debug, Default, PartialEq)]
struct Patch {
    removed: BTreeSet<PlantId>,
    /// By id: which way it is turned, and its size.
    added: BTreeMap<PlantId, [f32; 2]>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: u32,
    /// By kind: cells, as `x z`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    removed: BTreeMap<String, Vec<String>>,
    /// By kind: `x z`, which way it is turned in degrees, and its size.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    added: BTreeMap<String, Vec<String>>,
}

/// All plants of a terrain. Copies are cheap.
#[derive(Clone, Debug)]
pub struct Plants {
    kinds: Arc<PlantKinds>,
    seed: u64,
    patches: BTreeMap<(i32, i32), Arc<Patch>>,
    amounts: Vec<f32>,
    changed: Vec<PlantSquare>,
    unsaved: BTreeSet<(i32, i32)>,
}

/// A square of ground, for plants of one kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlantSquare {
    pub kind: usize,
    pub from: [f32; 2],
    pub to: [f32; 2],
}

impl PlantSquare {
    pub fn touches(&self, other: &PlantSquare) -> bool {
        self.kind == other.kind
            && (0..2).all(|i| self.from[i] <= other.to[i] && other.from[i] <= self.to[i])
    }

    fn holds(&self, x: f32, z: f32) -> bool {
        (self.from[0]..self.to[0]).contains(&x) && (self.from[1]..self.to[1]).contains(&z)
    }
}

/// Four numbers from 0 to 1 that belong to a cell.
fn numbers(seed: u64, kind: usize, (x, z): (i32, i32)) -> [f32; 4] {
    let mut state = seed
        ^ (kind as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ u64::from(x as u32).wrapping_mul(0xd6e8_feb8_6659_fd93)
        ^ u64::from(z as u32).wrapping_mul(0xa076_1d64_78bd_642f);
    std::array::from_fn(|_| {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut v = state;
        v = (v ^ (v >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        v = (v ^ (v >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((v ^ (v >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    })
}

fn patch_of(x: f32, z: f32) -> (i32, i32) {
    let square = |v: f32| (v / PLANT_PATCH).floor() as i32;
    (square(x), square(z))
}

/// What the ground is like, asked once for each of its points.
struct Known<'a> {
    land: &'a Land,
    from: (i32, i32),
    wide: usize,
    heights: Vec<f32>,
    good: Vec<f32>,
}

impl<'a> Known<'a> {
    fn new(land: &'a Land, square: &PlantSquare) -> Self {
        let point = |v: f32| (v / land.spacing()).floor() as i32;
        let from = (point(square.from[0]) - 1, point(square.from[1]) - 1);
        let to = (point(square.to[0]) + 3, point(square.to[1]) + 3);
        let wide = (to.0 - from.0 + 1) as usize;
        let count = wide * (to.1 - from.1 + 1) as usize;
        Self {
            land,
            from,
            wide,
            heights: vec![f32::NAN; count],
            good: vec![f32::NAN; count],
        }
    }

    fn index(&self, i: i32, j: i32) -> usize {
        (j - self.from.1) as usize * self.wide + (i - self.from.0) as usize
    }

    fn point(&mut self, i: i32, j: i32) -> f32 {
        let at = self.index(i, j);
        if self.heights[at].is_nan() {
            self.heights[at] = self.land.point(i, j);
        }
        self.heights[at]
    }

    /// The same as [`Land::surface`].
    fn surface(&mut self, x: f32, z: f32) -> (f32, Vec3) {
        let spacing = self.land.spacing();
        let (x, z) = (x / spacing, z / spacing);
        let (i, j) = (x.floor() as i32, z.floor() as i32);
        let (u, v) = (x - x.floor(), z - z.floor());
        let near = self.point(i, j);
        let far = self.point(i + 1, j + 1);
        let (along_x, along_z) = if u > v {
            let side = self.point(i + 1, j);
            (side - near, far - side)
        } else {
            let side = self.point(i, j + 1);
            (far - side, side - near)
        };
        let normal = Vec3::new(-along_x, spacing, -along_z).normalize();
        (near + along_x * u + along_z * v, normal)
    }

    /// How much of the ground at a place is one of `grounds`.
    fn good(&mut self, grounds: &[usize], x: f32, z: f32) -> f32 {
        let spacing = self.land.spacing();
        let (i, j) = ((x / spacing).round() as i32, (z / spacing).round() as i32);
        let at = self.index(i, j);
        if self.good[at].is_nan() {
            let across = self.point(i + 1, j) - self.point(i - 1, j);
            let along = self.point(i, j + 1) - self.point(i, j - 1);
            let normal = Vec3::new(-across, 2.0 * spacing, -along).normalize();
            let height = self.point(i, j);
            let cover = self.land.whole_cover(i, j, height, normal);
            self.good[at] = grounds.iter().map(|g| cover[*g]).sum();
        }
        self.good[at]
    }
}

fn edge(range: [f32; 2], blend: f32, v: f32) -> f32 {
    let away = (range[0] - v).max(v - range[1]).max(0.0);
    (1.0 - away / blend).clamp(0.0, 1.0)
}

impl Plants {
    pub fn new(kinds: Arc<PlantKinds>, seed: u64) -> Self {
        Self {
            amounts: vec![1.0; kinds.plants.len()],
            kinds,
            seed,
            patches: BTreeMap::new(),
            changed: Vec::new(),
            unsaved: BTreeSet::new(),
        }
    }

    pub fn kinds(&self) -> &Arc<PlantKinds> {
        &self.kinds
    }

    pub fn kind(&self, id: PlantId) -> Option<&PlantKind> {
        self.kinds.plants.get(id.kind as usize)
    }

    /// How much there is of a kind, from 0 to 1. It grows and goes plant by
    /// plant.
    pub fn amount(&self, kind: usize) -> f32 {
        self.amounts.get(kind).copied().unwrap_or(0.0)
    }

    pub fn set_amount(&mut self, kind: usize, amount: f32) {
        if let Some(a) = self.amounts.get_mut(kind).filter(|_| amount.is_finite()) {
            *a = amount.clamp(0.0, 1.0);
        }
    }

    /// Whether any plant of a kind can be there: none is when there is
    /// nothing of it and nothing was planted.
    pub fn has_any(&self, kind: usize) -> bool {
        let added = |p: &Arc<Patch>| p.added.keys().any(|id| id.kind as usize == kind);
        self.amount(kind) > 0.0 || self.patches.values().any(added)
    }

    /// How much of a kind there is at a place: less where its ground is
    /// [not there yet](Land::amounts).
    pub fn amount_at(&self, land: &Land, kind: usize, x: f32, z: f32) -> f32 {
        self.amount(kind) * crate::patchy(self.ground_amount(land, kind), x, z)
    }

    /// How much there is of the ground that a kind grows on.
    pub fn ground_amount(&self, land: &Land, kind: usize) -> f32 {
        let grounds = self.grounds(land, kind);
        let Some(grounds) = grounds else { return 1.0 };
        let amounts = land.amounts();
        // The first ground is below all others and always there.
        let of = |g: &usize| if *g == 0 { 1.0 } else { amounts[*g] };
        grounds.iter().map(of).fold(0.0, f32::max)
    }

    /// `None` is every ground.
    fn grounds(&self, land: &Land, kind: usize) -> Option<Vec<usize>> {
        let names = &self.kinds.plants[kind].grounds;
        let find = |n: &String| land.grounds().find(n);
        (!names.is_empty()).then(|| names.iter().filter_map(find).collect())
    }

    /// The width of the cells that each have one plant of a kind at most.
    fn cell(&self, kind: usize) -> Option<f32> {
        let density = self.kinds.plants.get(kind)?.density;
        (density > 1e-4).then(|| (100.0 / density).sqrt())
    }

    /// Every plant of a kind in a square, whatever the amount: see
    /// [`Plant::grown`].
    pub fn in_square(&self, land: &Land, square: &PlantSquare) -> Vec<Plant> {
        let mut out = Vec::new();
        let kind = square.kind;
        let Some(rules) = self.kinds.plants.get(kind) else {
            return out;
        };
        let grounds = self.grounds(land, kind);
        let mut known = Known::new(land, square);
        if let Some(cell) = self.cell(kind) {
            let first = [0, 1].map(|i| (square.from[i] / cell).floor() as i32);
            let last = [0, 1].map(|i| (square.to[i] / cell).floor() as i32);
            for z in first[1]..=last[1] {
                for x in first[0]..=last[0] {
                    let numbers = numbers(self.seed, kind, (x, z));
                    let at = [
                        (x as f32 + numbers[0]) * cell,
                        (z as f32 + numbers[1]) * cell,
                    ];
                    if !square.holds(at[0], at[1]) {
                        continue;
                    }
                    let id = PlantId {
                        kind: kind as u32,
                        added: false,
                        at: (x, z),
                    };
                    let grown = self.grow(&mut known, rules, grounds.as_deref(), id, at, numbers);
                    out.extend(grown);
                }
            }
        }
        let (from, to) = (
            patch_of(square.from[0], square.from[1]),
            patch_of(square.to[0], square.to[1]),
        );
        for z in from.1..=to.1 {
            for x in from.0..=to.0 {
                let added = self.patches.get(&(x, z)).into_iter().flat_map(|p| &p.added);
                for (id, [turn, size]) in added.filter(|(id, _)| id.kind == kind as u32) {
                    let [x, z] = place(*id);
                    if square.holds(x, z) && land.height(x, z).is_some() {
                        let (height, normal) = known.surface(x, z);
                        out.push(self.stand(rules, *id, [x, height, z], normal, *turn, *size));
                    }
                }
            }
        }
        out
    }

    fn stand(
        &self,
        rules: &PlantKind,
        id: PlantId,
        at: [f32; 3],
        normal: Vec3,
        turn: f32,
        size: f32,
    ) -> Plant {
        let lean = Quat::from_rotation_arc(
            Vec3::Y,
            Vec3::Y.lerp(normal, rules.lean.clamp(0.0, 1.0)).normalize(),
        );
        Plant {
            id,
            at: Vec3::from_array(at),
            turn: lean * Quat::from_rotation_y(turn),
            size,
            from: 0.0,
            own: numbers(self.seed ^ 1, id.kind as usize, id.at)[0],
        }
    }

    /// The plant of a cell, if the rules let one grow there and nobody took
    /// it away.
    fn grow(
        &self,
        known: &mut Known<'_>,
        rules: &PlantKind,
        grounds: Option<&[usize]>,
        id: PlantId,
        [x, z]: [f32; 2],
        numbers: [f32; 4],
    ) -> Option<Plant> {
        let patch = self.patches.get(&patch_of(x, z));
        if patch.is_some_and(|p| p.removed.contains(&id)) {
            return None;
        }
        // What is cheap comes first.
        let mut chance = 1.0;
        if rules.clumps > 0.0 {
            let noise = Noise::new(self.seed ^ u64::from(id.kind));
            let size = rules.clump_size.max(0.1);
            let a = noise.perlin2(x / size, z / size);
            let b = noise.perlin2(x / size * 2.7 + 9.0, z / size * 2.7);
            let level = 0.5 + a * 0.75 + b * 0.35;
            let clumps = rules.clumps.min(1.0);
            chance = ((level - clumps * 0.62) / 0.18 + (1.0 - clumps)).clamp(0.0, 1.0);
        }
        let draw = numbers[2];
        if chance <= draw {
            return None;
        }
        let (height, normal) = known.surface(x, z);
        let slope = normal.y.clamp(-1.0, 1.0).acos().to_degrees();
        chance *= edge(rules.height, 3.0, height) * edge(rules.slope, 5.0, slope);
        if chance <= draw {
            return None;
        }
        if let Some(grounds) = grounds {
            // None where there is only a bit of it.
            chance *= ((known.good(grounds, x, z) - 0.35) / 0.4).clamp(0.0, 1.0);
        }
        if chance <= draw || known.land.height(x, z).is_none() {
            return None;
        }
        let size = rules.size[0] + (rules.size[1] - rules.size[0]) * numbers[3];
        let turn = numbers[3] * 977.0 % std::f32::consts::TAU;
        let mut plant = self.stand(rules, id, [x, height, z], normal, turn, size);
        plant.from = draw / chance;
        Some(plant)
    }

    /// The plant with an id, whatever the amount.
    pub fn get(&self, land: &Land, id: PlantId) -> Option<Plant> {
        let [x, z] = self.place_of(id)?;
        let square = around(id.kind as usize, x, z, 1e-3);
        self.in_square(land, &square)
            .into_iter()
            .find(|p| p.id == id)
    }

    fn place_of(&self, id: PlantId) -> Option<[f32; 2]> {
        if id.added {
            return Some(place(id));
        }
        let cell = self.cell(id.kind as usize)?;
        let numbers = numbers(self.seed, id.kind as usize, id.at);
        Some([
            (id.at.0 as f32 + numbers[0]) * cell,
            (id.at.1 as f32 + numbers[1]) * cell,
        ])
    }

    /// The plants of some kinds whose foot is at most `radius` from a place
    /// and which are there now, the nearest first.
    pub fn near(&self, land: &Land, at: Vec3, radius: f32, kind: Option<usize>) -> Vec<Plant> {
        let mut out = Vec::new();
        let kinds = 0..self.kinds.plants.len();
        for k in kinds.filter(|k| kind.is_none_or(|kind| kind == *k)) {
            let square = around(k, at.x, at.z, radius);
            out.extend(self.in_square(land, &square).into_iter().filter(|p| {
                (p.at - at).length() <= radius
                    && p.grown(self.amount_at(land, k, p.at.x, p.at.z)) > p.size * 0.05
            }));
        }
        out.sort_by(|a, b| {
            let away = |p: &Plant| (p.at - at).length_squared();
            away(a).total_cmp(&away(b)).then(a.id.cmp(&b.id))
        });
        out
    }

    /// The trunks that are there now in a square, each with its radius and
    /// height. What has only begun to grow has none yet.
    pub fn trunks(&self, land: &Land, from: [f32; 2], to: [f32; 2]) -> Vec<(Plant, [f32; 2])> {
        let mut out = Vec::new();
        for (kind, rules) in self.kinds.plants.iter().enumerate() {
            if rules.trunk[0] <= 0.0 || rules.trunk[1] <= 0.0 || !self.has_any(kind) {
                continue;
            }
            for plant in self.in_square(land, &PlantSquare { kind, from, to }) {
                let size = plant.grown(self.amount_at(land, kind, plant.at.x, plant.at.z));
                if size >= rules.size[0] * 0.3 {
                    out.push((plant, rules.trunk.map(|v| v * size)));
                }
            }
        }
        out
    }

    /// The first trunk that a ray hits, and how far away.
    pub fn cast_ray(
        &self,
        land: &Land,
        origin: Vec3,
        direction: Vec3,
        furthest: f32,
    ) -> Option<(Plant, f32)> {
        let along = direction.try_normalize()?;
        let furthest = furthest.min(1000.0);
        let mut best: Option<(Plant, f32)> = None;
        for (k, kind) in self.kinds.plants.iter().enumerate() {
            let [radius, height] = kind.trunk.map(|v| v * kind.size[1]);
            if radius <= 0.0 || height <= 0.0 {
                continue;
            }
            let mut from = 0.0;
            // Piece by piece, so that a near hit asks little.
            while from < best.map_or(furthest, |(_, d)| d) {
                let to = (from + 16.0).min(furthest);
                let (a, b) = (origin + along * from, origin + along * to);
                let square = PlantSquare {
                    kind: k,
                    from: [a.x.min(b.x) - radius, a.z.min(b.z) - radius],
                    to: [a.x.max(b.x) + radius, a.z.max(b.z) + radius],
                };
                for plant in self.in_square(land, &square) {
                    let size = plant.grown(self.amount_at(land, k, plant.at.x, plant.at.z));
                    let hit = trunk_hit(&plant, kind.trunk.map(|v| v * size), origin, along);
                    if let Some(t) = hit.filter(|t| *t <= furthest)
                        && best.is_none_or(|(_, d)| t < d)
                    {
                        best = Some((plant, t));
                    }
                }
                from = to;
            }
        }
        best
    }

    fn change(&mut self, kind: usize, [x, z]: [f32; 2]) -> &mut Patch {
        let at = patch_of(x, z);
        self.unsaved.insert(at);
        self.changed.push(around(kind, x, z, 0.0));
        Arc::make_mut(self.patches.entry(at).or_default())
    }

    /// Takes a plant away, for good. Returns whether there could be one.
    pub fn remove(&mut self, id: PlantId) -> bool {
        let Some(at) = self.place_of(id) else {
            return false;
        };
        let patch = self.change(id.kind as usize, at);
        if id.added {
            patch.added.remove(&id).is_some()
        } else {
            patch.removed.insert(id)
        }
    }

    /// Puts a plant somewhere, turned by some radians.
    pub fn add(&mut self, kind: usize, [x, z]: [f32; 2], turn: f32, size: f32) -> Option<PlantId> {
        let fits = [x, z, turn, size].iter().all(|v| v.is_finite()) && size > 0.0;
        if !fits || kind >= self.kinds.plants.len() || x.abs().max(z.abs()) > 2e6 {
            return None;
        }
        let thousandths = |v: f32| (f64::from(v) * 1000.0).round() as i32;
        let id = PlantId {
            kind: kind as u32,
            added: true,
            at: (thousandths(x), thousandths(z)),
        };
        self.change(kind, place(id)).added.insert(id, [turn, size]);
        Some(id)
    }

    /// Takes away all plants under a brush, or those of one kind.
    pub fn clear(&mut self, land: &Land, brush: &Brush, kind: Option<usize>) -> usize {
        let [x, z] = brush.at;
        let mut gone = 0;
        for k in 0..self.kinds.plants.len() {
            if kind.is_some_and(|kind| kind != k) || brush.radius.is_nan() {
                continue;
            }
            let square = around(k, x, z, brush.radius.min(500.0));
            for plant in self.in_square(land, &square) {
                if (plant.at.x - x).hypot(plant.at.z - z) <= brush.radius {
                    self.remove(plant.id);
                    gone += 1;
                }
            }
        }
        gone
    }

    /// Plants more of a kind under a brush, wherever it is less dense than
    /// `share` of the kind's own density, whatever the rules say.
    pub fn sow(&mut self, land: &Land, brush: &Brush, kind: usize, share: f32) -> usize {
        let Some(cell) = self.cell(kind) else {
            return 0;
        };
        let [x, z] = brush.at;
        let radius = brush.radius.min(200.0);
        let cell = cell / share.clamp(0.01, 4.0).sqrt();
        let square = around(kind, x, z, radius + cell);
        let mut there: Vec<Vec3> = self.in_square(land, &square).iter().map(|p| p.at).collect();
        let [least, most] = self.kinds.plants[kind].size;
        let first = [x, z].map(|v| ((v - radius) / cell).floor() as i32);
        let last = [x, z].map(|v| ((v + radius) / cell).floor() as i32);
        let mut sown = 0;
        for j in first[1]..=last[1] {
            for i in first[0]..=last[0] {
                let n = numbers(self.seed ^ 0x50, kind, (i, j));
                let at = [(i as f32 + n[0]) * cell, (j as f32 + n[1]) * cell];
                let free = |p: &Vec3| (p.x - at[0]).hypot(p.z - at[1]) > cell * 0.55;
                if (at[0] - x).hypot(at[1] - z) > radius
                    || land.height(at[0], at[1]).is_none()
                    || !there.iter().all(free)
                {
                    continue;
                }
                let turn = n[2] * std::f32::consts::TAU;
                if self
                    .add(kind, at, turn, least + (most - least) * n[3])
                    .is_some()
                {
                    there.push(Vec3::new(at[0], 0.0, at[1]));
                    sown += 1;
                }
            }
        }
        sown
    }

    /// Where it changed since this was last called.
    pub fn take_changed(&mut self) -> Vec<PlantSquare> {
        std::mem::take(&mut self.changed)
    }

    pub fn has_changed(&self) -> bool {
        !self.changed.is_empty()
    }

    pub fn has_unsaved(&self) -> bool {
        !self.unsaved.is_empty()
    }

    /// The squares of changes that were not saved yet.
    pub fn unsaved(&self) -> &BTreeSet<(i32, i32)> {
        &self.unsaved
    }

    /// Puts squares that were saved over what is here. They count as
    /// changes that were made just now. Returns what could not be used.
    pub fn restore(&mut self, squares: &Squares) -> Vec<String> {
        let mut with = self.clone();
        let mut problems = Vec::new();
        for (at, square) in &squares.0 {
            match with.read_json(*at, &square.to_string()) {
                Ok(()) => drop(self.unsaved.insert(*at)),
                Err(e) => problems.push(format!("{} {}: {e}", at.0, at.1)),
            }
        }
        self.set_changes(&with);
        problems
    }

    pub fn take_unsaved(&mut self) -> BTreeSet<(i32, i32)> {
        std::mem::take(&mut self.unsaved)
    }

    /// One square of changes as a readable file, or `None` without any.
    pub fn to_json(&self, at: (i32, i32)) -> Option<String> {
        let patch = self.patches.get(&at)?;
        let mut file = File {
            format: 1,
            removed: BTreeMap::new(),
            added: BTreeMap::new(),
        };
        let name = |id: &PlantId| Some(self.kind(*id)?.name.clone());
        for id in &patch.removed {
            if let Some(name) = name(id) {
                let line = format!("{} {}", id.at.0, id.at.1);
                file.removed.entry(name).or_default().push(line);
            }
        }
        for (id, [turn, size]) in &patch.added {
            if let Some(name) = name(id) {
                let [x, z] = [id.at.0, id.at.1].map(|v| f64::from(v) / 1000.0);
                let line = format!("{x} {z} {:.1} {size:.3}", turn.to_degrees());
                file.added.entry(name).or_default().push(line);
            }
        }
        (!file.removed.is_empty() || !file.added.is_empty()).then(|| {
            let mut text = serde_json::to_string_pretty(&file).expect("plain data");
            text.push('\n');
            text
        })
    }

    /// Reads one square of changes. Plants of kinds that are gone are left
    /// out.
    pub fn read_json(&mut self, at: (i32, i32), text: &str) -> Result<(), TerrainError> {
        let file: File = serde_json::from_str(text).map_err(|e| TerrainError(e.to_string()))?;
        if file.format != 1 {
            return problem(format!("format {} is newer than this Quasar", file.format));
        }
        let numbers = |line: &String, count: usize| -> Result<Vec<f64>, TerrainError> {
            let all: Option<Vec<f64>> = line.split_whitespace().map(|w| w.parse().ok()).collect();
            match all.filter(|v| v.len() == count && v.iter().all(|v| v.is_finite())) {
                Some(all) => Ok(all),
                None => problem(format!("'{line}' should be {count} numbers")),
            }
        };
        let mut patch = Patch::default();
        for (name, lines) in &file.removed {
            for line in lines {
                let v = numbers(line, 2)?;
                if let Some(kind) = self.kinds.find(name) {
                    patch.removed.insert(PlantId {
                        kind: kind as u32,
                        added: false,
                        at: (v[0] as i32, v[1] as i32),
                    });
                }
            }
        }
        for (name, lines) in &file.added {
            for line in lines {
                let v = numbers(line, 4)?;
                if let Some(kind) = self.kinds.find(name) {
                    let id = PlantId {
                        kind: kind as u32,
                        added: true,
                        at: (
                            (v[0] * 1000.0).round() as i32,
                            (v[1] * 1000.0).round() as i32,
                        ),
                    };
                    let turn = (v[2] as f32).to_radians();
                    patch.added.insert(id, [turn, (v[3] as f32).max(1e-3)]);
                }
            }
        }
        self.patches.insert(at, Arc::new(patch));
        Ok(())
    }

    /// The squares that have changes.
    pub fn patches(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.patches.keys().copied()
    }

    /// Whether a square of changes is the same in both.
    pub fn is_same(&self, other: &Self, at: (i32, i32)) -> bool {
        self.patches.get(&at) == other.patches.get(&at)
    }

    /// Puts the changes of others in place of those here.
    pub fn set_changes(&mut self, other: &Plants) {
        let all: BTreeSet<_> = self.patches().chain(other.patches()).collect();
        let kinds = self.kinds.plants.len();
        for at in all {
            let (old, new) = (self.patches.get(&at), other.patches.get(&at));
            if old == new {
                continue;
            }
            let (x, z) = (at.0 as f32 * PLANT_PATCH, at.1 as f32 * PLANT_PATCH);
            self.changed.extend((0..kinds).map(|kind| PlantSquare {
                kind,
                from: [x, z],
                to: [x + PLANT_PATCH, z + PLANT_PATCH],
            }));
            match new.cloned() {
                Some(new) => self.patches.insert(at, new),
                None => self.patches.remove(&at),
            };
        }
    }

    /// Takes the changes of a square away.
    pub fn forget(&mut self, at: (i32, i32)) {
        self.patches.remove(&at);
    }

    /// Reads all squares of a folder or a file of [`Squares`](crate::Squares),
    /// which need not be there, over what is here. Returns what could not be used.
    pub fn load(&mut self, files: &AssetFiles, path: &str) -> Vec<String> {
        let mut problems = Vec::new();
        for (at, name, text) in crate::changes::texts(files, path) {
            if let Err(e) = text.and_then(|text| self.read_json(at, &text)) {
                problems.push(format!("{name}: {e}"));
            }
        }
        problems.sort();
        problems
    }

    /// Writes the squares `which` into a folder, each in a file of its own,
    /// or into a file of [`Squares`](crate::Squares).
    pub fn save(&self, folder: &Path, which: &BTreeSet<(i32, i32)>) -> std::io::Result<()> {
        crate::changes::write(folder, which, |at| self.to_json(at))
    }
}

fn place(id: PlantId) -> [f32; 2] {
    [id.at.0, id.at.1].map(|v| (f64::from(v) / 1000.0) as f32)
}

fn around(kind: usize, x: f32, z: f32, radius: f32) -> PlantSquare {
    let past = radius.max(x.abs().max(z.abs()) * 1e-6 + 1e-4);
    PlantSquare {
        kind,
        from: [x - past, z - past],
        to: [x + past, z + past],
    }
}

/// How far along a ray it meets an upright trunk.
fn trunk_hit(plant: &Plant, [radius, height]: [f32; 2], origin: Vec3, along: Vec3) -> Option<f32> {
    if radius <= 0.0 {
        return None;
    }
    let back = plant.turn.inverse();
    let (o, d) = (back * (origin - plant.at), back * along);
    let (a, b) = (d.x * d.x + d.z * d.z, o.x * d.x + o.z * d.z);
    let c = o.x * o.x + o.z * o.z - radius * radius;
    if a > 1e-9 {
        let under = b * b - a * c;
        if under >= 0.0 {
            let t = (-b - under.sqrt()) / a;
            if t >= 0.0 && (0.0..=height).contains(&(o.y + d.y * t)) {
                return Some(t);
            }
        }
    }
    // From above.
    let t = (height - o.y) / d.y;
    let p = o + d * t;
    (d.y < 0.0 && t >= 0.0 && p.x.hypot(p.z) <= radius).then_some(t)
}
