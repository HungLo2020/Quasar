//! Two cameras in one frame, each with its own size of picture: blocks,
//! models, props and records look as if each camera were alone.
use quasar_frame::{DepthPyramid, Gpu, RenderTarget, TextureDesc};
use quasar_math::{DQuat, DVec3, IVec3, Mat4, Vec3};
use quasar_render_3d::*;
use quasar_render_voxel::*;
use quasar_voxel::{
    AIR, BlockCatalog, BlockDef, Cube16, GridId, GridTransform, Layer, Schema, Snapshot,
    StorageKind, Volume,
};
use quasar_voxel_mesh::*;
use vulkanic_gal::*;

const LAND: GridId = GridId(1);
const SHIP: GridId = GridId(2);
const COLOR: TextureFormat = TextureFormat::Rgba8Unorm;

/// A wall in front of pillars with glass between them.
fn chunk() -> MeshBuffers {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, AIR);
    let mut catalog = BlockCatalog::new();
    catalog.add(BlockDef::cube("red", 0));
    catalog.add(BlockDef::cube("glass", 1).with_layer(Layer::Translucent));
    let mut volume = Volume::<Cube16>::new(schema);
    for i in 0..16 * 16 {
        let (x, y) = (i % 16, i / 16);
        if y < 2 || (x / 4) % 2 == 0 && y < 9 {
            volume.set(block, IVec3::new(x, y, 4), 1);
        }
        if x % 5 == 2 && y < 13 {
            volume.set(block, IVec3::new(x, y, 11), 1 + (x / 5 % 2) as u16);
        }
    }
    let mut snap = Snapshot::new();
    volume.snapshot(block, IVec3::ZERO, 1, &mut snap);
    let mut mesh = MeshBuffers::new();
    let options = GreedyOptions {
        ao: false,
        light: false,
    };
    let looks = (opaque_table(&catalog), CatalogGreedy::new(&catalog));
    GreedyExtractor::new(options).extract(&snap, None, None, None, &looks.0, &looks.1, &mut mesh);
    mesh
}

/// Everything there is to draw, and what draws it.
struct World {
    voxels: VoxelRenderer,
    chunk: MeshBuffers,
    models: RenderState3D,
    ball: Mesh,
    paint: Material,
    props: PropRenderer,
    records: RecordRenderer,
    program: RecordProgramId,
    batch: RecordBatch,
}

