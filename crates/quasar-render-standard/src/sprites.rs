//! Draws sprites. Those that come one after another and show the same
//! picture, or frames of the same sheet, are drawn together.
use super::objects::{Placed, draw, surface, unlit};
use super::pictures::{Image, Pictures};
use super::{SceneView, SeeThrough, SpriteItem, StandardFrame, StandardPart, Step, StepContext};
use quasar_assets::AssetFiles;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::{Material, Mesh as GpuMesh, MeshFacePolicy, SurfaceRenderState3D, Vertex};

/// Draws a [`StandardFrame`]'s sprites.
pub(super) struct Sprites {
    surface: SurfaceRenderState3D,
    /// Doesn't blend between pixels.
    sharp: vulkanic_gal::Sampler,
    /// For a sprite without a picture.
    white: Image,
    pictures: Pictures,
    /// This frame's, with where they are sorted.
    sprites: Vec<(SeeThrough, SpriteItem)>,
    /// Drawn this frame.
    meshes: Vec<Placed>,
}

/// What sprites have in common that are drawn together.
fn same(a: &SpriteItem, b: &SpriteItem) -> bool {
    a.picture == b.picture && a.sprite.smooth == b.sprite.smooth && a.sprite.tint == b.sprite.tint
}

/// The corners of a sprite in the picture: left, top, right, bottom.
fn corners(item: &SpriteItem, size: (u32, u32)) -> [f32; 4] {
    let [x, y, w, h] = item.area;
    if w == 0.0 || h == 0.0 {
        return [0.0, 0.0, 1.0, 1.0];
    }
    // A little inside, so that nothing of the frame beside it shows.
    let inside: f32 = if item.sprite.smooth { 0.5 } else { 1.0 / 64.0 };
    let (left, right) = (x + inside.min(w / 2.0), x + w - inside.min(w / 2.0));
    let (top, bottom) = (y + inside.min(h / 2.0), y + h - inside.min(h / 2.0));
    let (wide, high) = (size.0.max(1) as f32, size.1.max(1) as f32);
    [left / wide, top / high, right / wide, bottom / high]
}

pub(super) fn squares<'a>(
    items: impl Iterator<Item = &'a SpriteItem>,
    size: (u32, u32),
) -> (Vec<Vertex>, Vec<u32>) {
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for item in items {
        let world = item.world;
        let sprite = &item.sprite;
        let [mut left, mut top, mut right, mut bottom] = corners(item, size);
        if sprite.flip_x {
            std::mem::swap(&mut left, &mut right);
        }
        if sprite.flip_y {
            std::mem::swap(&mut top, &mut bottom);
        }
        let first = vertices.len() as u32;
        let normal = world.transform_vector3(Vec3::Z).normalize_or(Vec3::Z);
        for (x, y, u, v) in [
            (-0.5, 0.5, left, top),
            (0.5, 0.5, right, top),
            (0.5, -0.5, right, bottom),
            (-0.5, -0.5, left, bottom),
        ] {
            let at = Vec3::new(x * sprite.size[0], y * sprite.size[1], 0.0);
            vertices.push(Vertex {
                position: world.transform_point3(at).to_array(),
                normal: normal.to_array(),
                uv: [u, v],
            });
        }
        indices.extend([0, 2, 1, 0, 3, 2].map(|i| first + i));
    }
    (vertices, indices)
}

impl Sprites {
    pub fn new(gpu: &Gpu, files: AssetFiles) -> GraphicsResult<Self> {
        Ok(Self {
            surface: surface(gpu)?,
            sharp: gpu.device.create_sampler(&vulkanic_gal::SamplerDescriptor {
                label: Some("sharp sprites"),
                ..Default::default()
            }),
            white: Image::new(gpu, "sprite white", (1, 1), &[255; 4])?,
            pictures: Pictures::new(files),
            sprites: Vec::new(),
            meshes: Vec::new(),
        })
    }

