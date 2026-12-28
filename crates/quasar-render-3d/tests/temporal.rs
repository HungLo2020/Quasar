//! Temporal anti-aliasing and rescaling: how close sequences of pictures come
//! to one drawn with 64 samples for each pixel.
mod support;

use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::*;
use support::upload_color;

const SIZE: u32 = 96;

struct Thing<'a> {
    mesh: &'a Mesh,
    model: Mat4,
    color: [f32; 4],
}

struct Bench {
    gpu: Gpu,
    lit: SurfaceRenderState3D,
    white: vulkanic_gal::TextureView,
    temporal: Temporal,
    rescaler: Rescaler,
}

fn eye(position: Vec3) -> Mat4 {
    quasar_math::perspective(1.0, 1.0, 0.1, 100.0).unwrap()
        * quasar_math::look_at(position, position - Vec3::Z, Vec3::Y).unwrap()
}

fn quad(gpu: &Gpu, x: f32, y: f32) -> Mesh {
    let vertices = [[-x, -y], [x, -y], [x, y], [-x, y]].map(|[x, y]| Vertex {
        position: [x, y, 0.0],
        normal: [0.0, 0.0, 1.0],
        uv: [0.0; 2],
    });
    Mesh::upload(gpu, &vertices, &[0, 1, 2, 0, 2, 3]).unwrap()
}

impl Bench {
    fn new() -> Self {
        let gpu = Gpu::headless().unwrap();
        Self {
            lit: SurfaceRenderState3D::new(&gpu, 4, 0).unwrap(),
            white: upload_color(&gpu, [255; 4]).unwrap().1,
            temporal: Temporal::new(&gpu).unwrap(),
            rescaler: Rescaler::new(&gpu).unwrap(),
            gpu,
        }
    }

    fn scene(&mut self, view: Mat4, things: &[Thing<'_>], size: u32) -> SceneTarget {
        let scene = SceneTarget::new(&self.gpu, size, size).unwrap();
        let draws: Vec<_> = things
            .iter()
            .map(|t| {
                let mut material = LitMaterial::textured(&self.white);
                material.shading = ShadingModel::Unlit;
                material.base.tint = t.color;
                SurfaceDraw3D {
                    mesh: t.mesh,
                    model: t.model,
                    material: material.into(),
                }
            })
            .collect();
        let camera = LitCamera3D {
            view_projection: view,
            position: [0.0; 3],
        };
        let options = PassOptions {
            clear_color: Some([0.0, 0.0, 0.0, 1.0]),
            clear_depth: true,
        };
        let light = Lighting::default();
        let work = self.lit.prepare(
            &self.gpu,
            scene.target(),
            camera,
            light,
            &draws,
            None,
            options,
        );
        self.gpu.queue.submit([work.unwrap().commands]);
        scene
    }

    fn shown(
        &mut self,
        work: impl FnOnce(&mut Self, &quasar_frame::RenderTarget) -> vulkanic_gal::CommandBuffer,
    ) -> Picture {
        let output = OffscreenTarget::new(&self.gpu, SIZE, SIZE).unwrap();
        let gpu = self.gpu.clone();
        let frame = output.render(&gpu, |_, target| Ok(vec![work(self, target)]));
        Picture(frame.unwrap().rgba)
    }

    /// The next frame of a sequence, drawn at `size`.
    fn frame(
        &mut self,
        view: Mat4,
        things: &[Thing<'_>],
        moved: &[Moved<'_>],
        size: u32,
    ) -> Picture {
        let off = self.temporal.view(view, (size, size), (SIZE, SIZE));
        let scene = self.scene(off, things, size);
        self.shown(|bench, output| {
            let frame = TemporalFrame {
                scene: scene.target(),
                view_projection: view,
                moved,
                light: false,
                output,
            };
            bench.temporal.prepare(&bench.gpu, &frame).unwrap()
        })
    }

    fn rescaled(&mut self, view: Mat4, things: &[Thing<'_>], size: u32) -> Picture {
        let scene = self.scene(view, things, size);
        self.shown(|bench, output| {
            let work = (bench.rescaler).prepare(&bench.gpu, scene.target(), output, 0.0, false);
            work.unwrap()
        })
    }
}

#[derive(Clone)]
struct Picture(Vec<u8>);

impl Picture {
    /// The mean difference to `other`, from 0 to 255.
    fn off(&self, other: &Self) -> f64 {
        let all = self.0.iter().zip(&other.0);
        let sum: f64 = all.map(|(a, b)| f64::from(a.abs_diff(*b))).sum();
        sum / (self.0.len() / 4 * 3) as f64
    }

    fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * SIZE + x) * 4) as usize;
        self.0[i..i + 3].try_into().unwrap()
    }
}

/// Slanted wires thinner than a pixel.
fn wires(mesh: &Mesh, turn: f32) -> Vec<Thing<'_>> {
    (0..9)
        .map(|i| Thing {
            mesh,
            model: Mat4::from_rotation_z(turn)
                * Mat4::from_translation(Vec3::new(i as f32 * 0.5 - 2.0, 0.0, 0.0)),
            color: [1.0, 0.8, 0.5, 1.0],
        })
        .collect()
}

