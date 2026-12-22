//! Who is told what about which grids, at the host.
use super::share::by_chunk;
use super::{GridEdit, GridMessage, GridPose, GridState, GridVelocity, GridWire, ValueNames};
use quasar_math::{DVec3, IVec3};
use quasar_voxel::{GridId, GridTransform};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::sync::Arc;

/// Where the host gets a grid's chunks from when a player is to see them.
pub trait GridSource {
    /// The chunks that have something in them.
    fn chunks(&self, grid: GridId) -> Vec<IVec3>;
    /// A chunk as it is now, for example from a
    /// [`GridChunkCodec`](super::GridChunkCodec), with the game's own data.
    /// `None` if it is empty by now.
    fn chunk(&self, grid: GridId, chunk: IVec3) -> Option<Vec<u8>>;
    /// More that players should know of the grid when it comes into view.
    fn about(&self, _grid: GridId) -> Vec<u8> {
        Vec::new()
    }
}

/// How much a [`GridHost`] tells.
#[derive(Clone, Debug, PartialEq)]
pub struct GridHostConfig {
    /// Cells along the edge of a chunk.
    pub edge: i32,
    /// A grid that is seen goes out of view this much further away than it
    /// came into view, so that it doesn't come and go at the border.
    pub margin: f64,
    /// Ticks between two poses of a grid that moves.
    pub pose_every: u64,
    /// A grid that moved less than this, in metres, is still in its place.
    pub still: f64,
    /// A grid that turned less than this, in radians, is still in its place.
    pub still_angle: f64,
    /// Bytes of chunks a player gets in a tick, but at least one chunk.
    pub chunk_bytes: usize,
    /// A chunk in which more cells changed in a tick is sent as a whole.
    pub most_cells: usize,
}

impl Default for GridHostConfig {
    fn default() -> Self {
        Self {
            edge: 16,
            margin: 16.0,
            pose_every: 2,
            still: 1e-4,
            still_angle: 1e-4,
            chunk_bytes: 32 * 1024,
            most_cells: 512,
        }
    }
}

/// A player, and what they can see.
#[derive(Clone, Debug, PartialEq)]
pub struct GridViewer<K> {
    /// Who it is, such as the connection. A player who joins again should
    /// have a new one, or be [forgotten](GridHost::forget) in between.
    pub key: K,
    pub scene: String,
    pub eye: DVec3,
    /// How near a grid's edge has to be, in metres.
    pub range: f64,
}

/// A message for one player.
#[derive(Clone, Debug, PartialEq)]
pub struct GridPacket<K> {
    pub to: K,
    pub bytes: Arc<Vec<u8>>,
    /// Whether it has to arrive, in the order of the packets.
    pub is_reliable: bool,
}

struct Shown {
    state: GridState,
    edit: GridEdit,
    /// What the players know of where it is.
    told: GridPose,
    /// When it was last seen to move.
    moved: u64,
    /// The pose to tell in this tick.
    pose: Option<GridPose>,
}

/// What one player knows of a grid.
struct Known {
    scene: String,
    /// Chunks still to be told.
    waiting: BTreeSet<[i32; 3]>,
    is_complete: bool,
}

/// Tells each player about the grids near them: all of a grid when it comes
/// into view, then only the cells that change, and where it is only while
/// it moves.
///
/// It sends nothing itself, so it works with any network code. A
/// [`GridFollower`](super::GridFollower) at the other end reads it.
pub struct GridHost<K> {
    config: GridHostConfig,
    names: Option<(u16, Arc<dyn ValueNames>)>,
    grids: BTreeMap<GridId, Shown>,
    viewers: HashMap<K, BTreeMap<GridId, Known>>,
    tick: u64,
}

impl<K: Clone + Eq + Hash> GridHost<K> {
    pub fn new(config: GridHostConfig) -> Self {
        assert!(config.edge > 0, "a chunk without cells");
        Self {
            config,
            names: None,
            grids: BTreeMap::new(),
            viewers: HashMap::new(),
            tick: 0,
        }
    }

    /// Sends the values of `channel` with their names, for players whose
    /// blocks may have other numbers. The chunks' codec has to do the same.
    pub fn with_names(mut self, channel: u16, names: Arc<dyn ValueNames>) -> Self {
        self.names = Some((channel, names));
        self
    }

    /// Says how a grid is now: every tick, or when something changed.
    pub fn set(&mut self, state: GridState) {
        if let Some(shown) = self.grids.get_mut(&state.id) {
            shown.state = state;
            return;
        }
        let told = pose(&state, self.tick, true);
        let shown = Shown {
            state,
            edit: GridEdit::default(),
            told,
            moved: self.tick,
            pose: None,
        };
        self.grids.insert(shown.state.id, shown);
    }

