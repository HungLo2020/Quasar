//! CPU cost of a geometry pass that draws in the game's own order.
//!
//!     cargo run --release -p quasar-render-voxel --example pass_benchmark -- --check
//!
//! Draws 4,000 steps (1,000 chunks, four variants, one variant after the
//! other) with `VoxelRenderer::prepare_pass` and a `sequence`. Prints JSON;
//! `--check` fails when the median misses its target or when neighbouring
//! draws are no longer batched (release builds). See `render_benchmark` for
//! how the gate treats busy machines.
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{DVec3, IVec3, Vec3};
use quasar_profile::micro::{Metric, MicroGate};
use quasar_render_voxel::*;
use quasar_voxel::{GridId, GridTransform, Layer};
use std::time::Instant;

const SIDE: i32 = 10;
const VARIANTS: u8 = 4;
const QUADS: u32 = 200;
const GRID: GridId = GridId(1);

/// Decodes a quad that is one word: a cell of the chunk's floor.
const FORMAT: &str = "
fn custom_vertex(quad: u32, corner: u32, instance: u32) -> VertexOutput {
    let cell = geometry[quad * CUSTOM_WORDS];
    let across = array<vec2<f32>, 4>(vec2(0.0, 0.0), vec2(0.0, 1.0), vec2(1.0, 1.0), vec2(1.0, 0.0))[corner];
    let at = vec2(f32(cell % 16u), f32(cell / 16u)) + across;
    return place(instance, vec3(at.x, 0.0, at.y), vec3(0.0, 1.0, 0.0));
}
";

/// A long source, as shader packs have, shared so that no pass hashes it.
fn program(variant: u8) -> VoxelProgram {
    let padding = "// shader pack source\n".repeat(2_000);
    let mut program = VoxelProgram::wgsl(format!(
        "{padding}@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {{ \
         return vec4(f32({variant}) / 4.0, 0.5, 0.5, 1.0); }}"
    ));
    program.source = program.source.shared();
    program
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let gpu = Gpu::headless().expect("GPU");
    let materials = VoxelMaterials::solid_colors(&gpu, &[[120, 120, 120, 255]]).expect("materials");
    let format = VoxelVertexFormat::new(1, FORMAT, |_, words| words.push(0));
    let config = VoxelRendererConfig::default();
    let mut renderer =
        VoxelRenderer::with_vertex_format(&gpu, materials, config, format).expect("renderer");
    renderer.set_grid(GRID, GridTransform::default(), 1.0);
    let mut chunks = Vec::new();
    for i in 0..SIDE * SIDE * SIDE {
        let at = IVec3::new(i % SIDE, i / SIDE % SIDE, i / SIDE / SIDE);
        let key = ChunkKey::new(GRID, at);
        let layers: Vec<EncodedLayer> = (0..VARIANTS)
            .map(|variant| {
                let words = (0..QUADS).collect();
                EncodedLayer::new(Layer::Opaque, words, QUADS, Vec3::ZERO, Vec3::splat(16.0))
                    .with_variant(variant)
            })
            .collect();
        renderer
            .upload_encoded(&gpu, key, ChunkPlacement::new(at * 16), &layers)
            .expect("upload");
        chunks.push(key);
    }

    let projection = quasar_math::perspective(1.2, 16.0 / 9.0, 0.1, 1200.0).expect("projection");
    let eye = DVec3::new(80.0, 200.0, -40.0);
    let camera =
        VoxelCamera::looking(eye, Vec3::new(0.0, -0.8, 0.6), Vec3::Y, projection).expect("camera");
    let mut pass = VoxelGeometryPass::new("sequence", camera);
    pass.variants = (0..VARIANTS)
        .map(|variant| LayerVariant {
            layer: Layer::Opaque,
            variant,
            program: Some(program(variant)),
        })
        .collect();
    let step = |variant| {
        move |&chunk: &ChunkKey| DrawStep {
            chunk,
            layer: Layer::Opaque,
            variant,
        }
    };
    let steps: Vec<DrawStep> = (0..VARIANTS)
        .flat_map(|variant| chunks.iter().map(step(variant)))
        .collect();
    pass.sequence = Some(steps);

    let target = OffscreenTarget::new(&gpu, 320, 180).expect("target");
    // Devices without indirect draws get one call per draw.
    let batched = renderer.uses_gpu_culling();
    let mut measure = || {
        let mut samples = Vec::new();
        let mut frames = Vec::new();
        let mut stats = VoxelStats::default();
        for frame in 0..60 {
            let whole = Instant::now();
            target
                .render(&gpu, |gpu, target| {
                    pass.targets = vec![PassTarget {
                        view: target.color.clone(),
                        format: target.format,
                        clear: Some([0.0; 4]),
                    }];
                    let started = Instant::now();
                    let prepared = renderer.prepare_pass(gpu, &pass)?;
                    if frame >= 10 {
                        samples.push(started.elapsed().as_secs_f64() * 1e6);
                    }
                    stats = prepared.stats;
                    Ok(vec![prepared.commands])
                })
                .expect("frame");
            renderer.wait_and_retire(&gpu).expect("retire");
            frames.push(whole.elapsed().as_secs_f64() * 1e6);
        }
        samples.sort_by(f64::total_cmp);
        frames.sort_by(f64::total_cmp);
        vec![
            Metric::exact("records", stats.records as f64, None),
            Metric::exact("indirect_batches", stats.indirect_batches as f64, None),
            Metric::exact(
                "direct_draws",
                stats.direct_draws as f64,
                batched.then_some(0.0),
            ),
            Metric::timed(
                "prepare_median_us",
                samples[samples.len() / 2],
                batched.then_some(1500.0),
            ),
            Metric::timed("frame_median_us", frames[frames.len() / 2], None),
        ]
    };
    let report = MicroGate::default().run(check, &mut measure);
    let release = (!cfg!(debug_assertions)).to_string();
    println!("{}", report.to_json(&[("release", release)]));
    if check && !report.report_misses() {
        std::process::exit(1);
    }
}
