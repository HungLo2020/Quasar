//! Which grids are in the game, by the parts of the world that are loaded.
use super::{GridIndex, GridPlace};
use quasar_math::DVec3;
use quasar_voxel::GridId;
use quasar_world::{Cell, Neighborhood};
use std::collections::{BTreeMap, BTreeSet};

/// What to do now: see [`GridAreas::plan`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GridPlan {
    /// Load these and put them in the scene.
    pub load: Vec<GridId>,
    /// Save these and take them out.
    pub unload: Vec<GridId>,
}

/// Loads and unloads grids together with the world around them.
///
/// A grid belongs to the area that its middle is in: a chunk column of the
/// world, say. It comes when that area is loaded and goes when it is not
/// loaded any more, with its number and everything else. Grids that hang
/// together by joints come and go together, as long as one of them is in a
/// loaded area.
///
/// ```
/// use quasar_math::DVec3;
/// use quasar_voxel::GridId;
/// use quasar_voxel_world::grids::{GridAreas, GridIndex, GridPlace};
/// use quasar_world::{Cell, Neighborhood};
///
/// # let index = GridIndex::default();
/// let mut areas = GridAreas::new(16.0, Neighborhood::Columns);
/// // Each tick: which areas there are, and where the grids went.
/// areas.set_areas("land", [Cell::column(0, 0), Cell::column(1, 0)]);
/// let place = GridPlace {
///     scene: "land".into(),
///     center: DVec3::new(40.0, 5.0, 0.0),
///     radius: 4.0,
///     joined: Vec::new(),
/// };
/// areas.is_at(GridId(3), place);
/// let plan = areas.plan(&index);
/// assert_eq!(plan.unload, [GridId(3)], "it sailed out of what is loaded");
/// ```
#[derive(Clone, Debug)]
pub struct GridAreas {
    size: f64,
    neighborhood: Neighborhood,
    areas: BTreeMap<String, BTreeSet<Cell>>,
    /// Areas that came since the last plan.
    new: Vec<(String, Cell)>,
    grids: BTreeMap<GridId, GridPlace>,
}

impl GridAreas {
    /// Areas of `size` metres.
    pub fn new(size: f64, neighborhood: Neighborhood) -> Self {
        Self {
            size,
            neighborhood,
            areas: BTreeMap::new(),
            new: Vec::new(),
            grids: BTreeMap::new(),
        }
    }

    /// The area that a point is in.
    pub fn area_of(&self, point: DVec3) -> Cell {
        Cell::containing(point.to_array(), self.size, self.neighborhood)
    }

    /// Says which areas of a scene are loaded now. None, when it closes.
    pub fn set_areas(&mut self, scene: &str, areas: impl IntoIterator<Item = Cell>) {
        let now: BTreeSet<Cell> = areas.into_iter().collect();
        let before = self.areas.remove(scene).unwrap_or_default();
        let new = now.difference(&before);
        self.new.extend(new.map(|a| (scene.to_owned(), *a)));
        if !now.is_empty() {
            self.areas.insert(scene.to_owned(), now);
        }
    }

    /// Says where a grid of the game is: every tick, or when it moved. New
    /// grids too.
    pub fn is_at(&mut self, grid: GridId, place: GridPlace) {
        self.grids.insert(grid, place);
    }

    /// Says that a grid is no longer in the game, or could not be loaded.
    pub fn is_gone(&mut self, grid: GridId) {
        self.grids.remove(&grid);
    }

    /// The grids that are in the game or being loaded.
    pub fn grids(&self) -> impl Iterator<Item = GridId> {
        self.grids.keys().copied()
    }

    /// Looks at all areas again with the next plan: after stored grids were
    /// taken to a scene that is open.
    pub fn look_again(&mut self) {
        let areas = self.areas.iter();
        self.new = areas
            .flat_map(|(scene, all)| all.iter().map(|a| (scene.clone(), *a)))
            .collect();
    }

    fn is_loaded(&self, place: &GridPlace) -> bool {
        let areas = self.areas.get(&place.scene);
        areas.is_some_and(|a| a.contains(&self.area_of(place.center)))
    }

