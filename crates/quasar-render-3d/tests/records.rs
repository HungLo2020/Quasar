//! `RecordRenderer`: game records through game programs, against a plain
//! wgpu pass.
use quasar_frame::Gpu;
use quasar_render_3d::*;
use vulkanic_gal::*;

const SIZE: u32 = 64;
const COLOR: TextureFormat = TextureFormat::Rgba8Unorm;
const DEPTH: TextureFormat = TextureFormat::Depth32Float;

/// A billboard record: centre and half size in clip space, depth, colour.
const BILLBOARDS: &str = r#"
struct Billboard { center: vec2<f32>, half: vec2<f32>, color: vec4<f32>, depth: f32, pad: array<f32, 3> }
@group(0) @binding(0) var<storage, read> records: array<Billboard>;
@group(0) @binding(1) var<uniform> offset: vec4<f32>;
struct Out { @builtin(position) position: vec4<f32>, @location(0) color: vec4<f32> }
fn place(record: u32, corner: u32) -> Out {
    let r = records[record];
    var corners = array(vec2(-1., -1.), vec2(1., -1.), vec2(1., 1.), vec2(-1., -1.), vec2(1., 1.), vec2(-1., 1.));
    return Out(vec4(r.center + offset.xy + corners[corner] * r.half, r.depth, 1.), r.color);
}
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> Out { return place(i / 6u, i % 6u); }
@vertex fn vs_instanced(@builtin(vertex_index) i: u32, @builtin(instance_index) n: u32) -> Out { return place(n, i); }
@fragment fn fs_main(in: Out) -> @location(0) vec4<f32> { return in.color; }
"#;

/// Tints by the game's own bind group.
const TINTED: &str = "@group(1) @binding(0) var<uniform> tint: vec4<f32>;
@fragment fn fs_tinted(in: Out) -> @location(0) vec4<f32> { return in.color * tint; }";

fn billboards(count: u32) -> Vec<u8> {
    let unit = |i: u32, k: u32| (i.wrapping_mul(k).wrapping_add(k / 3) % 101) as f32 / 100.0;
    (0..count)
        .flat_map(|i| {
            [
                unit(i, 37) * 2.0 - 1.0,
                unit(i, 59) * 2.0 - 1.0,
                0.05 + unit(i, 23) * 0.3,
                0.05 + unit(i, 71) * 0.3,
                unit(i, 13),
                unit(i, 17),
                unit(i, 19),
                0.2 + unit(i, 29) * 0.8,
                unit(i, 43),
                0.0,
                0.0,
                0.0,
            ]
        })
        .flat_map(f32::to_ne_bytes)
        .collect()
}

fn texture(gpu: &Gpu, format: TextureFormat) -> Texture {
    let usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC;
    quasar_frame::texture_2d(&gpu.device, "target", SIZE, SIZE, format, usage).unwrap()
}

