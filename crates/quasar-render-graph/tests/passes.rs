//! Passes with the game's own programs (`--include-ignored` on a Vulkan
//! device).
#![cfg(feature = "spirv")]
use quasar_frame::{
    Gpu, GpuSteps, GraphicsResult, MipFilter, OffscreenTarget, RenderTarget, read_rgba, texture_2d,
    validation_scope,
};
use quasar_render_graph::passes::*;
use quasar_render_graph::*;
use vulkanic_gal::*;

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect()
}
fn composite() -> PassShader {
    PassShader::spirv(words(include_bytes!("programs/composite.frag.spv")))
}
fn quad() -> PassShader {
    PassShader::spirv(words(include_bytes!("programs/quad.vert.spv")))
}

const RGBA8: TextureFormat = TextureFormat::Rgba8Unorm;
const SIZE: (u32, u32) = (16, 8);

fn texture(gpu: &Gpu, format: TextureFormat) -> Texture {
    let usage =
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC;
    texture_2d(&gpu.device, "test", SIZE.0, SIZE.1, format, usage).unwrap()
}

fn view(texture: &Texture) -> TextureView {
    texture.create_view(&Default::default())
}

fn color(r: f64, g: f64, b: f64, a: f64) -> Color {
    Color { r, g, b, a }
}

/// Fills a texture with one colour, or one depth (`red`).
fn fill(gpu: &Gpu, texture: &Texture, with: Color) {
    let view = texture.create_view(&TextureViewDescriptor {
        mip_level_count: Some(1),
        ..Default::default()
    });
    let depth = texture.format().has_depth_aspect();
    let mut encoder = gpu.encoder("fill");
    let store = StoreOp::Store;
    drop(encoder.begin_render_pass(&RenderPassDescriptor {
        color_attachments: &[(!depth).then_some(RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Clear(with),
                store,
            },
        })],
        depth_stencil_attachment: depth.then_some(RenderPassDepthStencilAttachment {
            view: &view,
            depth_ops: Some(Operations {
                load: LoadOp::Clear(with.r as f32),
                store,
            }),
            stencil_ops: None,
        }),
        ..Default::default()
    }));
    gpu.queue.submit([encoder.finish()]);
}

fn pixel(gpu: &Gpu, texture: &Texture, x: u32, y: u32) -> [u8; 4] {
    let rgba = read_rgba(gpu, texture).unwrap();
    let i = ((y * texture.width() + x) * 4) as usize;
    rgba[i..i + 4].try_into().unwrap()
}

#[track_caller]
fn near(got: [u8; 4], want: [u8; 4]) {
    let close = got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2);
    assert!(close, "{got:?} != {want:?}");
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

const IDENTITY: [f32; 16] = [
    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
];

