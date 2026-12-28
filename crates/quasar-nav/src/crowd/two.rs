//! What stands in the way in 2D.
use super::side::{Column, Span};
use quasar_physics::dim2::{ONE_WAY, PhysicsWorld, Pose};
use quasar_physics::rapier2d as rapier;
use rapier::math::Vector;
use rapier::parry::bounding_volume::Aabb;
use rapier::parry::query::{Ray, intersection_test};
use rapier::parry::shape::Ball;

include!("ground.rs");

fn area(aabb: &Aabb) -> [[f32; 2]; 2] {
    [aabb.mins.to_array(), aabb.maxs.to_array()]
}

fn in_the_way(kind: Kind) -> bool {
    kind == Kind::Solid
}

fn still(a: &Pose, b: &Pose) -> bool {
    same_place(a.translation.to_array(), b.translation.to_array(), 1e-3)
        && (a.rotation.angle() - b.rotation.angle()).abs() < 1e-3
}

impl Ground for Parts {
    #[cfg(all(feature = "crowd3d", feature = "navmesh"))]
    fn areas(&self) -> super::Areas {
        self.all_areas().collect()
    }

    fn tile(&self, fit: &Fit, cell: f32, at: (i32, i32)) -> Tile {
        let (least, most) = super::map::bounds(at, cell, fit.radius);
        let near: Vec<&Part> = self.in_area(fit, least, most).collect();
        let ball = Ball::new(fit.radius * super::map::SLACK);
        Tile::new(at, cell, |at, floors| {
            let pose = Pose::from_translation(Vector::from_array(at));
            let least = at.map(|v| v - fit.radius);
            let most = at.map(|v| v + fit.radius);
            let blocked = near.iter().any(|p| {
                p.touches(least, most)
                    && intersection_test(&p.pose, &*p.shape, &pose, &ball)
                        .is_ok_and(|i| i.intersecting)
            });
            if !blocked {
                floors.push(0.0);
            }
        })
    }

    fn column(&self, fit: &Fit, x: f32) -> Column {
        let half = fit.radius * super::map::SLACK;
        let wide = [x - half, x + half];
        let feet = [x - half * 0.1, x + half * 0.1];
        let mut column = Column::default();
        let (least, most) = ([wide[0], f32::MIN], [wide[1], f32::MAX]);
        for part in self.within(least, most) {
            let within = |[a, b]: [f32; 2]| part.area[0][0] <= b && part.area[1][0] >= a;
            if part.kind != Kind::Ladder && !fit.meets(part.layers) {
                continue;
            }
            match part.kind {
                Kind::Solid => {
                    part.spans(wide, &mut column.solid);
                    part.under(feet, &mut column.firm);
                }
                Kind::Platform => {
                    part.spans(wide, &mut column.platforms);
                    part.under(feet, &mut column.firm);
                }
                Kind::Ladder => {
                    // Not at its very edge.
                    let room = half * 0.1;
                    if within([x - room, x - room]) && within([x + room, x + room]) {
                        part.spans([x, x], &mut column.ladders);
                    }
                }
            }
        }
        column.finish(fit);
        column
    }

    fn tiles(&self) -> Option<[f32; 2]> {
        self.within([f32::MIN; 2], [f32::MAX; 2])
            .iter()
            .filter(|p| p.pose.rotation.angle().abs() < 1e-3)
            .filter_map(|p| Some([p.shape.as_voxels()?.voxel_size().x, p.pose.translation.x]))
            // The finest, whatever order they come in.
            .min_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])))
    }
}

impl Part {
    fn under(&self, feet: [f32; 2], out: &mut [Vec<Span>; 2]) {
        for (x, out) in feet.into_iter().zip(out) {
            self.spans([x, x], out);
        }
    }

    /// From where to where it reaches up and down between two places.
    fn spans(&self, [from, to]: [f32; 2], out: &mut Vec<Span>) {
        let [least, most] = self.area;
        if least[0] > to || most[0] < from {
            return;
        }
        let quarter = std::f32::consts::FRAC_PI_2;
        let off = self.pose.rotation.angle().rem_euclid(quarter);
        let upright = off.min(quarter - off) < 1e-3;
        if let Some(tiles) = self.shape.as_voxels() {
            if self.pose.rotation.angle().abs() < 1e-3 {
                let size = tiles.voxel_size();
                let at = self.pose.translation;
                let column = |x: f32| ((x - at.x) / size.x).floor() as i32;
                let [least, most] = tiles.domain();
                let (first, last) = (column(from).max(least.x), column(to).min(most.x - 1));
                let mut start = None;
                for y in least.y..=most.y {
                    let solid = y < most.y
                        && (first..=last).any(|x| {
                            let state = tiles.voxel_state(rapier::parry::math::IVector::new(x, y));
                            state.is_some_and(|s| !s.is_empty())
                        });
                    match (solid, start) {
                        (true, None) => start = Some(y),
                        (false, Some(from)) => {
                            let up = |y: i32| at.y + y as f32 * size.y;
                            out.push([up(from), up(y)]);
                            start = None;
                        }
                        _ => {}
                    }
                }
                return;
            }
        } else if !(upright && self.shape.as_cuboid().is_some()) {
            // Round or slanted: its top is highest at an edge of the strip
            // or at its own highest point, and so for the bottom.
            let mut places = vec![from, to];
            if let Some(support) = self.shape.as_support_map() {
                for way in [Vector::Y, -Vector::Y] {
                    let x = support.support_point(&self.pose, way).x;
                    places.push(x.clamp(from, to));
                }
            }
            let tall = most[1] - least[1] + 2.0;
            let hit = |x: f32, y: f32, way: f32| {
                let ray = Ray::new(Vector::new(x, y), Vector::new(0.0, way));
                let far = self.shape.cast_ray(&self.pose, &ray, tall, true)?;
                Some(y + way * far)
            };
            let span = places.iter().filter_map(|x| {
                Some([hit(*x, least[1] - 1.0, 1.0)?, hit(*x, most[1] + 1.0, -1.0)?])
            });
            out.extend(span.reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])]));
            return;
        }
        out.push([least[1], most[1]]);
    }
}
