//! Shaders of materials: what they change, what they move, and what they
//! leave to the renderer.
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::*;

mod support;

const SIZE: u32 = 64;

struct Bench {
    gpu: Gpu,
    surfaces: SurfaceRenderState3D,
    shadows: ShadowRenderState3D,
    quad: Mesh,
    white: vulkanic_gal::TextureView,
    _texture: vulkanic_gal::Texture,
}

impl Bench {
    fn new() -> Self {
        let gpu = Gpu::headless().unwrap();
        let mut data = MeshData::plane(1.0, 1.0, 8);
        data = data.transformed(Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2));
        let quad = Mesh::upload(&gpu, &data.vertices, &data.indices).unwrap();
        let (_texture, white) = support::upload_color(&gpu, [255; 4]).unwrap();
        Self {
            surfaces: SurfaceRenderState3D::new(&gpu, 4, 2).unwrap(),
            shadows: ShadowRenderState3D::new(&gpu, ShadowConfig::default()).unwrap(),
            gpu,
            quad,
            white,
            _texture,
        }
    }

    fn compile(&self, source: &str) -> CompiledShader {
        let shader = MaterialShader::new(source).unwrap_or_else(|e| panic!("{e}"));
        shader.compile(&self.gpu).unwrap()
    }

    fn material(&self, shading: ShadingModel, shader: Option<ShaderMaterial>) -> SurfaceMaterial {
        let mut lit = LitMaterial::textured(&self.white);
        lit.shading = shading;
        SurfaceMaterial {
            shader,
            ..lit.into()
        }
    }

    /// The scene from above in an orthographic view 4 units wide, with a sun
    /// from there if it is lit.
    fn draw(&mut self, draws: &[SurfaceDraw3D<'_>], casters: &[ShadowCaster<'_>]) -> Vec<u8> {
        let view = quasar_math::orthographic(-2., 2., -2., 2., 0.1, 10.).unwrap()
            * Mat4::from_translation(Vec3::new(0., 0., -4.));
        let camera = LitCamera3D {
            position: [0., 0., 4.],
            view_projection: view,
        };
        let sun = [Light::Directional {
            direction: [0., 0., -1.],
            color: [1.; 3],
            intensity: 1.,
        }];
        let maps = [ShadowView {
            light_index: 0,
            view_projection: view,
            settings: ShadowSettings::default(),
            casters,
        }];
        let shadow = (!casters.is_empty()).then(|| self.shadows.prepare(&self.gpu, &maps).unwrap());
        let target = OffscreenTarget::new(&self.gpu, SIZE, SIZE).unwrap();
        let image = target.render(&self.gpu, |gpu, target| {
            let drawn = self.surfaces.prepare(
                gpu,
                target,
                camera,
                Lighting {
                    ambient: [0.1; 3],
                    lights: &sun,
                    ..Default::default()
                },
                draws,
                shadow.as_ref().map(PreparedShadows::binding),
                PassOptions {
                    clear_color: Some([0., 0., 0., 1.]),
                    clear_depth: true,
                },
            )?;
            let mut all: Vec<_> = shadow.into_iter().map(|s| s.commands).collect();
            all.push(drawn.commands);
            Ok(all)
        });
        image.unwrap().rgba
    }

    fn one(&mut self, material: SurfaceMaterial) -> Vec<u8> {
        let quad = self.quad.clone();
        let draw = SurfaceDraw3D {
            mesh: &quad,
            model: Mat4::IDENTITY,
            material,
        };
        self.draw(&[draw], &[])
    }
}

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * SIZE + x) * 4) as usize;
    rgba[i..i + 3].try_into().unwrap()
}

