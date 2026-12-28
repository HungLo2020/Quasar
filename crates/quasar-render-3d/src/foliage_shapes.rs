//! What plants are made of.
use crate::picture_array::Pixels;
use quasar_math::{Mat4, Quat, Vec2, Vec3, Vec4};
use quasar_terrain::PlantShape;

/// Which parts of a shape have a color of their own for each plant.
pub(crate) const PETAL: u32 = 1 << 8;
/// Parts whose back is lit like their front.
pub(crate) const FLIP: u32 = 1 << 9;
const LAYER: u32 = 16;

#[derive(Clone, Copy, Debug)]
struct Point {
    at: Vec3,
    normal: Vec3,
    color: [f32; 4],
    uv: Vec2,
    sway: f32,
    look: u32,
}

/// The triangles of a plant of size 1, that stands on its origin.
#[derive(Clone, Debug, Default)]
pub struct PlantMesh {
    points: Vec<Point>,
    indices: Vec<u32>,
}

/// What a [`PlantMesh`] takes from one part of a model.
#[derive(Clone, Copy, Debug)]
pub struct PlantPart<'a> {
    /// Position, normal and place in the picture of each point.
    pub points: &'a [([f32; 3], [f32; 3], [f32; 2])],
    /// What the color of each point is multiplied with, if there is as much of
    /// it as of `points`.
    pub colors: Option<&'a [[f32; 4]]>,
    pub indices: &'a [u32],
    /// Linear; an alpha below 0.5 is a hole.
    pub color: [f32; 4],
    /// Which of the pictures, if any, given to the renderer.
    pub picture: Option<usize>,
    pub place: Mat4,
}

const fn gray(v: f32) -> [f32; 3] {
    [v; 3]
}

const LEAF: [f32; 3] = [0.07, 0.17, 0.03];
const BARK: [f32; 3] = [0.11, 0.07, 0.04];

/// Numbers from 0 to 1 that look random, the same each time.
fn random(i: u32) -> f32 {
    let mut v = i.wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995;
    v = (v ^ (v >> 15)).wrapping_mul(0x85eb_ca6b);
    v = (v ^ (v >> 13)).wrapping_mul(0xc2b2_ae35);
    ((v ^ (v >> 16)) >> 8) as f32 / (1 << 24) as f32
}

