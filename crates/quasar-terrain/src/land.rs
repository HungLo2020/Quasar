//! A terrain: its shape, what was changed in it and what it is made of.
use crate::changes::{Changes, PATCH, Squares, lay_paint};
use crate::grounds::{Cover, Grounds, Layers, MAX_GROUNDS};
use crate::shape::TerrainShape;
use quasar_core::Noise;
use quasar_math::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;

/// How large and how fine a [`Land`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LandSettings {
    /// How many units wide and deep it is, around its middle; 0 for land
    /// without an end.
    pub size: [f32; 2],
    /// How far apart the points are whose heights are known.
    pub spacing: f32,
}

impl Default for LandSettings {
    fn default() -> Self {
        Self {
            size: [0.0; 2],
            spacing: 1.0,
        }
    }
}

/// A rectangle of points, with its ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub from: (i32, i32),
    pub to: (i32, i32),
}

impl Area {
    /// Whether they have a point in common.
    pub fn touches(&self, other: &Area) -> bool {
        self.from.0 <= other.to.0
            && other.from.0 <= self.to.0
            && self.from.1 <= other.to.1
            && other.from.1 <= self.to.1
    }

    /// It and `points` more on each side.
    pub fn grown(self, points: i32) -> Self {
        Self {
            from: (self.from.0 - points, self.from.1 - points),
            to: (self.to.0 + points, self.to.1 + points),
        }
    }
}

/// Where a tool touches the ground.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brush {
    /// Its middle, from the middle of the terrain.
    pub at: [f32; 2],
    pub radius: f32,
    /// How much of it fades towards its edge: 0 cuts sharply, 1 fades from
    /// the middle on.
    pub soft: f32,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            at: [0.0; 2],
            radius: 5.0,
            soft: 0.7,
        }
    }
}

/// What a tool does there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stroke {
    /// Makes it this much higher, or lower when negative.
    Raise(f32),
    /// Brings it to a height. A strength of 1 does so at once.
    Flatten { height: f32, strength: f32 },
    /// Takes away bumps, as `strength` from 0 to 1 says.
    Smooth(f32),
    /// Makes it uneven, by at most so much up and down.
    Roughen(f32),
    /// Covers it with a ground type, by its name.
    Paint { ground: String, strength: f32 },
    /// Takes paint away, back to what the rules say.
    Unpaint(f32),
    /// Cuts a hole.
    Cut,
    /// Closes holes.
    Fill,
}

/// Where a ray meets the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub point: Vec3,
    pub distance: f32,
    pub normal: Vec3,
}

/// A terrain. Copies are cheap, so that other threads can work on one while
/// the game goes on changing its own.
#[derive(Clone)]
pub struct Land {
    shape: Arc<dyn TerrainShape>,
    grounds: Arc<Grounds>,
    changes: Changes,
    spacing: f32,
    /// Cells to each side of the middle.
    half: Option<[i32; 2]>,
    /// How much of each ground shows, of what there would be.
    amounts: [f32; MAX_GROUNDS],
    /// What changed since it was last asked, for whoever draws it.
    changed: Vec<Area>,
    unsaved: BTreeSet<(i32, i32)>,
}

impl std::fmt::Debug for Land {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Land")
            .field("spacing", &self.spacing)
            .field("size", &self.size())
            .finish_non_exhaustive()
    }
}

/// The widest radius of a brush, in points. More would take seconds.
const WIDEST: f32 = 1024.0;

impl Land {
    pub fn new(shape: Arc<dyn TerrainShape>, grounds: Grounds, settings: LandSettings) -> Self {
        let spacing = if settings.spacing.is_finite() {
            settings.spacing.clamp(0.05, 1000.0)
        } else {
            1.0
        };
        let ends = settings.size.iter().all(|s| s.is_finite() && *s > 0.0);
        let half = settings
            .size
            .map(|s| ((s / spacing / 2.0).round() as i32).max(1));
        Self {
            shape,
            grounds: Arc::new(grounds),
            changes: Changes::default(),
            spacing,
            half: ends.then_some(half),
            amounts: [1.0; MAX_GROUNDS],
            changed: Vec::new(),
            unsaved: BTreeSet::new(),
        }
    }

    pub fn grounds(&self) -> &Grounds {
        &self.grounds
    }

