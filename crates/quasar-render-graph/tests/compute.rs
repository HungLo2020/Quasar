//! Compute passes with the game's own programs (`--include-ignored` on a
//! Vulkan device).
#![cfg(feature = "spirv")]
use quasar_frame::{Gpu, read_rgba, texture_2d};
use quasar_render_graph::passes::*;
use vulkanic_gal::*;

const RGBA8: TextureFormat = TextureFormat::Rgba8Unorm;
const VOLUME: TextureFormat = TextureFormat::Rgba16Float;
const SIZE: (u32, u32) = (16, 8);

fn spread() -> PassShader {
    let bytes = include_bytes!("programs/spread.comp.spv")
        .as_chunks::<4>()
        .0;
    PassShader::spirv(bytes.iter().map(|c| u32::from_le_bytes(*c)).collect())
}

/// Shows the front layer of the volume in red, the runs in green and what the
/// program wrote into its write-only buffer in blue.
const SHOW: &str = "
    @group(0) @binding(0) var light: texture_3d<f32>;
    @group(0) @binding(1) var s: sampler;
    @group(0) @binding(2) var<storage, read> runs: u32;
    @group(0) @binding(3) var<storage, read> last: u32;
    @fragment fn fs(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
        let light = textureSampleLevel(light, s, vec3(uv, 0.25), 0.0);
        return vec4(light.r, f32(runs) / 255.0, f32(last) / 255.0, 1.0);
    }";

/// One compute program that spreads light, and a pass that shows it.
fn light() -> GamePassesDesc {
    GamePassesDesc {
        name: "light".into(),
        externals: vec![PassExternal::new("frame", RGBA8)],
        targets: vec![PassTarget::new("light", VOLUME).volume(8, 4, 2).ping_pong()],
        buffers: vec![
            PassBuffer::new("runs", 4),
            PassBuffer::new("last", 4),
            PassBuffer::new("lamp", 16),
        ],
        passes: vec![
            GamePass::compute("spread", spread(), [2, 1, 1])
                .image(0, 0, "light", Side::Front)
                .image(0, 1, "light", Side::Back)
                .buffer(0, 2, "runs")
                .buffer(0, 3, "lamp")
                .buffer(0, 4, "last")
                .flip("light"),
            GamePass::new("show", PassShader::wgsl(SHOW, "fs"))
                .texture(0, 0, "light", PassSampler::NEAREST)
                .sampler(0, 1, PassSampler::NEAREST)
                .buffer(0, 2, "runs")
                .buffer(0, 3, "last")
                .output("frame"),
        ],
        ..Default::default()
    }
}

fn frame(gpu: &Gpu) -> Texture {
    let usage = TextureUsages::RENDER_ATTACHMENT
        | TextureUsages::STORAGE_BINDING
        | TextureUsages::COPY_DST
        | TextureUsages::COPY_SRC;
    texture_2d(&gpu.device, "frame", SIZE.0, SIZE.1, RGBA8, usage).unwrap()
}

