//! See-through chunks drawn a few at a time, for a game that sorts them
//! together with things of its own.
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::{DVec3, IVec3, Vec2, Vec3};
use quasar_render_3d::{Lighting, ShadingModel};
use quasar_render_voxel::*;
use quasar_voxel::{GridId, GridTransform, Layer};
use quasar_voxel_mesh::{MeshBuffers, MeshSink, Quad};

const GRID: GridId = GridId(1);

/// A square facing -Z that fills its chunk's front, of one material.
fn pane(material: u32, layer: Layer) -> MeshBuffers {
    let mut mesh = MeshBuffers::default();
    let quad = Quad {
        positions: [
            Vec3::new(16.0, 0.0, 0.0),
            Vec3::ZERO,
            Vec3::new(0.0, 16.0, 0.0),
            Vec3::new(16.0, 16.0, 0.0),
        ],
        normal: Vec3::NEG_Z,
        face: None,
        uv: [Vec2::ZERO; 4],
        material,
        ao: [3; 4],
        light: [0xff; 4],
        tint: u32::MAX,
        colors: None,
        user: 0,
        flipped: false,
        size: [1, 1],
        fine: None,
    };
    mesh.quad(layer, &quad);
    mesh
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn chunks_drawn_one_by_one_look_like_all_at_once() {
    let gpu = Gpu::headless().unwrap();
    let layers = [[255, 40, 40, 255], [40, 255, 40, 255], [40, 40, 255, 255]];
    let half = |layer| MaterialDef::layer(layer).with_tint([1.0, 1.0, 1.0, 0.5]);
    let materials = VoxelMaterials::new(
        &gpu,
        1,
        &layers.map(|c: [u8; 4]| c.to_vec()),
        &[MaterialDef::layer(0), half(1), half(2)],
        MaterialFilter::Nearest,
    )
    .unwrap();
    let mut voxels = VoxelRenderer::new(&gpu, materials, VoxelRendererConfig::default()).unwrap();
    voxels.set_grid(GRID, GridTransform::default(), 1.0);
    let at = |z| ChunkKey::new(GRID, IVec3::new(0, 0, z));
    let panes = [
        (2, 0, Layer::Opaque),
        (1, 1, Layer::Translucent),
        (0, 2, Layer::Translucent),
    ];
    for (z, material, layer) in panes {
        let place = ChunkPlacement::new(IVec3::new(0, 0, z * 16));
        voxels
            .upload(&gpu, at(z), place, &pane(material, layer))
            .unwrap();
    }
    let listed: Vec<_> = voxels.translucent_chunks().collect();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].0, at(0));
    assert_eq!(listed[1].1[0].z, 16.0);

    let projection = quasar_math::perspective(1.0, 1.0, 0.1, 500.0).unwrap();
    let eye = DVec3::new(8.0, 8.0, -12.0);
    let camera = VoxelCamera::looking(eye, Vec3::Z, Vec3::Y, projection).unwrap();
    let mut draw = |passes: &[VoxelPassOptions]| {
        let target = OffscreenTarget::new(&gpu, 16, 16).unwrap();
        let image = target
            .render(&gpu, |gpu, target| {
                passes
                    .iter()
                    .map(|options| {
                        let shading = VoxelShading {
                            model: ShadingModel::Unlit,
                            ..VoxelShading::default()
                        };
                        let light = Lighting::default();
                        let prepared =
                            voxels.prepare(gpu, target, &camera, light, None, &shading, options)?;
                        Ok(prepared.commands)
                    })
                    .collect()
            })
            .unwrap();
        image.rgba[(8 * 16 + 8) * 4..][..4].to_vec()
    };
    let whole = draw(&[VoxelPassOptions::default()]);
    let solid = VoxelPassOptions {
        translucent: false,
        ..VoxelPassOptions::default()
    };
    let only = |keys: &[ChunkKey]| VoxelPassOptions {
        opaque: false,
        cutout: false,
        translucent_order: Some(keys.to_vec()),
        ..VoxelPassOptions::load()
    };
    let steps = [solid.clone(), only(&[at(1)]), only(&[at(0)])];
    assert_eq!(draw(&steps), whole);
    assert_eq!(draw(&[solid.clone(), only(&[at(1), at(0)])]), whole);
    // In another order it is another picture, so the order is kept.
    assert_ne!(draw(&[solid, only(&[at(0), at(1)])]), whole);
}

