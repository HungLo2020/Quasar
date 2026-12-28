//! What stands in the way in 3D, and what can be stood on.
use quasar_physics::dim3::{ONE_WAY, PhysicsWorld, Pose};
use quasar_physics::rapier3d as rapier;
use rapier::math::Vector;
use rapier::parry::bounding_volume::Aabb;
use rapier::parry::query::{Ray, intersection_test};
use rapier::parry::shape::Capsule;

include!("ground.rs");

fn area(aabb: &Aabb) -> [[f32; 2]; 2] {
    [[aabb.mins.x, aabb.mins.z], [aabb.maxs.x, aabb.maxs.z]]
}

fn in_the_way(kind: Kind) -> bool {
    kind != Kind::Ladder
}

fn still(a: &Pose, b: &Pose) -> bool {
    same_place(a.translation.to_array(), b.translation.to_array(), 1e-3)
        && a.rotation.dot(b.rotation).abs() > 1.0 - 1e-6
}

/// Everything that can be stood on or bumped into.
pub(super) struct Standing {
    parts: Parts,
    #[cfg(feature = "terrain")]
    lands: super::land::Lands,
    #[cfg(feature = "water")]
    waters: super::water::Waters,
}

impl<K: Copy + Ord> Watch<K> {
    pub fn standing(
        &self,
        #[cfg(feature = "terrain")] lands: super::land::Lands,
        #[cfg(feature = "water")] waters: super::water::Waters,
    ) -> Arc<dyn Ground> {
        Arc::new(Standing {
            parts: self.parts(),
            #[cfg(feature = "terrain")]
            lands,
            #[cfg(feature = "water")]
            waters,
        })
    }
}

impl Ground for Standing {
    #[cfg(all(feature = "crowd3d", feature = "navmesh"))]
    fn areas(&self) -> super::Areas {
        let areas = self.parts.all_areas();
        #[cfg(feature = "terrain")]
        let areas = areas.chain(self.lands.areas());
        areas.collect()
    }

    fn tile(&self, fit: &Fit, cell: f32, at: (i32, i32)) -> Tile {
        let (least, most) = super::map::bounds(at, cell, fit.radius);
        #[cfg(feature = "terrain")]
        let lands = self.lands.near(fit, least, most);
        let near: Vec<Close> = self
            .parts
            .in_area(fit, least, most)
            .map(Close::new)
            .collect();
        // It is above steps, which are no obstacle.
        let radius = (fit.radius * super::map::SLACK).min((fit.height - fit.step).max(0.02) / 2.0);
        let feet = fit.step + 0.02 * fit.radius + radius;
        let body = Capsule::new_y(((fit.height - radius - feet) / 2.0).max(0.0), radius);
        let up = feet.midpoint((fit.height - radius).max(feet));
        let flattest = fit.slope.cos() - 1e-3;
        let mut tops = Vec::new();
        #[cfg_attr(not(feature = "water"), expect(unused_mut))]
        let mut tile = Tile::new(at, cell, |[x, z], floors| {
            tops.clear();
            for close in &near {
                if close.part.touches([x, z], [x, z]) {
                    close.surfaces([x, z], cell, flattest, &mut tops);
                }
            }
            #[cfg(feature = "terrain")]
            tops.extend(lands.iter().filter_map(|land| land.top([x, z])));
            tops.sort_unstable_by(f32::total_cmp);
            // Of tops less than a step apart it stands on the highest.
            let mut above = f32::MAX;
            tops.reverse();
            tops.retain(|top| {
                let kept = above - top > fit.step.max(1e-3 * top.abs().max(1.0));
                if kept {
                    above = *top;
                }
                kept
            });
            let least = [x - fit.radius, z - fit.radius];
            let most = [x + fit.radius, z + fit.radius];
            floors.extend(tops.iter().copied().filter(|top| {
                #[cfg(feature = "terrain")]
                if lands.iter().any(|land| land.blocks([x, z], *top)) {
                    return false;
                }
                let pose = Pose::from_translation(Vector::new(x, top + up, z));
                !near.iter().any(|close| {
                    close.part.touches(least, most)
                        && close.aabb.maxs.y > top + feet - radius
                        && close.aabb.mins.y < top + fit.height
                        && close.hits(&pose, &body)
                })
            }));
        });
        #[cfg(feature = "water")]
        self.waters.flood(&mut tile, fit, cell, at);
        tile
    }

