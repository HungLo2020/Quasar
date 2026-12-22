//! The game without a window, one tick at a time: `--headless`, tests and
//! pictures.
use crate::game::{self, Home, NextInput, Played, VoxelBlocks};
use crate::settings::Settings;
use crate::world::{EDGE, Input, Player, Rules, Site, Water};
use crate::{Result, err};
use quasar_components::{SmoothMotion, Transform};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, Image};
use quasar_math::{IVec3, Mat4, Vec3};
use quasar_render_graph::runtime::{LastFrame, RenderRequests, RenderSetup, Renderer};
use quasar_render_graph::standard::{VoxelDrawStats, VoxelDrawing};
use quasar_runtime::{App, Clock, WindowSize};
use quasar_systems::voxel::{VoxelLoading, Voxels};
use quasar_voxel::EditBatch;
use quasar_voxel_mesh::MeshBuffers;
use quasar_voxel_view::{ChunkFrustum, FrustumPolicy, VisibilityGraph};
use quasar_voxel_world::live::{MeshReader, MeshUpdate};
use quasar_voxel_world::structure::Structure;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::Duration;

/// Most frames it takes until everything is in the picture.
const MOST_FRAMES: usize = 1024;

/// A game that is stepped. It is also its [`Voxels`].
pub struct Session {
    pub app: App,
    pub rules: Rules,
    /// Reads the geometry as a renderer would, so that it is made.
    reader: MeshReader,
    fresh: Vec<(IVec3, Arc<MeshBuffers>)>,
    /// Which chunks can be seen through.
    graph: VisibilityGraph,
}

impl Deref for Session {
    type Target = Voxels;
    fn deref(&self) -> &Voxels {
        game::home(self.app.world()).0
    }
}

impl DerefMut for Session {
    fn deref_mut(&mut self) -> &mut Voxels {
        let home = self.home();
        let voxels = self.app.world_mut().get_mut::<Voxels>(home.world);
        voxels.expect("a running world").into_inner()
    }
}

impl Session {
    /// Starts `game` and waits until all its blocks are there. Each tick
    /// then waits for what it needs, so that every run is the same.
    pub fn new(game: VoxelBlocks) -> Result<Self> {
        Self::watched(game, |_| {})
    }

    /// A small world to test with, without a picture.
    ///
    /// # Panics
    ///
    /// When it does not start.
    pub fn small(seed: u64, radius: i32, workers: usize) -> Self {
        Self::of(Settings {
            seed,
            radius,
            workers,
            ..Settings::default()
        })
    }

    /// What the settings ask for, without a picture. Panics like
    /// [`small`](Self::small).
    pub fn of(settings: Settings) -> Self {
        let game = VoxelBlocks::new(settings).expect("the game's content");
        Self::new(game.unseen()).expect("the game")
    }

    /// [`new`](Self::new), calling `each` whenever there is new geometry,
    /// to [take](Self::take_meshes) it before there is too much.
    pub fn watched(game: VoxelBlocks, mut each: impl FnMut(&mut Self)) -> Result<Self> {
        let mut app = game.app()?;
        app.insert_resource(VoxelLoading::Wait);
        game::load(&mut app);
        let world = app.world();
        if !world.contains_resource::<Home>() {
            return Err(err("the block world did not start"));
        }
        let (voxels, rules) = game::home(world);
        let mut session = Self {
            reader: voxels.feed().subscribe(),
            rules: rules.clone(),
            app,
            fresh: Vec::new(),
            graph: VisibilityGraph::new(),
        };
        session.settle_with(&mut each);
        Ok(session)
    }

    /// Which world the player is in.
    fn home(&self) -> Home {
        *self.app.world().resource::<Home>()
    }

    /// Makes ticks wait for the terrain, or not.
    pub fn set_wait(&mut self, wait: bool) {
        self.app.insert_resource(if wait {
            VoxelLoading::Wait
        } else {
            VoxelLoading::Background
        });
    }

    /// Waits for all blocks around the player and their geometry.
    pub fn settle(&mut self) {
        self.settle_with(|_| {});
    }

    /// [`settle`](Self::settle), calling `each` like
    /// [`watched`](Self::watched) does.
    pub fn settle_with(&mut self, mut each: impl FnMut(&mut Self)) {
        game::load(&mut self.app);
        loop {
            let done = self.settle_step();
            self.collect();
            each(self);
            if done {
                break;
            }
        }
    }

    /// Plays one tick with `input`.
    pub fn update(&mut self, input: Input) {
        self.app.insert_resource(NextInput(Some(input)));
        self.advance();
    }

    /// Plays one tick.
    pub fn advance(&mut self) {
        let tick = self.app.world().resource::<Clock>().step_duration();
        self.app.frame(tick);
        self.collect();
    }

    /// Ticks played.
    pub fn tick(&self) -> u64 {
        self.app.world().resource::<Played>().0
    }

    pub fn player(&self) -> Player {
        game::player(self.app.world()).0
    }

    /// Where the player's feet are.
    pub fn position(&self) -> Vec3 {
        game::player(self.app.world()).1
    }

