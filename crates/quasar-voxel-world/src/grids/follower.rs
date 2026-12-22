//! The grids that a player was told about.
use super::{GridEdit, GridMessage, GridPose, GridState, GridWire};
use quasar_math::IVec3;
use quasar_voxel::{GridId, GridTransform};
use std::collections::{BTreeMap, VecDeque};

/// What a player has to do after a message.
#[derive(Clone, Debug, PartialEq)]
pub enum GridNews {
    /// Make this grid, still without blocks.
    Appeared { grid: GridId, about: Vec<u8> },
    /// Put a chunk in place, replacing what was there. Without bytes there
    /// is no chunk any more.
    Chunk {
        grid: GridId,
        chunk: IVec3,
        bytes: Vec<u8>,
    },
    /// All of the grid is there: show it.
    Complete { grid: GridId },
    /// Change some cells.
    Edited { grid: GridId, edit: GridEdit },
    /// Put the grid in another scene.
    Scene { grid: GridId, scene: String },
    /// Take the grid out.
    Gone { grid: GridId },
}

struct Followed {
    state: GridState,
    is_complete: bool,
    poses: VecDeque<GridPose>,
}

/// So many poses are kept of a grid.
const POSES: usize = 32;

/// Reads what a [`GridHost`](super::GridHost) sends, and knows where each
/// grid is between two poses.
///
/// Draw the grids a little in the past, a few ticks behind the newest
/// message, so that there is usually a pose on either side. If none came,
/// a grid goes on as it moved for up to [`ahead`](Self::ahead) ticks and
/// then waits.
pub struct GridFollower {
    /// Ticks a grid goes on without news.
    pub ahead: f64,
    /// Ticks between two poses of a grid that moves, as at the
    /// [host](super::GridHostConfig::pose_every).
    pub pose_every: u64,
    grids: BTreeMap<GridId, Followed>,
}

impl Default for GridFollower {
    fn default() -> Self {
        Self {
            ahead: 6.0,
            pose_every: 2,
            grids: BTreeMap::new(),
        }
    }
}

impl GridFollower {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads a packet. `None` if there is nothing more to do, as for a pose.
    pub fn receive(
        &mut self,
        bytes: &[u8],
        wire: &impl GridWire,
    ) -> Result<Option<GridNews>, String> {
        Ok(self.take(wire.read(bytes)?))
    }

    /// Takes a message that was read already.
    pub fn take(&mut self, message: GridMessage) -> Option<GridNews> {
        let grid = message.grid();
        match message {
            GridMessage::Appear {
                state,
                tick,
                is_resting,
                about,
            } => {
                let pose = GridPose {
                    tick,
                    transform: state.transform,
                    velocity: state.velocity,
                    jumps: state.jumps,
                    is_resting,
                };
                let followed = Followed {
                    state: *state,
                    is_complete: false,
                    poses: VecDeque::from([pose]),
                };
                self.grids.insert(grid, followed);
                Some(GridNews::Appeared { grid, about })
            }
            GridMessage::Leave { .. } => {
                self.grids.remove(&grid)?;
                Some(GridNews::Gone { grid })
            }
            message => {
                // It may have left before a pose that took longer came.
                let followed = self.grids.get_mut(&grid)?;
                match message {
                    GridMessage::Chunk { chunk, bytes, .. } => {
                        Some(GridNews::Chunk { grid, chunk, bytes })
                    }
                    GridMessage::Complete { .. } => {
                        followed.is_complete = true;
                        Some(GridNews::Complete { grid })
                    }
                    GridMessage::Edit { edit, .. } => Some(GridNews::Edited { grid, edit }),
                    GridMessage::Pose { pose, .. } => {
                        followed.add(pose, self.pose_every);
                        None
                    }
                    GridMessage::Scene { scene, pose, .. } => {
                        followed.poses.clear();
                        followed.add(pose, self.pose_every);
                        followed.state.scene.clone_from(&scene);
                        Some(GridNews::Scene { grid, scene })
                    }
                    GridMessage::Appear { .. } | GridMessage::Leave { .. } => None,
                }
            }
        }
    }

    /// The grids in view.
    pub fn grids(&self) -> impl Iterator<Item = GridId> {
        self.grids.keys().copied()
    }

    /// A grid as it was last told.
    pub fn state(&self, grid: GridId) -> Option<&GridState> {
        Some(&self.grids.get(&grid)?.state)
    }

    /// Whether all chunks of a grid came.
    pub fn is_complete(&self, grid: GridId) -> bool {
        self.grids.get(&grid).is_some_and(|g| g.is_complete)
    }

    /// Where a grid is at a time in ticks of the host.
    pub fn transform_at(&self, grid: GridId, tick: f64) -> Option<GridTransform> {
        let poses = &self.grids.get(&grid)?.poses;
        let after = poses.partition_point(|p| p.tick as f64 <= tick);
        let Some(before) = after.checked_sub(1) else {
            return Some(poses.front()?.transform);
        };
        let a = &poses[before];
        if let Some(b) = poses.get(after) {
            if a.jumps != b.jumps {
                return Some(a.transform);
            }
            return Some(between(a, b, tick));
        }
        // Nothing newer came.
        let last = before.checked_sub(1).map(|i| &poses[i]);
        match last.filter(|l| !a.is_resting && l.jumps == a.jumps) {
            Some(last) => Some(between(last, a, tick.min(a.tick as f64 + self.ahead))),
            None => Some(a.transform),
        }
    }

    /// Forgets everything, after the connection was lost.
    pub fn clear(&mut self) {
        self.grids.clear();
    }
}

impl Followed {
    fn add(&mut self, pose: GridPose, pose_every: u64) {
        let at = self.poses.partition_point(|p| p.tick < pose.tick);
        match self.poses.get(at) {
            // It came twice.
            Some(same) if same.tick == pose.tick => return,
            // From before it came into view.
            Some(_) if at == 0 => return,
            _ => {}
        }
        self.poses.insert(at, pose);
        // It rested until just before it moved.
        if let Some(rest) = at.checked_sub(1).map(|i| self.poses[i])
            && rest.is_resting
        {
            let until = pose.tick.saturating_sub(pose_every);
            if until > rest.tick {
                self.poses.insert(
                    at,
                    GridPose {
                        tick: until,
                        ..rest
                    },
                );
            }
        }
        while self.poses.len() > POSES {
            self.poses.pop_front();
        }
        let newest = self.poses.back().expect("just added");
        let state = &mut self.state;
        let turn = newest.transform.rotation * state.transform.rotation.inverse();
        state.center = newest.transform.position + turn * (state.center - state.transform.position);
        state.transform = newest.transform;
        state.velocity = newest.velocity;
        state.jumps = newest.jumps;
    }
}

/// Also after `b`, going on in the same way.
fn between(a: &GridPose, b: &GridPose, tick: f64) -> GridTransform {
    let part = (tick - a.tick as f64) / (b.tick - a.tick).max(1) as f64;
    GridTransform::new(
        a.transform.position.lerp(b.transform.position, part),
        a.transform.rotation.slerp(b.transform.rotation, part),
    )
}
