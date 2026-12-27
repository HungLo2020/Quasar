//! CPU cost of a geometry pass that draws in the game's own order.
//!
//!     cargo run --release -p quasar-render-voxel --example pass_benchmark -- --check
//!
//! Draws 4,000 steps (1,000 chunks, four variants, one variant after the
//! other) with `VoxelRenderer::prepare_pass` and a `sequence`: once with all
//! geometry in one page, then with small pages that the sequence mixes, as a
//! world does that has streamed for a while, first in exactly that order and
//! then with `VoxelProgram::any_order`, then with one step for all of a chunk's
//! variants, then with an `order` in place of the sequence, and with face
//! groups that are skipped while the camera flies along. Each case is measured
//! with a new list, with that of the pass before, after one of its chunks was uploaded again, and with one
//! step less, as while a world streams. Last comes far land of a million quads
//! with a camera that turns: drawn whole, and with its clusters culled on the
//! graphics card and on the CPU. Prints JSON;
//! `--check` fails when the median misses its target or when neighbouring
//! draws are no longer batched (release builds). See `render_benchmark` for
//! how the gate treats busy machines.
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{DVec3, IVec3, Vec3};
use quasar_profile::micro::{Metric, MicroGate};
use quasar_render_voxel::*;
use quasar_voxel::{Face, GridId, GridTransform, Layer};
use std::sync::Arc;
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

/// What one kind of pass costs, in microseconds.
struct Cost {
    stats: VoxelStats,
    /// With another sequence.
    new: f64,
    /// With the sequence of the pass before.
    kept: f64,
    /// The same after an upload of one of its chunks.
    uploaded: f64,
    /// With one step less than the pass before.
    shorter: f64,
    frame: f64,
    /// One for each page and variant.
    most_calls: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Case {
    OnePage,
    /// Neighbours lie in different pages.
    Mixed,
    /// The same with `any_order`.
    Gathered,
    /// The same with one step for each chunk.
    PerChunk,
    /// Chunks in different pages, in exactly the `order` of the pass.
    Order,
    /// Like `PerChunk`, with a group for each side of the blocks, and a camera
    /// that moves through the world.
    Facing,
}

fn measure(gpu: &Gpu, case: Case) -> Cost {
    let mixed = case != Case::OnePage;
    let any_order = matches!(case, Case::Gathered | Case::PerChunk | Case::Facing);
    let materials = VoxelMaterials::solid_colors(gpu, &[[120, 120, 120, 255]]).expect("materials");
    let format = VoxelVertexFormat::new(1, FORMAT, |_, words| words.push(0));
    let mut config = VoxelRendererConfig::default();
    if mixed {
        config.page_bytes = 1 << 20;
    }
    let mut renderer =
        VoxelRenderer::with_vertex_format(gpu, materials, config, format).expect("renderer");
    renderer.set_grid(GRID, GridTransform::default(), 1.0);
    let mut chunks = Vec::new();
    let upload = |renderer: &mut VoxelRenderer, i: i32| {
        let at = IVec3::new(i % SIDE, i / SIDE % SIDE, i / SIDE / SIDE);
        let key = ChunkKey::new(GRID, at);
        let layers: Vec<EncodedLayer> = (0..VARIANTS)
            .map(|variant| {
                let words = (0..QUADS).collect();
                let (min, max) = (Vec3::ZERO, Vec3::splat(16.0));
                let mut layer = EncodedLayer::new(Layer::Opaque, words, QUADS, min, max);
                if case == Case::Facing {
                    // They reach to another block in each chunk.
                    let inset = Vec3::splat((i * 7 % 16) as f32 * 0.5);
                    let group = |(side, facing)| FaceGroup {
                        facing: Some(facing),
                        quads: QUADS / 6 + u32::from(side < QUADS % 6),
                        min: min + inset,
                        max: max - inset,
                    };
                    layer.groups = (0..).zip(Face::ALL).map(group).collect();
                }
                layer.with_variant(variant)
            })
            .collect();
        renderer
            .upload_encoded(gpu, key, ChunkPlacement::new(at * 16), &layers)
            .expect("upload");
        key
    };
    for i in 0..SIDE * SIDE * SIDE {
        chunks.push(upload(&mut renderer, i));
    }
    if mixed {
        chunks = (0..chunks.len())
            .map(|i| chunks[i * 377 % chunks.len()])
            .collect();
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
            program: Some(VoxelProgram {
                any_order,
                ..program(variant)
            }),
        })
        .collect();
    let step = |variants| {
        move |&chunk: &ChunkKey| DrawStep {
            chunk,
            layer: Layer::Opaque,
            variants,
        }
    };
    let steps: Vec<DrawStep> = if matches!(case, Case::PerChunk | Case::Order | Case::Facing) {
        chunks.iter().map(step(VariantSet::ALL)).collect()
    } else {
        (0..VARIANTS)
            .flat_map(|variant| chunks.iter().map(step(variant.into())))
            .collect()
    };
    let backwards: Vec<DrawStep> = steps.iter().rev().copied().collect();
    let sequences = [steps, backwards].map(|steps| {
        let mut shorter = steps.clone();
        shorter.remove(steps.len() / 3);
        [steps, shorter].map(Arc::<[DrawStep]>::from)
    });

