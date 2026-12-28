//! Realistic materials, and light from the surroundings.
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::Mat4;
use quasar_math::Vec3;
use quasar_render_3d::*;

mod support;
use support::{upload_color, upload_pixels};

const SIZE: u32 = 96;

struct Studio {
    gpu: Gpu,
    target: OffscreenTarget,
    surface: SurfaceRenderState3D,
    ball: Mesh,
    white: vulkanic_gal::TextureView,
}

impl Studio {
    fn new() -> Self {
        let gpu = Gpu::headless().unwrap();
        let ball = MeshData::sphere(1.0, 48, 96);
        Self {
            target: OffscreenTarget::new(&gpu, SIZE, SIZE).unwrap(),
            surface: SurfaceRenderState3D::new(&gpu, 8, 0).unwrap(),
            ball: Mesh::upload(&gpu, &ball.vertices, &ball.indices).unwrap(),
            white: upload_color(&gpu, [255; 4]).unwrap().1,
            gpu,
        }
    }

    fn material(&self, metallic: f32, roughness: f32) -> SurfaceMaterial {
        let mut lit = LitMaterial::textured(&self.white);
        lit.shading = ShadingModel::Realistic;
        lit.metallic = metallic;
        lit.roughness = roughness;
        lit.into()
    }

    /// A ball seen from +Z, as light (not encoded for a screen).
    fn picture(&mut self, material: SurfaceMaterial, lighting: Lighting<'_>) -> Picture {
        let camera = LitCamera3D {
            view_projection: quasar_math::orthographic(-1.2, 1.2, -1.2, 1.2, 0.0, 10.0).unwrap()
                * Mat4::from_translation(Vec3::new(0., 0., -5.)),
            position: [0., 0., 500.],
        };
        let draws = [SurfaceDraw3D {
            mesh: &self.ball,
            model: Mat4::IDENTITY,
            material,
        }];
        let surface = &mut self.surface;
        let options = PassOptions {
            clear_color: Some([0., 0., 0., 1.]),
            clear_depth: true,
        };
        let picture = self.target.render(&self.gpu, |gpu, target| {
            let pass = surface.prepare(gpu, target, camera, lighting, &draws, None, options)?;
            Ok(vec![pass.commands])
        });
        Picture(picture.unwrap().rgba)
    }
}

struct Picture(Vec<u8>);

impl Picture {
    /// The color where the ball faces `to` (x right, y up), from 0 to 1.
    fn at(&self, x: f32, y: f32) -> [f32; 3] {
        let pixel = |v: f32| ((v / 1.2 * 0.5 + 0.5) * SIZE as f32) as usize;
        let i = (pixel(-y) * SIZE as usize + pixel(x)) * 4;
        [0, 1, 2].map(|c| f32::from(self.0[i + c]) / 255.)
    }
}

fn near(a: f32, b: f32, by: f32) -> bool {
    (a - b).abs() <= by
}

fn sun(direction: [f32; 3], intensity: f32) -> Light {
    Light::Directional {
        direction,
        color: [1.; 3],
        intensity,
    }
}

fn dark(lights: &[Light]) -> Lighting<'_> {
    Lighting {
        ambient: [0.; 3],
        lights,
        ..Default::default()
    }
}