impl World {
    fn new(gpu: &Gpu, cull: CullMode) -> Self {
        let mut glass = MaterialDef::layer(1);
        glass.tint = [0.3, 0.6, 1.0, 0.5];
        let pictures = [[255, 90, 40, 255].repeat(16), [255; 4].repeat(16)];
        let materials = [MaterialDef::layer(0), glass];
        let config = VoxelRendererConfig {
            cull,
            face_groups: true,
            ..VoxelRendererConfig::default()
        };
        let materials =
            VoxelMaterials::new(gpu, 4, &pictures, &materials, MaterialFilter::Nearest).unwrap();
        let mut voxels = VoxelRenderer::new(gpu, materials, config).unwrap();
        voxels.set_grid(LAND, GridTransform::default(), 1.0);
        let mut set = PropSet::new();
        let cube = set.add_mesh(MeshData::cuboid([0.6, 0.6, 0.6]));
        let kind = set.add_kind(&[(cube, 500.0)]);
        let prop_cull = match cull {
            CullMode::Cpu => PropCull::Cpu,
            _ => PropCull::Auto,
        };
        let mut props = PropRenderer::new(gpu, &set, prop_cull).unwrap();
        let placed: Vec<_> = (0..200)
            .map(|i| PropInstance {
                transform: Mat4::from_translation(Vec3::new(
                    (i % 20) as f32 * 3.0,
                    10.0,
                    (i / 20) as f32 * 6.0,
                )),
                color: [0.2, 0.9, 0.3, 1.0],
                kind,
                cell: None,
            })
            .collect();
        props.set_instances(gpu, &placed).unwrap();
        let mut records = RecordRenderer::new(gpu);
        let source = "
            @group(0) @binding(0) var<storage, read> beams: array<vec4<f32>>;
            @group(1) @binding(0) var<uniform> camera: mat4x4<f32>;
            @vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
                let corner = vec2(f32((i % 3u) & 1u), f32((i % 3u) >> 1u)) * 2.0;
                return camera * vec4(beams[i / 3u].xyz + vec3(corner, 0.0), 1.0);
            }
            @fragment fn fs_main() -> @location(0) vec4<f32> { return vec4(1.0, 1.0, 0.0, 1.0); }";
        let program = RecordProgram::wgsl(source, RecordVertices::Run(3));
        let program = records.add_program(gpu, program).unwrap();
        let mut batch = records.batch(gpu, 16).unwrap();
        let beams: Vec<u8> = (0..30)
            .flat_map(|i| [(i % 6) as f32 * 10.0, 12.0, (i / 6) as f32 * 11.0, 0.0])
            .flat_map(f32::to_ne_bytes)
            .collect();
        batch.write(gpu, &beams).unwrap();
        let (_, white) = quasar_frame::rgba8_texture(gpu, "white", 1, 1, &[255; 4]).unwrap();
        let mut world = Self {
            voxels,
            chunk: chunk(),
            models: RenderState3D::new(gpu).unwrap(),
            ball: MeshData::sphere(2.0, 12, 16).upload(gpu).unwrap(),
            paint: Material {
                tint: [0.9, 0.2, 0.9, 1.0],
                ..Material::textured(&white)
            },
            props,
            records,
            program,
            batch,
        };
        for at in 0..16 {
            world.add(gpu, LAND, IVec3::new(at % 4, 0, at / 4));
        }
        world.ship_at(0.0);
        world.add(gpu, SHIP, IVec3::ZERO);
        world
    }

    fn add(&mut self, gpu: &Gpu, grid: GridId, at: IVec3) {
        let place = ChunkPlacement::new(at * 16);
        let key = ChunkKey::new(grid, at);
        self.voxels.upload(gpu, key, place, &self.chunk).unwrap();
    }

    fn ship_at(&mut self, t: f64) {
        let place = GridTransform {
            position: DVec3::new(20.0 + t, 14.0, 20.0),
            rotation: DQuat::from_rotation_y(0.3 * t),
        };
        self.voxels.set_grid(SHIP, place, 1.0);
    }

    /// What happens in the world before a frame.
    fn go_on(&mut self, gpu: &Gpu, frame: usize) {
        match frame {
            1..4 => self.ship_at(frame as f64),
            4 => self.add(gpu, LAND, IVec3::new(1, 1, 1)),
            5 => assert!(self.voxels.remove(ChunkKey::new(LAND, IVec3::new(2, 0, 1)))),
            _ => {}
        }
    }
}

/// A camera's picture, and what it keeps from one frame to the next.
struct Screen {
    name: &'static str,
    size: (u32, u32),
    color: Texture,
    depth: Texture,
    hides: DepthPyramid,
    /// Whether it sorts glass for itself.
    sorts: bool,
    /// The camera of the last frame, whose depth is still there.
    before: Option<VoxelCamera>,
}

impl Screen {
    fn new(gpu: &Gpu, name: &'static str, size: (u32, u32)) -> Self {
        let color = TextureDesc::new(name, COLOR, size)
            .also(TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC);
        let depth = TextureDesc::new(name, TextureFormat::Depth32Float, size)
            .also(TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING);
        Self {
            name,
            size,
            color: color.create(&gpu.device).unwrap(),
            depth: depth.create(&gpu.device).unwrap(),
            hides: DepthPyramid::new(gpu, false).unwrap(),
            sorts: true,
            before: None,
        }
    }

