//! What a host says to players about grids.
use super::chunk::{Named, renumbered};
use super::{GridVelocity, ValueNames};
use quasar_math::{DVec3, IVec3};
use quasar_voxel::{Change, ChunkLayout, GridId, GridKind, GridTransform, Volume};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A grid as the host knows it now, without its blocks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridState {
    pub id: GridId,
    pub scene: String,
    pub kind: GridKind,
    /// Metres per cell.
    pub cell_size: f64,
    pub transform: GridTransform,
    pub velocity: GridVelocity,
    /// The middle of the grid.
    pub center: DVec3,
    /// How far it reaches from there.
    pub radius: f64,
    /// Goes up by one each time the grid is put somewhere else at once, so
    /// that nobody sees it fly there.
    pub jumps: u8,
}

impl From<&super::GridRecord> for GridState {
    fn from(record: &super::GridRecord) -> Self {
        let (center, radius) = record.sphere();
        Self {
            id: record.id,
            scene: record.scene.clone(),
            kind: record.kind,
            cell_size: record.cell_size,
            transform: record.transform,
            velocity: record.velocity,
            center,
            radius,
            jumps: 0,
        }
    }
}

/// Where a grid was in a tick of the host.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridPose {
    pub tick: u64,
    pub transform: GridTransform,
    pub velocity: GridVelocity,
    /// See [`GridState::jumps`].
    pub jumps: u8,
    /// It stays there until the next pose.
    pub is_resting: bool,
}

/// Cells that changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GridEdit {
    /// The channel, the cell and its new value, in the order they changed.
    pub cells: Vec<(u16, IVec3, u32)>,
    /// The channel whose values have names, and the names of those that are
    /// used: see [`ValueNames`].
    pub names: Option<(u16, Vec<(u32, String)>)>,
    /// Game data of cells that changed, or is gone.
    pub data: Vec<(IVec3, String, Option<Vec<u8>>)>,
}

impl GridEdit {
    /// The new values, for games that take them from `Volume::apply`.
    pub fn from_changes(changes: &[Change]) -> Self {
        let cells = changes.iter().map(|c| (c.channel, c.voxel, c.new));
        Self {
            cells: cells.collect(),
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.data.is_empty()
    }

    pub(super) fn name(&mut self, channel: u16, names: &dyn ValueNames) {
        let of = self.cells.iter().filter(|c| c.0 == channel);
        let values: std::collections::BTreeSet<u32> = of.map(|c| c.2).collect();
        let name = |v| Some((v, names.name(v)?.into_owned()));
        let named: Named = values.into_iter().filter_map(name).collect();
        self.names = (!named.is_empty()).then_some((channel, named));
    }

    /// Gives the values the numbers they have here. Without `names` they are
    /// taken to be the same everywhere.
    pub fn renumber(&mut self, names: &dyn ValueNames) -> Result<(), String> {
        let Some((channel, named)) = self.names.take() else {
            return Ok(());
        };
        let changed = renumbered(&named, names)?;
        for cell in self.cells.iter_mut().filter(|c| c.0 == channel) {
            cell.2 = changed.get(&cell.2).copied().unwrap_or(cell.2);
        }
        Ok(())
    }

    /// Makes the changes in a volume, and says what changed. Fails before it
    /// changes anything if there is no such channel.
    pub fn apply<L: ChunkLayout>(&self, volume: &mut Volume<L>) -> Result<Vec<Change>, String> {
        let channels = volume.schema().len();
        if let Some(c) = self.cells.iter().find(|c| usize::from(c.0) >= channels) {
            return Err(format!("there is no channel {}", c.0));
        }
        let mut changes = Vec::new();
        for &(channel, voxel, new) in &self.cells {
            let old = volume.set_raw(usize::from(channel), voxel, new);
            if old != new {
                changes.push(Change {
                    channel,
                    voxel,
                    old,
                    new,
                });
            }
        }
        Ok(changes)
    }
}

/// What a host tells a player.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum GridMessage {
    /// A grid came into view. Its chunks follow.
    Appear {
        state: Box<GridState>,
        tick: u64,
        is_resting: bool,
        /// From [`GridSource::about`](super::GridSource::about).
        about: Vec<u8>,
    },
    /// A chunk as it is now, instead of what was there. No bytes if it is
    /// empty.
    Chunk {
        grid: GridId,
        chunk: IVec3,
        bytes: Vec<u8>,
    },
    /// All chunks of a grid that came into view are there.
    Complete { grid: GridId },
    /// Some cells changed.
    Edit { grid: GridId, edit: GridEdit },
    /// Where a grid that moves is.
    Pose { grid: GridId, pose: GridPose },
    /// A grid went to another scene, and the player with it.
    Scene {
        grid: GridId,
        scene: String,
        pose: GridPose,
    },
    /// A grid is out of view or doesn't exist any more.
    Leave { grid: GridId },
}

impl GridMessage {
    pub fn grid(&self) -> GridId {
        match self {
            Self::Appear { state, .. } => state.id,
            Self::Chunk { grid, .. }
            | Self::Complete { grid }
            | Self::Edit { grid, .. }
            | Self::Pose { grid, .. }
            | Self::Scene { grid, .. }
            | Self::Leave { grid } => *grid,
        }
    }

    /// Whether it has to arrive, in order. The others can get lost: there is
    /// a newer one soon.
    pub fn is_reliable(&self) -> bool {
        !matches!(self, Self::Pose { pose, .. } if !pose.is_resting)
    }
}

/// How messages are written: a game can have a format of its own.
pub trait GridWire: Send + Sync {
    fn write(&self, message: &GridMessage) -> Vec<u8>;
    fn read(&self, bytes: &[u8]) -> Result<GridMessage, String>;
}

/// Quasar's own compact format.
#[derive(Clone, Copy, Debug, Default)]
pub struct CompactWire;

impl GridWire for CompactWire {
    fn write(&self, message: &GridMessage) -> Vec<u8> {
        postcard::to_allocvec(message).expect("plain data")
    }

    fn read(&self, bytes: &[u8]) -> Result<GridMessage, String> {
        let (message, rest) =
            postcard::take_from_bytes(bytes).map_err(|e| format!("not about a grid: {e}"))?;
        match rest {
            [] => Ok(message),
            _ => Err("trailing bytes after a message about a grid".into()),
        }
    }
}

/// The chunks that cells are in, for a chunk of `edge` cells.
pub(super) fn by_chunk(edit: GridEdit, edge: i32) -> BTreeMap<[i32; 3], GridEdit> {
    let chunk = |cell: IVec3| cell.div_euclid(IVec3::splat(edge)).to_array();
    let mut all: BTreeMap<_, GridEdit> = BTreeMap::new();
    for cell in edit.cells {
        all.entry(chunk(cell.1)).or_default().cells.push(cell);
    }
    for data in edit.data {
        all.entry(chunk(data.0)).or_default().data.push(data);
    }
    all
}
