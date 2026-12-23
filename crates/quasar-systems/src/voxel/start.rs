//! Making the blocks of a [`VoxelWorld`].
use super::{
    BlockFiles, BlockSet, VoxelChanges, VoxelProblem, VoxelSetup, VoxelTerrains, VoxelWorld,
    Voxels, VoxelsConfig,
};
use quasar_assets::AssetFiles;
use quasar_components::AssetRoot;
use quasar_ecs::prelude::*;
use quasar_runtime::EngineJobs;
use std::sync::Arc;
use std::time::Instant;

/// What a [`Voxels`] was started from.
#[derive(Component)]
pub(super) struct Started {
    pub(super) from: VoxelWorld,
    /// What it could not be started from since.
    pub(super) failed: Option<VoxelWorld>,
    /// Which reading of the block file it is.
    pub(super) blocks: Option<u64>,
    /// The blocks of the game's content as they were.
    pub(super) listed: Option<Arc<BlockSet>>,
    pub(super) looked: Instant,
}

impl Started {
    /// Whether `now` asks for another world, and not just another look.
    pub(super) fn is_other(&self, now: &VoxelWorld) -> bool {
        let tried = self.failed.as_ref().unwrap_or(&self.from);
        !has_same_blocks(tried, now) || tried.changes != now.changes
    }
}

/// Whether two [`VoxelWorld`]s have the same ground made of the same
/// blocks. What was built in them and how they look may differ.
pub fn has_same_blocks(a: &VoxelWorld, b: &VoxelWorld) -> bool {
    let made_of = |w: &VoxelWorld| {
        let VoxelWorld {
            blocks,
            terrain,
            seed,
            bottom,
            height,
            sky,
            whole,
            ..
        } = w.clone();
        (blocks, terrain, seed, bottom, height, sky, whole)
    };
    made_of(a) == made_of(b)
}

/// Makes the blocks of a [`VoxelWorld`] without an entity for them, for
/// tools: with the terrains and the asset folder that `world` has.
pub fn create(world: &World, of: &VoxelWorld) -> Result<Voxels, String> {
    let (Some(root), Some(terrains), Some(files)) = (
        world.get_resource::<AssetRoot>(),
        world.get_resource::<VoxelTerrains>(),
        world.get_resource::<BlockFiles>(),
    ) else {
        return Err("the game has no VoxelPlugin".into());
    };
    let parts = Parts {
        root: &root.0,
        terrains,
        pool: world.get_resource(),
        listed: listed_in(world),
        files,
    };
    start(of, &parts, false)
}

/// Gives an entity with a [`VoxelWorld`] blocks that were made elsewhere
/// (or why there are none), instead of its own. They take part in the next
/// `Extract` as if [`VoxelPlugin`](super::VoxelPlugin) had started them.
/// [`take_back`] returns them.
pub fn lend(world: &mut World, entity: Entity, voxels: Result<Voxels, String>) {
    let Some(from) = world.get::<VoxelWorld>(entity).cloned() else {
        return;
    };
    let listed = listed_in(world).cloned();
    let files = world.get_resource::<BlockFiles>();
    let blocks = files
        .zip(world.get_resource::<AssetRoot>())
        .and_then(|(files, root)| files.revision(&root.0, &from));
    let mut entity = world.entity_mut(entity);
    entity.insert(Started {
        from,
        failed: None,
        blocks,
        listed,
        looked: Instant::now(),
    });
    match voxels {
        Ok(voxels) => entity.insert(voxels).remove::<VoxelProblem>(),
        Err(e) => entity.insert(VoxelProblem(e)).remove::<Voxels>(),
    };
}

/// Takes the blocks that [`lend`] gave away.
pub fn take_back(world: &mut World, entity: Entity) -> Option<Voxels> {
    let mut entity = world.get_entity_mut(entity).ok()?;
    entity.remove::<Started>();
    entity.take::<Voxels>()
}

/// What worlds are started with.
pub(super) struct Parts<'a> {
    pub(super) root: &'a AssetFiles,
    pub(super) terrains: &'a VoxelTerrains,
    pub(super) pool: Option<&'a EngineJobs>,
    pub(super) listed: Option<&'a Arc<BlockSet>>,
    pub(super) files: &'a BlockFiles,
}

/// Starts a world.
pub(super) fn start(world: &VoxelWorld, parts: &Parts, wait: bool) -> Result<Voxels, String> {
    let Parts {
        root,
        terrains,
        pool,
        listed,
        files,
    } = *parts;
    let of = |file: &str, e: String| format!("{file}: {e}");
    let blocks = match (world.blocks.is_empty(), listed) {
        (true, Some(listed)) => listed.clone(),
        (true, None) => Arc::new(BlockSet::new()),
        _ => {
            let (blocks, _) = files.read(root, &world.blocks);
            blocks.map_err(|e| of(&world.blocks, e))?
        }
    };
    let build = terrains.kinds.get(&world.terrain).ok_or_else(|| {
        let known: Vec<_> = terrains.names().filter(|n| !n.is_empty()).collect();
        format!(
            "there is no terrain called \"{}\"; there is {}",
            world.terrain,
            known.join(", ")
        )
    })?;
    let mut setup = build(world, VoxelSetup::new(blocks))?;
    for change in &terrains.always {
        setup = change(world, setup)?;
    }
    if setup.blocks.is_empty() {
        return Err("the voxel world has no block file, or no blocks in it".into());
    }
    if setup.pool.is_none() {
        setup.pool = pool.map(|p| p.0.clone());
    }
    let mut voxels = Voxels::new(
        setup,
        VoxelsConfig {
            bottom: world.bottom,
            // No more than can be loaded on any machine.
            height: world.height.clamp(1, 4096),
            sky: world.sky,
            whole: world.whole,
            wait,
            ..VoxelsConfig::default()
        },
    );
    // Without the file, nothing was built yet.
    if !world.changes.is_empty() && root.exists(&world.changes) {
        let text = root.read_text(&world.changes);
        let text = text.map_err(|e| of(&world.changes, e.to_string()))?;
        VoxelChanges::from_json(&text)
            .and_then(|changes| voxels.apply_changes(&changes))
            .map_err(|e| of(&world.changes, e))?;
        // It stays as it was made.
        voxels.keep_together();
    }
    Ok(voxels)
}

#[cfg_attr(not(feature = "content"), expect(unused_variables))]
pub(super) fn listed_in(world: &World) -> Option<&Arc<BlockSet>> {
    #[cfg(feature = "content")]
    return world.get_resource::<crate::content::Content>()?.blocks();
    #[cfg(not(feature = "content"))]
    None
}