    #[cfg(feature = "crowd2d")]
    fn column(&self, _: &Fit, _: f32) -> super::side::Column {
        super::side::Column::default()
    }

    #[cfg(feature = "crowd2d")]
    fn tiles(&self) -> Option<[f32; 2]> {
        None
    }
}

/// A part near a tile.
struct Close<'a> {
    part: &'a Part,
    aabb: Aabb,
    /// For a box that stands upright, as most do: half its sides, and the
    /// cosine and sine of how far it is turned.
    upright: Option<(Vector, [f32; 2])>,
}

impl<'a> Close<'a> {
    fn new(part: &'a Part) -> Self {
        let turn = part.pose.rotation;
        let upright = (turn.x.abs().max(turn.z.abs()) < 1e-6).then(|| {
            let (sin, cos) = (2.0 * turn.y.atan2(turn.w)).sin_cos();
            Some((part.shape.as_cuboid()?.half_extents, [cos, sin]))
        });
        Self {
            part,
            aabb: part.shape.compute_aabb(&part.pose),
            upright: upright.flatten(),
        }
    }

    /// How far a place is out of the sides of an upright box.
    fn beside(&self, half: Vector, [cos, sin]: [f32; 2], [x, z]: [f32; 2]) -> [f32; 2] {
        let (x, z) = (
            x - self.part.pose.translation.x,
            z - self.part.pose.translation.z,
        );
        let own = [cos * x - sin * z, sin * x + cos * z];
        [
            (own[0].abs() - half.x).max(0.0),
            (own[1].abs() - half.z).max(0.0),
        ]
    }

    /// Whether an upright body at `pose` touches it.
    fn hits(&self, pose: &Pose, body: &Capsule) -> bool {
        let Some((half, turn)) = self.upright else {
            let test = intersection_test(&self.part.pose, &*self.part.shape, pose, body);
            return test.is_ok_and(|i| i.intersecting);
        };
        let at = pose.translation;
        let [x, z] = self.beside(half, turn, [at.x, at.z]);
        let up = (at.y - self.part.pose.translation.y).abs() - half.y - body.half_height();
        x * x + z * z + up.max(0.0).powi(2) <= body.radius * body.radius
    }