    /// The same, to keep.
    pub fn shared_grounds(&self) -> Arc<Grounds> {
        self.grounds.clone()
    }

    /// The distance between two points.
    pub fn spacing(&self) -> f32 {
        self.spacing
    }

    /// How wide and deep it is, or `None` without an end.
    pub fn size(&self) -> Option<[f32; 2]> {
        self.half.map(|h| h.map(|n| 2.0 * n as f32 * self.spacing))
    }

    pub fn changes(&self) -> &Changes {
        &self.changes
    }

    /// Puts other changes in place of what was changed so far.
    pub fn set_changes(&mut self, changes: Changes) {
        let area = |(x, z): (i32, i32)| Area {
            from: (x * PATCH, z * PATCH),
            to: ((x + 1) * PATCH, (z + 1) * PATCH),
        };
        self.changed.extend(self.changes.differ(&changes).map(area));
        self.changes = changes;
    }

    /// The squares of changes that were not saved yet.
    pub fn take_unsaved(&mut self) -> BTreeSet<(i32, i32)> {
        std::mem::take(&mut self.unsaved)
    }

    /// The same, and they stay unsaved.
    pub fn unsaved(&self) -> &BTreeSet<(i32, i32)> {
        &self.unsaved
    }

    /// Puts squares that were saved over what is here. They count as
    /// changes that were made just now. Returns what could not be used.
    pub fn restore(&mut self, squares: &Squares) -> Vec<String> {
        let mut changes = self.changes.clone();
        let mut problems = Vec::new();
        for (at, square) in &squares.0 {
            match changes.read_json(*at, &square.to_string(), &self.grounds) {
                Ok(()) => drop(self.unsaved.insert(*at)),
                Err(e) => problems.push(format!("{} {}: {e}", at.0, at.1)),
            }
        }
        self.set_changes(changes);
        problems
    }

    pub fn has_unsaved(&self) -> bool {
        !self.unsaved.is_empty()
    }

    /// Where it changed since this was last called.
    pub fn take_changed(&mut self) -> Vec<Area> {
        std::mem::take(&mut self.changed)
    }

    pub fn has_changed(&self) -> bool {
        !self.changed.is_empty()
    }

    /// How much of a ground shows of what there would be, from 0 to 1. What
    /// lies below shows instead, in patches while there is only a part.
    pub fn amounts(&self) -> [f32; MAX_GROUNDS] {
        self.amounts
    }

    pub fn set_amount(&mut self, ground: usize, amount: f32) {
        if let Some(a) = self.amounts.get_mut(ground) {
            *a = if amount.is_finite() {
                amount.clamp(0.0, 1.0)
            } else {
                1.0
            };
        }
    }

    /// Whether a cell, from the point `i`, `j` to the next, is part of it.
    pub fn is_inside(&self, i: i32, j: i32) -> bool {
        self.half
            .is_none_or(|[w, d]| (-w..w).contains(&i) && (-d..d).contains(&j))
    }

    /// The height of a point.
    pub fn point(&self, i: i32, j: i32) -> f32 {
        let (i, j) = self.held(i, j);
        let (x, z) = self.place(i, j);
        self.shape.height(x, z) + self.changes.raised(i, j)
    }

    /// The nearest point that is part of it: beyond the end, the last one.
    fn held(&self, i: i32, j: i32) -> (i32, i32) {
        match self.half {
            Some([w, d]) => (i.clamp(-w, w), j.clamp(-d, d)),
            None => (i, j),
        }
    }

    fn place(&self, i: i32, j: i32) -> (f32, f32) {
        (i as f32 * self.spacing, j as f32 * self.spacing)
    }

    /// Whether there is no ground in a cell: a hole, or beyond the end.
    pub fn is_hole(&self, i: i32, j: i32) -> bool {
        if !self.is_inside(i, j) || self.changes.is_hole(i, j) {
            return true;
        }
        let middle = |v: i32| (v as f32 + 0.5) * self.spacing;
        self.shape.hole(middle(i), middle(j))
    }

    pub(crate) fn cell(&self, x: f32, z: f32) -> (i32, i32, f32, f32) {
        let (x, z) = (x / self.spacing, z / self.spacing);
        let (i, j) = (x.floor(), z.floor());
        (i as i32, j as i32, x - i, z - j)
    }

