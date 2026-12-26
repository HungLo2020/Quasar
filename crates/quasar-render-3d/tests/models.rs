//! `RecordRenderer` with indexed models in a game's own vertex format.
use quasar_frame::Gpu;
use quasar_render_3d::*;
use vulkanic_gal::*;

const SIZE: u32 = 64;
const COLOR: TextureFormat = TextureFormat::Rgba8Unorm;
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const NOTHING: [u8; 4] = [0; 4];

/// A record places a model: centre, size, colour. A vertex is a position
/// and `bend`, a value of the game's own that leans the model to the right.
const FOLIAGE: &str = r#"
struct Plant { center: vec2<f32>, size: vec2<f32>, color: vec4<f32> }
@group(0) @binding(0) var<storage, read> plants: array<Plant>;
@group(0) @binding(1) var<uniform> wind: vec4<f32>;
struct Out { @builtin(position) position: vec4<f32>, @location(0) color: vec4<f32> }
fn place(plant: u32, at: vec2<f32>, bend: f32) -> Out {
    let p = plants[plant];
    let leaned = at + vec2(bend * wind.x, 0.0);
    return Out(vec4(p.center + leaned * p.size, 0.0, 1.0), p.color);
}
@fragment fn fs_main(in: Out) -> @location(0) vec4<f32> { return in.color; }
"#;
/// Vertices through a vertex layout.
const BY_LAYOUT: &str = r#"
@vertex fn vs_main(@location(0) at: vec2<f32>, @location(1) bend: f32, @builtin(instance_index) n: u32) -> Out {
    return place(n, at, bend);
}"#;
/// The same vertices out of a storage buffer.
const BY_STORAGE: &str = r#"
@group(1) @binding(0) var<storage, read> vertices: array<array<f32, 3>>;
@vertex fn vs_main(@builtin(vertex_index) v: u32, @builtin(instance_index) n: u32) -> Out {
    return place(n, vec2(vertices[v][0], vertices[v][1]), vertices[v][2]);
}"#;
/// A plain record: a square, no model.
const SQUARE: &str = r#"
@vertex fn vs_main(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Out {
    var corners = array(vec2(-1., -1.), vec2(1., -1.), vec2(1., 1.), vec2(-1., -1.), vec2(1., 1.), vec2(-1., 1.));
    return place(n, corners[i], 0.0);
}"#;

fn layout() -> VertexLayout {
    VertexLayout::packed(&[VertexFormat::Float32x2, VertexFormat::Float32])
}

fn by_layout() -> RecordProgram {
    RecordProgram {
        vertex_buffers: vec![layout()],
        ..RecordProgram::wgsl(format!("{FOLIAGE}{BY_LAYOUT}"), RecordVertices::Model)
    }
}

fn bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

fn record(center: [f32; 2], size: f32, color: [u8; 4]) -> [f32; 8] {
    let [r, g, b, a] = color.map(|c| f32::from(c) / 255.0);
    [center[0], center[1], size, size, r, g, b, a]
}

/// A square of four shared corners, two triangles. The top bends.
fn square() -> (Vec<u8>, Vec<u32>) {
    let corners = [[-1., -1., 0.], [1., -1., 0.], [1., 1., 1.], [-1., 1., 1.]];
    (bytes(corners.as_flattened()), vec![0, 1, 2, 0, 2, 3])
}

/// A square cut into a fan of `n` slices around its middle.
fn fan(n: u32) -> (Vec<u8>, Vec<u32>) {
    let mut corners = vec![[0.0, 0.0, 0.5]];
    corners.extend((0..n).map(|i| {
        let (y, x) = (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos();
        let reach = x.abs().max(y.abs());
        [x / reach, y / reach, (y / reach + 1.0) / 2.0]
    }));
    let indices = (0..n).flat_map(|i| [0, i + 1, (i + 1) % n + 1]).collect();
    (bytes(corners.as_flattened()), indices)
}

struct Screen(Texture);

impl Screen {
    fn new(gpu: &Gpu) -> Self {
        let usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC;
        Self(quasar_frame::texture_2d(&gpu.device, "screen", SIZE, SIZE, COLOR, usage).unwrap())
    }
    fn draw(
        &self,
        gpu: &Gpu,
        renderer: &mut RecordRenderer,
        draws: &[RecordDraw],
    ) -> (Vec<u8>, RecordStats) {
        let pass = RecordPass {
            label: "models".into(),
            targets: vec![PassTarget {
                view: self.0.create_view(&Default::default()),
                format: COLOR,
                clear: Some([0.0; 4]),
            }],
            depth: None,
        };
        let (commands, stats) = renderer.prepare(gpu, &pass, draws).unwrap();
        gpu.queue.submit([commands]);
        (quasar_frame::read_rgba(gpu, &self.0).unwrap(), stats)
    }
}

/// The pixel at a place in clip space.
fn pixel(image: &[u8], x: f32, y: f32) -> [u8; 4] {
    let at = |v: f32| ((v + 1.0) / 2.0 * SIZE as f32) as usize;
    let i = (at(-y) * SIZE as usize + at(x)) * 4;
    image[i..i + 4].try_into().unwrap()
}

fn formats() -> PassFormats {
    PassFormats {
        colors: vec![COLOR],
        depth: None,
        samples: 1,
    }
}

fn storage_group(gpu: &Gpu, buffer: &Buffer) -> (BindGroupLayout, BindGroup) {
    let layout = gpu
        .device
        .create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
    let group = gpu.device.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &quasar_frame::bind_entries([(0, buffer.as_entire_binding())]),
    });
    (layout, group)
}

