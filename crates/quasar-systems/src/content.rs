//! Everything a game has a lot of, in readable files: blocks, creatures,
//! objects and whatever else it lists.
//!
//! [`ContentPlugin`] reads folders called packs. The lowest is the game
//! itself, and those above add to it and change it:
//!
//! ```text
//! content/base/pack.toml                name = "base"
//! content/base/data/blocks.toml         [[blocks]] id = "stone" …
//! content/base/data/kinds/sheep.json    {"components": {"Walk": {"speed": 1.6}, …}}
//! content/base/data/items.toml          a table of the game's own
//! content/base/tags/kinds/meadow.toml   values = ["sheep", "hare"]
//! ```
//!
//! ```
//! use quasar_components::{ComponentsPlugin, Kind, Transform};
//! use quasar_config::packs::Pack;
//! use quasar_ecs::prelude::*;
//! use quasar_reflect::ReflectExt;
//! use quasar_runtime::App;
//! use quasar_systems::content::{Content, ContentPlugin};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Component, Serialize, Deserialize)]
//! struct Walk { speed: f32 }
//!
//! let base = Pack::new("base")
//!     .with_file("data/kinds/sheep.json", r#"{"components": {"Walk": {"speed": 1.5}}}"#)
//!     .with_file("data/kinds/lamb.json", r#"{"like": "sheep", "components": {"Walk": {"speed": 3.0}}}"#);
//! let mut app = App::new();
//! app.add_plugins((ComponentsPlugin::default(), ContentPlugin::new().with_pack(base)))
//!     .register_component::<Walk>();
//! let lamb = app.world_mut().spawn((Kind::new("lamb"), Transform::default())).id();
//! assert_eq!(app.world().get::<Walk>(lamb).unwrap().speed, 3.0);
//! let content = app.world().resource::<Content>();
//! assert_eq!(content.ids("kinds"), ["lamb", "sheep"]);
//! ```
//!
//! # Blocks
//!
//! A [`VoxelWorld`](quasar_components::VoxelWorld) without a block file is
//! made of the table `blocks`, whose records are those of a block file.
//!
//! # Kinds
//!
//! A record of the table `kinds` lists components as a scene does. Whoever
//! gets a [`Kind`] gets those that it doesn't have yet, and the `children`:
//!
//! ```json
//! {
//!   "components": {"Mesh": {"color": [1, 1, 1, 1]}, "Walk": {"speed": 1.5}},
//!   "children": {"head": {"components": {"Mesh": {}, "Transform": {"translation": [0, 1, -0.5]}}}}
//! }
//! ```
//!
//! A game that is saved writes down what is different from the file, so a
//! sheep in an old save gets what sheep have today.
//!
//! # While it runs
//!
//! With [`ContentPlugin::watched`] the files are read again when they
//! change, and what is there changes with them: block worlds, and those
//! fields of a creature that are different in its file. A mistake is
//! printed, kept in [`Content::problem`], and leaves everything as it was.
//! [`reload`] does the same at once.
use quasar_components::{AssetRoot, Kind};
use quasar_config::content::{ContentRecord, ContentRegistry, ContentSnapshot, ContentTable};
use quasar_config::packs::{Pack, PackLoad, PackStack};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, Plugin, PreFrame, Startup};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

/// The table of blocks.
pub const BLOCKS: &str = "blocks";
/// The table of [`Kind`]s.
pub const KINDS: &str = "kinds";

/// How often the files are looked at.
const LOOK: Duration = Duration::from_millis(500);

/// Where packs come from.
#[derive(Clone, Debug)]
pub enum PackSource {
    /// Files inside the program.
    Pack(Pack),
    /// A folder; one that isn't absolute is in the asset folder.
    Folder(PathBuf),
    /// All folders in this one, by name. It may be missing.
    Folders(PathBuf),
}

type Register = Arc<dyn Fn(&mut ContentRegistry) + Send + Sync>;

/// Loads a game's content: see the [module](self).
#[derive(Clone, Default)]
pub struct ContentPlugin {
    sources: Vec<PackSource>,
    tables: Vec<Register>,
    is_watched: bool,
}

impl ContentPlugin {
    /// Without any packs.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds files inside the program above the others.
    pub fn with_pack(self, pack: Pack) -> Self {
        self.with(PackSource::Pack(pack))
    }

