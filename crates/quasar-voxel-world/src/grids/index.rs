//! Which grids there are, by scene and place.
use super::GridRecord;
use quasar_math::DVec3;
use quasar_voxel::GridId;
use quasar_world::{Cell, Neighborhood};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The edge of the cubes that grids are sorted into, in metres.
const BUCKET: f64 = 256.0;

/// Where a grid was saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GridPlace {
    pub scene: String,
    /// The middle of the grid.
    pub center: DVec3,
    /// How far it reaches from there.
    pub radius: f64,
    /// Grids that its own joints hold on to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joined: Vec<GridId>,
}

impl From<&GridRecord> for GridPlace {
    fn from(record: &GridRecord) -> Self {
        let (center, radius) = record.sphere();
        Self {
            scene: record.scene.clone(),
            center,
            radius,
            joined: record.joined(),
        }
    }
}

type Bucket = [i64; 3];

fn bucket(at: DVec3) -> Bucket {
    [at.x, at.y, at.z].map(|v| (v / BUCKET).floor() as i64)
}

#[derive(Clone, Debug, Default)]
struct InScene {
    buckets: HashMap<Bucket, BTreeSet<GridId>>,
    /// At least as large as the largest grid in it.
    reach: f64,
}

/// All saved grids by scene and position, so that only those near a player
/// have to be read.
#[derive(Clone, Debug, Default)]
pub struct GridIndex {
    places: BTreeMap<GridId, GridPlace>,
    scenes: BTreeMap<String, InScene>,
    /// For each grid those whose joints hold on to it.
    held_by: BTreeMap<GridId, BTreeSet<GridId>>,
    /// The next new grid's number.
    next: u64,
}

impl GridIndex {
    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    pub fn get(&self, grid: GridId) -> Option<&GridPlace> {
        self.places.get(&grid)
    }

    pub fn contains(&self, grid: GridId) -> bool {
        self.places.contains_key(&grid)
    }

    /// Every grid, by number.
    pub fn iter(&self) -> impl Iterator<Item = (GridId, &GridPlace)> {
        self.places.iter().map(|(id, place)| (*id, place))
    }

    /// The scenes that have grids.
    pub fn scenes(&self) -> impl Iterator<Item = &str> {
        self.scenes.keys().map(String::as_str)
    }

    /// Grids whose sphere reaches into the box, by number.
    pub fn in_box(&self, scene: &str, min: DVec3, max: DVec3) -> Vec<GridId> {
        self.find(scene, min, max, |place| {
            let nearest = place.center.clamp(min, max);
            (place.center - nearest).length() <= place.radius
        })
    }

    /// Grids that reach within `distance` of a point, by number.
    pub fn near(&self, scene: &str, point: DVec3, distance: f64) -> Vec<GridId> {
        let around = DVec3::splat(distance);
        self.find(scene, point - around, point + around, |place| {
            (place.center - point).length() <= place.radius + distance
        })
    }

    /// Grids whose middle is in a cell of the world, for loading them
    /// together with it.
    pub fn in_area(
        &self,
        scene: &str,
        area: Cell,
        size: f64,
        neighborhood: Neighborhood,
    ) -> Vec<GridId> {
        let far = DVec3::INFINITY;
        let corner = DVec3::new(area.x.into(), area.y.into(), area.z.into()) * size;
        let (mut min, mut max) = (corner, corner + DVec3::splat(size));
        match neighborhood {
            Neighborhood::Columns => (min.y, max.y) = (-far.y, far.y),
            Neighborhood::Plane => (min.z, max.z) = (-far.z, far.z),
            Neighborhood::Volume => {}
        }
        self.find(scene, min, max, |place| {
            Cell::containing(place.center.to_array(), size, neighborhood) == area
        })
    }

    fn find(
        &self,
        scene: &str,
        min: DVec3,
        max: DVec3,
        fits: impl Fn(&GridPlace) -> bool,
    ) -> Vec<GridId> {
        let Some(scene) = self.scenes.get(scene) else {
            return Vec::new();
        };
        let reach = DVec3::splat(scene.reach);
        let (min, max) = (bucket(min - reach), bucket(max + reach));
        let count: f64 = (0..3)
            .map(|i| max[i] as f64 - min[i] as f64 + 1.0)
            .product();
        let mut found = Vec::new();
        let mut look = |grids: &BTreeSet<GridId>| {
            let fit = grids.iter().filter(|id| fits(&self.places[id]));
            found.extend(fit.copied());
        };
        if count > scene.buckets.len() as f64 {
            for (at, grids) in &scene.buckets {
                if (0..3).all(|i| (min[i]..=max[i]).contains(&at[i])) {
                    look(grids);
                }
            }
        } else {
            for x in min[0]..=max[0] {
                for y in min[1]..=max[1] {
                    for z in min[2]..=max[2] {
                        scene.buckets.get(&[x, y, z]).map(&mut look);
                    }
                }
            }
        }
        found.sort_unstable();
        found
    }

