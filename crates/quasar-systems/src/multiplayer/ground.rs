//! Blocks, tiles and landscapes that were changed: everyone makes the ground itself, and
//! gets only what is different.
use super::host::Root;
use quasar_components::GlobalTransform;
#[cfg(feature = "voxel")]
use quasar_components::Resting;
use quasar_core::{FxHashMap, FxHashSet};
use quasar_ecs::prelude::*;
#[cfg(feature = "voxel")]
use quasar_ecs::query::Allow;
use quasar_math::{DVec3, Vec3};

/// Where something in the ground is: a chunk of blocks or tiles.
type Chunk = [i32; 3];

/// What the players were told about the ground (at the host).
#[derive(Default)]
pub struct Grounds {
    of: FxHashMap<NetworkId, Ground>,
}

struct Ground {
    entity: Entity,
    root: NetworkId,
    at: GlobalTransform,
    kind: Kind,
}

enum Kind {
    #[cfg(feature = "voxel")]
    Blocks(blocks::Told),
    #[cfg(feature = "tilemap")]
    Map(tiles::Map),
    #[cfg(feature = "tilemap")]
    Tiles(tiles::Chunks),
    #[cfg(feature = "terrain")]
    Land(land::Told),
}

/// What one player knows of one ground.
#[derive(Default)]
pub struct Known {
    chunks: FxHashMap<Chunk, u64>,
}

/// So near, in chunks, everything is told before someone starts to play.
const NEAR: i32 = 4;
/// So many chunks are told to a player in one tick.
const AT_ONCE: usize = 24;

/// Texts for a player, and whether all that is near has been told.
pub struct News {
    pub texts: Vec<(NetworkId, String)>,
    pub is_there: bool,
}

impl Grounds {
    pub fn clear(&mut self) {
        self.of.clear();
    }

    /// Looks for what changed since the last tick.
    pub fn look(&mut self, world: &mut World, roots: &[Root], tick: u32) {
        let mut there = FxHashSet::default();
        for root in roots {
            for (entity, id) in &root.all {
                let is_same = self.of.get(id).is_some_and(|g| g.entity == *entity);
                if !is_same {
                    self.of.remove(id);
                }
                let old = self.of.remove(id).map(|g| g.kind);
                let Some(kind) = look_at(world, *entity, old, tick) else {
                    continue;
                };
                let at = world.get::<GlobalTransform>(*entity);
                let ground = Ground {
                    entity: *entity,
                    root: root.id,
                    at: at.copied().unwrap_or_default(),
                    kind,
                };
                self.of.insert(*id, ground);
                there.insert(*id);
            }
        }
        self.of.retain(|id, _| there.contains(id));
    }

    /// What a player who has `roots` and stands at `eye` is to be told.
    pub fn tell(
        &self,
        world: &World,
        known: &mut FxHashMap<NetworkId, Known>,
        roots: &FxHashSet<NetworkId>,
        eye: Option<Vec3>,
    ) -> News {
        let _ = world;
        let mut news = News {
            texts: Vec::new(),
            is_there: true,
        };
        known.retain(|id, _| self.of.get(id).is_some_and(|g| roots.contains(&g.root)));
        for (id, ground) in self.of.iter().filter(|(_, g)| roots.contains(&g.root)) {
            let known = known.entry(*id).or_default();
            let mut texts = Vec::new();
            #[allow(unreachable_patterns)]
            let is_there = match &ground.kind {
                #[cfg(feature = "voxel")]
                Kind::Blocks(told) => {
                    let voxels = world.get::<crate::voxel::Voxels>(ground.entity);
                    let eye = eye.map(|eye| {
                        let cell = crate::voxel::cell_at(&ground.at, eye);
                        cell.map(|v| v.div_euclid(16)).to_array()
                    });
                    voxels.is_none_or(|v| told.tell(v, known, eye, &mut texts))
                }
                #[cfg(feature = "tilemap")]
                Kind::Map(map) => {
                    map.tell(world, ground.entity, known, &mut texts);
                    true
                }
                #[cfg(feature = "tilemap")]
                Kind::Tiles(tiles) => {
                    let eye =
                        eye.and_then(|eye| tiles::chunk_at(world, ground.entity, &ground.at, eye));
                    tiles.tell(known, eye, &mut texts)
                }
                #[cfg(feature = "terrain")]
                Kind::Land(told) => {
                    let eye = eye.map(|eye| crate::terrain::TerrainLand::inside(&ground.at, eye));
                    told.tell(known, eye, &mut texts)
                }
                _ => true,
            };
            news.is_there &= is_there;
            news.texts.extend(texts.into_iter().map(|t| (*id, t)));
        }
        news
    }
}

