//! Meshes that stay on the graphics card (`--include-ignored` on a Vulkan
//! device).
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::*;

mod support;

const SIZE: (u32, u32) = (320, 200);
const LIGHTS: [Light; 1] = [Light::Directional {
    direction: [-0.4, -1.0, -0.3],
    color: [1.0, 0.95, 0.9],
    intensity: 2.0,
}];

struct Setup {
    gpu: Gpu,
    target: OffscreenTarget,
    /// A cube, a ball and a simpler ball.
    meshes: [Mesh; 3],
    materials: Vec<SurfaceMaterial>,
}

impl Setup {
    fn new() -> Self {
        let gpu = Gpu::headless().unwrap();
        let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
        let ball = MeshData::sphere(0.6, 24, 32);
        // Every second triangle, which one can see.
        let holes: Vec<u32> = ball
            .indices
            .chunks(3)
            .step_by(2)
            .flatten()
            .copied()
            .collect();
        let ball = ball.upload(&gpu).unwrap();
        let simpler = ball.with_indices(&gpu, &holes).unwrap();
        let cube = MeshData::cuboid([0.5; 3]).upload(&gpu).unwrap();
        let materials = [[255, 80, 60, 255], [60, 200, 90, 255], [90, 120, 255, 255]];
        let materials = materials.map(|color| {
            let (_, view) = support::upload_color(&gpu, color).unwrap();
            let mut lit = LitMaterial::textured(&view);
            lit.shading = ShadingModel::Realistic;
            SurfaceMaterial::from(lit)
        });
        Self {
            gpu,
            target,
            meshes: [cube, ball, simpler],
            materials: materials.to_vec(),
        }
    }

    /// 400 things on a field; the far ones are not in the picture.
    fn things(&self) -> Vec<SceneMesh> {
        let mut out = Vec::new();
        for i in 0..400 {
            let (x, z) = ((i % 20) as f32 * 2.0 - 19.0, (i / 20) as f32 * -2.5);
            let is_ball = i % 3 == 0;
            let mut size = Vec3::splat(0.7 + (i % 5) as f32 * 0.1);
            if i % 7 == 0 {
                size.x = -size.x;
            }
            let mut material = self.materials[i % 3].clone();
            material.lit.roughness = (i % 10) as f32 / 10.0;
            out.push(SceneMesh {
                mesh: self.meshes[usize::from(is_ball)].clone(),
                levels: match is_ball {
                    true => vec![(self.meshes[2].clone(), 0.04)],
                    false => Vec::new(),
                },
                model: Mat4::from_translation(Vec3::new(x, 0.0, z))
                    * Mat4::from_rotation_y(i as f32)
                    * Mat4::from_scale(size),
                material,
                casts_shadows: true,
                closed: true,
            });
        }
        out
    }

    fn camera(&self, eye: Vec3, at: Vec3) -> LitCamera3D {
        let to_clip = quasar_math::perspective(1.0, 1.6, 0.1, 60.0).unwrap();
        LitCamera3D {
            position: eye.into(),
            view_projection: to_clip * quasar_math::look_at(eye, at, Vec3::Y).unwrap(),
        }
    }

    fn above(&self) -> LitCamera3D {
        self.camera(Vec3::new(0.0, 7.0, 9.0), Vec3::new(0.0, 0.0, -10.0))
    }

    fn surface(&self) -> SurfaceRenderState3D {
        let submission = SubmissionConfig::default();
        SurfaceRenderState3D::with_submission(&self.gpu, 4, 2, submission).unwrap()
    }

    /// What `prepare` draws of the same things.
    fn expected(
        &self,
        things: &[SceneMesh],
        camera: LitCamera3D,
        simpler: impl Fn(&SceneMesh) -> bool,
    ) -> Vec<u8> {
        let mut renderer = self.surface();
        let draws: Vec<_> = (things.iter())
            .map(|t| SurfaceDraw3D {
                mesh: if simpler(t) { &t.levels[0].0 } else { &t.mesh },
                model: t.model,
                material: t.material.clone(),
            })
            .collect();
        let report = self.target.render(&self.gpu, |gpu, t| {
            let options = PassOptions::default();
            let drawn = renderer.prepare(gpu, t, camera, lighting(), &draws, None, options)?;
            Ok(vec![drawn.commands])
        });
        report.unwrap().rgba
    }

    fn draw(
        &self,
        renderer: &mut SurfaceRenderState3D,
        scene: &mut MeshScene,
        camera: LitCamera3D,
        options: ScenePass,
    ) -> (Vec<u8>, RenderStats) {
        let mut stats = RenderStats::default();
        let report = (self.target)
            .render(&self.gpu, |gpu, t| {
                let drawn =
                    renderer.prepare_scene(gpu, t, camera, lighting(), scene, None, &options)?;
                stats = drawn.stats;
                Ok(vec![drawn.commands])
            })
            .unwrap();
        (report.rgba, stats)
    }
}