fn read_depth(gpu: &Gpu, depth: &Texture) -> Vec<u8> {
    let buffer = gpu.device.create_buffer(&BufferDescriptor {
        label: None,
        size: u64::from(SIZE * SIZE * 4),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.encoder("depth");
    encoder.copy_texture_to_buffer(
        depth.as_image_copy(),
        TexelCopyBufferInfo {
            buffer: &buffer,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(SIZE * 4),
                rows_per_image: None,
            },
        },
        depth.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.map_async(MapMode::Read, .., |r| r.unwrap());
    gpu.wait().unwrap();
    buffer.get_mapped_range(..).unwrap().to_vec()
}

struct Targets {
    color: Texture,
    depth: Texture,
}

impl Targets {
    fn new(gpu: &Gpu) -> Self {
        Self {
            color: texture(gpu, COLOR),
            depth: texture(gpu, DEPTH),
        }
    }
    fn pass(&self) -> RecordPass {
        RecordPass {
            label: "records".into(),
            targets: vec![PassTarget {
                view: self.color.create_view(&Default::default()),
                format: COLOR,
                clear: Some([0.2, 0.4, 0.6, 1.0]),
            }],
            depth: Some(PassDepth {
                view: self.depth.create_view(&Default::default()),
                format: DEPTH,
                clear: Some(1.0),
                clear_stencil: None,
            }),
        }
    }
    fn read(&self, gpu: &Gpu) -> (Vec<u8>, Vec<u8>) {
        let color = quasar_frame::read_rgba(gpu, &self.color).unwrap();
        (color, read_depth(gpu, &self.depth))
    }
}

/// The same records and program through nothing but wgpu.
fn plain(gpu: &Gpu, records: &[u8], count: u32) -> (Vec<u8>, Vec<u8>) {
    use vulkanic_gal::util::DeviceExt;
    let targets = Targets::new(gpu);
    let buffer = |contents: &[u8], usage| {
        gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: None,
            contents,
            usage,
        })
    };
    let records = buffer(records, BufferUsages::STORAGE);
    let uniform = buffer(&[0; 16], BufferUsages::UNIFORM);
    let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
        label: None,
        source: ShaderSource::Wgsl(BILLBOARDS.into()),
    });
    let pipeline = gpu
        .device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: Some(DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(ColorTargetState {
                    format: COLOR,
                    blend: Some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
    let group = gpu.device.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &quasar_frame::bind_entries([
            (0, records.as_entire_binding()),
            (1, uniform.as_entire_binding()),
        ]),
    });
    let mut encoder = gpu.encoder("plain");
    let pass = targets.pass();
    {
        let mut render = encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &[Some(pass.targets[0].attachment())],
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &pass.depth.as_ref().unwrap().view,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.0),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        render.set_pipeline(&pipeline);
        render.set_bind_group(0, &group, &[]);
        render.draw(0..count * 6, 0..1);
    }
    gpu.queue.submit([encoder.finish()]);
    targets.read(gpu)
}