fn look_at(world: &mut World, entity: Entity, old: Option<Kind>, tick: u32) -> Option<Kind> {
    let _ = (&old, tick);
    #[cfg(feature = "voxel")]
    if let Some(voxels) = world.get::<crate::voxel::Voxels>(entity) {
        let mut told = match old {
            Some(Kind::Blocks(told)) => told,
            _ => blocks::Told::default(),
        };
        told.look(voxels);
        return Some(Kind::Blocks(told));
    }
    #[cfg(feature = "tilemap")]
    if world
        .get::<crate::tilemap::TileWorldState>(entity)
        .is_some()
    {
        let mut chunks = match old {
            Some(Kind::Tiles(chunks)) => chunks,
            _ => tiles::Chunks::default(),
        };
        chunks.look(world, entity, tick);
        return Some(Kind::Tiles(chunks));
    } else if let Some(grid) = world.get::<crate::tilemap::TileGrid>(entity) {
        let mut map = match old {
            Some(Kind::Map(map)) => map,
            _ => tiles::Map::new(grid),
        };
        map.look(grid);
        return Some(Kind::Map(map));
    }
    #[cfg(feature = "terrain")]
    if world.get::<crate::terrain::TerrainLand>(entity).is_some() {
        let mut told = match old {
            Some(Kind::Land(told)) => told,
            _ => land::Told::default(),
        };
        told.look(world, entity, tick);
        return Some(Kind::Land(told));
    }
    let _ = (world, entity);
    None
}

/// The nearest of `chunks` first, and whether those that are near all fit.
fn nearest(mut chunks: Vec<Chunk>, eye: Option<Chunk>) -> (Vec<Chunk>, bool) {
    let away = |c: &Chunk| {
        let eye = eye.unwrap_or(*c);
        let off = |i: usize| (i64::from(c[i]) - i64::from(eye[i])).abs();
        off(0).max(off(1)).max(off(2))
    };
    chunks.sort_by_key(|c| (away(c), *c));
    let left = chunks.split_off(chunks.len().min(AT_ONCE));
    let is_there = left.first().is_none_or(|c| away(c) > i64::from(NEAR));
    (chunks, is_there)
}

/// What the host said about ground that isn't there yet (at one who joined).
#[derive(Component)]
struct Waiting(Vec<String>);

/// Makes what the host said about the ground of `entity`.
pub fn change(world: &mut World, entity: Entity, changes: String) {
    if let Some(mut waiting) = world.get_mut::<Waiting>(entity) {
        waiting.0.push(changes);
    } else {
        world.entity_mut(entity).insert(Waiting(vec![changes]));
    }
}

/// Goes on with what could not be done before.
pub fn catch_up(world: &mut World) {
    let mut all = world.query::<(Entity, &mut Waiting)>();
    let mut all: Vec<(Entity, Vec<String>)> = all
        .iter_mut(world)
        .map(|(e, mut w)| (e, std::mem::take(&mut w.0)))
        .collect();
    for (entity, texts) in &mut all {
        let done = apply(world, *entity, texts);
        if done {
            world.entity_mut(*entity).remove::<Waiting>();
        } else if let Some(mut waiting) = world.get_mut::<Waiting>(*entity) {
            waiting.0 = std::mem::take(texts);
        }
    }
}

fn apply(world: &mut World, entity: Entity, texts: &[String]) -> bool {
    let complain = |done: Result<(), String>| {
        if let Err(e) = done {
            eprintln!("multiplayer: the ground is not like the host's: {e}");
        }
    };
    let _ = (&texts, &complain);
    #[cfg(feature = "voxel")]
    if world.get::<crate::voxel::VoxelWorld>(entity).is_some() {
        let Some(mut voxels) = world.get_mut::<crate::voxel::Voxels>(entity) else {
            return false;
        };
        for text in texts {
            let changes = crate::voxel::VoxelChanges::from_json(text);
            complain(changes.and_then(|c| voxels.apply_changes(&c)));
        }
        return true;
    }
    #[cfg(feature = "tilemap")]
    if world.get::<crate::tilemap::TileMap>(entity).is_some() {
        return tiles::apply(world, entity, texts, complain);
    }
    #[cfg(feature = "terrain")]
    if world.get::<quasar_components::Terrain>(entity).is_some() {
        return land::apply(world, entity, texts, complain);
    }
    let _ = (world, entity);
    true
}

