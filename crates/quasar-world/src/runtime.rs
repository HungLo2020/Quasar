//! Runtime integration: levels and streamers as a resource, and
//! [`StreamingSource`] components that hold tickets around their entities.
//!
//! [`update_streaming`] runs in `TickEnd`: it moves each source's ticket to
//! the cell under its `GlobalTransform` (sources in entity order), drops the
//! tickets of removed or despawned sources, then updates every level in id
//! order and stores the plans. Game systems that load and unload cells run
//! after it and read [`WorldStreams::plan`].

use crate::cell::{Cell, LevelDesc, LevelId, Levels};
use crate::graph::{TicketId, TicketKind};
use crate::stream::{StreamConfig, StreamPlan, Streamer};
use quasar_components::{GlobalTransform, InLevel, Origins};
use quasar_ecs::prelude::*;
use quasar_runtime::{App, Plugin, TickEnd};
use std::collections::BTreeMap;

/// The ticket kind used for streaming sources.
pub const SOURCE_TICKET: TicketKind = TicketKind::new("source");

/// Keeps cells within `radius` steps of this entity loaded in `level`.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamingSource {
    pub level: LevelId,
    pub radius: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SourceState {
    level: LevelId,
    cell: Cell,
    radius: u32,
    ticket: TicketId,
}

/// Every level, its streamer and its latest plan.
#[derive(Resource, Default)]
pub struct WorldStreams {
    levels: Levels,
    streamers: BTreeMap<LevelId, Streamer>,
    plans: BTreeMap<LevelId, StreamPlan>,
    sources: BTreeMap<Entity, SourceState>,
    tick: u64,
}

impl WorldStreams {
    /// Adds a level (or returns the existing one with that name) streamed
    /// with `config`.
    pub fn add_level(&mut self, desc: LevelDesc, config: StreamConfig) -> LevelId {
        let config = StreamConfig {
            neighborhood: desc.neighborhood,
            ..config
        };
        let id = self.levels.add(desc);
        self.streamers
            .entry(id)
            .or_insert_with(|| Streamer::new(config));
        id
    }

    pub fn levels(&self) -> &Levels {
        &self.levels
    }

    pub fn streamer(&self, level: LevelId) -> Option<&Streamer> {
        self.streamers.get(&level)
    }

    /// For game tickets (forced cells, spawn areas, portals) and for
    /// reporting completed loads.
    pub fn streamer_mut(&mut self, level: LevelId) -> Option<&mut Streamer> {
        self.streamers.get_mut(&level)
    }

    /// The plan from the latest update of `level`.
    pub fn plan(&self, level: LevelId) -> Option<&StreamPlan> {
        self.plans.get(&level)
    }

    /// The number of updates so far.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Updates sources and levels. Exposed for host-driven games that run
    /// streaming outside the runtime's schedules.
    pub fn update(&mut self, sources: &[(Entity, StreamingSource, [f64; 3])]) {
        self.tick += 1;
        let current: BTreeMap<Entity, (StreamingSource, [f64; 3])> =
            sources.iter().map(|(e, s, p)| (*e, (*s, *p))).collect();
        let gone: Vec<Entity> = self
            .sources
            .keys()
            .filter(|e| !current.contains_key(e))
            .copied()
            .collect();
        for entity in gone {
            let state = self.sources.remove(&entity).expect("source");
            if let Some(streamer) = self.streamers.get_mut(&state.level) {
                streamer.remove_ticket(state.ticket);
            }
        }
        for (entity, (source, position)) in current {
            let Some(desc) = self.levels.get(source.level) else {
                continue;
            };
            let cell = Cell::containing(position, desc.cell_size, desc.neighborhood);
            let previous = self.sources.get(&entity).copied();
            if previous.is_some_and(|p| {
                p.level == source.level && p.cell == cell && p.radius == source.radius
            }) {
                continue;
            }
            if let Some(p) = previous
                && let Some(streamer) = self.streamers.get_mut(&p.level)
            {
                streamer.remove_ticket(p.ticket);
            }
            let Some(streamer) = self.streamers.get_mut(&source.level) else {
                self.sources.remove(&entity);
                continue;
            };
            let ticket = streamer.add_source(SOURCE_TICKET, cell, source.radius);
            self.sources.insert(
                entity,
                SourceState {
                    level: source.level,
                    cell,
                    radius: source.radius,
                    ticket,
                },
            );
        }
        let tick = self.tick;
        self.plans = self
            .streamers
            .iter_mut()
            .map(|(id, s)| (*id, s.update(tick)))
            .collect();
    }
}

/// Collects sources and updates every level. Runs in `TickEnd`.
pub fn update_streaming(
    sources: Query<(
        Entity,
        &StreamingSource,
        Option<&GlobalTransform>,
        Option<&InLevel>,
    )>,
    origins: Option<Res<Origins>>,
    mut streams: ResMut<WorldStreams>,
) {
    let mut list: Vec<(Entity, StreamingSource, [f64; 3])> = sources
        .iter()
        .map(|(e, s, t, level)| {
            let p = t.map(|t| t.translation()).unwrap_or_default();
            let level = level.copied().unwrap_or_default();
            let p = origins
                .as_ref()
                .map_or(p.as_dvec3(), |o| o.to_world(level, p));
            (e, *s, p.to_array())
        })
        .collect();
    list.sort_unstable_by_key(|(e, _, _)| *e);
    streams.update(&list);
}

/// Adds [`WorldStreams`] and runs [`update_streaming`] at the end of every
/// tick.
#[derive(Default)]
pub struct WorldPlugin;

impl Plugin for WorldPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WorldStreams>()
            .add_systems(TickEnd, update_streaming);
    }
}
