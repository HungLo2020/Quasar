//! GPU tests for shader-pack geometry passes (`--include-ignored` on a
//! Vulkan device).
use quasar_frame::{DepthPyramid, Gpu, TextureDesc};
use quasar_math::{DQuat, DVec3, IVec3, Mat4, Vec3};
use quasar_render_3d::ShadingModel;
use quasar_render_voxel::*;
use quasar_voxel::{
    AIR, BlockCatalog, BlockDef, GridId, GridTransform, Layer, Schema, Snapshot, StorageKind,
    Volume,
};
use quasar_voxel_mesh::*;
use std::sync::Arc;
use vulkanic_gal::*;

const SIZE: u32 = 64;
const GRID: GridId = GridId(1);

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIZE + x) * 4) as usize;
    rgba[i..i + 4].try_into().unwrap()
}

/// A red 4³ cube at (4..8)³ and a glass block at (10, 6, 6).
fn renderer(gpu: &Gpu) -> VoxelRenderer {
    renderer_with(gpu, &[key()])
}

/// The same in each of `chunks`.
fn renderer_with(gpu: &Gpu, chunks: &[ChunkKey]) -> VoxelRenderer {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, AIR);
    let mut catalog = BlockCatalog::new();
    catalog.add(BlockDef::cube("red", 0));
    catalog.add(BlockDef::cube("glass", 1).with_layer(Layer::Translucent));
    let mut volume = Volume::<quasar_voxel::Cube16>::new(schema);
    for x in 4..8 {
        for y in 4..8 {
            for z in 4..8 {
                volume.set(block, IVec3::new(x, y, z), 1);
            }
        }
    }
    volume.set(block, IVec3::new(10, 6, 6), 2);
    let mut snap = Snapshot::new();
    volume.snapshot(block, IVec3::ZERO, 1, &mut snap);
    let mut mesh = MeshBuffers::new();
    GreedyExtractor::new(GreedyOptions {
        ao: false,
        light: false,
    })
    .extract(
        &snap,
        None,
        None,
        None,
        &opaque_table(&catalog),
        &CatalogGreedy::new(&catalog),
        &mut mesh,
    );
    let mut glass = MaterialDef::layer(1);
    glass.tint = [1.0, 1.0, 1.0, 0.5];
    let materials = VoxelMaterials::new(
        gpu,
        4,
        &[[255, 0, 0, 255].repeat(16), [255, 255, 255, 255].repeat(16)],
        &[MaterialDef::layer(0), glass],
        MaterialFilter::Nearest,
    )
    .unwrap();
    let mut renderer = VoxelRenderer::new(
        gpu,
        materials,
        VoxelRendererConfig {
            face_groups: true,
            ..VoxelRendererConfig::default()
        },
    )
    .unwrap();
    renderer.set_grid(GRID, GridTransform::default(), 1.0);
    for chunk in chunks {
        renderer.set_grid(chunk.grid, GridTransform::default(), 1.0);
        let place = ChunkPlacement::new(chunk.chunk * 16);
        renderer.upload(gpu, *chunk, place, &mesh).unwrap();
    }
    renderer
}

fn key() -> ChunkKey {
    ChunkKey::new(GRID, IVec3::ZERO)
}

fn camera() -> VoxelCamera {
    let projection = quasar_math::perspective(1.0, 1.0, 0.1, 500.0).unwrap();
    let position = DVec3::new(6.0, 6.0, -10.0);
    VoxelCamera::looking(position, Vec3::Z, Vec3::Y, projection).unwrap()
}

fn texture(gpu: &Gpu, format: TextureFormat) -> Texture {
    gpu.device.create_texture(&TextureDescriptor {
        label: Some("pass target"),
        size: Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn view(texture: &Texture) -> TextureView {
    texture.create_view(&TextureViewDescriptor::default())
}

fn target(texture: &Texture, clear: Option<[f32; 4]>) -> PassTarget {
    PassTarget {
        view: view(texture),
        format: texture.format(),
        clear,
    }
}

fn unlit() -> VoxelShading {
    VoxelShading {
        model: ShadingModel::Unlit,
        ao_strength: 0.0,
        ..VoxelShading::default()
    }
}

/// Records that a pass drew, however they were sent.
fn draws(stats: &VoxelStats) -> usize {
    stats.direct_draws + stats.batched_draws + stats.joined_draws
}

fn run(gpu: &Gpu, renderer: &mut VoxelRenderer, pass: &VoxelGeometryPass) -> VoxelStats {
    let prepared = renderer.prepare_pass(gpu, pass).unwrap();
    gpu.queue.submit([prepared.commands]);
    renderer.wait_and_retire(gpu).unwrap();
    prepared.stats
}

#[test]
#[ignore = "requires Vulkan"]
fn vertex_programs_move_geometry_and_fragment_programs_write_every_target() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let extra = texture(&gpu, TextureFormat::Rgba8Unorm);
    let depth = texture(&gpu, TextureFormat::Depth32Float);

    // The pack's own uniform blocks in groups 1 and 2.
    let block = |values: [f32; 4]| {
        let buffer = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("pack uniforms"),
            size: 16,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bytes = values.map(f32::to_ne_bytes).concat();
        gpu.queue.write_buffer(&buffer, 0, &bytes);
        buffer
    };
    let layout = gpu
        .device
        .create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("pack layout"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
    let group = |values| {
        gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("pack group"),
            layout: &layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: block(values).as_entire_binding(),
            }],
        })
    };
    let group_of_colors = group([0.0, 1.0, 0.0, 0.5]);
    let group_of_shift = group([0.5, 0.0, 0.0, 0.0]);

    // Shift every vertex a quarter of the screen right; write the shaded
    // colour and the pack's uniform to two targets.
    let program = r#"
@group(1) @binding(0) var<uniform> pack: vec4<f32>;
@group(2) @binding(0) var<uniform> shift: vec4<f32>;
fn vs_program(v: VertexOutput) -> VertexOutput {
    var out = v;
    out.clip.x = out.clip.x + shift.x * out.clip.w;
    return out;
}
struct PackOut {
    @location(0) color: vec4<f32>,
    @location(1) extra: vec4<f32>,
};
@fragment
fn fs_program(in: VertexOutput, @builtin(front_facing) front: bool) -> PackOut {
    var out: PackOut;
    out.color = shade(in, front);
    out.extra = pack;
    return out;
}
"#;
    let mut pass = VoxelGeometryPass::new("pack main", camera());
    pass.shading = unlit();
    pass.targets = vec![
        target(&color, Some([0.0, 0.0, 0.0, 1.0])),
        target(&extra, Some([0.0; 4])),
    ];
    pass.depth = Some((view(&depth), true));
    pass.layers[0] = Some(VoxelProgram::wgsl(program));
    pass.bind_groups = vec![
        (layout.clone(), group_of_colors.clone()),
        (layout.clone(), group_of_shift),
    ];
    let stats = run(&gpu, &mut renderer, &pass);
    assert!(draws(&stats) > 0);
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(
        pixel(&rgba, 32, 32),
        [0, 0, 0, 255],
        "moved away from the centre"
    );
    assert_eq!(pixel(&rgba, 48, 32), [255, 0, 0, 255], "moved right");
    let written = quasar_frame::read_rgba(&gpu, &extra).unwrap();
    assert_eq!(pixel(&written, 48, 32), [0, 255, 0, 128], "group 1 uniform");
    assert_eq!(pixel(&written, 32, 32), [0, 0, 0, 0]);

    // More targets than outputs without a fragment program is an error.
    let mut plain = pass.clone();
    plain.layers[0] = Some(VoxelProgram::wgsl(""));
    plain.bind_groups.clear();
    assert!(renderer.prepare_pass(&gpu, &plain).is_err());
    // So are more groups than the device binds.
    let mut many = pass.clone();
    let most = gpu.device.limits().max_bind_groups as usize;
    many.bind_groups = vec![(layout, group_of_colors); most];
    assert!(renderer.prepare_pass(&gpu, &many).is_err());
    // A broken program is an error, not a panic.
    let mut broken = pass.clone();
    broken.layers[0] = Some(VoxelProgram::wgsl("fn vs_program( {"));
    assert!(renderer.prepare_pass(&gpu, &broken).is_err());
}

#[test]
#[ignore = "requires Vulkan"]
fn programs_take_their_inputs_as_data() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let depth = texture(&gpu, TextureFormat::Depth32Float);
    let blue = quasar_frame::TextureDesc::new("blue", TextureFormat::Rgba8Unorm, (1, 1))
        .filled(&gpu, &[0, 0, 255, 255])
        .unwrap();
    // Two programs that use different parts of one list.
    let moved = "
@group(1) @binding(0) var picture: texture_2d<f32>;
@group(1) @binding(1) var nearest: sampler;
@group(1) @binding(2) var<uniform> shift: vec4<f32>;
fn vs_program(v: VertexOutput) -> VertexOutput {
    var out = v;
    out.clip.x = out.clip.x + shift.x * out.clip.w;
    return out;
}
@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {
    return textureSampleLevel(picture, nearest, vec2(0.5), 0.0);
}";
    let plain = "
@group(1) @binding(2) var<uniform> shift: vec4<f32>;
@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4(0.0, shift.y, 0.0, 1.0);
}";
    let mut pass = VoxelGeometryPass::new("data", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.depth = Some((view(&depth), true));
    pass.layers[0] = Some(VoxelProgram::wgsl(moved));
    let block = |x: f32| [x, 1.0, 0.0, 0.0].map(f32::to_ne_bytes).concat();
    pass.bindings = ProgramBindings::new()
        .texture(1, 0, &view(&blue))
        .sampler(1, 1, PassSampler::NEAREST)
        .block(1, 2, &block(0.5));
    let stats = run(&gpu, &mut renderer, &pass);
    assert_eq!(stats.bind_groups_created, 1);
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(pixel(&rgba, 32, 32), [0, 0, 0, 255], "moved away");
    assert_eq!(pixel(&rgba, 48, 32), [0, 0, 255, 255], "moved right");

    // Other bytes make nothing new, another program its own group.
    pass.bindings.set_block(1, 2, &block(0.0));
    assert_eq!(run(&gpu, &mut renderer, &pass).bind_groups_created, 0);
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(pixel(&rgba, 32, 32), [0, 0, 255, 255], "back in the centre");
    pass.layers[2] = Some(VoxelProgram::wgsl(plain));
    assert_eq!(run(&gpu, &mut renderer, &pass).bind_groups_created, 1);
    assert_eq!(run(&gpu, &mut renderer, &pass).bind_groups_created, 0);
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(pixel(&rgba, 32, 32), [0, 0, 255, 255]);
    let green = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| **p == [0, 255, 0, 255]);
    assert!(green.count() > 0, "the glass block");

    pass.bindings = ProgramBindings::new().block(1, 2, &block(0.0));
    let error = renderer.prepare_pass(&gpu, &pass).err().unwrap();
    assert!(error.to_string().contains("`picture` at (1, 0)"), "{error}");
}

#[test]
#[ignore = "requires Vulkan"]
fn depth_only_passes_feed_later_passes_with_their_own_render_state() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let depth = texture(&gpu, TextureFormat::Depth32Float);

    // A depth-only pre-pass with the built-in vertex stage.
    let mut prepass = VoxelGeometryPass::new("depth", camera());
    prepass.depth = Some((view(&depth), true));
    prepass.layers[0] = Some(VoxelProgram::wgsl(""));
    run(&gpu, &mut renderer, &prepass);

    // Then colour only where the depth matches, blended additively over
    // the cleared colour, both faces drawn.
    let mut program = VoxelProgram::wgsl(
        r#"
@fragment
fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(0.5, 0.0, 0.0, 1.0);
}
"#,
    );
    program.depth_write = false;
    program.depth_compare = CompareFunction::Equal;
    program.cull = None;
    program.blend = vec![Some(BlendState {
        color: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        },
        alpha: BlendComponent::REPLACE,
    })];
    let mut main = VoxelGeometryPass::new("main", camera());
    main.targets = vec![target(&color, Some([0.0, 0.0, 0.25, 1.0]))];
    main.depth = Some((view(&depth), false));
    main.layers[0] = Some(program);
    let stats = run(&gpu, &mut renderer, &main);
    assert!(draws(&stats) > 0);
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(
        pixel(&rgba, 32, 32),
        [128, 0, 64, 255],
        "blended where depth matched"
    );
    assert_eq!(
        pixel(&rgba, 2, 2),
        [0, 0, 64, 255],
        "clear colour elsewhere"
    );

    // Without a target the pass is refused.
    let mut empty = main.clone();
    empty.targets.clear();
    empty.depth = None;
    assert!(renderer.prepare_pass(&gpu, &empty).is_err());
}