    /// What has to come and go. Commit what goes before the next plan, so
    /// that the index knows where it was left.
    pub fn plan(&mut self, index: &GridIndex) -> GridPlan {
        let mut plan = GridPlan::default();
        // Together by joints, from both sides.
        let mut joined: BTreeMap<GridId, Vec<GridId>> = BTreeMap::new();
        for (grid, place) in &self.grids {
            for other in place.joined.iter().filter(|o| self.grids.contains_key(o)) {
                joined.entry(*grid).or_default().push(*other);
                joined.entry(*other).or_default().push(*grid);
            }
        }
        let mut seen = BTreeSet::new();
        for grid in self.grids.keys() {
            if !seen.insert(*grid) {
                continue;
            }
            let mut group = vec![*grid];
            let mut next = 0;
            while let Some(one) = group.get(next).copied() {
                next += 1;
                for other in joined.get(&one).into_iter().flatten() {
                    if seen.insert(*other) {
                        group.push(*other);
                    }
                }
            }
            if !group.iter().any(|g| self.is_loaded(&self.grids[g])) {
                plan.unload.extend(group);
            }
        }
        for grid in &plan.unload {
            self.grids.remove(grid);
        }
        for (scene, area) in std::mem::take(&mut self.new) {
            if !self.areas.get(&scene).is_some_and(|a| a.contains(&area)) {
                continue;
            }
            for grid in index.in_area(&scene, area, self.size, self.neighborhood) {
                for grid in index.joined(grid) {
                    // The index has the old place of those that go now.
                    if self.grids.contains_key(&grid) || plan.unload.contains(&grid) {
                        continue;
                    }
                    let place = index.get(grid).expect("in the index");
                    self.grids.insert(grid, place.clone());
                    plan.load.push(grid);
                }
            }
        }
        plan.load.sort_unstable();
        plan.unload.sort_unstable();
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(scene: &str, x: f64, joined: &[u64]) -> GridPlace {
        GridPlace {
            scene: scene.into(),
            center: DVec3::new(x, 0.0, 0.0),
            radius: 2.0,
            joined: joined.iter().map(|id| GridId(*id)).collect(),
        }
    }

    #[track_caller]
    fn check(areas: &mut GridAreas, index: &GridIndex, load: &[u64], unload: &[u64]) {
        let ids = |ids: &[u64]| ids.iter().map(|id| GridId(*id)).collect();
        let expected = GridPlan {
            load: ids(load),
            unload: ids(unload),
        };
        assert_eq!(areas.plan(index), expected);
    }

    #[test]
    fn grids_come_and_go_with_their_area_wherever_they_went() {
        let mut index = GridIndex::default();
        index.set(GridId(1), place("land", 5.0, &[]));
        index.set(GridId(2), place("land", 100.0, &[]));
        index.set(GridId(3), place("moon", 5.0, &[]));
        let mut areas = GridAreas::new(16.0, Neighborhood::Columns);
        let column = |x| Cell::column(x, 0);
        areas.set_areas("land", [column(0), column(1)]);
        check(&mut areas, &index, &[1], &[]);
        check(&mut areas, &index, &[], &[]);
        // It moves within what is loaded, and its first area goes.
        areas.is_at(GridId(1), place("land", 20.0, &[]));
        areas.set_areas("land", [column(1)]);
        check(&mut areas, &index, &[], &[]);
        // It leaves, and comes back from where it was left.
        areas.is_at(GridId(1), place("land", 40.0, &[]));
        check(&mut areas, &index, &[], &[1]);
        index.set(GridId(1), place("land", 40.0, &[]));
        areas.set_areas("land", [column(0), column(1)]);
        check(&mut areas, &index, &[], &[]);
        areas.set_areas("land", [column(2)]);
        check(&mut areas, &index, &[1], &[]);
        areas.set_areas("land", []);
        areas.set_areas("moon", [column(0)]);
        check(&mut areas, &index, &[3], &[1]);
        // One is taken to the scene that is open.
        index.set(GridId(2), place("moon", 6.0, &[]));
        areas.look_again();
        check(&mut areas, &index, &[2], &[]);
    }

    #[test]
    fn joined_grids_stay_together() {
        let mut index = GridIndex::default();
        index.set(GridId(1), place("land", 5.0, &[]));
        index.set(GridId(2), place("land", 500.0, &[1]));
        let mut areas = GridAreas::new(16.0, Neighborhood::Volume);
        areas.set_areas("land", [Cell::new(0, 0, 0)]);
        check(&mut areas, &index, &[1, 2], &[]);
        check(&mut areas, &index, &[], &[]);
        areas.is_at(GridId(1), place("land", 50.0, &[]));
        check(&mut areas, &index, &[], &[1, 2]);
    }
}