    /// Adds a pack above the others: a folder in the asset folder, or
    /// anywhere.
    pub fn with_folder(self, folder: impl Into<PathBuf>) -> Self {
        self.with(PackSource::Folder(folder.into()))
    }

    /// Adds every folder in this one above the others, by name. It may be
    /// missing: for the packs of players.
    pub fn with_folders_in(self, folder: impl Into<PathBuf>) -> Self {
        self.with(PackSource::Folders(folder.into()))
    }

    /// Adds packs above the others.
    pub fn with(mut self, source: PackSource) -> Self {
        self.sources.push(source);
        self
    }

    /// Adds a table of the game's own.
    pub fn with_table<T: ContentRecord>(mut self, name: &str) -> Self {
        let name = name.to_owned();
        self.tables.push(Arc::new(move |all| {
            all.register::<T>(&name);
        }));
        self
    }

    /// Reads the files again when they change.
    pub fn watched(mut self) -> Self {
        self.is_watched = true;
        self
    }
}

impl Plugin for ContentPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TypeRegistry>()
            .init_resource::<AssetRoot>()
            .insert_resource(Content {
                sources: self.sources.clone(),
                tables: self.tables.clone(),
                is_watched: self.is_watched,
                looked: Instant::now(),
                stamps: Vec::new(),
                tried: false,
                problem: None,
                now: Arc::default(),
                #[cfg(feature = "voxel")]
                blocks: None,
            })
            .add_systems(Startup, |world: &mut World| ready(world))
            .add_systems(PreFrame, watch.run_if(resource_exists::<Content>));
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Kind>()
            .with_default::<Kind>();
        app.world_mut()
            .add_observer(|new: On<Insert<Kind>>, mut commands: Commands| {
                let entity = new.entity;
                commands.queue(move |world: &mut World| complete(world, entity));
            });
        #[cfg(feature = "content-tools")]
        tools::add(app);
    }

    fn finish(&self, app: &mut App) {
        ready(app.world_mut());
    }
}

/// What the packs gave.
#[derive(Default)]
struct Loaded {
    packs: PackLoad,
    tables: Option<Arc<ContentSnapshot>>,
    kinds: BTreeMap<String, Part>,
}

/// The components of a kind, or of something below it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Part {
    components: BTreeMap<String, Value>,
    children: BTreeMap<String, Part>,
}

/// The content was loaded, for the first time or again after a change (an
/// event). A game that makes something of its own out of the records does it
/// in an observer: `app.add_observer(|_: On<ContentLoaded>, content:
/// Res<Content>| …)`. That has happened before anything else sees them.
#[derive(Event, Clone, Copy, Debug)]
pub struct ContentLoaded;

/// The game's content (a resource).
#[derive(Resource)]
pub struct Content {
    sources: Vec<PackSource>,
    tables: Vec<Register>,
    is_watched: bool,
    looked: Instant,
    stamps: Vec<(PathBuf, Option<SystemTime>, usize)>,
    tried: bool,
    problem: Option<String>,
    now: Arc<Loaded>,
    #[cfg(feature = "voxel")]
    blocks: Option<Arc<quasar_voxel_world::live::BlockSet>>,
}

impl Content {
    /// The records of a table that [`ContentPlugin::with_table`] added.
    pub fn table<T: ContentRecord>(&self, name: &str) -> Option<&ContentTable<T>> {
        self.now.tables.as_ref()?.table(name)
    }

    /// One of these records.
    pub fn get<T: ContentRecord>(&self, table: &str, id: &str) -> Option<&T> {
        self.table(table)?.get(id)
    }

    /// Any record as it is written, with everything it took from those that
    /// it is `like`.
    pub fn record(&self, table: &str, id: &str) -> Option<&Value> {
        self.now.packs.record(table, id)
    }

    /// All ids of a table, those of the lowest pack first. The place of one
    /// in it is its number while the game runs; what is saved should have
    /// its name.
    pub fn ids(&self, table: &str) -> &[String] {
        self.now.packs.ids.get(table).map_or(&[], |ids| ids.ids())
    }