fn lit_by(indirect: &IndirectLight) -> Lighting<'_> {
    Lighting {
        indirect: Some(indirect),
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn plastic_metal_and_roughness_look_different() {
    let mut studio = Studio::new();
    let lights = [sun([0., 0., -1.], 0.5)];
    // Rough and not metal: nearly the plain cosine.
    let chalk = studio.picture(studio.material(0., 1.), dark(&lights));
    for x in [0.0f32, 0.3, 0.6] {
        let lit = 0.5 * (1. - x * x).sqrt();
        let c = chalk.at(x, 0.)[1];
        assert!(near(c, lit, 0.04), "at {x}: {c} should be about {lit}");
    }
    // Smoother: a smaller and brighter highlight.
    let rough = studio.picture(studio.material(1., 0.6), dark(&lights));
    let smooth = studio.picture(studio.material(1., 0.25), dark(&lights));
    assert!(smooth.at(0.6, 0.)[1] < rough.at(0.6, 0.)[1] * 0.5);
    let lights = [sun([0., 0., -1.], 0.1)];
    let rough = studio.picture(studio.material(1., 0.6), dark(&lights));
    let smooth = studio.picture(studio.material(1., 0.25), dark(&lights));
    assert!(smooth.at(0., 0.)[1] > rough.at(0., 0.)[1] * 1.5);
    // Metal colors its highlight, plastic doesn't.
    let red = |mut m: SurfaceMaterial| {
        m.lit.base.tint = [1., 0.05, 0.05, 1.];
        m
    };
    let lights = [sun([0., 0., -1.], 0.1)];
    let metal = studio.picture(red(studio.material(1., 0.3)), dark(&lights));
    let plastic = studio.picture(red(studio.material(0., 0.12)), dark(&lights));
    let [r, g, _] = metal.at(0., 0.);
    assert!(r > 0.2 && g < r * 0.2, "{r} {g}");
    let [r, g, _] = plastic.at(0., 0.);
    assert!(g > 0.3, "a white highlight on red plastic: {r} {g}");
    let [r, g, _] = plastic.at(0.5, 0.);
    assert!(r > 0.05 && g < r * 0.3, "red beside it: {r} {g}");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_finish_map_sets_every_pixel() {
    let mut studio = Studio::new();
    // One side in front: closed, smooth, metal. The rest: open, rough, plain.
    let pixels: Vec<u8> = (0..8)
        .flat_map(|x| match x {
            4 | 5 => [0, 80, 255, 255],
            _ => [255, 255, 0, 255],
        })
        .collect();
    let (_texture, view) = upload_pixels(&studio.gpu, 8, 1, pixels).unwrap();
    let mut material = studio.material(1., 1.);
    material.finish_map = Some(FinishMap {
        texture_view: view,
        occlusion: 1.,
    });
    let only_ambient = Lighting {
        ambient: [0.5; 3],
        ..Default::default()
    };
    let p = studio.picture(material.clone(), only_ambient);
    let row: Vec<f32> = (-9..=9).map(|x| p.at(x as f32 / 10., 0.)[1]).collect();
    let (least, most) = row
        .iter()
        .fold((1f32, 0f32), |(a, b), v| (a.min(*v), b.max(*v)));
    assert!(least < 0.02, "nothing reaches a closed place: {row:?}");
    assert!(near(most, 0.5, 0.02), "all of it an open one: {row:?}");
    material.finish_map.as_mut().unwrap().occlusion = 0.;
    let p = studio.picture(material, only_ambient);
    let row: Vec<f32> = (-9..=9).map(|x| p.at(x as f32 / 10., 0.)[1]).collect();
    assert!(row.iter().all(|c| *c > 0.4), "{row:?}");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_uniform_surrounding_hides_a_white_ball() {
    let mut studio = Studio::new();
    let around = SurroundingsRenderer::new(&studio.gpu, 0).unwrap();
    // The same light from everywhere: a sky with one color.
    let scene = SkyScene {
        top: [0.5; 3],
        horizon: [0.5; 3],
        haze: [0.5; 3],
        ..Default::default()
    };
    let light = SkyLight::Sky {
        scene: &scene,
        picture: None,
        ambient: [0.; 3],
        ground: 1.,
    };
    studio.gpu.queue.submit([around.sky(&studio.gpu, light)]);
    let indirect = IndirectLight {
        surroundings: around.surroundings().clone(),
        sky: 1.,
        reflections: 1.,
        bounced: None,
        rooms: Vec::new(),
        screen: None,
        ambient_alpha: false,
    };
    let lighting = Lighting {
        indirect: Some(&indirect),
        ..Default::default()
    };
    for (metallic, roughness) in [(0., 1.), (0., 0.2), (1., 0.), (1., 0.5), (1., 1.)] {
        let p = studio.picture(studio.material(metallic, roughness), lighting);
        for (x, y) in [(0., 0.), (0.5, 0.5), (-0.8, 0.), (0., 0.9), (0., -0.9)] {
            let c = p.at(x, y)[1];
            assert!(
                near(c, 0.5, 0.03),
                "metal {metallic} rough {roughness} at {x} {y}: {c}"
            );
        }
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn smooth_metal_mirrors_the_sky_and_rough_metal_blurs_it() {
    let mut studio = Studio::new();
    let around = SurroundingsRenderer::new(&studio.gpu, 0).unwrap();
    // A picture that goes around: red where +X is, blue where -X is, black
    // elsewhere, and green straight up.
    let (w, h) = (64u32, 32u32);
    let mut pixels = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let angle = ((x as f32 + 0.5) / w as f32 - 0.5) * std::f32::consts::TAU;
            let down = (y as f32 + 0.5) / h as f32;
            pixels.extend(if down < 0.2 {
                [0, 255, 0, 255]
            } else if angle.cos() > 0.7 {
                [255, 0, 0, 255]
            } else if angle.cos() < -0.7 {
                [0, 0, 255, 255]
            } else {
                [0, 0, 0, 255]
            });
        }
    }
    let (_texture, picture) = upload_pixels(&studio.gpu, w, h, pixels).unwrap();
    let scene = SkyScene {
        picture_light: 1.,
        ..Default::default()
    };
    let light = SkyLight::Sky {
        scene: &scene,
        picture: Some(&picture),
        ambient: [0.; 3],
        ground: 1.,
    };
    studio.gpu.queue.submit([around.sky(&studio.gpu, light)]);
    let mut indirect = IndirectLight {
        surroundings: around.surroundings().clone(),
        sky: 1.,
        reflections: 1.,
        bounced: None,
        rooms: Vec::new(),
        screen: None,
        ambient_alpha: false,
    };
    // Where the ball is tilted by 45 degrees, it mirrors what is beside it.
    let tilted = std::f32::consts::FRAC_1_SQRT_2;
    let mirror = studio.picture(studio.material(1., 0.), lit_by(&indirect));
    let [r, g, b] = mirror.at(tilted, 0.);
    assert!(r > 0.9 && g < 0.1 && b < 0.1, "right: {r} {g} {b}");
    let [r, g, b] = mirror.at(-tilted, 0.);
    assert!(b > 0.9 && g < 0.1 && r < 0.1, "left: {r} {g} {b}");
    let [r, g, b] = mirror.at(0., tilted);
    assert!(g > 0.9 && r < 0.1 && b < 0.1, "above: {r} {g} {b}");
    let rough = studio.picture(studio.material(1., 0.8), lit_by(&indirect));
    let [r, _, b] = rough.at(tilted, 0.);
    assert!(r > 0.2 && r < 0.9 && r > b * 2., "blurred: {r} {b}");
    // Matte things get light from the side they face.
    let matte = studio.picture(studio.material(0., 1.), lit_by(&indirect));
    let (right, left) = (matte.at(0.8, 0.), matte.at(-0.8, 0.));
    assert!(right[0] > right[2] * 1.5 && left[2] > left[0] * 1.5);

    // A room around it with the picture of a cube: +X white, the rest dark.
    let around = SurroundingsRenderer::new(&studio.gpu, 1).unwrap();
    let d = &studio.gpu.device;
    let cube = d.create_texture(&vulkanic_gal::TextureDescriptor {
        label: Some("room"),
        size: vulkanic_gal::Extent3d {
            width: 8,
            height: 8,
            depth_or_array_layers: 6,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: vulkanic_gal::TextureDimension::D2,
        format: vulkanic_gal::TextureFormat::Rgba8Unorm,
        usage: vulkanic_gal::TextureUsages::TEXTURE_BINDING | vulkanic_gal::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let faces = ROOM_FACES.map(|(way, _)| {
        let color = match way {
            Vec3::X => [255, 255, 255, 255u8],
            Vec3::Y => [0, 255, 0, 255],
            Vec3::Z => [255, 0, 0, 255],
            _ => [0, 0, 0, 255],
        };
        color.repeat(64)
    });
    studio.gpu.queue.write_texture(
        cube.as_image_copy(),
        &faces.concat(),
        vulkanic_gal::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(32),
            rows_per_image: Some(8),
        },
        cube.size(),
    );
    let cube = cube.create_view(&vulkanic_gal::TextureViewDescriptor {
        dimension: Some(vulkanic_gal::TextureViewDimension::Cube),
        ..Default::default()
    });
    let gpu = &studio.gpu;
    gpu.queue
        .submit([around.sky(gpu, light), around.room(gpu, 0, &cube).unwrap()]);
    indirect.surroundings = around.surroundings().clone();
    indirect.rooms = vec![Room {
        place: quasar_math::Affine3A::from_scale(Vec3::splat(8.)),
        seen_from: Vec3::ZERO,
        blend: 0.5,
        strength: 1.,
        picture: 0,
    }];
    let room = studio.picture(studio.material(1., 0.), lit_by(&indirect));
    let c = room.at(tilted, 0.);
    assert!(c.iter().all(|c| *c > 0.9), "{c:?}");
    let [r, g, b] = room.at(0., tilted);
    assert!(g > 0.9 && r < 0.1 && b < 0.1, "above: {r} {g} {b}");
    let [r, g, b] = room.at(0., 0.);
    assert!(
        r > 0.9 && g < 0.1 && b < 0.1,
        "behind the camera: {r} {g} {b}"
    );
    // Outside of it, the sky again.
    indirect.rooms[0].place.translation.x = 50.;
    let out = studio.picture(studio.material(1., 0.), lit_by(&indirect));
    let [r, g, _] = out.at(tilted, 0.);
    assert!(r > 0.9 && g < 0.1);
}

/// Finds the bounced light of a scene until it rests.
fn bounce(
    studio: &Studio,
    renderer: &mut BouncedLightRenderer,
    grid: &BounceGrid,
    things: &[BounceThing],
    lighting: Lighting<'_>,
) -> usize {
    for frame in 0..1000 {
        let scene = BounceScene {
            things,
            lighting,
            around_changed: false,
            points: 512,
        };
        match renderer.update(&studio.gpu, grid, &scene).unwrap() {
            Some(work) => _ = studio.gpu.queue.submit([work]),
            None => return frame,
        }
    }
    panic!("it never rests");
}

/// A wall with a color gives it to what is beside it, a closed room is dark
/// until a lamp is turned on in it, and a lamp also lights what it doesn't
/// shine on.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn light_bounces() {
    let mut studio = Studio::new();
    let around = SurroundingsRenderer::new(&studio.gpu, 0).unwrap();
    let ambient = [0.5; 3];
    let work = around.sky(&studio.gpu, SkyLight::Plain { ambient });
    studio.gpu.queue.submit([work]);
    let sky = IndirectLight {
        surroundings: around.surroundings().clone(),
        sky: 1.0,
        reflections: 1.0,
        bounced: None,
        rooms: Vec::new(),
        screen: None,
        ambient_alpha: false,
    };
    let grid = BounceGrid {
        middle: Vec3::ZERO,
        spacing: 1.0,
        dims: [8, 8, 8],
        wider: 0,
    };
    let cube = BounceMesh::from_data(&MeshData::cuboid([0.5; 3]));
    let wall = |at: Vec3, size: Vec3, color: [f32; 3]| BounceThing {
        mesh: cube.clone(),
        place: quasar_math::Affine3A::from_scale_rotation_translation(
            size,
            quasar_math::Quat::IDENTITY,
            at,
        ),
        color,
        glow: [0.0; 3],
        double_sided: false,
        shadows: true,
    };
    let ball = |studio: &mut Studio, light: &BouncedLightRenderer, lights: &[Light]| {
        let indirect = IndirectLight {
            bounced: light.binding(1.0),
            ..sky.clone()
        };
        let lighting = Lighting {
            lights,
            ..lit_by(&indirect)
        };
        studio.picture(studio.material(0.0, 1.0), lighting)
    };

    // Nothing there: just the sky.
    let mut light = BouncedLightRenderer::new(&studio.gpu).unwrap();
    bounce(&studio, &mut light, &grid, &[], lit_by(&sky));
    assert!(light.is_resting());
    let open = ball(&mut studio, &light, &[]);
    let plain = studio.picture(studio.material(0.0, 1.0), lit_by(&sky));
    for (x, y) in [(0.0, 0.0), (0.0, 0.8), (0.7, -0.5)] {
        let (a, b) = (open.at(x, y), plain.at(x, y));
        assert!(near(a[1], b[1], 0.05), "open at {x} {y}: {a:?} {b:?}");
    }

    // The sun from the left on a red wall to the right.
    let red = [0.8, 0.05, 0.05];
    let things = [wall(Vec3::new(2.6, 0., 0.), Vec3::new(1., 9., 9.), red)];
    let lights = [sun([1., 0., 0.], 1.0)];
    let lit = Lighting {
        lights: &lights,
        ..lit_by(&sky)
    };
    bounce(&studio, &mut light, &grid, &things, lit);
    let beside = ball(&mut studio, &light, &[]);
    let [r, g, _] = beside.at(0.85, 0.0);
    assert!(r > 0.5 && g < r * 0.5, "towards the wall: {r} {g}");
    let [r, g, _] = beside.at(-0.85, 0.0);
    assert!(near(r, g, 0.08) && near(r, 0.45, 0.12), "away: {r} {g}");

    // A closed room.
    let gray = [0.6; 3];
    let side = |at: Vec3| wall(at * 3.5, Vec3::ONE * 8. - at.abs() * 7., gray);
    let room = [
        Vec3::X,
        Vec3::NEG_X,
        Vec3::Y,
        Vec3::NEG_Y,
        Vec3::Z,
        Vec3::NEG_Z,
    ]
    .map(side);
    bounce(&studio, &mut light, &grid, &room, lit);
    let dark = ball(&mut studio, &light, &[]);
    for (x, y) in [(0.0, 0.0), (0.8, 0.0), (0.0, -0.8)] {
        let c = dark.at(x, y);
        assert!(c[1] < 0.02, "no light gets in: {c:?} at {x} {y}");
    }
    let lamp = [Light::Point {
        position: [0., 2., 0.],
        color: [1.; 3],
        intensity: 1.0,
        range: 10.,
        attenuation: Attenuation::InverseSquare,
    }];
    let lit = Lighting {
        lights: &lamp,
        ..lit_by(&sky)
    };
    bounce(&studio, &mut light, &grid, &room, lit);
    let bright = ball(&mut studio, &light, &[]);
    // All light that a room of one gray keeps: 0.6 / (1 - 0.6) of what
    // arrives, spread over its walls.
    let below = bright.at(0.0, -0.8)[1];
    assert!(
        (0.05..0.6).contains(&below),
        "light from the floor: {below}"
    );
    // Nothing changes, so there is nothing to do.
    assert_eq!(bounce(&studio, &mut light, &grid, &room, lit), 0);
}