/// One pass of a GLSL pack: every binding by number, listed once for all
/// programs.
fn pack() -> GamePassesDesc {
    GamePassesDesc {
        name: "pack".into(),
        externals: vec![
            PassExternal::new("scene", RGBA8),
            PassExternal::new("depth", TextureFormat::Depth32Float),
            PassExternal::new("frame", RGBA8),
        ],
        targets: vec![
            PassTarget::new("colortex1", TextureFormat::Rgba16Float)
                .ping_pong()
                .mipmaps(),
        ],
        buffers: vec![
            PassBuffer::new("transforms", 64),
            PassBuffer::new("scalars", 32),
        ],
        passes: vec![
            GamePass::new("composite", composite())
                .vertex(quad(), 6, ClipY::Down)
                .buffer(0, 0, "transforms")
                .buffer(0, 1, "scalars")
                .texture(1, 3, "scene", PassSampler::LINEAR)
                .texture(1, 4, "colortex1", PassSampler::MIPMAPPED)
                .texture(1, 5, "depth", PassSampler::LINEAR)
                .texture(
                    1,
                    6,
                    "depth",
                    PassSampler::LINEAR.compare(CompareFunction::LessEqual),
                )
                .texture(1, 20, "scene", PassSampler::LINEAR)
                .mips("colortex1")
                .clear("frame", color(0.0, 0.0, 1.0, 1.0))
                .output("frame"),
        ],
        ..Default::default()
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn spirv_programs_keep_their_bindings_and_uniforms() {
    let gpu = Gpu::headless().unwrap();
    let mut passes = GamePasses::new(&gpu, pack()).unwrap();
    let (scene, depth, frame) = (
        texture(&gpu, RGBA8),
        texture(&gpu, TextureFormat::Depth32Float),
        texture(&gpu, RGBA8),
    );
    fill(&gpu, &scene, color(0.25, 0.0, 0.0, 1.0));
    fill(&gpu, &depth, color(0.5, 0.0, 0.0, 0.0));
    // The game draws into a target of the passes: only the first level, the
    // pass asks for the rest.
    passes.resize(&gpu, SIZE).unwrap();
    let front = passes.target("colortex1", Side::Front).unwrap().clone();
    assert!(front.mip_level_count() > 1);
    fill(&gpu, &front, color(0.0, 0.25, 0.0, 1.0));

    passes
        .set_buffer(&gpu, "transforms", &floats(&IDENTITY))
        .unwrap();
    // std140: the vec3 starts at byte 16.
    let scalars = floats(&[1.5, 0., 0., 0., 9., 0.25, 9., 9.]);
    passes.set_buffer(&gpu, "scalars", &scalars).unwrap();
    let (scene, depth_view, frame_view) = (view(&scene), view(&depth), view(&frame));
    let externals = [
        ("scene", &scene),
        ("depth", &depth_view),
        ("frame", &frame_view),
    ];
    let draw = |passes: &mut GamePasses| {
        let commands = passes.run(&gpu, SIZE, &externals).unwrap();
        gpu.queue.submit([commands]);
        (pixel(&gpu, &frame, 8, 1), pixel(&gpu, &frame, 8, 6))
    };
    let (first_rows, last_rows) = draw(&mut passes);
    // 2 * 0.25 * 1.5; 0.25 of the smallest level + 0.25; 0.5 * 0.5; lit.
    near(first_rows, [191, 128, 64, 255]);
    // The quad covers the rows where Vulkan's clip space starts.
    near(last_rows, [0, 0, 255, 255]);

    // Bytes and the clear colour change between frames.
    passes.set_buffer(&gpu, "scalars", &floats(&[1.0])).unwrap();
    passes.step_mut("composite").unwrap().clears[0].color = Color::GREEN;
    let (first_rows, last_rows) = draw(&mut passes);
    near(first_rows, [128, 128, 64, 255]);
    near(last_rows, [0, 255, 0, 255]);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn mistakes_name_the_pass_and_the_binding() {
    let gpu = Gpu::headless().unwrap();
    let fails = |change: &dyn Fn(&mut GamePassesDesc), says: &str| {
        let mut desc = pack();
        change(&mut desc);
        let e = GamePasses::new(&gpu, desc).err().expect(says).0;
        assert!(e.contains(says), "{e:?} does not say {says:?}");
    };
    let pass = |d: &mut GamePassesDesc, f: &dyn Fn(&mut GamePass)| f(&mut d.passes[0]);
    fails(
        &|d| {
            pass(d, &|p| {
                p.bindings.remove(2);
            })
        },
        "`colortex0` at (1, 3): the pass has nothing",
    );
    fails(
        &|d| {
            pass(d, &|p| {
                p.bindings[2].source = BindingSource::Buffer("scalars".into())
            })
        },
        "the game a Buffer",
    );
    fails(&|d| d.buffers[1].size = 16, "32 bytes");
    fails(&|d| d.externals[0].name = "x".into(), "`scene`");
    fails(
        &|d| pass(d, &|p| p.step.flips = vec!["scene".into()]),
        "not a target",
    );
    fails(
        &|d| pass(d, &|p| p.step.clears[0].name = "scene".into()),
        "does not write",
    );
    fails(
        &|d| {
            pass(d, &|p| {
                let mut shader = composite();
                shader.entry = "fs".into();
                p.program = PassProgram::Fragment(shader)
            })
        },
        "`main`",
    );
    fails(
        &|d| pass(d, &|p| p.outputs[0].name = "scene".into()),
        "reads the texture it writes",
    );
    fails(
        &|d| {
            pass(d, &|p| {
                p.program = PassProgram::Fragment(PassShader::spirv(vec![1, 2]))
            })
        },
        "SPIR-V",
    );

    let mut passes = GamePasses::new(&gpu, pack()).unwrap();
    assert!(passes.set_buffer(&gpu, "scalars", &[0; 36]).is_err());
    assert!(passes.set_buffer(&gpu, "nope", &[0; 4]).is_err());
    let missing = passes.run(&gpu, SIZE, &[]).unwrap_err().0;
    assert!(missing.contains("was not given"), "{missing}");
    // A pass that is off needs nothing.
    passes.step_mut("composite").unwrap().enabled = false;
    passes.run(&gpu, SIZE, &[]).unwrap();
}

/// `fs` in WGSL with a texture and a sampler of its own.
fn wgsl(body: &str) -> PassShader {
    let source = format!(
        "@group(0) @binding(0) var t: texture_2d<f32>;
         @group(0) @binding(1) var s: sampler;
         @fragment fn fs(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {{ {body} }}"
    );
    PassShader::wgsl(source, "fs")
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn the_game_flips_clears_and_blends() {
    let gpu = Gpu::headless().unwrap();
    let side = |side| BindingSource::Texture {
        name: "t".into(),
        side,
        sampler: PassSampler::NEAREST,
    };
    let add = |name: &str, amount: f32| {
        GamePass::new(name, wgsl(&format!("return vec4(vec3({amount}), 0.5);")))
    };
    let show = |name: &str, from| {
        GamePass::new(name, wgsl("return textureSample(t, s, uv);"))
            .bind(0, 0, side(from))
            .sampler(0, 1, PassSampler::NEAREST)
    };
    let mut first = add("first", 0.25).blended("t", BLEND_ADD);
    first.step.clears = vec![PassClear {
        name: "t".into(),
        side: Side::Back,
        color: color(0.5, 0.0, 0.0, 0.0),
        first_write: true,
    }];
    let mut second = add("second", 0.25).blended("t", BLEND_ADD_ALPHA);
    second.step.clears = first.step.clears.clone();
    let desc = GamePassesDesc {
        name: "sides".into(),
        externals: vec![
            PassExternal::new("front", RGBA8),
            PassExternal::new("back", RGBA8),
        ],
        targets: vec![PassTarget::new("t", RGBA8).ping_pong()],
        buffers: vec![],
        passes: vec![
            first,
            second,
            show("show_front", Side::Front).output("front"),
            show("show_back", Side::Back).output("back"),
        ],
        ..Default::default()
    };
    let mut passes = GamePasses::new(&gpu, desc).unwrap();
    let (front, back) = (texture(&gpu, RGBA8), texture(&gpu, RGBA8));
    let views = [("front", &view(&front)), ("back", &view(&back))];
    let draw = |passes: &mut GamePasses| {
        gpu.queue.submit([passes.run(&gpu, SIZE, &views).unwrap()]);
        (pixel(&gpu, &front, 3, 3), pixel(&gpu, &back, 3, 3))
    };
    // Cleared once to 0.5 red, + 0.25, + 0.25 * 0.5. Nothing flipped.
    let both = [223, 96, 96, 255];
    let (f, b) = draw(&mut passes);
    near(f, [0; 4]);
    near(b, both);
    // The first pass flips: the second writes the other copy, which isn't
    // its first write, so it keeps what the last frame left there (nothing).
    passes.step_mut("first").unwrap().flips = vec!["t".into()];
    let (f, b) = draw(&mut passes);
    near(f, [191, 64, 64, 128]);
    near(b, [32, 32, 32, 128]);
    // The sides stay into the next frame: the first now writes the other one.
    passes.step_mut("second").unwrap().enabled = false;
    let (f, b) = draw(&mut passes);
    near(f, [191, 64, 64, 128]);
    near(b, [191, 64, 64, 128]);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn mips_are_rebuilt_only_when_asked() {
    let gpu = Gpu::headless().unwrap();
    let desc = GamePassesDesc {
        name: "mips".into(),
        externals: vec![PassExternal::new("out", RGBA8)],
        targets: vec![
            PassTarget::new("t", TextureFormat::Rgba16Float)
                .fixed(8, 8)
                .mipmaps(),
        ],
        passes: vec![
            GamePass::new(
                "stripes",
                wgsl("return vec4(select(0.0, 1.0, uv.x < 0.5));"),
            )
            .output("t"),
            GamePass::new("read", wgsl("return textureSampleLevel(t, s, uv, 3.0);"))
                .texture(0, 0, "t", PassSampler::NEAREST)
                .sampler(0, 1, PassSampler::MIPMAPPED)
                .output("out"),
        ],
        ..Default::default()
    };
    let mut passes = GamePasses::new(&gpu, desc).unwrap();
    let out = texture(&gpu, RGBA8);
    let draw = |passes: &mut GamePasses| {
        let commands = passes.run(&gpu, SIZE, &[("out", &view(&out))]).unwrap();
        gpu.queue.submit([commands]);
        pixel(&gpu, &out, 3, 3)
    };
    near(draw(&mut passes), [0; 4]);
    passes.step_mut("read").unwrap().mips = vec!["t".into()];
    near(draw(&mut passes), [128; 4]);
}

/// Targets and shader packs choose how their levels are made.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn mips_of_a_target_can_be_blitted() {
    let gpu = Gpu::headless().unwrap();
    // The last of five columns is white: its share is 0.25 in a blit, and
    // 0.4 in an average.
    let last = "return vec4(select(0.0, 1.0, uv.x > 0.8));";
    let desc = |format, filter| GamePassesDesc {
        name: "mips".into(),
        externals: vec![PassExternal::new("out", RGBA8)],
        targets: vec![PassTarget::new("t", format).fixed(5, 1).mipmaps_by(filter)],
        passes: vec![
            GamePass::new("last", wgsl(last)).output("t"),
            GamePass::new("read", wgsl("return textureSampleLevel(t, s, uv, 1.0);"))
                .texture(0, 0, "t", PassSampler::NEAREST)
                .sampler(0, 1, PassSampler::MIPMAPPED)
                .mips("t")
                .output("out"),
        ],
        ..Default::default()
    };
    let half = TextureFormat::Rgba16Float;
    let out = texture(&gpu, RGBA8);
    for (filter, share) in [(MipFilter::Average, 102), (MipFilter::Linear, 64)] {
        let mut passes = GamePasses::new(&gpu, desc(half, filter)).unwrap();
        let commands = passes.run(&gpu, SIZE, &[("out", &view(&out))]).unwrap();
        gpu.queue.submit([commands]);
        near(pixel(&gpu, &out, SIZE.0 - 1, 0), [share; 4]);
    }
    let full = desc(TextureFormat::Rgba32Float, MipFilter::Linear);
    let e = GamePasses::new(&gpu, full).err().expect("not filterable").0;
    assert!(e.contains("no linear filter"), "{e}");

    let pack = |format: &str, filter: &str| {
        let json = r#"{"format": 1, "name": "mips",
            "targets": [{"name": "t", "format": "FORMAT", "size": [5, 1], "mipmaps": true FILTER}],
            "passes": [
                {"name": "last", "output": "t", "shader": {"source": "@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> { return vec4(select(0.0, 1.0, in.uv.x > 0.8)); }"}},
                {"name": "read", "inputs": ["t"], "output": "output", "shader": {"source": "@fragment fn fs(in: QuasarVertex) -> @location(0) vec4<f32> { return textureLoad(t, vec2(1, 0), 1); }"}}
            ]}"#;
        let json = json.replace("FORMAT", format).replace("FILTER", filter);
        let desc = pipeline::PipelineDesc::from_json(&json).unwrap();
        pipeline::DataPipeline::new(&gpu, desc, |_| unreachable!())
    };
    let linear = r#", "mip_filter": "linear""#;
    let target = OffscreenTarget::new(&gpu, 4, 4).unwrap();
    let snapshot = RenderSnapshot::new(0);
    for (filter, share) in [("", 102_u8), (linear, 64)] {
        let mut composer = Composer::new();
        composer.set_post(Some(Box::new(pack("rgba16float", filter).unwrap())));
        let picture = composer.render_offscreen(&gpu, &target, &snapshot).unwrap();
        assert!(
            picture.rgba[0].abs_diff(share) <= 2,
            "{filter}: {:?}",
            &picture.rgba[..4]
        );
    }
    assert!(pack("rgba32float", linear).is_err());
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_trusted_program_draws_the_same() {
    let gpu = Gpu::headless().unwrap();
    let body = "
        var values = array<f32, 4>(0.1, 0.2, 0.3, 0.4);
        var sum = 0.0;
        for (var i = 0; i < 9; i++) {
            sum += values[(i + i32(uv.x * 8.0)) % 4] / 4.0;
        }
        return vec4(sum, 0.0, 0.0, 1.0);";
    let pictures = [
        ShaderRuntimeChecks::checked(),
        ShaderRuntimeChecks::unchecked(),
    ]
    .map(|checks| {
        // SAFETY: its loop ends, and it stays inside the array.
        #[allow(unsafe_code)]
        let shader = unsafe { wgsl(body).with_checks(checks) };
        let desc = GamePassesDesc {
            name: "trusted".into(),
            externals: vec![PassExternal::new("out", RGBA8)],
            passes: vec![GamePass::new("sum", shader).output("out")],
            ..Default::default()
        };
        let mut passes = GamePasses::new(&gpu, desc).unwrap();
        let out = texture(&gpu, RGBA8);
        let commands = passes.run(&gpu, SIZE, &[("out", &view(&out))]).unwrap();
        gpu.queue.submit([commands]);
        read_rgba(&gpu, &out).unwrap()
    });
    assert!(pictures[0][0] > 100);
    assert_eq!(pictures[0], pictures[1]);
}

/// The passes as one feature in the middle of the frame.
struct Tint(GamePasses);
impl RenderFeature for Tint {
    fn name(&self) -> &str {
        "tint"
    }
    fn prepare(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        let depth = ctx.target.depth.as_ref().expect("depth");
        let views = [("frame", &ctx.target.color), ("depth", depth)];
        let commands = self.0.run(ctx.gpu, ctx.target.size(), &views)?;
        Ok(FeatureOutput::new(vec![commands]))
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn passes_run_between_other_features() {
    let gpu = Gpu::headless().unwrap();
    let passes = GamePasses::new(
        &gpu,
        GamePassesDesc {
            name: "tint".into(),
            externals: vec![
                PassExternal::new("frame", RGBA8),
                PassExternal::new("depth", TextureFormat::Depth32Float),
            ],
            passes: vec![
                GamePass::new(
                    "tint",
                    wgsl("return vec4(textureLoad(t, vec2(0, 0), 0).r, 0.0, 0.0, 0.0);"),
                )
                .texture(0, 0, "depth", PassSampler::NEAREST)
                .blended("frame", BLEND_ADD),
            ],
            ..Default::default()
        },
    )
    .unwrap();
    let fill_frame = |to: Color| {
        RawPass::new("fill", move |ctx: &FeatureContext<'_>| {
            let mut encoder = ctx.gpu.encoder("fill");
            drop(encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &ctx.target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(to),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            }));
            Ok(vec![encoder.finish()])
        })
    };
    let mut composer = Composer::new();
    composer.add(0, fill_frame(color(0.25, 0.5, 0.0, 1.0)));
    composer.add(10, Tint(passes));
    let (frame, depth) = (
        texture(&gpu, RGBA8),
        texture(&gpu, TextureFormat::Depth32Float),
    );
    fill(&gpu, &depth, color(0.5, 0.0, 0.0, 0.0));
    let mut target = RenderTarget::from_texture(&frame);
    target.depth = Some(view(&depth));
    let commands = validation_scope(&gpu, || {
        composer.compose(&gpu, &target, &RenderSnapshot::new(0))
    })
    .unwrap()
    .unwrap();
    gpu.queue.submit(commands);
    near(pixel(&gpu, &frame, 5, 5), [191, 128, 0, 255]);
}

/// A pass that adds a colour from a block to what is in `frame`.
fn tint(shader: PassShader) -> GamePassesDesc {
    GamePassesDesc {
        name: "tint".into(),
        externals: vec![PassExternal::new("frame", RGBA8)],
        buffer_externals: vec!["block".into()],
        passes: vec![
            GamePass::new("tint", shader)
                .buffer(0, 0, "block")
                .blended("frame", BLEND_ADD),
        ],
        ..Default::default()
    }
}

fn tint_shader(space: &str) -> PassShader {
    let source = format!(
        "struct Block {{ colors: array<vec4<f32>, 4>, at: vec4<u32> }}
         @group(0) @binding(0) var<{space}> block: Block;
         @fragment fn fs() -> @location(0) vec4<f32> {{ return block.colors[block.at.x]; }}"
    );
    PassShader::wgsl(source, "fs")
}

/// A [`tint_shader`] block that shows its second colour.
fn tint_block(r: f32, g: f32, b: f32) -> Vec<u8> {
    let mut colors = [0.0; 16];
    colors[4..8].copy_from_slice(&[r, g, b, 0.5]);
    let mut bytes = floats(&colors);
    bytes.extend([1u32, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
    bytes
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn runs_read_their_own_parts_of_the_games_buffers() {
    let gpu = Gpu::headless().unwrap();
    let frame = texture(&gpu, RGBA8);
    let frame_view = view(&frame);
    let externals = [("frame", &frame_view)];
    let buffer = |usage| {
        gpu.device.create_buffer(&BufferDescriptor {
            label: Some("blocks"),
            size: 1024,
            usage: usage | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    let staging = buffer(BufferUsages::COPY_SRC);
    let blocks = buffer(BufferUsages::UNIFORM | BufferUsages::STORAGE);
    gpu.queue
        .write_buffer(&staging, 256, &tint_block(0.5, 0.0, 0.0));
    gpu.queue
        .write_buffer(&staging, 512, &tint_block(0.0, 0.25, 0.0));
    let size = tint_block(0.0, 0.0, 0.0).len() as u64;
    let part = |start: u64| blocks.slice(start..start + size);

    for space in ["uniform", "storage, read"] {
        let mut passes = GamePasses::new(&gpu, tint(tint_shader(space))).unwrap();
        fill(&gpu, &frame, Color::TRANSPARENT);
        gpu.queue.write_buffer(&blocks, 0, &[0; 1024]);
        gpu.queue.submit([]);
        // Commands of the same submission write the blocks, and both runs
        // see their own.
        let mut encoder = gpu.encoder("game");
        encoder.copy_buffer_to_buffer(&staging, 0, &blocks, 0, 1024);
        let mut commands = vec![encoder.finish()];
        for start in [256, 512] {
            let buffers = [("block", part(start))];
            commands.push(passes.run_with(&gpu, SIZE, &externals, &buffers).unwrap());
        }
        gpu.queue.submit(commands);
        near(pixel(&gpu, &frame, 8, 4), [128, 64, 0, 255]);
    }

    let mut passes = GamePasses::new(&gpu, tint(tint_shader("uniform"))).unwrap();
    let mut fails = |buffers: &[(&str, BufferSlice)], says: &str| {
        let e = passes
            .run_with(&gpu, SIZE, &externals, buffers)
            .expect_err(says)
            .0;
        assert!(e.contains(says), "{e:?} does not say {says:?}");
    };
    fails(&[], "pass tint: buffer external `block` was not given");
    fails(
        &[("block", blocks.slice(256..272))],
        "`block` at (0, 0): the block has 80 bytes",
    );
    fails(&[("block", part(4))], "starts at byte 4");
    fails(&[("other", part(0))], "`other`");
    let e = passes.set_buffer(&gpu, "block", &[0; 4]).unwrap_err().0;
    assert!(e.contains("the game's to write"), "{e}");
    let mut twice = tint(tint_shader("uniform"));
    twice.buffers.push(PassBuffer::new("block", 80));
    let e = GamePasses::new(&gpu, twice).err().unwrap().0;
    assert!(e.contains("two buffers"), "{e}");
}

/// Shows one side of a target in the external `out`.
fn show(from: &str, side: Side) -> GamePass {
    GamePass::new(
        format!("show {from}"),
        wgsl("return textureSample(t, s, uv);"),
    )
    .bind(
        0,
        0,
        BindingSource::Texture {
            name: from.into(),
            side,
            sampler: PassSampler::NEAREST,
        },
    )
    .sampler(0, 1, PassSampler::NEAREST)
    .output("out")
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_sky_is_drawn_over_the_scene() {
    let gpu = Gpu::headless().unwrap();
    let desc = GamePassesDesc {
        targets: vec![PassTarget::new("scene", RGBA8).ping_pong()],
        externals: vec![PassExternal::new("out", RGBA8)],
        passes: vec![
            // Leaves out the left half.
            GamePass::new(
                "sun",
                wgsl("if uv.x < 0.5 { discard; } return vec4(1.0, 0.0, 0.0, 1.0);"),
            )
            .output_over("scene"),
            GamePass::new("glow", wgsl("return vec4(0.0, 0.0, 0.5, 0.0);"))
                .blended_over("scene", BLEND_ADD),
            show("scene", Side::Front),
        ],
        ..Default::default()
    };
    let mut passes = GamePasses::new(&gpu, desc.clone()).unwrap();
    passes.resize(&gpu, SIZE).unwrap();
    let scene = passes.target("scene", Side::Front).unwrap().clone();
    fill(&gpu, &scene, color(0.0, 1.0, 0.0, 1.0));
    let out = texture(&gpu, RGBA8);
    let views = [("out", &view(&out))];
    gpu.queue.submit([passes.run(&gpu, SIZE, &views).unwrap()]);
    near(pixel(&gpu, &out, 2, 2), [0, 255, 128, 255]);
    near(pixel(&gpu, &out, 13, 2), [255, 0, 128, 255]);
    near(
        pixel(&gpu, passes.target("scene", Side::Back).unwrap(), 2, 2),
        [0; 4],
    );

    // It can read the other side, but not the one it draws over.
    let with = |from, over| {
        let mut desc = desc.clone();
        desc.passes = vec![show("scene", from)];
        desc.passes[0].outputs = vec![PassOutput {
            name: "scene".into(),
            side: over,
            blend: None,
        }];
        GamePasses::new(&gpu, desc).map(|_| ())
    };
    with(Side::Front, Side::Back).unwrap();
    with(Side::Back, Side::Front).unwrap();
    for side in [Side::Front, Side::Back] {
        let e = with(side, side).unwrap_err().0;
        assert!(e.contains("reads the texture it writes"), "{e}");
    }
    let mut wrong = desc;
    wrong.passes[0].step.clears = vec![PassClear {
        name: "scene".into(),
        side: Side::Back,
        color: Color::BLACK,
        first_write: false,
    }];
    let e = GamePasses::new(&gpu, wrong).err().unwrap().0;
    assert!(e.contains("clears the back of `scene`"), "{e}");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn steps_over_the_same_targets_share_a_render_pass() {
    let gpu = Gpu::headless().unwrap();
    let red = "return vec4(0.25, 0.0, 0.0, 0.0);";
    let add = |name: &str, over: &str| GamePass::new(name, wgsl(red)).blended_over(over, BLEND_ADD);
    let desc = GamePassesDesc {
        name: "sky".into(),
        targets: vec![
            PassTarget::new("sky", RGBA8).ping_pong(),
            PassTarget::new("other", RGBA8),
        ],
        externals: vec![PassExternal::new("out", RGBA8)],
        passes: vec![
            add("a", "sky").clear_side("sky", Side::Front, color(0.0, 1.0, 0.0, 1.0)),
            add("b", "sky"),
            add("c", "sky"),
            show("sky", Side::Front),
        ],
        ..Default::default()
    };
    let run = |change: &dyn Fn(&mut Vec<GamePass>)| {
        let mut desc = desc.clone();
        change(&mut desc.passes);
        let mut passes = GamePasses::new(&gpu, desc).unwrap();
        let out = texture(&gpu, RGBA8);
        let views = [("out", &view(&out))];
        gpu.queue.submit([passes.run(&gpu, SIZE, &views).unwrap()]);
        (pixel(&gpu, &out, 3, 3), passes.render_passes())
    };
    // Three over the sky, and one that shows it.
    assert_eq!(run(&|_| {}), ([192, 255, 0, 255], 2));
    // One in between that is off changes nothing.
    let off = run(&|p| {
        let mut off = add("off", "other");
        off.step.enabled = false;
        p.insert(1, off);
    });
    assert_eq!(off, ([192, 255, 0, 255], 2));
    // A clear starts over, in a pass of its own.
    let cleared = run(&|p| p[1].step.clears = p[0].step.clears.clone());
    assert_eq!(cleared, ([128, 255, 0, 255], 3));
    // Something else in between.
    let between = run(&|p| p.insert(1, add("d", "other")));
    assert_eq!(between, ([192, 255, 0, 255], 4));
    // The other side is another texture: the last two draw into that one.
    let flipped = run(&|p| p[0].step.flips = vec!["sky".into()]);
    assert_eq!(flipped, ([128, 0, 0, 0], 3));
    // What a step reads has to be stored first.
    let read = run(&|p| {
        let mut back = show("sky", Side::Back);
        back.name = "read".into();
        back.outputs = add("", "sky").outputs;
        p[0].step.flips = vec!["sky".into()];
        p.insert(1, back);
    });
    assert_eq!(read, ([192, 255, 0, 255], 3));

    // Each has a time of its own, but only while they are timed.
    let mut passes = GamePasses::new(&gpu, desc).unwrap();
    let mut timed = || {
        let out = texture(&gpu, RGBA8);
        let views = [("out", &view(&out))];
        let mut commands = Vec::new();
        let steps = GpuSteps::begin(&gpu, &mut commands);
        let mut encoder = gpu.encoder("frame");
        let run = passes.record_steps(&gpu, &mut encoder, SIZE, &views, &[], &steps);
        run.unwrap();
        commands.push(encoder.finish());
        let times = steps.finish(&mut commands);
        gpu.queue.submit(commands);
        gpu.wait().unwrap();
        assert_eq!(pixel(&gpu, &out, 3, 3), [192, 255, 0, 255]);
        (times, passes.render_passes())
    };
    assert_eq!(timed(), (None, 2));
    gpu.set_gpu_timestamps(true);
    if gpu.gpu_timestamps_supported() {
        let (times, count) = timed();
        let times = times.unwrap();
        let names = times.get().unwrap().iter().map(|step| step.name.as_str());
        let expected = ["sky: a", "sky: b", "sky: c", "sky: show sky"];
        assert_eq!((names.collect::<Vec<_>>(), count), (expected.into(), 4));
    }
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn steps_draw_into_the_frames_open_pass() {
    let gpu = Gpu::headless().unwrap();
    let depth_format = TextureFormat::Depth32Float;
    let normal_format = TextureFormat::Bgra8Unorm;
    let formats = PassFormats {
        colors: vec![RGBA8, normal_format],
        depth: Some(depth_format),
        samples: 1,
    };
    let add = |name: &str| {
        GamePass::new(name, wgsl("return vec4(0.25, 0.0, 0.0, 0.0);"))
            .blended_over("out", BLEND_ADD)
            .within(formats.clone())
    };
    let desc = GamePassesDesc {
        name: "fades".into(),
        targets: vec![PassTarget::new("mask", RGBA8)],
        externals: vec![
            PassExternal::new("out", RGBA8),
            PassExternal::new("in", RGBA8),
        ],
        passes: vec![add("a"), add("b")],
        ..Default::default()
    };
    // Reads `in`, and adds what it finds.
    let read = || {
        let mut read = show("in", Side::Front);
        read.outputs = add("").outputs;
        read.within(formats.clone())
    };
    // The picture and how many passes of their own the steps took.
    let run = |change: &dyn Fn(&mut Vec<GamePass>), with_normals: bool, reads_out: bool| {
        let mut desc = desc.clone();
        change(&mut desc.passes);
        let mut passes = GamePasses::new(&gpu, desc).unwrap();
        let [out, other] = [0, 1].map(|_| texture(&gpu, RGBA8));
        let (normals, depth) = (texture(&gpu, normal_format), texture(&gpu, depth_format));
        let [out_view, other_view, normals_view, depth_view] =
            [&out, &other, &normals, &depth].map(view);
        fill(&gpu, &other, color(0.0, 0.0, 0.5, 0.0));
        let read = if reads_out { &out_view } else { &other_view };
        let snapshot = RenderSnapshot::new(0);
        let record = |frame: &mut FrameRecorder<'_>| {
            let blue = Some(color(0.0, 0.0, 0.25, 1.0));
            let green = Some(color(0.0, 1.0, 0.0, 1.0));
            let mut colors = vec![(&out_view, green)];
            if with_normals {
                colors.push((&normals_view, blue));
            }
            // What the game sets doesn't count for the steps.
            let pass = frame.clear_into(&colors, Some((&depth_view, Some(0.5))));
            pass.set_scissor_rect(0, 0, 1, 1);
            pass.set_viewport(0.0, 0.0, 1.0, 1.0, 0.0, 1.0);
            let views = [("out", &out_view), ("in", read)];
            passes.record_frame(frame, SIZE, &views, &[])?;
            // The game goes on.
            let colors: Vec<_> = colors.iter().map(|(view, _)| *view).collect();
            frame.pass_into(&colors, Some(&depth_view), SIZE);
            Ok(())
        };
        let work = validation_scope(&gpu, || {
            FrameRecorder::without_target(&gpu, &snapshot, record)
        });
        gpu.queue.submit(work.unwrap().unwrap().commands);
        gpu.wait().unwrap();
        if with_normals {
            let stay = pixel(&gpu, &normals, 3, 3);
            assert_eq!(stay, [0, 0, 64, 255], "the normals stay");
        }
        (pixel(&gpu, &out, 3, 3), passes.render_passes())
    };
    let as_it_is = |_: &mut Vec<GamePass>| {};
    let drawn = [128, 255, 0, 255];
    assert_eq!(run(&as_it_is, true, false), (drawn, 0));
    // A step that isn't made for the pass takes one of its own, and those
    // after it join that.
    assert_eq!(run(&as_it_is, false, false), (drawn, 1));
    assert_eq!(run(&|p| p[0].within.clear(), true, false), (drawn, 1));
    assert_eq!(run(&|p| p[1].within.clear(), true, false), (drawn, 1));
    // So does one that clears.
    let clears = |p: &mut Vec<GamePass>| {
        p[0] = add("a").clear_side("out", Side::Front, color(0.0, 0.0, 1.0, 1.0));
    };
    assert_eq!(run(&clears, true, false), ([128, 0, 255, 255], 1));
    // One that draws to something else.
    let elsewhere = |p: &mut Vec<GamePass>| {
        let mut other = add("mask");
        other.outputs[0].name = "mask".into();
        p.insert(1, other);
    };
    assert_eq!(run(&elsewhere, true, false), (drawn, 2));
    // It may read any texture that the pass doesn't draw to.
    assert_eq!(
        run(&|p| p[1] = read(), true, false),
        ([64, 255, 128, 255], 0)
    );

    // Only passes that begin with the outputs can be drawn in.
    let wrong = |change: &dyn Fn(&mut PassFormats)| {
        let mut desc = desc.clone();
        change(&mut desc.passes[0].within[0]);
        GamePasses::new(&gpu, desc).is_err()
    };
    assert!(!wrong(&|_| {}));
    assert!(wrong(&|formats| formats.colors.reverse()));
    assert!(wrong(&|formats| formats.colors.clear()));
    assert!(wrong(&|formats| formats.samples = 4));
}

/// A picture with a depth goes into a scene that has one.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_pass_writes_depth() {
    let gpu = Gpu::headless().unwrap();
    // Red on the left at a depth of 0.25, and on the right at 0.75.
    let split = |color: bool| {
        let (field, value) = match color {
            true => (
                "@location(0) color: vec4<f32>,",
                "vec4(1.0, 0.0, 0.0, 1.0), ",
            ),
            false => ("", ""),
        };
        let source = format!(
            "struct Out {{ {field} @builtin(frag_depth) depth: f32 }}
            @fragment fn fs(@builtin(position) at: vec4<f32>) -> Out {{
                return Out({value}select(0.75, 0.25, at.x < 8.0));
            }}"
        );
        PassShader::wgsl(source, "fs")
    };
    // Green where the depth is less than a half.
    let near = "@group(0) @binding(0) var depth: texture_depth_2d;
        @fragment fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
            let d = textureLoad(depth, vec2<i32>(at.xy), 0);
            return vec4(0.0, select(0.0, 1.0, d < 0.45), select(0.0, 1.0, d > 0.55), 1.0);
        }";
    let show = GamePass::new("show", PassShader::wgsl(near, "fs"))
        .texture(0, 0, "read", PassSampler::NEAREST)
        .output("shown");
    const LESS: CompareFunction = CompareFunction::Less;
    for format in [
        TextureFormat::Depth32Float,
        TextureFormat::Depth24PlusStencil8,
    ] {
        let formats = PassFormats {
            colors: vec![RGBA8],
            depth: Some(format),
            samples: 1,
        };
        let desc = |pass: GamePass| GamePassesDesc {
            name: "land".into(),
            externals: vec![
                PassExternal::new("out", RGBA8),
                PassExternal::new("shown", RGBA8),
                PassExternal::new("depth", format),
                PassExternal::new("read", format),
            ],
            passes: vec![pass.within(formats.clone()), show.clone()],
            ..Default::default()
        };
        // What the pass left of green at a depth of 0.5, left and right, and
        // the depths there; and how many render passes it took.
        let run = |pass: GamePass, in_frame: bool| {
            let mut passes = GamePasses::new(&gpu, desc(pass)).unwrap();
            let [out, shown] = [0, 1].map(|_| texture(&gpu, RGBA8));
            let depth = texture(&gpu, format);
            let [out_view, shown_view, depth_view] = [&out, &shown, &depth].map(view);
            let read = depth.create_view(&TextureViewDescriptor {
                aspect: TextureAspect::DepthOnly,
                ..Default::default()
            });
            let views = [
                ("out", &out_view),
                ("shown", &shown_view),
                ("depth", &depth_view),
                ("read", &read),
            ];
            let snapshot = RenderSnapshot::new(0);
            let record = |frame: &mut FrameRecorder<'_>| {
                let green = Some(color(0.0, 1.0, 0.0, 1.0));
                frame.clear_into(&[(&out_view, green)], Some((&depth_view, Some(0.5))));
                if !in_frame {
                    frame.encoder();
                }
                passes.record_frame(frame, SIZE, &views, &[])
            };
            let work = validation_scope(&gpu, || {
                FrameRecorder::without_target(&gpu, &snapshot, record)
            });
            gpu.queue.submit(work.unwrap().unwrap().commands);
            gpu.wait().unwrap();
            let both = |texture: &Texture| [2, 12].map(|x| pixel(&gpu, texture, x, 3));
            (both(&out), both(&shown), passes.render_passes())
        };
        let (red, green, blue) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]);
        let land = |compare| {
            let land = GamePass::new("land", split(true));
            land.output_over("out").depth("depth", compare)
        };
        for in_frame in [true, false] {
            let took = if in_frame { 1 } else { 2 };
            // In front only on the left, where its depth counts from then on.
            let all = run(land(LESS), in_frame);
            assert_eq!(all, ([red, green], [green, [0, 0, 0, 255]], took));
            let all = run(land(CompareFunction::Always), in_frame);
            assert_eq!(all, ([red, red], [green, blue], took));
        }
        // Depth alone.
        let alone = GamePass::new("land", split(false)).depth("depth", CompareFunction::Always);
        let mut own = GamePasses::new(&gpu, desc(alone.clone())).unwrap();
        assert!(own.run(&gpu, SIZE, &[]).is_err(), "no view was given");
        assert_eq!(run(alone, false), ([green; 2], [green, blue], 2));

        let message = |pass: GamePass| match GamePasses::new(&gpu, desc(pass)) {
            Ok(_) => String::new(),
            Err(e) => e.to_string(),
        };
        assert_eq!(message(land(LESS)), "");
        assert!(message(land(LESS).depth("out", LESS)).contains("no depth format"));
        assert!(message(land(LESS).depth("gone", LESS)).contains("is named `gone`"));
        let mut reads = show.clone().output_over("out").depth("read", LESS);
        reads.outputs.remove(0);
        reads.name = "reads".into();
        assert!(message(reads).contains("reads the depth it writes"));
        let mut other = desc(land(LESS));
        other.passes[0].within[0].depth = None;
        assert!(GamePasses::new(&gpu, other).is_err(), "another depth");
    }
}

/// Programs are compiled on several threads.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn many_passes_keep_their_order() {
    let gpu = Gpu::headless().unwrap();
    // Each halves what is there and adds its own part.
    let halve = BlendState {
        color: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::SrcAlpha,
            operation: BlendOperation::Add,
        },
        alpha: BlendComponent::REPLACE,
    };
    let pass = |i: usize| {
        let body = format!("return vec4({}, 0.0, 0.0, 0.5);", (i % 5) as f32 / 10.0);
        GamePass::new(format!("p{i}"), wgsl(&body)).blended("out", halve)
    };
    let desc = GamePassesDesc {
        name: "many".into(),
        externals: vec![PassExternal::new("out", RGBA8)],
        passes: (0..24).map(pass).collect(),
        ..Default::default()
    };
    let draws = |passes: &mut GamePasses| {
        let out = texture(&gpu, RGBA8);
        fill(&gpu, &out, Color::BLACK);
        let run = passes.run(&gpu, SIZE, &[("out", &view(&out))]);
        gpu.queue.submit([run.unwrap()]);
        pixel(&gpu, &out, 3, 3)
    };
    let red = |order: &[usize]| {
        let red = order
            .iter()
            .fold(0.0, |red, i| red / 2.0 + (i % 5) as f64 / 10.0);
        [(red * 255.0).round() as u8, 0, 0, 128]
    };
    let mut passes = GamePasses::new(&gpu, desc.clone()).unwrap();
    near(draws(&mut passes), red(&(0..24).collect::<Vec<_>>()));

    // Old and new ones take turns.
    let order: Vec<usize> = (0..24).rev().flat_map(|i| [i, i + 100]).collect();
    let mut changed = desc.clone();
    changed.passes = order.iter().map(|i| pass(*i)).collect();
    passes.set_passes(&gpu, changed, None).unwrap();
    near(draws(&mut passes), red(&order));

    // The first mistake is the one that is told, whichever is found first.
    let mut wrong = desc;
    for i in [20, 9, 11] {
        // Only the device finds this one.
        wrong.passes[i].outputs[0].blend = Some(BlendState {
            color: BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::SrcAlpha,
                operation: BlendOperation::Max,
            },
            ..halve
        });
    }
    wrong.passes[21].outputs[0].name = "nope".into();
    let told = GamePasses::new(&gpu, wrong.clone()).err().unwrap().0;
    assert!(told.starts_with("pass p9: "), "{told}");
    wrong.passes[3].name = "p2".into();
    let told = GamePasses::new(&gpu, wrong).err().unwrap().0;
    assert_eq!(told, "two passes are named `p2`");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_step_needs_no_program() {
    let gpu = Gpu::headless().unwrap();
    let red = color(1.0, 0.0, 0.0, 1.0);
    let green = color(0.0, 1.0, 0.0, 1.0);
    // More than one pass can draw into, of many sizes and two formats.
    let mut begin = GamePass::step("begin")
        .clear("sides", red)
        .clear_side("sides", Side::Front, green)
        .clear("out", green);
    let mut targets = vec![PassTarget::new("sides", RGBA8).ping_pong().mipmaps()];
    for i in 0..10 {
        let format = [RGBA8, TextureFormat::Rgba16Float][i % 2];
        let size = 4 + i as u32;
        targets.push(PassTarget::new(format!("t{i}"), format).fixed(size, size));
        begin = begin.clear(format!("t{i}"), red);
    }
    let desc = GamePassesDesc {
        targets,
        externals: vec![
            PassExternal::new("out", RGBA8),
            PassExternal::new("depth", TextureFormat::Depth32Float),
        ],
        passes: vec![begin, GamePass::step("mips").mips("sides").flip("sides")],
        ..Default::default()
    };
    let mut passes = GamePasses::new(&gpu, desc.clone()).unwrap();
    let missing = passes.run(&gpu, SIZE, &[]).unwrap_err().0;
    assert!(missing.contains("`out` was not given"), "{missing}");
    let out = texture(&gpu, RGBA8);
    let views = [("out", &view(&out))];
    gpu.queue.submit([passes.run(&gpu, SIZE, &views).unwrap()]);
    near(pixel(&gpu, &out, 1, 1), [0, 255, 0, 255]);
    for i in (0..10).step_by(2) {
        let target = passes.target(&format!("t{i}"), Side::Front).unwrap();
        near(pixel(&gpu, target, 3, 3), [255, 0, 0, 255]);
    }
    // Its mips were made while it was the front, then the sides flipped.
    let [front, back] =
        [Side::Front, Side::Back].map(|side| passes.target("sides", side).unwrap().clone());
    near(pixel(&gpu, &front, 1, 1), [255, 0, 0, 255]);
    near(pixel(&gpu, &back, 1, 1), [0, 255, 0, 255]);
    // `out` and both sides are of one size, the ten others of ten sizes.
    assert_eq!(passes.render_passes(), 11);

    let fails = |pass: GamePass, says: &str| {
        let mut desc = desc.clone();
        desc.targets
            .push(PassTarget::new("volume", RGBA8).volume(4, 4, 4));
        desc.passes = vec![pass];
        let e = GamePasses::new(&gpu, desc).err().expect(says).0;
        assert!(e.contains(says), "{e:?} does not say {says:?}");
    };
    fails(GamePass::step("s").clear("depth", red), "not `depth`");
    fails(GamePass::step("s").clear("volume", red), "not `volume`");
    fails(GamePass::step("s").output("out"), "without a program");
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn targets_and_buffers_outlive_the_passes() {
    let gpu = Gpu::headless().unwrap();
    let base = GamePassesDesc {
        targets: vec![
            PassTarget::new("history", RGBA8).ping_pong(),
            PassTarget::new("resized", RGBA8),
        ],
        ..Default::default()
    };
    // The targets are there before the formats of the externals are known.
    let mut passes = GamePasses::new(&gpu, base.clone()).unwrap();
    passes.resize(&gpu, SIZE).unwrap();
    let history = |passes: &GamePasses, side| passes.target("history", side).unwrap().clone();
    let (first, second) = (history(&passes, Side::Front), history(&passes, Side::Back));
    fill(&gpu, &first, color(0.0, 1.0, 0.0, 1.0));

    let tint = |factor: f32| {
        let source = format!(
            "@group(0) @binding(0) var<uniform> tint: vec4<f32>;
             @fragment fn fs() -> @location(0) vec4<f32> {{ return tint * {factor}; }}"
        );
        GamePass::new("tint", PassShader::wgsl(source, "fs"))
            .buffer(0, 0, "tint")
            .output("resized")
    };
    let mut desc = base;
    desc.externals = vec![PassExternal::new("out", RGBA8)];
    desc.buffers = vec![PassBuffer::new("tint", 16)];
    desc.targets[1] = PassTarget::new("resized", RGBA8).scale(0.5);
    desc.passes = vec![
        GamePass::step("flip").flip("history"),
        show("history", Side::Back),
        tint(1.0),
    ];
    let old = passes.target("resized", Side::Front).unwrap().clone();
    passes.set_passes(&gpu, desc.clone(), None).unwrap();
    assert_eq!(history(&passes, Side::Front), first);
    assert!(passes.target("resized", Side::Front).is_none());
    let out = texture(&gpu, RGBA8);
    let draw = |passes: &mut GamePasses| {
        let views = [("out", &view(&out))];
        gpu.queue.submit([passes.run(&gpu, SIZE, &views).unwrap()]);
        let tint = passes.target("resized", Side::Front).unwrap();
        (pixel(&gpu, &out, 3, 3), pixel(&gpu, tint, 1, 1))
    };
    let half = floats(&[0.5, 0.5, 0.5, 1.0]);
    passes.set_buffer(&gpu, "tint", &half).unwrap();
    let (shown, tinted) = draw(&mut passes);
    near(shown, [0, 255, 0, 255]);
    near(tinted, [128, 128, 128, 255]);
    assert_ne!(passes.target("resized", Side::Front).unwrap(), &old);
    // Flipped once.
    assert_eq!(history(&passes, Side::Front), second);

    // An error leaves everything as it was.
    let mut wrong = desc.clone();
    wrong.passes.push(show("nothing", Side::Front));
    assert!(passes.set_passes(&gpu, wrong, None).is_err());
    assert_eq!(passes.pass_names().count(), 3);

    // Made on another thread, while these go on. It has buffers of its own
    // until it takes over.
    desc.passes[2] = tint(0.5);
    let next = std::thread::scope(|scope| {
        let next = scope.spawn(|| GamePasses::new(&gpu, desc.clone()).unwrap());
        draw(&mut passes);
        next.join().unwrap()
    });
    assert_eq!(history(&passes, Side::Front), first);
    passes.replace(next);
    assert_eq!(history(&passes, Side::Front), first);
    let (_, tinted) = draw(&mut passes);
    near(tinted, [64, 64, 64, 128]);
}

/// What fits in one render pass is cleared in one.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn a_step_clears_textures_of_one_size_together() {
    let gpu = Gpu::headless().unwrap();
    let limits = gpu.device.limits();
    let shade = |i: usize| color(i as f64 / 16.0, 0.0, 0.0, 1.0);
    let shown = |i: usize| [(i as f64 / 16.0 * 255.0).round() as u8, 0, 0, 255];
    // The step clears each of `names` to a shade of its own. Says how many
    // render passes that takes, and how a texture looks.
    let run = |targets: Vec<PassTarget>, names: &[&str]| {
        let clear = |step: GamePass, (i, name): (usize, &&str)| step.clear(*name, shade(i));
        let desc = GamePassesDesc {
            targets,
            externals: vec![PassExternal::new("a", RGBA8), PassExternal::new("b", RGBA8)],
            passes: vec![
                names
                    .iter()
                    .enumerate()
                    .fold(GamePass::step("begin"), clear),
            ],
            ..Default::default()
        };
        let mut passes = GamePasses::new(&gpu, desc).unwrap();
        // Two names for the same texture.
        let out = texture(&gpu, RGBA8);
        let views = [("a", &view(&out)), ("b", &view(&out))];
        gpu.queue.submit([passes.run(&gpu, SIZE, &views).unwrap()]);
        (passes, out)
    };
    let targets = |format, count: usize| -> Vec<_> {
        let target = |i| PassTarget::new(format!("t{i}"), format).fixed(16, 16);
        (0..count).map(target).collect()
    };
    let names: Vec<_> = (0..10).map(|i| format!("t{i}")).collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();

    for (format, bytes) in [(RGBA8, 8), (TextureFormat::Rgba32Float, 16)] {
        let (passes, _) = run(targets(format, 10), &names);
        let fit = limits
            .max_color_attachments
            .min(limits.max_color_attachment_bytes_per_sample / bytes);
        assert_eq!(passes.render_passes(), 10_u32.div_ceil(fit), "{format:?}");
        if format == RGBA8 {
            for (i, name) in names.iter().enumerate() {
                let target = passes.target(name, Side::Front).unwrap();
                near(pixel(&gpu, target, 3, 3), shown(i));
            }
        }
    }

    // Other sizes go on their own, mips and an order that mixes them don't matter.
    let mut mixed = targets(RGBA8, 4);
    mixed[1] = mixed[1].clone().fixed(8, 8);
    mixed[2] = mixed[2].clone().mipmaps();
    let (passes, _) = run(mixed, &names[..4]);
    assert_eq!(passes.render_passes(), 2);
    for (i, name) in names[..4].iter().enumerate() {
        let target = passes.target(name, Side::Front).unwrap();
        near(pixel(&gpu, target, 3, 3), shown(i));
    }

    // The last of several values stays.
    let (passes, out) = run(vec![], &["a", "b", "a", "b"]);
    assert_eq!(passes.render_passes(), 4);
    near(pixel(&gpu, &out, 3, 3), shown(3));
}