/// Where someone is, in the numbers of the host.
pub fn eye(world: &World, level: quasar_components::InLevel, place: DVec3) -> Vec3 {
    let origins = world.get_resource::<quasar_components::Origins>();
    origins.map_or(place.as_vec3(), |o| o.to_local(level, place))
}

/// Whoever sees a ship sees what breaks off it.
#[cfg(feature = "voxel")]
pub fn share_pieces(
    split: On<crate::voxel::VoxelSplit>,
    shared: Query<&super::Shared, Allow<Resting>>,
    above: Query<&ChildOf, Allow<Resting>>,
    mut commands: Commands,
) {
    let mut whole = std::iter::once(split.from).chain(above.iter_ancestors(split.from));
    if let Some(shared) = whole.find_map(|e| shared.get(e).ok()) {
        commands.entity(split.piece).try_insert(shared.clone());
    }
}

#[cfg(feature = "voxel")]
mod blocks {
    use super::*;
    use crate::voxel::Voxels;
    use quasar_math::IVec3;
    use quasar_voxel::Cube16;
    use std::collections::BTreeMap;

    type Cells = quasar_voxel::Chunk<Cube16>;

    /// The chunks someone built in, as they were last told.
    #[derive(Default)]
    pub struct Told {
        version: Option<u64>,
        chunks: FxHashMap<Chunk, Cells>,
        /// What changed in this tick, for those who know the rest.
        news: BTreeMap<Chunk, String>,
    }

    impl Told {
        pub fn look(&mut self, voxels: &Voxels) {
            self.news.clear();
            let version = voxels.version();
            if self.version == Some(version) {
                return;
            }
            let volume = voxels.volume();
            let since = self.version.and_then(|v| voxels.changed_since(v));
            let changed: Vec<IVec3> = match since {
                Some(changed) => changed.collect(),
                None => volume.edited_chunks(),
            };
            self.version = Some(version);
            for at in changed {
                let Some(now) = volume.chunk(at).filter(|c| c.is_edited()) else {
                    continue;
                };
                let before = self.chunks.insert(at.to_array(), now.clone());
                if let Some(before) = before
                    && before.revision() != now.revision()
                {
                    let changes = voxels.difference(at, Some(&before));
                    if !changes.is_empty() {
                        let text = serde_json::to_string(&changes).expect("plain data");
                        self.news.insert(at.to_array(), text);
                    }
                }
            }
        }

        pub fn tell(
            &self,
            voxels: &Voxels,
            known: &mut Known,
            eye: Option<Chunk>,
            texts: &mut Vec<String>,
        ) -> bool {
            let news = self.news.iter();
            let news = news.filter(|(at, _)| known.chunks.contains_key(*at));
            texts.extend(news.map(|(_, text)| text.clone()));
            if known.chunks.len() == self.chunks.len() {
                return true;
            }
            let new = self
                .chunks
                .keys()
                .filter(|c| !known.chunks.contains_key(*c));
            let (new, is_there) = nearest(new.copied().collect(), eye);
            for at in new {
                let changes = voxels.difference(IVec3::from(at), None);
                texts.push(serde_json::to_string(&changes).expect("plain data"));
                known.chunks.insert(at, 0);
            }
            is_there
        }
    }
}

#[cfg(feature = "tilemap")]
mod tiles {
    use super::*;
    use crate::tilemap::world::write_chunks;
    use crate::tilemap::{Grid, GridChanges, TileChunk, TileGrid, TileMap, TileWorldState};
    use std::collections::BTreeMap;

    /// A map as it was last told.
    pub struct Map {
        id: u64,
        told: Grid,
        news: Option<String>,
    }

    impl Map {
        pub fn new(grid: &TileGrid) -> Self {
            Self {
                id: grid.id(),
                told: Grid::clone(grid),
                news: None,
            }
        }

        pub fn look(&mut self, grid: &TileGrid) {
            self.news = None;
            if self.id != grid.id() {
                *self = Self::new(grid);
            }
            let version = |g: &Grid| (g.version(), g.liquid_version());
            if version(&self.told) != version(grid) {
                let changes = grid.changes_since(&self.told);
                self.told = Grid::clone(grid);
                if !changes.is_empty() {
                    self.news = serde_json::to_string(&changes).ok();
                }
            }
        }

        pub fn tell(
            &self,
            world: &World,
            entity: Entity,
            known: &mut Known,
            texts: &mut Vec<String>,
        ) {
            let old = known.chunks.insert([0; 3], self.id);
            if old == Some(self.id) {
                texts.extend(self.news.clone());
            } else if let Some(grid) = world.get::<TileGrid>(entity) {
                let changes = grid.changes();
                if !changes.is_empty() {
                    texts.extend(serde_json::to_string(&changes));
                }
            }
        }
    }

