//! Particle effects in the standard renderer: each effect is one mesh of
//! squares that face the camera, sorted among sprites and see-through
//! shapes like one of them.

use super::facing::Facing;
use super::objects::{Placed, draw, surface, unlit};
use super::pictures::{Image, Pictures};
use super::{OBJECTS_ORDER, SceneView, SeeThrough, StandardPart, StandardParts, Step, StepContext};
use crate::runtime::Extracted;
use quasar_assets::AssetFiles;
use quasar_components::{GlobalTransform, InLevel, MotionSystems, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::Vec3;
use quasar_render_3d::{
    BlendMode, Mat4 as Mat, Material, Mesh as GpuMesh, MeshFacePolicy, SurfaceRenderState3D, Vertex,
};
use quasar_runtime::{App, Extract};
use quasar_systems::particles::{
    Particle, ParticleEffect, ParticlePlugin, ParticleState, ParticleSystems, Particles, size_of,
};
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

/// Draws the [`Particles`] of a game.
pub(super) fn install(app: &mut App, parts: &StandardParts, files: &AssetFiles) {
    app.add_plugins(ParticlePlugin);
    app.add_systems(
        Extract,
        extract_particles
            .after(MotionSystems)
            .after(ParticleSystems),
    );
    let files = files.clone();
    parts.add(OBJECTS_ORDER + 10, "particles", move |gpu| {
        Ok(Box::new(ParticlePart::new(gpu, files.clone())?))
    });
}

/// `Extract`: copies the particles into a [`ParticleFrame`].
pub fn extract_particles(
    mut out: ResMut<Extracted>,
    viewed: Option<Res<ViewedLevel>>,
    entities: Query<(Entity, &ParticleState, &GlobalTransform, &InLevel), With<Particles>>,
) {
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    let shown = entities
        .iter()
        .filter(|(.., level)| viewed.shows(Some(level)));
    let mut all: Vec<_> = shown.collect();
    all.sort_unstable_by_key(|(e, ..)| *e);
    let mut items = Vec::new();
    for (_, state, place, _) in all {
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

pub(super) type Shape = (Vec<Vertex>, Vec<[f32; 4]>, Vec<u32>);

pub(super) fn squares(item: &ParticleItem, facing: &Facing, eye: Vec3, forward: Vec3) -> Shape {
    let effect = &item.effect;
    let mut order: Vec<u32> = (0..item.particles.len() as u32).collect();
    if !effect.glow && !effect.flat {
        // Light adds up in any order; the rest is seen through one another.
        let far = |i: u32| (item.particles[i as usize].at - eye).dot(forward);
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
        let seen = p.velocity - forward * p.velocity.dot(forward);
        let (right, up) = if effect.stretch > 0.0 && seen.length_squared() > 1e-12 {
            let up = seen.normalize();
            let long = size + seen.length() * effect.stretch;
            (
                up.cross(forward).normalize_or(facing.right) * size,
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
                normal: (-forward).to_array(),
                uv: [x + 0.5, 0.5 - y],
            });
            colors.push(color);
        }
        indices.extend([0, 2, 1, 0, 3, 2].map(|i| first + i));
    }
    (vertices, colors, indices)
}

/// Draws a [`ParticleFrame`].
pub(super) struct ParticlePart {
    surface: SurfaceRenderState3D,
    /// What a particle without a picture looks like.
    dot: Image,
    pictures: Pictures,
    effects: Vec<(SeeThrough, Placed)>,
}

impl ParticlePart {
    pub fn new(gpu: &Gpu, files: AssetFiles) -> GraphicsResult<Self> {
        Ok(Self {
            surface: surface(gpu)?,
            dot: Image::new(gpu, "particle dot", (64, 64), &dot(64))?,
            pictures: Pictures::new(files),
            effects: Vec::new(),
        })
    }

    fn clear(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for (_, mut placed) in self.effects.drain(..) {
            placed.mesh.release(gpu)?;
        }
        Ok(())
    }

    /// Makes the meshes of this frame.
    fn arrange(&mut self, frame: &ParticleFrame, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let facing = Facing::new(ctx.view.view_projection);
        for item in &frame.0 {
            let (vertices, mut colors, indices) =
                squares(item, &facing, ctx.view.eye, ctx.view.forward);
            for color in &mut colors {
                let [r, g, b, a] = *color;
                let [r, g, b] = ctx.light([r, g, b]);
                *color = [r, g, b, a];
            }
            if indices.is_empty() {
                continue;
            }
            let effect = &item.effect;
            let picture = if effect.image.is_empty() {
                &self.dot
            } else {
                self.pictures.need(ctx.gpu, &effect.image, true);
                let picture = self.pictures.get(&effect.image, true);
                picture.unwrap_or(&self.dot)
            };
            let mut material = unlit(Material {
                transparent: true,
                depth_write: false,
                ..Material::textured(&picture.view)
            });
            material.blend = effect.glow.then_some(BlendMode::Additive);
            let mut mesh = GpuMesh::upload_colored(ctx.gpu, &vertices, &colors, &indices)?;
            mesh.set_face_policy(MeshFacePolicy::DoubleSided);
            let at = SeeThrough {
                layer: effect.layer,
                distance: ctx.view.distance(item.at.into()),
            };
            let placed = Placed {
                mesh,
                model: Mat::IDENTITY,
                material,
                casts_shadow: false,
                closed: false,
            };
            self.effects.push((at, placed));
        }
        Ok(())
    }
}

impl StandardPart for ParticlePart {
    fn name(&self) -> &str {
        "particles"
    }

    fn problems(&self) -> &[String] {
        &self.pictures.problems
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if step == Step::Prepare {
            self.clear(ctx.gpu)?;
            if let Some(frame) = ctx.snapshot.get::<ParticleFrame>() {
                self.arrange(frame, ctx)?;
            }
        }
        Ok(())
    }

    fn see_through(&self, _view: &SceneView) -> Vec<SeeThrough> {
        self.effects.iter().map(|(at, _)| *at).collect()
    }

    fn draw_see_through(
        &mut self,
        items: &[usize],
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        let glows = |i: &usize| self.effects[*i].1.material.blend.is_some();
        for run in items.chunk_by(|a, b| glows(a) == glows(b)) {
            let draws: Vec<_> = run.iter().map(|&i| self.effects[i].1.draw()).collect();
            draw(&mut self.surface, &draws, ctx)?;
        }
        Ok(())
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.clear(gpu)?;
        self.pictures.clear();
        self.surface.release(gpu)
    }
}

/// A soft round dot of `size` by `size` pixels, for effects without a
/// picture.
fn dot(size: u32) -> Vec<u8> {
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
        Facing::new(projection * view)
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
        let shape = squares(&item(effect, Vec3::X), &facing, Vec3::Z * 5.0, Vec3::NEG_Z);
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
        let shape = squares(
            &item(effect, Vec3::X * 10.0),
            &ahead(),
            Vec3::Z * 5.0,
            Vec3::NEG_Z,
        );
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
