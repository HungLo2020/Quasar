//! Tile maps in a running game: [`TileMapPlugin`] loads the map of every
//! [`TileMap`] into a [`TileGrid`] beside it. The standard renderer draws
//! the grid, and the physics plugin makes its solid tiles solid.
//!
//! ```
//! use quasar_runtime::prelude::*;
//! use quasar_systems::tilemap::{TileGrid, TileMap};
//!
//! /// Digs out the tile at 3, 5 of the layer "ground".
//! fn dig(mut maps: Query<&mut TileGrid>) {
//!     for mut grid in &mut maps {
//!         if let Some(ground) = grid.layer("ground") {
//!             let _ = grid.set_tile(ground, 3, 5, 0);
//!         }
//!     }
//! }
//! ```
#[cfg(feature = "liquid")]
mod liquid;
pub(crate) mod world;

#[cfg(feature = "liquid")]
pub use liquid::{LiquidReached, LiquidsMet, TileLiquids};
pub use quasar_components::{Floats, InLiquid, LiquidTouched, TileMap, TileViewer, TileWorld};
pub use quasar_tilemap::{Autotile, Grid, GridChanges, GridLayer, TileChunk};
#[cfg(feature = "liquid")]
pub use quasar_tilemap::{Liquid, LiquidKind, LiquidRules};
pub use world::{
    TileChunkLoaded, TileChunkUnloaded, TileGenerator, TileGenerators, TileWorldState,
    TileWorldStats,
};

use quasar_components::{AssetRoot, GlobalTransform};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_runtime::{App, EngineJobs, Extract, JobsPlugin, Plugin, PreTick, Shutdown};
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// The property that makes a tile or a layer solid.
pub const SOLID: &str = "solid";

/// How long a file is trusted before it is looked at again.
const RECHECK: Duration = Duration::from_secs(1);

/// The tiles of the [`TileMap`] on the same entity as they are now. Change
/// them with [`Grid::set_tile`]; what is drawn and solid follows.
///
/// The map's file is never changed. Use [`Grid::write_to`] to save one.
#[derive(Component, Clone, Debug)]
pub struct TileGrid {
    grid: Grid,
    /// As it was loaded.
    loaded: Grid,
    map: String,
    from: Source,
    /// Of this loading of the map.
    id: u64,
}

impl Deref for TileGrid {
    type Target = Grid;
    fn deref(&self) -> &Grid {
        &self.grid
    }
}

impl DerefMut for TileGrid {
    fn deref_mut(&mut self) -> &mut Grid {
        &mut self.grid
    }
}

/// Tells one loading of a map from another.
fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl TileGrid {
    /// How the tiles differ from the map's file.
    pub fn changes(&self) -> GridChanges {
        self.grid.changes_since(&self.loaded)
    }

    /// Whether [`changes`](Self::changes) may have something.
    #[cfg(feature = "saves")]
    pub(crate) fn differs(&self) -> bool {
        self.grid.edited() || self.grid.liquid_version() != self.loaded.liquid_version()
    }

    /// Different each time a map is loaded, also when it is the same file.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// How high a tile is for its width.
    pub fn shape(&self) -> f32 {
        let [w, h] = self.grid.tile_size();
        h as f32 / w as f32
    }

    /// The tile that `point` in the world is in.
    pub fn tile_at(&self, map: &TileMap, place: &GlobalTransform, point: Vec3) -> (i32, i32) {
        map.tile_at(place, self.shape(), point)
    }

    /// Where the middle of a tile is in the world.
    pub fn middle_of(&self, map: &TileMap, place: &GlobalTransform, x: i32, y: i32) -> Vec3 {
        map.middle_of(place, self.shape(), x, y)
    }

    /// The folder in the asset folder that the map's pictures are found
    /// from: the one its file is in.
    pub fn folder(&self) -> &Path {
        Path::new(&self.map).parent().unwrap_or(Path::new(""))
    }
}

/// The tiles that were changed when the game was saved.
#[cfg_attr(not(feature = "saves"), allow(dead_code))]
#[derive(Component)]
pub struct RestoredTiles(pub(crate) GridChanges);

/// Which file, as it was when.
#[derive(Clone, Debug, PartialEq)]
struct Source {
    path: PathBuf,
    changed: Option<SystemTime>,
    /// The draft of it, see [`drafts`](crate::drafts).
    draft: u64,
}

struct File {
    source: Source,
    looked: Instant,
    /// How often drafts had changed when it was looked at.
    drafts: u64,
    grid: Result<Grid, String>,
}

/// The map files that were read (a resource).
#[derive(Resource, Default)]
pub struct TileMapFiles {
    files: HashMap<String, File>,
}

impl TileMapFiles {
    fn get(&mut self, root: &Path, map: &str) -> &File {
        let path = root.join(map);
        let now = Instant::now();
        let drafts = crate::drafts::changes();
        if let Some(file) = self.files.get_mut(map)
            && file.source.path == path
            && file.drafts == drafts
            && now - file.looked < RECHECK
        {
            return &self.files[map];
        }
        // Tilesets in files of their own count too.
        let source = Source {
            changed: changed(&path),
            draft: crate::drafts::version(&path),
            path,
        };
        match self.files.get_mut(map) {
            Some(file) if file.source == source => (file.looked, file.drafts) = (now, drafts),
            old => {
                let grid = load(root, &source.path)
                    .and_then(|(map, root)| {
                        let grid = Grid::new(&map, SOLID)?.with_liquids_of(&map, &root)?;
                        Ok(match Autotile::of(&map, &root)? {
                            Some(rules) => grid.with_rules(rules),
                            None => grid,
                        })
                    })
                    .map_err(|e| e.to_string());
                if let Err(e) = &grid
                    && old.is_none_or(|f| f.grid.as_ref().err() != Some(e))
                {
                    eprintln!("tile maps: {map}: {e}");
                }
                let file = File {
                    source,
                    looked: now,
                    drafts,
                    grid,
                };
                self.files.insert(map.to_owned(), file);
            }
        }
        &self.files[map]
    }