/// One that changes nothing gives the same picture as none, however the
/// material is lit.
#[test]
#[ignore = "requires Vulkan"]
fn a_shader_that_does_nothing_changes_nothing() {
    let mut bench = Bench::new();
    let empty = bench.compile("fn surface(in: SurfaceInput, out: ptr<function, Surface>) {}");
    let empty = empty.with(&bench.gpu, &[], &[]).unwrap();
    for shading in [
        ShadingModel::Unlit,
        ShadingModel::Diffuse,
        ShadingModel::BlinnPhong,
        ShadingModel::Toon,
        ShadingModel::Realistic,
    ] {
        let mut plain = bench.material(shading, None);
        plain.lit.base.tint = [0.8, 0.4, 0.2, 1.0];
        plain.lit.metallic = 0.4;
        plain.lit.roughness = 0.3;
        plain.lit.emissive = [0.0, 0.1, 0.05];
        let shaded = SurfaceMaterial {
            shader: Some(empty.clone()),
            ..plain.clone()
        };
        let (plain, shaded) = (bench.one(plain), bench.one(shaded));
        assert!(plain == shaded, "{shading:?}");
        assert!(pixel(&plain, SIZE / 2, SIZE / 2)[0] > 20);
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn it_changes_the_surface_with_its_settings_pictures_and_the_time() {
    let mut bench = Bench::new();
    let shader = bench.compile(
        "struct Parameters { paint: vec3<f32>, start: f32 }
         const defaults = Parameters(vec3<f32>(0.0, 1.0, 0.0), 0.0);
         var<uniform> parameters: Parameters;
         var pattern: texture_2d<f32>;
         override inverted = false;
         fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
             var paint = parameters.paint * textureSample(pattern, repeating, in.uv).rgb;
             if inverted { paint = 1.0 - paint; }
             (*out).color = vec3<f32>(0.0);
             (*out).glow = select(vec3<f32>(0.0), paint, in.own_position.x > parameters.start + in.time);
         }",
    );
    let unlit = ShadingModel::Unlit;
    let (left, right) = ((24, 32), (40, 32));
    let usual = shader.with(&bench.gpu, &[], &[]).unwrap();
    let image = bench.one(bench.material(unlit, Some(usual.clone())));
    assert_eq!(pixel(&image, left.0, left.1), [0; 3]);
    assert_eq!(pixel(&image, right.0, right.1), [0, 255, 0]);
    // Time goes on, or the other way.
    bench.surfaces.set_time(-1.0);
    let image = bench.one(bench.material(unlit, Some(usual)));
    assert_eq!(pixel(&image, left.0, left.1), [0, 255, 0]);
    bench.surfaces.set_time(0.0);
    let (_texture, blue) = support::upload_color(&bench.gpu, [0, 0, 255, 255]).unwrap();
    let own = shader.with(
        &bench.gpu,
        &[("paint", &[1.0; 3]), ("start", &[-1.0])],
        &[("pattern", &blue)],
    );
    let image = bench.one(bench.material(unlit, Some(own.unwrap())));
    assert_eq!(pixel(&image, left.0, left.1), [0, 0, 255]);
    let other = shader
        .with(&bench.gpu, &[("inverted", &[1.0])], &[])
        .unwrap();
    let image = bench.one(bench.material(unlit, Some(other)));
    assert_eq!(pixel(&image, right.0, right.1), [255, 0, 255]);
}

/// It moves vertices and cuts holes, and both show in the shadow.
#[test]
#[ignore = "requires Vulkan"]
fn shadows_have_the_shape_that_the_shader_gives() {
    let mut bench = Bench::new();
    let shader = bench.compile(
        "const reach = 1.0;
         fn shape(in: ShapeInput, out: ptr<function, Shape>) { (*out).position.x += in.time; }
         fn surface(in: SurfaceInput, out: ptr<function, Surface>) {
             if in.own_position.y > 0.0 { (*out).opacity = 0.0; }
         }",
    );
    let shader = shader.with(&bench.gpu, &[], &[]).unwrap();
    assert_eq!(shader.shader().reach(), 1.0);
    let floor = bench.quad.clone();
    let thing = bench.quad.reaching(1.0);
    let mut with = bench.material(ShadingModel::Diffuse, Some(shader));
    with.lit.alpha_cutoff = 0.5;
    let ground = |bench: &Bench| SurfaceDraw3D {
        mesh: &floor,
        model: Mat4::from_translation(Vec3::new(0., 0., -3.)) * Mat4::from_scale(Vec3::splat(2.)),
        material: bench.material(ShadingModel::Diffuse, None),
    };
    // Only its shadow is seen: half a unit wide and high.
    let caster = SurfaceDraw3D {
        mesh: &thing,
        model: Mat4::from_scale(Vec3::splat(0.5)),
        material: with,
    };
    let mut seen = |time: f32| {
        bench.shadows.set_time(time);
        let ground = ground(&bench);
        let image = bench.draw(&[ground], &[caster.shadow_caster()]);
        // In its lower half, above it, and where it is a second later.
        [(28, 36), (28, 28), (44, 36)].map(|(x, y)| pixel(&image, x, y)[0])
    };
    let [below, above, beside] = seen(0.0);
    assert!(
        below + 60 < above && below + 60 < beside,
        "{below} {above} {beside}"
    );
    let [below, above, beside] = seen(1.0);
    assert!(
        beside + 60 < above && above.abs_diff(below) < 4,
        "{below} {above} {beside}"
    );
}

#[test]
#[ignore = "requires Vulkan"]
fn it_blends_and_is_drawn_at_once_with_others() {
    let mut bench = Bench::new();
    let shader = bench.compile(
        "fn surface(in: SurfaceInput, out: ptr<function, Surface>) { (*out).opacity = 0.5; }",
    );
    let shader = shader.with(&bench.gpu, &[], &[]).unwrap();
    let mut material = bench.material(ShadingModel::Unlit, Some(shader));
    let solid = bench.one(material.clone());
    assert_eq!(pixel(&solid, 32, 32), [255; 3]);
    material.lit.base.transparent = true;
    let half = bench.one(material.clone());
    assert!(pixel(&half, 32, 32)[0].abs_diff(128) <= 1);
    // Several with one shader are one draw.
    let config = SubmissionConfig {
        instancing: true,
        ..Default::default()
    };
    bench.surfaces = SurfaceRenderState3D::with_submission(&bench.gpu, 4, 2, config).unwrap();
    material.lit.base.transparent = false;
    let quad = bench.quad.clone();
    let draws: Vec<_> = (0..3)
        .map(|i| SurfaceDraw3D {
            mesh: &quad,
            model: Mat4::from_translation(Vec3::new(i as f32 - 1., 0., 0.)),
            material: material.clone(),
        })
        .collect();
    bench.draw(&draws, &[]);
    assert_eq!(bench.surfaces.work_stats().draws, 1);
}