#[test]
#[ignore = "requires Vulkan"]
fn the_game_lists_the_chunks_it_draws() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let mut pass = VoxelGeometryPass::new("ordered", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.layers = [
        Some(VoxelProgram::wgsl("")),
        None,
        Some(VoxelProgram {
            depth_write: false,
            blend: vec![Some(BlendState::ALPHA_BLENDING)],
            ..VoxelProgram::wgsl("")
        }),
    ];
    // An empty order draws nothing; listing the chunk draws it.
    pass.order = Some([].into());
    assert_eq!(draws(&run(&gpu, &mut renderer, &pass)), 0);
    pass.order = Some([key()].into());
    let ordered = run(&gpu, &mut renderer, &pass);
    assert!(draws(&ordered) >= 2, "solid and translucent layers");
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(pixel(&rgba, 32, 32), [255, 0, 0, 255]);

    // The glass block has 6 translucent faces.
    let order: Vec<u32> = (0..6).rev().collect();
    assert!(renderer.set_translucent_order(key(), &order).unwrap());
    assert!(renderer.set_translucent_order(key(), &[0, 1]).is_err());
    let twice = [0, 0, 1, 2, 3, 4];
    assert!(renderer.set_translucent_order(key(), &twice).is_err());
    let missing = ChunkKey::new(GRID, IVec3::new(5, 0, 0));
    assert!(!renderer.set_translucent_order(missing, &order).unwrap());
    // Culled passes still draw it; a fixed order is not re-sorted.
    pass.order = None;
    let culled = run(&gpu, &mut renderer, &pass);
    assert_eq!(culled.resorted_chunks, 0);
    assert_eq!(draws(&culled), draws(&ordered));
}

#[cfg(feature = "glsl")]
#[test]
#[ignore = "requires Vulkan"]
fn glsl_programs_compile_through_naga() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    // A full-screen triangle from the first three vertices.
    let vertex = r#"#version 450
void main() {
    vec2 p = vec2(float((gl_VertexIndex << 1) & 2), float(gl_VertexIndex & 2));
    gl_Position = gl_VertexIndex < 3 ? vec4(p * 2.0 - 1.0, 0.5, 1.0) : vec4(0.0);
}
"#;
    let fragment = r#"#version 450
layout(location = 0) out vec4 color;
void main() {
    color = vec4(0.0, 0.0, ALPHA_CUTOFF, 1.0);
}
"#;
    let mut pass = VoxelGeometryPass::new("glsl", camera());
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.layers[0] = Some(VoxelProgram {
        source: ProgramSource::Glsl {
            vertex: vertex.into(),
            fragment: fragment.into(),
        },
        alpha_cutoff: Some(1.0),
        cull: None,
        ..VoxelProgram::wgsl("")
    });
    pass.order = Some([key()].into());
    run(&gpu, &mut renderer, &pass);
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(pixel(&rgba, 2, 2), [0, 0, 255, 255]);
}

#[test]
#[ignore = "requires Vulkan"]
fn passes_skip_face_groups_turned_away_only_when_back_faces_cull() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let mut images = Vec::new();
    for (order, face_groups, cull) in [
        (None, true, Some(Face::Back)),
        (None, false, Some(Face::Back)),
        (Some([key()].into()), true, Some(Face::Back)),
        (Some([key()].into()), true, None),
    ] {
        let mut pass = VoxelGeometryPass::new("faces", camera());
        pass.shading = unlit();
        pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
        pass.layers = [
            Some(VoxelProgram {
                cull,
                ..VoxelProgram::wgsl("")
            }),
            None,
            None,
        ];
        pass.order = order.clone();
        pass.face_groups = face_groups;
        let stats = run(&gpu, &mut renderer, &pass);
        // The camera looks at the cube's -Z side from in front of it: its
        // +Z faces (and the -X/+X, -Y/+Y faces, seen edge-on from between
        // their planes) cannot face it.
        let skipped = face_groups && cull.is_some();
        assert_eq!(
            stats.facing_culled > 0,
            skipped,
            "order {:?}, face_groups {face_groups}, cull {cull:?}: {stats:?}",
            order.is_some()
        );
        images.push(quasar_frame::read_rgba(&gpu, &color).unwrap());
    }
    assert_eq!(pixel(&images[0], 32, 32), [255, 0, 0, 255]);
    for image in &images[1..] {
        assert_eq!(image, &images[0], "skipping face groups changes no pixel");
    }
}

/// A list that is kept while the camera and a grid move draws what a new one
/// does, and no pixel is missing.
#[test]
#[ignore = "requires Vulkan"]
fn kept_passes_skip_what_turns_away_as_things_move() {
    const SHIP: GridId = GridId(9);
    let gpu = Gpu::headless().unwrap();
    let land = (0..64).map(|i| ChunkKey::new(GRID, IVec3::new(i % 8, 0, i / 8)));
    let ship = [0, 1].map(|x| ChunkKey::new(SHIP, IVec3::new(x, 0, 0)));
    let chunks: Vec<ChunkKey> = land.chain(ship).collect();
    let mut renderer = renderer_with(&gpu, &chunks);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let depth = texture(&gpu, TextureFormat::Depth32Float);
    let perspective = quasar_math::perspective(1.2, 1.0, 0.1, 500.0).unwrap();
    // It also shows what is behind the camera, as those of shadow maps do.
    let parallel = quasar_math::orthographic(-40.0, 40.0, -40.0, 40.0, 0.0, 400.0).unwrap()
        * Mat4::from_translation(Vec3::NEG_Z * 200.0);
    let upside_down = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
    let mut reused = 0;
    for (name, projection, front_face) in [
        ("perspective", perspective, FrontFace::Ccw),
        ("upside down", upside_down * perspective, FrontFace::Cw),
        ("parallel", parallel, FrontFace::Ccw),
    ] {
        for (any_order, sequence) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut pass = VoxelGeometryPass::new(name, camera());
            pass.shading = unlit();
            pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
            pass.depth = Some((view(&depth), true));
            pass.layers[0] = Some(VoxelProgram {
                front_face,
                any_order,
                // Each side has another colour.
                ..VoxelProgram::wgsl(
                    "@fragment fn fs_program(in: VertexOutput, @builtin(front_facing) front: bool) \
                     -> @location(0) vec4<f32> { \
                         return vec4(in.normal * 0.4 + 0.5, f32(front)); }",
                )
            });
            if sequence {
                let steps = chunks.iter().map(|&chunk| DrawStep {
                    chunk,
                    layer: Layer::Opaque,
                    variants: VariantSet::ALL,
                });
                pass.sequence = Some(steps.collect());
            } else {
                pass.order = Some(chunks.clone().into());
            }
            for i in 0..40 {
                let what = format!("{name}, {any_order}, {sequence}, {i}");
                let t = f64::from(i);
                // Along, between and over the cubes, and later around them.
                let position = DVec3::new(20.0 + t * 1.7, 14.0 - t * 0.4, 30.0 + t);
                let way = Vec3::new((t * 0.3).sin() as f32, -0.3, (t * 0.3).cos() as f32);
                pass.camera =
                    VoxelCamera::looking(position, way, Vec3::Y, projection).expect("camera");
                let turn = GridTransform {
                    position: DVec3::new(50.0, 12.0 + t * 0.2, 50.0),
                    rotation: DQuat::from_rotation_y(t * 0.2) * DQuat::from_rotation_x(t * 0.05),
                };
                renderer.set_grid(SHIP, turn, 1.0);
                let stats = run(&gpu, &mut renderer, &pass);
                let image = quasar_frame::read_rgba(&gpu, &color).unwrap();
                assert!(stats.facing_culled > 60, "{what}: {stats:?}");
                assert_eq!(stats.records, draws(&stats) + stats.facing_culled, "{what}");
                reused += stats.reused_draws;

                let mut new = pass.clone();
                new.label = what.clone();
                let as_new = run(&gpu, &mut renderer, &new);
                assert_eq!(
                    (stats.records, stats.facing_culled, stats.triangles),
                    (as_new.records, as_new.facing_culled, as_new.triangles),
                    "{what}"
                );
                new.face_groups = false;
                let all = run(&gpu, &mut renderer, &new);
                assert_eq!(all.facing_culled, 0);
                let whole = quasar_frame::read_rgba(&gpu, &color).unwrap();
                assert!(whole.chunks(4).any(|p| p[..3] != [0; 3]), "{what}");
                assert!(image == whole, "{what}: no pixel is missing");
                // The same with the clusters of each chunk culled.
                new.face_groups = true;
                for cull in [CullMode::Auto, CullMode::Cpu] {
                    new.cull = Some(cull);
                    new.label = format!("{name}, {any_order}, {sequence}, {cull:?}");
                    let stats = run(&gpu, &mut renderer, &new);
                    let culled = quasar_frame::read_rgba(&gpu, &color).unwrap();
                    assert!(culled == whole, "{what}, {cull:?}: no pixel is missing");
                    if cull == CullMode::Cpu {
                        assert!(stats.clusters_culled > 60, "{what}: {stats:?}");
                        assert!(stats.triangles < as_new.triangles, "{what}");
                    } else if i > 0 {
                        // Moving changes nothing about its list.
                        assert_eq!(stats.reused_draws, stats.batched_draws, "{what}");
                    }
                }
            }
        }
    }
    assert!(reused > 40_000, "most stays: {reused}");
}

/// A renderer whose quads are a position and a colour for programs that want
/// it, so that a test can put geometry anywhere. With an alpha of 2 they are
/// turned around, towards [`camera`].
fn flat_renderer(gpu: &Gpu, cull: CullMode) -> VoxelRenderer {
    flat_renderer_of(gpu, cull, VoxelRendererConfig::default().page_bytes)
}

fn flat_renderer_of(gpu: &Gpu, cull: CullMode, page_bytes: u64) -> VoxelRenderer {
    let wgsl = r#"
fn custom_vertex(quad: u32, corner: u32, instance: u32) -> VertexOutput {
    let base = quad * CUSTOM_WORDS;
    let least = vec3<f32>(
        bitcast<f32>(geometry[base]),
        bitcast<f32>(geometry[base + 1u]),
        bitcast<f32>(geometry[base + 2u]),
    );
    var corners = array<vec2<f32>, 4>(vec2(0.0, 0.0), vec2(4.0, 0.0), vec2(4.0, 4.0), vec2(0.0, 4.0));
    let color = geometry[base + 3u];
    let turned = select(corner, 3u - corner, (color >> 24u) == 2u);
    var out = place(instance, least + vec3(corners[turned], 0.0), vec3(0.0, 0.0, -1.0));
    out.custom = unpack4x8unorm(color);
    return out;
}
"#;
    let format = VoxelVertexFormat::new(4, wgsl, |_, words| words.extend([0; 4]));
    let materials = VoxelMaterials::new(
        gpu,
        1,
        &[vec![255; 4]],
        &[MaterialDef::layer(0)],
        MaterialFilter::Nearest,
    )
    .unwrap();
    let config = VoxelRendererConfig {
        cull,
        page_bytes,
        ..VoxelRendererConfig::default()
    };
    let mut renderer = VoxelRenderer::with_vertex_format(gpu, materials, config, format).unwrap();
    renderer.set_grid(GRID, GridTransform::default(), 1.0);
    renderer
}

/// A 4 x 4 square in the middle of the view, at the same depth every time.
fn square(layer: Layer, variant: u8) -> EncodedLayer {
    let words = [4.0f32, 4.0, 4.0, 0.0].map(f32::to_bits).to_vec();
    let (min, max) = (Vec3::splat(4.0), Vec3::new(8.0, 8.0, 4.0));
    EncodedLayer::new(layer, words, 1, min, max).with_variant(variant)
}