/// Runs the passes and gives one row of the frame, one pixel for each cell.
fn row(gpu: &Gpu, passes: &mut GamePasses, frame: &Texture) -> Vec<[u8; 4]> {
    let view = frame.create_view(&Default::default());
    let commands = passes.run(gpu, SIZE, &[("frame", &view)]).unwrap();
    gpu.queue.submit([commands]);
    let rgba = read_rgba(gpu, frame).unwrap();
    let pixels = rgba[..SIZE.0 as usize * 4].as_chunks::<4>().0;
    pixels.iter().step_by(2).copied().collect()
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn light_spreads_through_a_volume_and_later_passes_sample_it() {
    let gpu = Gpu::headless().unwrap();
    let mut passes = GamePasses::new(&gpu, light()).unwrap();
    let lamp = [1.0f32, 0.0, 0.0, 0.0].map(f32::to_le_bytes).concat();
    passes.set_buffer(&gpu, "lamp", &lamp).unwrap();
    let frame = frame(&gpu);
    let red = |passes: &mut GamePasses| {
        let row = row(&gpu, passes, &frame);
        let red: Vec<u8> = row.iter().map(|p| p[0]).collect();
        assert_eq!(row[0][2], 7);
        (red, row[0][1])
    };
    // Each run is seen by the full-screen pass after it. The buffer that the
    // program counts in is kept too.
    assert_eq!(red(&mut passes), (vec![255, 0, 0, 0, 0, 0, 0, 0], 1));
    assert_eq!(red(&mut passes), (vec![255, 128, 0, 0, 0, 0, 0, 0], 2));
    assert_eq!(red(&mut passes), (vec![255, 128, 64, 0, 0, 0, 0, 0], 3));

    // Half of the groups: only the first four cells of the back side are
    // written, the others hold what they held two runs ago.
    passes.step_mut("spread").unwrap().groups = [1, 1, 1];
    assert_eq!(red(&mut passes), (vec![255, 128, 64, 32, 0, 0, 0, 0], 4));
    assert_eq!(red(&mut passes), (vec![255, 128, 64, 32, 0, 0, 0, 0], 5));
    passes.step_mut("spread").unwrap().groups = [2, 1, 1];
    assert_eq!(red(&mut passes), (vec![255, 128, 64, 32, 16, 0, 0, 0], 6));
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn programs_write_the_games_own_textures() {
    let gpu = Gpu::headless().unwrap();
    let paint = "
        @group(0) @binding(0) var frame: texture_storage_2d<rgba8unorm, write>;
        @compute @workgroup_size(8, 8) fn cs(@builtin(global_invocation_id) at: vec3<u32>) {
            textureStore(frame, at.xy, vec4(f32(at.x) / 15.0, 0.0, 1.0, 1.0));
        }";
    let desc = GamePassesDesc {
        name: "paint".into(),
        externals: vec![PassExternal::new("frame", RGBA8)],
        passes: vec![
            GamePass::compute("paint", PassShader::wgsl(paint, "cs"), [2, 1, 1]).image(
                0,
                0,
                "frame",
                Side::Front,
            ),
        ],
        ..Default::default()
    };
    let mut passes = GamePasses::new(&gpu, desc).unwrap();
    let row = row(&gpu, &mut passes, &frame(&gpu));
    assert_eq!((row[0], row[7]), ([0, 0, 255, 255], [238, 0, 255, 255]));
}

/// Compiling is what takes long, and it needs no frame: a game does it on
/// another thread.
#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn passes_are_compiled_on_another_thread() {
    let gpu = Gpu::headless().unwrap();
    let mut passes = std::thread::scope(|s| {
        let made = s.spawn(|| GamePasses::new(&gpu, light()));
        made.join().unwrap().unwrap()
    });
    assert_eq!(row(&gpu, &mut passes, &frame(&gpu))[0][1], 1);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn mistakes_in_compute_passes_are_errors() {
    let gpu = Gpu::headless().unwrap();
    let fails = |change: &dyn Fn(&mut GamePassesDesc), says: &str| {
        let mut desc = light();
        change(&mut desc);
        let e = GamePasses::new(&gpu, desc).err().expect(says).0;
        assert!(e.contains(says), "{e:?} does not say {says:?}");
    };
    fails(
        &|d| d.passes[0].outputs = d.passes[1].outputs.clone(),
        "pass spread: a compute pass writes images",
    );
    fails(
        &|d| d.passes[0].vertex = Some(spread()),
        "no vertex program",
    );
    fails(
        &|d| d.passes[1].outputs[0].name = "light".into(),
        "can't draw into the volume `light`",
    );
    fails(
        &|d| d.targets[0].ping_pong = false,
        "only ping-pong targets have a back side",
    );
    fails(&|d| d.targets[0].mipmaps = true, "no mips for volumes");
    fails(&|d| d.targets[0].format = RGBA8, "pass spread: ");
    fails(
        &|d| {
            d.passes[0].bindings[1].source = BindingSource::Texture {
                name: "light".into(),
                side: Side::Back,
                sampler: PassSampler::NEAREST,
            }
        },
        "`to` at (0, 1): the shader has a Image",
    );

    let mut passes = GamePasses::new(&gpu, light()).unwrap();
    passes.step_mut("spread").unwrap().groups = [u32::MAX, 1, 1];
    let view = frame(&gpu).create_view(&Default::default());
    let e = passes.run(&gpu, SIZE, &[("frame", &view)]).unwrap_err().0;
    assert!(e.contains("65535") || e.contains("limit"), "{e}");
}

/// Clears the frame to one colour, as a pass of the game's own.
fn clear(encoder: &mut CommandEncoder, frame: &TextureView, color: Color) {
    drop(encoder.begin_render_pass(&RenderPassDescriptor {
        color_attachments: &[Some(RenderPassColorAttachment {
            view: frame,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: LoadOp::Clear(color),
                store: StoreOp::Store,
            },
        })],
        ..Default::default()
    }));
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn passes_go_between_the_games_own_commands() {
    let gpu = Gpu::headless().unwrap();
    let mut passes = GamePasses::new(&gpu, light()).unwrap();
    let copy = frame(&gpu);
    let frame = frame(&gpu);
    let view = frame.create_view(&Default::default());
    let externals = [("frame", &view)];

    let mut encoder = gpu.encoder("game");
    clear(&mut encoder, &view, Color::WHITE);
    // A mistake records nothing, and nothing flips.
    let e = passes.record(&gpu, &mut encoder, SIZE, &[], &[]);
    assert!(e.unwrap_err().0.contains("`frame` was not given"));
    // Twice in one encoder: the runs that the program counts go up.
    for _ in 0..2 {
        passes
            .record(&gpu, &mut encoder, SIZE, &externals, &[])
            .unwrap();
    }
    encoder.copy_texture_to_texture(frame.as_image_copy(), copy.as_image_copy(), frame.size());
    clear(&mut encoder, &view, Color::GREEN);
    gpu.queue.submit([encoder.finish()]);

    let first = |texture| read_rgba(&gpu, texture).unwrap()[..4].to_vec();
    assert_eq!(first(&copy), [0, 2, 7, 255]);
    assert_eq!(first(&frame), [0, 255, 0, 255]);
}