    /// The number of a record while the game runs.
    pub fn number(&self, table: &str, id: &str) -> Option<u32> {
        self.now.packs.ids.get(table)?.number(id)
    }

    /// The ids that a tag names.
    pub fn tag(&self, table: &str, tag: &str) -> &[String] {
        self.now.packs.tag(table, tag)
    }

    /// The names of all tables that have something in them.
    pub fn tables(&self) -> impl Iterator<Item = &str> {
        self.now.packs.ids.keys().map(String::as_str)
    }

    /// The highest pack that says something about a record.
    pub fn origin(&self, table: &str, id: &str) -> Option<&str> {
        self.now
            .packs
            .origin
            .get(table)?
            .get(id)
            .map(String::as_str)
    }

    /// The files that say something about a record, the one that counts most
    /// last.
    pub fn files(&self, table: &str, id: &str) -> &[PathBuf] {
        let files = self.now.packs.files.get(table);
        files.and_then(|t| t.get(id)).map_or(&[], Vec::as_slice)
    }

    /// The packs, the lowest first.
    pub fn packs(&self) -> &[String] {
        &self.now.packs.packs
    }

    /// What is wrong with the files, if they could not be loaded.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Where the packs come from. After a change, [`reload`] loads them.
    pub fn sources_mut(&mut self) -> &mut Vec<PackSource> {
        &mut self.sources
    }

    /// The table `blocks`, for a block world.
    #[cfg(feature = "voxel")]
    pub fn blocks(&self) -> Option<&Arc<quasar_voxel_world::live::BlockSet>> {
        self.blocks.as_ref()
    }

    fn stacked(&self, root: &Path) -> Result<Vec<Pack>, String> {
        let folder = |place: PathBuf| {
            let name = place.to_string_lossy().replace('\\', "/");
            Pack::dir(root.join(&place)).with_place(name)
        };
        let mut packs = Vec::new();
        for source in &self.sources {
            match source {
                PackSource::Pack(pack) => packs.push(pack.clone()),
                PackSource::Folder(place) => packs.push(folder(place.clone())),
                PackSource::Folders(place) => {
                    let all = match std::fs::read_dir(root.join(place)) {
                        Ok(all) => all,
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(e) => return Err(format!("{}: {e}", place.display())),
                    };
                    let mut names: Vec<_> = all
                        .flatten()
                        .filter(|entry| entry.path().is_dir())
                        .map(|entry| entry.file_name())
                        .collect();
                    names.sort();
                    packs.extend(names.into_iter().map(|name| folder(place.join(name))));
                }
            }
        }
        Ok(packs)
    }

    fn load(&mut self, root: &Path, types: &TypeRegistry) -> Result<Loaded, String> {
        self.tried = true;
        self.looked = Instant::now();
        let packs = self.stacked(root)?;
        self.stamps = stamps(&packs);
        let mut registry = ContentRegistry::new();
        registry.register::<Written>(KINDS);
        #[cfg(feature = "voxel")]
        registry.register::<Block>(BLOCKS);
        for table in &self.tables {
            table(&mut registry);
        }
        let mut stack = PackStack::new();
        for pack in packs {
            stack.push(pack);
        }
        let load = stack.load(&registry).map_err(|e| e.to_string())?;
        let mut problems = Vec::new();
        let mut kinds = BTreeMap::new();
        for record in load.records.get(KINDS).into_iter().flatten() {
            let id = record["id"].as_str().unwrap_or_default();
            let mut record = record.clone();
            record.as_object_mut().expect("a record").remove("id");
            let read = serde_json::from_value(record).map_err(|e| e.to_string());
            let checked = read.and_then(|mut part: Part| {
                part.check(types)?;
                Ok(part)
            });
            match checked {
                Ok(part) => {
                    kinds.insert(id.to_owned(), part);
                }
                Err(e) => {
                    let pack = &load.origin[KINDS][id];
                    problems.push(format!("{KINDS}[{id}]: {e} (in the pack {pack})"));
                }
            }
        }
        if !problems.is_empty() {
            return Err(problems.join("\n"));
        }
        Ok(Loaded {
            tables: Some(registry.snapshot()),
            packs: load,
            kinds,
        })
    }
}