#[test]
#[ignore = "requires Vulkan"]
fn models_of_any_size_share_a_program_and_a_pipeline() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let screen = Screen::new(&gpu);
    let mut batch = renderer.batch(&gpu, 32).unwrap();
    let places = [
        record([-0.5, 0.5], 0.25, RED),
        record([0.5, 0.5], 0.25, GREEN),
        record([-0.5, -0.5], 0.25, BLUE),
        record([0.5, -0.5], 0.25, RED),
    ];
    batch.write(&gpu, &bytes(places.as_flattened())).unwrap();
    let mut models = ModelBuffer::new(&gpu, 12).unwrap();
    let add = |models: &mut ModelBuffer, (vertices, indices): (Vec<u8>, Vec<u32>)| {
        models.add(&gpu, &vertices, &indices).unwrap()
    };
    let small = add(&mut models, square());
    let large = add(&mut models, fan(40));
    assert_eq!((small.index_count(), large.index_count()), (6, 120));
    // Two instances of one, then one of the other, and the fourth record
    // stays unused.
    let ranges = [small.instances(0..2), large.instances(2..3)];

    let program = renderer.add_program(&gpu, by_layout()).unwrap();
    let draw = RecordDraw::models(program, &batch, models.draws(&ranges));
    let (image, stats) = screen.draw(&gpu, &mut renderer, std::slice::from_ref(&draw));
    assert_eq!(stats.pipelines_created, 1);
    assert_eq!((stats.draws, stats.records), (2, 3));
    assert_eq!(pixel(&image, -0.5, 0.5), RED);
    assert_eq!(pixel(&image, 0.5, 0.5), GREEN);
    assert_eq!(pixel(&image, -0.5, -0.5), BLUE);
    assert_eq!(pixel(&image, -0.7, -0.7), BLUE);
    assert_eq!(pixel(&image, 0.5, -0.5), NOTHING);
    assert_eq!(pixel(&image, 0.0, 0.0), NOTHING);

    // The draw's records and the batch's length bound every range.
    let one = RecordDraw {
        records: 1..2,
        ..draw.clone()
    };
    let (image, stats) = screen.draw(&gpu, &mut renderer, &[one]);
    assert_eq!((stats.draws, stats.records), (1, 1));
    assert_eq!(pixel(&image, -0.5, 0.5), NOTHING);
    assert_eq!(pixel(&image, 0.5, 0.5), GREEN);
    let all = [small.instances(3..u32::MAX), large.instances(9..12)];
    let (image, stats) = screen.draw(
        &gpu,
        &mut renderer,
        &[RecordDraw::models(program, &batch, models.draws(&all))],
    );
    assert_eq!((stats.draws, stats.records), (1, 1));
    assert_eq!(pixel(&image, 0.5, -0.5), RED);

    // The extra value per vertex moves the top of the model only.
    batch.set_uniform(&gpu, &bytes(&[0.8, 0., 0., 0.])).unwrap();
    let bent = RecordDraw::models(program, &batch, models.draws(&ranges));
    let (image, stats) = screen.draw(&gpu, &mut renderer, &[bent]);
    assert_eq!(stats.pipelines_created, 0);
    assert_eq!(pixel(&image, 0.8, 0.7), GREEN);
    assert_eq!(pixel(&image, 0.3, 0.7), NOTHING);
    assert_eq!(pixel(&image, 0.3, 0.3), GREEN);

    // Vertices read from a storage buffer make the same picture.
    let source = format!("{FOLIAGE}{BY_STORAGE}");
    let program = RecordProgram::wgsl(source, RecordVertices::Model);
    let program = renderer.add_program(&gpu, program).unwrap();
    let groups = [storage_group(&gpu, models.vertex_buffer())];
    let draw = RecordDraw {
        bind_groups: &groups,
        ..RecordDraw::models(
            program,
            &batch,
            ModelDraws {
                vertices: &[],
                ..models.draws(&ranges)
            },
        )
    };
    let (stored, stats) = screen.draw(&gpu, &mut renderer, &[draw]);
    assert_eq!(stats.records, 3);
    assert!(stored == image);
}