    /// Changes the player and its place.
    pub fn move_player(&mut self, change: impl FnOnce(&mut Player, &mut Vec3)) {
        let entity = self.home().player;
        let mut entity = self.app.world_mut().entity_mut(entity);
        let mut parts = entity.get_components_mut::<(&mut Player, &mut Transform)>();
        let (player, at) = parts.as_mut().expect("a player");
        change(player, &mut at.translation);
        let [turn, tilt] = player.turns();
        at.rotation = turn;
        let eyes: Vec<Entity> = entity
            .get::<Children>()
            .map_or(Vec::new(), |c| c.iter().collect());
        for eyes in eyes {
            if let Some(mut at) = self.app.world_mut().get_mut::<Transform>(eyes) {
                at.rotation = tilt;
            }
        }
    }

    /// Changes blocks as the game's rules have it: water wakes up.
    pub fn apply(&mut self, batch: &EditBatch) {
        let home = self.home();
        let mut entity = self.app.world_mut().entity_mut(home.world);
        let mut parts = entity.get_components_mut::<(&mut Voxels, &mut Water)>();
        let (voxels, water) = parts.as_mut().expect("a running world");
        Site {
            voxels,
            rules: &self.rules,
            water,
            base: IVec3::ZERO,
        }
        .apply(batch);
    }

    /// Stamps a structure with its origin at `origin`. Returns the cells
    /// set.
    pub fn stamp(&mut self, structure: &Structure, origin: IVec3) -> Result<usize> {
        Voxels::stamp(self, structure, origin).map_err(err)
    }

    pub fn is_solid(&self, cell: IVec3) -> bool {
        self.rules.is_solid(self, cell)
    }

    /// Hash of the edited world, its light and the player.
    pub fn state_hash(&self) -> u64 {
        game::state_hash(self.app.world())
    }

    fn collect(&mut self) {
        for (chunk, update) in self.reader.take() {
            match update {
                MeshUpdate::Show { connectivity, mesh } => {
                    self.graph.set(chunk, connectivity);
                    self.fresh.extend(mesh.map(|mesh| (chunk, mesh)));
                }
                MeshUpdate::Remove => self.graph.remove(chunk),
            }
        }
    }

    /// Takes the geometry made since the last time.
    pub fn take_meshes(&mut self) -> Vec<(IVec3, Arc<MeshBuffers>)> {
        std::mem::take(&mut self.fresh)
    }

    /// The chunks that no wall hides from the player's eyes, in the view of
    /// `view_projection`. `None` when they are in no loaded chunk.
    pub fn visible_chunks(&mut self, view_projection: Mat4, far: f32) -> Option<Vec<IVec3>> {
        let eye = self.position() + Vec3::Y * crate::world::EYE;
        let start = eye.floor().as_ivec3().div_euclid(IVec3::splat(EDGE));
        self.graph.get(start)?;
        let frustum = ChunkFrustum::new(view_projection, EDGE as usize, eye, far);
        let policy = FrustumPolicy {
            frustum: &frustum,
            connectivity: true,
        };
        Some(self.graph.traverse(start, &policy))
    }

    // ── Pictures ───────────────────────────────────────────────────────

    /// Starts drawing pictures of this size.
    pub fn start_drawing(&mut self, (width, height): (u32, u32)) -> Result<()> {
        let world = self.app.world_mut();
        let setup = world.get_resource::<RenderSetup>().cloned();
        let setup = setup.ok_or_else(|| err("the game does not draw"))?;
        let gpu = Gpu::headless().map_err(err)?;
        let composer = setup.build(&gpu).map_err(err)?;
        let renderer = Renderer::inline_offscreen(gpu, composer, width, height).map_err(err)?;
        world.insert_non_send(renderer);
        world.insert_resource(RenderRequests {
            readback: true,
            ..RenderRequests::default()
        });
        // As it is, not on its way there.
        world.insert_resource(SmoothMotion(false));
        world.insert_resource(WindowSize {
            width,
            height,
            scale_factor: 1.0,
        });
        Ok(())
    }

    /// Draws the game as it is now, without a tick. What it took of each
    /// kind of work is added up over the frames until nothing was missing.
    pub fn picture(&mut self) -> Result<(Image, VoxelDrawStats)> {
        let mut total = VoxelDrawStats::default();
        for _ in 0..MOST_FRAMES {
            self.app.frame(Duration::ZERO);
            self.collect();
            if let Some(e) = self.app.exit_error() {
                return Err(err(e));
            }
            let world = self.app.world_mut();
            let now = VoxelDrawing::of(world).stats();
            total = VoxelDrawStats {
                uploaded_chunks: total.uploaded_chunks + now.uploaded_chunks,
                uploaded_bytes: total.uploaded_bytes + now.uploaded_bytes,
                ..now
            };
            let mut renderer = world.get_non_send_mut::<Renderer>();
            let composer = renderer.as_mut().and_then(|r| r.composer_mut());
            if !composer.is_some_and(|c| c.is_loading()) {
                break;
            }
        }
        let world = self.app.world_mut();
        let size = *world.resource::<WindowSize>();
        let rgba = world.resource_mut::<LastFrame>().rgba.take();
        let rgba = rgba.ok_or_else(|| err("nothing was drawn"))?;
        let image = Image::new(size.width, size.height, rgba).map_err(err)?;
        Ok((image, total))
    }

    /// Lets go of the GPU.
    pub fn stop_drawing(&mut self) -> Result<()> {
        let renderer = self.app.world_mut().remove_non_send::<Renderer>();
        if let Some(mut renderer) = renderer {
            renderer.shutdown().map_err(err)?;
        }
        Ok(())
    }
}
