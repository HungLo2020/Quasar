//! The block worlds of the scene being edited.
//!
//! [`Worlds`] keeps the blocks of every node with a `VoxelWorld`, made as
//! the game makes them. The viewport and the tools share them, so an edit
//! shows at once, and moving some other node doesn't load anything again.
//!
//! A [`WorldDoc`] is the open file with what was built in one of them
//! (`VoxelWorld::changes`). It has the editor's undo history, saving and
//! recovery, like any [document](crate::docs).
use super::ops::Op;
use crate::docs::{Document, clean_path};
use crate::xform::Xform;
use crate::{ActionRequest, EditCommand, Editor};
use quasar_components::AssetRoot;
use quasar_components::voxel::VoxelWorld;
use quasar_math::{Affine3A, IVec3, Quat, Vec3};
use quasar_runtime::App;
use quasar_scene::Scene;
use quasar_systems::voxel::{VoxelPlugin, create, has_same_blocks};
use quasar_voxel::RayHit;
use quasar_voxel_world::live::{VoxelChanges, Voxels};
use quasar_voxel_world::structure::Structure;
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

pub const KIND: &str = "voxel-world";
pub const SUFFIX: &str = ".world.json";
/// The component this is about.
pub const COMPONENT: &str = "VoxelWorld";

/// How often the files of a world are looked at for changes.
const LOOK: Duration = Duration::from_secs(1);
/// How far a pointer reaches, in blocks.
const REACH: f32 = 1024.0;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The blocks of one node.
pub struct LiveWorld {
    /// What they were made from, and the files that names as they were.
    of: VoxelWorld,
    files: [Option<SystemTime>; 2],
    looked: Instant,
    /// Which content of the game it has its blocks from.
    content: u64,
    /// Whether an open document changes them.
    has_doc: bool,
    voxels: Result<Voxels, String>,
    /// What was built, when the world itself could not be made.
    kept: VoxelChanges,
}

/// The blocks of one node, for everyone who needs them.
pub type SharedWorld = Arc<Mutex<LiveWorld>>;

impl LiveWorld {
    pub fn voxels(&mut self) -> Result<&mut Voxels, String> {
        self.voxels.as_mut().map_err(|e| e.clone())
    }

    fn changes(&self) -> VoxelChanges {
        match &self.voxels {
            Ok(voxels) => voxels.changes(),
            Err(_) => self.kept.clone(),
        }
    }

    /// The first block along a ray, in the world's cells. `load` makes the
    /// terrain on the way known first.
    pub fn pick(&mut self, from: Vec3, along: Vec3, load: bool) -> Option<RayHit> {
        let voxels = self.voxels.as_mut().ok()?;
        let along = along.try_normalize()?;
        if load {
            let height = voxels.height();
            let mut last = IVec3::MAX;
            for step in 0..(REACH / 8.0) as i32 {
                let at = (from + along * step as f32 * 8.0).floor().as_ivec3();
                let chunk = at.div_euclid(IVec3::splat(16));
                if chunk == last || !(height.start - 16..height.end + 16).contains(&at.y) {
                    continue;
                }
                last = chunk;
                voxels.load_box(at - 8, at + 8);
                if let Some(hit) = voxels.raycast(from, along, step as f32 * 8.0, |_| true) {
                    return Some(hit);
                }
            }
        }
        voxels.raycast(from, along, REACH, |_| true)
    }
}

/// See the [module](self). An extension of the [`Editor`].
#[derive(Default)]
pub struct Worlds {
    live: Mutex<BTreeMap<String, SharedWorld>>,
}

pub use crate::tools::GameApp;