fn stamps(packs: &[Pack]) -> Vec<(PathBuf, Option<SystemTime>, usize)> {
    let folders = packs.iter().filter_map(|p| Some((p, p.root()?)));
    folders
        .map(|(pack, root)| {
            let (time, files) = pack.stamp();
            (root.to_path_buf(), time, files)
        })
        .collect()
}

/// A record that is only looked at as it is written.
struct Written(String);

impl<'de> Deserialize<'de> for Written {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Id {
            id: String,
        }
        Id::deserialize(from).map(|record| Self(record.id))
    }
}
impl ContentRecord for Written {
    fn id(&self) -> &str {
        &self.0
    }
}

#[cfg(feature = "voxel")]
struct Block {
    id: String,
    problem: Option<String>,
}

#[cfg(feature = "voxel")]
impl<'de> Deserialize<'de> for Block {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        let record = Value::deserialize(from)?;
        let added = quasar_voxel_world::live::BlockSet::new().add_record(&record);
        Ok(Self {
            id: record["id"].as_str().unwrap_or_default().to_owned(),
            problem: added.err(),
        })
    }
}
#[cfg(feature = "voxel")]
impl ContentRecord for Block {
    fn id(&self) -> &str {
        &self.id
    }
    fn validate(&self, all: &mut quasar_config::content::Validator) {
        if let Some(problem) = &self.problem {
            all.check(false, "", problem.clone());
        }
    }
}

impl Part {
    /// Finds mistakes, and gives every component all its fields.
    fn check(&mut self, types: &TypeRegistry) -> Result<(), String> {
        for (name, value) in &mut self.components {
            let known = types.get(name);
            let known = known.filter(|t| t.kind() == quasar_reflect::Kind::Component);
            let known = known.ok_or_else(|| match name.as_str() {
                "Kind" => "a kind can't have another; use `like`".to_owned(),
                _ => format!("no component is called {name}"),
            })?;
            *value = known.normalize(value).map_err(|e| format!("{name}: {e}"))?;
        }
        if self.components.contains_key("Kind") {
            return Err("a kind can't have another; use `like`".into());
        }
        for (name, child) in &mut self.children {
            child.check(types).map_err(|e| format!("{name}: {e}"))?;
        }
        Ok(())
    }

    /// Adds what the entity doesn't have.
    fn add_to(&self, world: &mut World, types: &TypeRegistry, entity: Entity) {
        // Some come with others; only what was there before counts.
        let mut new = Vec::new();
        for (name, value) in &self.components {
            let id = types.get(name).map(|t| t.type_id());
            let id = id.and_then(|id| world.components().get_id(id));
            if !id.is_some_and(|id| world.entity(entity).contains_id(id)) {
                new.push((name, value));
            }
        }
        for (name, value) in new {
            put(world, types, entity, name, value.clone());
        }
        for (name, child) in &self.children {
            child.spawn(world, types, name, entity);
        }
    }

    fn spawn(&self, world: &mut World, types: &TypeRegistry, name: &str, on: Entity) {
        let new = world.spawn((Name::new(name.to_owned()), ChildOf(on))).id();
        self.add_to(world, types, new);
    }

    /// Makes an entity that was like `old` like this one, where the two are
    /// different. What the game did to it stays.
    fn change(&self, old: &Self, world: &mut World, types: &TypeRegistry, entity: Entity) {
        let names: BTreeSet<_> = old
            .components
            .keys()
            .chain(self.components.keys())
            .collect();
        for name in names {
            let (before, after) = (old.components.get(name), self.components.get(name));
            if before == after {
                continue;
            }
            let has = quasar_reflect::reflect_get(world, entity, name).ok();
            match (before, after, has) {
                (_, None, Some(_)) => {
                    let _ = quasar_reflect::reflect_remove(world, entity, name);
                }
                (None, Some(after), None) => put(world, types, entity, name, after.clone()),
                (Some(before), Some(after), Some(mut value)) => {
                    differ(before, after, &mut value);
                    put(world, types, entity, name, value);
                }
                // It lost it, or got its own.
                _ => {}
            }
        }
        let below: Vec<(Entity, String)> = world
            .get::<Children>(entity)
            .into_iter()
            .flatten()
            .filter_map(|c| Some((*c, world.get::<Name>(*c)?.as_str().to_owned())))
            .collect();
        for (name, before) in &old.children {
            for (child, _) in below.iter().filter(|(_, n)| n == name) {
                match self.children.get(name) {
                    Some(after) => after.change(before, world, types, *child),
                    None => world.entity_mut(*child).despawn(),
                }
            }
        }
        for (name, child) in &self.children {
            if !old.children.contains_key(name) {
                child.spawn(world, types, name, entity);
            }
        }
    }
}

