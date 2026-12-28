//! Light that bounces: where it gets, where it doesn't, and how fast.
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{Affine3A, Mat4, Quat, Vec3};
use quasar_render_3d::*;

mod support;
use support::upload_color;

const SIZE: u32 = 48;

struct Lab {
    gpu: Gpu,
    target: OffscreenTarget,
    surface: SurfaceRenderState3D,
    cube: Mesh,
    white: vulkanic_gal::TextureView,
    sky: IndirectLight,
}

impl Lab {
    fn new() -> Self {
        let gpu = Gpu::headless().unwrap();
        let cube = MeshData::cuboid([0.5; 3]);
        let around = SurroundingsRenderer::new(&gpu, 0).unwrap();
        let plain = SkyLight::Plain { ambient: [0.5; 3] };
        gpu.queue.submit([around.sky(&gpu, plain)]);
        Self {
            target: OffscreenTarget::new(&gpu, SIZE, SIZE).unwrap(),
            surface: SurfaceRenderState3D::new(&gpu, 8, 0).unwrap(),
            cube: Mesh::upload(&gpu, &cube.vertices, &cube.indices).unwrap(),
            white: upload_color(&gpu, [255; 4]).unwrap().1,
            sky: IndirectLight {
                surroundings: around.surroundings().clone(),
                sky: 1.0,
                reflections: 0.0,
                bounced: None,
                rooms: Vec::new(),
                screen: None,
                ambient_alpha: false,
            },
            gpu,
        }
    }

    /// Looks once more, and says whether there was anything to do.
    fn step(&self, light: &mut BouncedLightRenderer, grid: &BounceGrid, at: &Place) -> bool {
        let scene = BounceScene {
            things: &at.things,
            lighting: Lighting {
                lights: &at.lights,
                indirect: Some(&self.sky),
                ..Default::default()
            },
            around_changed: false,
            points: 1024,
        };
        let work = light.update(&self.gpu, grid, &scene).unwrap();
        let some = work.is_some();
        self.gpu.queue.submit(work);
        some
    }

    fn rest(&self, light: &mut BouncedLightRenderer, grid: &BounceGrid, at: &Place) {
        for _ in 0..1000 {
            if !self.step(light, grid, at) {
                return;
            }
        }
        panic!("it never rests");
    }

    /// The bounced light on a white box as large as `thing`, seen from `eye`
    /// along `way`: the average and the most.
    fn on(
        &mut self,
        light: &BouncedLightRenderer,
        thing: &BounceThing,
        [eye, way]: [Vec3; 2],
        half: [f32; 2],
    ) -> [f32; 2] {
        let indirect = IndirectLight {
            bounced: light.binding(1.0),
            ..self.sky.clone()
        };
        let mut white = LitMaterial::textured(&self.white);
        white.shading = ShadingModel::Realistic;
        white.metallic = 0.0;
        white.roughness = 1.0;
        let up = if way.y.abs() > 0.5 { Vec3::Z } else { Vec3::Y };
        let [w, h] = half;
        let seen = quasar_math::orthographic(-w, w, -h, h, 0.0, 20.0).unwrap()
            * quasar_math::look_to(eye, way, up).unwrap();
        let camera = LitCamera3D {
            view_projection: seen,
            position: eye.to_array(),
        };
        let lighting = Lighting {
            indirect: Some(&indirect),
            ..Default::default()
        };
        let draws = [SurfaceDraw3D {
            mesh: &self.cube,
            model: Mat4::from(thing.place),
            material: white.into(),
        }];
        let options = PassOptions {
            clear_color: Some([0.0, 0.0, 0.0, 1.0]),
            clear_depth: true,
        };
        let surface = &mut self.surface;
        let picture = self.target.render(&self.gpu, |gpu, target| {
            let pass = surface.prepare(gpu, target, camera, lighting, &draws, None, options)?;
            Ok(vec![pass.commands])
        });
        let light = picture.unwrap().rgba;
        let light: Vec<f32> = light.chunks(4).map(|c| f32::from(c[0]) / 255.0).collect();
        [
            light.iter().sum::<f32>() / light.len() as f32,
            light.iter().copied().fold(0.0, f32::max),
        ]
    }

    /// On the floor of [`room`].
    fn floor(&mut self, light: &BouncedLightRenderer) -> f32 {
        let down = [Vec3::new(0.0, 1.5, 0.0), Vec3::NEG_Y];
        self.on(light, &room(0.5).things[0], down, [2.9; 2])[0]
    }
}

#[derive(Clone, Default)]
struct Place {
    things: Vec<BounceThing>,
    lights: Vec<Light>,
}

impl Place {
    fn lit_by(&self, lights: Vec<Light>) -> Self {
        Self {
            things: self.things.clone(),
            lights,
        }
    }
}

fn slab(mesh: &BounceMesh, at: [f32; 3], size: [f32; 3], color: [f32; 3]) -> BounceThing {
    let place = Affine3A::from_scale_rotation_translation(size.into(), Quat::IDENTITY, at.into());
    BounceThing {
        mesh: mesh.clone(),
        place,
        color,
        glow: [0.0; 3],
        double_sided: false,
        shadows: true,
    }
}