    fn target(&self) -> RenderTarget {
        RenderTarget {
            color: self.color.create_view(&Default::default()),
            depth: Some(self.depth.create_view(&Default::default())),
            format: COLOR,
            width: self.size.0,
            height: self.size.1,
        }
    }

    fn camera(&self, from: DVec3, to: DVec3) -> VoxelCamera {
        let shape = self.size.0 as f32 / self.size.1 as f32;
        let lens = quasar_math::perspective(1.0, shape, 0.1, 300.0).unwrap();
        VoxelCamera::looking(from, (to - from).as_vec3(), Vec3::Y, lens).unwrap()
    }

    fn picture(&self, gpu: &Gpu) -> Vec<u8> {
        quasar_frame::read_rgba(gpu, &self.color).unwrap()
    }
}

fn unlit() -> VoxelShading {
    VoxelShading {
        model: ShadingModel::Unlit,
        ao_strength: 0.0,
        ..VoxelShading::default()
    }
}

/// How the blocks are drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Blocks {
    /// By the renderer's own colour pass.
    Ready,
    /// By passes with the game's programs, which leave out what was hidden in
    /// this camera's last frame.
    Passes,
}

/// One camera's whole picture. Returns the bytes that its blocks uploaded.
fn draw(
    gpu: &Gpu,
    world: &mut World,
    screen: &mut Screen,
    camera: VoxelCamera,
    blocks: Blocks,
    commands: &mut Vec<CommandBuffer>,
) -> usize {
    let target = screen.target();
    let mut uploaded = 0;
    match blocks {
        Blocks::Ready => {
            let light = Lighting {
                ambient: [1.0; 3],
                ..Lighting::default()
            };
            let options = VoxelPassOptions {
                sort_translucent: screen.sorts,
                ..VoxelPassOptions::default()
            };
            let drawn =
                world
                    .voxels
                    .prepare(gpu, &target, &camera, light, None, &unlit(), &options);
            let drawn = drawn.unwrap();
            uploaded += drawn.stats.upload_bytes;
            commands.push(drawn.commands);
        }
        Blocks::Passes => {
            let mut encoder = gpu.encoder("blocks");
            let depth = target.depth.clone().unwrap();
            let occluders = screen.before.map(|camera| Occluders {
                depth: screen.hides.make(gpu, &mut encoder, &depth).unwrap(),
                camera,
            });
            for (layer, name) in [(0, "solid"), (2, "glass")] {
                let mut pass = VoxelGeometryPass::new(format!("{} {name}", screen.name), camera);
                pass.shading = unlit();
                pass.targets = vec![PassTarget {
                    view: target.color.clone(),
                    format: COLOR,
                    clear: (layer == 0).then_some([0.0, 0.0, 0.1, 1.0]),
                }];
                pass.depth = Some((depth.clone(), layer == 0));
                pass.layers[layer] = Some(VoxelProgram::wgsl(""));
                pass.cull = Some(CullMode::Auto);
                pass.occluders = occluders.clone();
                pass.sort_translucent = screen.sorts;
                let drawn = world.voxels.encode_pass(gpu, &mut encoder, &pass).unwrap();
                uploaded += drawn.stats.upload_bytes;
            }
            commands.push(encoder.finish());
        }
    }
    screen.before = Some(camera);

    let eye = camera.position.as_vec3();
    let view_projection = camera.relative_view_projection() * Mat4::from_translation(-eye);
    let over = PassOptions {
        clear_color: None,
        clear_depth: false,
    };
    let lens = Camera3D {
        view_projection,
        light_direction: [0.3, 1.0, 0.2],
    };
    let ball = Draw3D {
        mesh: &world.ball,
        model: Mat4::from_translation(Vec3::new(30.0, 8.0, 10.0)),
        material: world.paint.clone(),
    };
    let drawn = world.models.prepare(gpu, &target, lens, &[ball], over);
    commands.push(drawn.unwrap().commands);
    let view = PropView {
        view_projection,
        eye: eye.to_array(),
        visible_cells: None,
        lod_scale: 1.0,
    };
    let over = PropPassOptions {
        clear_color: None,
        clear_depth: false,
    };
    let drawn = world
        .props
        .prepare(gpu, &target, &view, &PropShading::default(), &over);
    commands.push(drawn.unwrap().commands);

    let mut encoder = gpu.encoder("records");
    let pass = RecordPass {
        label: "beams".into(),
        targets: vec![PassTarget {
            view: target.color.clone(),
            format: COLOR,
            clear: None,
        }],
        depth: Some(PassDepth {
            view: target.depth.clone().unwrap(),
            format: TextureFormat::Depth32Float,
            clear: None,
            clear_stencil: None,
        }),
    };
    let camera: Vec<u8> = view_projection
        .to_cols_array()
        .into_iter()
        .flat_map(f32::to_ne_bytes)
        .collect();
    let bindings = ProgramBindings::new().block(1, 0, &camera);
    let beams = RecordDraw {
        bindings: Some(&bindings),
        ..RecordDraw::new(world.program, &world.batch)
    };
    let records = &mut world.records;
    records.encode(gpu, &mut encoder, &pass, &[beams]).unwrap();
    commands.push(encoder.finish());
    uploaded
}