/// Writes one colour, whatever the geometry says.
fn paint(color: &str) -> VoxelProgram {
    VoxelProgram {
        cull: None,
        ..VoxelProgram::wgsl(format!(
            "@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {{ return vec4({color}); }}"
        ))
    }
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const NOTHING: [u8; 4] = [0, 0, 0, 255];

#[test]
#[ignore = "requires Vulkan"]
fn variants_have_their_own_programs_and_draw_in_the_games_sequence() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let [near, far] = [0, 1].map(|x| ChunkKey::new(GRID, IVec3::new(x, 0, 0)));
    let translucent = Layer::Translucent;
    let own = Layer::Custom(7);
    // Every square is in the same place: only the order tells them apart.
    let place = ChunkPlacement::new(IVec3::ZERO);
    let layers = [
        square(Layer::Opaque, 0),
        square(Layer::Opaque, 3),
        square(translucent, 0),
        square(own, 1),
    ];
    renderer.upload_encoded(&gpu, near, place, &layers).unwrap();
    renderer
        .upload_encoded(&gpu, far, place, &[square(Layer::Opaque, 3)])
        .unwrap();

    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let depth = texture(&gpu, TextureFormat::Depth32Float);
    let mut pass = VoxelGeometryPass::new("sequence", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.depth = Some((view(&depth), true));
    pass.layers[0] = Some(paint("1.0, 0.0, 0.0, 1.0"));
    pass.layers[2] = Some(paint("0.0, 0.0, 1.0, 1.0"));
    let green = |layer| LayerVariant {
        layer,
        variant: if layer == own { 1 } else { 3 },
        program: Some(paint("0.0, 1.0, 0.0, 1.0")),
    };
    pass.variants = vec![green(Layer::Opaque), green(own)];
    let mut show = |pass: &VoxelGeometryPass| {
        let stats = run(&gpu, &mut renderer, pass);
        let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
        (pixel(&rgba, 32, 32), draws(&stats))
    };

    let step = |chunk, layer, variant| DrawStep {
        chunk,
        layer,
        variants: VariantSet::from(variant),
    };
    let red = step(near, Layer::Opaque, 0);
    let green = step(near, Layer::Opaque, 3);
    let green_far = step(far, Layer::Opaque, 3);
    let blue = step(near, translucent, 0);
    let custom = step(near, own, 1);
    let missing = step(far, translucent, 0);
    // At equal depth the last step shows, across layers and chunks.
    for (sequence, shown, drawn) in [
        (vec![red, green], GREEN, 2),
        (vec![green, red], RED, 2),
        (vec![blue, green_far, red], RED, 3),
        (vec![red, missing, blue], BLUE, 2),
        (vec![blue, red, custom], GREEN, 3),
        (vec![], NOTHING, 0),
    ] {
        pass.sequence = Some(sequence.into());
        assert_eq!(show(&pass), (shown, drawn), "{:?}", pass.sequence);
    }
    // One step for several variants draws the lowest first, and only those
    // that are in the set.
    let all = DrawStep {
        variants: VariantSet::ALL,
        ..red
    };
    let others = DrawStep {
        variants: (1..=255).collect(),
        ..red
    };
    for (sequence, shown, drawn) in [([blue, all], GREEN, 3), ([red, others], GREEN, 2)] {
        pass.sequence = Some(sequence.into());
        assert_eq!(show(&pass), (shown, drawn));
    }
    // Draws that may change places do so within their layer only.
    let strict = pass.clone();
    let programs = pass.layers.iter_mut().flatten();
    let variants = pass.variants.iter_mut().flat_map(|v| &mut v.program);
    programs.chain(variants).for_each(|p| p.any_order = true);
    for (sequence, shown) in [
        (vec![green, red], GREEN),
        (vec![blue, green, red], GREEN),
        (vec![green, blue, red], RED),
        (vec![green, red, blue], BLUE),
    ] {
        let drawn = sequence.len();
        pass.sequence = Some(sequence.into());
        assert_eq!(show(&pass), (shown, drawn), "{:?}", pass.sequence);
    }
    pass = strict;

    // `order` goes layer by layer, with each variant's own program.
    pass.sequence = None;
    pass.order = Some([near, far].into());
    assert_eq!(show(&pass), (BLUE, 4));
    pass.layers[2] = None;
    assert_eq!(show(&pass), (GREEN, 3));
    // A culled pass uses the same programs. One can leave a variant out.
    pass.order = None;
    assert_eq!(show(&pass), (GREEN, 3));
    pass.variants[0].program = None;
    assert_eq!(show(&pass), (RED, 1));
    // Without its own entry a variant draws like the rest of its layer.
    pass.variants.clear();
    assert_eq!(show(&pass), (RED, 3));

    pass.order = Some([near].into());
    pass.sequence = Some([red].into());
    assert!(renderer.prepare_pass(&gpu, &pass).is_err());
    // A layer and variant can only come once per chunk.
    let twice = [square(Layer::Opaque, 2), square(Layer::Opaque, 2)];
    assert!(renderer.upload_encoded(&gpu, far, place, &twice).is_err());
}

#[test]
#[ignore = "requires Vulkan"]
fn a_draw_has_a_value_of_the_games_own() {
    let gpu = Gpu::headless().unwrap();
    // Red is the value, green whether the draw has light per cell.
    let program = || VoxelProgram {
        cull: None,
        ..VoxelProgram::wgsl(
            "@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {
                let light = f32(has_cell_light(in.instance));
                return vec4(f32(instances[in.instance].user) / 255.0, light, 0.0, 1.0);
            }",
        )
    };
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let key = ChunkKey::new(GRID, IVec3::ZERO);
    let place = ChunkPlacement::new(IVec3::ZERO);
    let opaque = |variant, user| square(Layer::Opaque, variant).with_user(user);
    for cull in [CullMode::Auto, CullMode::Cpu] {
        let mut renderer = flat_renderer(&gpu, cull);
        let mut pass = VoxelGeometryPass::new("user", camera());
        pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
        pass.layers[0] = Some(program());
        // The last variant shows. Equal values next to each other are one draw.
        let mut show = |renderer: &mut VoxelRenderer, variants: std::ops::Range<u8>| {
            pass.sequence = Some(
                [DrawStep {
                    chunk: key,
                    layer: Layer::Opaque,
                    variants: variants.collect(),
                }]
                .into(),
            );
            let stats = run(&gpu, renderer, &pass);
            let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
            let [user, light, ..] = pixel(&rgba, 32, 32);
            (user, light, stats.direct_draws + stats.batched_draws)
        };
        let layers = [opaque(0, 9), opaque(1, 9), opaque(2, 200), opaque(3, 0)];
        renderer.upload_encoded(&gpu, key, place, &layers).unwrap();
        assert_eq!(show(&mut renderer, 0..2), (9, 0, 1));
        assert_eq!(show(&mut renderer, 0..3), (200, 0, 2));
        assert_eq!(show(&mut renderer, 0..4), (0, 0, 3));
        // Every value of the chunk finds its light, also light that comes later.
        let light = quasar_voxel::LightBrick::from_fn(16, |_| {
            quasar_voxel::LightBrick::pack([0; 4], 15, false)
        });
        renderer.set_chunk_light(&gpu, key, &light).unwrap();
        assert_eq!(show(&mut renderer, 0..2), (9, 255, 1));
        assert_eq!(show(&mut renderer, 0..3), (200, 255, 2));
        renderer.clear_chunk_light(key);
        assert_eq!(show(&mut renderer, 0..3), (200, 0, 2));
        // Other chunks and a new upload don't keep the old values.
        renderer
            .upload_encoded(&gpu, key, place, &[opaque(0, 0), opaque(1, 77)])
            .unwrap();
        assert_eq!(show(&mut renderer, 0..1), (0, 0, 1));
        assert_eq!(show(&mut renderer, 0..2), (77, 0, 2));
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn the_game_orders_face_groups() {
    use quasar_voxel::Face as Side;
    let gpu = Gpu::headless().unwrap();
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    // Three squares in one place that claim to face different ways.
    let mut layer = square(Layer::Opaque, 0);
    let group = layer.groups[0];
    let at = layer.words[..3].to_vec();
    layer.words.clear();
    layer.groups.clear();
    for (facing, color) in [
        (Some(Side::NegX), RED),
        (Some(Side::PosX), GREEN),
        (None, BLUE),
    ] {
        layer.words.extend(&at);
        layer.words.push(u32::from_le_bytes(color));
        layer.groups.push(FaceGroup { facing, ..group });
    }
    let place = ChunkPlacement::new(IVec3::ZERO);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let mut pass = VoxelGeometryPass::new("faces", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.layers[0] = Some(VoxelProgram {
        cull: None,
        ..VoxelProgram::wgsl(
            "@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> { return in.custom; }",
        )
    });
    let one = DrawStep {
        chunk: key(),
        layer: Layer::Opaque,
        variants: 0.into(),
    };
    let mut show = |layer: &EncodedLayer, pass: &VoxelGeometryPass| {
        renderer
            .upload_encoded(&gpu, key(), place, std::slice::from_ref(layer))
            .unwrap();
        run(&gpu, &mut renderer, pass);
        pixel(&quasar_frame::read_rgba(&gpu, &color).unwrap(), 32, 32)
    };
    let mut sides = layer.clone();
    sides.groups.pop();
    sides.words.truncate(8);
    let positive_first = [
        Side::PosX,
        Side::PosY,
        Side::PosZ,
        Side::NegX,
        Side::NegY,
        Side::NegZ,
    ];
    for sequence in [false, true] {
        pass.order = (!sequence).then(|| [key()].into());
        pass.sequence = sequence.then(|| [one].into());
        pass.face_order = Side::ALL;
        assert_eq!(show(&sides, &pass), GREEN);
        pass.face_order = positive_first;
        assert_eq!(show(&sides, &pass), RED);
        // Quads facing any other way come last.
        assert_eq!(show(&layer, &pass), BLUE);
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn neighbouring_draws_share_a_call_and_keep_the_games_order() {
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let depth = texture(&gpu, TextureFormat::Depth32Float);
    let chunks: Vec<ChunkKey> = (0..40)
        .map(|x| ChunkKey::new(GRID, IVec3::new(x, 0, 0)))
        .collect();
    // Overlapping squares at one depth: any change of order shows.
    let layers = |at: usize| {
        [0u8, 1].map(|variant| {
            let mut layer = square(Layer::Opaque, variant);
            let shift = (at * 7 % 11) as f32 * 0.4 - 2.0;
            layer.words[0] = (4.0 + shift).to_bits();
            layer.words[1] = (4.0 - shift * (at % 3) as f32 * 0.5).to_bits();
            let shade = (at * 6 + 10) as u8;
            layer.words[3] = u32::from_le_bytes([shade, 255 - shade, variant * 255, 255]);
            layer
        })
    };
    let step = |chunk: usize, variant| DrawStep {
        chunk: chunks[chunk],
        layer: Layer::Opaque,
        variants: VariantSet::from(variant),
    };
    let own = |cull| VoxelProgram {
        cull,
        ..VoxelProgram::wgsl(
            "@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> { return in.custom; }",
        )
    };
    let mut pass = VoxelGeometryPass::new("batches", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.depth = Some((view(&depth), true));
    pass.layers[0] = Some(own(None));

    let sequences: [Arc<[DrawStep]>; 4] = [
        (0..40).map(|i| step(i, 0)).collect(),
        (0..40).rev().map(|i| step(i, 0)).collect(),
        (0..40)
            .map(|i| step(i * 13 % 40, (i / 10 % 2) as u8))
            .collect(),
        (0..40).map(|i| step(i, (i % 2) as u8)).collect(),
    ];
    let mut images: Vec<Vec<Vec<u8>>> = Vec::new();
    for cull in [CullMode::Auto, CullMode::Cpu] {
        let mut renderer = flat_renderer(&gpu, cull);
        let batches = renderer.uses_gpu_culling();
        for (at, chunk) in chunks.iter().enumerate() {
            let place = ChunkPlacement::new(IVec3::ZERO);
            renderer
                .upload_encoded(&gpu, *chunk, place, &layers(at))
                .unwrap();
        }
        let mut shown = Vec::new();
        // One program for both variants, then one each.
        for split in [false, true] {
            pass.variants.clear();
            if split {
                pass.variants.push(LayerVariant {
                    layer: Layer::Opaque,
                    variant: 1,
                    program: Some(own(Some(Face::Front))),
                });
            }
            // Runs of equal state: per sequence, without and with the split.
            for (sequence, runs) in sequences.iter().zip([[1, 1], [1, 1], [1, 4], [1, 40]]) {
                pass.sequence = Some(sequence.clone());
                let stats = run(&gpu, &mut renderer, &pass);
                let runs = runs[usize::from(split)];
                let calls = match (batches, runs) {
                    (true, 40) | (false, _) => (0, 40, 0),
                    (true, runs) => (runs, 0, 40),
                };
                assert_eq!(
                    (
                        stats.indirect_batches,
                        stats.direct_draws,
                        stats.batched_draws
                    ),
                    calls
                );
                assert_eq!(stats.triangles, 80);
                shown.push(quasar_frame::read_rgba(&gpu, &color).unwrap());
            }
        }
        images.push(shown);
    }
    assert!(
        images[0] == images[1],
        "batched and direct draws look alike"
    );
    assert!(images[0][0] != images[0][1], "the order shows");
}

/// Chunks that lie all over the pages take one call per page, not one per
/// change of page, once the game says that depth decides.
#[test]
#[ignore = "requires Vulkan"]
fn draws_that_may_change_places_gather_by_page() {
    const CHUNKS: i32 = 12;
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let depth = texture(&gpu, TextureFormat::Depth32Float);
    let mut renderer = flat_renderer_of(&gpu, CullMode::Auto, 1 << 16);
    let batches = renderer.uses_gpu_culling();
    // Three chunks fill a page. Each is a stack of squares at its own depth.
    let quads = 600;
    let chunks: Vec<ChunkKey> = (0..CHUNKS)
        .map(|x| ChunkKey::new(GRID, IVec3::new(x, 0, 0)))
        .collect();
    for (at, chunk) in chunks.iter().enumerate() {
        let layers = [0u8, 1].map(|variant| {
            let shift = at as f32 * 0.3 + f32::from(variant) * 0.1;
            let mut quad = [4.0 - shift, 2.0 + shift, 4.0 + shift, 0.0].map(f32::to_bits);
            quad[3] = u32::from_le_bytes([at as u8 * 20, 255 - at as u8 * 20, variant * 255, 255]);
            let (min, max) = (Vec3::ZERO, Vec3::splat(12.0));
            EncodedLayer::new(Layer::Opaque, quad.repeat(quads), quads as u32, min, max)
                .with_variant(variant)
        });
        renderer
            .upload_encoded(&gpu, *chunk, ChunkPlacement::new(IVec3::ZERO), &layers)
            .unwrap();
    }
    let pages = renderer.page_count();
    assert!(pages >= 4, "{pages}");
    // Neighbours in the game's order never share a page.
    let mixed = (0..CHUNKS).map(|i| chunks[(i * 5 % CHUNKS) as usize]);
    let steps = |variant| {
        mixed.clone().map(move |chunk| DrawStep {
            chunk,
            layer: Layer::Opaque,
            variants: VariantSet::from(variant),
        })
    };
    let mut pass = VoxelGeometryPass::new("pages", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.depth = Some((view(&depth), true));
    pass.layers[0] = Some(VoxelProgram {
        cull: None,
        ..VoxelProgram::wgsl(
            "@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> { return in.custom; }",
        )
    });
    // Chunk by chunk: one step for both variants, and a step for each.
    let both = mixed.clone().map(|chunk| DrawStep {
        chunk,
        layer: Layer::Opaque,
        variants: VariantSet::ALL,
    });
    let turns = steps(0).zip(steps(1)).flat_map(<[DrawStep; 2]>::from);
    let orders = [
        (None, Some(both.collect::<Arc<[_]>>())),
        (None, Some(turns.collect())),
        (None, Some(steps(0).chain(steps(1)).collect::<Arc<[_]>>())),
        (Some(mixed.clone().collect::<Arc<[_]>>()), None),
    ];
    for (order, sequence) in orders {
        (pass.order, pass.sequence) = (order, sequence);
        let mut shown = Vec::new();
        for any_order in [false, true] {
            pass.layers[0].as_mut().unwrap().any_order = any_order;
            let stats = run(&gpu, &mut renderer, &pass);
            assert_eq!((draws(&stats), stats.reused_draws), (24, 0));
            let runs = stats.indirect_batches + stats.direct_draws;
            if batches {
                assert_eq!(runs <= 2 * pages, any_order, "{runs} runs, {pages} pages");
            }
            shown.push(quasar_frame::read_rgba(&gpu, &color).unwrap());
        }
        assert!(shown[0] == shown[1], "depth decides");
        assert_ne!(pixel(&shown[0], 32, 32), NOTHING);

        // The same pass in the middle of a frame that the game records.
        let mut encoder = gpu.encoder("the game's");
        let encoded = renderer.encode_pass(&gpu, &mut encoder, &pass).unwrap();
        let stats = encoded.stats;
        assert_eq!(stats.reused_draws + stats.joined_draws, 24);
        gpu.queue.submit([encoder.finish()]);
        assert!(quasar_frame::read_rgba(&gpu, &color).unwrap() == shown[0]);
    }
}

/// A pass that comes back unchanged takes its draws from the last one, and
/// notices whatever could change them.
#[test]
#[ignore = "requires Vulkan"]
fn an_unchanged_sequence_is_worked_out_once() {
    use quasar_voxel::Face as Side;
    let gpu = Gpu::headless().unwrap();
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let [a, b] = [0, 1].map(|x| ChunkKey::new(GRID, IVec3::new(x, 0, 0)));
    let place = ChunkPlacement::new(IVec3::ZERO);
    let both = [square(Layer::Opaque, 0), square(Layer::Opaque, 1)];
    for chunk in [a, b] {
        renderer.upload_encoded(&gpu, chunk, place, &both).unwrap();
    }
    let step = |chunk, variant| DrawStep {
        chunk,
        layer: Layer::Opaque,
        variants: VariantSet::from(variant),
    };
    let mut pass = VoxelGeometryPass::new("kept", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.layers[0] = Some(paint("1.0, 0.0, 0.0, 1.0"));
    pass.variants = vec![LayerVariant {
        layer: Layer::Opaque,
        variant: 1,
        program: Some(paint("0.0, 1.0, 0.0, 1.0")),
    }];
    pass.sequence = Some([step(a, 1), step(b, 1), step(a, 0), step(b, 0)].into());
    let beyond = |by: DVec3| {
        let camera = camera();
        VoxelCamera::looking(camera.position + by, Vec3::Z, Vec3::Y, camera.projection).unwrap()
    };
    let show = |renderer: &mut VoxelRenderer, pass: &VoxelGeometryPass| {
        let stats = run(&gpu, renderer, pass);
        let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
        let reused = stats.reused_draws;
        // Draws that are part of another one count when all are reused.
        let all = reused + stats.joined_draws;
        let reused = if all == draws(&stats) { all } else { reused };
        (pixel(&rgba, 32, 32), draws(&stats), reused)
    };
    assert_eq!(show(&mut renderer, &pass), (RED, 4, 0));
    // A pass that is prepared but never submitted leaves nothing half done.
    drop(renderer.prepare_pass(&gpu, &pass).unwrap());
    for _ in 0..2 {
        assert_eq!(show(&mut renderer, &pass), (RED, 4, 4));
    }
    // The camera doesn't matter, and neither do other passes in between.
    let mut away = pass.clone();
    away.camera = beyond(DVec3::X * 100.0);
    assert_eq!(show(&mut renderer, &away), (NOTHING, 4, 4));
    away.label = "another".into();
    away.sequence = Some([step(a, 1)].into());
    assert_eq!(show(&mut renderer, &away), (NOTHING, 1, 0));
    assert_eq!(show(&mut renderer, &pass), (RED, 4, 4));

    // Chunks that it doesn't list come, change and go.
    let other = ChunkKey::new(GRID, IVec3::new(9, 0, 0));
    for _ in 0..2 {
        (renderer.upload_encoded(&gpu, other, place, &both)).unwrap();
        assert_eq!(show(&mut renderer, &pass), (RED, 4, 4));
    }
    renderer.remove(other);
    assert_eq!(show(&mut renderer, &pass), (RED, 4, 4));

    // Another order, another program, another corner order, other chunks. The
    // steps that are the same as before are kept.
    Arc::make_mut(pass.sequence.as_mut().unwrap()).reverse();
    assert_eq!(show(&mut renderer, &pass), (GREEN, 4, 1));
    assert_eq!(show(&mut renderer, &pass), (GREEN, 4, 4));
    pass.variants[0].program = Some(paint("0.0, 0.0, 1.0, 1.0"));
    assert_eq!(show(&mut renderer, &pass).0, BLUE);
    pass.variants[0].program = None;
    assert_eq!(show(&mut renderer, &pass), (RED, 2, 0));
    pass.variants.clear();
    assert_eq!(show(&mut renderer, &pass), (RED, 4, 0));
    pass.quad_indices = QuadIndices::new([1, 2, 3, 1, 3, 0]).unwrap();
    assert_eq!(show(&mut renderer, &pass), (RED, 4, 4));
    renderer.remove(b);
    assert_eq!(show(&mut renderer, &pass), (RED, 2, 2));
    let order = pass.sequence.take().unwrap();
    pass.order = Some([a].into());
    assert_eq!(show(&mut renderer, &pass), (RED, 2, 0));
    assert_eq!(show(&mut renderer, &pass), (RED, 2, 2));
    renderer.upload_encoded(&gpu, other, place, &both).unwrap();
    assert_eq!(show(&mut renderer, &pass), (RED, 2, 2));
    pass.order = None;
    pass.sequence = Some(order);

    // Face groups are skipped by the camera, so they are looked at each time.
    let mut faces = square(Layer::Opaque, 0);
    faces.groups[0].facing = Some(Side::NegZ);
    renderer.upload_encoded(&gpu, a, place, &[faces]).unwrap();
    pass.layers[0].as_mut().unwrap().cull = Some(Face::Back);
    let seen = show(&mut renderer, &pass).1;
    pass.camera = beyond(DVec3::Z * 100.0);
    let behind = show(&mut renderer, &pass);
    assert_eq!((seen + behind.1, behind.2), (1, 0));
    pass.face_groups = false;
    assert_eq!(show(&mut renderer, &pass).1, 1);
    pass.camera = camera();
    assert_eq!(show(&mut renderer, &pass).2, 1);
}

/// Material classes that a game lists apart but draws alike cost nothing.
#[test]
#[ignore = "requires Vulkan"]
fn variants_with_equal_programs_share_calls() {
    const CHUNKS: i32 = 2000;
    const VARIANTS: u8 = 6;
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let batches = renderer.uses_gpu_culling();
    let mut sequence = Vec::new();
    for x in 0..CHUNKS {
        let chunk = ChunkKey::new(GRID, IVec3::new(x, 0, 0));
        let layers: Vec<_> = (0..VARIANTS).map(|v| square(Layer::Opaque, v)).collect();
        let place = ChunkPlacement::new(IVec3::ZERO);
        renderer
            .upload_encoded(&gpu, chunk, place, &layers)
            .unwrap();
        sequence.extend((0..VARIANTS).map(|variant| DrawStep {
            chunk,
            layer: Layer::Opaque,
            variants: VariantSet::from(variant),
        }));
    }
    let mut pass = VoxelGeometryPass::new("classes", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.sequence = Some(sequence.into());
    let own = |variant, program| LayerVariant {
        layer: Layer::Opaque,
        variant,
        program: Some(program),
    };
    pass.variants = (0..VARIANTS)
        .map(|v| own(v, paint("1.0, 0.0, 0.0, 1.0")))
        .collect();
    let mut calls = |pass: &VoxelGeometryPass| {
        let stats = run(&gpu, &mut renderer, pass);
        assert_eq!(draws(&stats), CHUNKS as usize * usize::from(VARIANTS));
        let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
        // A single draw needs no batch.
        let calls = stats.indirect_batches + stats.direct_draws;
        (calls, pixel(&rgba, 32, 32))
    };
    let expect = |count| if batches { count } else { 0 };
    // One call for each page of geometry: a handful.
    let (alike, shown) = calls(&pass);
    assert_eq!(shown, RED);
    assert!((expect(1)..=expect(4)).contains(&alike), "{alike} calls");

    // A program of its own, or other render state, takes a call of its own.
    pass.variants[5] = own(5, paint("0.0, 1.0, 0.0, 1.0"));
    let (split, shown) = calls(&pass);
    assert_eq!(shown, GREEN);
    assert!(split >= expect(CHUNKS as usize), "{split} calls");
    let mut blended = paint("1.0, 0.0, 0.0, 1.0");
    blended.blend = vec![Some(BlendState::ALPHA_BLENDING)];
    pass.variants[5] = own(5, blended);
    assert!(calls(&pass).0 >= expect(CHUNKS as usize));
}

/// A game that switches its shaders gets rid of the old ones and keeps the
/// land.
#[test]
#[ignore = "requires Vulkan"]
fn forgotten_programs_are_freed_and_made_again() {
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let chunk = ChunkKey::new(GRID, IVec3::ZERO);
    let place = ChunkPlacement::new(IVec3::ZERO);
    renderer
        .upload_encoded(&gpu, chunk, place, &[square(Layer::Opaque, 0)])
        .unwrap();
    let mut pass = VoxelGeometryPass::new("sets", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    let kept = || {
        gpu.wait().unwrap();
        let hub = gpu.instance.generate_report().unwrap().hub;
        (
            hub.shader_modules.num_kept_from_user,
            hub.render_pipelines.num_kept_from_user,
        )
    };
    let show = |rgba: Vec<u8>| pixel(&rgba, 32, 32);
    let before = kept();
    for i in 0..10 {
        pass.layers[0] = Some(paint(&format!("1.0, 0.0, 0.0, {i}.0 + 1.0")));
        run(&gpu, &mut renderer, &pass);
    }
    let many = kept();
    assert!(many.0 >= before.0 + 10 && many.1 >= before.1 + 10);
    // Commands recorded before are still good.
    let recorded = renderer.prepare_pass(&gpu, &pass).unwrap();
    renderer.forget_programs();
    gpu.queue.submit([recorded.commands]);
    assert_eq!(show(quasar_frame::read_rgba(&gpu, &color).unwrap()), RED);
    assert_eq!(kept(), before);
    pass.layers[0] = Some(paint("0.0, 1.0, 0.0, 1.0"));
    run(&gpu, &mut renderer, &pass);
    assert_eq!(show(quasar_frame::read_rgba(&gpu, &color).unwrap()), GREEN);
    run(&gpu, &mut renderer, &pass);
}

/// What a pass draws with is compiled on another thread, before there is any
/// chunk, and the first pass that draws with it compiles nothing.
#[test]
#[ignore = "requires Vulkan"]
fn a_pass_is_compiled_ahead_of_its_first_draw() {
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let formats = PassFormats {
        colors: vec![color.format()],
        depth: None,
        samples: 1,
    };
    let tinted = |green: f32| {
        let program = VoxelProgram::wgsl(format!(
            "@group(1) @binding(0) var picture: texture_2d<f32>;
@group(1) @binding(1) var nearest: sampler;
@group(1) @binding(2) var<uniform> tint: vec4<f32>;
@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {{
    let blue = textureSampleLevel(picture, nearest, vec2(0.5), 0.0);
    return vec4(tint.x, {green:?}, blue.z, 1.0);
}}"
        ));
        VoxelProgram {
            cull: None,
            ..program
        }
    };
    let mut ahead = VoxelGeometryPass::new("world", camera());
    ahead.layers[0] = Some(tinted(0.0));
    ahead.layers[2] = Some(tinted(1.0));
    let mut pass = ahead.clone();
    ahead.bindings = ProgramBindings::new()
        .placeholder(1, 0, BindingKind::Texture(TextureFormat::Rgba8Unorm))
        .placeholder(1, 1, BindingKind::Sampler(SamplerBindingType::Filtering))
        .placeholder(1, 2, BindingKind::MovingUniform);
    let blue = quasar_frame::TextureDesc::new("blue", TextureFormat::Rgba8Unorm, (1, 1))
        .filled(&gpu, &[0, 0, 255, 255])
        .unwrap();
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.bindings = ProgramBindings::new()
        .texture(1, 0, &view(&blue))
        .sampler(1, 1, PassSampler::NEAREST)
        .block(1, 2, &[0u8; 16]);

    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let build = |renderer: &VoxelRenderer, pass: &VoxelGeometryPass| {
        let mut build = renderer.pipeline_build(&gpu);
        build.add_pass(pass, &formats);
        // Once more, as another pass of a frame would.
        build.add_pass(pass, &formats);
        std::thread::spawn(|| build.run()).join().unwrap()
    };
    let built = build(&renderer, &ahead);
    // Two programs, for the game's quads and for smooth geometry.
    let installed = renderer.install(built);
    assert_eq!((installed.pipelines, installed.failures), (4, vec![]));
    let again = build(&renderer, &ahead);
    assert_eq!(renderer.install(again).pipelines, 0);

    let place = ChunkPlacement::new(IVec3::ZERO);
    let layers = [square(Layer::Opaque, 0), square(Layer::Translucent, 0)];
    let show = |renderer: &mut VoxelRenderer, layer: usize| {
        renderer
            .upload_encoded(&gpu, key(), place, &layers[layer..][..1])
            .unwrap();
        let stats = run(&gpu, renderer, &pass);
        assert_eq!(draws(&stats), 1);
        let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
        (stats.pipelines_created, pixel(&rgba, 32, 32))
    };
    let cyan = [0, 255, 255, 255];
    assert_eq!(show(&mut renderer, 0), (0, BLUE));
    assert_eq!(show(&mut renderer, 1), (0, cyan));

    // Without it, the first draw of each layer compiles.
    let mut other = flat_renderer(&gpu, CullMode::Auto);
    assert_eq!(show(&mut other, 0), (1, BLUE));
    assert_eq!(show(&mut other, 0), (0, BLUE));
    assert_eq!(show(&mut other, 1), (1, cyan));

    // A new set that shares a program with the old one, which goes in between.
    let mut next = ahead.clone();
    next.layers[2] = Some(tinted(0.5));
    let next = build(&renderer, &next);
    renderer.forget_programs();
    assert_eq!(renderer.install(next).pipelines, 4);
    assert_eq!(show(&mut renderer, 0), (0, BLUE));
    assert_eq!(show(&mut renderer, 1), (1, cyan), "not in the new set");

    // Installed programs stay, however many others the game draws with.
    let mut many = pass.clone();
    for i in 0..100 {
        many.layers[0] = Some(paint(&format!("1.0, 0.0, 0.0, {i}.0 + 1.0")));
        renderer.prepare_pass(&gpu, &many).unwrap();
    }
    assert_eq!(show(&mut renderer, 0), (0, BLUE));
}

/// What doesn't compile is told by pass and layer, and the rest is there.
#[test]
#[ignore = "requires Vulkan"]
fn a_program_that_fails_to_compile_ahead_leaves_the_others() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let formats = |colors| PassFormats {
        colors: vec![TextureFormat::Rgba8Unorm; colors],
        depth: None,
        samples: 1,
    };
    let broken = LayerVariant {
        layer: Layer::Opaque,
        variant: 3,
        program: Some(paint("nonsense")),
    };
    let mut mixed = VoxelGeometryPass::new("mixed", camera());
    mixed.layers[0] = Some(paint("1.0, 0.0, 0.0, 1.0"));
    mixed.variants = vec![broken];
    let mut plain = VoxelGeometryPass::new("plain", camera());
    plain.layers[1] = Some(VoxelProgram::wgsl(""));
    let mut build = renderer.pipeline_build(&gpu).with_threads(2);
    build.add_pass(&mixed, &formats(1));
    build.add_pass(&plain, &formats(2));
    build.add_pass(&plain, &formats(9));
    let built = build.run();
    let names: Vec<_> = built
        .failures()
        .iter()
        .map(|f| (f.label.as_str(), f.layer, f.variant))
        .collect();
    let plain_cutout = ("plain", Layer::Cutout, None);
    let expected = [
        ("mixed", Layer::Opaque, Some(3)),
        plain_cutout,
        plain_cutout,
    ];
    assert_eq!(names, expected);
    let texts: Vec<_> = built.failures().iter().map(|f| &f.error).collect();
    for (text, part) in texts.iter().zip(["nonsense", "fs_program", "at most 8"]) {
        assert!(text.to_string().contains(part), "{text}");
    }
    let installed = renderer.install(built);
    assert_eq!((installed.pipelines, installed.failures.len()), (2, 3));

    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let place = ChunkPlacement::new(IVec3::ZERO);
    let mut show = |pass: &mut VoxelGeometryPass, variant| {
        let layers = [square(Layer::Opaque, variant)];
        renderer
            .upload_encoded(&gpu, key(), place, &layers)
            .unwrap();
        pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
        let prepared = renderer.prepare_pass(&gpu, pass)?;
        gpu.queue.submit([prepared.commands]);
        Ok::<_, quasar_frame::GraphicsError>(prepared.stats.pipelines_created)
    };
    // It fails in every pass, also in the second.
    assert!(show(&mut mixed, 3).is_err());
    assert!(show(&mut mixed, 3).is_err());
    mixed.variants.clear();
    assert_eq!(show(&mut mixed, 0).unwrap(), 0);
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(pixel(&rgba, 32, 32), RED);
}

/// GLSL and SPIR-V programs have one vertex stage for all kinds of geometry,
/// and so one pipeline.
#[cfg(feature = "glsl")]
#[test]
#[ignore = "requires Vulkan"]
fn glsl_programs_need_one_pipeline() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let mut pass = VoxelGeometryPass::new("glsl", camera());
    pass.layers[0] = Some(VoxelProgram {
        source: ProgramSource::Glsl {
            vertex: "#version 450\nvoid main() { gl_Position = vec4(0.0); }".into(),
            fragment: "#version 450\nvoid main() {}".into(),
        },
        ..VoxelProgram::wgsl("")
    });
    let formats = PassFormats {
        colors: Vec::new(),
        depth: Some(TextureFormat::Depth32Float),
        samples: 1,
    };
    let mut build = renderer.pipeline_build(&gpu);
    build.add_pass(&pass, &formats);
    let installed = renderer.install(build.run());
    assert_eq!((installed.pipelines, installed.failures), (1, vec![]));
    let depth = texture(&gpu, TextureFormat::Depth32Float);
    pass.depth = Some((view(&depth), true));
    let stats = run(&gpu, &mut renderer, &pass);
    assert!(draws(&stats) > 0);
    assert_eq!(stats.pipelines_created, 0);
}

/// The formats decide whether a program has colour to write, not the targets
/// of the pass, which `prepare_draws` leaves aside.
#[test]
#[ignore = "requires Vulkan"]
fn a_program_draws_depth_and_colour_by_the_formats() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let depth = texture(&gpu, TextureFormat::Depth32Float);
    let mut pass = VoxelGeometryPass::new("both", camera());
    pass.shading = unlit();
    // The built-in shading, which a pass without colour leaves out.
    pass.layers[0] = Some(VoxelProgram::wgsl(""));
    let mut draw = |colors: Vec<TextureFormat>| {
        let shown = view(&color);
        let attachments: Vec<_> = colors
            .iter()
            .map(|_| {
                Some(RenderPassColorAttachment {
                    view: &shown,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })
            })
            .collect();
        let formats = PassFormats {
            colors,
            depth: Some(depth.format()),
            samples: 1,
        };
        let mut encoder = gpu.encoder("both");
        let draws = renderer.prepare_draws(&gpu, &mut encoder, &pass, &formats);
        let draws = draws.unwrap();
        draws.draw(&mut encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &attachments,
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &view(&depth),
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.0),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        }));
        gpu.queue.submit([encoder.finish()]);
    };
    draw(Vec::new());
    draw(vec![color.format()]);
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(pixel(&rgba, 32, 32), RED);
}

/// What a chunk's upload puts side by side is one draw, up to what the pass
/// leaves out.
#[test]
#[ignore = "requires Vulkan"]
fn neighbours_in_an_upload_are_one_draw() {
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let place = ChunkPlacement::new(IVec3::ZERO);
    let chunks = [0, 1].map(|x| ChunkKey::new(GRID, IVec3::new(x, 0, 0)));
    let layers = [0, 1, 2].map(|variant| square(Layer::Opaque, variant));
    for chunk in chunks {
        renderer
            .upload_encoded(&gpu, chunk, place, &layers)
            .unwrap();
    }
    let mut pass = VoxelGeometryPass::new("joined", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.layers[0] = Some(paint("1.0, 0.0, 0.0, 1.0"));
    let without_middle: VariantSet = [0u8, 2].into_iter().collect();
    for any_order in [false, true] {
        pass.layers[0].as_mut().unwrap().any_order = any_order;
        for (variants, each, joined) in [(VariantSet::ALL, 1, 2), (without_middle, 2, 0)] {
            let step = |chunk| DrawStep {
                chunk,
                layer: Layer::Opaque,
                variants,
            };
            pass.sequence = Some(chunks.map(step).into());
            let show = |renderer: &mut VoxelRenderer| {
                let stats = run(&gpu, renderer, &pass);
                let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
                assert_eq!(pixel(&rgba, 32, 32), RED);
                (
                    stats.direct_draws + stats.batched_draws,
                    stats.joined_draws,
                    stats.triangles,
                )
            };
            let all = (2 * each, 2 * joined, 4 * (each + joined));
            assert_eq!(show(&mut renderer), all);
            // Replacing one chunk changes only its own draws.
            renderer
                .upload_encoded(&gpu, chunks[1], place, &layers)
                .unwrap();
            assert_eq!(show(&mut renderer), all);
            assert_eq!(show(&mut renderer), all);
        }
    }
}

#[cfg(feature = "glsl")]
#[test]
#[ignore = "requires Vulkan"]
fn glsl_programs_find_their_quad_and_corner_in_the_vertex_index() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let place = ChunkPlacement::new(IVec3::ZERO);
    // Quads after the first one in the page, so that the base counts.
    let chunks = [0, 1, 2].map(|x| ChunkKey::new(GRID, IVec3::new(x, 0, 0)));
    for (chunk, color) in chunks.iter().zip([RED, GREEN, BLUE]) {
        let mut layer = square(Layer::Opaque, 0);
        layer.words[3] = u32::from_le_bytes(color);
        renderer
            .upload_encoded(&gpu, *chunk, place, &[layer])
            .unwrap();
    }
    let vertex = r#"#version 450
layout(set = 0, binding = 8) readonly buffer Geometry { uint words[]; };
layout(location = 0) out vec4 color;
void main() {
    int quad = int(gl_VertexIndex) / 4;
    int corner = int(gl_VertexIndex) % 4;
    vec2 at = vec2(corner == 1 || corner == 2 ? 1.0 : 0.0, corner >= 2 ? 1.0 : 0.0);
    // Each quad fills its own third of the screen.
    gl_Position = vec4((float(quad) + at.x) * 2.0 / 3.0 - 1.0, at.y * 2.0 - 1.0, 0.5, 1.0);
    color = unpackUnorm4x8(words[quad * 4 + 3]);
}
"#;
    let fragment = r#"#version 450
layout(location = 0) in vec4 color;
layout(location = 0) out vec4 shown;
void main() { shown = color; }
"#;
    let source = ProgramSource::Glsl {
        vertex: vertex.into(),
        fragment: fragment.into(),
    };
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let mut pass = VoxelGeometryPass::new("glsl quads", camera());
    pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
    pass.order = Some(chunks.into());
    let mut program = paint("0.0, 0.0, 0.0, 0.0");
    // SAFETY: it has no loops or divisions, and its indices are in range.
    #[allow(unsafe_code)]
    let trusted = unsafe {
        let source = source.clone();
        source.with_checks(ShaderRuntimeChecks::unchecked())
    };
    for source in [source.clone(), source.shared(), trusted] {
        program.source = source;
        pass.layers[0] = Some(program.clone());
        run(&gpu, &mut renderer, &pass);
        let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
        for (x, color) in [(10, RED), (32, GREEN), (54, BLUE)] {
            for y in [2, 61] {
                assert_eq!(pixel(&rgba, x, y), color);
            }
        }
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn a_pass_picks_the_corner_each_triangle_starts_with() {
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    // Each triangle takes the flat colour of its first corner: red is the
    // square's +x side, green its +y side.
    let program = VoxelProgram {
        cull: None,
        ..VoxelProgram::wgsl(
            r#"
fn vs_program(v: VertexOutput) -> VertexOutput {
    var out = v;
    out.custom_flat = vec4<u32>(vec2<u32>(v.local.xy > vec2(6.0)), 0u, 1u);
    return out;
}
@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(in.custom_flat);
}
"#,
        )
    };
    let [origin, x, both, y] = [NOTHING, RED, [255, 255, 0, 255], GREEN];
    let chunks: Vec<ChunkKey> = (0..3)
        .map(|x| ChunkKey::new(GRID, IVec3::new(x, 0, 0)))
        .collect();
    let steps = |count: usize| {
        let chunks = chunks[..count].iter();
        chunks.map(|&chunk| DrawStep {
            chunk,
            layer: Layer::Opaque,
            variants: 0.into(),
        })
    };
    let mut pass = VoxelGeometryPass::new("corners", camera());
    pass.targets = vec![target(&color, Some([0.5, 0.5, 0.5, 1.0]))];
    pass.layers[0] = Some(program);
    for cull in [CullMode::Auto, CullMode::Cpu] {
        let mut renderer = flat_renderer(&gpu, cull);
        for chunk in &chunks {
            let place = ChunkPlacement::new(IVec3::ZERO);
            renderer
                .upload_encoded(&gpu, *chunk, place, &[square(Layer::Opaque, 0)])
                .unwrap();
        }
        // The colours of the triangles with corner 1 and with corner 3.
        // The default comes back after the others.
        for (corners, shown) in [
            ([0, 1, 2, 0, 2, 3], [origin, origin]),
            ([2, 0, 1, 0, 2, 3], [both, origin]),
            ([1, 2, 0, 3, 0, 2], [x, y]),
            (QuadIndices::default().corners(), [origin, origin]),
        ] {
            pass.quad_indices = QuadIndices::new(corners).unwrap();
            // One direct draw, then a batch.
            for count in [1, 3] {
                pass.sequence = Some(steps(count).collect());
                run(&gpu, &mut renderer, &pass);
                let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
                // Looking along +z, +x is on the left.
                let pixels = [pixel(&rgba, 28, 36), pixel(&rgba, 36, 28)];
                assert_eq!(pixels, shown, "{corners:?}, {count} draws, {cull:?}");
            }
        }
    }
}

/// How a pass lists its chunks.
#[derive(Clone, Copy, PartialEq)]
enum Lists {
    Order,
    Sequence,
    /// A sequence with a step for each variant.
    Variants,
}

#[test]
#[ignore = "requires Vulkan"]
fn kept_lists_in_any_order_follow_what_changes() {
    follows_what_changes(Lists::Sequence, true);
    follows_what_changes(Lists::Order, true);
}

#[test]
#[ignore = "requires Vulkan"]
fn kept_lists_in_their_order_follow_what_changes() {
    follows_what_changes(Lists::Sequence, false);
    follows_what_changes(Lists::Order, false);
    follows_what_changes(Lists::Variants, false);
}

/// Clusters have to end where the groups do, and have all quads.
#[test]
#[ignore = "requires Vulkan"]
fn clusters_add_up_to_their_groups() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let (min, max) = (Vec3::ZERO, Vec3::splat(4.0));
    let mut layer = EncodedLayer::new(Layer::Opaque, vec![0; 40], 10, min, max);
    let group = |quads| FaceGroup {
        facing: None,
        quads,
        min,
        max,
    };
    layer.groups = vec![group(4), group(0), group(6)];
    layer.groups[2].facing = Some(quasar_voxel::Face::PosX);
    layer.split(3, |_| (None, min, max));
    let quads = |layer: &EncodedLayer| -> Vec<u32> {
        layer.clusters.iter().map(|cluster| cluster.quads).collect()
    };
    assert_eq!(quads(&layer), [3, 1, 3, 3]);
    let mut upload = |clusters: &[u32]| {
        layer.clusters = clusters.iter().map(|quads| group(*quads)).collect();
        let place = ChunkPlacement::new(IVec3::ZERO);
        let layers = std::slice::from_ref(&layer);
        renderer.upload_encoded(&gpu, key(), place, layers).is_ok()
    };
    for fits in [&[][..], &[4, 6], &[1, 3, 0, 6], &[2, 2, 5, 1]] {
        assert!(upload(fits), "{fits:?}");
    }
    for wrong in [&[10][..], &[4, 5], &[4, 7], &[5, 5]] {
        assert!(!upload(wrong), "{wrong:?}");
    }
}

/// Chunks come, go and change while a list is kept. Whatever happened, it
/// draws just what a pass draws that starts anew.
fn follows_what_changes(lists_as: Lists, any_order: bool) {
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    // Small pages, so that chunks change pages too.
    let mut renderer = flat_renderer_of(&gpu, CullMode::Auto, 1 << 16);
    let mut some = 349u32;
    let mut random = move |below: u32| {
        some = some.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (some >> 16) % below
    };
    // Every draw adds a little to where it is, so none is missed. Where the
    // order counts, it also takes away half of what is there.
    let add = BlendComponent {
        src_factor: BlendFactor::One,
        dst_factor: match any_order {
            true => BlendFactor::One,
            false => BlendFactor::OneMinusSrcAlpha,
        },
        operation: BlendOperation::Add,
    };
    let strength = match any_order {
        true => "1.0",
        false => "vec4(vec3(40.0), 127.0)",
    };
    let program = |tint: &str| VoxelProgram {
        cull: None,
        depth_write: false,
        any_order,
        blend: vec![Some(BlendState {
            color: add,
            alpha: add,
        })],
        ..VoxelProgram::wgsl(format!(
            "@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {{ return in.custom * {tint} * {strength}; }}"
        ))
    };
    let chunk = |at: u32| ChunkKey::new(GRID, IVec3::new(at as i32, 0, 0));
    const CHUNKS: u32 = 60;
    let upload = |renderer: &mut VoxelRenderer, at: u32, look: u32| {
        let layers = [Layer::Opaque, Layer::Cutout].map(|layer| {
            [0u8, 1, 2].map(|variant| {
                let spot = (at * 7 + look + u32::from(variant)) % 36;
                let mut quad = [
                    (spot % 6) as f32 * 2.0 - 1.0,
                    (spot / 6) as f32 * 2.0 - 1.0,
                    4.0,
                    0.0,
                ]
                .map(f32::to_bits);
                quad[3] = u32::from_le_bytes([1, 1 + variant, 1 + (look % 3) as u8, 1]);
                let (min, max) = (Vec3::splat(-4.0), Vec3::splat(16.0));
                // What is out of sight fills the pages.
                let mut words = quad.to_vec();
                words.extend([1e6f32.to_bits(); 4].repeat(79));
                let place = Vec3::from_array([0, 1, 2].map(|i| f32::from_bits(quad[i])));
                let mut layer = EncodedLayer::new(layer, words, 80, min, max);
                layer.split(16, |index| match index {
                    0 => (None, place, place + Vec3::new(4.0, 4.0, 0.0)),
                    _ => (None, Vec3::splat(1e6), Vec3::splat(1e6 + 4.0)),
                });
                assert_eq!(layer.clusters.len(), 5);
                layer.with_variant(variant)
            })
        });
        let layers: Vec<_> = (layers.into_iter().flatten())
            .take(1 + (look % 6) as usize)
            .collect();
        let place = ChunkPlacement::new(IVec3::ZERO);
        renderer
            .upload_encoded(&gpu, chunk(at), place, &layers)
            .unwrap();
    };
    for at in 0..CHUNKS / 2 {
        upload(&mut renderer, at, at);
    }
    let step = |layer, at| DrawStep {
        chunk: chunk(at),
        layer,
        variants: VariantSet::ALL,
    };
    let mut lists: [Vec<u32>; 2] = [(0..40).collect(), (10..CHUNKS).collect()];
    let mut pass = VoxelGeometryPass::new("kept", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0; 4]))];
    pass.layers = [
        Some(program("vec4(1.0, 0.0, 1.0, 1.0)")),
        Some(program("vec4(0.0, 1.0, 1.0, 1.0)")),
        None,
    ];
    let mut reused = 0;
    let mut whole = 0;
    for round in 0..400 {
        for _ in 0..random(4) {
            let at = random(CHUNKS);
            match random(4) {
                0 => _ = renderer.remove(chunk(at)),
                _ => upload(&mut renderer, at, random(1000)),
            }
        }
        if random(2) == 0 {
            for list in &mut lists {
                for _ in 0..random(3) {
                    let at = random(list.len() as u32) as usize;
                    match random(5) {
                        0 | 1 if list.len() > 20 => _ = list.remove(at),
                        // It may be there twice.
                        2 | 3 => list.insert(at, random(CHUNKS)),
                        _ => list.swap(at, 0),
                    }
                }
            }
        }
        let mut order = [(Layer::Opaque, &lists[0]), (Layer::Cutout, &lists[1])];
        if random(50) == 0 {
            order.reverse();
        }
        let steps = order.map(|(layer, list)| list.iter().map(move |at| step(layer, *at)));
        let steps = steps.into_iter().flatten();
        match lists_as {
            Lists::Order => pass.order = Some(lists[0].iter().map(|at| chunk(*at)).collect()),
            Lists::Sequence => pass.sequence = Some(steps.collect()),
            Lists::Variants => {
                let each = |step: DrawStep| {
                    [0u8, 1, 2].map(|variant| DrawStep {
                        variants: variant.into(),
                        ..step
                    })
                };
                // Now and then a single one is missing.
                let mut steps: Vec<_> = steps.flat_map(each).collect();
                if random(4) == 0 {
                    steps.remove(random(steps.len() as u32) as usize);
                }
                pass.sequence = Some(steps.into());
            }
        }
        let mut shown = Vec::new();
        for label in ["kept".to_string(), format!("new {round}")] {
            pass.label = label;
            let stats = run(&gpu, &mut renderer, &pass);
            assert_eq!(stats.records, draws(&stats), "{round}");
            if shown.is_empty() {
                reused += stats.reused_draws;
                whole += draws(&stats) - stats.joined_draws;
            } else {
                assert_eq!(stats.reused_draws, 0);
            }
            let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
            shown.push((draws(&stats), stats.triangles, rgba));
        }
        assert!(shown[0] == shown[1], "{round}");
        for cull in [CullMode::Auto, CullMode::Cpu] {
            pass.label = format!("{cull:?}");
            pass.cull = Some(cull);
            let stats = run(&gpu, &mut renderer, &pass);
            let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
            assert!(rgba == shown[0].2, "{round}, {cull:?}");
            assert!(cull == CullMode::Auto || stats.clusters_culled > 20);
        }
        pass.cull = None;
        assert_ne!(pixel(&shown[0].2, 32, 32), [0; 4]);
    }
    assert!(renderer.page_count() > 2);
    assert!(reused * 10 > whole * 7, "{reused} of {whole}");
}

/// Passes with cameras, bindings and lists of their own are prepared one after
/// the other and share a render pass. It looks as if each had its own.
#[test]
#[ignore = "requires Vulkan"]
fn prepared_draws_share_a_render_pass() {
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let depth = texture(&gpu, TextureFormat::Depth32Float);
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let chunks = [0, 1, 2, 3].map(|x| ChunkKey::new(GRID, IVec3::new(x, 0, 0)));
    let place = ChunkPlacement::new(IVec3::ZERO);
    for (chunk, at) in chunks.iter().zip([0.0f32, 3.0, 6.0, 1.0]) {
        let words = [at, at, 4.0, 0.0].map(f32::to_bits).to_vec();
        let (min, max) = (Vec3::splat(-1.0), Vec3::splat(12.0));
        let layers = [Layer::Opaque, Layer::Translucent]
            .map(|layer| EncodedLayer::new(layer, words.clone(), 1, min, max));
        renderer
            .upload_encoded(&gpu, *chunk, place, &layers)
            .unwrap();
    }
    let program = |any_order| VoxelProgram {
        cull: None,
        any_order,
        ..VoxelProgram::wgsl(
            "@group(1) @binding(0) var<uniform> tint: vec4<f32>;\n\
             @fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> { return tint; }",
        )
    };
    // The same label twice: the lists differ by a chunk, so what is kept of
    // the first one is no longer right for the second.
    let look = |right: f64, tint: [f32; 4], listed: &[usize]| {
        let mut pass = VoxelGeometryPass::new("terrain", camera());
        pass.camera.position.x += right;
        pass.camera = VoxelCamera::looking(
            pass.camera.position,
            Vec3::Z,
            Vec3::Y,
            pass.camera.projection,
        )
        .unwrap();
        pass.shading = unlit();
        pass.layers[0] = Some(program(true));
        let bytes: Vec<u8> = tint.iter().flat_map(|v| v.to_ne_bytes()).collect();
        pass.bindings.set_block(1, 0, &bytes);
        let steps = listed.iter().map(|at| DrawStep {
            chunk: chunks[*at],
            layer: Layer::Opaque,
            variants: VariantSet::ALL,
        });
        pass.sequence = Some(steps.collect());
        pass
    };
    let mut sorted = look(1.0, [0.0, 0.0, 1.0, 1.0], &[]);
    sorted.sequence = None;
    sorted.layers = [None, None, Some(program(false))];
    let mut passes = [
        look(-3.0, [1.0, 0.0, 0.0, 1.0], &[0, 1, 2]),
        look(4.0, [0.0, 1.0, 0.0, 1.0], &[0, 2]),
        look(8.0, [1.0, 1.0, 0.0, 1.0], &[0, 3, 2]),
        sorted,
    ];
    let clear = |encoder: &mut CommandEncoder| {
        let mut nothing = VoxelGeometryPass::new("clear", camera());
        nothing.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
        nothing.depth = Some((view(&depth), true));
        let colors: Vec<_> = nothing
            .targets
            .iter()
            .map(|t| Some(t.attachment()))
            .collect();
        drop(encoder.begin_render_pass(&RenderPassDescriptor {
            color_attachments: &colors,
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &view(&depth),
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.0),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        }));
    };
    // The kept lists of the frames before are there from the second round on.
    for round in 0..3 {
        let mut encoder = gpu.encoder("clear");
        clear(&mut encoder);
        gpu.queue.submit([encoder.finish()]);
        for pass in &mut passes {
            pass.targets = vec![target(&color, None)];
            pass.depth = Some((view(&depth), false));
            run(&gpu, &mut renderer, pass);
        }
        let expected = quasar_frame::read_rgba(&gpu, &color).unwrap();

        // One command buffer for all, each with a render pass of its own.
        let mut encoder = gpu.encoder("apart");
        clear(&mut encoder);
        let mut apart = Vec::new();
        for pass in &passes {
            let encoded = renderer.encode_pass(&gpu, &mut encoder, pass).unwrap();
            apart.push(draws(&encoded.stats));
        }
        gpu.queue.submit([encoder.finish()]);
        let shown = quasar_frame::read_rgba(&gpu, &color).unwrap();
        assert!(shown == expected, "{round}");
        for (seen, what) in [
            ([255, 0, 0], "red"),
            ([0, 255, 0], "green"),
            ([255, 255, 0], "yellow"),
        ] {
            let seen = expected.chunks(4).any(|p| p[..3] == seen);
            assert!(seen, "{what} shows");
        }

        let mut encoder = gpu.encoder("together");
        clear(&mut encoder);
        let formats = PassFormats {
            colors: vec![TextureFormat::Rgba8Unorm],
            depth: Some(TextureFormat::Depth32Float),
            samples: 1,
        };
        let prepared: Vec<PreparedDraws> = passes
            .iter_mut()
            .map(|pass| {
                pass.targets.clear();
                pass.depth = None;
                (renderer.prepare_draws(&gpu, &mut encoder, pass, &formats)).unwrap()
            })
            .collect();
        let together: Vec<usize> = prepared.iter().map(|p| draws(&p.stats)).collect();
        assert_eq!(together, apart);
        assert_eq!(together, [3, 2, 3, 4]);
        {
            let targets = [target(&color, None)];
            let colors: Vec<_> = targets.iter().map(|t| Some(t.attachment())).collect();
            let mut render = encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &colors,
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &view(&depth),
                    depth_ops: Some(Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            for draws in prepared {
                draws.draw(&mut render);
            }
        }
        gpu.queue.submit([encoder.finish()]);
        let shared = quasar_frame::read_rgba(&gpu, &color).unwrap();
        assert!(shared == expected, "{round}");
        renderer.wait_and_retire(&gpu).unwrap();
    }
}

/// The chunk's solid blocks or its glass, seen by a camera at `right`.
fn seen_from(right: f64, layer: Layer, onto: &Texture) -> VoxelGeometryPass {
    let mut pass = VoxelGeometryPass::new(format!("{layer:?}"), camera());
    pass.camera.position.x += right;
    pass.shading = unlit();
    let solid = layer == Layer::Opaque;
    pass.targets = vec![target(onto, solid.then_some([0.0, 0.0, 0.0, 1.0]))];
    pass.layers[if solid { 0 } else { 2 }] = Some(VoxelProgram::wgsl(""));
    let step = DrawStep {
        chunk: key(),
        layer,
        variants: VariantSet::ALL,
    };
    pass.sequence = Some([step].into());
    pass
}

/// Both, one after the other, drawn by a renderer that has drawn nothing else.
fn seen_anew(gpu: &Gpu, right: f64) -> Vec<u8> {
    let onto = texture(gpu, TextureFormat::Rgba8Unorm);
    let mut renderer = renderer(gpu);
    for layer in [Layer::Opaque, Layer::Translucent] {
        run(gpu, &mut renderer, &seen_from(right, layer, &onto));
    }
    quasar_frame::read_rgba(gpu, &onto).unwrap()
}

#[test]
#[ignore = "requires Vulkan"]
fn passes_that_see_the_same_upload_it_once() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let [sun, eye] = [(); 2].map(|_| texture(&gpu, TextureFormat::Rgba8Unorm));
    let formats = PassFormats {
        colors: vec![TextureFormat::Rgba8Unorm],
        depth: None,
        samples: 1,
    };
    // Both cameras move, and stand still in the last frame. In every other one
    // the draws are prepared ahead of all render passes.
    for (frame, at) in [0.0, 0.5, 1.0, 1.5, 2.0, 2.0].into_iter().enumerate() {
        let mut encoder = gpu.encoder("frame");
        let passes = [Layer::Opaque, Layer::Translucent]
            .map(|layer| [seen_from(at - 3.0, layer, &sun), seen_from(at, layer, &eye)]);
        let mut uploaded = Vec::new();
        if frame % 2 == 0 {
            for pass in passes.iter().flatten() {
                let encoded = renderer.encode_pass(&gpu, &mut encoder, pass);
                uploaded.push(encoded.unwrap().stats.upload_bytes);
            }
        } else {
            let mut waiting = Vec::new();
            for pass in passes.iter().flatten() {
                let draws = renderer.prepare_draws(&gpu, &mut encoder, pass, &formats);
                waiting.push((pass, draws.unwrap()));
            }
            for (pass, draws) in waiting {
                uploaded.push(draws.stats.upload_bytes);
                draws.draw(&mut encoder.begin_render_pass(&RenderPassDescriptor {
                    color_attachments: &[Some(pass.targets[0].attachment())],
                    ..Default::default()
                }));
            }
        }
        gpu.queue.submit([encoder.finish()]);
        for (shown, at) in [(&sun, at - 3.0), (&eye, at)] {
            let shown = quasar_frame::read_rgba(&gpu, shown).unwrap();
            assert!(shown == seen_anew(&gpu, at), "{frame} {at}");
        }
        // The first frame shows that the passes take turns.
        if frame > 0 {
            assert_eq!(uploaded[2..], [0, 0], "{frame}");
            assert_eq!(uploaded[0] == 0, frame == 5, "{frame}");
        }
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn what_dropped_commands_would_have_uploaded_comes_again() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu);
    let onto = texture(&gpu, TextureFormat::Rgba8Unorm);
    let both = [Layer::Opaque, Layer::Translucent].map(|layer| seen_from(1.0, layer, &onto));
    // First everything, and then only another place of the camera.
    for before in [None, Some(0.0)] {
        if let Some(before) = before {
            run(
                &gpu,
                &mut renderer,
                &seen_from(before, Layer::Opaque, &onto),
            );
        }
        for pass in &both {
            drop(renderer.prepare_pass(&gpu, pass).unwrap());
        }
        for pass in &both {
            run(&gpu, &mut renderer, pass);
        }
        let shown = quasar_frame::read_rgba(&gpu, &onto).unwrap();
        assert!(shown == seen_anew(&gpu, 1.0), "{before:?}");
    }
    assert_eq!(run(&gpu, &mut renderer, &both[0]).upload_bytes, 0);
}