    /// Says that cells of a grid changed. The [`GridSource`] has to have the
    /// new ones in the next [`tick`](Self::tick).
    pub fn edited(&mut self, grid: GridId, edit: GridEdit) {
        if let Some(shown) = self.grids.get_mut(&grid) {
            shown.edit.cells.extend(edit.cells);
            shown.edit.data.extend(edit.data);
        }
    }

    /// Says that a grid is no longer in the game.
    pub fn remove(&mut self, grid: GridId) {
        self.grids.remove(&grid);
    }

    /// The grids it knows.
    pub fn grids(&self) -> impl Iterator<Item = &GridState> {
        self.grids.values().map(|g| &g.state)
    }

    /// Whether a player has all of the grids in their view.
    pub fn is_complete(&self, viewer: &K) -> bool {
        let known = self.viewers.get(viewer);
        known.is_some_and(|k| k.values().all(|k| k.is_complete))
    }

    /// Tells a player everything again, one who lost the connection.
    pub fn forget(&mut self, viewer: &K) {
        self.viewers.remove(viewer);
    }

    /// What to send now. Call it once in every tick of the host, with every
    /// player: one who is missing is forgotten.
    pub fn tick(
        &mut self,
        tick: u64,
        viewers: &[GridViewer<K>],
        source: &impl GridSource,
        wire: &impl GridWire,
    ) -> Vec<GridPacket<K>> {
        self.tick = tick;
        self.look(tick);
        let here: std::collections::HashSet<&K> = viewers.iter().map(|v| &v.key).collect();
        self.viewers.retain(|key, _| here.contains(key));
        let mut news = News {
            wire,
            written: HashMap::new(),
            packets: Vec::new(),
        };
        let mut edits = BTreeMap::new();
        for (id, shown) in &mut self.grids {
            let edit = std::mem::take(&mut shown.edit);
            if !edit.is_empty() {
                edits.insert(*id, by_chunk(edit, self.config.edge));
            }
        }
        for viewer in viewers {
            let known = self.viewers.entry(viewer.key.clone()).or_default();
            tell(
                &self.config,
                self.names.as_ref(),
                &self.grids,
                &edits,
                viewer,
                known,
                source,
                tick,
                &mut news,
            );
        }
        news.packets
    }

    /// Finds out which grids moved.
    fn look(&mut self, tick: u64) {
        let config = &self.config;
        for shown in self.grids.values_mut() {
            let (told, now) = (shown.told, &shown.state);
            let is_jump = told.jumps != now.jumps;
            let is_moved = is_jump
                || (told.transform.position - now.transform.position).length() > config.still
                || turned(&told.transform, &now.transform) > config.still_angle;
            shown.pose = None;
            if is_moved {
                shown.moved = tick;
                if is_jump || told.is_resting || tick >= told.tick + config.pose_every {
                    shown.pose = Some(pose(now, tick, false));
                }
            } else if !told.is_resting && tick >= shown.moved + config.pose_every {
                let mut pose = pose(now, tick, true);
                pose.velocity = GridVelocity::default();
                shown.pose = Some(pose);
            }
            if let Some(pose) = shown.pose {
                shown.told = pose;
            }
        }
    }
}

fn pose(state: &GridState, tick: u64, is_resting: bool) -> GridPose {
    GridPose {
        tick,
        transform: state.transform,
        velocity: state.velocity,
        jumps: state.jumps,
        is_resting,
    }
}

fn turned(a: &GridTransform, b: &GridTransform) -> f64 {
    // Good for small angles, where a cosine is not.
    let turn = a.rotation.inverse() * b.rotation;
    2.0 * turn.xyz().length().min(1.0).asin()
}

/// Packets, with each message written only once for all who get it.
struct News<'a, K, W> {
    wire: &'a W,
    written: HashMap<Same, Arc<Vec<u8>>>,
    packets: Vec<GridPacket<K>>,
}

/// Messages that are the same for everyone in a tick.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Same {
    Pose(GridId),
    Chunk(GridId, [i32; 3]),
    /// The changes of one chunk.
    Edit(GridId, [i32; 3]),
}