    /// A grid and all that hang together with it by joints, by number.
    pub fn joined(&self, grid: GridId) -> Vec<GridId> {
        let mut all = BTreeSet::from([grid]);
        let mut open = vec![grid];
        while let Some(id) = open.pop() {
            let holds = self.places.get(&id).into_iter().flat_map(|p| &p.joined);
            let held_by = self.held_by.get(&id).into_iter().flatten();
            for other in holds.chain(held_by) {
                if self.places.contains_key(other) && all.insert(*other) {
                    open.push(*other);
                }
            }
        }
        all.into_iter().collect()
    }

    /// A number that no grid had before.
    pub fn allocate_id(&mut self) -> GridId {
        let id = GridId(self.next.max(1));
        self.next = id.0 + 1;
        id
    }

    pub(super) fn next(&self) -> u64 {
        self.next
    }

    /// Makes new grids start at `next` or later.
    pub(super) fn skip_to(&mut self, next: u64) {
        self.next = self.next.max(next);
    }

    pub(super) fn set(&mut self, grid: GridId, place: GridPlace) {
        self.remove(grid);
        self.skip_to(grid.0.saturating_add(1));
        let scene = self.scenes.entry(place.scene.clone()).or_default();
        let bucket = scene.buckets.entry(bucket(place.center)).or_default();
        bucket.insert(grid);
        scene.reach = scene.reach.max(place.radius);
        for other in &place.joined {
            self.held_by.entry(*other).or_default().insert(grid);
        }
        self.places.insert(grid, place);
    }

    pub(super) fn remove(&mut self, grid: GridId) -> Option<GridPlace> {
        let place = self.places.remove(&grid)?;
        for other in &place.joined {
            if let Some(by) = self.held_by.get_mut(other) {
                by.remove(&grid);
                if by.is_empty() {
                    self.held_by.remove(other);
                }
            }
        }
        let scene = self.scenes.get_mut(&place.scene).expect("its scene");
        let at = bucket(place.center);
        let grids = scene.buckets.get_mut(&at).expect("its bucket");
        grids.remove(&grid);
        if grids.is_empty() {
            scene.buckets.remove(&at);
        }
        if scene.buckets.is_empty() {
            self.scenes.remove(&place.scene);
        }
        Some(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(scene: &str, x: f64, radius: f64, joined: &[u64]) -> GridPlace {
        GridPlace {
            scene: scene.into(),
            center: DVec3::new(x, 0.0, 0.0),
            radius,
            joined: joined.iter().map(|id| GridId(*id)).collect(),
        }
    }

    fn ids(found: Vec<GridId>) -> Vec<u64> {
        found.into_iter().map(|id| id.0).collect()
    }

    #[test]
    fn grids_are_found_by_scene_and_place() {
        let mut index = GridIndex::default();
        index.set(GridId(1), place("a", 10.0, 5.0, &[]));
        index.set(GridId(2), place("a", 5000.0, 600.0, &[]));
        index.set(GridId(3), place("b", 10.0, 5.0, &[]));
        assert_eq!(ids(index.near("a", DVec3::ZERO, 5.0)), [1]);
        assert_eq!(ids(index.near("a", DVec3::ZERO, 4.0)), [0u64; 0]);
        // A large one is found by its edge.
        assert_eq!(ids(index.near("a", DVec3::X * 4400.0, 1.0)), [2]);
        assert_eq!(ids(index.near("a", DVec3::ZERO, f64::INFINITY)), [1, 2]);
        let (min, max) = (DVec3::splat(-1.0), DVec3::splat(6.0));
        assert_eq!(ids(index.in_box("b", min, max)), [3]);
        let area = |x, scene| index.in_area(scene, Cell::column(x, 0), 16.0, Neighborhood::Columns);
        assert_eq!(ids(area(0, "a")), [1]);
        assert_eq!(ids(area(312, "a")), [2]);
        assert!(area(1, "a").is_empty() && area(0, "c").is_empty());

        index.set(GridId(1), place("b", 700.0, 5.0, &[]));
        assert!(index.near("a", DVec3::ZERO, 100.0).is_empty());
        assert_eq!(ids(index.near("b", DVec3::ZERO, 1e4)), [1, 3]);
        index.remove(GridId(3));
        assert_eq!(index.allocate_id(), GridId(4));
    }

    #[test]
    fn joints_hold_grids_together_from_both_sides() {
        let mut index = GridIndex::default();
        index.set(GridId(1), place("a", 0.0, 1.0, &[2]));
        index.set(GridId(2), place("a", 0.0, 1.0, &[]));
        index.set(GridId(3), place("a", 0.0, 1.0, &[2, 8]));
        index.set(GridId(4), place("a", 0.0, 1.0, &[]));
        assert_eq!(ids(index.joined(GridId(2))), [1, 2, 3]);
        assert_eq!(ids(index.joined(GridId(4))), [4]);
        index.set(GridId(1), place("a", 0.0, 1.0, &[]));
        assert_eq!(ids(index.joined(GridId(2))), [2, 3]);
    }
}