fn modified(root: &Path, file: &str) -> Option<SystemTime> {
    if file.is_empty() {
        return None;
    }
    let path = root.join(file);
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// The `VoxelWorld` of a node of the edited scene.
pub fn component(editor: &Editor, node: &str) -> Result<VoxelWorld, String> {
    let found = editor
        .scene()
        .node(node)
        .and_then(|n| n.components.get(COMPONENT))
        .ok_or_else(|| format!("'{node}' has no {COMPONENT}"))?;
    serde_json::from_value(found.clone()).map_err(|e| format!("{node}: {e}"))
}

/// The nodes with a block world.
pub fn nodes(scene: &Scene) -> impl Iterator<Item = &str> + Clone {
    let has = |n: &&quasar_scene::Node| n.components.contains_key(COMPONENT);
    scene.nodes.iter().filter(has).map(|n| n.id.as_str())
}

/// The block world that is meant when nobody names one: the only one, or the
/// only one that is not in a level of its own.
pub fn usual(scene: &Scene) -> Option<&str> {
    let in_level = |id: &str| {
        let mut next = scene.node(id);
        while let Some(node) = next {
            if node.components.contains_key("Level") {
                return true;
            }
            next = node.parent.as_ref().and_then(|p| scene.node(p));
        }
        false
    };
    let all: Vec<&str> = nodes(scene).collect();
    let main: Vec<&str> = all.iter().copied().filter(|id| !in_level(id)).collect();
    match (&all[..], &main[..]) {
        ([only], _) | (_, [only]) => Some(only),
        _ => None,
    }
}

/// Where a node is, for its cells.
pub fn place(editor: &Editor, node: &str) -> Xform {
    let scene = editor.scene();
    crate::xform::world_transforms(scene)
        .remove(node)
        .unwrap_or_default()
}

/// [`place`] as a matrix.
pub fn affine(at: &Xform) -> Affine3A {
    Affine3A::from_scale_rotation_translation(
        at.scale.into(),
        Quat::from_array(at.rotation),
        at.translation.into(),
    )
}

/// The file of a world, as documents name it.
fn file_of(world: &VoxelWorld) -> Option<String> {
    clean_path(&world.changes).ok()
}

/// Makes the blocks of `of` the way the game does, without what was built.
fn make(editor: &Editor, of: &VoxelWorld) -> Result<Voxels, String> {
    let mut app = match editor.extension::<GameApp>() {
        Some(game) => (game.0)(),
        None => {
            let mut app = App::new();
            app.add_plugins(VoxelPlugin);
            app
        }
    };
    app.insert_resource(AssetRoot(editor.assets_root().to_owned()));
    quasar_systems::content::ready(app.world_mut());
    let bare = VoxelWorld {
        changes: String::new(),
        ..of.clone()
    };
    create(app.world(), &bare)
}

fn read_changes(root: &Path, file: &str) -> Result<VoxelChanges, String> {
    let path = root.join(file);
    if file.is_empty() || !path.exists() {
        return Ok(VoxelChanges::default());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{file}: {e}"))?;
    VoxelChanges::from_json(&text).map_err(|e| format!("{file}: {e}"))
}

/// The blocks of `node` as they are to be now: made if they are not there
/// yet, and made again when the scene or a file asks for others. What an
/// open document changed stays.
pub fn live(editor: &Editor, node: &str) -> Result<SharedWorld, String> {
    let of = component(editor, node)?;
    let worlds = editor
        .extension::<Worlds>()
        .ok_or("the voxel tools are not there")?;
    let root = editor.assets_root();
    let doc = file_of(&of).and_then(|f| editor.documents().get_as::<WorldDoc>(&f));
    let files = || [&of.blocks, &of.changes].map(|f| modified(root, f));
    let known = lock(&worlds.live).get(node).cloned();
    let content = crate::tools::content::revision(editor);

    if let Some(shared) = &known {
        let linked = doc.is_some_and(|d| d.is_of(shared));
        let mut live = lock(shared);
        let look = live.looked.elapsed() > LOOK;
        if look {
            live.looked = Instant::now();
        }
        // The document takes care of its own file.
        let edited = look && {
            let now = files();
            now[0] != live.files[0] || (doc.is_none() && now[1] != live.files[1])
        };
        let same = has_same_blocks(&live.of, &of) && !edited && live.content == content;
        if same && linked {
            live.of = of;
            drop(live);
            return Ok(shared.clone());
        }
        if same && !live.has_doc && live.of.changes == of.changes {
            let Some(doc) = doc else {
                live.of = of;
                drop(live);
                return Ok(shared.clone());
            };
            if live.voxels.is_ok() && live.changes() == *lock(&doc.changes) {
                live.has_doc = true;
                drop(live);
                doc.link(shared);
                return Ok(shared.clone());
            }
        }
    }

    let kept = match (doc, &known) {
        (Some(doc), Some(shared)) if doc.is_of(shared) => Ok(lock(shared).changes()),
        (Some(doc), _) => Ok(lock(&doc.changes).clone()),
        (None, _) => read_changes(root, &of.changes),
    };
    let (kept, voxels) = match kept {
        Ok(kept) => {
            let voxels = make(editor, &of).and_then(|mut voxels| {
                voxels
                    .apply_changes(&kept)
                    .map_err(|e| format!("{}: {e}", of.changes))?;
                Ok(voxels)
            });
            (kept, voxels)
        }
        Err(e) => (VoxelChanges::default(), Err(e)),
    };
    let made = LiveWorld {
        files: files(),
        looked: Instant::now(),
        content,
        has_doc: doc.is_some(),
        kept,
        voxels,
        of,
    };
    // Whoever has the old one gets the new one.
    let shared = match known {
        Some(shared) => {
            *lock(&shared) = made;
            shared
        }
        None => {
            let shared = Arc::new(Mutex::new(made));
            lock(&worlds.live).insert(node.to_owned(), shared.clone());
            shared
        }
    };
    if let Some(doc) = doc {
        doc.link(&shared);
    }
    Ok(shared)
}

/// The file with what was built in a world, open for editing.
pub struct WorldDoc {
    /// Until it is linked: what the file says.
    changes: Mutex<VoxelChanges>,
    world: Mutex<Option<SharedWorld>>,
}

impl WorldDoc {
    pub fn new(changes: VoxelChanges) -> Self {
        Self {
            changes: Mutex::new(changes),
            world: Mutex::new(None),
        }
    }

    fn is_of(&self, world: &SharedWorld) -> bool {
        lock(&self.world)
            .as_ref()
            .is_some_and(|w| Arc::ptr_eq(w, world))
    }

    fn link(&self, world: &SharedWorld) {
        *lock(&self.world) = Some(world.clone());
    }

    /// The blocks it changes, once the scene's world was opened.
    pub fn world(&self) -> Option<SharedWorld> {
        lock(&self.world).clone()
    }

    /// Everything that was built.
    pub fn changes(&self) -> VoxelChanges {
        match self.world() {
            Some(world) => lock(&world).changes(),
            None => lock(&self.changes).clone(),
        }
    }
}

fn run(voxels: &mut Voxels, op: Op) -> Result<(), String> {
    let height = voxels.height();
    let inside = |cell: &[i32; 3]| {
        if height.contains(&cell[1]) {
            return Ok(());
        }
        let (low, high) = (height.start, height.end - 1);
        Err(format!("{cell:?} is outside the world, {low} to {high}"))
    };
    match op {
        Op::Cells(cells) => {
            let mut placed = Structure::new("cells");
            for (cell, block, turn) in cells {
                inside(&cell)?;
                match block {
                    None => {
                        voxels.set(cell.into(), "air")?;
                    }
                    Some(block) => {
                        placed.set(cell, Some(&block))?;
                        placed.turn(cell, turn);
                    }
                }
            }
            voxels.stamp(&placed, IVec3::ZERO)?;
        }
        Op::Fill { from, to, block } => {
            inside(&from)?;
            inside(&to)?;
            voxels.fill(from.into(), to.into(), block.as_deref().unwrap_or("air"))?;
        }
        Op::Sculpt {
            brush,
            centers,
            block,
        } => {
            voxels.sculpt(&brush, &centers, block.as_deref())?;
        }
        Op::Stamp { structure, at } => {
            voxels.stamp(&structure, at.into())?;
        }
        Op::Restore { from, to } => {
            voxels.restore(from.into(), to.into());
        }
        Op::Changes(changes) => voxels.apply_changes(&changes)?,
    }
    Ok(())
}

impl Document for WorldDoc {
    /// Any [`Op`]. One that changes nothing is no step: it returns null.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let op = Op::parse(op)?;
        let world = self
            .world()
            .ok_or("no node of the scene has this block world; voxel.open one")?;
        let mut world = lock(&world);
        let voxels = world.voxels()?;
        let (result, undo) = voxels.record(|v| run(v, op));
        if let Err(e) = result {
            voxels.apply_changes(&undo).expect("what was there before");
            return Err(e);
        }
        voxels.forget_strays();
        if undo.is_empty() {
            return Ok(Value::Null);
        }
        let undo = serde_json::to_value(undo).map_err(|e| e.to_string())?;
        Ok(json!({ "changes": undo }))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(self.changes().to_json().into_bytes())
    }

    fn summary(&self) -> Value {
        let Some(world) = self.world() else {
            return json!({"open": false});
        };
        let mut world = lock(&world);
        match world.voxels() {
            Ok(v) => json!({
                "open": true,
                "height": [v.height().start, v.height().end - 1],
                "edited_chunks": v.volume().edited_chunks().len(),
            }),
            Err(e) => json!({"open": false, "problem": e}),
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// How many cells an undo step of a [`WorldDoc`] gives another block.
pub fn count(undo: &Value) -> u64 {
    let boxes = undo["changes"]["channels"].as_object();
    let size = |b: &Value| {
        let at = |i: usize| b[i].as_i64().unwrap_or(0);
        (0..3)
            .map(|i| (at(i + 3) - at(i) + 1) as u64)
            .product::<u64>()
    };
    let lists = boxes.into_iter().flat_map(|c| c.values());
    // Whatever else changes in a cell, changes with its block.
    let sums = lists.map(|l| l.as_array().into_iter().flatten().map(size).sum());
    sums.max().unwrap_or(0)
}

/// Makes the world of `node` the active document, with a file for what gets
/// built in it if it has none yet. Returns the document's path.
pub fn open(editor: &mut Editor, node: &str) -> Result<String, String> {
    let of = component(editor, node)?;
    let file = match file_of(&of) {
        Some(file) => file,
        None => {
            let safe = |c: char| if c.is_alphanumeric() { c } else { '-' };
            let name: String = node.chars().map(safe).collect();
            let free = |n: u32| {
                let number = if n == 1 {
                    String::new()
                } else {
                    format!("-{n}")
                };
                format!("worlds/{name}{number}{SUFFIX}")
            };
            let file = (1..)
                .map(free)
                .find(|f| !editor.assets_root().join(f).exists())
                .expect("numbers don't run out");
            editor.edit(vec![EditCommand::SetField {
                address: format!("{node}:{COMPONENT}.changes"),
                value: json!(file),
            }])?;
            file
        }
    };
    let path = editor.assets_root().join(&file);
    if !editor.documents().is_open(&file) && !path.exists() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(&path, VoxelChanges::default().to_json())
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    if editor.state().document.as_deref() != Some(&file) || !editor.documents().is_open(&file) {
        editor.perform(ActionRequest::new(
            "doc.open",
            json!({"path": file, "kind": KIND}),
        ))?;
    }
    let world = live(editor, node)?;
    lock(&world).voxels()?;
    Ok(file)
}

/// The scene as play mode gets it: block worlds with unsaved changes read
/// those from copies in a temporary folder.
pub struct PlayCopies {
    pub scene: Scene,
    /// The copies and the files they stand for.
    files: Vec<(String, String)>,
    dir: PathBuf,
}

impl Drop for PlayCopies {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl PlayCopies {
    /// `None` when everything is saved.
    pub fn of(editor: &Editor) -> Result<Option<Self>, String> {
        let docs = editor.documents();
        let unsaved: Vec<(String, String)> = nodes(editor.scene())
            .filter_map(|node| {
                let file = file_of(&component(editor, node).ok()?)?;
                docs.is_dirty(&file).then(|| (node.to_owned(), file))
            })
            .collect();
        if unsaved.is_empty() {
            return Ok(None);
        }
        let failed = |e: std::io::Error| format!("play: {e}");
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "quasar-play-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&dir).map_err(failed)?;
        let mut scene = editor.scene().clone();
        let mut files = Vec::new();
        for (i, (node, file)) in unsaved.into_iter().enumerate() {
            let Some(doc) = docs.get(&file) else { continue };
            let copy = dir.join(format!("{i}{SUFFIX}"));
            std::fs::write(&copy, doc.save()?).map_err(failed)?;
            let copy = copy.to_string_lossy().into_owned();
            if let Some(world) = scene
                .node_mut(&node)
                .and_then(|n| n.components.get_mut(COMPONENT))
            {
                world["changes"] = json!(copy);
            }
            files.push((copy, file));
        }
        Ok(Some(Self { scene, files, dir }))
    }

    /// Names the files themselves again in a scene that the game gave back.
    pub fn restore(&self, scene: &mut Scene) {
        for node in &mut scene.nodes {
            let Some(world) = node.components.get_mut(COMPONENT) else {
                continue;
            };
            for (copy, file) in &self.files {
                if world["changes"] == json!(copy) {
                    world["changes"] = json!(file);
                }
            }
        }
    }
}

/// The blocks of a scene's worlds while the viewport draws them.
#[cfg(feature = "gui")]
pub struct Lent(Vec<(quasar_ecs::prelude::Entity, SharedWorld)>);

#[cfg(feature = "gui")]
impl Lent {
    /// Gives the entities of block worlds in `world` their blocks.
    pub fn to(
        editor: &Editor,
        world: &mut quasar_ecs::prelude::World,
        entities: &BTreeMap<String, quasar_ecs::prelude::Entity>,
    ) -> Self {
        let mut lent = Vec::new();
        let nodes: Vec<String> = nodes(editor.scene()).map(str::to_owned).collect();
        for node in nodes {
            let Some(entity) = entities.get(&node) else {
                continue;
            };
            let Ok(shared) = live(editor, &node) else {
                continue;
            };
            let away = Err("the viewport has it".to_owned());
            let voxels = std::mem::replace(&mut lock(&shared).voxels, away);
            quasar_systems::voxel::lend(world, *entity, voxels.map_err(|e| e.clone()));
            lent.push((*entity, shared));
        }
        Self(lent)
    }

    /// Takes them back. Returns whether some of them are still loading, and
    /// what is wrong with them.
    pub fn back(self, world: &mut quasar_ecs::prelude::World) -> (bool, Option<String>) {
        let (mut loading, mut wrong) = (false, None);
        for (entity, shared) in self.0 {
            let problem = world
                .get::<quasar_systems::voxel::VoxelProblem>(entity)
                .map(|p| p.0.clone());
            let voxels = quasar_systems::voxel::take_back(world, entity);
            let voxels = match (voxels, problem) {
                (Some(voxels), _) => {
                    let waits = voxels.stats().pending_meshes > 0;
                    loading |= !voxels.is_settled() || waits;
                    Ok(voxels)
                }
                (None, Some(problem)) => {
                    wrong.get_or_insert(problem.clone());
                    Err(problem)
                }
                (None, None) => Err("it is gone".to_owned()),
            };
            lock(&shared).voxels = voxels;
        }
        (loading, wrong)
    }
}

/// What `voxel.inspect` answers for the edited scene.
pub fn inspect(editor: &Editor, node: &str, args: &Value) -> Result<Value, String> {
    let shared = live(editor, node)?;
    let mut world = lock(&shared);
    let at = affine(&place(editor, node));
    if let Ok(cell) = crate::tools::cell_arg(args, "cell") {
        world.voxels()?.load_box(cell.into(), cell.into());
    } else if let (Ok(from), Ok(along)) = (
        crate::tools::vec3_arg(args, "origin"),
        crate::tools::vec3_arg(args, "direction"),
    ) {
        let back = at.inverse();
        world.pick(
            back.transform_point3(from.into()),
            back.transform_vector3(along.into()),
            true,
        );
    }
    let voxels = world.voxels()?;
    let answer = quasar_systems::voxel::inspect_in(voxels, &at, args);
    voxels.forget_strays();
    answer
}
