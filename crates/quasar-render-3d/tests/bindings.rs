//! `ProgramBindings`: textures, samplers and buffers given to a program as
//! data.
use quasar_frame::{Gpu, TextureDesc};
use quasar_render_3d::*;
use vulkanic_gal::*;

const COLOR: TextureFormat = TextureFormat::Rgba8Unorm;

/// Fills the target with one colour from everything in group 1.
const PROGRAM: &str = "
@group(1) @binding(0) var picture: texture_2d<f32>;
@group(1) @binding(1) var smooth_sampler: sampler;
@group(1) @binding(2) var<storage, read> lights: array<vec4<f32>>;
@group(1) @binding(3) var<uniform> tint: vec4<f32>;
@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4(f32(i & 1u) * 4.0 - 1.0, f32(i >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}
@fragment fn fs_main() -> @location(0) vec4<f32> {
    return textureSample(picture, smooth_sampler, vec2(0.5)) * tint + lights[0];
}
@fragment fn fs_tint() -> @location(0) vec4<f32> { return tint; }
@fragment fn fs_far(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> { return far_tint; }
@group(2) @binding(5) var<uniform> far_tint: vec4<f32>;
";

struct Scene {
    gpu: Gpu,
    renderer: RecordRenderer,
    batch: RecordBatch,
    target: Texture,
    lights: Buffer,
}

fn bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

impl Scene {
    fn new() -> Self {
        use vulkanic_gal::util::DeviceExt;
        let gpu = Gpu::headless().unwrap();
        let renderer = RecordRenderer::new(&gpu);
        let mut batch = renderer.batch(&gpu, 16).unwrap();
        batch.write(&gpu, &[0; 32]).unwrap();
        let usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC;
        let target = quasar_frame::texture_2d(&gpu.device, "target", 4, 4, COLOR, usage).unwrap();
        let mut lights = vec![0.0; 128];
        lights[..4].copy_from_slice(&[0.0, 0.0, 0.2, 0.0]);
        lights[64..68].copy_from_slice(&[0.0, 0.0, 0.4, 0.0]);
        let lights = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: None,
            contents: &bytes(&lights),
            usage: BufferUsages::STORAGE,
        });
        Self {
            gpu,
            renderer,
            batch,
            target,
            lights,
        }
    }

    fn program(&mut self, fragment: &str) -> RecordProgramId {
        let program = RecordProgram {
            fragment_entry: Some(fragment.into()),
            blend: vec![Some(BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::One,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent::REPLACE,
            })],
            ..RecordProgram::wgsl(PROGRAM, RecordVertices::Instanced(3))
        };
        self.renderer.add_program(&self.gpu, program).unwrap()
    }

    fn picture(&self, format: TextureFormat, texel: &[u8]) -> TextureView {
        TextureDesc::new("picture", format, (1, 1))
            .filled(&self.gpu, texel)
            .unwrap()
            .create_view(&Default::default())
    }

    fn pass(&self) -> RecordPass {
        RecordPass {
            label: "bindings".into(),
            targets: vec![PassTarget {
                view: self.target.create_view(&Default::default()),
                format: COLOR,
                clear: Some([0.0; 4]),
            }],
            depth: None,
        }
    }

    fn draw(&mut self, draws: &[(RecordProgramId, &ProgramBindings)]) -> ([u8; 4], RecordStats) {
        let pass = self.pass();
        let draws: Vec<_> = draws
            .iter()
            .map(|(program, bindings)| RecordDraw {
                records: 0..1,
                bindings: Some(bindings),
                ..RecordDraw::new(*program, &self.batch)
            })
            .collect();
        let (commands, stats) = self.renderer.prepare(&self.gpu, &pass, &draws).unwrap();
        self.gpu.queue.submit([commands]);
        (self.pixel(), stats)
    }

    fn pixel(&self) -> [u8; 4] {
        let image = quasar_frame::read_rgba(&self.gpu, &self.target).unwrap();
        image[..4].try_into().unwrap()
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn a_program_gets_textures_samplers_buffers_and_blocks_as_data() {
    let mut scene = Scene::new();
    let program = scene.program("fs_main");
    let half = scene.picture(COLOR, &[128, 128, 128, 255]);
    let list = |view: &TextureView, start: u64, tint: &[f32]| {
        ProgramBindings::new()
            .texture(1, 0, view)
            .sampler(1, 1, PassSampler::LINEAR)
            .buffer(1, 2, scene.lights.slice(start..))
            .block(1, 3, &bytes(tint))
            // More than the program uses.
            .sampler(3, 9, PassSampler::NEAREST)
    };
    let red = [1.0, 0.0, 0.0, 1.0];
    let first = list(&half, 0, &red);
    let other_part = list(&half, 256, &red);
    // A format that can't be filtered needs another layout and sampler.
    let float = scene.picture(TextureFormat::Rgba32Float, &bytes(&[0.0, 1.0, 0.0, 1.0]));
    let unfiltered = list(&float, 0, &[1.0; 4]).sampler(1, 1, PassSampler::NEAREST);

    let (color, stats) = scene.draw(&[(program, &first)]);
    assert_eq!(color, [128, 0, 51, 255]);
    assert_eq!((stats.pipelines_created, stats.bind_groups_created), (1, 1));
    let (color, stats) = scene.draw(&[(program, &other_part)]);
    assert_eq!(color, [128, 0, 102, 255]);
    assert_eq!((stats.pipelines_created, stats.bind_groups_created), (0, 1));
    let (color, stats) = scene.draw(&[(program, &unfiltered)]);
    assert_eq!(color[..3], [0, 255, 51]);
    assert_eq!((stats.pipelines_created, stats.bind_groups_created), (1, 1));
    // All of it again, from lists made anew: nothing is.
    for list in [first, other_part, unfiltered] {
        let (_, stats) = scene.draw(&[(program, &list.clone())]);
        assert_eq!((stats.pipelines_created, stats.bind_groups_created), (0, 0));
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn every_draw_sees_the_bytes_of_its_own_block() {
    let mut scene = Scene::new();
    let program = scene.program("fs_tint");
    let tint = |r: f32, g: f32| ProgramBindings::new().block(1, 3, &bytes(&[r, g, 0.0, 1.0]));
    // Two draws of one pass, added up.
    let (red, green) = (tint(0.2, 0.0), tint(0.0, 0.4));
    let (color, stats) = scene.draw(&[(program, &red), (program, &green), (program, &red)]);
    assert_eq!(color, [102, 102, 0, 255]);
    assert_eq!((stats.draws, stats.bind_groups_created), (3, 1));

    // Two passes recorded before either is submitted, the later one first.
    let mut record = |bindings: &ProgramBindings| {
        let draw = RecordDraw {
            records: 0..1,
            bindings: Some(bindings),
            ..RecordDraw::new(program, &scene.batch)
        };
        let pass = scene.pass();
        let (commands, stats) = scene.renderer.prepare(&scene.gpu, &pass, &[draw]).unwrap();
        assert_eq!(stats.bind_groups_created, 0);
        commands
    };
    let (first, second) = (record(&red), record(&green));
    scene.gpu.queue.submit([second]);
    assert_eq!(scene.pixel(), [0, 102, 0, 255]);
    scene.gpu.queue.submit([first]);
    assert_eq!(scene.pixel(), [51, 0, 0, 255]);

    // Many frames with new bytes each: more than fit the first buffer.
    let mut list = ProgramBindings::new();
    let mut created = 0;
    for i in 0..600u32 {
        let value = (i % 250) as f32 / 255.0;
        list.set_block(1, 3, &bytes(&[value, 0.0, 0.0, 1.0]));
        let draw = RecordDraw {
            records: 0..1,
            bindings: Some(&list),
            ..RecordDraw::new(program, &scene.batch)
        };
        let pass = scene.pass();
        let (commands, stats) = scene.renderer.prepare(&scene.gpu, &pass, &[draw]).unwrap();
        created += stats.bind_groups_created;
        scene.gpu.queue.submit([commands]);
        if i % 97 == 0 {
            assert_eq!(scene.pixel()[0], (i % 250) as u8, "frame {i}");
        }
    }
    assert!(created <= 3, "{created} bind groups for 600 frames");
}

#[test]
#[ignore = "requires Vulkan"]
fn bindings_follow_the_games_own_groups_and_pipelines_can_be_made_ahead() {
    let mut scene = Scene::new();
    let program = scene.program("fs_far");
    let list = ProgramBindings::new().block(2, 5, &bytes(&[0.0, 0.0, 1.0, 1.0]));
    let formats = PassFormats {
        colors: vec![COLOR],
        depth: None,
        samples: 1,
    };
    let request = PipelineRequest {
        bindings: list.clone(),
        ..PipelineRequest::new(program, formats)
    };
    let twice = [request.clone(), request];
    let made = scene.renderer.warm_up_all(&scene.gpu, &twice).unwrap();
    assert_eq!(made, 1);
    // Group 1 is unused, so it is empty.
    let (color, stats) = scene.draw(&[(program, &list)]);
    assert_eq!(color, [0, 0, 255, 255]);
    assert_eq!(stats.pipelines_created, 0);

    // With a group 1 of the game's own.
    let layout = scene
        .gpu
        .device
        .create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: None,
            entries: &[],
        });
    let group = scene.gpu.device.create_bind_group(&BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &[],
    });
    let own = [(layout, group)];
    let draw = RecordDraw {
        bindings: Some(&list),
        bind_groups: &own,
        ..RecordDraw::new(program, &scene.batch)
    };
    let pass = scene.pass();
    let (commands, _) = scene.renderer.prepare(&scene.gpu, &pass, &[draw]).unwrap();
    scene.gpu.queue.submit([commands]);
    assert_eq!(scene.pixel(), [0, 0, 255, 255]);
}

