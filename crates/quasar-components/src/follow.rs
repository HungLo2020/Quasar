//! A 2D camera that keeps up with what it is in ([`FollowCamera`]).
use crate::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Makes a flat [`Camera`](crate::Camera) come after the node it is in,
/// smoothly and without showing what is outside of the level. It stays as
/// far in front as it is.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct FollowCamera {
    /// How quickly it comes after: higher is stiffer, and 0 is always right
    /// with it.
    pub speed: f32,
    /// How far from the middle of the view the node may go, sideways and up
    /// or down, before the camera comes along.
    pub room: [f32; 2],
    /// Where the middle of the view is, from the node: a little above it to
    /// see less of the ground.
    pub offset: [f32; 2],
    /// Never shows what is outside of the tile maps with a `Collider`, or of
    /// all tile maps if none has one.
    pub inside_maps: bool,
    /// Above the tile maps is sky, which may be seen. Turn it off for a cave
    /// or a map seen from above.
    pub open_sky: bool,
    /// Never shows what is outside of this part of the world instead: its
    /// left, bottom, width and height.
    pub area: [f32; 4],
}

impl Default for FollowCamera {
    fn default() -> Self {
        Self {
            speed: 6.0,
            room: [0.0; 2],
            offset: [0.0; 2],
            inside_maps: true,
            open_sky: true,
            area: [0.0; 4],
        }
    }
}

impl FollowCamera {
    /// Where the middle of the view goes from `now` in `seconds`, when the
    /// node is at `at`, inside `area`. `view` is how much it shows, and
    /// `now` is `None` to be there at once.
    pub fn step(
        &self,
        now: Option<[f32; 2]>,
        at: [f32; 2],
        view: [f32; 2],
        area: Option<[f32; 4]>,
        seconds: f32,
    ) -> [f32; 2] {
        let part = match self.speed > 0.0 {
            true => quasar_math::damp_factor(self.speed, seconds),
            false => 1.0,
        };
        std::array::from_fn(|i| {
            let goal = at[i] + self.offset[i];
            // In a view larger than the area, that is in the middle.
            let inside = |v: f32| {
                area.map_or(v, |area| {
                    let (low, high) = (area[i] + view[i] / 2.0, area[i + 2] - view[i] / 2.0);
                    if low < high {
                        v.clamp(low, high)
                    } else {
                        (low + high) / 2.0
                    }
                })
            };
            let Some(now) = now.map(|n| n[i]) else {
                return inside(goal);
            };
            let room = self.room[i].max(0.0);
            let goal = inside(now.clamp(goal - room, goal + room));
            now + (goal - now) * part
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_after_and_stays_inside() {
        let camera = FollowCamera {
            room: [2.0, 0.0],
            ..FollowCamera::default()
        };
        let view = [16.0, 9.0];
        let area = Some([0.0, 0.0, 100.0, 6.0]);
        let step = |now, x| camera.step(now, [x, 3.0], view, area, 0.1);
        // At once at first, and not beyond the left edge. The area is lower
        // than the view, so that is in the middle.
        assert_eq!(step(None, 1.0), [8.0, 3.0]);
        // A small way is free.
        assert_eq!(step(Some([50.0, 3.0]), 51.9), [50.0, 3.0]);
        let one = step(Some([50.0, 3.0]), 56.0)[0];
        assert!(one > 50.0 && one < 54.0, "{one}");
        let mut now = [50.0, 3.0];
        for _ in 0..100 {
            now = step(Some(now), 99.0);
        }
        assert!((now[0] - 92.0).abs() < 0.01, "{now:?}");
    }
}