fn blended(vertices: RecordVertices, entry: &str) -> RecordProgram {
    RecordProgram {
        vertex_entry: entry.into(),
        blend: vec![Some(BlendState::ALPHA_BLENDING)],
        ..RecordProgram::wgsl(BILLBOARDS, vertices)
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn records_match_a_plain_pass_and_a_steady_frame_makes_nothing() {
    let gpu = Gpu::headless().unwrap();
    let count = 200;
    let records = billboards(count);
    let expected = plain(&gpu, &records, count);
    let mut renderer = RecordRenderer::new(&gpu);
    let mut batch = renderer.batch(&gpu, 48).unwrap();
    assert!(renderer.batch(&gpu, 6).is_err());
    assert!(batch.write(&gpu, &records[..50]).is_err());
    assert_eq!(batch.write(&gpu, &records).unwrap(), records.len());
    assert_eq!((batch.len(), batch.stride()), (count, 48));
    for (vertices, entry) in [
        (RecordVertices::Run(6), "vs_main"),
        (RecordVertices::Instanced(6), "vs_instanced"),
    ] {
        let program = renderer
            .add_program(&gpu, blended(vertices, entry))
            .unwrap();
        let targets = Targets::new(&gpu);
        for frame in 0..3 {
            let uploaded = batch.uploaded_bytes();
            assert_eq!(batch.write(&gpu, &records).unwrap(), 0);
            assert_eq!(batch.uploaded_bytes(), uploaded);
            let draw = RecordDraw::new(program, &batch);
            // Any split of the records is the same picture.
            let split = [
                RecordDraw {
                    records: 0..77,
                    ..draw.clone()
                },
                RecordDraw {
                    records: 77..u32::MAX,
                    ..draw.clone()
                },
            ];
            let draws = if frame == 2 { &split[..] } else { &[draw] };
            let (commands, stats) = renderer.prepare(&gpu, &targets.pass(), draws).unwrap();
            gpu.queue.submit([commands]);
            assert_eq!(stats.pipelines_created, usize::from(frame == 0));
            assert_eq!(stats.records, count as usize);
            assert!(targets.read(&gpu) == expected, "{vertices:?} frame {frame}");
        }
        // Inside a pass the game opened.
        let formats = PassFormats {
            colors: vec![COLOR],
            depth: Some(DEPTH),
            samples: 1,
        };
        let pass = targets.pass();
        let mut encoder = gpu.encoder("game");
        {
            let mut render = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(pass.targets[0].attachment())],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &pass.depth.as_ref().unwrap().view,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.0),
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let draws = [RecordDraw::new(program, &batch)];
            let stats = renderer.draw(&gpu, &mut render, &formats, &draws).unwrap();
            assert_eq!(stats.pipelines_created, 0, "same formats, same pipeline");
        }
        gpu.queue.submit([encoder.finish()]);
        assert!(
            targets.read(&gpu) == expected,
            "{vertices:?} in a game pass"
        );
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn draws_keep_their_order_across_programs_ranges_and_bind_groups() {
    use vulkanic_gal::util::DeviceExt;
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let layout = gpu
        .device
        .create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
    let tint = |rgba: [f32; 4]| {
        let buffer = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: None,
            contents: &rgba.map(f32::to_ne_bytes).concat(),
            usage: BufferUsages::UNIFORM,
        });
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: None,
            layout: &layout,
            entries: &quasar_frame::bind_entries([(0, buffer.as_entire_binding())]),
        });
        [(layout.clone(), group)]
    };
    let (red, blue) = (tint([1.0, 0.0, 0.0, 1.0]), tint([0.0, 0.0, 1.0, 1.0]));
    // Full-target white and green quads at one depth.
    let record = |color: [f32; 4]| {
        let [r, g, b, a] = color;
        [0.0, 0.0, 1.0, 1.0, r, g, b, a, 0.5, 0.0, 0.0, 0.0].map(f32::to_ne_bytes)
    };
    let mut batch = renderer.batch(&gpu, 48).unwrap();
    let records = [record([1.0; 4]), record([0.0, 1.0, 0.0, 1.0])];
    batch.write(&gpu, &records.concat().concat()).unwrap();
    let plain = renderer
        .add_program(&gpu, blended(RecordVertices::Run(6), "vs_main"))
        .unwrap();
    let tinted = RecordProgram {
        fragment_entry: Some("fs_tinted".into()),
        ..RecordProgram::wgsl(format!("{BILLBOARDS}{TINTED}"), RecordVertices::Run(6))
    };
    let tinted = renderer.add_program(&gpu, tinted).unwrap();
    let targets = Targets::new(&gpu);
    let mut shown = |draws: &[RecordDraw<'_>]| {
        let (commands, _) = renderer.prepare(&gpu, &targets.pass(), draws).unwrap();
        gpu.queue.submit([commands]);
        let image = quasar_frame::read_rgba(&gpu, &targets.color).unwrap();
        <[u8; 4]>::try_from(&image[..4]).unwrap()
    };
    let white_red = RecordDraw {
        records: 0..1,
        bind_groups: &red,
        ..RecordDraw::new(tinted, &batch)
    };
    let white_blue = RecordDraw {
        bind_groups: &blue,
        ..white_red.clone()
    };
    let green = RecordDraw {
        records: 1..2,
        ..RecordDraw::new(plain, &batch)
    };
    let draws = [white_red, green, white_blue];
    // The last draw is on top, whatever program it uses.
    for (order, top) in [
        ([0, 1, 2], [0, 0, 255, 255]),
        ([2, 1, 0], [255, 0, 0, 255]),
        ([0, 2, 1], [0, 255, 0, 255]),
    ] {
        assert_eq!(shown(&order.map(|i| draws[i].clone())), top, "{order:?}");
    }
    // Nothing to draw still clears.
    assert_eq!(shown(&[]), [51, 102, 153, 255]);
    // The uniform block moves everything out of view.
    let away = [5.0f32, 0.0].map(f32::to_ne_bytes).concat();
    assert_eq!(batch.set_uniform(&gpu, &away).unwrap(), 16);
    assert_eq!(batch.set_uniform(&gpu, &away).unwrap(), 0);
    let mut renderer_draws = |batch: &RecordBatch| shown(&[RecordDraw::new(plain, batch)]);
    assert_eq!(renderer_draws(&batch), [51, 102, 153, 255]);
}

