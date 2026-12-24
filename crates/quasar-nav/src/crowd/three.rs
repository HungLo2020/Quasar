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
    fn tile(&self, fit: &Fit, cell: f32, at: (i32, i32)) -> Tile {
        let (least, most) = super::map::bounds(at, cell, fit.radius);
        #[cfg(feature = "terrain")]
        let lands = self.lands.near(fit, least, most);
        let near: Vec<(&Part, Aabb)> = self
            .parts
            .in_area(fit, least, most)
            .map(|p| (p, p.shape.compute_aabb(&p.pose)))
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
            for (part, aabb) in &near {
                if part.touches([x, z], [x, z]) {
                    surfaces(part, aabb, [x, z], cell, flattest, &mut tops);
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
                !near.iter().any(|(p, aabb)| {
                    p.touches(least, most)
                        && aabb.maxs.y > top + feet - radius
                        && aabb.mins.y < top + fit.height
                        && intersection_test(&p.pose, &*p.shape, &pose, &body)
                            .is_ok_and(|i| i.intersecting)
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

/// The heights at which something can be stood on, from the top down.
fn surfaces(
    part: &Part,
    aabb: &Aabb,
    [x, z]: [f32; 2],
    cell: f32,
    flattest: f32,
    tops: &mut Vec<f32>,
) {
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
        if from <= aabb.mins.y {
            break;
        }
    }
}