fn cube() -> BounceMesh {
    BounceMesh::from_data(&MeshData::cuboid([0.5; 3]))
}

/// A closed room, 6 wide and deep and 3 high. The floor comes first.
fn room(gray: f32) -> Place {
    let cube = cube();
    let slab = |at, size| slab(&cube, at, size, [gray; 3]);
    Place {
        things: vec![
            slab([0.0, -0.25, 0.0], [7.0, 0.5, 7.0]),
            slab([0.0, 3.25, 0.0], [7.0, 0.5, 7.0]),
            slab([-3.25, 1.5, 0.0], [0.5, 4.0, 7.0]),
            slab([3.25, 1.5, 0.0], [0.5, 4.0, 7.0]),
            slab([0.0, 1.5, -3.25], [7.0, 4.0, 0.5]),
            slab([0.0, 1.5, 3.25], [7.0, 4.0, 0.5]),
        ],
        lights: Vec::new(),
    }
}

fn around(middle: Vec3, dims: [u32; 3]) -> BounceGrid {
    BounceGrid {
        middle,
        spacing: 1.0,
        dims,
        wider: 0,
    }
}

fn in_room() -> BounceGrid {
    around(Vec3::Y * 1.5, [9, 6, 9])
}

fn lamp(position: [f32; 3], intensity: f32) -> Light {
    Light::Point {
        position,
        color: [1.0; 3],
        intensity,
        range: 20.0,
        attenuation: Attenuation::InverseSquare,
    }
}

/// Two rooms with a wall between them that is a tenth or a twentieth of a step
/// thick, where the points are worst placed for it. One has a lamp, the other
/// stays dark until the wall is gone.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn light_stays_in_its_room() {
    let mut lab = Lab::new();
    let grid = around(Vec3::Y * 1.5, [9, 6, 9]);
    for (thick, most) in [(0.1, [0.002, 0.004]), (0.05, [0.005, 0.03])] {
        let mut rooms = room(0.6);
        let wall = slab(&cube(), [0.75, 1.5, 0.0], [thick, 3.2, 6.2], [0.6; 3]);
        rooms.things.push(wall);
        // The floor of each room, up to the wall.
        let floor = |lab: &mut Lab, light: &BouncedLightRenderer, [from, to]: [f32; 2]| {
            let eye = Vec3::new((from + to) * 0.5, 1.5, 0.0);
            let floor = &room(0.6).things[0];
            lab.on(light, floor, [eye, Vec3::NEG_Y], [(to - from) * 0.5, 2.9])
        };
        let lit = rooms.lit_by(vec![lamp([1.8, 2.0, 0.3], 1.0)]);
        let mut light = BouncedLightRenderer::new(&lab.gpu).unwrap();
        lab.rest(&mut light, &grid, &lit);
        let [bright, _] = floor(&mut lab, &light, [0.85, 2.95]);
        assert!(bright > 0.1, "{bright}");
        // So bright that little light would show.
        let glaring = rooms.lit_by(vec![lamp([1.8, 2.0, 0.3], 50.0)]);
        lab.rest(&mut light, &grid, &glaring);
        let dark = [-2.95, 0.7];
        let leaks = floor(&mut lab, &light, dark).map(|l| l / 50.0 / bright);
        println!("{thick}: {leaks:?}");
        assert!(
            leaks[0] < most[0] && leaks[1] < most[1],
            "{thick}: {leaks:?}"
        );

        let mut open = lit.clone();
        open.things.pop();
        lab.rest(&mut light, &grid, &open);
        let [through, _] = floor(&mut lab, &light, dark);
        assert!(through > bright * 0.2, "{through} of {bright}");
        // And dark again behind a wall.
        lab.rest(&mut light, &grid, &lit);
        let [shut, _] = floor(&mut lab, &light, dark);
        assert!(shut < 0.004, "{shut}");
    }
}

/// Many lamps are as bright as few that shine as much together, also more of
/// them than there are shadows for.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn many_lamps_count() {
    let mut lab = Lab::new();
    let place = |i: usize| {
        let at = |k: usize| ((i * k) % 5) as f32 - 2.0;
        [at(7), 1.0 + (i % 3) as f32 * 0.5, at(3)]
    };
    let mut bright = [15usize, 240].map(|count| {
        let lamps = (0..count).map(|i| lamp(place(i), 3.0 / count as f32));
        let lit = room(0.6).lit_by(lamps.collect());
        let mut light = BouncedLightRenderer::new(&lab.gpu).unwrap();
        lab.rest(&mut light, &in_room(), &lit);
        lab.floor(&light)
    });
    // One after the other: no more than one shadow each.
    let mut light = BouncedLightRenderer::new(&lab.gpu).unwrap();
    let alone: f32 = (0..15)
        .step_by(3)
        .map(|first| {
            let lamps = (first..first + 3).map(|i| lamp(place(i), 1.0));
            lab.rest(&mut light, &in_room(), &room(0.6).lit_by(lamps.collect()));
            lab.floor(&light)
        })
        .sum::<f32>()
        / 5.0;
    println!("{bright:?} {alone}");
    bright.sort_by(f32::total_cmp);
    assert!(alone > 0.2 && bright[0] > alone * 0.96 && bright[1] < alone * 1.04);
}