    /// The chunks of a big world that someone changed.
    #[derive(Default)]
    pub struct Chunks {
        version: Option<(u64, u64)>,
        all: BTreeMap<(i32, i32), (TileChunk, u64)>,
    }

    /// Water flows in every tick, but it is told less often.
    const EVERY: u32 = 4;
    /// Beyond this many chunks nobody hears how the water flows.
    const FAR: i64 = 8;

    impl Chunks {
        pub fn look(&mut self, world: &mut World, entity: Entity, tick: u32) {
            if self.version.is_some() && !tick.is_multiple_of(EVERY) {
                return;
            }
            let mut both = world.query::<(&mut TileGrid, &mut TileWorldState)>();
            let Ok((mut grid, mut state)) = both.get_mut(world, entity) else {
                return;
            };
            let version = Some((grid.version(), grid.liquid_version()));
            if self.version != version {
                self.version = version;
                let changed = state.changed(grid.bypass_change_detection());
                self.all = changed.unwrap_or_default();
            }
        }

        pub fn tell(&self, known: &mut Known, eye: Option<Chunk>, texts: &mut Vec<String>) -> bool {
            let away = |x: i32, y: i32| {
                let eye = eye.unwrap_or([x, y, 0]);
                let off = |a: i32, b: i32| (i64::from(a) - i64::from(b)).abs();
                off(x, eye[0]).max(off(y, eye[1]))
            };
            let new = self.all.iter().filter(|((x, y), (_, number))| {
                let told = known.chunks.get(&[*x, *y, 0]);
                told.is_none_or(|told| told != number && away(*x, *y) <= FAR)
            });
            let (new, is_there) = nearest(new.map(|((x, y), _)| [*x, *y, 0]).collect(), eye);
            let mut chunks = Vec::with_capacity(new.len());
            for at in new {
                let (chunk, number) = &self.all[&(at[0], at[1])];
                known.chunks.insert(at, *number);
                chunks.push(((at[0], at[1]), chunk.clone()));
            }
            if !chunks.is_empty() {
                texts.extend(write_chunks(&chunks));
            }
            is_there
        }
    }

    pub fn chunk_at(
        world: &World,
        entity: Entity,
        at: &GlobalTransform,
        eye: Vec3,
    ) -> Option<Chunk> {
        let grid = world.get::<TileGrid>(entity)?;
        let (x, y) = grid.tile_at(world.get::<TileMap>(entity)?, at, eye);
        let size = quasar_tilemap::CHUNK_SIZE;
        Some([x.div_euclid(size), y.div_euclid(size), 0])
    }

    pub fn apply(
        world: &mut World,
        entity: Entity,
        texts: &[String],
        complain: impl Fn(Result<(), String>),
    ) -> bool {
        let is_big = world.get::<crate::tilemap::TileWorld>(entity).is_some();
        let mut both = world.query::<(&mut TileGrid, Option<&mut TileWorldState>)>();
        let Ok((mut grid, state)) = both.get_mut(world, entity) else {
            return false;
        };
        match state {
            Some(mut state) => {
                for text in texts {
                    complain(state.put(&mut grid, text));
                }
            }
            None if is_big => return false,
            None => {
                for text in texts {
                    match serde_json::from_str::<GridChanges>(text) {
                        Ok(changes) => {
                            grid.apply_changes(&changes);
                        }
                        Err(e) => complain(Err(e.to_string())),
                    }
                }
            }
        }
        true
    }
}

#[cfg(feature = "terrain")]
mod land {
    use super::*;
    use crate::foliage::{Foliage, TerrainPlants};
    use crate::terrain::TerrainLand;
    use quasar_terrain::{Changes, PATCH, PLANT_PATCH, Plants, Squares};
    use serde::{Deserialize, Serialize};
    use std::collections::{BTreeMap, BTreeSet};

    /// A square is told whole, so while someone digs it is told less often.
    const EVERY: u32 = 4;
    /// What a square is told as that is as it was made.
    const NOTHING: &str = "{\"format\":1}";
    /// The third number of a place says what a square is of.
    const GROUND: i32 = 0;
    const PLANTS: i32 = 1;

    /// Squares of the ground and of the plants, as in a saved game.
    #[derive(Default, Serialize, Deserialize)]
    struct News {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        ground: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        plants: String,
    }