#[test]
#[ignore = "requires Vulkan"]
fn models_and_records_draw_in_the_order_given() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let screen = Screen::new(&gpu);
    // Half see-through, so every order has its own colour.
    let blend = vec![Some(BlendState::ALPHA_BLENDING)];
    let model = RecordProgram {
        blend: blend.clone(),
        ..by_layout()
    };
    let stored = RecordProgram {
        blend: blend.clone(),
        ..RecordProgram::wgsl(format!("{FOLIAGE}{BY_STORAGE}"), RecordVertices::Model)
    };
    let sprite = RecordProgram {
        blend,
        ..RecordProgram::wgsl(format!("{FOLIAGE}{SQUARE}"), RecordVertices::Instanced(6))
    };
    let programs = renderer
        .add_programs(&gpu, vec![model, stored, sprite])
        .unwrap();
    let mut models = ModelBuffer::new(&gpu, 12).unwrap();
    let (vertices, indices) = square();
    let small = models.add(&gpu, &vertices, &indices).unwrap();
    let (vertices, indices) = fan(9);
    let large = models.add(&gpu, &vertices, &indices).unwrap();
    let mut batch = renderer.batch(&gpu, 32).unwrap();
    let colors = [
        [255, 0, 0, 128],
        [0, 255, 0, 128],
        [0, 0, 255, 128],
        [255, 255, 255, 128],
    ];
    let records = colors.map(|color| record([0.0, 0.0], 1.0, color));
    batch.write(&gpu, &bytes(records.as_flattened())).unwrap();
    let groups = [storage_group(&gpu, models.vertex_buffer())];
    let pieces = [
        [small.instances(0..1)],
        [large.instances(1..2)],
        [small.instances(3..4)],
    ];
    let steps = [
        RecordDraw::models(programs[0], &batch, models.draws(&pieces[0])),
        RecordDraw {
            bind_groups: &groups,
            ..RecordDraw::models(
                programs[1],
                &batch,
                ModelDraws {
                    vertices: &[],
                    ..models.draws(&pieces[1])
                },
            )
        },
        RecordDraw {
            records: 2..3,
            ..RecordDraw::new(programs[2], &batch)
        },
        RecordDraw::models(programs[0], &batch, models.draws(&pieces[2])),
    ];
    let orders = [
        [0, 1, 2, 3],
        [3, 2, 1, 0],
        [2, 0, 3, 1],
        [1, 3, 0, 2],
        [1, 0, 1, 0],
        [2, 1, 2, 1],
    ];
    for order in orders {
        let draws = order.map(|i: usize| steps[i].clone());
        let (image, stats) = screen.draw(&gpu, &mut renderer, &draws);
        assert_eq!(stats.draws, 4);
        let mut expected = [0.0f32; 3];
        for i in order {
            let alpha = 128.0 / 255.0;
            for (channel, color) in expected.iter_mut().zip(colors[i]) {
                *channel = (*channel * (1.0 - alpha) + f32::from(color) * alpha).round();
            }
        }
        let got = pixel(&image, 0.1, 0.2);
        for (channel, expected) in got.iter().zip(expected) {
            assert!(
                (f32::from(*channel) - expected).abs() <= 2.0,
                "{order:?}: {got:?}, expected {expected:?}"
            );
        }
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn a_model_buffer_grows_and_reuses_room() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let program = renderer.add_program(&gpu, by_layout()).unwrap();
    let screen = Screen::new(&gpu);
    let mut batch = renderer.batch(&gpu, 32).unwrap();
    let grid = |i: u32| [(i % 8) as f32 * 0.25 - 0.875, (i / 8) as f32 * 0.25 - 0.875];
    let records: Vec<_> = (0..64).map(|i| record(grid(i), 0.1, GREEN)).collect();
    batch.write(&gpu, &bytes(records.as_flattened())).unwrap();

    assert!(ModelBuffer::new(&gpu, 6).is_err());
    let mut models = ModelBuffer::with_capacity(&gpu, 12, 4, 6).unwrap();
    assert!(models.add(&gpu, &[0; 13], &[0]).is_err());
    assert!(models.add(&gpu, &[0; 12], &[]).is_err());
    assert!(models.add(&gpu, &[0; 12], &[1]).is_err());
    assert_eq!((models.len(), models.generation()), (0, 0));
    let mut held: Vec<_> = (0..64)
        .map(|i| {
            let (vertices, indices) = if i % 2 == 0 { square() } else { fan(4 + i) };
            models.add(&gpu, &vertices, &indices).unwrap()
        })
        .collect();
    let generation = models.generation();
    assert!(generation > 0);
    let full = |models: &ModelBuffer, renderer: &mut RecordRenderer, held: &[ModelId]| {
        let ranges: Vec<_> = (0..)
            .zip(held)
            .map(|(i, m)| m.instances(i..i + 1))
            .collect();
        let draw = RecordDraw::models(program, &batch, models.draws(&ranges));
        let (image, stats) = screen.draw(&gpu, renderer, &[draw]);
        assert_eq!(stats.draws, 64);
        for i in 0..64 {
            let [x, y] = grid(i);
            assert_eq!(pixel(&image, x, y), GREEN, "model {i}");
            assert_eq!(pixel(&image, x + 0.06, y - 0.06), GREEN, "model {i}");
        }
    };
    full(&models, &mut renderer, &held);

    // Later models take the room of removed ones; the others stay.
    for i in (1..64).step_by(2) {
        assert!(models.remove(held[i]));
        assert!(!models.remove(held[i]));
        let (vertices, indices) = fan(4 + i as u32);
        held[i] = models.add(&gpu, &vertices, &indices).unwrap();
    }
    assert_eq!((models.len(), models.generation()), (64, generation));
    full(&models, &mut renderer, &held);
    // Part of a model: one slice of a fan.
    let slice = [held[1].part(0..3, 0..1), held[1].part(900..999, 0..1)];
    let draw = RecordDraw::models(program, &batch, models.draws(&slice));
    assert_eq!(screen.draw(&gpu, &mut renderer, &[draw]).1.draws, 1);
}