#[test]
#[ignore = "requires Vulkan"]
fn lines_depth_only_programs_and_errors() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    assert!(
        renderer
            .add_program(
                &gpu,
                RecordProgram::wgsl("nonsense", RecordVertices::Run(6))
            )
            .is_err()
    );
    // One line per record: a horizontal one through the middle.
    let lines = "@group(0) @binding(0) var<storage, read> ends: array<vec4<f32>>;
        @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
            let line = ends[i / 2u];
            return vec4(select(line.xy, line.zw, (i & 1u) == 1u), 0.25, 1.0);
        }
        @fragment fn fs_main() -> @location(0) vec4<f32> { return vec4(1.0); }";
    let program = RecordProgram {
        topology: PrimitiveTopology::LineList,
        ..RecordProgram::wgsl(lines, RecordVertices::Run(2))
    };
    let depth_only = RecordProgram {
        fragment_entry: None,
        ..program.clone()
    };
    let program = renderer.add_program(&gpu, program).unwrap();
    let depth_only = renderer.add_program(&gpu, depth_only).unwrap();
    let mut batch = renderer.batch(&gpu, 16).unwrap();
    let y = 1.0 / SIZE as f32;
    batch
        .write(&gpu, &[-1.0, y, 1.0, y].map(f32::to_ne_bytes).concat())
        .unwrap();
    let targets = Targets::new(&gpu);
    let draws = [RecordDraw::new(program, &batch)];
    let (commands, _) = renderer.prepare(&gpu, &targets.pass(), &draws).unwrap();
    gpu.queue.submit([commands]);
    let image = quasar_frame::read_rgba(&gpu, &targets.color).unwrap();
    let white = image.chunks(4).filter(|p| **p == [255; 4]).count();
    assert!(
        (SIZE as usize - 1..=SIZE as usize).contains(&white),
        "{white}"
    );
    // Depth only, no colour target.
    let pass = RecordPass {
        targets: Vec::new(),
        ..targets.pass()
    };
    let formats = PassFormats {
        colors: Vec::new(),
        depth: Some(DEPTH),
        samples: 1,
    };
    assert!(renderer.warm_up(&gpu, depth_only, &formats, &[]).unwrap());
    let draws = [RecordDraw::new(depth_only, &batch)];
    let (commands, stats) = renderer.prepare(&gpu, &pass, &draws).unwrap();
    gpu.queue.submit([commands]);
    assert_eq!(stats.pipelines_created, 0, "warmed up");
    let depth = read_depth(&gpu, &targets.depth);
    let near = 0.25f32.to_ne_bytes();
    assert!(depth.chunks(4).filter(|d| **d == near).count() >= SIZE as usize - 1);
    // Errors, not panics.
    assert!(renderer.prepare(&gpu, &RecordPass::default(), &[]).is_err());
    assert!(renderer.remove_program(program));
    let draws = [RecordDraw::new(program, &batch)];
    assert!(renderer.prepare(&gpu, &targets.pass(), &draws).is_err());
}

#[cfg(feature = "glsl")]
#[test]
#[ignore = "requires Vulkan"]
fn glsl_programs_read_records() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let source = ProgramSource::Glsl {
        vertex: "#version 450
layout(set = 0, binding = 0, std430) readonly buffer Records { vec4 colors[]; };
layout(location = 0) out vec4 color;
void main() {
    vec2 p = vec2(float((gl_VertexIndex << 1) & 2), float(gl_VertexIndex & 2));
    gl_Position = vec4(p * 2.0 - 1.0, 0.5, 1.0);
    color = colors[gl_InstanceIndex];
}"
        .into(),
        fragment: "#version 450
layout(location = 0) in vec4 color;
layout(location = 0) out vec4 result;
void main() { result = color; }"
            .into(),
    };
    // SAFETY: it only reads the records that there are.
    #[allow(unsafe_code)]
    let trusted = unsafe {
        let source = source.clone();
        source.with_checks(ShaderRuntimeChecks::unchecked())
    };
    let mut batch = renderer.batch(&gpu, 16).unwrap();
    let colors = [1.0f32, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 1.0];
    batch
        .write(&gpu, &colors.map(f32::to_ne_bytes).concat())
        .unwrap();
    for source in [source, trusted] {
        let program = RecordProgram::new(source, RecordVertices::Instanced(3));
        let program = renderer.add_program(&gpu, program).unwrap();
        let targets = Targets::new(&gpu);
        let draws = [RecordDraw::new(program, &batch)];
        let (commands, _) = renderer.prepare(&gpu, &targets.pass(), &draws).unwrap();
        gpu.queue.submit([commands]);
        let image = quasar_frame::read_rgba(&gpu, &targets.color).unwrap();
        assert_eq!(image[..4], [0, 255, 255, 255]);
    }
}

/// A square at `x` in clip space, `half` wide each way.
fn square(x: f32, half: f32, color: [f32; 4]) -> [f32; 12] {
    let [r, g, b, a] = color;
    [x, 0.0, half, half, r, g, b, a, 0.5, 0.0, 0.0, 0.0]
}

