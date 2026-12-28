//! Landscapes as ground for agents. Physics has colliders of one only near what
//! moves, so agents look at the land itself.
use super::Areas;
use super::map::{Fit, SLACK};
use quasar_math::Vec3;
use quasar_terrain::{Land, LandPart, Plants};

/// A landscape that agents of a [`Crowd`](super::Crowd) walk on.
#[derive(Clone, Debug)]
pub struct Landscape {
    pub land: Land,
    /// What grows on it. Agents go around the trunks.
    pub plants: Option<Plants>,
    /// Where its middle is in the world.
    pub at: Vec3,
    /// The collision layers it is in and those it meets, as Rapier has them.
    pub layers: [u32; 2],
}

impl Landscape {
    fn area(&self) -> [[f32; 2]; 2] {
        let (x, z) = (self.at.x, self.at.z);
        match self.land.size() {
            Some([w, d]) => [[x - w / 2.0, z - d / 2.0], [x + w / 2.0, z + d / 2.0]],
            None => [[f32::NEG_INFINITY; 2], [f32::INFINITY; 2]],
        }
    }
}

/// The landscapes of a crowd, each with a number of its owner.
#[derive(Clone, Default)]
pub(super) struct Lands(Vec<(u64, Landscape)>);

impl Lands {
    /// Takes in a landscape, and returns the areas that are not as they were.
    /// Without `changed`, that is everything.
    pub fn put(&mut self, id: u64, land: Landscape, changed: Option<Areas>) -> Areas {
        let old = self.0.iter_mut().find(|(i, _)| *i == id);
        match (old, changed) {
            (Some((_, old)), Some(changed)) => {
                *old = land;
                changed
            }
            (Some((_, old)), None) => {
                let areas = vec![old.area(), land.area()];
                *old = land;
                areas
            }
            (None, _) => {
                let areas = vec![land.area()];
                self.0.push((id, land));
                areas
            }
        }
    }

    #[cfg(feature = "navmesh")]
    pub fn areas(&self) -> impl Iterator<Item = [[f32; 2]; 2]> {
        self.0.iter().map(|(_, land)| land.area())
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// Takes one away. Returns the area it left, if it was there.
    pub fn remove(&mut self, id: u64) -> Areas {
        let Some(i) = self.0.iter().position(|(i, _)| *i == id) else {
            return Areas::new();
        };
        let land = self.0.remove(i).1;
        Self::default().put(id, land, None)
    }

    /// What an agent meets of them in an area.
    pub fn near(&self, fit: &Fit, least: [f32; 2], most: [f32; 2]) -> Vec<Near> {
        let met = self.0.iter().filter(|(_, l)| fit.meets(l.layers));
        met.map(|(_, l)| Near::new(l, fit, least, most)).collect()
    }
}

/// A trunk from its foot to its end.
struct Trunk {
    foot: Vec3,
    up: Vec3,
    radius: f32,
}

/// A part of a landscape, for an agent of one size.
pub(super) struct Near {
    part: LandPart,
    trunks: Vec<Trunk>,
    at: Vec3,
    /// The height of its feet above what it stands on, where steps end.
    feet: f32,
    height: f32,
    radius: f32,
    /// How much higher than its feet the ground at its sides can be.
    rise: f32,
    flattest: f32,
}

impl Near {
    fn new(of: &Landscape, fit: &Fit, least: [f32; 2], most: [f32; 2]) -> Self {
        let middle = [of.at.x, of.at.z];
        let inside = |v: [f32; 2]| [v[0] - middle[0], v[1] - middle[1]];
        let trunks = of.plants.iter().flat_map(|plants| {
            // As wide as any trunk that reaches in here from outside.
            let widest = plants.kinds().plants.iter();
            let widest = widest.map(|k| (k.trunk[0] + k.trunk[1] * 0.2) * k.size[1]);
            let room = widest.fold(0.0, f32::max).min(20.0);
            let (least, most) = (inside(least), inside(most));
            plants.trunks(&of.land, least.map(|v| v - room), most.map(|v| v + room))
        });
        let trunks = trunks.map(|(plant, [radius, height])| Trunk {
            foot: plant.at + of.at,
            up: plant.turn * Vec3::Y * height,
            radius,
        });
        let reach = |t: &Trunk| t.radius + fit.radius;
        let trunks = trunks.filter(|t| {
            let (a, b) = (t.foot.min(t.foot + t.up), t.foot.max(t.foot + t.up));
            a.x - reach(t) <= most[0]
                && a.z - reach(t) <= most[1]
                && b.x + reach(t) >= least[0]
                && b.z + reach(t) >= least[1]
        });
        Self {
            trunks: trunks.collect(),
            part: of.land.part(inside(least), inside(most)),
            at: of.at,
            feet: fit.step,
            height: fit.height,
            radius: fit.radius * SLACK,
            rise: fit.step + fit.radius * fit.slope.tan(),
            flattest: fit.slope.cos() - 1e-3,
        }
    }

    fn surface(&self, [x, z]: [f32; 2]) -> Option<(f32, f32)> {
        let (height, normal) = self.part.surface(x - self.at.x, z - self.at.z)?;
        Some((height + self.at.y, normal.y))
    }

    /// The height of the ground, where it is not too steep.
    pub fn top(&self, at: [f32; 2]) -> Option<f32> {
        let (height, flat) = self.surface(at)?;
        (flat >= self.flattest).then_some(height)
    }

    /// Whether the ground or a trunk is in the way of one that stands on
    /// `top`.
    pub fn blocks(&self, [x, z]: [f32; 2], top: f32) -> bool {
        let r = self.radius;
        let sides = [[x, z], [x - r, z], [x + r, z], [x, z - r], [x, z + r]];
        let above = top + self.rise..top + self.height.max(self.rise);
        sides.into_iter().any(|at| {
            self.surface(at)
                .is_some_and(|(height, _)| above.contains(&height))
        }) || self.trunks.iter().any(|t| self.hits(t, [x, z], top))
    }

    fn hits(&self, trunk: &Trunk, [x, z]: [f32; 2], top: f32) -> bool {
        // The part of it between the agent's feet and its head.
        let (low, high) = (
            top + self.feet - trunk.foot.y,
            top + self.height - trunk.foot.y,
        );
        if trunk.up.y <= 0.0 || low > trunk.up.y || high < 0.0 {
            return false;
        }
        let part = |h: f32| (h / trunk.up.y).clamp(0.0, 1.0);
        let place = |h: f32| {
            let at = trunk.foot + trunk.up * part(h);
            quasar_math::Vec2::new(at.x, at.z)
        };
        let at = quasar_math::Vec2::new(x, z);
        super::off_line(at, place(low), place(high)) < trunk.radius + self.radius
    }
}
