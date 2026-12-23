//! GPU-driven props (`--include-ignored` on a Vulkan device).
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::*;

fn set() -> (PropSet, PropKindId, PropKindId) {
    let mut set = PropSet::new();
    let cube = set.add_mesh(MeshData::cuboid([0.4, 0.4, 0.4]));
    let near = set.add_mesh(MeshData::sphere(0.45, 12, 16));
    let far = set.add_mesh(MeshData::cuboid([0.45, 0.45, 0.45]));
    let crates = set.add_kind(&[(cube, 200.0)]);
    let balls = set.add_kind(&[(near, 12.0), (far, 200.0)]);
    (set, crates, balls)
}

/// A 60 × 60 field of props in 4 cells (quadrants).
fn instances(crates: PropKindId, balls: PropKindId) -> Vec<PropInstance> {
    let mut out = Vec::new();
    for z in 0..60 {
        for x in 0..60 {
            let (fx, fz) = (x as f32 * 1.5 - 45.0, z as f32 * -1.5 + 5.0);
            let cell = u32::from(x >= 30) + 2 * u32::from(z >= 30);
            out.push(PropInstance {
                transform: Mat4::from_translation(Vec3::new(fx, 0.0, fz))
                    * Mat4::from_rotation_y((x * 7 + z) as f32 * 0.1),
                color: [
                    0.2 + (x % 5) as f32 * 0.15,
                    0.3 + (z % 4) as f32 * 0.15,
                    0.6,
                    1.0,
                ],
                kind: if (x + z) % 3 == 0 { balls } else { crates },
                cell: Some(cell),
            });
        }
    }
    out
}

fn render(cull: PropCull, cells: Option<&[usize]>) -> (Vec<u8>, usize, PropStats, bool) {
    let gpu = Gpu::headless().unwrap();
    let (set, crates, balls) = set();
    let mut props = PropRenderer::new(&gpu, &set, cull).unwrap();
    props
        .set_instances(&gpu, &instances(crates, balls))
        .unwrap();
    let target = OffscreenTarget::new(&gpu, 256, 160).unwrap();
    let proj = quasar_math::perspective(1.0, 1.6, 0.1, 150.0).unwrap();
    let eye = [0.0, 6.0, 12.0];
    let view = quasar_math::look_at(
        eye.into(),
        Vec3::new(0.0, 0.0, -20.0),
        Vec3::new(0.0, 1.0, 0.0),
    )
    .unwrap();
    let mut stats = PropStats::default();
    let report = target
        .render(&gpu, |gpu, t| {
            let prepared = props.prepare(
                gpu,
                t,
                &PropView {
                    view_projection: proj * view,
                    eye,
                    visible_cells: cells,
                    lod_scale: 1.0,
                },
                &PropShading::default(),
                &PropPassOptions {
                    clear_color: Some([0.02, 0.02, 0.05, 1.0]),
                    clear_depth: true,
                },
            )?;
            stats = prepared.stats;
            Ok(vec![prepared.commands])
        })
        .unwrap();
    let visible = match props.read_visible(&gpu).unwrap() {
        Some(n) => n,
        None => stats.visible.unwrap(),
    };
    (report.rgba, visible, stats, props.uses_gpu_culling())
}

