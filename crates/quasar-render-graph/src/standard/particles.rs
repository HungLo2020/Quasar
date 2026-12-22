//! Particle effects in the standard renderer: each effect is one mesh of
//! squares that face the camera, sorted among sprites and see-through
//! shapes like one of them.

use crate::runtime::Extracted;
use quasar_components::GlobalTransform;
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Mat4, Vec3, Vec4};
use quasar_render_3d::{BlendMode, Mesh as GpuMesh, MeshFacePolicy, Vertex};
use quasar_systems::particles::{Particle, ParticleEffect, ParticleState, Particles, size_of};
use std::sync::Arc;

/// The particles of one effect, in the world.
#[derive(Clone, Debug)]
pub struct ParticleItem {
    pub effect: Arc<ParticleEffect>,
    pub particles: Vec<Particle>,
    /// Where the entity is.
    pub at: [f32; 3],
}

/// The particles drawn this frame (in the extracted snapshot).
#[derive(Clone, Debug, Default)]
pub struct ParticleFrame(pub Vec<ParticleItem>);

/// `Extract`: copies the particles into a [`ParticleFrame`].
pub fn extract_particles(
    mut out: ResMut<Extracted>,
    entities: Query<(Entity, &ParticleState, &GlobalTransform), With<Particles>>,
) {
    let mut all: Vec<_> = entities.iter().collect();
    all.sort_unstable_by_key(|(e, ..)| *e);
    let mut items = Vec::new();
    for (_, state, place) in all {
        for part in state.parts().iter().filter(|p| !p.live.is_empty()) {
            let mut particles = part.live.clone();
            if part.effect.follow {
                let size = size_of(&part.space);
                for p in &mut particles {
                    p.at = part.space.transform_point3(p.at);
                    p.velocity = part.space.transform_vector3(p.velocity);
                    p.scale *= size;
                }
            }
            items.push(ParticleItem {
                effect: part.effect.clone(),
                particles,
                at: place.translation().to_array(),
            });
        }
    }
    if !items.is_empty() {
        out.insert(ParticleFrame(items));
    }
}

/// Which way is right and up on the screen, in the world.
struct Facing {
    right: Vec3,
    up: Vec3,
    forward: Vec3,
}

impl Facing {
    fn new(view_projection: Mat4, forward: Vec3) -> Self {
        let back = view_projection.inverse();
        let at = |x: f32, y: f32| {
            let p = back * Vec4::new(x, y, 0.5, 1.0);
            p.truncate() / p.w
        };
        let middle = at(0.0, 0.0);
        Self {
            right: (at(1.0, 0.0) - middle).normalize_or(Vec3::X),
            up: (at(0.0, 1.0) - middle).normalize_or(Vec3::Y),
            forward,
        }
    }
}

type Shape = (Vec<Vertex>, Vec<[f32; 4]>, Vec<u32>);

fn squares(item: &ParticleItem, facing: &Facing, eye: Vec3) -> Shape {
    let effect = &item.effect;
    let mut order: Vec<u32> = (0..item.particles.len() as u32).collect();
    if !effect.glow && !effect.flat {
        // Light adds up in any order; the rest is seen through one another.
        let far = |i: u32| (item.particles[i as usize].at - eye).dot(facing.forward);
        order.sort_by(|a, b| far(*b).total_cmp(&far(*a)));
    }
    let mut vertices = Vec::with_capacity(order.len() * 4);
    let mut colors = Vec::with_capacity(order.len() * 4);
    let mut indices = Vec::with_capacity(order.len() * 6);
    for i in order {
        let p = &item.particles[i as usize];
        let part = (p.age / p.life.max(1e-6)).clamp(0.0, 1.0);
        let size = (effect.size[0] + (effect.size[1] - effect.size[0]) * part) * p.scale;
        let color = effect.color(part).map(|c| c.max(0.0));
        if !size.is_finite() || size <= 0.0 || color[3] <= 0.0 {
            continue;
        }
        // Along its way as it is seen, when it is stretched.
        let seen = p.velocity - facing.forward * p.velocity.dot(facing.forward);
        let (right, up) = if effect.stretch > 0.0 && seen.length_squared() > 1e-12 {
            let up = seen.normalize();
            let long = size + seen.length() * effect.stretch;
            (
                up.cross(facing.forward).normalize_or(facing.right) * size,
                up * long,
            )
        } else {
            let (sin, cos) = p.angle.sin_cos();
            (
                (facing.right * cos + facing.up * sin) * size,
                (facing.up * cos - facing.right * sin) * size,
            )
        };
        let first = vertices.len() as u32;
        for (x, y) in [(-0.5, 0.5), (0.5, 0.5), (0.5, -0.5), (-0.5, -0.5)] {
            vertices.push(Vertex {
                position: (p.at + right * x + up * y).to_array(),
                normal: (-facing.forward).to_array(),
                uv: [x + 0.5, 0.5 - y],
            });
            colors.push(color);
        }
        indices.extend([0, 2, 1, 0, 3, 2].map(|i| first + i));
    }
    (vertices, colors, indices)
}