/// The colour of the middle row at `x` in clip space.
fn at(gpu: &Gpu, color: &Texture, x: f32) -> [u8; 4] {
    let image = quasar_frame::read_rgba(gpu, color).unwrap();
    let column = ((x + 1.0) / 2.0 * SIZE as f32) as u32;
    let i = ((SIZE / 2 * SIZE + column) * 4) as usize;
    image[i..i + 4].try_into().unwrap()
}

#[test]
#[ignore = "requires Vulkan"]
fn draws_go_through_masks_in_the_stencil() {
    const FORMAT: TextureFormat = TextureFormat::Depth24PlusStencil8;
    const CLEAR: [u8; 4] = [0, 0, 0, 255];
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let plain = RecordProgram {
        depth_write: false,
        ..RecordProgram::wgsl(BILLBOARDS, RecordVertices::Run(6))
    };
    let mask = RecordProgram {
        color_writes: vec![ColorWrites::empty()],
        ..plain.clone().marking_stencil()
    };
    let programs = vec![
        mask,
        plain.clone().where_stencil(CompareFunction::Equal),
        plain.clone().where_stencil(CompareFunction::NotEqual),
    ];
    let [mask, inside, outside] = renderer.add_programs(&gpu, programs).unwrap()[..] else {
        unreachable!()
    };
    // Two lenses, left and right, then what covers the whole screen.
    let mut batch = renderer.batch(&gpu, 48).unwrap();
    let records = [
        square(-0.5, 0.25, [1.0; 4]),
        square(0.5, 0.25, [1.0; 4]),
        square(0.0, 1.0, RED),
        square(0.0, 1.0, GREEN),
    ];
    let bytes: Vec<u8> = records
        .as_flattened()
        .iter()
        .flat_map(|v| v.to_ne_bytes())
        .collect();
    batch.write(&gpu, &bytes).unwrap();
    let draw = |program, record, stencil_reference| RecordDraw {
        records: record..record + 1,
        stencil_reference,
        ..RecordDraw::new(program, &batch)
    };
    let color = texture(&gpu, COLOR);
    let depth = texture(&gpu, FORMAT);
    let pass = |clear: bool| RecordPass {
        label: "scope".into(),
        targets: vec![PassTarget {
            view: color.create_view(&Default::default()),
            format: COLOR,
            clear: Some([0.0, 0.0, 0.0, 1.0]),
        }],
        depth: Some(PassDepth {
            view: depth.create_view(&Default::default()),
            format: FORMAT,
            clear: Some(1.0),
            clear_stencil: clear.then_some(0),
        }),
    };
    let mut render = |pass: RecordPass, draws: &[RecordDraw]| {
        let (commands, stats) = renderer.prepare(&gpu, &pass, draws).unwrap();
        gpu.queue.submit([commands]);
        let seen = [-0.5, 0.0, 0.5, 0.95].map(|x| at(&gpu, &color, x));
        (seen, stats.pipelines_created)
    };
    let (red, green) = ([255, 0, 0, 255], [0, 255, 0, 255]);

    // One mask, then inside and outside it.
    let scope = [draw(mask, 0, 1), draw(inside, 2, 1), draw(outside, 3, 1)];
    let (seen, made) = render(pass(true), &scope);
    assert_eq!((seen, made), ([red, green, green, green], 3));
    // Two masks told apart by their value, with the same pipelines.
    let two = [
        draw(mask, 0, 1),
        draw(mask, 1, 7),
        draw(inside, 2, 7),
        draw(inside, 3, 1),
    ];
    let (seen, made) = render(pass(true), &two);
    assert_eq!((seen, made), ([green, CLEAR, red, CLEAR], 0));
    // The next pass keeps the stencil, until one clears it.
    let (seen, _) = render(pass(false), &[draw(inside, 2, 1), draw(inside, 3, 7)]);
    assert_eq!(seen, [red, CLEAR, green, CLEAR]);
    let (seen, _) = render(pass(true), &[draw(inside, 2, 1), draw(inside, 3, 7)]);
    assert_eq!(seen, [CLEAR; 4]);
    // Programs without a stencil setting draw everywhere, and leave it alone.
    render(pass(true), &[draw(mask, 0, 1)]);
    let everywhere = renderer.add_program(&gpu, plain).unwrap();
    let draws = [draw(everywhere, 3, 0), draw(inside, 2, 1)];
    let (commands, _) = renderer.prepare(&gpu, &pass(false), &draws).unwrap();
    gpu.queue.submit([commands]);
    let seen = [-0.5, 0.0, 0.5].map(|x| at(&gpu, &color, x));
    assert_eq!(seen, [red, green, green]);

    // Without a stencil in the pass there is an error, not a crash.
    let targets = Targets::new(&gpu);
    let mut none = targets.pass();
    let message = |result: quasar_frame::GraphicsResult<_>| match result {
        Err(e) => quasar_frame::GraphicsError::to_string(&e),
        Ok(_) => panic!("no error"),
    };
    let said = message(renderer.prepare(&gpu, &none, &scope));
    assert!(
        said.contains("stencil") && said.contains("Depth32Float"),
        "{said}"
    );
    none.depth.as_mut().unwrap().clear_stencil = Some(0);
    let said = message(renderer.prepare(&gpu, &none, &[draw(everywhere, 2, 0)]));
    assert!(said.contains("Depth32Float"), "{said}");
    none.depth = None;
    assert!(message(renderer.prepare(&gpu, &none, &scope)).contains("stencil"));
}