    /// The height at a place, or `None` where there is no ground.
    pub fn height(&self, x: f32, z: f32) -> Option<f32> {
        let (i, j, ..) = self.cell(x, z);
        (!self.is_hole(i, j)).then(|| self.surface(x, z).0)
    }

    /// The height at a place, whether or not a hole is there, and which way
    /// the ground faces.
    pub fn surface(&self, x: f32, z: f32) -> (f32, Vec3) {
        surface_of(self.spacing, self.cell(x, z), |i, j| self.point(i, j))
    }

    /// A copy of the part between two places, to ask much about a small area.
    pub fn part(&self, least: [f32; 2], most: [f32; 2]) -> LandPart {
        let (a, b, ..) = self.cell(least[0], least[1]);
        let (c, d, ..) = self.cell(most[0], most[1]);
        let points = (b..=d + 1).flat_map(|j| (a..=c + 1).map(move |i| self.point(i, j)));
        let holes = (b..=d).flat_map(|j| (a..=c).map(move |i| self.is_hole(i, j)));
        LandPart {
            spacing: self.spacing,
            from: (a, b),
            size: (c - a + 1, d - b + 1),
            points: points.collect(),
            holes: holes.collect(),
        }
    }

    /// Which way the ground faces around a point, looking `step` points to
    /// each side.
    pub(crate) fn facing(&self, i: i32, j: i32, step: i32) -> Vec3 {
        facing_of(self.spacing, (i, j), step, |i, j| self.point(i, j))
    }

    /// What lies at a point with a known height and facing, before
    /// [`Self::amounts`].
    pub(crate) fn layers(&self, i: i32, j: i32, height: f32, normal: Vec3) -> Layers {
        let (i, j) = self.held(i, j);
        let (x, z) = self.place(i, j);
        let slope = normal.y.clamp(-1.0, 1.0).acos().to_degrees();
        let mut layers = self.grounds.natural(x, z, height, slope);
        self.shape.cover(x, z, &self.grounds, &mut layers);
        lay_paint(&mut layers, self.changes.paint_at(i, j));
        layers
    }

    /// How much of each ground is seen at a place, in the order of
    /// [`Self::grounds`].
    pub fn cover(&self, x: f32, z: f32) -> Cover {
        let i = (x / self.spacing).round() as i32;
        let j = (z / self.spacing).round() as i32;
        let layers = self.layers(i, j, self.point(i, j), self.facing(i, j, 1));
        shown(layers, &self.amounts, x, z)
    }

    /// How much of each ground there would be at a point with all of each.
    pub(crate) fn whole_cover(&self, i: i32, j: i32, height: f32, normal: Vec3) -> Cover {
        let (i, j) = self.held(i, j);
        let (x, z) = self.place(i, j);
        shown(self.layers(i, j, height, normal), &[1.0; MAX_GROUNDS], x, z)
    }

    /// The name of what one stands on there, for footsteps.
    pub fn ground(&self, x: f32, z: f32) -> Option<&str> {
        self.height(x, z)?;
        let cover = self.cover(x, z);
        let most = (0..MAX_GROUNDS).max_by(|a, b| cover[*a].total_cmp(&cover[*b]))?;
        self.grounds.grounds.get(most).map(|g| g.name.as_str())
    }

    /// Where a ray first meets the ground from above, at most a million units
    /// away.
    pub fn cast_ray(&self, origin: Vec3, direction: Vec3, furthest: f32) -> Option<Hit> {
        let along = direction.try_normalize()?;
        let furthest = furthest.min(1e6);
        let above = |t: f32| {
            let p = origin + along * t;
            p.y - self.surface(p.x, p.z).0
        };
        let mut from = 0.0;
        let mut gap = above(0.0);
        while from < furthest {
            // Far from the ground it can go faster, but no peak is skipped
            // that is wider than this.
            let step = (gap.abs() * 0.4).clamp(self.spacing * 0.5, self.spacing * 32.0);
            let to = (from + step).min(furthest);
            if to <= from {
                // So far away that a step is lost in rounding.
                break;
            }
            let next = above(to);
            if gap >= 0.0 && next < 0.0 {
                let (mut a, mut b) = (from, to);
                for _ in 0..24 {
                    let middle = (a + b) / 2.0;
                    if above(middle) >= 0.0 {
                        a = middle;
                    } else {
                        b = middle;
                    }
                }
                let point = origin + along * a;
                if self.height(point.x, point.z).is_some() {
                    return Some(Hit {
                        point,
                        distance: a,
                        normal: self.surface(point.x, point.z).1,
                    });
                }
            }
            (from, gap) = (to, next);
        }
        None
    }