fn lighting() -> Lighting<'static> {
    Lighting {
        ambient: [0.2; 3],
        lights: &LIGHTS,
        output_color_space: ColorSpace::Srgb,
        decode_colors: false,
        indirect: None,
    }
}

fn whole() -> ScenePass {
    ScenePass {
        pass: PassOptions::default(),
        detail: 0.0,
        ..Default::default()
    }
}

/// How many pixels differ by more than rounding.
fn different(a: &[u8], b: &[u8]) -> usize {
    let pixels = a.chunks(4).zip(b.chunks(4));
    pixels
        .filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2))
        .count()
}

fn filled(setup: &Setup, cull: PropCull, things: &[SceneMesh]) -> (MeshScene, Vec<SceneMeshId>) {
    let mut scene = MeshScene::new(&setup.gpu, cull).unwrap();
    let ids = things.iter().map(|t| scene.insert(t).unwrap()).collect();
    (scene, ids)
}

#[test]
#[ignore = "requires Vulkan"]
fn it_draws_the_same_as_without_a_scene() {
    let setup = Setup::new();
    let things = setup.things();
    let camera = setup.above();
    let expected = setup.expected(&things, camera, |_| false);
    for (cull, leave_out_hidden) in [
        (PropCull::Cpu, false),
        (PropCull::Auto, false),
        (PropCull::Auto, true),
    ] {
        let (mut scene, _) = filled(&setup, cull, &things);
        assert_eq!(scene.is_culled_by_gpu(), cull == PropCull::Auto);
        let mut renderer = setup.surface();
        let options = ScenePass {
            leave_out_hidden,
            ..whole()
        };
        for frame in 0..4 {
            let (image, stats) = setup.draw(&mut renderer, &mut scene, camera, options);
            let off = different(&image, &expected);
            assert_eq!(
                off, 0,
                "{cull:?}, hidden: {leave_out_hidden}, frame {frame}"
            );
            // Nothing changed: only the lights.
            assert!(frame == 0 || stats.uniform_upload_bytes < 4096, "{stats:?}");
        }
        let shown = scene.shown();
        assert!(shown.things > 50 && shown.things < 400, "{shown:?}");
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn far_things_are_drawn_simpler() {
    let setup = Setup::new();
    let things = setup.things();
    let camera = setup.above();
    let eye = Vec3::from(camera.position);
    let picture = PictureScale::new(camera.view_projection, eye, SIZE.1);
    let expected = setup.expected(&things, camera, |t| {
        !t.levels.is_empty() && 0.04 * picture.pixels_of(&t.mesh, &t.model) <= 0.5
    });
    let all_whole = setup.expected(&things, camera, |_| false);
    assert!(different(&all_whole, &expected) > 50);
    for cull in [PropCull::Cpu, PropCull::Auto] {
        let (mut scene, _) = filled(&setup, cull, &things);
        let options = ScenePass {
            detail: 0.5,
            ..whole()
        };
        let (image, _) = setup.draw(&mut setup.surface(), &mut scene, camera, options);
        assert_eq!(different(&image, &expected), 0, "{cull:?}");
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn things_move_leave_and_come() {
    let setup = Setup::new();
    let mut things = setup.things();
    let camera = setup.above();
    for cull in [PropCull::Cpu, PropCull::Auto] {
        // It has to grow a few times, and keep what is there.
        let (mut scene, mut ids) = filled(&setup, cull, &things[..100]);
        let mut renderer = setup.surface();
        setup.draw(&mut renderer, &mut scene, camera, whole());
        ids.extend(things[100..].iter().map(|t| scene.insert(t).unwrap()));
        setup.draw(&mut renderer, &mut scene, camera, whole());
        // Also to the other side of a mirror.
        for (thing, id) in things.iter_mut().zip(&ids).step_by(5) {
            let up = Mat4::from_translation(Vec3::new(0.3, 1.0, 0.0));
            thing.model = up * thing.model * Mat4::from_scale(Vec3::new(1.0, 1.0, -1.0));
            assert!(scene.set_model(*id, thing.model));
        }
        let gone = ids[40];
        assert!(scene.remove(gone));
        assert!(!scene.remove(gone) && !scene.set_model(gone, Mat4::IDENTITY));
        assert_eq!(scene.len(), 399);
        let without: Vec<_> = (things[..40].iter().chain(&things[41..]))
            .cloned()
            .collect();
        let expected = setup.expected(&without, camera, |_| false);
        let (image, _) = setup.draw(&mut renderer, &mut scene, camera, whole());
        assert_eq!(different(&image, &expected), 0, "{cull:?}");

        let back = scene.insert(&things[40]).unwrap();
        assert_ne!(back, gone);
        let expected = setup.expected(&things, camera, |_| false);
        let (image, _) = setup.draw(&mut renderer, &mut scene, camera, whole());
        assert_eq!(different(&image, &expected), 0, "{cull:?}");
        for id in ids.iter().filter(|id| **id != gone).chain([&back]) {
            assert!(scene.remove(*id));
        }
        assert!(scene.is_empty());
        let (image, _) = setup.draw(&mut renderer, &mut scene, camera, whole());
        let expected = setup.expected(&[], camera, |_| false);
        assert_eq!(different(&image, &expected), 0, "{cull:?}");
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn what_is_behind_a_wall_is_left_out_until_the_wall_goes() {
    let setup = Setup::new();
    let mut things = setup.things();
    things.push(SceneMesh {
        mesh: setup.meshes[0].clone(),
        levels: Vec::new(),
        model: Mat4::from_translation(Vec3::new(0.0, 0.0, 3.0))
            * Mat4::from_scale(Vec3::new(60.0, 40.0, 0.2)),
        material: setup.materials[0].clone(),
        casts_shadows: true,
        closed: true,
    });
    let camera = setup.above();
    let (mut scene, ids) = filled(&setup, PropCull::Auto, &things);
    let mut renderer = setup.surface();
    let options = ScenePass {
        leave_out_hidden: true,
        ..whole()
    };
    // The counts of a frame arrive two frames later.
    for _ in 0..6 {
        let (image, _) = setup.draw(&mut renderer, &mut scene, camera, options);
        let expected = setup.expected(&things, camera, |_| false);
        assert_eq!(different(&image, &expected), 0);
    }
    assert_eq!(scene.shown().things, 1);
    // The first picture without it is whole.
    scene.remove(ids[400]);
    things.pop();
    let expected = setup.expected(&things, camera, |_| false);
    let (image, _) = setup.draw(&mut renderer, &mut scene, camera, options);
    assert_eq!(different(&image, &expected), 0);
}

#[test]
#[ignore = "requires Vulkan"]
fn a_room_around_the_eye_can_be_left_out() {
    let setup = Setup::new();
    let thing = SceneMesh {
        model: Mat4::from_rotation_y(0.7) * Mat4::from_scale(Vec3::splat(20.0)),
        ..setup.things()[1].clone()
    };
    let mut camera = setup.camera(Vec3::new(3.0, 1.0, 0.0), Vec3::ZERO);
    // Both sides, to see it from inside.
    let mut mesh = thing.mesh.clone();
    mesh.set_face_policy(MeshFacePolicy::DoubleSided);
    let thing = SceneMesh { mesh, ..thing };
    for cull in [PropCull::Cpu, PropCull::Auto] {
        let (mut scene, _) = filled(&setup, cull, std::slice::from_ref(&thing));
        let options = ScenePass {
            around_eye: false,
            ..whole()
        };
        let mut draw = |camera, options| {
            setup
                .draw(&mut setup.surface(), &mut scene, camera, options)
                .0
        };
        let empty = setup.expected(&[], camera, |_| false);
        assert!(different(&draw(camera, whole()), &empty) > 60_000);
        assert_eq!(different(&draw(camera, options), &empty), 0);
        // In front of a corner, but within its sphere.
        camera = setup.camera(Vec3::new(0.0, 0.0, 14.0), Vec3::ZERO);
        assert!(
            different(&draw(camera, options), &empty) > 10_000,
            "{cull:?}"
        );
        camera = setup.camera(Vec3::new(3.0, 1.0, 0.0), Vec3::ZERO);
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn its_shadows_are_those_of_the_same_casters() {
    let setup = Setup::new();
    let gpu = &setup.gpu;
    let mut things = setup.things();
    // One of them is a hole all over, and one casts none.
    things[210].material.lit.base.tint[3] = 0.2;
    things[210].material.lit.alpha_cutoff = 0.5;
    things[211].casts_shadows = false;
    let floor = SceneMesh {
        mesh: setup.meshes[0].clone(),
        levels: Vec::new(),
        model: Mat4::from_translation(Vec3::new(0.0, -1.0, -20.0))
            * Mat4::from_scale(Vec3::new(80.0, 0.2, 80.0)),
        material: setup.materials[2].clone(),
        casts_shadows: false,
        closed: true,
    };
    let camera = setup.above();
    let eye = Vec3::new(8.0, 20.0, 6.0);
    let config = AtlasConfig {
        page: 1024,
        ..AtlasConfig::default()
    };
    let map = |x: f32| AtlasMap {
        light_index: 0,
        view_projection: quasar_math::orthographic(-12.0, 12.0, -20.0, 20.0, 0.1, 60.0).unwrap()
            * quasar_math::look_at(eye, eye + Vec3::new(-0.4, -1.0, -0.3), Vec3::Y).unwrap()
            * Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
        settings: ShadowSettings::default(),
        size: 512,
        reach: None,
        others: None,
    };
    let maps = [map(0.0), map(20.0)];
    let draw = |cull: Option<PropCull>| {
        let mut atlas = ShadowAtlas::new(gpu, config).unwrap();
        let casters: Vec<_> = (things.iter())
            .filter(|t| t.casts_shadows && t.material.lit.alpha_cutoff == 0.0)
            .map(|t| ShadowCaster {
                mesh: &t.mesh,
                model: t.model,
                texture_view: t.material.lit.base.texture_view.clone(),
                alpha_cutoff: 0.0,
                opacity: 1.0,
                shader: None,
                revision: 0,
            })
            .collect();
        let casters = if cull.is_none() { &casters[..] } else { &[] };
        let all: Vec<_> = things.iter().chain([&floor]).cloned().collect();
        let (mut scene, _) = filled(&setup, cull.unwrap_or(PropCull::Auto), &all);
        let mut renderer = setup.surface();
        let report = setup.target.render(gpu, |gpu, t| {
            let atlas = atlas.prepare(gpu, &maps, casters)?;
            let binding = atlas.binding().clone();
            let mut commands = Vec::new();
            if cull.is_some() {
                let areas: Vec<_> = (atlas.drawn.iter())
                    .map(|map| (maps[map.index].view_projection, map.depth.clone()))
                    .collect();
                assert_eq!(areas.len(), 2);
                commands.push(scene.shadows(gpu, &areas, 0.0)?.commands);
            }
            commands.insert(0, atlas.commands);
            let shadows = Some(&binding);
            let drawn = renderer.prepare_scene(
                gpu,
                t,
                camera,
                lighting(),
                &mut scene,
                shadows,
                &whole(),
            )?;
            commands.push(drawn.commands);
            Ok(commands)
        });
        report.unwrap().rgba
    };
    let before = draw(None);
    for cull in [PropCull::Cpu, PropCull::Auto] {
        assert_eq!(different(&draw(Some(cull)), &before), 0, "{cull:?}");
    }
    // They are really there.
    let (mut scene, _) = filled(&setup, PropCull::Auto, &[&things[..], &[floor]].concat());
    let (without, _) = setup.draw(&mut setup.surface(), &mut scene, camera, whole());
    assert!(different(&without, &before) > 3000);
}

#[test]
#[ignore = "requires Vulkan"]
fn only_changes_that_a_light_sees_change_its_stamp() {
    let setup = Setup::new();
    let things = setup.things();
    let (mut scene, ids) = filled(&setup, PropCull::Cpu, &things);
    let box_at = |x: f32| {
        quasar_math::orthographic(-2.0, 2.0, -2.0, 2.0, 0.1, 10.0).unwrap()
            * Mat4::from_translation(Vec3::new(-x, 0.0, -5.0))
    };
    let (left, right) = (box_at(-15.0), box_at(15.0));
    let before = [scene.stamp(left), scene.stamp(right)];
    // The first of the row is at -19.
    let near = things[2].model;
    assert!(scene.set_model(ids[2], Mat4::from_translation(Vec3::Y) * near));
    assert_ne!(scene.stamp(left), before[0]);
    assert_eq!(scene.stamp(right), before[1]);
    // Also where something was.
    let now = scene.stamp(left);
    assert!(scene.remove(ids[2]));
    assert_ne!(scene.stamp(left), now);
    assert_eq!(scene.stamp(right), before[1]);
    // Too many to tell apart.
    for (id, thing) in ids.iter().zip(&things).skip(3) {
        scene.set_model(*id, thing.model);
    }
    assert_ne!(scene.stamp(right), before[1]);
}

#[test]
#[ignore = "requires Vulkan"]
fn it_refuses_what_it_cannot_draw() {
    let setup = Setup::new();
    let mut scene = MeshScene::new(&setup.gpu, PropCull::Auto).unwrap();
    let good = &setup.things()[0];
    let mut glass = good.clone();
    glass.material.lit.base.transparent = true;
    assert!(scene.insert(&glass).is_err());
    let flat = SceneMesh {
        model: Mat4::from_scale(Vec3::ZERO),
        ..good.clone()
    };
    assert!(scene.insert(&flat).is_err());
    let other = SceneMesh {
        levels: vec![(setup.meshes[0].clone(), 0.1)],
        ..good.clone()
    };
    assert!(scene.insert(&other).is_err());
    let id = scene.insert(good).unwrap();
    assert!(!scene.set_model(id, Mat4::from_scale(Vec3::ZERO)));
}