#[test]
#[ignore = "requires Vulkan"]
fn wrong_bindings_say_what_the_shader_wants() {
    let mut scene = Scene::new();
    let program = scene.program("fs_main");
    let view = scene.picture(COLOR, &[255; 4]);
    let good = ProgramBindings::new()
        .texture(1, 0, &view)
        .sampler(1, 1, PassSampler::LINEAR)
        .buffer(1, 2, scene.lights.slice(..))
        .block(1, 3, &[0; 16]);
    let cases = [
        (
            ProgramBindings::new().texture(1, 0, &view),
            "`smooth_sampler` at (1, 1): the game gave nothing",
        ),
        (
            good.clone().texture(1, 1, &view),
            "`smooth_sampler` at (1, 1): the shader has a Sampler here",
        ),
        (
            good.clone().block(1, 2, &[0; 16]),
            "`lights` at (1, 2): the shader has a Storage",
        ),
        (
            good.clone().buffer(1, 2, scene.lights.slice(..8)),
            "`lights` at (1, 2): the block has 16 bytes, the part of the buffer 8",
        ),
        (
            good.clone().buffer(1, 2, scene.lights.slice(4..)),
            "which is no multiple of",
        ),
        (
            good.clone().sampler(0, 0, PassSampler::LINEAR),
            "bindings at (0, 0): the bindings start at group 1",
        ),
    ];
    for (bindings, expected) in cases {
        let draw = RecordDraw {
            bindings: Some(&bindings),
            ..RecordDraw::new(program, &scene.batch)
        };
        let pass = scene.pass();
        let result = scene.renderer.prepare(&scene.gpu, &pass, &[draw]);
        let error = result.expect_err(expected).to_string();
        assert!(error.contains(expected), "{error}");
    }
    scene.draw(&[(program, &good)]);
}