impl PlantMesh {
    /// A mesh from parts of a model. Higher points sway more.
    pub fn from_parts(parts: &[PlantPart<'_>]) -> Self {
        let mut out = Self::default();
        for part in parts {
            let first = out.points.len() as u32;
            let turned = part.place.inverse().transpose();
            let layer = part.picture.map_or(0, |p| p as u32 + 1);
            let colors = part.colors.filter(|c| c.len() == part.points.len());
            out.points
                .extend(part.points.iter().enumerate().map(|(i, (at, normal, uv))| {
                    let color = Vec4::from(part.color);
                    Point {
                        at: part.place.transform_point3((*at).into()),
                        normal: turned
                            .transform_vector3((*normal).into())
                            .normalize_or(Vec3::Y),
                        color: colors.map_or(color, |c| color * Vec4::from(c[i])).into(),
                        uv: (*uv).into(),
                        sway: 0.0,
                        look: FLIP | (layer << LAYER),
                    }
                }));
            let count = part.points.len() as u32;
            let whole = part.indices.as_chunks::<3>().0.iter();
            let there = whole.filter(|t| t.iter().all(|i| *i < count));
            out.indices.extend(there.flatten().map(|i| first + i));
        }
        out.drop_unused();
        let top = out.points.iter().map(|p| p.at.y).fold(0.0, f32::max);
        for p in &mut out.points {
            p.sway = (p.at.y / top.max(1e-3)).max(0.0).powi(2);
        }
        out
    }

    /// Leaves out points of no triangle: a simpler version of a model has
    /// many.
    fn drop_unused(&mut self) {
        let mut new = vec![u32::MAX; self.points.len()];
        let mut points = Vec::new();
        for i in &mut self.indices {
            let new = &mut new[*i as usize];
            if *new == u32::MAX {
                *new = points.len() as u32;
                points.push(self.points[*i as usize]);
            }
            *i = *new;
        }
        self.points = points;
    }

    /// One of the built-in shapes, near and from afar. A
    /// [`PlantShape::Model`] is empty.
    pub fn built_in(shape: &PlantShape) -> [Self; 2] {
        let make = |far: bool| {
            let mut mesh = Self::default();
            match shape {
                PlantShape::Grass => mesh.blades(if far { 3 } else { 6 }, far, 0.42),
                PlantShape::Flower => mesh.flower(far),
                PlantShape::Bush => mesh.bush(far),
                PlantShape::Tree => mesh.tree(far),
                PlantShape::Pine => mesh.pine(far),
                PlantShape::Stone => mesh.stone(far),
                PlantShape::Model(_) => {}
            }
            mesh
        };
        [make(false), make(true)]
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub fn triangles(&self) -> usize {
        self.indices.len() / 3
    }

    /// How far it reaches sideways, down and up.
    pub(crate) fn reach(&self) -> [f32; 3] {
        self.points.iter().fold([0.0; 3], |[side, low, high], p| {
            let away = Vec2::new(p.at.x, p.at.z).length();
            [side.max(away), low.min(p.at.y), high.max(p.at.y)]
        })
    }

    pub(crate) fn indices(&self) -> &[u32] {
        &self.indices
    }

    /// Adds the points as the shader reads them.
    pub(crate) fn write(&self, kind: u32, out: &mut Vec<u8>) {
        for p in &self.points {
            let floats = [p.at.to_array(), p.normal.to_array()];
            out.extend(floats.as_flattened().iter().flat_map(|v| v.to_ne_bytes()));
            out.extend(p.color.iter().flat_map(|v| v.to_ne_bytes()));
            let rest = [p.uv.x, p.uv.y, p.sway];
            out.extend(rest.iter().flat_map(|v| v.to_ne_bytes()));
            out.extend((p.look | kind).to_ne_bytes());
        }
    }

    fn point(&mut self, at: Vec3, normal: Vec3, color: [f32; 3], sway: f32, look: u32) -> u32 {
        self.points.push(Point {
            at,
            normal: normal.normalize_or(Vec3::Y),
            color: [color[0], color[1], color[2], 1.0],
            uv: Vec2::ZERO,
            sway,
            look,
        });
        self.points.len() as u32 - 1
    }

    fn blades(&mut self, count: u32, far: bool, height: f32) {
        for i in 0..count {
            let r = |k: u32| random(i * 7 + k + 1);
            let angle = (i as f32 + r(0) * 0.8) / count as f32 * std::f32::consts::TAU;
            let out = Vec3::new(angle.cos(), 0.0, angle.sin());
            let side = Quat::from_rotation_y(0.6 * (r(1) - 0.5)) * Vec3::new(-out.z, 0.0, out.x);
            let high = height * (0.65 + 0.55 * r(2));
            let wide = if far { 0.045 } else { 0.022 } * (0.8 + 0.4 * r(3));
            let foot = out * (0.03 + 0.1 * r(4)) - Vec3::Y * 0.03;
            let bend = out * high * (0.25 + 0.45 * r(5));
            // They are lit like the ground they stand on, so that a meadow
            // is as bright as what is below it.
            let normal = Vec3::Y + out * 0.25;
            let shade = |t: f32| LEAF.map(|c| c * (1.0 + 1.1 * t));
            let mut row = |t: f32, wide: f32| {
                let at = foot + bend * t * t + Vec3::Y * high * t;
                [-1.0, 1.0].map(|s| self.point(at + side * wide * s, normal, shade(t), t * t, 0))
            };
            let [a, b] = row(0.0, wide);
            let (mut a, mut b) = (a, b);
            if !far {
                let [c, d] = row(0.5, wide * 0.75);
                self.indices.extend([a, b, d, a, d, c]);
                (a, b) = (c, d);
            }
            let at = foot + bend + Vec3::Y * high;
            let tip = self.point(at, normal, shade(1.0), 1.0, 0);
            self.indices.extend([a, b, tip]);
        }
    }

    fn flower(&mut self, far: bool) {
        self.blades(if far { 1 } else { 3 }, true, 0.25);
        let high = 0.38;
        let stem = |y: f32| 0.008 + 0.002 * y;
        let mut foot = [0; 3];
        for (i, slot) in foot.iter_mut().enumerate() {
            let angle = i as f32 * std::f32::consts::TAU / 3.0;
            let out = Vec3::new(angle.cos(), 0.0, angle.sin());
            *slot = self.point(out * stem(0.0), Vec3::Y, LEAF, 0.0, 0);
        }
        let top = self.point(Vec3::Y * high, Vec3::Y, LEAF, 0.8, 0);
        for i in 0..3 {
            self.indices.extend([foot[i], foot[(i + 1) % 3], top]);
        }
        let petals = if far { 3 } else { 6 };
        let heart = Vec3::Y * (high + 0.005);
        for i in 0..petals {
            let at = |t: f32, out: f32, up: f32| {
                let angle = (i as f32 + t) / petals as f32 * std::f32::consts::TAU;
                heart + Vec3::new(angle.cos() * out, up, angle.sin() * out)
            };
            let a = self.point(heart, Vec3::Y, gray(0.75), 0.8, PETAL);
            let b = self.point(at(0.08, 0.05, 0.02), Vec3::Y, gray(1.0), 0.8, PETAL);
            let c = self.point(at(0.5, 0.085, 0.03), Vec3::Y, gray(1.0), 0.8, PETAL);
            let d = self.point(at(0.92, 0.05, 0.02), Vec3::Y, gray(1.0), 0.8, PETAL);
            self.indices.extend([a, b, c, a, c, d]);
        }
        if !far {
            let gold = [0.75, 0.42, 0.03];
            let ring = [0.0, 1.0, 2.0, 3.0].map(|i: f32| {
                let angle = i * std::f32::consts::FRAC_PI_2;
                let out = Vec3::new(angle.cos(), 0.0, angle.sin()) * 0.022;
                self.point(heart + out + Vec3::Y * 0.012, Vec3::Y, gold, 0.8, 0)
            });
            let tip = self.point(heart + Vec3::Y * 0.022, Vec3::Y, gold, 0.8, 0);
            for i in 0..4 {
                self.indices.extend([ring[i], ring[(i + 1) % 4], tip]);
            }
        }
    }

    /// A lumpy ball of leaves. `floor` is where the plant is darkest and
    /// `top` where it is brightest.
    #[allow(clippy::too_many_arguments)]
    fn blob(
        &mut self,
        middle: Vec3,
        size: Vec3,
        fine: u32,
        lumps: f32,
        [floor, top]: [f32; 2],
        sway: impl Fn(f32) -> f32,
        seed: u32,
    ) {
        let (points, triangles) = ball(fine);
        let first = self.points.len() as u32;
        for (i, p) in points.iter().enumerate() {
            let lump = 1.0 + lumps * (random(seed * 1000 + i as u32) - 0.5);
            let at = middle + *p * size * lump;
            let light = ((at.y - floor) / (top - floor)).clamp(0.0, 1.0);
            let shade = 0.5 + 0.8 * light + 0.35 * (random(seed * 77 + i as u32) - 0.5);
            // Bent up, as leaves let light through.
            let normal = *p / size + Vec3::Y * 0.35;
            self.point(at, normal, LEAF.map(|c| c * shade * 1.35), sway(at.y), 0);
        }
        self.indices.extend(triangles.iter().map(|i| first + i));
    }

    fn trunk(&mut self, height: f32, radius: [f32; 2], sides: u32) {
        let first = self.points.len() as u32;
        for i in 0..sides {
            let angle = i as f32 / sides as f32 * std::f32::consts::TAU;
            let out = Vec3::new(angle.cos(), 0.0, angle.sin());
            let shade = 0.75 + 0.5 * random(i + 31);
            let color = BARK.map(|c| c * shade);
            for (y, r) in [(-0.3, radius[0] * 1.3), (height, radius[1])] {
                let sway = (y / 8.0).max(0.0).powi(2);
                self.point(out * r + Vec3::Y * y, out, color, sway, 0);
            }
        }
        for i in 0..sides {
            let (a, b) = (first + i * 2, first + (i + 1) % sides * 2);
            self.indices.extend([a, a + 1, b + 1, a, b + 1, b]);
        }
    }

    fn bush(&mut self, far: bool) {
        let sway = |y: f32| (y / 1.2).max(0.0).powi(2) * 0.6;
        let all = [
            (Vec3::new(0.0, 0.5, 0.0), Vec3::new(0.65, 0.6, 0.6)),
            (Vec3::new(0.5, 0.32, 0.2), Vec3::new(0.45, 0.4, 0.45)),
            (Vec3::new(-0.35, 0.35, 0.35), Vec3::new(0.45, 0.42, 0.4)),
            (Vec3::new(-0.1, 0.33, -0.45), Vec3::new(0.45, 0.42, 0.4)),
        ];
        let count = if far { 2 } else { all.len() };
        for (i, (middle, size)) in all.into_iter().take(count).enumerate() {
            let fine = u32::from(!far);
            self.blob(middle, size, fine, 0.3, [0.0, 1.0], sway, i as u32 + 1);
        }
    }

    fn tree(&mut self, far: bool) {
        let sway = |y: f32| (y / 8.0).max(0.0).powi(2);
        self.trunk(4.2, [0.24, 0.13], if far { 3 } else { 7 });
        let all = [
            (Vec3::new(0.0, 5.6, 0.0), Vec3::new(1.9, 1.7, 1.9)),
            (Vec3::new(1.2, 4.5, 0.5), Vec3::new(1.45, 1.1, 1.4)),
            (Vec3::new(-1.0, 4.7, 0.9), Vec3::new(1.4, 1.15, 1.4)),
            (Vec3::new(-0.4, 4.4, -1.2), Vec3::new(1.5, 1.1, 1.4)),
            (Vec3::new(0.5, 6.7, -0.3), Vec3::new(1.2, 1.0, 1.2)),
        ];
        if far {
            let middle = Vec3::new(0.0, 5.3, 0.0);
            let size = Vec3::new(2.4, 2.2, 2.4);
            return self.blob(middle, size, 1, 0.35, [3.4, 7.4], sway, 9);
        }
        for (i, (middle, size)) in all.into_iter().enumerate() {
            self.blob(middle, size, 2, 0.24, [3.4, 7.4], sway, i as u32 + 11);
        }
    }

    fn pine(&mut self, far: bool) {
        self.trunk(
            if far { 2.0 } else { 7.0 },
            [0.2, 0.05],
            if far { 3 } else { 6 },
        );
        let (layers, sides) = if far { (2, 5) } else { (6, 11) };
        for layer in 0..layers {
            let t = layer as f32 / layers as f32;
            let foot = 1.3 + 6.3 * t;
            let radius = 1.9 * (1.0 - t * 0.85);
            let high = if far { 4.4 } else { 2.3 } * (1.0 - t * 0.35);
            let shade = 0.5 + 0.55 * t;
            let color = |s: f32| [0.05 * s, 0.14 * s, 0.045 * s];
            let sway = |y: f32| (y / 9.0).max(0.0).powi(2);
            let first = self.points.len() as u32;
            for i in 0..sides {
                let long = 0.8 + 0.4 * random(layer * 40 + i);
                let angle = (i as f32 + t * 5.0) / sides as f32 * std::f32::consts::TAU;
                let out = Vec3::new(angle.cos(), 0.0, angle.sin());
                let y = foot - 0.3 * long;
                let at = out * radius * long + Vec3::Y * y;
                self.point(at, out + Vec3::Y * 0.7, color(shade * 1.35), sway(y), 0);
            }
            let y = foot + high;
            let tip = self.point(Vec3::Y * y, Vec3::Y, color(shade), sway(y), 0);
            let y = foot + 0.35;
            let dark = self.point(Vec3::Y * y, Vec3::NEG_Y, color(shade * 0.3), sway(y), 0);
            for i in 0..sides {
                let (a, b) = (first + i, first + (i + 1) % sides);
                self.indices.extend([a, tip, b, a, b, dark]);
            }
        }
    }

    fn stone(&mut self, far: bool) {
        let (points, triangles) = ball(u32::from(!far));
        let points: Vec<Vec3> = points
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let lump = 0.75 + 0.45 * random(i as u32 + 500);
                *p * Vec3::new(0.62, 0.45, 0.52) * lump + Vec3::Y * 0.18
            })
            .collect();
        // Every side is flat.
        for t in triangles.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|i| points[t[i] as usize]);
            let normal = (b - a).cross(c - a);
            let shade = 0.17 + 0.05 * random(t[0] * 31 + t[1]);
            let three = [a, b, c].map(|p| self.point(p, normal, gray(shade), 0.0, 0));
            self.indices.extend(three);
        }
    }
}