/// A render pass of the game may have several samples and a stencil.
#[test]
#[ignore = "requires Vulkan"]
fn prepared_draws_fit_other_formats() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let layers = [square(Layer::Opaque, 0)];
    let place = ChunkPlacement::new(IVec3::ZERO);
    renderer
        .upload_encoded(&gpu, key(), place, &layers)
        .unwrap();
    let resolved = texture(&gpu, TextureFormat::Rgba8Unorm);
    let many = |format| {
        gpu.device.create_texture(&TextureDescriptor {
            label: None,
            size: resolved.size(),
            mip_level_count: 1,
            sample_count: 4,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
    };
    let formats = PassFormats {
        colors: vec![TextureFormat::Rgba8Unorm],
        depth: Some(TextureFormat::Depth24PlusStencil8),
        samples: 4,
    };
    let color = view(&many(formats.colors[0]));
    let depth = view(&many(formats.depth.unwrap()));
    let mut pass = VoxelGeometryPass::new("many samples", camera());
    pass.layers[0] = Some(paint("1.0, 0.0, 0.0, 1.0"));
    let mut encoder = gpu.encoder("many samples");
    let draws = renderer.prepare_draws(&gpu, &mut encoder, &pass, &formats);
    let draws = draws.unwrap();
    draws.draw(&mut encoder.begin_render_pass(&RenderPassDescriptor {
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &color,
            depth_slice: None,
            resolve_target: Some(&view(&resolved)),
            ops: Operations {
                load: LoadOp::Clear(Color::BLACK),
                store: StoreOp::Discard,
            },
        })],
        depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
            view: &depth,
            depth_ops: Some(Operations {
                load: LoadOp::Clear(1.0),
                store: StoreOp::Discard,
            }),
            stencil_ops: Some(Operations {
                load: LoadOp::Clear(0),
                store: StoreOp::Discard,
            }),
        }),
        ..Default::default()
    }));
    gpu.queue.submit([encoder.finish()]);
    let rgba = quasar_frame::read_rgba(&gpu, &resolved).unwrap();
    assert_eq!(pixel(&rgba, 32, 32), RED);

    let nothing = PassFormats {
        colors: Vec::new(),
        depth: None,
        samples: 1,
    };
    let mut encoder = gpu.encoder("nothing");
    assert!((renderer.prepare_draws(&gpu, &mut encoder, &pass, &nothing)).is_err());
}

