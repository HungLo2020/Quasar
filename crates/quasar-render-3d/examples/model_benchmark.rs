//! CPU cost of drawing many models with a game's own program.
//!
//!     cargo run --release -p quasar-render-3d --example model_benchmark -- --check
//!
//! Draws 1,000 instances of 100 different models in one pass, three ways:
//! ten instances per range, one per range, and one `RecordDraw` for each (as
//! see-through models sorted by distance need). Then makes 64 pipelines one
//! by one and with `warm_up_all`. Prints JSON; `--check` fails when a median
//! misses its target (release builds).
use quasar_frame::Gpu;
use quasar_profile::micro::{Metric, MicroGate};
use quasar_render_3d::*;
use std::time::Instant;
use vulkanic_gal::*;

const MODELS: u32 = 100;
const INSTANCES: u32 = 1_000;
const PIPELINES: usize = 64;
const COLOR: TextureFormat = TextureFormat::Rgba8Unorm;

const PROGRAM: &str = "
struct Plant { center: vec2<f32>, size: vec2<f32> }
@group(0) @binding(0) var<storage, read> plants: array<Plant>;
@vertex fn vs_main(@location(0) at: vec2<f32>, @location(1) bend: f32,
                   @builtin(instance_index) n: u32) -> @builtin(position) vec4<f32> {
    return vec4(plants[n].center + (at + vec2(bend * 0.2, 0.0)) * plants[n].size, 0.0, 1.0);
}
";

fn program(shade: usize) -> RecordProgram {
    // Some arithmetic, so that there is something to compile.
    let steps: String = (0..40)
        .map(|i| format!("c = fract(sin(c * {i}.5 + vec3({shade}.0)) * 43.7);\n"))
        .collect();
    RecordProgram {
        vertex_buffers: vec![VertexLayout::packed(&[
            VertexFormat::Float32x2,
            VertexFormat::Float32,
        ])],
        ..RecordProgram::wgsl(
            format!(
                "{PROGRAM}
                @fragment fn fs_main(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {{
                    var c = at.xyz;
                    {steps}
                    return vec4(c, 1.0);
                }}"
            ),
            RecordVertices::Model,
        )
    }
}

/// A fan of `n` triangles.
fn fan(n: u32) -> (Vec<u8>, Vec<u32>) {
    let mut vertices = vec![[0.0f32, 0.0, 0.5]];
    vertices.extend((0..n).map(|i| {
        let (y, x) = (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos();
        [x, y, y.max(0.0)]
    }));
    let bytes = vertices.as_flattened().iter();
    let indices = (0..n).flat_map(|i| [0, i + 1, (i + 1) % n + 1]);
    (
        bytes.flat_map(|v| v.to_ne_bytes()).collect(),
        indices.collect(),
    )
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let gpu = Gpu::headless().expect("GPU");
    let mut renderer = RecordRenderer::new(&gpu);
    let id = renderer.add_program(&gpu, program(0)).expect("program");
    let mut models = ModelBuffer::new(&gpu, 12).expect("models");
    let kinds: Vec<ModelId> = (0..MODELS)
        .map(|i| {
            let (vertices, indices) = fan(4 + i);
            models.add(&gpu, &vertices, &indices).expect("model")
        })
        .collect();
    let records: Vec<u8> = (0..INSTANCES)
        .flat_map(|i| {
            let at = |n: u32| n as f32 / 16.0 - 1.0;
            [at(i % 32), at(i / 32), 0.02, 0.02]
        })
        .flat_map(f32::to_ne_bytes)
        .collect();
    let mut batch = renderer.batch(&gpu, 16).expect("batch");
    batch.write(&gpu, &records).expect("records");

    let each = INSTANCES / MODELS;
    let grouped: Vec<ModelRange> = (0..)
        .zip(&kinds)
        .map(|(i, model)| model.instances(i * each..(i + 1) * each))
        .collect();
    let single: Vec<ModelRange> = (0..INSTANCES)
        .map(|i| kinds[(i % MODELS) as usize].instances(i..i + 1))
        .collect();
    let one = |ranges| RecordDraw::models(id, &batch, models.draws(ranges));
    let ways = [
        ("grouped", vec![one(&grouped)]),
        ("single", vec![one(&single)]),
        ("sorted", single.chunks(1).map(one).collect()),
    ];

    let usage = TextureUsages::RENDER_ATTACHMENT;
    let target =
        quasar_frame::texture_2d(&gpu.device, "target", 256, 256, COLOR, usage).expect("target");
    let pass = RecordPass {
        label: "models".into(),
        targets: vec![PassTarget {
            view: target.create_view(&Default::default()),
            format: COLOR,
            clear: Some([0.0; 4]),
        }],
        depth: None,
    };
    let requests = |renderer: &mut RecordRenderer| -> Vec<PipelineRequest> {
        let programs = (1..=PIPELINES).map(program).collect();
        let programs = renderer.add_programs(&gpu, programs).expect("programs");
        let request = |program| PipelineRequest {
            program,
            formats: PassFormats {
                colors: vec![COLOR],
                depth: None,
                samples: 1,
            },
            layouts: Vec::new(),
        };
        programs.into_iter().map(request).collect()
    };

    let mut measure = || {
        let mut metrics = Vec::new();
        for (way, draws) in &ways {
            let mut samples = Vec::new();
            let mut stats = RecordStats::default();
            for frame in 0..60 {
                let mut encoder = gpu.encoder("frame");
                let started = Instant::now();
                // What the game waits for: recording, and turning it into
                // the device's commands.
                stats = renderer
                    .encode(&gpu, &mut encoder, &pass, draws)
                    .expect("pass");
                let commands = encoder.finish();
                if frame >= 10 {
                    samples.push(started.elapsed().as_secs_f64() * 1e6);
                }
                gpu.queue.submit([commands]);
                gpu.wait().expect("wait");
            }
            assert_eq!(stats.records, INSTANCES as usize);
            let frame = median(samples);
            let (count, time, per_draw, target) = match *way {
                "grouped" => ("grouped_draws", "grouped_us", "grouped_us_per_draw", 400.0),
                "single" => ("single_draws", "single_us", "single_us_per_draw", 800.0),
                _ => ("sorted_draws", "sorted_us", "sorted_us_per_draw", 1_000.0),
            };
            metrics.push(Metric::exact(count, stats.draws as f64, None));
            metrics.push(Metric::timed(time, frame, Some(target)));
            metrics.push(Metric::timed(per_draw, frame / stats.draws as f64, None));
        }
        let mut fresh = RecordRenderer::new(&gpu);
        let list = requests(&mut fresh);
        let started = Instant::now();
        for request in &list {
            fresh
                .warm_up(&gpu, request.program, &request.formats, &[])
                .expect("pipeline");
        }
        let one_by_one = started.elapsed().as_secs_f64() * 1e6;
        let mut fresh = RecordRenderer::new(&gpu);
        let list = requests(&mut fresh);
        let started = Instant::now();
        fresh.warm_up_all(&gpu, &list).expect("pipelines");
        let together = started.elapsed().as_secs_f64() * 1e6;
        metrics.push(Metric::timed("pipelines_one_by_one_us", one_by_one, None));
        metrics.push(Metric::timed("pipelines_together_us", together, None));
        metrics
    };
    let report = MicroGate::default().run(check, &mut measure);
    let release = (!cfg!(debug_assertions)).to_string();
    println!("{}", report.to_json(&[("release", release)]));
    if check && !report.report_misses() {
        std::process::exit(1);
    }
}