/// A small thing that glows lights a room as well as a larger one that gives
/// off as much, and evenly while it moves.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn small_things_glow() {
    let mut lab = Lab::new();
    let cube = cube();
    let glowing = |size: f32, x: f32| {
        let mut bulb = slab(&cube, [x, 1.8, 0.2], [size; 3], [0.0; 3]);
        bulb.glow = [0.6 / (size * size); 3];
        let mut place = room(0.6);
        place.things.push(bulb);
        place
    };
    let [small, large] = [0.1, 0.5].map(|size| {
        let mut light = BouncedLightRenderer::new(&lab.gpu).unwrap();
        lab.rest(&mut light, &in_room(), &glowing(size, 0.3));
        let still = lab.floor(&light);
        for i in 1..12 {
            lab.step(
                &mut light,
                &in_room(),
                &glowing(size, 0.3 + i as f32 * 0.002),
            );
            let now = lab.floor(&light);
            assert!((now / still - 1.0).abs() < 0.12, "{size}: {still} to {now}");
        }
        still
    });
    println!("{small} {large}");
    assert!(
        small > 0.05 && (small / large - 1.0).abs() < 0.1,
        "{small} {large}"
    );
}

/// Points in and around a building look first when a lamp is turned on in it,
/// and the light gets as bright whatever happened before.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_lamp_is_seen_soon() {
    let mut lab = Lab::new();
    let dark = room(0.6);
    let lit = dark.lit_by(vec![lamp([1.0, 2.0, 0.0], 1.0)]);
    let mut light = BouncedLightRenderer::new(&lab.gpu).unwrap();
    lab.rest(&mut light, &in_room(), &lit);
    let bright = lab.floor(&light);

    // Turned off, and on again while something moves.
    for i in 0..40 {
        let mut place = if i < 25 { dark.clone() } else { lit.clone() };
        let at = [i as f32 * 0.01, 1.0, 0.0];
        place.things.push(slab(&cube(), at, [0.1; 3], [0.6; 3]));
        lab.step(&mut light, &in_room(), &place);
    }
    lab.rest(&mut light, &in_room(), &lit);
    let again = lab.floor(&light);
    println!("{again} of {bright}");
    assert!((again / bright - 1.0).abs() < 0.05, "{again} of {bright}");

    // Among many points that see nothing of it. If all took turns, each would
    // have looked eight times.
    let wide = around(Vec3::Y * 1.5, [24, 10, 24]);
    let mut light = BouncedLightRenderer::new(&lab.gpu).unwrap();
    for _ in 0..30 {
        lab.step(&mut light, &wide, &dark);
    }
    for _ in 0..45 {
        lab.step(&mut light, &wide, &lit);
    }
    let soon = lab.floor(&light);
    println!("{soon} of {bright}");
    assert!(soon > bright * 0.85, "{soon} of {bright}");
}

/// Wider grids go on where the closest one ends, and the light on both sides
/// fits.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn light_bounces_far_away() {
    let mut lab = Lab::new();
    let cube = cube();
    let gray = [0.6; 3];
    // A long hall without a window, with lamps all along it.
    let long = |at, size| slab(&cube, at, size, gray);
    let hall = Place {
        things: vec![
            long([0.0, -0.5, 0.0], [31.0, 1.0, 14.0]),
            long([0.0, 8.5, 0.0], [31.0, 1.0, 14.0]),
            long([0.0, 4.0, -6.5], [31.0, 10.0, 1.0]),
            long([0.0, 4.0, 6.5], [31.0, 10.0, 1.0]),
            long([-15.5, 4.0, 0.0], [1.0, 10.0, 14.0]),
            long([15.5, 4.0, 0.0], [1.0, 10.0, 14.0]),
        ],
        lights: (-3..4)
            .map(|i| lamp([i as f32 * 4.0, 4.0, 0.0], 3.0))
            .collect(),
    };
    let dark = hall.lit_by(Vec::new());
    let mut along = |wider: u32, place: &Place| {
        let grid = BounceGrid {
            wider,
            ..around(Vec3::Y * 4.0, [11, 11, 11])
        };
        let mut light = BouncedLightRenderer::new(&lab.gpu).unwrap();
        lab.rest(&mut light, &grid, place);
        let along = [0.0, 6.0, 12.0].map(|x| {
            let from = [Vec3::new(x, 3.0, 0.0), Vec3::NEG_Y];
            lab.on(&light, &place.things[0], from, [1.9; 2])[0]
        });
        println!("{wider}: {along:?}");
        along
    };
    // Without them, the light of the sky is everywhere out there.
    assert!(along(0, &dark)[2] > 0.4);
    assert!(along(1, &dark).iter().all(|l| *l < 0.02));
    let lit = along(1, &hall);
    assert!(
        lit.iter().all(|l| (l / lit[0] - 1.0).abs() < 0.25),
        "{lit:?}"
    );
}