/// Pages that chunks left go, also while passes keep what they drew, and
/// their places are taken again.
#[test]
#[ignore = "requires Vulkan"]
fn empty_pages_are_released() {
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let mut renderer = flat_renderer_of(&gpu, CullMode::Auto, 1 << 16);
    let chunk = |x: i32| ChunkKey::new(GRID, IVec3::new(x, 0, 0));
    // Two layers of a chunk fill a page.
    const QUADS: usize = 2000;
    let upload = |renderer: &mut VoxelRenderer, x: i32, spot: f32| {
        let shown = [spot, 4.0, 4.0, 0.0].map(f32::to_bits);
        let mut words = shown.to_vec();
        words.extend([1e6f32.to_bits(); 4].repeat(QUADS - 1));
        let (min, max) = (Vec3::splat(-1.0), Vec3::splat(12.0));
        let layers = [Layer::Opaque, Layer::Translucent]
            .map(|layer| EncodedLayer::new(layer, words.clone(), QUADS as u32, min, max));
        let place = ChunkPlacement::new(IVec3::ZERO);
        renderer
            .upload_encoded(&gpu, chunk(x), place, &layers)
            .unwrap();
    };
    for x in 0..4 {
        upload(&mut renderer, x, x as f32 * 3.0);
    }
    let mut listed = VoxelGeometryPass::new("listed", camera());
    listed.shading = unlit();
    listed.targets = vec![target(&color, Some([0.0; 4]))];
    let red = VoxelProgram {
        any_order: true,
        ..paint("1.0, 0.0, 0.0, 1.0")
    };
    listed.layers = [Some(red), None, Some(paint("0.0, 0.0, 1.0, 1.0"))];
    let steps = [Layer::Opaque, Layer::Translucent].map(|layer| {
        (0..4).map(move |x| DrawStep {
            chunk: chunk(x),
            layer,
            variants: VariantSet::ALL,
        })
    });
    let mut kept = listed.clone();
    kept.label = "kept".into();
    kept.layers[2] = None;
    kept.sequence = Some(steps[0].clone().collect());
    listed.sequence = Some(steps.into_iter().flatten().collect());
    let mut sorted = listed.clone();
    sorted.label = "sorted".into();
    sorted.sequence = None;
    let look = |renderer: &mut VoxelRenderer| {
        [&listed, &kept, &sorted].map(|pass| {
            run(&gpu, renderer, pass);
            quasar_frame::read_rgba(&gpu, &color).unwrap()
        })
    };
    let page = 1u64 << 16;
    let bytes = |chunks: u64| chunks * 2 * QUADS as u64 * 16;
    let whole = look(&mut renderer);
    let memory = |used, waiting, pages| GeometryMemory {
        used,
        waiting,
        held: pages * page,
    };
    assert_eq!(renderer.geometry_memory(), memory(bytes(4), 0, 4));

    // They were drawn in a pass that the GPU isn't known to have finished.
    let last = renderer.prepare_pass(&gpu, &listed).unwrap();
    gpu.queue.submit([last.commands]);
    renderer.remove(chunk(1));
    renderer.remove(chunk(2));
    renderer.retire(last.submission - 1);
    assert_eq!(renderer.geometry_memory(), memory(bytes(4), bytes(2), 4));
    renderer.retire(last.submission);
    assert_eq!(
        renderer.geometry_memory(),
        memory(bytes(2), 0, 3),
        "one stays"
    );
    let left = look(&mut renderer);
    assert!(left.iter().zip(&whole).all(|(left, whole)| left != whole));

    // The empty one is filled first, then the released one comes back.
    upload(&mut renderer, 1, 3.0);
    assert_eq!(renderer.page_count(), 3);
    upload(&mut renderer, 2, 6.0);
    assert_eq!(renderer.geometry_memory(), memory(bytes(4), 0, 4));
    assert!(look(&mut renderer) == whole);
    for x in 0..4 {
        renderer.remove(chunk(x));
    }
    renderer.wait_and_retire(&gpu).unwrap();
    assert_eq!(renderer.geometry_memory(), memory(0, 0, 1));
    assert!(look(&mut renderer).iter().flatten().all(|byte| *byte == 0));
}