#[test]
#[ignore = "requires Vulkan"]
fn a_kept_list_follows_its_changes_and_not_those_of_its_clones() {
    let mut scene = Scene::new();
    let program = scene.program("fs_main");
    let [half, full] = [128, 255].map(|v| scene.picture(COLOR, &[v, v, v, 255]));
    let tint = |r: f32, g: f32| bytes(&[r, g, 0.0, 0.0]);
    let mut kept = ProgramBindings::new()
        .texture(1, 0, &half)
        .sampler(1, 1, PassSampler::LINEAR)
        .buffer(1, 2, scene.lights.slice(..))
        .block(1, 3, &tint(1.0, 0.0));
    for _ in 0..3 {
        assert_eq!(scene.draw(&[(program, &kept)]).0[..3], [128, 0, 51]);
    }
    // Clones with bytes of their own, in one pass and with it.
    let mut green = kept.clone();
    green.set_block(1, 3, &tint(0.0, 0.5));
    let mut dark = kept.clone();
    dark.set_block(1, 3, &tint(0.0, 0.0));
    for _ in 0..3 {
        let (color, stats) = scene.draw(&[(program, &kept), (program, &green), (program, &dark)]);
        assert_eq!(color[..3], [128, 64, 153]);
        assert_eq!(stats.bind_groups_created, 0);
    }
    // Another texture in the kept list, and the old one still in a clone.
    let old = kept.clone();
    kept = kept.texture(1, 0, &full);
    for made in [1, 0, 0] {
        let (color, stats) = scene.draw(&[(program, &kept)]);
        assert_eq!(color[..3], [255, 0, 51]);
        assert_eq!(stats.bind_groups_created, made);
        assert_eq!(scene.draw(&[(program, &old)]).0[..3], [128, 0, 51]);
    }
    // More bytes than before, and too few.
    kept.set_block(1, 3, &[tint(0.0, 1.0), tint(0.0, 0.0)].concat());
    for _ in 0..3 {
        assert_eq!(scene.draw(&[(program, &kept)]).0[..3], [0, 255, 51]);
    }
    // The same list for another program, which uses less of it.
    let other = scene.program("fs_tint");
    for _ in 0..3 {
        assert_eq!(scene.draw(&[(other, &kept)]).0[..3], [0, 255, 0]);
        assert_eq!(scene.draw(&[(program, &kept)]).0[..3], [0, 255, 51]);
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn one_pipeline_does_for_all_samplers_and_is_made_before_the_textures() {
    let mut scene = Scene::new();
    let program = scene.program("fs_main");
    let formats = PassFormats {
        colors: vec![COLOR],
        depth: None,
        samples: 1,
    };
    let ahead = |format, sampler| PipelineRequest {
        bindings: ProgramBindings::new()
            .placeholder(1, 0, BindingKind::Texture(format))
            .placeholder(1, 1, BindingKind::Sampler(sampler))
            .placeholder(1, 2, BindingKind::Buffer)
            .placeholder(1, 3, BindingKind::MovingUniform),
        ..PipelineRequest::new(program, formats.clone())
    };
    // What can't be filtered needs a pipeline of its own.
    let requests = [
        ahead(COLOR, SamplerBindingType::Filtering),
        ahead(COLOR, SamplerBindingType::NonFiltering),
        ahead(
            TextureFormat::Rgba8UnormSrgb,
            SamplerBindingType::NonFiltering,
        ),
        ahead(TextureFormat::Rgba32Float, SamplerBindingType::NonFiltering),
    ];
    let made = scene.renderer.warm_up_all(&scene.gpu, &requests).unwrap();
    assert_eq!(made, 2);

    let plain = scene.picture(COLOR, &[0, 255, 0, 255]);
    let float = scene.picture(TextureFormat::Rgba32Float, &bytes(&[0.0, 1.0, 0.0, 1.0]));
    for (view, sampler) in [
        (&plain, PassSampler::NEAREST),
        (&plain, PassSampler::MIPMAPPED),
        (&float, PassSampler::NEAREST),
    ] {
        let list = ProgramBindings::new()
            .texture(1, 0, view)
            .sampler(1, 1, sampler)
            .buffer(1, 2, scene.lights.slice(..))
            .block(1, 3, &bytes(&[1.0; 4]));
        let (color, stats) = scene.draw(&[(program, &list)]);
        assert_eq!(color[..3], [0, 255, 51]);
        assert_eq!(stats.pipelines_created, 0);
    }

    let draw = RecordDraw {
        bindings: Some(&requests[0].bindings),
        ..RecordDraw::new(program, &scene.batch)
    };
    let pass = scene.pass();
    let result = scene.renderer.prepare(&scene.gpu, &pass, &[draw]);
    let error = result.expect_err("nothing to draw with").to_string();
    assert!(
        error.contains("`picture` at (1, 0): there is only a placeholder"),
        "{error}"
    );
}
