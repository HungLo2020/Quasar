#![cfg(feature = "graphics")]
//! Thousands of props in the compound with portal visibility, drawn by the
//! GPU-driven prop renderer (`--include-ignored` on a Vulkan device). Bless
//! goldens with `QUASAR_BLESS=1`.
use nightwatch::brush::{BrushMap, frustum};
use nightwatch::clutter;
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::Vec3;
use quasar_render_3d::{
    ColorSpace, PropCull, PropPassOptions, PropRenderer, PropShading, PropView,
};
use quasar_test::image::{GoldenImage, RgbaImage, Tolerance};
use std::time::Instant;

const SIZE: (u32, u32) = (320, 180);
const FOV: f32 = 1.2;
const TOLERANCE: Tolerance = Tolerance {
    channel: 24,
    max_differing: 0.02,
};

struct Frame {
    rgba: Vec<u8>,
    visible: usize,
    cells: Vec<usize>,
    instances: usize,
    gpu: bool,
    frame_ms: f64,
    prepare_us: f64,
}

fn render(cull: PropCull, eye: Vec3, look: Vec3, frames: usize) -> Frame {
    let map = BrushMap::build(nightwatch::map::compound()).unwrap();
    let kinds = clutter::kinds();
    let mut instances = clutter::walls(&map, kinds.walls);
    instances.extend(clutter::scatter(&map, &kinds, 0.6));
    let gpu = Gpu::headless().unwrap();
    let mut props = PropRenderer::new(&gpu, &kinds.set, cull).unwrap();
    props.set_instances(&gpu, &instances).unwrap();
    let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
    let aspect = SIZE.0 as f32 / SIZE.1 as f32;
    let forward = (look - eye).normalize();
    let planes = frustum(eye, forward, Vec3::Y, FOV, aspect);
    let cells = map.visible_cells(eye, Some(&planes));
    let projection = quasar_math::perspective(FOV, aspect, 0.05, 200.0).unwrap();
    let view = quasar_math::look_at(
        eye.to_array().into(),
        look.to_array().into(),
        Vec3::new(0.0, 1.0, 0.0),
    )
    .unwrap();
    let mut rgba = Vec::new();
    let mut visible = None;
    let mut times = Vec::new();
    let mut prepare = Vec::new();
    for _ in 0..frames {
        let started = Instant::now();
        let report = target
            .render(&gpu, |gpu, t| {
                let prepared = props.prepare(
                    gpu,
                    t,
                    &PropView {
                        view_projection: projection * view,
                        eye: eye.to_array(),
                        visible_cells: Some(&cells),
                        lod_scale: 1.0,
                    },
                    &PropShading {
                        light_direction: [0.3, 0.9, 0.4],
                        light_color: [0.75, 0.8, 1.0],
                        light_intensity: 0.7,
                        ambient: [0.12, 0.13, 0.17],
                        fog_color: [0.014, 0.022, 0.035],
                        fog_density: 0.02,
                        output_color_space: ColorSpace::Srgb,
                    },
                    &PropPassOptions {
                        clear_color: Some([0.014, 0.022, 0.035, 1.0]),
                        clear_depth: true,
                    },
                )?;
                visible = prepared.stats.visible;
                prepare.push(prepared.stats.cpu_nanos as f64 / 1e3);
                Ok(vec![prepared.commands])
            })
            .unwrap();
        times.push(started.elapsed().as_secs_f64() * 1e3);
        rgba = report.rgba;
    }
    let visible = props.read_visible(&gpu).unwrap().or(visible).unwrap();
    times.sort_by(f64::total_cmp);
    prepare.sort_by(f64::total_cmp);
    Frame {
        rgba,
        visible,
        cells,
        instances: props.instance_count(),
        gpu: props.uses_gpu_culling(),
        frame_ms: times[times.len() / 2],
        prepare_us: prepare[prepare.len() / 2],
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn thousands_of_props_draw_with_portal_visibility_on_gpu_and_cpu_paths() {
    let map = BrushMap::build(nightwatch::map::compound()).unwrap();
    // In the courtyard, looking north through the bunker door.
    let (eye, look) = (Vec3::new(4.0, 3.2, 12.0), Vec3::new(0.0, 1.0, -30.0));
    let gpu = render(PropCull::Auto, eye, look, 12);
    let cpu = render(PropCull::Cpu, eye, look, 12);
    println!(
        "nightwatch props instances={} visible={} cells={:?} gpu_frame_ms={:.2} gpu_fps={:.0} gpu_prepare_us={:.0} cpu_frame_ms={:.2} cpu_prepare_us={:.0}",
        gpu.instances,
        gpu.visible,
        gpu.cells,
        gpu.frame_ms,
        1e3 / gpu.frame_ms,
        gpu.prepare_us,
        cpu.frame_ms,
        cpu.prepare_us
    );
    assert!(gpu.gpu && !cpu.gpu);
    assert!(gpu.instances >= 3000, "{} props", gpu.instances);
    // Portal visibility: the bunker hall is seen through its door, the
    // store behind the hall's offset inner door is not.
    let hall = map.cell_id("bunker_hall").unwrap();
    let store = map.cell_id("bunker_store").unwrap();
    assert!(gpu.cells.contains(&hall) && !gpu.cells.contains(&store));
    assert_eq!(gpu.visible, cpu.visible);
    assert!(gpu.visible > 300 && gpu.visible < gpu.instances);
    let differing = gpu
        .rgba
        .chunks(4)
        .zip(cpu.rgba.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        differing <= (SIZE.0 * SIZE.1 / 500) as usize,
        "{differing} pixels differ between GPU and CPU culling"
    );
    // The GPU path's CPU cost does not depend on the prop count.
    assert!(
        gpu.prepare_us < cpu.prepare_us,
        "{} vs {}",
        gpu.prepare_us,
        cpu.prepare_us
    );
    let image = RgbaImage::new(SIZE.0, SIZE.1, gpu.rgba);
    let golden = GoldenImage::new(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden"),
        "props",
        TOLERANCE,
    );
    let diff = golden.check(&image).unwrap();
    assert!(diff.passes(TOLERANCE), "{diff}");
}
