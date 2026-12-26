//! Light per cell for uploaded geometry (`--include-ignored` on a Vulkan
//! device).
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{DQuat, DVec3, IVec3, Vec3};
use quasar_render_3d::{Lighting, ShadingModel};
use quasar_render_voxel::*;
use quasar_voxel::{
    BlockCatalog, BlockDef, ChunkLayout, Cube16, Face, GridId, GridTransform, LightBrick, Snapshot,
};
use quasar_voxel_mesh::*;
use vulkanic_gal::*;

const SIZE: u32 = 128;
const GRID: GridId = GridId(3);

/// Steps, pillars and a hole on a floor, in one chunk.
fn solid(c: IVec3) -> bool {
    if c.cmplt(IVec3::ZERO).any() || c.cmpge(IVec3::splat(16)).any() {
        return false;
    }
    let floor = c.y < 3 && !(c.x == 9 && c.z == 4);
    let steps = c.x >= 11 && c.y < c.x - 7;
    let pillars = c.x % 5 == 2 && c.z % 6 == 3 && c.y < 8;
    // Two blocks that only touch along an edge.
    let corner = c.y == 3 && [(5, 5), (6, 6)].contains(&(c.x, c.z));
    floor || steps || pillars || corner
}

/// Red, green, blue and sky light that changes from cell to cell.
fn levels(c: IVec3) -> [u8; 4] {
    if solid(c) {
        return [0; 4];
    }
    let near = |x: i32, z: i32| (14 - (c - IVec3::new(x, 4, z)).abs().element_sum()).max(0) as u8;
    [
        near(4, 4),
        near(10, 9),
        near(7, 7) / 2,
        (c.y + c.z / 4).clamp(0, 9) as u8,
    ]
}

fn snapshot<R: quasar_voxel::Raw>(value: impl Fn(IVec3) -> R) -> Snapshot<R> {
    let mut data = Vec::new();
    for y in -1..=16 {
        for z in -1..=16 {
            data.extend((-1..=16).map(|x| value(IVec3::new(x, y, z))));
        }
    }
    let mut out = Snapshot::new();
    out.fill_with(18, 1, IVec3::ZERO, data);
    // Whatever the layout: cells are where they were put.
    assert!(out.at(2, 5, 3) == value(IVec3::new(2, 5, 3)));
    out
}

fn brick(levels: impl Fn(IVec3) -> [u8; 4]) -> LightBrick {
    LightBrick::from_fn(16, |c| LightBrick::pack(levels(c), 15, solid(c)))
}

fn catalog() -> BlockCatalog {
    let mut catalog = BlockCatalog::new();
    catalog.add(BlockDef::cube("white", 0));
    catalog
}

/// The chunk with `levels` baked in.
fn mesh(levels: impl Fn(IVec3) -> [u8; 4]) -> MeshBuffers {
    let catalog = catalog();
    let blocks = snapshot(|c| u16::from(solid(c)));
    let light: Vec<_> = (0..4).map(|i| snapshot(|c| levels(c)[i])).collect();
    let brightest = snapshot(|c| levels(c)[..3].iter().copied().max().unwrap());
    let mut out = MeshBuffers::new();
    CulledModelExtractor::default().extract(
        CulledInput {
            blocks: &blocks,
            orientation: None,
            block_light: Some(&brightest),
            sky_light: Some(&light[3]),
            colour_light: Some([&light[0], &light[1], &light[2]]),
            opaque: &opaque_table(&catalog),
        },
        &CatalogModels {
            catalog: &catalog,
            library: &ModelLibrary::new(),
        },
        &CatalogFaces(&catalog),
        &VertexShade {
            fine: true,
            ..VertexShade::default()
        },
        &CatalogLayers(&catalog),
        |_| true,
        &mut out,
    );
    out
}

fn key() -> ChunkKey {
    ChunkKey::new(GRID, IVec3::ZERO)
}

fn renderer(gpu: &Gpu, colored: bool, mesh: &MeshBuffers) -> VoxelRenderer {
    renderer_with(gpu, colored, mesh, VoxelRendererConfig::default())
}