#[test]
#[ignore = "requires Vulkan"]
fn mistakes_are_errors_and_leave_the_encoder_usable() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let model = renderer.add_program(&gpu, by_layout()).unwrap();
    let sprite = RecordProgram::wgsl(format!("{FOLIAGE}{SQUARE}"), RecordVertices::Instanced(6));
    let mut wrong = sprite.clone();
    wrong.vertex_buffers.push(layout());
    assert!(renderer.add_program(&gpu, wrong).is_err());
    let mut wrong = by_layout();
    wrong.topology = PrimitiveTopology::TriangleStrip;
    assert!(renderer.add_program(&gpu, wrong).is_err());
    let sprite = renderer.add_program(&gpu, sprite).unwrap();
    // Reads a second buffer that advances per instance.
    let source = format!(
        "{FOLIAGE}
        @vertex fn vs_main(@location(0) at: vec2<f32>, @location(1) bend: f32, @location(2) lift: f32,
                           @builtin(instance_index) n: u32) -> Out {{
            return place(n, at + vec2(0.0, lift), bend);
        }}"
    );
    let lifted = RecordProgram {
        vertex_buffers: vec![
            layout(),
            VertexLayout {
                stride: 4,
                step: VertexStepMode::Instance,
                attributes: vec![VertexAttribute {
                    format: VertexFormat::Float32,
                    offset: 0,
                    shader_location: 2,
                }],
            },
        ],
        ..RecordProgram::wgsl(source, RecordVertices::Model)
    };
    let lifted = renderer.add_program(&gpu, lifted).unwrap();

    let mut batch = renderer.batch(&gpu, 32).unwrap();
    let records = [record([0.0, 0.0], 1.0, RED); 3];
    batch.write(&gpu, &bytes(records.as_flattened())).unwrap();
    let mut models = ModelBuffer::new(&gpu, 12).unwrap();
    let (vertices, indices) = square();
    let square = models.add(&gpu, &vertices, &indices).unwrap();
    let ranges = [square.instances(0..3)];
    let outside = [ModelRange {
        indices: 0..u32::MAX,
        ..ranges[0].clone()
    }];
    let lifts = |count: u64| {
        gpu.device.create_buffer(&BufferDescriptor {
            label: None,
            size: count * 4,
            usage: BufferUsages::VERTEX,
            mapped_at_creation: false,
        })
    };
    let two = |count| [models.vertex_buffer().clone(), lifts(count)];
    let (short, enough) = (two(2), two(3));
    let with = |vertices| ModelDraws {
        vertices,
        ..models.draws(&ranges)
    };
    let bad = [
        ("models", RecordDraw::new(model, &batch)),
        (
            "Model program",
            RecordDraw::models(sprite, &batch, models.draws(&ranges)),
        ),
        (
            "outside",
            RecordDraw::models(model, &batch, models.draws(&outside)),
        ),
        (
            "vertex buffers",
            RecordDraw::models(model, &batch, with(&[])),
        ),
        (
            "too short",
            RecordDraw::models(lifted, &batch, with(&short)),
        ),
        (
            "usages",
            RecordDraw::models(
                model,
                &batch,
                ModelDraws {
                    indices: Some(models.vertex_buffer()),
                    ..models.draws(&ranges)
                },
            ),
        ),
    ];
    let target = Screen::new(&gpu);
    let pass = RecordPass {
        label: "mistakes".into(),
        targets: vec![PassTarget {
            view: target.0.create_view(&Default::default()),
            format: COLOR,
            clear: Some([0.0; 4]),
        }],
        depth: None,
    };
    let commands = quasar_frame::validation_scope(&gpu, || {
        let mut encoder = gpu.encoder("mistakes");
        for (says, draw) in &bad {
            let result = renderer.encode(&gpu, &mut encoder, &pass, std::slice::from_ref(draw));
            let message = result.expect_err(says).to_string();
            assert!(message.contains(says), "{says}: {message}");
        }
        let good = [RecordDraw::models(lifted, &batch, with(&enough))];
        renderer.encode(&gpu, &mut encoder, &pass, &good).unwrap();
        encoder.finish()
    })
    .unwrap();
    gpu.queue.submit([commands]);
    let image = quasar_frame::read_rgba(&gpu, &target.0).unwrap();
    assert_eq!(pixel(&image, 0.0, 0.0), RED);
}