#[test]
#[ignore = "requires Vulkan"]
fn two_cameras_of_one_frame_draw_as_if_each_were_alone() {
    let gpu = Gpu::headless().unwrap();
    let screens = || {
        [
            Screen::new(&gpu, "window", (160, 96)),
            Screen::new(&gpu, "monitor", (48, 72)),
        ]
    };
    // Both move, and stand still from frame 6 on.
    let look = |screen: &Screen, frame: usize| {
        let t = frame.min(6) as f64;
        let (from, to) = match screen.name {
            "window" => (
                DVec3::new(10.0 + 3.0 * t, 9.0, -14.0),
                DVec3::new(30.0, 6.0, 30.0),
            ),
            _ => (
                DVec3::new(70.0, 24.0 - t, 64.0),
                DVec3::new(20.0, 8.0, 20.0),
            ),
        };
        screen.camera(from, to)
    };
    let ways = [
        (Blocks::Ready, CullMode::Auto, true),
        (Blocks::Ready, CullMode::Cpu, false),
        (Blocks::Passes, CullMode::Auto, true),
        (Blocks::Passes, CullMode::Auto, false),
    ];
    for way in ways {
        let (blocks, cull, sorts) = way;
        let mut both = World::new(&gpu, cull);
        let mut shown = screens();
        shown[1].sorts = sorts;
        let mut alone = screens().map(|screen| (World::new(&gpu, cull), screen));
        for frame in 0..9 {
            both.go_on(&gpu, frame);
            let mut commands = Vec::new();
            let uploaded = shown.each_mut().map(|screen| {
                let camera = look(screen, frame);
                draw(&gpu, &mut both, screen, camera, blocks, &mut commands)
            });
            gpu.queue.submit(commands);
            for (i, (world, screen)) in alone.iter_mut().enumerate() {
                world.go_on(&gpu, frame);
                let mut commands = Vec::new();
                let camera = look(screen, frame);
                let least = draw(&gpu, world, screen, camera, blocks, &mut commands);
                gpu.queue.submit(commands);
                let (seen, expected) = (shown[i].picture(&gpu), screen.picture(&gpu));
                let name = screen.name;
                let mut colors: Vec<_> = seen.chunks(4).collect();
                colors.sort_unstable();
                colors.dedup();
                assert!(colors.len() > 5, "{way:?} {frame}: {name} sees something");
                // Its glass may be in the order of the other camera.
                if shown[i].sorts {
                    assert!(seen == expected, "{way:?} {frame} {name}");
                }
                // While nothing changes, the second camera costs the first one
                // nothing, unless both sort the same glass.
                if frame == 8 && !sorts {
                    assert_eq!(uploaded[i], least, "{way:?} {name}");
                }
            }
        }
    }
}