#[test]
#[ignore = "requires Vulkan"]
fn a_stencil_without_depth_masks_too() {
    const FORMAT: TextureFormat = TextureFormat::Stencil8;
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let plain = RecordProgram::wgsl(BILLBOARDS, RecordVertices::Run(6));
    let mask = renderer.add_program(&gpu, plain.clone().marking_stencil());
    let outside = plain.where_stencil(CompareFunction::NotEqual);
    let outside = renderer.add_program(&gpu, outside).unwrap();
    let mut batch = renderer.batch(&gpu, 48).unwrap();
    let records = [
        square(0.0, 0.25, [1.0; 4]),
        square(0.0, 1.0, [0.0, 0.0, 1.0, 1.0]),
    ];
    let bytes: Vec<u8> = records
        .as_flattened()
        .iter()
        .flat_map(|v| v.to_ne_bytes())
        .collect();
    batch.write(&gpu, &bytes).unwrap();
    let (color, stencil) = (texture(&gpu, COLOR), texture(&gpu, FORMAT));
    let pass = RecordPass {
        label: "cut-out".into(),
        targets: vec![PassTarget {
            view: color.create_view(&Default::default()),
            format: COLOR,
            clear: None,
        }],
        depth: Some(PassDepth {
            view: stencil.create_view(&Default::default()),
            format: FORMAT,
            clear: None,
            clear_stencil: Some(0),
        }),
    };
    let draws = [(mask.unwrap(), 0), (outside, 1)].map(|(program, record)| RecordDraw {
        records: record..record + 1,
        stencil_reference: 3,
        ..RecordDraw::new(program, &batch)
    });
    let (commands, _) = renderer.prepare(&gpu, &pass, &draws).unwrap();
    gpu.queue.submit([commands]);
    assert_eq!(at(&gpu, &color, 0.0), [255; 4]);
    assert_eq!(at(&gpu, &color, 0.6), [0, 0, 255, 255]);
}