/// A ball of triangles: 20 of them, and four times as many each time it is
/// finer.
fn ball(fine: u32) -> (Vec<Vec3>, Vec<u32>) {
    let t = (1.0 + 5f32.sqrt()) / 2.0;
    let mut points: Vec<Vec3> = [
        [-1.0, t, 0.0],
        [1.0, t, 0.0],
        [-1.0, -t, 0.0],
        [1.0, -t, 0.0],
        [0.0, -1.0, t],
        [0.0, 1.0, t],
        [0.0, -1.0, -t],
        [0.0, 1.0, -t],
        [t, 0.0, -1.0],
        [t, 0.0, 1.0],
        [-t, 0.0, -1.0],
        [-t, 0.0, 1.0],
    ]
    .map(|p| Vec3::from(p).normalize())
    .to_vec();
    let mut triangles: Vec<u32> = vec![
        0, 11, 5, 0, 5, 1, 0, 1, 7, 0, 7, 10, 0, 10, 11, 1, 5, 9, 5, 11, 4, 11, 10, 2, 10, 7, 6, 7,
        1, 8, 3, 9, 4, 3, 4, 2, 3, 2, 6, 3, 6, 8, 3, 8, 9, 4, 9, 5, 2, 4, 11, 6, 2, 10, 8, 6, 7, 9,
        8, 1,
    ];
    for _ in 0..fine {
        let mut middles = std::collections::HashMap::new();
        let mut next = Vec::with_capacity(triangles.len() * 4);
        for t in triangles.as_chunks::<3>().0 {
            let [ab, bc, ca] = [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])].map(|(a, b)| {
                *middles.entry((a.min(b), a.max(b))).or_insert_with(|| {
                    let middle = points[a as usize] + points[b as usize];
                    points.push(middle.normalize());
                    points.len() as u32 - 1
                })
            });
            next.extend([t[0], ab, ca, t[1], bc, ab, t[2], ca, bc, ab, bc, ca]);
        }
        triangles = next;
    }
    (points, triangles)
}

/// What is needed for plants that have no pictures.
pub(crate) const WHITE: Pixels<'static> = Pixels {
    size: (1, 1),
    rgba: &[255; 4],
};