#[test]
#[ignore = "requires Vulkan"]
fn wires_thinner_than_a_pixel_come_out_whole() {
    let mut bench = Bench::new();
    let wire = quad(&bench.gpu, 0.012, 3.0);
    let things = wires(&wire, 0.2);
    let view = eye(Vec3::new(0.0, 0.0, 5.0));
    let truth = bench.rescaled(view, &things, SIZE * 8);
    let plain = bench.rescaled(view, &things, SIZE);
    let mut last = bench.frame(view, &things, &[], SIZE);
    // The first frame has nothing to add to.
    assert!(last.off(&truth) > 0.6 * plain.off(&truth));
    for _ in 0..16 {
        last = bench.frame(view, &things, &[], SIZE);
    }
    let (with, without) = (last.off(&truth), plain.off(&truth));
    assert!(with < 0.35 * without, "{with} against {without}");
    // And it stays calm.
    let next = bench.frame(view, &things, &[], SIZE);
    assert!(next.off(&last) < 0.8, "{}", next.off(&last));
}

#[test]
#[ignore = "requires Vulkan"]
fn half_the_size_still_shows_all_of_it() {
    let mut bench = Bench::new();
    let bar = quad(&bench.gpu, 0.04, 3.0);
    let things = wires(&bar, 0.2);
    let view = eye(Vec3::new(0.0, 0.0, 5.0));
    let truth = bench.rescaled(view, &things, SIZE * 8);
    for size in [SIZE / 2, SIZE * 2 / 3] {
        let enlarged = bench.rescaled(view, &things, size);
        bench.temporal.forget();
        let settle = Temporal::frames_to_settle((size, size), (SIZE, SIZE));
        let mut last = bench.frame(view, &things, &[], size);
        for _ in 0..settle {
            last = bench.frame(view, &things, &[], size);
        }
        let (added, enlarged) = (last.off(&truth), enlarged.off(&truth));
        assert!(added < 0.6 * enlarged, "{size}: {added} against {enlarged}");
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn what_moves_leaves_nothing_behind_and_stays_sharp() {
    let mut bench = Bench::new();
    let gpu = bench.gpu.clone();
    let (wall, card, wire) = (
        quad(&gpu, 9.0, 9.0),
        quad(&gpu, 0.6, 0.6),
        quad(&gpu, 0.012, 3.0),
    );
    let view = eye(Vec3::new(0.0, 0.0, 5.0));
    let scene = |x: f32| {
        let mut all = vec![
            Thing {
                mesh: &wall,
                model: Mat4::from_translation(Vec3::new(0.0, 0.0, -2.0)),
                color: [0.1, 0.2, 0.5, 1.0],
            },
            Thing {
                mesh: &card,
                model: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
                color: [0.6, 0.1, 0.1, 1.0],
            },
        ];
        // Thin lines on the card, which only add up if they are followed.
        for i in 0..5 {
            let at = Vec3::new(x + i as f32 * 0.2 - 0.4, 0.0, 0.01);
            all.push(Thing {
                mesh: &wire,
                model: Mat4::from_translation(at)
                    * Mat4::from_rotation_z(0.15)
                    * Mat4::from_scale(Vec3::new(1.0, 0.18, 1.0)),
                color: [1.0, 1.0, 1.0, 1.0],
            });
        }
        all
    };
    // Not a whole number of pixels each time.
    let at = |i: i32| i as f32 * 0.0237 - 1.0;
    let mut run = |told: Option<bool>| {
        bench.temporal.forget();
        let mut last = None;
        for i in 0..40 {
            let (now, before) = (scene(at(i)), scene(at(i - 1)));
            let boxed = |i: usize| Moved {
                shape: MovedShape::Box {
                    min: [-0.61, -0.61, -0.01],
                    max: [0.61, 0.61, 0.02],
                },
                model: now[i].model,
                before: before[i].model,
            };
            let moved: Vec<_> = match told {
                None => vec![],
                Some(true) => vec![boxed(1)],
                Some(false) => (1..now.len())
                    .map(|i| Moved {
                        shape: MovedShape::Mesh {
                            mesh: now[i].mesh,
                            posed: None,
                        },
                        model: now[i].model,
                        before: before[i].model,
                    })
                    .collect(),
            };
            last = Some(bench.frame(view, &now, &moved, SIZE));
        }
        let truth = bench.rescaled(view, &scene(at(39)), SIZE * 8);
        let last = last.unwrap();
        // Behind it the wall is as it was.
        let away = truth.at(10, 48);
        for x in 5..34 {
            let is = last.at(x, 48);
            assert!(
                is.iter().zip(away).all(|(a, b)| a.abs_diff(b) <= 3),
                "{x}: {is:?} {away:?}"
            );
        }
        last.off(&truth)
    };
    let (untold, meshes, boxes) = (run(None), run(Some(false)), run(Some(true)));
    let plain = {
        let truth = bench.rescaled(view, &scene(at(39)), SIZE * 8);
        bench.rescaled(view, &scene(at(39)), SIZE).off(&truth)
    };
    assert!(meshes < 1.1 * plain, "{meshes} against {plain}");
    assert!(boxes < 1.1 * plain, "{boxes} against {plain}");
    assert!(meshes < 0.8 * untold, "{meshes} against {untold}");
}

/// Grass that comes out from behind something close.
#[test]
#[ignore = "requires Vulkan"]
fn thin_things_dont_keep_the_color_of_what_hid_them() {
    let mut bench = Bench::new();
    let (wire, panel) = (quad(&bench.gpu, 0.02, 3.0), quad(&bench.gpu, 0.5, 0.5));
    let mut things = wires(&wire, 0.2);
    things.extend(wires(&wire, -0.3));
    things.extend(wires(&wire, 0.5));
    for thing in &mut things {
        thing.color = [0.0, 0.8, 0.1, 1.0];
    }
    things.push(Thing {
        mesh: &panel,
        model: Mat4::from_translation(Vec3::new(-0.3, 0.0, 3.0)),
        color: [1.0; 4],
    });
    let mut last = None;
    for i in 0..24 {
        let view = eye(Vec3::new(i as f32 * 0.02, 0.0, 5.0));
        let picture = bench.frame(view, &things, &[], SIZE);
        last = Some((view, picture));
    }
    let (view, picture) = last.unwrap();
    // Only the panel has red.
    let mut left = Vec::new();
    let truth = bench.rescaled(view, &things, SIZE * 8);
    for y in 2..SIZE - 2 {
        for x in 2..SIZE - 2 {
            let near = (0..25).any(|i| truth.at(x + i % 5 - 2, y + i / 5 - 2)[0] > 8);
            let red = picture.at(x, y)[0];
            if !near {
                left.push(red);
            }
        }
    }
    let most = left.iter().max().unwrap();
    let sum: u32 = left.iter().map(|r| u32::from(*r)).sum();
    assert!(*most < 48 && sum < 3300, "{most}, all {sum}");
}

#[test]
#[ignore = "requires Vulkan"]
fn the_camera_can_move_and_jump() {
    let mut bench = Bench::new();
    let gpu = bench.gpu.clone();
    let (wall, wire) = (quad(&gpu, 9.0, 9.0), quad(&gpu, 0.012, 3.0));
    let mut things = wires(&wire, 0.2);
    things.push(Thing {
        mesh: &wall,
        model: Mat4::from_translation(Vec3::new(0.0, 0.0, -2.0)),
        color: [0.1, 0.2, 0.5, 1.0],
    });
    // How much what is wrong with the picture changes from frame to frame,
    // which is what one sees as shimmering.
    let (mut before, mut shimmer) = ([const { Vec::new() }; 2], [0.0; 2]);
    let mut wrong = [0.0; 2];
    for i in 0..30 {
        let view = eye(Vec3::new(i as f32 * 0.017, i as f32 * 0.009, 5.0));
        let added = bench.frame(view, &things, &[], SIZE);
        if i < 15 {
            continue;
        }
        let truth = bench.rescaled(view, &things, SIZE * 8);
        let plain = bench.rescaled(view, &things, SIZE);
        for (k, picture) in [added, plain].into_iter().enumerate() {
            wrong[k] += picture.off(&truth);
            let now = picture.0.iter().zip(&truth.0);
            let now: Vec<f64> = now.map(|(a, b)| f64::from(*a) - f64::from(*b)).collect();
            let change = now
                .iter()
                .zip(&before[k])
                .map(|(a, b): (_, &f64)| (a - b).abs());
            shimmer[k] += change.sum::<f64>();
            before[k] = now;
        }
    }
    assert!(wrong[0] < 0.95 * wrong[1], "{wrong:?}");
    assert!(shimmer[0] < 0.4 * shimmer[1], "{shimmer:?}");

    // Elsewhere, nothing of the old picture is left.
    let there = eye(Vec3::new(0.0, 0.0, 40.0));
    let jumped = bench.frame(there, &things, &[], SIZE);
    let truth = bench.rescaled(there, &things, SIZE * 8);
    let plain = bench.rescaled(there, &things, SIZE).off(&truth);
    assert!(
        jumped.off(&truth) < 1.5 * plain + 0.5,
        "{}",
        jumped.off(&truth)
    );
    let empty = eye(Vec3::new(500.0, 0.0, 5.0));
    let nothing = bench.frame(empty, &things, &[], SIZE);
    assert!(
        nothing
            .0
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| *p == [0, 0, 0, 255])
    );
}

#[test]
#[ignore = "requires Vulkan"]
fn odd_frames_are_refused_or_drawn() {
    let mut bench = Bench::new();
    let wire = quad(&bench.gpu, 0.5, 0.5);
    let things = wires(&wire, 0.0);
    let view = eye(Vec3::new(0.0, 0.0, 5.0));
    let mut scene = bench.scene(view, &things, SIZE).target().clone();
    let output = SceneTarget::new(&bench.gpu, SIZE, SIZE).unwrap();
    let frame = |scene| TemporalFrame {
        scene,
        view_projection: Mat4::NAN,
        moved: &[],
        light: true,
        output: output.target(),
    };
    let whole = scene.clone();
    assert!(bench.temporal.prepare(&bench.gpu, &frame(&whole)).is_err());
    scene.depth = None;
    let mut frame = frame(&scene);
    frame.view_projection = view;
    assert!(bench.temporal.prepare(&bench.gpu, &frame).is_err());
    // A view without perspective, and another size each time.
    let flat = quasar_math::orthographic(-3.0, 3.0, -3.0, 3.0, 0.0, 10.0).unwrap()
        * Mat4::from_translation(Vec3::new(0.0, 0.0, -5.0));
    for size in [SIZE, SIZE / 3, SIZE * 2] {
        let mut last = bench.frame(flat, &things, &[], size);
        for _ in 0..80 {
            last = bench.frame(flat, &things, &[], size);
        }
        let truth = bench.rescaled(flat, &things, SIZE * 8);
        assert!(last.off(&truth) < 2.0, "{size}: {}", last.off(&truth));
    }
}