    /// The heights at which it can be stood on, from the top down.
    fn surfaces(&self, [x, z]: [f32; 2], cell: f32, flattest: f32, tops: &mut Vec<f32>) {
        let (part, aabb) = (self.part, &self.aabb);
        if let Some((half, turn)) = self.upright {
            if self.beside(half, turn, [x, z]) == [0.0; 2] {
                tops.push(aabb.maxs.y);
            }
            return;
        }
        let skip = (cell * 0.05).max(1e-3 * aabb.maxs.y.abs().max(1.0));
        let mut from = aabb.maxs.y + skip;
        // Enough for any building; a deep mesh stops there.
        for _ in 0..256 {
            let ray = Ray::new(Vector::new(x, from, z), Vector::new(0.0, -1.0, 0.0));
            let far = from - aabb.mins.y + skip;
            // Not solid: from inside it goes on to the way out.
            let Some(hit) = part
                .shape
                .cast_ray_and_get_normal(&part.pose, &ray, far, false)
            else {
                break;
            };
            let top = from - hit.time_of_impact;
            if hit.normal.y >= flattest {
                tops.push(top);
            }
            from = top - skip;
            // Below the top of a convex shape there is only its underside.
            if from <= aabb.mins.y || part.shape.is_convex() {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rapier::math::Rotation;

    struct Rng(u64);

    impl Rng {
        fn next(&mut self, from: f32, to: f32) -> f32 {
            let next = self.0.wrapping_mul(6_364_136_223_846_793_005);
            self.0 = next.wrapping_add(1_442_695_040_888_963_407);
            from + (self.0 >> 40) as f32 / (1u64 << 24) as f32 * (to - from)
        }

        fn part(&mut self, upright: bool, wide: f32) -> Part {
            let half = [0; 3].map(|_| self.next(0.05, wide));
            let shape = SharedShape::cuboid(half[0], half[1], half[2]);
            let mut turn = Rotation::from_rotation_y(self.next(-7.0, 7.0));
            if !upright {
                turn = Rotation::from_rotation_x(self.next(-1.0, 1.0)) * turn;
            }
            let at = [0; 3].map(|_| self.next(-20.0, 20.0));
            let pose = Pose::from_parts(Vector::from_array(at), turn);
            Part {
                kind: Kind::Solid,
                pose,
                area: area(&shape.compute_aabb(&pose)),
                shape,
                layers: [u32::MAX; 2],
            }
        }
    }

    #[test]
    fn upright_boxes_are_like_any_other_shape() {
        let mut rng = Rng(3);
        let (mut hits, mut tops) = (0, 0);
        for _ in 0..20_000 {
            let part = rng.part(true, 3.0);
            let quick = Close::new(&part);
            assert!(quick.upright.is_some());
            let slow = Close {
                upright: None,
                ..Close::new(&part)
            };
            let near = |rng: &mut Rng, by: f32| {
                let off = [0; 3].map(|_| rng.next(-by, by));
                part.pose.translation + Vector::from_array(off)
            };
            let body = Capsule::new_y(rng.next(0.0, 0.8), rng.next(0.1, 0.8));
            let at = Pose::from_translation(near(&mut rng, 4.0));
            // Touching at one point is a matter of rounding.
            let sure = [0.999, 1.001].map(|by| {
                let body = Capsule::new_y(body.half_height(), body.radius * by);
                slow.hits(&at, &body)
            });
            if sure[0] == sure[1] {
                assert_eq!(quick.hits(&at, &body), sure[0], "{:?} {at:?}", part.pose);
                hits += usize::from(sure[0]);
            }
            let at = near(&mut rng, 3.0);
            let find = |close: &Close| {
                let mut tops = Vec::new();
                close.surfaces([at.x, at.z], 0.2, 0.7, &mut tops);
                tops
            };
            let (quick, slow) = (find(&quick), find(&slow));
            assert_eq!(quick.len(), slow.len());
            tops += quick.len();
            assert!(quick.iter().zip(&slow).all(|(a, b)| (a - b).abs() < 1e-3));
        }
        assert!(hits > 1000 && tops > 1000, "{hits} {tops}");
    }

    #[test]
    fn parts_are_found_by_where_they_are() {
        let mut rng = Rng(5);
        let mut parts = Parts::default();
        let mut all: Vec<Arc<Part>> = Vec::new();
        for i in 0..600 {
            if i % 3 == 2 {
                let part = all.swap_remove(rng.next(0.0, all.len() as f32) as usize);
                parts.take(&part);
            } else {
                let wide = [0.2, 3.0, 40.0][i % 2 + usize::from(i % 50 == 0)];
                let mut part = rng.part(i % 2 == 0, wide);
                if i % 100 == 0 {
                    part.area = [[f32::NEG_INFINITY; 2], [f32::INFINITY; 2]];
                }
                let part = Arc::new(part);
                parts.put(&part);
                all.push(part);
            }
            let least = [0; 2].map(|_| rng.next(-30.0, 25.0));
            let most = least.map(|v| v + if i % 20 == 0 { 100.0 } else { 3.0 });
            let place = |p: &Part| p as *const Part as usize;
            let mut found: Vec<_> = parts.within(least, most).into_iter().map(place).collect();
            let near = all.iter().filter(|p| p.touches(least, most));
            let mut wanted: Vec<_> = near.map(|p| place(p)).collect();
            found.sort_unstable();
            wanted.sort_unstable();
            assert_eq!(found, wanted);
        }
        for part in all {
            parts.take(&part);
        }
        assert!(parts.0.is_empty());
    }
}