fn put(world: &mut World, types: &TypeRegistry, entity: Entity, name: &str, value: Value) {
    match types.prepare(name, value) {
        Ok(component) => {
            // One that despawns itself when it comes is gone.
            if let Ok(mut entity) = world.get_entity_mut(entity) {
                component.insert(&mut entity);
            }
        }
        Err(e) => eprintln!("content: {name}: {e}"),
    }
}

/// Changes in `value` what is different between `before` and `after`.
fn differ(before: &Value, after: &Value, value: &mut Value) {
    match (before, after, &mut *value) {
        (Value::Object(before), Value::Object(after), Value::Object(value)) => {
            for (key, new) in after {
                let old = before.get(key);
                match (old, value.get_mut(key)) {
                    (Some(old), _) if old == new => {}
                    (Some(old), Some(value)) => differ(old, new, value),
                    _ => {
                        value.insert(key.clone(), new.clone());
                    }
                }
            }
            value.retain(|key, _| after.contains_key(key) || !before.contains_key(key));
        }
        _ => *value = after.clone(),
    }
}

/// Loads the content if nobody has yet. The first frame does, and whatever
/// needs it before.
pub fn ready(world: &mut World) {
    if world.get_resource::<Content>().is_some_and(|c| !c.tried) {
        let _ = reload(world);
    }
}

/// Loads the content again, now, and changes everything that is made of it.
/// If there is a mistake in it, all stays as it is.
pub fn reload(world: &mut World) -> Result<(), String> {
    if !world.contains_resource::<Content>() {
        return Err("the game has no ContentPlugin".into());
    }
    let types = world.resource::<TypeRegistry>().clone();
    let root = world.resource::<AssetRoot>().0.clone();
    let mut content = world.resource_mut::<Content>();
    let new = content.load(&root, &types);
    #[cfg(feature = "voxel")]
    let new = new.and_then(|new| {
        let mut blocks = quasar_voxel_world::live::BlockSet::new();
        for record in new.packs.records.get(BLOCKS).into_iter().flatten() {
            blocks.add_record(record).map_err(|e| {
                let id = record["id"].as_str().unwrap_or_default();
                format!("{BLOCKS}[{id}]: {e}")
            })?;
        }
        if new.packs.records.get(BLOCKS) != content.now.packs.records.get(BLOCKS) {
            content.blocks = (!blocks.is_empty()).then(|| Arc::new(blocks));
        }
        Ok(new)
    });
    let new = match new {
        Ok(new) => Arc::new(new),
        Err(problem) => {
            if content.problem.as_ref() != Some(&problem) {
                eprintln!("content: {problem}");
            }
            content.problem = Some(problem.clone());
            return Err(problem);
        }
    };
    content.problem = None;
    let old = std::mem::replace(&mut content.now, new.clone());
    if old.kinds != new.kinds {
        change_all(world, &types, &old, &new);
    }
    world.trigger(ContentLoaded);
    Ok(())
}

/// Changes what is there already from the kinds as they were to what they are.
fn change_all(world: &mut World, types: &TypeRegistry, old: &Loaded, new: &Loaded) {
    let mut all = world.query_filtered::<(Entity, &Kind), Allow<quasar_components::Resting>>();
    let all: Vec<_> = all.iter(world).map(|(e, k)| (e, k.clone())).collect();
    for (entity, kind) in all {
        let (before, after) = (old.kinds.get(&kind.name), new.kinds.get(&kind.name));
        match (before, after) {
            (Some(before), Some(after)) if kind.is_whole() => {
                if before != after && !is_copy(world, entity) {
                    after.change(before, world, types, entity);
                }
            }
            // There was no file with that name until now.
            _ => complete(world, entity),
        }
    }
}