    /// The squares that someone changed, as they were last told.
    #[derive(Default)]
    pub struct Told {
        id: Option<u64>,
        spacing: f32,
        ground: Changes,
        plants: Option<Plants>,
        /// Each with the number of its last change.
        all: BTreeMap<Chunk, (String, u64)>,
        count: u64,
    }

    impl Told {
        pub fn look(&mut self, world: &World, entity: Entity, tick: u32) {
            if self.id.is_some() && !tick.is_multiple_of(EVERY) {
                return;
            }
            let Some(land) = world.get::<TerrainLand>(entity) else {
                return;
            };
            if self.id != Some(land.id()) {
                // Those it had are told again, as they are now.
                self.ground = Changes::default();
                self.id = Some(land.id());
                self.spacing = land.spacing();
            }
            let had = |of: i32| {
                let all = self.all.keys().filter(move |c| c[2] == of);
                all.map(|c| (c[0], c[1])).collect::<BTreeSet<_>>()
            };
            let mut news = Vec::new();
            for at in land.unsaved() | &had(GROUND) {
                let known = self.all.contains_key(&[at.0, at.1, GROUND]);
                if !known || !self.ground.is_same(land.changes(), at) {
                    let text = land.changes().to_json(at, land.grounds());
                    news.push(([at.0, at.1, GROUND], text));
                }
            }
            self.ground = land.changes().clone();
            if let Some(plants) = world.get::<TerrainPlants>(entity) {
                for at in plants.unsaved() | &had(PLANTS) {
                    let known = self.all.contains_key(&[at.0, at.1, PLANTS]);
                    let old = self.plants.as_ref().filter(|_| known);
                    if old.is_none_or(|old| !old.is_same(plants, at)) {
                        news.push(([at.0, at.1, PLANTS], plants.to_json(at)));
                    }
                }
                self.plants = Some(Plants::clone(plants));
            }
            for (at, text) in news {
                let text = text.unwrap_or_else(|| NOTHING.into());
                if self.all.get(&at).is_none_or(|(old, _)| *old != text) {
                    self.count += 1;
                    self.all.insert(at, (text, self.count));
                }
            }
        }

        pub fn tell(&self, known: &mut Known, eye: Option<Vec3>, texts: &mut Vec<String>) -> bool {
            let mut is_there = true;
            let mut news = News::default();
            for (of, size) in [(GROUND, self.spacing * PATCH as f32), (PLANTS, PLANT_PATCH)] {
                let new = self.all.iter().filter(|(at, (_, number))| {
                    at[2] == of && known.chunks.get(*at) != Some(number)
                });
                let eye = eye.map(|e| {
                    let at = |v: f32| (v / size).floor() as i32;
                    [at(e.x), at(e.z), of]
                });
                let (new, near) = nearest(new.map(|(at, _)| *at).collect(), eye);
                is_there &= near;
                let mut squares = Squares::default();
                for at in new {
                    let (text, number) = &self.all[&at];
                    known.chunks.insert(at, *number);
                    let square = serde_json::from_str(text).expect("was just written");
                    squares.set((at[0], at[1]), Some(square));
                }
                if !squares.0.is_empty() {
                    let text = match of {
                        GROUND => &mut news.ground,
                        _ => &mut news.plants,
                    };
                    *text = squares.to_json();
                }
            }
            if !news.ground.is_empty() || !news.plants.is_empty() {
                texts.extend(serde_json::to_string(&news));
            }
            is_there
        }
    }

    pub fn apply(
        world: &mut World,
        entity: Entity,
        texts: &[String],
        complain: impl Fn(Result<(), String>),
    ) -> bool {
        let mut both =
            world.query::<(&mut TerrainLand, Option<&mut TerrainPlants>, Has<Foliage>)>();
        let Ok((mut land, mut plants, grows)) = both.get_mut(world, entity) else {
            return false;
        };
        if grows && plants.is_none() {
            return false;
        }
        for text in texts {
            let news: News = match serde_json::from_str(text) {
                Ok(news) => news,
                Err(e) => {
                    complain(Err(e.to_string()));
                    continue;
                }
            };
            let read = |text: &str| Squares::from_json(text).map_err(|e| e.to_string());
            let wrong = read(&news.ground).map(|s| land.restore(&s));
            complain(wrong.and_then(all_right));
            if let Some(plants) = &mut plants {
                let wrong = read(&news.plants).map(|s| plants.restore(&s));
                complain(wrong.and_then(all_right));
            }
        }
        true
    }

    fn all_right(wrong: Vec<String>) -> Result<(), String> {
        match wrong.is_empty() {
            true => Ok(()),
            false => Err(wrong.join(", ")),
        }
    }
}