fn renderer_with(
    gpu: &Gpu,
    colored: bool,
    mesh: &MeshBuffers,
    config: VoxelRendererConfig,
) -> VoxelRenderer {
    let white = [vec![255u8; 64]];
    let materials = VoxelMaterials::new(
        gpu,
        4,
        &white,
        &[MaterialDef::layer(0)],
        MaterialFilter::Nearest,
    )
    .unwrap();
    let mut renderer = if colored {
        VoxelRenderer::with_vertex_format(gpu, materials, config, colored_light_format())
    } else {
        VoxelRenderer::new(gpu, materials, config)
    }
    .unwrap();
    renderer.set_grid(GRID, GridTransform::default(), 1.0);
    renderer
        .upload(gpu, key(), ChunkPlacement::new(IVec3::ZERO), mesh)
        .unwrap();
    renderer
}

/// The uploads that wait, for before the passes.
fn uploads(gpu: &Gpu, renderer: &mut VoxelRenderer) -> CommandBuffer {
    let mut encoder = gpu.encoder("voxel uploads");
    renderer.encode_uploads(&mut encoder);
    encoder.finish()
}

/// A picture of the chunk placed at `place`, from the same side of it.
fn picture(
    gpu: &Gpu,
    renderer: &mut VoxelRenderer,
    place: GridTransform,
    program: Option<&str>,
) -> Vec<u8> {
    renderer.set_grid(GRID, place, 1.0);
    let eye = DVec3::new(2.0, 17.0, -9.0);
    let to = DVec3::new(8.5, 3.0, 8.0);
    let direction = (place.rotation * (to - eye)).as_vec3();
    let camera = VoxelCamera::looking(
        place.position + place.rotation * eye,
        direction,
        (place.rotation * DVec3::Y).as_vec3(),
        quasar_math::perspective(0.8, 1.0, 0.1, 100.0).unwrap(),
    )
    .unwrap();
    let options = VoxelPassOptions {
        programs: program.map(|p| VoxelPrograms {
            layers: [Some(p.to_string()), None, None],
            outputs: Vec::new(),
        }),
        ..VoxelPassOptions::default()
    };
    let shading = VoxelShading {
        ao_strength: 0.0,
        voxel_light: true,
        sky_brightness: 0.8,
        model: ShadingModel::Unlit,
        ..VoxelShading::default()
    };
    let lighting = Lighting {
        ambient: [1.0; 3],
        ..Lighting::default()
    };
    let target = OffscreenTarget::new(gpu, SIZE, SIZE).unwrap();
    let image = target
        .render(gpu, |gpu, target| {
            let prepared =
                renderer.prepare(gpu, target, &camera, lighting, None, &shading, &options)?;
            Ok(vec![prepared.commands])
        })
        .unwrap();
    renderer.wait_and_retire(gpu).unwrap();
    image.rgba
}

/// The mean and the largest difference of two pictures.
fn difference(a: &[u8], b: &[u8]) -> (f64, u8) {
    let each = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b));
    let sum: u64 = each.clone().map(u64::from).sum();
    (sum as f64 / a.len() as f64, each.max().unwrap())
}

/// Shows the light that programs get at the vertices.
const SHOW: &str = "
@fragment
fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(in.light, 0.0, 1.0);
}";

/// And on the spot.
const SHOW_SPOT: &str = "
@fragment
fn fs_program(in: VertexOutput) -> @location(0) vec4<f32> {
    let l = surface_light(in, in.normal);
    return vec4<f32>(max(l.r, max(l.g, l.b)), l.a, l.g, 1.0);
}";