#[test]
#[ignore = "requires Vulkan"]
fn pipelines_are_made_ahead_on_every_processor() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let shade = |i: u32| {
        let entry = format!(
            "@fragment fn fs_shade(in: Out) -> @location(0) vec4<f32> {{ return vec4(0.0, {i}.0 / 255.0, 0.0, 1.0); }}"
        );
        RecordProgram {
            fragment_entry: Some("fs_shade".into()),
            vertex_buffers: vec![layout()],
            ..RecordProgram::wgsl(
                format!("{FOLIAGE}{BY_LAYOUT}{entry}"),
                RecordVertices::Model,
            )
        }
    };
    let mut broken = shade(0);
    broken.source = ProgramSource::Wgsl("not a shader".into());
    assert!(
        renderer
            .add_programs(&gpu, vec![shade(1), broken, shade(2)])
            .is_err()
    );
    let programs = renderer
        .add_programs(&gpu, (0..24).map(shade).collect())
        .unwrap();
    // This one compiles, but its pipeline names an entry it does not have.
    let mut nameless = shade(0);
    nameless.fragment_entry = Some("fs_missing".into());
    let nameless = renderer.add_program(&gpu, nameless).unwrap();
    let request = |&program: &RecordProgramId| PipelineRequest::new(program, formats());
    let mut requests: Vec<_> = programs.iter().map(request).collect();
    requests.insert(5, request(&nameless));
    requests.push(request(&programs[3]));
    assert!(renderer.warm_up_all(&gpu, &requests).is_err());
    requests.retain(|r| r.program != nameless);
    assert_eq!(renderer.warm_up_all(&gpu, &requests).unwrap(), 0);
    let two_targets = PipelineRequest {
        formats: PassFormats {
            samples: 4,
            ..formats()
        },
        ..requests[0].clone()
    };
    let more = [two_targets.clone(), two_targets];
    assert_eq!(renderer.warm_up_all(&gpu, &more).unwrap(), 1);
    renderer.remove_program(nameless);
    assert!(renderer.warm_up_all(&gpu, &[request(&nameless)]).is_err());

    // Each request got its own program's pipeline.
    let mut models = ModelBuffer::new(&gpu, 12).unwrap();
    let (vertices, indices) = square();
    let ranges = [models
        .add(&gpu, &vertices, &indices)
        .unwrap()
        .instances(0..1)];
    let mut batch = renderer.batch(&gpu, 32).unwrap();
    batch
        .write(&gpu, &bytes(&record([0.0, 0.0], 1.0, RED)))
        .unwrap();
    let screen = Screen::new(&gpu);
    for (i, &program) in programs.iter().enumerate() {
        let draw = RecordDraw::models(program, &batch, models.draws(&ranges));
        let (image, stats) = screen.draw(&gpu, &mut renderer, &[draw]);
        assert_eq!(stats.pipelines_created, 0);
        assert_eq!(pixel(&image, 0.0, 0.0), [0, i as u8, 0, 255]);
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn compiled_pipelines_are_kept_for_the_next_run() {
    let gpu = Gpu::headless().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path().join("cache");
    let supported = gpu.device.features().contains(Features::PIPELINE_CACHE);
    let Some(cache) = gpu.load_pipeline_cache(&directory).unwrap() else {
        assert!(!supported);
        return;
    };
    assert!(supported);
    let make = |cache: &PipelineCache| {
        let mut renderer = RecordRenderer::new(&gpu);
        renderer.set_pipeline_cache(Some(cache.clone()));
        let program = renderer.add_program(&gpu, by_layout()).unwrap();
        assert!(renderer.warm_up(&gpu, program, &formats(), &[]).unwrap());
    };
    make(&cache);
    assert!(gpu.save_pipeline_cache(&cache, &directory).unwrap());
    let files: Vec<_> = std::fs::read_dir(&directory).unwrap().collect();
    assert_eq!(files.len(), 1);
    let file = files[0].as_ref().unwrap().path();
    let again = gpu.load_pipeline_cache(&directory).unwrap().unwrap();
    // Software drivers may keep nothing in it, so compare, not measure.
    assert_eq!(again.get_data(), cache.get_data());
    make(&again);
    assert!(!gpu.save_pipeline_cache(&cache, &directory).unwrap());

    // A damaged file is ignored, and replaced by the next save.
    let mut damaged = std::fs::read(&file).unwrap();
    let middle = damaged.len() / 2;
    damaged[middle] ^= 0xff;
    std::fs::write(&file, damaged).unwrap();
    let fresh = gpu.load_pipeline_cache(&directory).unwrap().unwrap();
    make(&fresh);
    assert!(gpu.save_pipeline_cache(&fresh, &directory).unwrap());
}

#[test]
#[ignore = "requires Vulkan"]
fn a_kept_cache_saves_itself() {
    let directory = tempfile::tempdir().unwrap();
    let directory = directory.path().join("cache");
    let run = || {
        let gpu = Gpu::headless().unwrap();
        // Also for a handle that is older, on another thread.
        let other = gpu.clone();
        if !gpu.keep_pipelines(&directory).unwrap() {
            assert!(!gpu.device.features().contains(Features::PIPELINE_CACHE));
            assert!(gpu.pipeline_cache().is_none());
            return None;
        }
        let before = gpu.pipeline_cache().unwrap().get_data();
        // Neither the renderer nor the test hands a cache around.
        let mut renderer = RecordRenderer::new(&gpu);
        let program = renderer.add_program(&gpu, by_layout()).unwrap();
        let mut warm = |gpu| renderer.warm_up(gpu, program, &formats(), &[]).unwrap();
        assert!(std::thread::scope(|s| s
            .spawn(|| warm(&other))
            .join()
            .unwrap()));
        Some((before, gpu.pipeline_cache().unwrap().get_data()))
    };
    let Some((_, made)) = run() else { return };
    let files: Vec<_> = std::fs::read_dir(&directory).unwrap().collect();
    assert_eq!(files.len(), 1, "written when the device went");
    let (found, _) = run().unwrap();
    assert_eq!(found, made, "the next run starts with all of them");
}

#[test]
#[ignore = "requires Vulkan"]
fn kept_pipelines_can_be_written_at_once() {
    let directory = tempfile::tempdir().unwrap();
    let gpu = Gpu::headless().unwrap();
    assert!(!gpu.save_kept_pipelines().unwrap());
    if !gpu.keep_pipelines(directory.path()).unwrap() {
        return;
    }
    let mut renderer = RecordRenderer::new(&gpu);
    let program = renderer.add_program(&gpu, by_layout()).unwrap();
    renderer.warm_up(&gpu, program, &formats(), &[]).unwrap();
    let others = [(); 4].map(|_| gpu.clone());
    let written = std::thread::scope(|s| {
        let saves = others
            .each_ref()
            .map(|gpu| s.spawn(|| gpu.save_kept_pipelines()));
        saves.map(|save| usize::from(save.join().unwrap().unwrap()))
    });
    assert_eq!(written.iter().sum::<usize>(), 1);
    let files: Vec<_> = std::fs::read_dir(directory.path()).unwrap().collect();
    assert_eq!(files.len(), 1);
}

/// Frames that are made before the ones before them are drawn, as with a submit
/// thread.
#[test]
#[ignore = "requires Vulkan"]
fn models_can_be_made_on_one_thread_and_drawn_on_another() {
    struct Frame {
        changes: ModelChanges,
        ranges: Vec<ModelRange>,
        places: Vec<usize>,
    }
    const WAITING: usize = 6;
    const COUNT: usize = 40;
    let gpu = Gpu::headless().unwrap();
    let screen = Screen::new(&gpu);
    let mut renderer = RecordRenderer::new(&gpu);
    let program = RecordProgram::wgsl(format!("{FOLIAGE}{BY_STORAGE}"), RecordVertices::Model);
    let program = renderer.add_program(&gpu, program).unwrap();
    let mut batch = renderer.batch(&gpu, 32).unwrap();
    let whole = record([0.0, 0.0], 1.0, GREEN);
    batch.write(&gpu, &bytes(&whole)).unwrap();

    // Each model fills one cell of 4 x 4, and is the only one of its size.
    let cell = |place: usize| {
        [
            (place % 4) as f32 * 0.5 - 0.75,
            (place / 4) as f32 * 0.5 - 0.75,
        ]
    };
    let model = move |place: usize, indexed: bool| {
        let (corners, indices) = square();
        let at = |i: usize| {
            let corner = corners[i * 12..][..12].as_chunks::<4>().0;
            let corner = [corner[0], corner[1]].map(f32::from_ne_bytes);
            let [x, y] = cell(place);
            [x + corner[0] * 0.2, y + corner[1] * 0.2, 0.0]
        };
        if indexed {
            let corners = [0, 1, 2, 3].map(at);
            (bytes(corners.as_flattened()), indices)
        } else {
            let all: Vec<_> = indices.iter().map(|&i| at(i as usize)).collect();
            (bytes(all.as_flattened()), Vec::new())
        }
    };
    for (indexed, split) in [(true, true), (false, true), (true, false), (false, false)] {
        // Room for four models, so later ones make them grow.
        let models = match indexed {
            true => ModelBuffer::with_capacity(&gpu, 12, 16, 24),
            false => ModelBuffer::without_indices(&gpu, 12, 24),
        };
        let mut models = models.unwrap();
        let (vertices, indices) = model(0, indexed);
        let (mut placer, mut placed, first);
        if split {
            first = models.add(&gpu, &vertices, &indices).unwrap();
            (placer, placed) = models.split();
        } else {
            // The device comes with the first frame.
            (placer, placed) = match indexed {
                true => ModelPlacer::new(12).unwrap(),
                false => ModelPlacer::without_indices(12).unwrap(),
            };
            first = placer.add(vertices.clone(), &indices).unwrap();
        }
        assert_eq!(first.index_count(), indices.len() as u32);
        let wrong = if indexed { &[][..] } else { &[0, 1, 2] };
        assert!(placer.add(vertices, wrong).is_err());

        let (sender, frames) = std::sync::mpsc::sync_channel::<Frame>(WAITING);
        let maker = std::thread::spawn(move || {
            let mut held = std::collections::VecDeque::from([(0, first)]);
            for i in 1..=COUNT {
                // Two go and up to three come, so the room of old ones is
                // taken while frames that show them still wait.
                let most = if i > COUNT / 2 { 7 } else { 3 };
                while held.len() + 2 > most {
                    assert!(placer.remove(held.pop_front().unwrap().1));
                }
                let next = held.back().unwrap().0 + 1;
                for place in next..next + 2 {
                    let (vertices, indices) = model(place % 16, indexed);
                    held.push_back((place, placer.add(vertices, &indices).unwrap()));
                }
                let frame = Frame {
                    changes: placer.changes(),
                    ranges: held.iter().map(|(_, m)| m.instances(0..1)).collect(),
                    places: held.iter().map(|(place, _)| place % 16).collect(),
                };
                sender.send(frame).unwrap();
            }
            placer.len()
        });
        // Until the queue is full, nothing is drawn.
        std::thread::sleep(std::time::Duration::from_millis(100));
        for (i, frame) in frames.iter().enumerate() {
            // Some frames never get there.
            if i % 7 == 3 {
                continue;
            }
            placed.apply(&gpu, frame.changes).unwrap();
            let groups = [storage_group(&gpu, placed.vertex_buffer())];
            let draw = RecordDraw {
                bind_groups: &groups,
                ..RecordDraw::models(
                    program,
                    &batch,
                    ModelDraws {
                        vertices: &[],
                        ..placed.draws(&frame.ranges)
                    },
                )
            };
            let (image, stats) = screen.draw(&gpu, &mut renderer, &[draw]);
            assert_eq!(stats.draws, frame.ranges.len());
            for place in 0..16 {
                let [x, y] = cell(place);
                let expected = match frame.places.contains(&place) {
                    true => GREEN,
                    false => NOTHING,
                };
                assert_eq!(pixel(&image, x, y), expected, "frame {i}, place {place}");
            }
        }
        assert_eq!(maker.join().unwrap(), 7);
        assert_eq!(placed.index_buffer().is_some(), indexed);
        let (grew, vertices) = match (split, indexed) {
            (true, true) => (1, 2 * 16),
            (true, false) => (1, 2 * 24),
            // It has more room to begin with.
            (false, _) => (0, 1024),
        };
        assert_eq!(placed.generation(), grew);
        assert_eq!(placed.vertex_buffer().size(), 12 * vertices);
    }
}

/// The buffers are made for all that is there when the device is, also when
/// that is nothing.
#[test]
#[ignore = "requires Vulkan"]
fn models_placed_without_a_device_get_buffers_that_fit() {
    assert!(ModelPlacer::new(6).is_err());
    let gpu = Gpu::headless().unwrap();
    let room = |placed: &PlacedModels| {
        let indices = placed.index_buffer().unwrap().size() / 4;
        (placed.vertex_buffer().size() / 12, indices)
    };
    let (mut placer, mut placed) = ModelPlacer::new(12).unwrap();
    let nothing = placer.changes();
    let large = placer.add(vec![0; 12 * 3000], &[2999; 6000]).unwrap();
    let one = placer.changes();
    placed.apply(&gpu, nothing).unwrap();
    assert_eq!(room(&placed), (1024, 4096));
    assert_eq!(placed.generation(), 0);
    placed.apply(&gpu, one).unwrap();
    assert_eq!(room(&placed), (3000, 8192));
    assert_eq!(placed.generation(), 1);
    assert_eq!(large.instances(0..1).indices, 0..6000);

    let (mut placer, mut placed) = ModelPlacer::new(12).unwrap();
    placer.add(vec![0; 12 * 3000], &[0; 3]).unwrap();
    // Refused where it is added, not when the frame is drawn.
    assert!(placer.add(vec![0; 257 << 20], &[0; 3]).is_err());
    placed.apply(&gpu, placer.changes()).unwrap();
    assert_eq!(room(&placed), (3000, 4096));
    assert_eq!(placed.generation(), 0, "made once, large enough");
}

#[test]
#[should_panic(expected = "PlacedModels::apply")]
fn models_have_no_buffers_before_the_first_frame() {
    let (_, placed) = ModelPlacer::new(12).unwrap();
    placed.vertex_buffer();
}

#[test]
#[ignore = "requires Vulkan"]
fn models_without_indices_go_through_a_vertex_layout_too() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let screen = Screen::new(&gpu);
    let program = renderer.add_program(&gpu, by_layout()).unwrap();
    let mut batch = renderer.batch(&gpu, 32).unwrap();
    let records = [
        record([-0.5, 0.0], 0.3, RED),
        record([0.5, 0.0], 0.3, GREEN),
    ];
    batch.write(&gpu, &bytes(records.as_flattened())).unwrap();
    let (corners, indices) = square();
    let corners: Vec<u8> = (indices.iter())
        .flat_map(|&i| corners[i as usize * 12..][..12].to_vec())
        .collect();
    let mut flat = ModelBuffer::without_indices(&gpu, 12, 6).unwrap();
    flat.add(&gpu, &corners, &[]).unwrap();
    let second = flat.add(&gpu, &corners, &[]).unwrap();
    assert_eq!((second.vertex_count(), second.index_count()), (6, 0));
    let mut indexed = ModelBuffer::new(&gpu, 12).unwrap();
    let (vertices, indices) = square();
    let other = indexed.add(&gpu, &vertices, &indices).unwrap();

    // The lower right half, next to a whole one with indices.
    let ranges = [second.part(0..3, 0..1)];
    let others = [other.instances(1..2)];
    let draws = [
        RecordDraw::models(program, &batch, flat.draws(&ranges)),
        RecordDraw::models(program, &batch, indexed.draws(&others)),
        RecordDraw::models(program, &batch, flat.draws(&ranges)),
    ];
    let (image, stats) = screen.draw(&gpu, &mut renderer, &draws);
    assert_eq!((stats.draws, stats.pipelines_created), (3, 1));
    assert_eq!(pixel(&image, -0.4, -0.1), RED);
    assert_eq!(pixel(&image, -0.6, 0.1), NOTHING);
    assert_eq!(pixel(&image, 0.4, 0.1), GREEN);

    let pass = |ranges: &[ModelRange], renderer: &mut RecordRenderer| {
        let pass = RecordPass {
            label: "models".into(),
            targets: vec![PassTarget {
                view: screen.0.create_view(&Default::default()),
                format: COLOR,
                clear: None,
            }],
            depth: None,
        };
        let draw = RecordDraw::models(program, &batch, flat.draws(ranges));
        renderer.prepare(&gpu, &pass, &[draw]).map(|_| ())
    };
    let bad = |base_vertex, end| ModelRange {
        indices: 0..end,
        base_vertex,
        instances: 0..1,
    };
    assert!(pass(&[bad(6, 6)], &mut renderer).is_ok());
    for range in [bad(6, 7), bad(-1, 3), bad(i32::MAX, 3)] {
        assert!(pass(&[range], &mut renderer).is_err());
    }
}