    /// Changes the ground, and returns where. A stroke is one dab: heights
    /// are kept in thousandths and paint in 255ths, so an effect smaller than
    /// half of that is lost.
    pub fn apply(&mut self, brush: &Brush, stroke: &Stroke) -> Option<Area> {
        let radius = brush.radius.min(WIDEST * self.spacing);
        if radius.is_nan() || radius <= 0.0 || !brush.at.iter().all(|v| v.is_finite()) {
            return None;
        }
        let [x, z] = brush.at;
        let first = |v: f32| ((v - radius) / self.spacing).ceil() as i32;
        let last = |v: f32| ((v + radius) / self.spacing).floor() as i32;
        let mut area = Area {
            from: (first(x), first(z)),
            to: (last(x), last(z)),
        };
        if let Some([w, d]) = self.half {
            area.from = (area.from.0.max(-w), area.from.1.max(-d));
            area.to = (area.to.0.min(w), area.to.1.min(d));
        }
        if matches!(stroke, Stroke::Cut | Stroke::Fill) {
            // Those are for cells, from one point to the next.
            area.from = (area.from.0 - 1, area.from.1 - 1);
        }
        let paint = match stroke {
            Stroke::Paint { ground, .. } => Some(self.grounds.find(ground)?),
            _ => None,
        };
        // Smoothing looks at how it was.
        let before = matches!(stroke, Stroke::Smooth(_)).then(|| self.clone());
        let rough = Noise::new(7);
        let mut touched = false;
        for j in area.from.1..=area.to.1 {
            for i in area.from.0..=area.to.0 {
                let middle = if matches!(stroke, Stroke::Cut | Stroke::Fill) {
                    0.5
                } else {
                    0.0
                };
                let (px, pz) = (
                    (i as f32 + middle) * self.spacing,
                    (j as f32 + middle) * self.spacing,
                );
                let away = ((px - x).powi(2) + (pz - z).powi(2)).sqrt() / radius;
                if away > 1.0 {
                    continue;
                }
                let soft = brush.soft.clamp(0.0, 1.0);
                let t = if soft > 0.0 {
                    ((1.0 - away) / soft).min(1.0)
                } else {
                    1.0
                };
                let force = t * t * (3.0 - 2.0 * t);
                let part = |s: f32| (s * force).clamp(0.0, 1.0);
                let by = match stroke {
                    Stroke::Raise(by) => by * force,
                    Stroke::Flatten { height, strength } => {
                        (height - self.point(i, j)) * part(*strength)
                    }
                    Stroke::Smooth(strength) => {
                        let old = before.as_ref().expect("made above");
                        let mut sum = 0.0;
                        for (di, dj) in (-1..=1).flat_map(|a| (-1..=1).map(move |b| (a, b))) {
                            sum += old.point(i + di, j + dj);
                        }
                        (sum / 9.0 - old.point(i, j)) * part(*strength)
                    }
                    Stroke::Roughen(by) => {
                        let noise =
                            rough.perlin2(px * 0.31 / self.spacing, pz * 0.31 / self.spacing);
                        noise * by * force
                    }
                    Stroke::Paint { strength, .. } => {
                        let ground = paint.expect("found above");
                        self.lay(i, j, Some(ground), part(*strength));
                        0.0
                    }
                    Stroke::Unpaint(strength) => {
                        self.lay(i, j, None, part(*strength));
                        0.0
                    }
                    Stroke::Cut | Stroke::Fill => {
                        if self.is_inside(i, j) {
                            self.changes.set_hole(i, j, *stroke == Stroke::Cut);
                        }
                        0.0
                    }
                };
                let by = (by * 1000.0).round();
                if by.is_finite() && by != 0.0 {
                    self.changes.raise(i, j, by as i32);
                }
                touched = true;
                self.unsaved
                    .insert((i.div_euclid(PATCH), j.div_euclid(PATCH)));
            }
        }
        touched.then(|| {
            self.changed.push(area);
            area
        })
    }