impl<K: Clone, W: GridWire> News<'_, K, W> {
    fn send(&mut self, to: &K, message: &GridMessage) {
        let bytes = Arc::new(self.wire.write(message));
        self.push(to, bytes, message.is_reliable());
    }

    fn push(&mut self, to: &K, bytes: Arc<Vec<u8>>, is_reliable: bool) {
        self.packets.push(GridPacket {
            to: to.clone(),
            bytes,
            is_reliable,
        });
    }

    /// Sends what may have been written for someone else already, and
    /// returns its size.
    fn send_same(
        &mut self,
        to: &K,
        what: Same,
        is_reliable: bool,
        message: impl FnOnce() -> GridMessage,
    ) -> usize {
        let bytes = match self.written.get(&what) {
            Some(bytes) => bytes.clone(),
            None => {
                let bytes = Arc::new(self.wire.write(&message()));
                self.written.insert(what, bytes.clone());
                bytes
            }
        };
        let size = bytes.len();
        self.push(to, bytes, is_reliable);
        size
    }
}

#[allow(clippy::too_many_arguments)]
fn tell<K: Clone, W: GridWire>(
    config: &GridHostConfig,
    names: Option<&(u16, Arc<dyn ValueNames>)>,
    grids: &BTreeMap<GridId, Shown>,
    edits: &BTreeMap<GridId, BTreeMap<[i32; 3], GridEdit>>,
    viewer: &GridViewer<K>,
    known: &mut BTreeMap<GridId, Known>,
    source: &impl GridSource,
    tick: u64,
    news: &mut News<'_, K, W>,
) {
    let to = &viewer.key;
    let away = |state: &GridState| (state.center - viewer.eye).length() - state.radius;
    let is_seen = |state: &GridState, margin: f64| {
        state.scene == viewer.scene && away(state) <= viewer.range + margin
    };
    known.retain(|id, _| {
        let stays = grids
            .get(id)
            .is_some_and(|g| is_seen(&g.state, config.margin));
        if !stays {
            news.send(to, &GridMessage::Leave { grid: *id });
        }
        stays
    });
    // Those that are known already hear what changed.
    for (id, known) in known.iter_mut() {
        let shown = &grids[id];
        if known.scene != shown.state.scene {
            known.scene.clone_from(&shown.state.scene);
            let message = GridMessage::Scene {
                grid: *id,
                scene: known.scene.clone(),
                pose: GridPose {
                    tick,
                    transform: shown.state.transform,
                    ..shown.told
                },
            };
            news.send(to, &message);
        } else if let Some(pose) = shown.pose {
            let message = GridMessage::Pose { grid: *id, pose };
            let is_reliable = message.is_reliable();
            news.send_same(to, Same::Pose(*id), is_reliable, || message);
        }
        for (chunk, edit) in edits.get(id).into_iter().flatten() {
            if edit.cells.len() > config.most_cells {
                known.waiting.insert(*chunk);
            }
            // Those that wait are sent as they are then.
            if known.waiting.contains(chunk) {
                continue;
            }
            news.send_same(to, Same::Edit(*id, *chunk), true, || {
                let mut edit = edit.clone();
                if let Some((channel, names)) = names {
                    edit.name(*channel, &**names);
                }
                GridMessage::Edit { grid: *id, edit }
            });
        }
    }
    for (id, shown) in grids {
        if known.contains_key(id) || !is_seen(&shown.state, 0.0) {
            continue;
        }
        let message = GridMessage::Appear {
            state: Box::new(shown.state.clone()),
            tick,
            is_resting: shown.told.is_resting,
            about: source.about(*id),
        };
        news.send(to, &message);
        let waiting = source.chunks(*id).into_iter().map(|c| c.to_array());
        let new = Known {
            scene: shown.state.scene.clone(),
            waiting: waiting.collect(),
            is_complete: false,
        };
        known.insert(*id, new);
    }
    // Then as many chunks as fit, those of the nearest grid first.
    let mut open: Vec<_> = known
        .iter_mut()
        .filter(|(_, k)| !k.is_complete || !k.waiting.is_empty())
        .map(|(id, k)| (away(&grids[id].state), *id, k))
        .collect();
    open.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut left = config.chunk_bytes as isize;
    for (_, grid, known) in open {
        while left > 0
            && let Some(chunk) = known.waiting.pop_first()
        {
            let sent = news.send_same(to, Same::Chunk(grid, chunk), true, || {
                let chunk = IVec3::from(chunk);
                GridMessage::Chunk {
                    grid,
                    chunk,
                    bytes: source.chunk(grid, chunk).unwrap_or_default(),
                }
            });
            left -= sent as isize;
        }
        if known.waiting.is_empty() && !known.is_complete {
            known.is_complete = true;
            news.send(to, &GridMessage::Complete { grid });
        }
    }
}
