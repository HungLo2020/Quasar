//! Finding the grids near a ray or in a box among many.
use quasar_math::DVec3;
use quasar_spatial::{Aabb, GridConfig, Ray, SpatialGrid};

/// The world-space boxes of many grids by a key of the caller's, so that a
/// ray only looks at the grids it can reach. [`Scene`](crate::Scene) has one
/// of its own.
///
/// ```
/// use quasar_math::DVec3;
/// use quasar_voxel::GridIndex;
/// let mut ships = GridIndex::default();
/// for i in 0..1000 {
///     let corner = DVec3::new(f64::from(i) * 50.0, 0.0, 0.0);
///     ships.set(i, Some((corner, corner + 10.0)));
/// }
/// let ahead = ships.along_ray(DVec3::new(-5.0, 5.0, 5.0), DVec3::X, 100.0);
/// assert_eq!(ahead, vec![(5.0, 0), (55.0, 1)]);
/// ```
#[derive(Clone, Debug)]
pub struct GridIndex<K: Copy + Ord> {
    boxes: SpatialGrid<3, K>,
}

impl<K: Copy + Ord> Default for GridIndex<K> {
    fn default() -> Self {
        let config = GridConfig {
            // Larger grids are not sorted into cells: every search looks at
            // them.
            max_cells_per_item: 512,
            ..GridConfig::default()
        };
        Self {
            boxes: SpatialGrid::new(config).expect("a valid size"),
        }
    }
}

impl<K: Copy + Ord> GridIndex<K> {
    pub fn len(&self) -> usize {
        self.boxes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }

    /// Sets the box of a grid. Without one, or one that is not finite, it is
    /// never found.
    pub fn set(&mut self, key: K, bounds: Option<(DVec3, DVec3)>) {
        let bounds = bounds.and_then(|(a, b)| Aabb::new(a.to_array(), b.to_array()).ok());
        match bounds {
            Some(bounds) if self.boxes.contains(key) => {
                let _ = self.boxes.update(key, bounds);
            }
            Some(bounds) => {
                self.boxes.insert(key, bounds);
            }
            None => self.remove(key),
        }
    }

    pub fn remove(&mut self, key: K) {
        self.boxes.remove(key);
    }

    pub fn clear(&mut self) {
        self.boxes.clear();
    }

    /// The box that was [`set`](Self::set).
    pub fn get(&self, key: K) -> Option<(DVec3, DVec3)> {
        let bounds = self.boxes.get(key)?;
        Some((bounds.min.into(), bounds.max.into()))
    }

    /// The grids whose box a ray meets within `distance`, the nearest first,
    /// with how far away the box is.
    pub fn along_ray(&self, origin: DVec3, direction: DVec3, distance: f64) -> Vec<(f64, K)> {
        let Ok(ray) = Ray::new(origin.to_array(), direction.to_array()) else {
            return Vec::new();
        };
        let distance = distance.min(1e15);
        if distance.is_nan() || distance < 0.0 {
            return Vec::new();
        }
        // A long ray passes more places than there are grids.
        let places = distance / self.boxes.config().cell_size;
        if places > self.len() as f64 {
            let hit = |(key, bounds)| Some((ray.intersect_aabb(&bounds, distance)?.0, key));
            let mut found: Vec<(f64, K)> = self.boxes.iter().filter_map(hit).collect();
            found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            return found;
        }
        let hits = self.boxes.cast_ray(&ray, distance);
        hits.into_iter().map(|h| (h.distance, h.id)).collect()
    }

    /// The grids whose box touches a box, in order.
    pub fn in_box(&self, min: DVec3, max: DVec3) -> Vec<K> {
        let region = Aabb::new(min.to_array(), max.to_array());
        region.map_or_else(|_| Vec::new(), |r| self.boxes.query(r))
    }
}

/// The box around another one that a matrix has turned and moved.
pub fn moved_bounds((min, max): (DVec3, DVec3), place: impl Fn(DVec3) -> DVec3) -> (DVec3, DVec3) {
    let corners = (0..8).map(|i| {
        let pick = |bit: u32, axis: usize| if i >> bit & 1 == 0 { min } else { max }[axis];
        place(DVec3::new(pick(0, 0), pick(1, 1), pick(2, 2)))
    });
    corners.fold(
        (DVec3::INFINITY, DVec3::NEG_INFINITY),
        |(lo, hi), corner| (lo.min(corner), hi.max(corner)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_and_short_rays_find_the_same_grids() {
        let mut index = GridIndex::default();
        for i in 0..400u32 {
            let corner = DVec3::new(f64::from(i % 20) * 40.0, 0.0, f64::from(i / 20) * 40.0);
            index.set(i, Some((corner, corner + 8.0)));
        }
        let from = DVec3::new(-3.0, 4.0, 4.0);
        let short = index.along_ray(from, DVec3::X, 700.0);
        assert_eq!(short.len(), 18);
        // Longer than there are grids: every one is looked at.
        let long = index.along_ray(from, DVec3::X, 1e9);
        assert_eq!(long.len(), 20);
        assert_eq!(long[..18], short[..]);
        index.set(0, Some((DVec3::splat(1e6), DVec3::splat(1e6 + 1.0))));
        assert_eq!(index.along_ray(from, DVec3::X, 700.0)[0].1, 1);
        assert_eq!(index.in_box(DVec3::splat(1e6), DVec3::splat(2e6)), vec![0]);
        index.set(0, None);
        assert_eq!((index.len(), index.get(0)), (399, None));
        assert!(index.along_ray(from, DVec3::ZERO, 700.0).is_empty());
    }
}