#[test]
#[ignore = "requires Vulkan"]
fn gpu_and_cpu_culling_draw_the_same_props() {
    let (gpu_image, gpu_visible, gpu_stats, gpu_path) = render(PropCull::Auto, None);
    let (cpu_image, cpu_visible, cpu_stats, cpu_path) = render(PropCull::Cpu, None);
    assert!(gpu_path && !cpu_path);
    assert_eq!(gpu_stats.instances, 3600);
    assert_eq!(gpu_visible, cpu_visible);
    assert!(cpu_visible > 500 && cpu_visible < 3600, "{cpu_visible}");
    assert_eq!(gpu_stats.draws, 3, "one indirect draw per kind and LOD");
    assert!(cpu_stats.draws <= 3);
    // Per-frame uploads are small and do not grow with the instance count.
    assert!(gpu_stats.upload_bytes < 512, "{}", gpu_stats.upload_bytes);
    let differing = gpu_image
        .chunks(4)
        .zip(cpu_image.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(differing, 0, "GPU-culled and CPU-culled images differ");
    let colors: std::collections::BTreeSet<_> = gpu_image.chunks(4).collect();
    assert!(colors.len() > 50);
}

#[test]
#[ignore = "requires Vulkan"]
fn cell_visibility_hides_props_in_unseen_cells() {
    let (all, all_visible, _, _) = render(PropCull::Auto, None);
    let (left, left_visible, _, _) = render(PropCull::Auto, Some(&[0, 2]));
    let (_, cpu_left_visible, _, _) = render(PropCull::Cpu, Some(&[0, 2]));
    assert_eq!(left_visible, cpu_left_visible);
    assert!(left_visible < all_visible && left_visible > 0);
    assert_ne!(all, left);
    let (_, none_visible, _, _) = render(PropCull::Auto, Some(&[]));
    assert_eq!(none_visible, 0);
}

/// Draws one white cube for each of `at`, in its own cell, one camera after
/// the other into one submission. Returns how many pixels have it.
fn views(props: &mut PropRenderer, gpu: &Gpu, views: &[(f32, Option<&[usize]>)]) -> Vec<usize> {
    let targets: Vec<_> = views
        .iter()
        .map(|_| OffscreenTarget::new(gpu, 32, 32).unwrap())
        .collect();
    let mut commands = Vec::new();
    for ((x, cells), target) in views.iter().zip(&targets) {
        let eye = Vec3::new(*x, 0.0, 5.0);
        let view = quasar_math::look_at(eye, eye - Vec3::Z, Vec3::Y).unwrap();
        let view = PropView {
            view_projection: quasar_math::perspective(1.0, 1.0, 0.1, 50.0).unwrap() * view,
            eye: eye.to_array(),
            visible_cells: *cells,
            lod_scale: 1.0,
        };
        let options = PropPassOptions {
            clear_color: Some([0.0, 0.0, 0.0, 1.0]),
            clear_depth: true,
        };
        let shading = PropShading::default();
        let prepared = props.prepare(gpu, target.target(), &view, &shading, &options);
        commands.push(prepared.unwrap().commands);
    }
    gpu.queue.submit(commands);
    let lit = |target: OffscreenTarget| {
        let pixels = target.render(gpu, |_, _| Ok(vec![])).unwrap().rgba;
        pixels.chunks(4).filter(|p| p[0] > 20).count()
    };
    targets.into_iter().map(lit).collect()
}

fn cube(kind: PropKindId, x: f32, cell: u32) -> PropInstance {
    PropInstance {
        transform: Mat4::from_translation(Vec3::new(x, 0.0, 0.0)),
        color: [1.0; 4],
        kind,
        cell: Some(cell),
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn each_view_of_a_frame_keeps_its_camera_and_cells() {
    let gpu = Gpu::headless().unwrap();
    let (set, crates, _) = set();
    for cull in [PropCull::Auto, PropCull::Cpu] {
        let mut props = PropRenderer::new(&gpu, &set, cull).unwrap();
        let placed = [cube(crates, 0.0, 0), cube(crates, 100.0, 40)];
        props.set_instances(&gpu, &placed).unwrap();
        let seen = views(
            &mut props,
            &gpu,
            &[(0.0, None), (100.0, None), (50.0, None)],
        );
        assert!(seen[0] > 20 && seen[1] > 20 && seen[2] == 0, "{seen:?}");
        // Cell 40 was seen, and then isn't. Cell 900 has no props.
        let seen = views(
            &mut props,
            &gpu,
            &[(100.0, Some(&[0, 40, 900])), (100.0, Some(&[0]))],
        );
        assert!(seen[0] > 20 && seen[1] == 0, "{seen:?}");
        // A mistake changes nothing.
        let mut broken = cube(crates, 0.0, 0);
        broken.transform.w_axis.x = f32::NAN;
        assert!(props.set_instances(&gpu, &[broken]).is_err());
        assert_eq!(props.instance_count(), 2);
        assert!(views(&mut props, &gpu, &[(0.0, None)])[0] > 20);
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn a_prop_is_culled_by_the_mesh_it_shows() {
    let gpu = Gpu::headless().unwrap();
    let mut set = PropSet::new();
    let near = set.add_mesh(MeshData::cuboid([0.4; 3]));
    let mut moved = MeshData::cuboid([0.4; 3]);
    moved
        .vertices
        .iter_mut()
        .for_each(|v| v.position[0] += 20.0);
    let far = set.add_mesh(moved);
    let kind = set.add_kind(&[(near, 0.5), (far, 100.0)]);
    let mut props = PropRenderer::new(&gpu, &set, PropCull::Auto).unwrap();
    props.set_instances(&gpu, &[cube(kind, 0.0, 0)]).unwrap();
    assert!(views(&mut props, &gpu, &[(20.0, None)])[0] > 20);
}