    let orders = sequences.each_ref().map(|lists| {
        lists.each_ref().map(|steps| {
            let chunks = steps.iter().map(|step| step.chunk);
            chunks.collect::<Arc<[ChunkKey]>>()
        })
    });

    let target = OffscreenTarget::new(gpu, 320, 180).expect("target");
    let mut samples = [const { Vec::new() }; 4];
    let mut frames = Vec::new();
    let mut stats = VoxelStats::default();
    for frame in 0..200 {
        let kind = frame % 4;
        if case == Case::Facing {
            // 20 blocks a second at 60 frames a second, right through.
            pass.camera.position = DVec3::splat(60.0 + frame as f64 * 0.2);
            pass.camera.view = quasar_math::DMat4::from_translation(-pass.camera.position);
        }
        if case == Case::Order {
            pass.order = Some(orders[frame / 4 % 2][kind / 3].clone());
        } else {
            pass.sequence = Some(sequences[frame / 4 % 2][kind / 3].clone());
        }
        if kind == 2 {
            upload(&mut renderer, frame as i32 * 7);
        }
        let whole = Instant::now();
        target
            .render(gpu, |gpu, target| {
                pass.targets = vec![PassTarget {
                    view: target.color.clone(),
                    format: target.format,
                    clear: Some([0.0; 4]),
                }];
                let started = Instant::now();
                let prepared = renderer.prepare_pass(gpu, &pass)?;
                if frame >= 12 {
                    samples[kind].push(started.elapsed().as_secs_f64() * 1e6);
                }
                stats = prepared.stats;
                Ok(vec![prepared.commands])
            })
            .expect("frame");
        renderer.wait_and_retire(gpu).expect("retire");
        frames.push(whole.elapsed().as_secs_f64() * 1e6);
    }
    samples.iter_mut().for_each(|s| s.sort_by(f64::total_cmp));
    frames.sort_by(f64::total_cmp);
    let [new, kept, uploaded, shorter] = samples.map(|s| s[s.len() / 2]);
    Cost {
        stats,
        new,
        kept,
        uploaded,
        shorter,
        frame: frames[frames.len() / 2],
        most_calls: (renderer.page_count() * usize::from(VARIANTS)) as f64,
    }
}

/// Far land: few chunks with many quads each, and a camera that turns.
const FAR_SIDE: i32 = 18;
const FAR_QUADS: u32 = 56 * 56;

const FAR_FORMAT: &str = "
fn custom_vertex(quad: u32, corner: u32, instance: u32) -> VertexOutput {
    let cell = geometry[quad * CUSTOM_WORDS];
    let across = array<vec2<f32>, 4>(vec2(0.0, 0.0), vec2(0.0, 1.0), vec2(1.0, 1.0), vec2(1.0, 0.0))[corner];
    let at = vec2(f32(cell % 56u), f32(cell / 56u)) + across;
    return place(instance, vec3(at.x, 0.0, at.y), vec3(0.0, 1.0, 0.0));
}
";