/// What is hidden behind the depth that is there already, or behind what was
/// seen from the same place another way, is no part of the picture.
#[test]
#[ignore = "requires Vulkan"]
fn hidden_clusters_leave_no_trace() {
    const SHIP: GridId = GridId(9);
    const WALL: GridId = GridId(10);
    let gpu = Gpu::headless().unwrap();
    let all = (0..8 * 4 * 8).map(|i| IVec3::new(i % 8, i / 8 % 4, i / 32));
    let ship = (0..4).map(|x| ChunkKey::new(SHIP, IVec3::new(x, 0, 0)));
    let all = all.map(|at| ChunkKey::new(GRID, at)).chain(ship);
    let wall = ChunkKey::new(WALL, IVec3::ZERO);
    let chunks: Vec<_> = [wall].into_iter().chain(all).collect();
    let mut renderer = renderer_with(&gpu, &chunks);
    if !renderer.uses_gpu_culling() {
        return;
    }
    let turn = GridTransform {
        position: DVec3::new(40.0, 40.0, 40.0),
        rotation: DQuat::from_rotation_y(0.7) * DQuat::from_rotation_x(0.3),
    };
    renderer.set_grid(SHIP, turn, 1.5);
    let before = GridTransform {
        position: DVec3::new(-10.0, -30.0, -42.0),
        ..GridTransform::default()
    };
    renderer.set_grid(WALL, before, 10.0);
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let shows = |fill: &str| {
        let mut program = paint(fill);
        program.cull = Some(Face::Back);
        program
    };
    // Where on the chunk it is, so that no two spots look alike.
    let picture = shows("fract(in.local * 0.37), 1.0");
    let depth = TextureDesc::new("depth", TextureFormat::Depth32Float, (SIZE, SIZE))
        .also(TextureUsages::RENDER_ATTACHMENT)
        .create(&gpu.device)
        .unwrap();
    let clear = |to: f32| {
        let mut encoder = gpu.encoder("clear");
        encoder.begin_render_pass(&RenderPassDescriptor {
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &view(&depth),
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(to),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        gpu.queue.submit([encoder.finish()]);
    };
    let (mut drawn, mut whole) = (0u64, 0u64);
    let mut hid_behind_near = 0;
    for reversed in [false, true] {
        let mut pyramid = DepthPyramid::new(&gpu, reversed).unwrap();
        let mut furthest = || {
            let mut encoder = gpu.encoder("pyramid");
            let made = pyramid.make(&gpu, &mut encoder, &view(&depth)).unwrap();
            gpu.queue.submit([encoder.finish()]);
            made
        };
        let mut picture = picture.clone();
        let up_to = |far: f32| {
            let projection = quasar_math::perspective(1.0, 1.0, 0.1, far).unwrap();
            let turned = [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, -1.0, 0.0],
                [0.0, 0.0, 1.0, 1.0],
            ];
            match reversed {
                true => Mat4::from_cols_array_2d(&turned) * projection,
                false => projection,
            }
        };
        let projection = up_to(500.0);
        if reversed {
            picture.depth_compare = CompareFunction::GreaterEqual;
        }
        let far = if reversed { 0.0 } else { 1.0 };
        // Every fragment counts, also those behind others.
        let count = VoxelProgram {
            blend: vec![Some(BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::One,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent::REPLACE,
            })],
            depth_write: false,
            depth_compare: CompareFunction::Always,
            ..shows("0.05, 0.05, 0.05, 1.0")
        };
        for i in 0..8 {
            let t = i as f32;
            let position = DVec3::new(-20.0 + 25.0 * f64::from(t), 30.0, -15.0);
            let look = |turn: f32| {
                let way = Vec3::new((0.6 - t * 0.2 + turn).sin(), 0.05, 1.0);
                VoxelCamera::looking(position, way, Vec3::Y, projection).unwrap()
            };
            let mut pass = VoxelGeometryPass::new("whole", look(0.0));
            pass.targets = vec![target(&color, Some([0.0, 0.0, 0.0, 1.0]))];
            pass.depth = Some((view(&depth), false));
            pass.layers[0] = Some(picture.clone());
            pass.order = Some(chunks.clone().into());
            clear(far);
            run(&gpu, &mut renderer, &pass);
            let expected = quasar_frame::read_rgba(&gpu, &color).unwrap();
            assert!(expected.chunks(4).any(|p| p[..3] != [0; 3]));

            // The near half, and then the rest behind it.
            let half = chunks.len() / 4;
            pass.label = "near".into();
            pass.order = Some(chunks[..half].into());
            clear(far);
            run(&gpu, &mut renderer, &pass);
            pass.label = "rest".into();
            pass.order = Some(chunks[half..].into());
            pass.targets[0].clear = None;
            pass.cull = Some(CullMode::Auto);
            pass.occluders = Some(Occluders {
                depth: furthest(),
                camera: pass.camera,
            });
            run(&gpu, &mut renderer, &pass);
            let shown = quasar_frame::read_rgba(&gpu, &color).unwrap();
            assert!(shown == expected, "{reversed} {i}: this frame's depth");

            // Near land whose camera sees less far. It is drawn over the rest
            // again, which is in the picture where there is no near land.
            let mut near = pass.clone();
            near.label = "nearer".into();
            near.order = Some(chunks[..half].into());
            near.camera.projection = up_to(60.0);
            (near.cull, near.occluders) = (None, None);
            let mut both = |occluders: Option<Occluders>| {
                let mut rest = pass.clone();
                rest.label = "further".into();
                rest.occluders = occluders;
                rest.targets[0].clear = Some([0.0, 0.0, 0.0, 1.0]);
                clear(far);
                run(&gpu, &mut renderer, &rest);
                let rest = quasar_frame::read_rgba(&gpu, &color).unwrap();
                clear(far);
                run(&gpu, &mut renderer, &near);
                (rest, quasar_frame::read_rgba(&gpu, &color).unwrap())
            };
            let (alone, expected) = both(None);
            let (left, shown) = both(Some(Occluders {
                depth: furthest(),
                camera: near.camera,
            }));
            assert!(shown == expected, "{reversed} {i}: a nearer far plane");
            hid_behind_near += usize::from(left != alone);

            // The camera turns around where it is, and nothing comes out from
            // behind anything. What it didn't see before may be there.
            for turn in [0.0, 0.1, 0.9] {
                let mut next = pass.clone();
                next.label = "turned".into();
                next.camera = look(turn);
                next.order = Some(chunks.clone().into());
                next.targets[0].clear = Some([0.0, 0.0, 0.0, 1.0]);
                next.depth = Some((view(&depth), false));
                next.occluders = None;
                clear(far);
                run(&gpu, &mut renderer, &next);
                let expected = quasar_frame::read_rgba(&gpu, &color).unwrap();

                let mut before = next.clone();
                before.camera = look(0.0);
                clear(far);
                run(&gpu, &mut renderer, &before);
                next.occluders = Some(Occluders {
                    depth: furthest(),
                    camera: before.camera,
                });
                clear(far);
                run(&gpu, &mut renderer, &next);
                let shown = quasar_frame::read_rgba(&gpu, &color).unwrap();
                // Turned, a pixel can look between two of the last picture.
                let pixels = shown.chunks(4).zip(expected.chunks(4));
                let others = pixels.filter(|(a, b)| a != b).count();
                let most = if turn == 0.0 { 0 } else { 8 };
                assert!(others <= most, "{reversed} {i} {turn}: {others}");

                next.depth = None;
                next.layers[0] = Some(count.clone());
                let hiding = next.occluders.clone();
                let mut fragments = |occluders: Option<Occluders>| {
                    next.occluders = occluders;
                    run(&gpu, &mut renderer, &next);
                    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
                    rgba.chunks(4).map(|p| u64::from(p[0])).sum::<u64>()
                };
                drawn += fragments(hiding);
                whole += fragments(None);
            }
        }
    }
    assert!(drawn * 10 < whole * 9, "{drawn} of {whole}");
    assert!(hid_behind_near > 4, "{hid_behind_near} of 16");
}

