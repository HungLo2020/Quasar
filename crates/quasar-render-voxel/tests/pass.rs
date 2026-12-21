//! GPU tests for shader-pack geometry passes (`--include-ignored` on a
//! Vulkan device).
use quasar_frame::Gpu;
use quasar_math::{DVec3, IVec3, Vec3};
use quasar_render_3d::ShadingModel;
use quasar_render_voxel::*;
use quasar_voxel::{
    AIR, BlockCatalog, BlockDef, GridId, GridTransform, Layer, Schema, Snapshot, StorageKind,
    Volume,
};
use quasar_voxel_mesh::*;
use vulkanic_gal::*;

const SIZE: u32 = 64;
const GRID: GridId = GridId(1);

fn pixel(rgba: &[u8], x: u32, y: u32) -> [u8; 4] {
    let i = ((y * SIZE + x) * 4) as usize;
    rgba[i..i + 4].try_into().unwrap()
}

/// A red 4³ cube at (4..8)³ and a glass block at (10, 6, 6).
fn renderer(gpu: &Gpu) -> VoxelRenderer {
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
    renderer
        .upload(gpu, key(), ChunkPlacement::new(IVec3::ZERO), &mesh)
        .unwrap();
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

    // The pack's own uniform block in group 1.
    let uniform = gpu.device.create_buffer(&BufferDescriptor {
        label: Some("pack uniforms"),
        size: 16,
        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let values: [f32; 4] = [0.0, 1.0, 0.0, 0.5];
    gpu.queue
        .write_buffer(&uniform, 0, &values.map(f32::to_ne_bytes).concat());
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
    let group = gpu.device.create_bind_group(&BindGroupDescriptor {
        label: Some("pack group"),
        layout: &layout,
        entries: &[BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        }],
    });

    // Shift every vertex a quarter of the screen right; write the shaded
    // colour and the pack's uniform to two targets.
    let program = r#"
@group(1) @binding(0) var<uniform> pack: vec4<f32>;
fn vs_program(v: VertexOutput) -> VertexOutput {
    var out = v;
    out.clip.x = out.clip.x + 0.5 * out.clip.w;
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
    pass.bind_group = Some((layout.clone(), group.clone()));
    let stats = run(&gpu, &mut renderer, &pass);
    assert!(stats.direct_draws > 0);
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
    plain.bind_group = None;
    assert!(renderer.prepare_pass(&gpu, &plain).is_err());
    // A broken program is an error, not a panic.
    let mut broken = pass.clone();
    broken.layers[0] = Some(VoxelProgram::wgsl("fn vs_program( {"));
    assert!(renderer.prepare_pass(&gpu, &broken).is_err());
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
    assert!(stats.direct_draws > 0);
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
fn the_game_orders_chunks_and_translucent_quads() {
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
    pass.order = Some(Vec::new());
    assert_eq!(run(&gpu, &mut renderer, &pass).direct_draws, 0);
    pass.order = Some(vec![key()]);
    let ordered = run(&gpu, &mut renderer, &pass);
    assert!(ordered.direct_draws >= 2, "solid and translucent layers");
    let rgba = quasar_frame::read_rgba(&gpu, &color).unwrap();
    assert_eq!(pixel(&rgba, 32, 32), [255, 0, 0, 255]);

    // The glass block has 6 translucent faces.
    let order: Vec<u32> = (0..6).rev().collect();
    assert!(renderer.set_translucent_order(&gpu, key(), &order).unwrap());
    assert!(
        renderer
            .set_translucent_order(&gpu, key(), &[0, 1])
            .is_err()
    );
    let missing = ChunkKey::new(GRID, IVec3::new(5, 0, 0));
    assert!(
        !renderer
            .set_translucent_order(&gpu, missing, &order)
            .unwrap()
    );
    // Culled passes still draw it; a fixed order is not re-sorted.
    pass.order = None;
    let culled = run(&gpu, &mut renderer, &pass);
    assert_eq!(culled.resorted_chunks, 0);
    assert_eq!(culled.direct_draws, ordered.direct_draws);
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
    pass.order = Some(vec![key()]);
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
        (Some(vec![key()]), true, Some(Face::Back)),
        (Some(vec![key()]), true, None),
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