    /// Paints a point, or takes paint away.
    fn lay(&mut self, i: i32, j: i32, ground: Option<usize>, part: f32) {
        let old = self.changes.paint_at(i, j);
        let mut new = old.map(|p| (f32::from(p) * (1.0 - part)).round() as u8);
        if let Some(ground) = ground {
            let others: u32 =
                new.iter().map(|p| u32::from(*p)).sum::<u32>() - u32::from(new[ground]);
            let all = (old.iter().map(|p| f32::from(*p)).sum::<f32>() * (1.0 - part) + 255.0 * part)
                .round()
                .min(255.0) as u32;
            new[ground] = all.saturating_sub(others).min(255) as u8;
        }
        if new != old {
            self.changes.set_paint(i, j, new);
        }
    }
}

/// A copy of the points of a small part of a [`Land`], which answers many
/// questions about it faster than the land does.
#[derive(Clone, Debug)]
pub struct LandPart {
    spacing: f32,
    from: (i32, i32),
    /// Cells along X and Z. There is one more point than that.
    size: (i32, i32),
    points: Vec<f32>,
    holes: Vec<bool>,
}

impl LandPart {
    /// The height at a place and which way the ground faces. `None` where
    /// there is no ground, and outside of this part.
    pub fn surface(&self, x: f32, z: f32) -> Option<(f32, Vec3)> {
        let (x, z) = (x / self.spacing, z / self.spacing);
        let (i, j) = (x.floor(), z.floor());
        let (u, v) = (x - i, z - j);
        let (i, j) = (i as i32 - self.from.0, j as i32 - self.from.1);
        let (wide, long) = self.size;
        if !(0..wide).contains(&i) || !(0..long).contains(&j) || self.holes[(j * wide + i) as usize]
        {
            return None;
        }
        let point = |i: i32, j: i32| self.points[(j * (wide + 1) + i) as usize];
        Some(surface_of(self.spacing, (i, j, u, v), point))
    }
}

/// The height in a cell and which way the ground faces there, from the heights
/// of its corners. `cell` is from [`Land::cell`].
pub(crate) fn surface_of(
    spacing: f32,
    (i, j, u, v): (i32, i32, f32, f32),
    mut point: impl FnMut(i32, i32) -> f32,
) -> (f32, Vec3) {
    let near = point(i, j);
    let far = point(i + 1, j + 1);
    // The cells are split from this corner to the one across, as they are
    // drawn and collided with.
    let (along_x, along_z) = if u > v {
        let side = point(i + 1, j);
        (side - near, far - side)
    } else {
        let side = point(i, j + 1);
        (far - side, side - near)
    };
    let normal = Vec3::new(-along_x, spacing, -along_z).normalize();
    (near + along_x * u + along_z * v, normal)
}

/// Which way the ground faces around a point, from the heights `step` points
/// to each side.
pub(crate) fn facing_of(
    spacing: f32,
    (i, j): (i32, i32),
    step: i32,
    mut point: impl FnMut(i32, i32) -> f32,
) -> Vec3 {
    let across = point(i + step, j) - point(i - step, j);
    let along = point(i, j + step) - point(i, j - step);
    Vec3::new(-across, 2.0 * step as f32 * spacing, -along).normalize()
}

/// What one sees of the layers when there is only some of each ground. The
/// shader that draws terrain does the same.
fn shown(layers: Layers, amounts: &[f32; MAX_GROUNDS], x: f32, z: f32) -> Cover {
    let mut cover = [0.0; MAX_GROUNDS];
    cover[0] = 1.0;
    for (k, thick) in layers.into_iter().enumerate().skip(1) {
        let part = thick * patchy(amounts[k], x, z);
        if part > 0.0 {
            cover.iter_mut().for_each(|c| *c *= 1.0 - part);
            cover[k] += part;
        }
    }
    cover
}

/// How much of a ground is at a place when there is `amount` of it all over:
/// it comes in patches that grow together.
pub fn patchy(amount: f32, x: f32, z: f32) -> f32 {
    if amount >= 1.0 {
        return 1.0;
    }
    let wave = |x: f32, z: f32| (x.sin() + z.sin()) * 0.25 + 0.5;
    let noise = wave(x * 0.071 + z * 0.043, z * 0.083 - x * 0.037) * 0.6
        + wave(x * 0.31 - z * 0.17, z * 0.29 + x * 0.21) * 0.4;
    ((amount * 1.4 - noise) / 0.4).clamp(0.0, 1.0)
}