struct Drawn {
    mesh: GpuMesh,
    image: String,
    glow: bool,
    layer: i32,
    at: [f32; 3],
}

/// The meshes of this frame's particles.
#[derive(Default)]
pub struct ParticleMeshes {
    drawn: Vec<Drawn>,
}

/// What to draw for one effect.
pub struct ParticleDraw<'a> {
    pub mesh: &'a GpuMesh,
    pub image: &'a str,
    pub blend: BlendMode,
    pub layer: i32,
    pub at: [f32; 3],
}

impl ParticleMeshes {
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        frame: Option<&ParticleFrame>,
        view_projection: Mat4,
        eye: [f32; 3],
        forward: Vec3,
    ) -> GraphicsResult<()> {
        self.release(gpu)?;
        let facing = Facing::new(view_projection, forward);
        for item in frame.into_iter().flat_map(|f| &f.0) {
            let (vertices, colors, indices) = squares(item, &facing, eye.into());
            if indices.is_empty() {
                continue;
            }
            let mut mesh = GpuMesh::upload_colored(gpu, &vertices, &colors, &indices)?;
            mesh.set_face_policy(MeshFacePolicy::DoubleSided);
            self.drawn.push(Drawn {
                mesh,
                image: item.effect.image.clone(),
                glow: item.effect.glow,
                layer: item.effect.layer,
                at: item.at,
            });
        }
        Ok(())
    }

    pub fn draws(&self) -> impl Iterator<Item = ParticleDraw<'_>> {
        self.drawn.iter().map(|d| ParticleDraw {
            mesh: &d.mesh,
            image: &d.image,
            blend: if d.glow {
                BlendMode::Additive
            } else {
                BlendMode::Alpha
            },
            layer: d.layer,
            at: d.at,
        })
    }

    pub fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for mut drawn in self.drawn.drain(..) {
            drawn.mesh.release(gpu)?;
        }
        Ok(())
    }
}

/// A soft round dot of `size` by `size` pixels, for effects without a
/// picture.
pub fn dot(size: u32) -> Vec<u8> {
    let half = size as f32 / 2.0;
    (0..size * size)
        .flat_map(|i| {
            let x = ((i % size) as f32 + 0.5 - half) / half;
            let y = ((i / size) as f32 + 0.5 - half) / half;
            let near = (1.0 - x.hypot(y)).clamp(0.0, 1.0);
            let soft = near * near * (3.0 - 2.0 * near);
            [255, 255, 255, (soft * 255.0).round() as u8]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(effect: ParticleEffect, velocity: Vec3) -> ParticleItem {
        let mut state = quasar_systems::particles::Particle::still(Vec3::new(1.0, 2.0, 0.0), 1.0);
        state.velocity = velocity;
        ParticleItem {
            effect: Arc::new(effect),
            particles: vec![state],
            at: [0.0; 3],
        }
    }

    fn ahead() -> Facing {
        let view = quasar_math::look_to(Vec3::Z * 5.0, Vec3::NEG_Z, Vec3::Y).unwrap();
        let projection = quasar_math::perspective(1.0, 1.5, 0.1, 50.0).unwrap();
        Facing::new(projection * view, Vec3::NEG_Z)
    }

    fn bounds((vertices, ..): &Shape) -> (Vec3, Vec3) {
        let at = |v: &Vertex| Vec3::from_array(v.position);
        let first = at(&vertices[0]);
        vertices
            .iter()
            .fold((first, first), |(a, b), v| (a.min(at(v)), b.max(at(v))))
    }

    #[test]
    fn squares_face_the_camera() {
        let facing = ahead();
        assert!(facing.right.abs_diff_eq(Vec3::X, 1e-3), "{}", facing.right);
        assert!(facing.up.abs_diff_eq(Vec3::Y, 1e-3), "{}", facing.up);
        let effect = ParticleEffect {
            size: [0.5; 2],
            ..Default::default()
        };
        let shape = squares(&item(effect, Vec3::X), &facing, Vec3::Z * 5.0);
        let (least, most) = bounds(&shape);
        assert!(
            least.abs_diff_eq(Vec3::new(0.75, 1.75, 0.0), 1e-3),
            "{least}"
        );
        assert!(most.abs_diff_eq(Vec3::new(1.25, 2.25, 0.0), 1e-3), "{most}");
    }

    #[test]
    fn fast_ones_are_stretched_along_their_way() {
        let effect = ParticleEffect {
            size: [0.2; 2],
            stretch: 0.1,
            ..Default::default()
        };
        let shape = squares(&item(effect, Vec3::X * 10.0), &ahead(), Vec3::Z * 5.0);
        let (least, most) = bounds(&shape);
        assert!((most - least).abs_diff_eq(Vec3::new(1.2, 0.2, 0.0), 1e-3));
    }

    #[test]
    fn the_dot_is_round_and_soft() {
        let dot = dot(16);
        let alpha = |x: usize, y: usize| dot[(y * 16 + x) * 4 + 3];
        assert!(alpha(8, 8) > 230 && alpha(0, 0) == 0 && alpha(8, 0) < 10);
        assert!(alpha(12, 8) < alpha(9, 8));
    }
}