/// Plants whose tops move further with the wind than their feet.
const PLANT: &str = "
struct Plant { position: vec3<f32>, size: f32 }
struct Frame { camera: mat4x4<f32>, wind: vec4<f32> }
@group(0) @binding(0) var<storage, read> plants: array<Plant>;
@group(0) @binding(1) var<uniform> frame: Frame;

struct Out { @builtin(position) position: vec4<f32>, @location(0) shade: f32 }

@vertex fn vs_main(@location(0) at: vec3<f32>, @location(1) bend: f32,
                   @builtin(instance_index) n: u32) -> Out {
    let plant = plants[n];
    let world = plant.position + (at + frame.wind.xyz * bend) * plant.size;
    return Out(frame.camera * vec4(world, 1.0), at.y);
}
@fragment fn fs_main(in: Out) -> @location(0) vec4<f32> {
    return vec4(0.1, 0.3 + 0.5 * in.shade, 0.1, 1.0);
}";

#[test]
#[ignore = "requires Vulkan"]
fn models_bend_in_the_wind() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let program = RecordProgram {
        vertex_buffers: vec![VertexLayout::packed(&[
            VertexFormat::Float32x3,
            VertexFormat::Float32,
        ])],
        ..RecordProgram::wgsl(PLANT, RecordVertices::Model)
    };
    let program = renderer.add_program(&gpu, program).unwrap();
    assert!(renderer.warm_up(&gpu, program, &formats(), &[]).unwrap());
    // A leaning square, and wind that carries its top out of view.
    let mut models = ModelBuffer::new(&gpu, 16).unwrap();
    let corners = [
        [-1., -1., 0., 0.],
        [1., -1., 0., 0.],
        [1., 1., 0., 1.],
        [-1., 1., 0., 1.],
    ];
    let leaf = models
        .add(&gpu, &bytes(corners.as_flattened()), &[0, 1, 2, 0, 2, 3])
        .unwrap();
    let mut plants = renderer.batch(&gpu, 16).unwrap();
    plants.write(&gpu, &bytes(&[0.0, 0.0, 0.5, 0.5])).unwrap();
    let camera = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 4., 0., 0., 0.,
    ];
    plants.set_uniform(&gpu, &bytes(&camera)).unwrap();
    let ranges = [leaf.instances(0..1)];
    let draw = RecordDraw::models(program, &plants, models.draws(&ranges));
    let (image, _) = Screen::new(&gpu).draw(&gpu, &mut renderer, &[draw]);
    assert_ne!(pixel(&image, 0.0, -0.45), NOTHING);
    assert_eq!(pixel(&image, 0.0, 0.4), NOTHING);
}

