//! Saving moving grids and sharing them with other players: ships, vehicles,
//! falling pieces, anything built of blocks that has a place of its own.
//!
//! Guide with examples: `docs/moving-grids.md`.
//!
//! **Saving.** A [`GridStore`] keeps every grid of a game in one folder,
//! whichever scene it is in: its chunks in any [`CellStore`], and a readable
//! [`GridRecord`] with its place, speed, bodies and joints. A [`GridCommit`]
//! is saved whole or not at all. [`GridSaver`] does it in the background,
//! [`GridIndex`] finds grids by scene and place, and [`GridAreas`] says which
//! come and go with the world around them. [`GridChunkCodec`] writes chunks
//! with the game's own data for each cell.
//!
//! **Sharing.** A [`GridHost`] says what each player has to be told: a whole
//! grid when it comes into view, then only the cells that change, and its
//! place only while it moves. A [`GridFollower`] reads that at the player's
//! end and knows where each grid is between two messages. Both work with any
//! network code, and [`GridWire`] with any format.
//!
//! It works with grids of any kind, whatever a game keeps them in.
//!
//! [`CellStore`]: quasar_world::CellStore
//!
//! ```
//! use quasar_math::{DVec3, IVec3};
//! use quasar_voxel::{Cube16, GridTransform, Schema, StorageKind, Volume};
//! use quasar_voxel_world::grids::*;
//! use quasar_world::Cell;
//! use std::sync::Arc;
//!
//! # let folder = tempfile::tempdir().unwrap();
//! # let folder = folder.path().join("grids");
//! let mut schema = Schema::new();
//! let block = schema.channel("block", StorageKind::Paletted, 0u16);
//! let schema = Arc::new(schema);
//! let codec = GridChunkCodec::<Cube16>::new(schema.clone());
//! let mut ship = Volume::<Cube16>::with_schema(schema);
//! ship.set(block, IVec3::new(3, 0, 5), 7);
//!
//! let saver = GridSaver::new(GridStore::open_regions(&folder).unwrap()).unwrap();
//! let id = saver.allocate_id();
//! let mut record = GridRecord::new(id, "sea", GridTransform::default());
//! record.transform.position = DVec3::new(120.0, 0.0, 40.0);
//! record.bounds = Some([IVec3::ZERO, IVec3::new(15, 15, 15)]);
//! let mut commit = GridCommit::new();
//! commit.put(record);
//! for at in ship.chunk_coords() {
//!     let bytes = codec.write(ship.chunk(at).unwrap(), &ChunkData::default());
//!     commit.chunk(id, Cell::new(at.x, at.y, at.z), bytes);
//! }
//! saver.commit(commit).unwrap();
//!
//! let near = saver.index(|grids| grids.near("sea", DVec3::new(100.0, 0.0, 40.0), 50.0));
//! assert_eq!(near, [id]);
//! let stored = saver.load(id).wait().unwrap().unwrap();
//! let (chunk, _) = codec.read(&stored.chunks[0].1).unwrap();
//! assert_eq!(chunk.get(block, quasar_math::UVec3::new(3, 0, 5)), 7);
//! ```
mod areas;
mod chunk;
mod follower;
mod host;
mod index;
mod record;
mod saver;
mod share;
mod store;

pub use areas::{GridAreas, GridPlan};
pub use chunk::{ChunkData, GridChunkCodec, Pieces, ValueNames};
pub use follower::{GridFollower, GridNews};
pub use host::{GridHost, GridHostConfig, GridPacket, GridSource, GridViewer};
pub use index::{GridIndex, GridPlace};
pub use record::{BodyRecord, GridRecord, GridVelocity, JointEnd, JointRecord, carried};
pub use saver::{GridJob, GridSaver};
pub use share::{CompactWire, GridEdit, GridMessage, GridPose, GridState, GridWire};
pub use store::{GridCommit, GridError, GridStore, StoredGrid};