/// What a pass over far land costs in microseconds, with its clusters culled in
/// some way: the pass, the whole frame and the stats of the last one.
fn measure_far(gpu: &Gpu, cull: Option<CullMode>) -> (f64, f64, VoxelStats) {
    let materials = VoxelMaterials::solid_colors(gpu, &[[120, 120, 120, 255]]).expect("materials");
    let format = VoxelVertexFormat::new(1, FAR_FORMAT, |_, words| words.push(0));
    let config = VoxelRendererConfig::default();
    let mut renderer =
        VoxelRenderer::with_vertex_format(gpu, materials, config, format).expect("renderer");
    renderer.set_grid(GRID, GridTransform::default(), 1.0);
    // Quads that are close together follow each other: 8 x 8 at a time.
    let mut cells: Vec<u32> = (0..FAR_QUADS).collect();
    cells.sort_by_key(|cell| (cell / 56 / 8, cell % 56 / 8, *cell));
    let mut order = Vec::new();
    for i in 0..FAR_SIDE * FAR_SIDE {
        let at = IVec3::new(i % FAR_SIDE, 0, i / FAR_SIDE);
        let max = Vec3::new(56.0, 0.0, 56.0);
        let mut layer = EncodedLayer::new(Layer::Opaque, cells.clone(), FAR_QUADS, Vec3::ZERO, max);
        layer.split(128, |quad| {
            let cell = cells[quad as usize];
            let min = Vec3::new((cell % 56) as f32, 0.0, (cell / 56) as f32);
            (Some(Face::PosY), min, min + Vec3::new(1.0, 0.0, 1.0))
        });
        let key = ChunkKey::new(GRID, at);
        renderer
            .upload_encoded(gpu, key, ChunkPlacement::new(at * 56), &[layer])
            .expect("upload");
        order.push(key);
    }
    let projection = quasar_math::perspective(1.2, 16.0 / 9.0, 0.1, 1200.0).expect("projection");
    let target = OffscreenTarget::new(gpu, 320, 180).expect("target");
    let camera = |frame: usize| {
        let turn = frame as f32 * 0.05;
        let way = Vec3::new(turn.sin(), -0.2, turn.cos());
        VoxelCamera::looking(DVec3::new(500.0, 40.0, 500.0), way, Vec3::Y, projection)
    };
    let mut pass = VoxelGeometryPass::new("far", camera(0).expect("camera"));
    pass.layers[0] = Some(program(0));
    pass.order = Some(order.into());
    pass.cull = cull;
    let (mut samples, mut frames) = (Vec::new(), Vec::new());
    let mut stats = VoxelStats::default();
    for frame in 0..100 {
        pass.camera = camera(frame).expect("camera");
        let whole = Instant::now();
        target
            .render(gpu, |gpu, target| {
                pass.targets = vec![PassTarget {
                    view: target.color.clone(),
                    format: target.format,
                    clear: Some([0.0; 4]),
                }];
                let started = Instant::now();
                let prepared = renderer.prepare_pass(gpu, &pass)?;
                samples.push(started.elapsed().as_secs_f64() * 1e6);
                stats = prepared.stats;
                Ok(vec![prepared.commands])
            })
            .expect("frame");
        renderer.wait_and_retire(gpu).expect("retire");
        frames.push(whole.elapsed().as_secs_f64() * 1e6);
    }
    let median = |samples: &mut Vec<f64>| {
        samples.drain(..10);
        samples.sort_by(f64::total_cmp);
        samples[samples.len() / 2]
    };
    (median(&mut samples), median(&mut frames), stats)
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let gpu = Gpu::headless().expect("GPU");
    let mut measure = || {
        let one = measure(&gpu, Case::OnePage);
        let mixed = measure(&gpu, Case::Mixed);
        let gathered = measure(&gpu, Case::Gathered);
        let per_chunk = measure(&gpu, Case::PerChunk);
        let order = measure(&gpu, Case::Order);
        let facing = measure(&gpu, Case::Facing);
        let far = [None, Some(CullMode::Auto), Some(CullMode::Cpu)];
        let [far, far_gpu, far_cpu] = far.map(|cull| measure_far(&gpu, cull));
        // Devices without indirect draws get one call per draw.
        let batched = one.stats.indirect_batches > 0;
        let most = |calls: f64| batched.then_some(calls);
        let calls = |cost: &Cost| (cost.stats.indirect_batches + cost.stats.direct_draws) as f64;
        vec![
            Metric::exact("records", one.stats.records as f64, None),
            Metric::exact("calls", calls(&one), most(one.most_calls)),
            Metric::timed("prepare_new_median_us", one.new, None),
            Metric::timed("prepare_median_us", one.kept, most(1500.0)),
            Metric::timed("uploaded_median_us", one.uploaded, None),
            Metric::timed("shorter_median_us", one.shorter, None),
            Metric::timed("frame_median_us", one.frame, None),
            Metric::exact("mixed_calls", calls(&mixed), None),
            Metric::timed("mixed_prepare_new_median_us", mixed.new, None),
            Metric::timed("mixed_prepare_median_us", mixed.kept, None),
            Metric::timed("mixed_uploaded_median_us", mixed.uploaded, None),
            Metric::timed("mixed_shorter_median_us", mixed.shorter, None),
            Metric::exact(
                "gathered_calls",
                calls(&gathered),
                most(gathered.most_calls),
            ),
            Metric::timed("gathered_prepare_new_median_us", gathered.new, None),
            Metric::timed("gathered_prepare_median_us", gathered.kept, most(1500.0)),
            Metric::timed("gathered_uploaded_median_us", gathered.uploaded, None),
            Metric::timed("gathered_shorter_median_us", gathered.shorter, None),
            Metric::exact(
                "per_chunk_calls",
                calls(&per_chunk),
                most(per_chunk.most_calls),
            ),
            Metric::timed("per_chunk_prepare_new_median_us", per_chunk.new, None),
            Metric::timed("per_chunk_prepare_median_us", per_chunk.kept, None),
            Metric::timed("per_chunk_uploaded_median_us", per_chunk.uploaded, None),
            Metric::timed("per_chunk_shorter_median_us", per_chunk.shorter, None),
            Metric::exact("order_calls", calls(&order), None),
            Metric::timed("order_prepare_new_median_us", order.new, None),
            Metric::timed("order_prepare_median_us", order.kept, None),
            Metric::timed("order_uploaded_median_us", order.uploaded, None),
            Metric::timed("order_shorter_median_us", order.shorter, None),
            Metric::exact("facing_calls", calls(&facing), most(facing.most_calls)),
            Metric::timed("facing_prepare_new_median_us", facing.new, None),
            Metric::timed("facing_prepare_median_us", facing.kept, most(1500.0)),
            Metric::timed("facing_uploaded_median_us", facing.uploaded, None),
            Metric::timed("facing_shorter_median_us", facing.shorter, None),
            Metric::exact("far_triangles", far.2.triangles as f64, None),
            Metric::exact("far_culled_triangles", far_cpu.2.triangles as f64, None),
            Metric::timed("far_prepare_median_us", far.0, None),
            Metric::timed("far_gpu_culled_prepare_median_us", far_gpu.0, most(1500.0)),
            Metric::timed("far_cpu_culled_prepare_median_us", far_cpu.0, most(1500.0)),
            Metric::timed("far_frame_median_us", far.1, None),
            Metric::timed("far_gpu_culled_frame_median_us", far_gpu.1, None),
            Metric::timed("far_cpu_culled_frame_median_us", far_cpu.1, None),
        ]
    };
    let report = MicroGate::default().run(check, &mut measure);
    let release = (!cfg!(debug_assertions)).to_string();
    println!("{}", report.to_json(&[("release", release)]));
    if check && !report.report_misses() {
        std::process::exit(1);
    }
}