/// Where the game says which quads of a chunk face the camera, a pass draws only
/// those, and nobody sees a difference. A pass that doesn't ask draws all.
#[test]
#[ignore = "requires Vulkan"]
fn translucent_quads_that_face_away_are_left_out() {
    const CHUNKS: i32 = 24;
    const QUADS: u32 = 10;
    let gpu = Gpu::headless().unwrap();
    let color = texture(&gpu, TextureFormat::Rgba8Unorm);
    let mut renderer = flat_renderer(&gpu, CullMode::Auto);
    let mut some = 411u32;
    let mut random = move |below: u32| {
        some = some.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (some >> 16) % below
    };
    let chunk = |at: i32| ChunkKey::new(GRID, IVec3::new(at, 0, 0));
    // Which quads of each variant show the camera their backs.
    let mut away = vec![[[false; QUADS as usize]; 2]; CHUNKS as usize];
    let program = VoxelProgram {
        cull: Some(Face::Back),
        depth_write: false,
        blend: vec![Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING)],
        ..VoxelProgram::wgsl(
            "@fragment fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> \
             { return vec4(in.custom.rgb, 0.5); }",
        )
    };
    let mut pass = VoxelGeometryPass::new("", camera());
    pass.shading = unlit();
    pass.targets = vec![target(&color, Some([0.0; 4]))];
    pass.layers[2] = Some(program.clone());
    let steps = (0..CHUNKS).map(|at| DrawStep {
        chunk: chunk(at),
        layer: Layer::Translucent,
        variants: VariantSet::ALL,
    });
    let steps: Arc<[DrawStep]> = steps.collect();
    let order: Arc<[ChunkKey]> = (0..CHUNKS).map(chunk).collect();
    // How many triangles all of them have.
    let all = (CHUNKS as u32 * 2 * QUADS * 2) as usize;
    let mut left_out = 0;
    for round in 0..60 {
        for at in 0..CHUNKS {
            let is_new = round == 0 || random(8) == 0;
            if is_new {
                let layers = [0u8, 1].map(|variant| {
                    let mut words = Vec::new();
                    for away in &mut away[at as usize][usize::from(variant)] {
                        *away = random(2) == 0;
                        let place = [(); 2].map(|()| random(24) as f32 / 2.0 - 1.0);
                        words.extend([place[0], place[1], 4.0].map(f32::to_bits));
                        let [r, g, b] = [(); 3].map(|()| random(100) as u8);
                        let alpha = 2 - u8::from(*away);
                        words.push(u32::from_le_bytes([r, g, b, alpha]));
                    }
                    let (min, max) = (Vec3::splat(-4.0), Vec3::splat(16.0));
                    EncodedLayer::new(Layer::Translucent, words, QUADS, min, max)
                        .with_variant(variant)
                });
                let place = ChunkPlacement::new(IVec3::ZERO);
                renderer
                    .upload_encoded(&gpu, chunk(at), place, &layers)
                    .unwrap();
            }
            for variant in [0u8, 1] {
                if !is_new && random(3) > 0 {
                    continue;
                }
                // Those that face the camera come first.
                let away = &away[at as usize][usize::from(variant)];
                let mut order: Vec<u32> = (0..QUADS).collect();
                for i in 0..QUADS {
                    order.swap(i as usize, random(QUADS) as usize);
                }
                order.sort_by_key(|i| away[*i as usize]);
                let count = away.iter().filter(|away| !**away).count() as u32;
                assert!(
                    renderer
                        .set_translucent_variant_order(chunk(at), variant, &order)
                        .unwrap()
                );
                assert!(
                    renderer
                        .set_translucent_facing(chunk(at), variant, count)
                        .unwrap()
                );
            }
        }
        let mut shown = Vec::new();
        let listings = [
            (None, None),
            (Some(order.clone()), None),
            (None, Some(steps.clone())),
        ];
        for (i, (order, sequence)) in listings.into_iter().enumerate() {
            (pass.order, pass.sequence) = (order, sequence);
            for cull in [None, Some(CullMode::Auto), Some(CullMode::Cpu)] {
                pass.cull = cull;
                for (facing, label) in [
                    (false, "all".to_string()),
                    (true, "kept".to_string()),
                    (true, format!("new {round}")),
                ] {
                    pass.translucent_facing = facing;
                    pass.label = format!("{label} {i} {cull:?}");
                    let stats = run(&gpu, &mut renderer, &pass);
                    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
                    if facing {
                        assert!(stats.triangles < all, "{round} {}", pass.label);
                        left_out += all - stats.triangles;
                    } else {
                        assert_eq!(stats.triangles, all, "{round} {}", pass.label);
                    }
                    shown.push((i, rgba));
                }
            }
        }
        // Chunks far to near may come in another order than listed.
        for (i, rgba) in &shown {
            let first = shown.iter().find(|(first, _)| first.min(&1) == i.min(&1));
            assert!(rgba == &first.unwrap().1, "{round} {i}");
        }
        assert_ne!(pixel(&shown[0].1, 32, 32), [0; 4]);
    }
    assert!(left_out > 100 * all, "{left_out}");

    // A pass that shows both sides draws all.
    pass.translucent_facing = true;
    pass.layers[2].as_mut().unwrap().cull = None;
    assert_eq!(run(&gpu, &mut renderer, &pass).triangles, all);
    pass.layers[2] = Some(program);
    // Nothing of a chunk is seen, and then all of it again with a new order.
    pass.sequence = None;
    pass.cull = None;
    pass.order = Some([chunk(0)].into());
    let order: Vec<u32> = (0..QUADS).collect();
    for variant in [0, 1] {
        assert!(
            renderer
                .set_translucent_facing(chunk(0), variant, 0)
                .unwrap()
        );
    }
    assert_eq!(run(&gpu, &mut renderer, &pass).triangles, 0);
    for variant in [0, 1] {
        renderer
            .set_translucent_variant_order(chunk(0), variant, &order)
            .unwrap();
    }
    let whole = run(&gpu, &mut renderer, &pass).triangles;
    assert_eq!(whole, 4 * QUADS as usize);
    // What makes no sense.
    assert!(
        renderer
            .set_translucent_facing(chunk(0), 0, QUADS + 1)
            .is_err()
    );
    assert!(!renderer.set_translucent_facing(chunk(0), 7, 1).unwrap());
    assert!(!renderer.set_translucent_facing(chunk(-1), 0, 1).unwrap());
    let layer = square(Layer::Translucent, 0);
    let place = ChunkPlacement::new(IVec3::ZERO);
    renderer
        .upload_encoded(&gpu, chunk(0), place, &[layer])
        .unwrap();
    assert_eq!(run(&gpu, &mut renderer, &pass).triangles, 2);
}