    /// Why maps could not be loaded, by file.
    pub fn problems(&self) -> impl Iterator<Item = (&str, &str)> {
        self.files
            .iter()
            .filter_map(|(map, f)| Some((map.as_str(), f.grid.as_ref().err()?.as_str())))
    }
}

/// Reads a map, which may use files of all of the asset folder `root`.
fn load(
    root: &Path,
    path: &Path,
) -> quasar_tilemap::Result<(quasar_tilemap::Map, quasar_tilemap::AssetRoot)> {
    use quasar_tilemap::AssetRoot;
    let folder = path.parent().unwrap_or(root);
    // One from elsewhere has its own folder.
    let folder = AssetRoot::within(root, folder).or_else(|_| AssetRoot::new(folder))?;
    let map = match crate::drafts::get(path) {
        Some(draft) => quasar_tilemap::parse(&draft, &folder)?,
        None => quasar_tilemap::load_from(&folder, path)?,
    };
    Ok((map, folder))
}

/// When a map file, or a tileset, the rules or the liquids that it names, last changed.
fn changed(path: &Path) -> Option<SystemTime> {
    let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let own = time(path);
    let map = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
    let sets = map.as_ref().and_then(|v| v.get("tilesets")?.as_array());
    let folder = path.parent().unwrap_or(Path::new(""));
    let rules = map.as_ref().and_then(|v| v.get("properties")?.as_array());
    let rules = rules.into_iter().flatten().filter_map(|p| {
        let name = p.get("name")?.as_str()?;
        [quasar_tilemap::RULES, quasar_tilemap::LIQUIDS]
            .contains(&name)
            .then_some(p.get("value")?.as_str()?)
    });
    sets.into_iter()
        .flatten()
        .filter_map(|s| s.get("source")?.as_str())
        .chain(rules)
        .filter_map(|file| time(&folder.join(file)))
        .chain(own)
        .max()
}

/// Loads tile maps. The physics and standard render plugins add it.
pub struct TileMapPlugin;

impl TileMapPlugin {
    /// Adds it, unless the app has it already.
    pub fn ensure(app: &mut App) {
        if !app.world().contains_resource::<TileMapFiles>() {
            app.add_plugins(Self);
        }
    }
}

/// The systems that load maps and the chunks of worlds and move liquids, in
/// `PreTick`, and
/// maps in `Extract`.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TileMapSystems;

impl Plugin for TileMapPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<EngineJobs>() {
            app.add_plugins(JobsPlugin { workers: Some(0) });
        }
        app.init_resource::<AssetRoot>()
            .init_resource::<TileMapFiles>()
            .init_resource::<TileGenerators>()
            .add_message::<TileChunkLoaded>()
            .add_message::<TileChunkUnloaded>()
            .add_systems(
                PreTick,
                (load_tile_maps, world::stream_tile_worlds)
                    .chain()
                    .in_set(TileMapSystems),
            )
            .add_systems(Shutdown, world::save_tile_worlds)
            // For scenes that are shown but not played, as in the editor.
            .add_systems(Extract, load_tile_maps.in_set(TileMapSystems));
        #[cfg(feature = "liquid")]
        app.add_message::<LiquidsMet>()
            .add_message::<LiquidReached>()
            .add_message::<LiquidTouched>()
            .add_systems(
                PreTick,
                (liquid::flow_liquids, liquid::wet)
                    .chain()
                    .in_set(TileMapSystems)
                    .after(world::stream_tile_worlds),
            );
    }
}

/// Gives every [`TileMap`] its [`TileGrid`]. A file that changed is loaded
/// again, unless the game changed the tiles.
pub fn load_tile_maps(
    root: Res<AssetRoot>,
    mut files: ResMut<TileMapFiles>,
    maps: Query<(Entity, &TileMap, Option<&TileGrid>, Option<&RestoredTiles>)>,
    orphans: Query<Entity, (With<TileGrid>, Without<TileMap>)>,
    mut commands: Commands,
) {
    for (entity, map, grid, restored) in &maps {
        // One with other tiles on the way starts over.
        let grid = grid.filter(|_| restored.is_none());
        let same = grid.is_some_and(|g| g.map == map.map);
        if map.map.is_empty() {
            if grid.is_some() {
                commands.entity(entity).remove::<TileGrid>();
            }
            continue;
        }
        if same && grid.is_some_and(|g| g.grid.edited()) {
            continue;
        }
        let file = files.get(&root.0, &map.map);
        match &file.grid {
            Ok(_) if same && grid.is_some_and(|g| g.from == file.source) => {}
            Ok(loaded) => {
                let mut grid = loaded.clone();
                if let Some(restored) = restored {
                    let lost = grid.apply_changes(&restored.0);
                    if lost > 0 {
                        eprintln!("tile maps: {}: {lost} saved tiles have no place", map.map);
                    }
                    commands.entity(entity).remove::<RestoredTiles>();
                }
                commands.entity(entity).insert(TileGrid {
                    grid,
                    loaded: loaded.clone(),
                    map: map.map.clone(),
                    from: file.source.clone(),
                    id: next_id(),
                });
            }
            // A map that is being edited keeps what it had.
            Err(_) if same => {}
            Err(_) => {
                commands.entity(entity).remove::<TileGrid>();
            }
        }
    }
    for entity in &orphans {
        commands.entity(entity).remove::<TileGrid>();
    }
}
