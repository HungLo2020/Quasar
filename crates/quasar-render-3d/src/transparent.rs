//! Blended draws, sorted from back to front.
use super::*;
use quasar_math::{Mat4, Vec3};

/// How a transparent draw combines with the colour already in the target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendMode {
    /// `src * a + dst * (1 - a)`: glass, holograms, ghost previews.
    #[default]
    Alpha,
    /// `src * a + dst`: beams, flames, sparks and glows. Order-independent.
    Additive,
    /// `src + dst * (1 - a)` for colours already multiplied by alpha.
    Premultiplied,
}

impl BlendMode {
    pub(crate) fn state(self) -> BlendState {
        match self {
            Self::Alpha => BlendState::ALPHA_BLENDING,
            Self::Premultiplied => BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            Self::Additive => BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::SrcAlpha,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent {
                    src_factor: BlendFactor::Zero,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
            },
        }
    }
}

/// Indices of `items` (model matrix, local bounds) ordered farthest first by
/// the NDC depth of each bounds centre. Points behind the camera sort last;
/// ties keep submission order, so the result is deterministic.
pub fn sort_back_to_front(
    view_projection: Mat4,
    items: impl IntoIterator<Item = (Mat4, ([f32; 3], [f32; 3]))>,
) -> Vec<usize> {
    let mut keyed: Vec<(usize, f32)> = items
        .into_iter()
        .enumerate()
        .map(|(index, (model, (min, max)))| {
            let center = (Vec3::from(min) + Vec3::from(max)) * 0.5;
            let clip = view_projection * model * center.extend(1.0);
            let depth = if clip.w > f32::EPSILON && (clip.z / clip.w).is_finite() {
                clip.z / clip.w
            } else {
                f32::NEG_INFINITY
            };
            (index, depth)
        })
        .collect();
    keyed.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    keyed.into_iter().map(|(index, _)| index).collect()
}

/// One sorted, blended draw for [`SurfaceRenderState3D::prepare_transparent`]:
/// a [`SurfaceMaterial`] (normal map, shadow receiving) with a blend mode.
pub struct SurfaceTransparentDraw3D<'a> {
    pub mesh: &'a Mesh,
    pub model: Mat4,
    pub material: SurfaceMaterial,
    pub blend: BlendMode,
    /// Transparent surfaces normally test depth without writing it so they
    /// do not hide each other; enable for e.g. alpha-tested foliage.
    pub depth_write: bool,
}

impl<'a> SurfaceTransparentDraw3D<'a> {
    pub fn new(
        mesh: &'a Mesh,
        model: Mat4,
        material: impl Into<SurfaceMaterial>,
        blend: BlendMode,
    ) -> Self {
        Self {
            mesh,
            model,
            material: material.into(),
            blend,
            depth_write: false,
        }
    }
}

impl SurfaceRenderState3D {
    /// Draws blended surfaces back to front into a linear target, usually a
    /// [`SceneTarget`] after the opaque pass (pass [`PassOptions::load`]).
    ///
    /// Requires `lighting.output_color_space == ColorSpace::Linear`; encode
    /// once afterwards with [`PostChain`].
    #[allow(
        clippy::too_many_arguments,
        reason = "Explicit caller-owned pass inputs preserve independent composition."
    )]
    pub fn prepare_transparent(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: LitCamera3D,
        lighting: Lighting<'_>,
        draws: &[SurfaceTransparentDraw3D<'_>],
        shadows: Option<&ShadowBinding>,
        options: impl Into<LitPassOptions>,
    ) -> GraphicsResult<Prepared3D> {
        if lighting.output_color_space != ColorSpace::Linear {
            return Err(error(
                "transparent draws need a linear target; encode sRGB once in the post chain",
            ));
        }
        let materials: Vec<_> = draws.iter().map(|d| &d.material).collect();
        self.validate(&lighting, &materials, shadows)?;
        let bases: Vec<_> = draws
            .iter()
            .map(|d| {
                let mut base = d.material.lit.base.clone();
                base.transparent = true;
                base.depth_write = d.depth_write;
                base
            })
            .collect();
        let order = sort_back_to_front(
            camera.view_projection,
            draws.iter().map(|d| (d.model, d.mesh.local_bounds())),
        );
        let data = self.light_bytes(camera, lighting)?;
        let input: Vec<_> = order
            .iter()
            .map(|&index| {
                let d = &draws[index];
                Input {
                    mesh: d.mesh,
                    model: d.model,
                    base: &bases[index],
                    lit: Some(&d.material.lit),
                    normal: d.material.normal_map.as_ref(),
                    emissive: d.material.emissive_map.as_ref(),
                    finish: d.material.finish_map.as_ref(),
                    receives_shadows: d.material.receives_shadows,
                    shader: d.material.shader.as_ref(),
                    blend: Some(d.blend),
                }
            })
            .collect();
        self.core.prepare(
            gpu,
            target,
            Camera3D {
                view_projection: camera.view_projection,
                light_direction: [0., 1., 0.],
            },
            &input,
            options.into().pass,
            Some(&data),
            shadows,
        )
    }
}