#[test]
#[ignore = "requires Vulkan"]
fn light_per_cell_looks_like_baked_light() {
    let gpu = Gpu::headless().unwrap();
    let still = GridTransform::default();
    for colored in [false, true] {
        // Meshed in the dark, with the light on top.
        let mut baked = renderer(&gpu, colored, &mesh(levels));
        let mut cells = renderer(&gpu, colored, &mesh(|_| [0; 4]));
        let dark = picture(&gpu, &mut cells, still, None);
        cells.set_chunk_light(&gpu, key(), &brick(levels)).unwrap();
        assert!(cells.has_chunk_light(key()));
        let want = picture(&gpu, &mut baked, still, None);
        let got = picture(&gpu, &mut cells, still, None);
        let (light, _) = difference(&want, &dark);
        assert!(light > 10.0, "{light}");
        if colored {
            // Triangles spread light a little differently than cells do.
            let (mean, _) = difference(&want, &got);
            assert!(mean < 2.0, "{mean}");
        }
        // Programs: the packed format rounds baked light down to a level.
        let want = picture(&gpu, &mut baked, still, Some(SHOW));
        let got = picture(&gpu, &mut cells, still, Some(SHOW));
        let (mean, most) = difference(&want, &got);
        let limits = if colored { (0.3, 40) } else { (4.0, 48) };
        assert!(
            mean < limits.0 && most < limits.1,
            "{colored}: {mean}, {most}"
        );
        // Back to what was baked in.
        assert!(cells.clear_chunk_light(key()));
        assert_eq!(picture(&gpu, &mut cells, still, None), dark);
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn a_grid_keeps_its_light_however_it_is_placed() {
    let gpu = Gpu::headless().unwrap();
    let mut renderer = renderer(&gpu, false, &mesh(|_| [0; 4]));
    renderer
        .set_chunk_light(&gpu, key(), &brick(levels))
        .unwrap();
    for program in [None, Some(SHOW), Some(SHOW_SPOT)] {
        let still = picture(&gpu, &mut renderer, GridTransform::default(), program);
        for (at, turn) in [
            (DVec3::new(3e6, -20.5, 1e6), DQuat::IDENTITY),
            (
                DVec3::new(40.3, 9.0, -7.7),
                DQuat::from_rotation_z(0.7) * DQuat::from_rotation_y(2.1),
            ),
        ] {
            let moved = picture(&gpu, &mut renderer, GridTransform::new(at, turn), program);
            // Single pixels along edges may fall on the other side.
            let (mean, _) = difference(&still, &moved);
            assert!(mean < 0.5, "{mean}");
        }
    }
}

#[test]
#[ignore = "requires Vulkan"]
fn new_light_needs_no_new_geometry_and_merged_faces_show_every_cell() {
    let gpu = Gpu::headless().unwrap();
    // One face over the whole side of the chunk.
    let catalog = catalog();
    let blocks = snapshot(|c| u16::from(c.y == 0 && Cube16::chunk_of(c) == IVec3::ZERO));
    let mut merged = MeshBuffers::new();
    GreedyExtractor::new(GreedyOptions {
        ao: false,
        light: false,
    })
    .extract(
        &blocks,
        None,
        None,
        None,
        &opaque_table(&catalog),
        &CatalogGreedy::new(&catalog),
        &mut merged,
    );
    let top = |q: &&Quad| q.facing() == Some(Face::PosY);
    let quads = merged.layers.iter().flat_map(|(_, l)| &l.quads);
    assert_eq!(quads.filter(top).count(), 1);
    let mut renderer = renderer(&gpu, false, &merged);
    let bytes = renderer.geometry_bytes();
    let camera = VoxelCamera::looking(
        DVec3::new(8.0, 21.0, 8.0),
        -Vec3::Y,
        Vec3::Z,
        quasar_math::perspective(std::f32::consts::FRAC_PI_4, 1.0, 0.1, 100.0).unwrap(),
    )
    .unwrap();
    let look = |renderer: &mut VoxelRenderer| {
        let shading = VoxelShading {
            ao_strength: 0.0,
            voxel_light: true,
            min_light: 0.0,
            model: ShadingModel::Unlit,
            ..VoxelShading::default()
        };
        let lighting = Lighting {
            ambient: [1.0; 3],
            ..Lighting::default()
        };
        let target = OffscreenTarget::new(&gpu, SIZE, SIZE).unwrap();
        let options = VoxelPassOptions::default();
        let image = target.render(&gpu, |gpu, target| {
            let p = renderer.prepare(gpu, target, &camera, lighting, None, &shading, &options)?;
            Ok(vec![p.commands])
        });
        let rgba = image.unwrap().rgba;
        renderer.wait_and_retire(&gpu).unwrap();
        // The brightness in the middle and near the four corners.
        [(64, 64), (20, 20), (108, 20), (20, 108), (108, 108)]
            .map(|(x, y)| rgba[((y * SIZE + x) * 4) as usize])
    };
    let lamp = |at: IVec3| {
        LightBrick::from_fn(16, |c| {
            let far = (c - at).abs().element_sum();
            LightBrick::pack([(14 - far).max(0) as u8; 4], 15, c.y == 0)
        })
    };
    // A lamp in the middle of the face, then in a corner.
    let set = |r: &mut VoxelRenderer, light| r.set_chunk_light(&gpu, key(), &light).unwrap();
    set(&mut renderer, lamp(IVec3::new(8, 1, 8)));
    let middle = look(&mut renderer);
    assert!(middle[0] > 180, "{middle:?}");
    assert!(middle[1..].iter().all(|c| *c < 60), "{middle:?}");
    set(&mut renderer, lamp(IVec3::new(2, 1, 2)));
    let corner = look(&mut renderer);
    assert_eq!(corner[1..].iter().filter(|c| **c > 150).count(), 1);
    assert!(corner[0] < 40, "{corner:?}");
    assert_eq!(renderer.geometry_bytes(), bytes);
    // Many chunks' worth of light move to a larger buffer.
    for i in 1..100 {
        let far = ChunkKey::new(GRID, IVec3::X * i);
        let light = LightBrick::uniform(16, LightBrick::pack([i as u8; 4], 255, false));
        renderer.set_chunk_light(&gpu, far, &light).unwrap();
    }
    assert_eq!(look(&mut renderer), corner);
    // Geometry that comes again finds its light, and removing takes both.
    renderer
        .upload(&gpu, key(), ChunkPlacement::new(IVec3::ZERO), &merged)
        .unwrap();
    assert_eq!(look(&mut renderer), corner);
    renderer.remove(key());
    assert!(!renderer.has_chunk_light(key()));
    renderer.remove_grid(GRID);
    assert!(!renderer.has_chunk_light(ChunkKey::new(GRID, IVec3::X)));
}

/// What is seen straight down from high above `x`, `z` on a floor of light
/// levels: (block light, sky light) there.
fn seen_from_above(gpu: &Gpu, renderer: &mut VoxelRenderer, at: DVec3) -> [u8; 3] {
    let camera = above(at);
    let options = VoxelPassOptions {
        programs: Some(VoxelPrograms {
            layers: [Some(SHOW_SPOT.to_string()), None, None],
            outputs: Vec::new(),
        }),
        ..VoxelPassOptions::default()
    };
    let target = OffscreenTarget::new(gpu, 16, 16).unwrap();
    let image = target.render(gpu, |gpu, target| {
        let shading = VoxelShading::default();
        let lighting = Lighting::default();
        let p = renderer.prepare(gpu, target, &camera, lighting, None, &shading, &options)?;
        Ok(vec![uploads(gpu, renderer), p.commands])
    });
    let rgba = image.unwrap().rgba;
    renderer.wait_and_retire(gpu).unwrap();
    middle(&rgba)
}

fn middle(rgba: &[u8]) -> [u8; 3] {
    let i = (8 * 16 + 8) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn above(at: DVec3) -> VoxelCamera {
    let projection = quasar_math::perspective(0.1, 1.0, 0.1, 100.0).unwrap();
    VoxelCamera::looking(at + DVec3::Y * 4.0, -Vec3::Y, Vec3::Z, projection).unwrap()
}

#[test]
#[ignore = "requires Vulkan"]
fn grids_light_and_shade_each_other_where_they_are() {
    grids_light_each_other(false);
}

/// Geometry and light that wait for the game to encode them look the same.
#[test]
#[ignore = "requires Vulkan"]
fn staged_uploads_light_and_shade_the_same() {
    grids_light_each_other(true);
}

fn grids_light_each_other(staged: bool) {
    const SHIP: GridId = GridId(9);
    let gpu = Gpu::headless().unwrap();
    // A floor in full daylight, and a ship above it: a plate that lets no
    // light below it but a third of the sky, with a green lamp under it.
    let floor = |c: IVec3| c.y == 0 && Cube16::chunk_of(c) == IVec3::ZERO;
    let day = |c: IVec3| if floor(c) { [0; 4] } else { [0, 0, 0, 15] };
    let mut renderer = {
        let catalog = catalog();
        let blocks = snapshot(|c| u16::from(floor(c)));
        let sky = snapshot(|c| day(c)[3]);
        let mut out = MeshBuffers::new();
        CulledModelExtractor::default().extract(
            CulledInput {
                blocks: &blocks,
                orientation: None,
                block_light: None,
                sky_light: Some(&sky),
                colour_light: None,
                opaque: &opaque_table(&catalog),
            },
            &CatalogModels {
                catalog: &catalog,
                library: &ModelLibrary::new(),
            },
            &CatalogFaces(&catalog),
            &VertexShade::default(),
            &CatalogLayers(&catalog),
            |_| true,
            &mut out,
        );
        let config = VoxelRendererConfig {
            staged_uploads: staged,
            ..VoxelRendererConfig::default()
        };
        renderer_with(&gpu, false, &out, config)
    };
    let plate = |c: IVec3| c.y == 8 && (0..16).contains(&c.x) && (0..16).contains(&c.z);
    let ship_light = |c: IVec3| {
        let lamp = (12 - (c - IVec3::new(8, 7, 8)).abs().element_sum()).max(0) as u8;
        let below = c.y < 8 && c.x.clamp(0, 15) == c.x && c.z.clamp(0, 15) == c.z;
        let lamp = if c.y < 8 { lamp } else { 0 };
        LightBrick::pack([0, lamp, 0, if below { 5 } else { 15 }], 15, plate(c))
    };
    let ship = LightBrick::from_fn(16, ship_light);
    let key = ChunkKey::new(SHIP, IVec3::ZERO);
    let reach = LightReach {
        of: SHIP,
        on: None,
        chunks: (IVec3::ZERO, IVec3::ONE),
        sky: Some(Vec3::Y),
    };
    let place = |r: &mut VoxelRenderer, at: DVec3, turn: DQuat| {
        r.set_grid(SHIP, GridTransform::new(at, turn), 1.0);
    };
    let spot = DVec3::new(8.5, 1.0, 8.5);
    place(&mut renderer, DVec3::ZERO, DQuat::IDENTITY);
    renderer.set_chunk_light(&gpu, key, &ship).unwrap();
    let look = |r: &mut VoxelRenderer, at| seen_from_above(&gpu, r, at);
    assert_eq!(look(&mut renderer, spot), [0, 255, 0]);
    renderer.set_light_reaches(vec![reach]);
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 10);
    // The lamp is 6 cells up: 6 of 15 levels, and a third of the sky.
    let under = look(&mut renderer, spot);
    assert!(near(under, [102, 85, 102]), "{under:?}");
    // Two cameras that take turns, each with its own way to the ship.
    let edge = spot + DVec3::X * 3.0;
    let at_edge = look(&mut renderer, edge);
    assert!(!near(at_edge, under), "{at_edge:?}");
    let take_turns = |r: &mut VoxelRenderer| {
        for _ in 0..3 {
            assert!(near(look(r, spot), under));
            assert_eq!(look(r, edge), at_edge);
        }
    };
    take_turns(&mut renderer);
    // Draws that wait keep the ship where it was when they were prepared.
    let mut waiting = Vec::new();
    for at in [DVec3::ZERO, DVec3::X * 20.0] {
        place(&mut renderer, at, DQuat::IDENTITY);
        let camera = above(spot);
        let mut pass = VoxelGeometryPass::new("waits", camera);
        pass.layers[0] = Some(VoxelProgram::wgsl(SHOW_SPOT));
        let formats = PassFormats {
            colors: vec![TextureFormat::Rgba8Unorm],
            depth: None,
            samples: 1,
        };
        let mut encoder = gpu.encoder("uploads");
        let draws = renderer.prepare_draws(&gpu, &mut encoder, &pass, &formats);
        gpu.queue
            .submit([uploads(&gpu, &mut renderer), encoder.finish()]);
        waiting.push(draws.unwrap());
    }
    assert_eq!(look(&mut renderer, spot), [0, 255, 0]);
    let mut shown = waiting.into_iter().map(|draws| {
        let target = OffscreenTarget::new(&gpu, 16, 16).unwrap();
        let image = target.render(&gpu, |gpu, target| {
            let mut encoder = gpu.encoder("waited");
            draws.draw(&mut encoder.begin_render_pass(&RenderPassDescriptor {
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &target.color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations::default(),
                })],
                ..Default::default()
            }));
            Ok(vec![encoder.finish()])
        });
        middle(&image.unwrap().rgba)
    });
    assert_eq!(shown.next(), Some(under));
    assert_eq!(shown.next(), Some([0, 255, 0]));
    // It moves along without new light, a part of a cell at a time.
    place(&mut renderer, DVec3::new(-0.5, 0.0, 0.0), DQuat::IDENTITY);
    let moved = look(&mut renderer, spot);
    assert!(near(moved, [94, 85, 94]) && moved != under, "{moved:?}");
    place(&mut renderer, DVec3::new(20.0, 0.0, 0.0), DQuat::IDENTITY);
    assert_eq!(look(&mut renderer, spot), [0, 255, 0]);
    // Turned a quarter around its corner it is over the spot again.
    let turn = DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2);
    place(&mut renderer, DVec3::new(0.0, 0.0, 17.0), turn);
    assert!(near(look(&mut renderer, spot), under));
    // High up only its shade gets down.
    place(&mut renderer, DVec3::Y * 300.0, DQuat::IDENTITY);
    let high = look(&mut renderer, spot);
    assert!(near(high, [0, 85, 0]), "{high:?}");
    // Below the floor it shades nothing.
    place(&mut renderer, DVec3::Y * -40.0, DQuat::IDENTITY);
    assert_eq!(look(&mut renderer, spot), [0, 255, 0]);
    // Only on another grid, and only from the chunks named.
    place(&mut renderer, DVec3::ZERO, DQuat::IDENTITY);
    let only = |on| LightReach {
        on: Some(on),
        ..reach
    };
    renderer.set_light_reaches(vec![only(SHIP)]);
    assert_eq!(look(&mut renderer, spot), [0, 255, 0]);
    renderer.set_light_reaches(vec![only(GRID)]);
    assert!(near(look(&mut renderer, spot), under));
    // The same light in a chunk of 32 cells, in a box whose first chunk has
    // none.
    let large = LightBrick::from_fn(32, ship_light);
    renderer.set_chunk_light(&gpu, key, &large).unwrap();
    renderer.set_light_reaches(vec![LightReach {
        chunks: (IVec3::NEG_ONE, IVec3::ONE),
        ..reach
    }]);
    let seen = look(&mut renderer, spot);
    assert!(near(seen, under), "{seen:?} {under:?}");
    renderer.set_chunk_light(&gpu, key, &ship).unwrap();
    renderer.set_light_reaches(vec![only(GRID)]);
    // More light than the buffer holds, a part of it after draws that wait and
    // take room of their own. What was there before stays.
    let mut waiting = Vec::new();
    for i in 0..120 {
        let far = ChunkKey::new(SHIP, IVec3::new(100 + i, 0, 0));
        renderer
            .set_chunk_light(&gpu, far, &LightBrick::from_fn(16, |_| 0))
            .unwrap();
        if i % 7 == 0 {
            // Another camera each time, or they would share theirs.
            let at = spot + DVec3::X * f64::from(i) * 0.01;
            let mut pass = VoxelGeometryPass::new("waits", above(at));
            pass.layers[0] = Some(VoxelProgram::wgsl(SHOW_SPOT));
            let formats = PassFormats {
                colors: vec![TextureFormat::Rgba8Unorm],
                depth: None,
                samples: 1,
            };
            let before = uploads(&gpu, &mut renderer);
            let mut encoder = gpu.encoder("uploads");
            waiting.push(
                renderer
                    .prepare_draws(&gpu, &mut encoder, &pass, &formats)
                    .unwrap(),
            );
            gpu.queue.submit([before, encoder.finish()]);
        }
    }
    let seen = look(&mut renderer, spot);
    assert!(near(seen, under), "{seen:?} {under:?}");
    take_turns(&mut renderer);
    drop(waiting);
    // Where light from outside doesn't get in, lamps don't either.
    let shut = LightBrick::from_fn(16, |c| {
        let word = LightBrick::pack(day(c), 15, floor(c));
        LightBrick::with_open(word, 0, 15)
    });
    let floor_key = ChunkKey::new(GRID, IVec3::ZERO);
    renderer.set_chunk_light(&gpu, floor_key, &shut).unwrap();
    let inside = look(&mut renderer, spot);
    assert!(near(inside, [0, 85, 0]), "{inside:?}");
    renderer.set_light_reaches(Vec::new());
    assert_eq!(look(&mut renderer, spot), [0, 255, 0]);
}