/// A program that shows `shade` in green, and takes some compiling.
fn shaded(shade: usize) -> RecordProgram {
    let steps: String = (0..60)
        .map(|i| format!("c = fract(sin(c * {i}.5 + vec3({shade}.0)) * 43.7);\n"))
        .collect();
    let fragment = format!(
        "@fragment fn fs_shade(in: Out) -> @location(0) vec4<f32> {{
            var c = in.position.xyz;
            {steps}
            return vec4(c.x * 0.0, {shade}.0 / 255.0, 0.0, 1.0);
        }}"
    );
    RecordProgram {
        fragment_entry: Some("fs_shade".into()),
        vertex_buffers: vec![layout()],
        ..RecordProgram::wgsl(
            format!("{FOLIAGE}{BY_LAYOUT}{fragment}"),
            RecordVertices::Model,
        )
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn drawing_goes_on_while_another_thread_compiles() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let first = renderer.add_program(&gpu, by_layout()).unwrap();
    let mut models = ModelBuffer::new(&gpu, 12).unwrap();
    let (vertices, indices) = square();
    let square = models.add(&gpu, &vertices, &indices).unwrap();
    let ranges = [square.instances(0..1)];
    let mut batch = renderer.batch(&gpu, 32).unwrap();
    let red = record([0.0, 0.0], 1.0, RED);
    batch.write(&gpu, &bytes(&red)).unwrap();
    let screen = Screen::new(&gpu);
    let draw = |program| RecordDraw::models(program, &batch, models.draws(&ranges));
    let request = |program| PipelineRequest::new(program, formats());

    let mut build = renderer.pipeline_build(&gpu).with_threads(1);
    let ids: Vec<_> = (0..50).map(|i| build.add_program(shaded(i))).collect();
    ids.iter().for_each(|&id| build.add_pipeline(request(id)));
    build.add_pipeline(request(first));
    let worker = std::thread::spawn(move || build.run());
    let (mut frames, mut created) = (0, 0);
    while !worker.is_finished() {
        let (image, stats) = screen.draw(&gpu, &mut renderer, &[draw(first)]);
        assert_eq!(pixel(&image, 0.0, 0.0), RED);
        frames += 1;
        created += stats.pipelines_created;
    }
    let built = worker.join().unwrap();
    assert!(frames > 0);
    assert_eq!(created, 1);

    // Unknown until installed.
    let pass = |renderer: &mut RecordRenderer, program| {
        renderer.warm_up(&gpu, program, &formats(), &[]).is_err()
    };
    assert!(pass(&mut renderer, ids[0]));
    let installed = renderer.install(built);
    // The first program's pipeline was made by a draw in the meantime.
    assert_eq!((installed.programs, installed.pipelines), (50, 50));
    assert!(installed.failures.is_empty());
    for (i, &id) in ids.iter().enumerate() {
        let (image, stats) = screen.draw(&gpu, &mut renderer, &[draw(id)]);
        assert_eq!(stats.pipelines_created, 0);
        assert_eq!(pixel(&image, 0.0, 0.0), [0, i as u8, 0, 255]);
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn a_build_keeps_what_worked() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let kept = renderer.add_program(&gpu, by_layout()).unwrap();
    let removed = renderer.add_program(&gpu, by_layout()).unwrap();
    let request = |program| PipelineRequest::new(program, formats());
    let mut build = renderer.pipeline_build(&gpu);
    let good = build.add_program(shaded(1));
    let unreadable = build.add_program(RecordProgram {
        source: ProgramSource::Wgsl("not a shader".into()),
        ..shaded(2)
    });
    let nameless = build.add_program(RecordProgram {
        fragment_entry: Some("fs_missing".into()),
        ..shaded(3)
    });
    for program in [kept, removed, unreadable, nameless, good, good] {
        build.add_pipeline(request(program));
    }
    // Ids stay apart from those the renderer gives meanwhile.
    let later = renderer.add_program(&gpu, by_layout()).unwrap();
    assert!(![good, unreadable, nameless].contains(&later));
    let built = build.run();
    renderer.remove_program(removed);
    assert_eq!(built.failures().len(), 2);
    let installed = renderer.install(built);
    assert_eq!((installed.programs, installed.pipelines), (2, 2));
    let failed: Vec<_> = installed.failures.iter().map(|f| f.program).collect();
    assert_eq!(failed, [unreadable, nameless]);
    let formats = formats();
    let mut warm = |program| renderer.warm_up(&gpu, program, &formats, &[]);
    assert_eq!(warm(kept), Ok(false));
    assert_eq!(warm(good), Ok(false));
    assert_eq!(warm(later), Ok(true));
    for gone in [removed, unreadable, nameless] {
        assert!(warm(gone).is_err());
    }
}