const PANES: ChunkKey = ChunkKey {
    grid: GRID,
    chunk: IVec3::ZERO,
    level: 0,
};

/// Two panes in one chunk that are seen from both sides, red at z 4 and green
/// at z 8.
fn two_panes(gpu: &Gpu) -> VoxelRenderer {
    let half = |layer| MaterialDef::layer(layer).with_tint([1.0, 1.0, 1.0, 0.5]);
    let materials = VoxelMaterials::new(
        gpu,
        1,
        &[vec![255, 0, 0, 255], vec![0, 255, 0, 255]],
        &[half(0), half(1)],
        MaterialFilter::Nearest,
    )
    .unwrap();
    let mut voxels = VoxelRenderer::new(gpu, materials, VoxelRendererConfig::default()).unwrap();
    voxels.set_grid(GRID, GridTransform::default(), 1.0);
    let mut mesh = MeshBuffers::default();
    for (material, z) in [(0, 4.0), (1, 8.0)] {
        let mut quad = pane(material, Layer::Translucent).layers[0].1.quads[0];
        quad.positions.iter_mut().for_each(|p| p.z = z);
        mesh.quad(Layer::Translucent, &quad);
        quad.positions.reverse();
        quad.normal = -quad.normal;
        mesh.quad(Layer::Translucent, &quad);
    }
    let place = ChunkPlacement::new(IVec3::ZERO);
    voxels.upload(gpu, PANES, place, &mesh).unwrap();
    voxels
}

/// Prepares what is seen from the front or the back.
fn view(
    gpu: &Gpu,
    voxels: &mut VoxelRenderer,
    target: &quasar_frame::RenderTarget,
    front: bool,
) -> vulkanic_gal::CommandBuffer {
    let projection = quasar_math::perspective(1.0, 1.0, 0.1, 500.0).unwrap();
    let (z, way) = if front {
        (-12.0, Vec3::Z)
    } else {
        (24.0, Vec3::NEG_Z)
    };
    let eye = DVec3::new(8.0, 8.0, z);
    let camera = VoxelCamera::looking(eye, way, Vec3::Y, projection).unwrap();
    let shading = VoxelShading {
        model: ShadingModel::Unlit,
        ..VoxelShading::default()
    };
    let options = VoxelPassOptions::default();
    let light = Lighting::default();
    let prepared = voxels.prepare(gpu, target, &camera, light, None, &shading, &options);
    prepared.unwrap().commands
}

/// Red and green in the middle of a picture.
fn middle(rgba: &[u8]) -> [u8; 2] {
    let at = (8 * 16 + 8) * 4;
    [rgba[at], rgba[at + 1]]
}

fn seen(gpu: &Gpu, voxels: &mut VoxelRenderer, front: bool) -> [u8; 2] {
    let target = OffscreenTarget::new(gpu, 16, 16).unwrap();
    let image = target.render(gpu, |gpu, target| {
        Ok(vec![view(gpu, voxels, target, front)])
    });
    middle(&image.unwrap().rgba)
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn views_prepared_together_each_keep_their_order() {
    let gpu = Gpu::headless().unwrap();
    let mut voxels = two_panes(&gpu);
    let (front, back) = (
        seen(&gpu, &mut voxels, true),
        seen(&gpu, &mut voxels, false),
    );
    assert!(
        front[0] > front[1] && back[1] > back[0],
        "{front:?} {back:?}"
    );
    // The view from the back is prepared before the first one is submitted.
    let target = OffscreenTarget::new(&gpu, 16, 16).unwrap();
    let mut behind = None;
    let image = target.render(&gpu, |gpu, target| {
        let first = view(gpu, &mut voxels, target, true);
        behind = Some(view(gpu, &mut voxels, target, false));
        Ok(vec![first])
    });
    assert_eq!(middle(&image.unwrap().rgba), front);
}

#[test]
#[ignore = "requires a Vulkan-capable graphics device"]
fn an_order_of_the_games_own_stays() {
    let gpu = Gpu::headless().unwrap();
    let mut voxels = two_panes(&gpu);
    assert!(seen(&gpu, &mut voxels, true)[0] > 100);
    // The far pane last, over the near one.
    assert!(voxels.set_translucent_order(PANES, &[0, 1, 2, 3]).unwrap());
    for _ in 0..2 {
        let [red, green] = seen(&gpu, &mut voxels, true);
        assert!(green > red, "{red} {green}");
    }
}