/// Copies get everything from the one they are copies of.
fn is_copy(world: &World, entity: Entity) -> bool {
    world
        .get::<quasar_components::multiplayer::Replica>(entity)
        .is_some()
}

/// Gives an entity what its kind has.
fn complete(world: &mut World, entity: Entity) {
    ready(world);
    let Some(kind) = world.get::<Kind>(entity) else {
        return;
    };
    if kind.is_whole() || kind.name.is_empty() || is_copy(world, entity) {
        return;
    }
    let name = kind.name.clone();
    let content = world.resource::<Content>().now.clone();
    let Some(part) = content.kinds.get(&name) else {
        // If nothing could be loaded, that was said already.
        if world.resource::<Content>().problem.is_none() {
            eprintln!("content: there is no kind called \"{name}\"");
        }
        return;
    };
    let types = world.resource::<TypeRegistry>().clone();
    part.add_to(world, &types, entity);
    if let Some(mut kind) = world.get_mut::<Kind>(entity)
        && kind.name == name
    {
        *kind = Kind::whole(name);
    }
}

fn watch(world: &mut World) {
    if world.resource::<Content>().is_watched {
        reload_if_changed(world);
    }
}

/// Loads the content if its files are other ones than before, and says
/// whether they were. It looks at them once a second at most, so it can be
/// called all the time. [`ContentPlugin::watched`] does.
pub fn reload_if_changed(world: &mut World) -> bool {
    let Some(content) = world.get_resource::<Content>() else {
        return false;
    };
    if content.tried && content.looked.elapsed() < LOOK {
        return false;
    }
    let root = &world.resource::<AssetRoot>().0;
    let now = content.stacked(root).map(|packs| stamps(&packs));
    let changed = now.is_ok_and(|now| now != content.stamps);
    if changed {
        let _ = reload(world);
    } else {
        world.resource_mut::<Content>().looked = Instant::now();
    }
    changed
}

/// What a saved entity need not say, and what it has to: see
/// [`crate::saves`].
#[cfg(feature = "saves")]
pub(crate) fn shorten(
    world: &World,
    entity: Entity,
    components: &mut BTreeMap<String, Value>,
    without: &mut Vec<String>,
) {
    let kind = world.get::<Kind>(entity).filter(|k| k.is_whole());
    let content = world.get_resource::<Content>();
    let part = kind.and_then(|k| content?.now.kinds.get(&k.name));
    let Some(part) = part else {
        return;
    };
    for (name, value) in &part.components {
        match components.get(name) {
            Some(same) if same == value => {
                components.remove(name);
            }
            Some(_) => {}
            None => without.push(name.clone()),
        }
    }
}

/// Gives a saved entity what [`shorten`] left out.
#[cfg(feature = "saves")]
pub(crate) fn lengthen(
    world: &World,
    components: &mut BTreeMap<String, Value>,
    without: &[String],
) {
    let kind = components.get("Kind").and_then(Value::as_str);
    let content = world.get_resource::<Content>();
    let part = kind.and_then(|name| content?.now.kinds.get(name));
    for (name, value) in part.into_iter().flat_map(|p| &p.components) {
        if !without.contains(name) && !components.contains_key(name) {
            components.insert(name.clone(), value.clone());
        }
    }
}

#[cfg(feature = "content-tools")]
mod tools {
    use super::*;
    use quasar_tools::RemoteExt;
    use serde_json::json;

    pub fn add(app: &mut App) {
        app.add_remote_query("content", |world, args| {
            let content = world.resource::<Content>();
            if let Some(table) = args.get("table").and_then(Value::as_str) {
                let id = args.get("id").and_then(Value::as_str);
                let id = id.ok_or("a table needs the 'id' of a record too")?;
                let record = content.record(table, id);
                let record = record.ok_or_else(|| format!("no {table} are called '{id}'"))?;
                return Ok(json!({"record": record, "pack": content.origin(table, id)}));
            }
            let tables: BTreeMap<_, _> = content
                .tables()
                .map(|table| (table, content.ids(table)))
                .collect();
            Ok(json!({
                "packs": content.packs(),
                "tables": tables,
                "tags": content.now.packs.tags,
                "problem": content.problem,
            }))
        })
        .add_remote_query("content.reload", |world, _| {
            reload(world).map(|()| Value::Null)
        });
    }
}