    fn arrange(&mut self, frame: &StandardFrame, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        self.sprites.clear();
        self.pictures.problems.sweep();
        for item in &frame.sprites {
            let world = item.world;
            if !world.is_finite() || item.sprite.tint[3] <= 0.0 {
                continue;
            }
            let smooth = item.sprite.smooth;
            if !item.picture.is_empty()
                && self.pictures.need(ctx.gpu, &item.picture, smooth)
                && !smooth
                && let Some(picture) = self.pictures.get(&item.picture, smooth)
            {
                self.surface
                    .set_texture_sampler(ctx.gpu, &picture.view, &self.sharp, false)?;
            }
            let at = SeeThrough {
                layer: item.sprite.layer,
                distance: ctx.view.distance(world.w_axis.truncate()),
            };
            self.sprites.push((at, item.clone()));
        }
        Ok(())
    }

    fn clear(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for mut placed in self.meshes.drain(..) {
            placed.mesh.release(gpu)?;
        }
        Ok(())
    }
}

impl StandardPart for Sprites {
    fn name(&self) -> &str {
        "sprites"
    }

    fn problems(&self) -> &[String] {
        &self.pictures.problems
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if step == Step::Prepare {
            self.clear(ctx.gpu)?;
            let empty = StandardFrame::default();
            self.arrange(ctx.snapshot.get().unwrap_or(&empty), ctx)?;
        }
        Ok(())
    }

    fn see_through(&self, _view: &SceneView) -> Vec<SeeThrough> {
        self.sprites.iter().map(|(at, _)| *at).collect()
    }

    fn draw_see_through(
        &mut self,
        items: &[usize],
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        let first = self.meshes.len();
        let item = |i: &usize| &self.sprites[*i].1;
        for run in items.chunk_by(|a, b| same(item(a), item(b))) {
            let sprite = &item(&run[0]).sprite;
            let picture = self.pictures.get(&item(&run[0]).picture, sprite.smooth);
            let picture = picture.unwrap_or(&self.white);
            let (vertices, indices) = squares(run.iter().map(item), picture.size);
            let mut mesh = GpuMesh::upload(ctx.gpu, &vertices, &indices)?;
            mesh.set_face_policy(MeshFacePolicy::DoubleSided);
            self.meshes.push(Placed {
                before: None,
                mesh,
                model: (Mat4::IDENTITY),
                material: unlit(Material {
                    tint: sprite.tint,
                    transparent: true,
                    depth_write: false,
                    ..Material::textured(&picture.view)
                }),
                casts_shadow: false,
                pose: 0,
                closed: false,
            });
        }
        let draws: Vec<_> = self.meshes[first..].iter().map(Placed::draw).collect();
        draw(&mut self.surface, &draws, ctx)
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.clear(gpu)?;
        self.sprites.clear();
        self.pictures.clear();
        self.surface.release(gpu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_components::Sprite;

    fn item(area: [f32; 4], sprite: Sprite) -> SpriteItem {
        SpriteItem {
            sprite,
            picture: "a.png".into(),
            area,
            world: Mat4::from_translation(Vec3::X * 3.0),
        }
    }

    #[test]
    fn a_frame_shows_only_itself() {
        let sharp = Sprite {
            smooth: false,
            flip_x: true,
            size: [2.0, 1.0],
            ..Default::default()
        };
        let items = [item([16.0, 0.0, 16.0, 16.0], sharp)];
        let (vertices, indices) = squares(items.iter(), (64, 16));
        assert_eq!(indices.len(), 6);
        // Mirrored: the frame's right side is at the left.
        assert_eq!(vertices[0].position, [2.0, 0.5, 0.0]);
        assert!(vertices[0].uv[0] < 0.5 && vertices[0].uv[0] > 0.499);
        assert!(vertices[1].uv[0] > 0.25 && vertices[1].uv[0] < 0.251);
        let smooth = item([0.0; 4], Sprite::default());
        assert_eq!(corners(&smooth, (64, 16)), [0.0, 0.0, 1.0, 1.0]);
        assert!(!same(&items[0], &smooth) && same(&smooth, &smooth));
    }
}