/// Of many records only those that changed go to the graphics card, in blocks
/// of 4 KiB, and the picture is the same as with all of them.
#[test]
#[ignore = "requires Vulkan"]
fn only_changed_records_are_uploaded() {
    let gpu = Gpu::headless().unwrap();
    let count = 1000;
    let mut renderer = RecordRenderer::new(&gpu);
    let program = blended(RecordVertices::Run(6), "vs_main");
    let program = renderer.add_program(&gpu, program).unwrap();
    let mut batch = renderer.batch(&gpu, 48).unwrap();
    let mut records = billboards(count);
    assert_eq!(batch.write(&gpu, &records).unwrap(), 48_000);
    let mut uploads = quasar_frame::StagingBatch::new(&gpu);
    // Records become copies of others: the first, two with little between them,
    // and two far apart.
    let mut change = |records: &mut Vec<u8>, places: &[usize], staged: bool, uploaded: usize| {
        for at in places {
            let other = (at + 501) % 1000 * 48;
            records.copy_within(other..other + 48, at * 48);
        }
        let mut encoder = gpu.encoder("uploads");
        let sent = if staged {
            batch.stage(&gpu, &mut uploads, records).unwrap()
        } else {
            batch.write(&gpu, records).unwrap()
        };
        uploads.encode(&mut encoder);
        gpu.queue.submit([encoder.finish()]);
        assert_eq!(sent, uploaded, "{places:?}");
        let targets = Targets::new(&gpu);
        let draw = RecordDraw::new(program, &batch);
        let (commands, _) = renderer.prepare(&gpu, &targets.pass(), &[draw]).unwrap();
        gpu.queue.submit([commands]);
        let expected = plain(&gpu, records, records.len() as u32 / 48);
        assert_eq!(targets.read(&gpu), expected, "{places:?}");
    };
    const BLOCK: usize = 4096;
    for staged in [false, true] {
        let shift = usize::from(staged) * 2;
        change(&mut records, &[shift], staged, BLOCK);
        change(&mut records, &[400 + shift, 650 + shift], staged, 4 * BLOCK);
        change(
            &mut records,
            &[shift + 4, 995 + shift],
            staged,
            BLOCK + 48_000 % BLOCK,
        );
        change(&mut records, &[], staged, 0);
    }
    // Fewer upload nothing, more only what is new, and a new buffer everything.
    let all = records.clone();
    records.truncate(24_000);
    change(&mut records, &[], true, 0);
    records.extend_from_slice(&all[24_000..]);
    change(&mut records, &[], true, 48_000 - 5 * BLOCK);
    records.extend_from_slice(&all);
    change(&mut records, &[], true, 96_000);
}

/// Unlike [`RecordBatch::write`], staged records are there from their place
/// in the encoder on, so what was recorded before keeps the older ones.
#[test]
#[ignore = "requires Vulkan"]
fn batches_share_one_upload_in_command_order() {
    const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    const CLEAR: [u8; 4] = [0, 0, 0, 255];
    let gpu = Gpu::headless().unwrap();
    let mut renderer = RecordRenderer::new(&gpu);
    let program = RecordProgram::wgsl(BILLBOARDS, RecordVertices::Run(6));
    let program = renderer.add_program(&gpu, program).unwrap();
    let bytes = |color| -> Vec<u8> {
        let square = square(0.0, 0.25, color);
        square.iter().flat_map(|v| v.to_ne_bytes()).collect()
    };
    let offset = |x: f32| -> Vec<u8> { [x, 0.0].iter().flat_map(|v| v.to_ne_bytes()).collect() };
    let mut batches = [(); 2].map(|()| renderer.batch(&gpu, 48).unwrap());
    let mut uploads = quasar_frame::StagingBatch::new(&gpu);
    let mut encoder = gpu.encoder("frame");
    let targets = [(); 2].map(|()| Targets::new(&gpu));
    for (target, colors) in targets.iter().zip([[RED, GREEN], [GREEN, RED]]) {
        for ((batch, color), x) in batches.iter_mut().zip(colors).zip([-0.5, 0.5]) {
            let records = bytes(color);
            assert_eq!(batch.stage(&gpu, &mut uploads, &records).unwrap(), 48);
            assert_eq!(batch.stage(&gpu, &mut uploads, &records).unwrap(), 0);
            assert!(batch.stage(&gpu, &mut uploads, &records[..7]).is_err());
            let _ = (batch.stage_uniform(&gpu, &mut uploads, &offset(x))).unwrap();
        }
        uploads.encode(&mut encoder);
        let mut pass = target.pass();
        pass.targets[0].clear = Some([0.0, 0.0, 0.0, 1.0]);
        let draws = batches.each_ref().map(|b| RecordDraw::new(program, b));
        renderer.encode(&gpu, &mut encoder, &pass, &draws).unwrap();
    }
    gpu.queue.submit([encoder.finish()]);
    let (red, green) = ([255, 0, 0, 255], [0, 255, 0, 255]);
    let seen = |i: usize| [-0.5, 0.0, 0.5].map(|x| at(&gpu, &targets[i].color, x));
    assert_eq!(seen(0), [red, CLEAR, green]);
    assert_eq!(seen(1), [green, CLEAR, red]);

    // What a dropped frame had comes again.
    let records = bytes(RED);
    let batch = &mut batches[0];
    batch.stage(&gpu, &mut uploads, &records).unwrap();
    drop(uploads);
    assert_eq!(batch.write(&gpu, &records).unwrap(), 48);
}
