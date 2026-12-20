//! Position-aware models (variants, jitter) and fine shading (fractional
//! smooth light, inset faces, coloured light).
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{
    AIR, BlockCatalog, BlockDef, ChannelId, Cube16, Orientation, Schema, Snapshot, StorageKind,
    Volume,
};
use quasar_voxel_mesh::*;

struct World {
    volume: Volume<Cube16>,
    block: ChannelId<u16>,
    light: ChannelId<u8>,
    rgb: [ChannelId<u8>; 3],
    catalog: BlockCatalog,
    stone: u16,
    slab: u16,
}

fn world() -> World {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, AIR);
    let light = schema.channel("light", StorageKind::Nibble, 0u8);
    let rgb = ["r", "g", "b"].map(|n| schema.channel(n, StorageKind::Nibble, 0u8));
    let mut catalog = BlockCatalog::new();
    let stone = catalog.add(BlockDef::cube("stone", 1));
    let slab = catalog.add(BlockDef::cube("slab", 2).with_bounds([0.0; 3], [1.0, 0.5, 1.0]));
    World {
        volume: Volume::new(schema),
        block,
        light,
        rgb,
        catalog,
        stone,
        slab,
    }
}

fn extract(w: &World) -> Vec<Quad> {
    let coord = IVec3::ZERO;
    let mut blocks = Snapshot::new();
    w.volume.snapshot(w.block, coord, 1, &mut blocks);
    let mut light = Snapshot::new();
    w.volume.snapshot(w.light, coord, 1, &mut light);
    let mut rgb = [Snapshot::new(), Snapshot::new(), Snapshot::new()];
    for (s, c) in rgb.iter_mut().zip(w.rgb) {
        w.volume.snapshot(c, coord, 1, s);
    }
    let library = ModelLibrary::new();
    let opaque = opaque_table(&w.catalog);
    let base = CatalogModels {
        catalog: &w.catalog,
        library: &library,
    };
    let mut out = MeshBuffers::new();
    {
        CulledModelExtractor::default().extract(
            CulledInput {
                blocks: &blocks,
                orientation: None,
                block_light: Some(&light),
                sky_light: None,
                colour_light: Some([&rgb[0], &rgb[1], &rgb[2]]),
                opaque: &opaque,
            },
            &base,
            &CatalogFaces(&w.catalog),
            &VertexShade {
                fine: true,
                ..VertexShade::default()
            },
            &CatalogLayers(&w.catalog),
            |_| true,
            &mut out,
        );
    }
    out.layers.into_iter().flat_map(|(_, l)| l.quads).collect()
}

#[test]
fn variants_and_jitter_depend_on_position_only() {
    let mut library = ModelLibrary::new();
    let small = library.add(box_quads(Vec3::ZERO, Vec3::splat(0.5), [1; 6]));
    let tall = library.add(box_quads(Vec3::ZERO, Vec3::new(0.5, 1.0, 0.5), [1; 6]));
    let catalog = {
        let mut c = BlockCatalog::new();
        c.add(BlockDef::cube("plant", 1));
        c
    };
    let base_lib = ModelLibrary::new();
    let base = CatalogModels {
        catalog: &catalog,
        library: &base_lib,
    };
    let models = VariantModels::new(base, &library, 7)
        .variants(1, &[(1, small), (3, tall)])
        .jitter(1, Vec3::new(0.25, 0.0, 0.25));
    let quads_at = |p: IVec3| {
        let mut out = Vec::new();
        models.quads_at(1, Orientation::IDENTITY, p, &mut out);
        out
    };
    // Same position, same result; many positions use both variants.
    assert_eq!(quads_at(IVec3::new(3, 4, 5)), quads_at(IVec3::new(3, 4, 5)));
    let mut tall_count = 0;
    let mut offsets = std::collections::BTreeSet::new();
    for x in 0..64 {
        let q = quads_at(IVec3::new(x, 0, 0));
        assert_eq!(q.len(), 6);
        let top = q.iter().map(|q| q.positions[0].y).fold(f32::MIN, f32::max);
        tall_count += usize::from(top > 0.75);
        let min_x = q
            .iter()
            .flat_map(|q| q.positions)
            .map(|p| p.x)
            .fold(f32::MAX, f32::min);
        assert!((-0.25..=0.25).contains(&min_x));
        assert!(
            q.iter().all(|q| q.cull.is_none()),
            "jittered quads are never culled"
        );
        offsets.insert((min_x * 1000.0) as i32);
    }
    assert!(
        (32..60).contains(&tall_count),
        "weights 1:3, got {tall_count}"
    );
    assert!(offsets.len() > 32);
    // The hash spreads neighbours.
    assert_ne!(position_hash(IVec3::ZERO, 1), position_hash(IVec3::X, 1));
    assert_ne!(position_hash(IVec3::ZERO, 1), position_hash(IVec3::ZERO, 2));
}

#[test]
fn the_extractor_passes_world_positions_to_models() {
    struct Record(std::cell::RefCell<Vec<IVec3>>);
    impl ModelSource for Record {
        fn quads(&self, _: u16, _: Orientation, _: &mut Vec<ModelQuad>) {}
        fn quads_at(&self, _: u16, _: Orientation, p: IVec3, _: &mut Vec<ModelQuad>) {
            self.0.borrow_mut().push(p);
        }
    }
    let mut w = world();
    let coord = IVec3::new(2, -1, 0);
    w.volume
        .set(w.block, IVec3::new(32 + 3, -16 + 4, 5), w.stone);
    let mut blocks = Snapshot::new();
    w.volume.snapshot(w.block, coord, 1, &mut blocks);
    let opaque = opaque_table(&w.catalog);
    let record = Record(Default::default());
    CulledModelExtractor::default().extract(
        CulledInput {
            blocks: &blocks,
            orientation: None,
            block_light: None,
            sky_light: None,
            colour_light: None,
            opaque: &opaque,
        },
        &record,
        &CatalogFaces(&w.catalog),
        &VertexShade::default(),
        &CatalogLayers(&w.catalog),
        |_| true,
        &mut MeshBuffers::new(),
    );
    assert_eq!(record.0.into_inner(), vec![IVec3::new(35, -12, 5)]);
}

#[test]
fn smooth_light_keeps_fractions_and_colour() {
    let mut w = world();
    let floor = IVec3::new(5, 5, 5);
    w.volume.set(w.block, floor, w.stone);
    // Light above the floor: 15, 14, 14, 13 around the top face's corner.
    for (p, l) in [
        (IVec3::new(5, 6, 5), 15u8),
        (IVec3::new(6, 6, 5), 14),
        (IVec3::new(5, 6, 6), 14),
        (IVec3::new(6, 6, 6), 13),
    ] {
        w.volume.set(w.light, p, l);
        w.volume.set(w.rgb[0], p, l);
        w.volume.set(w.rgb[2], p, 3);
    }
    let quads = extract(&w);
    let top = quads.iter().find(|q| q.normal.y > 0.5).unwrap();
    let fine = top.fine_shade();
    let corner = top
        .positions
        .iter()
        .position(|p| p.x > 5.5 && p.z > 5.5)
        .unwrap();
    // (15 + 14 + 14 + 13) / 4 = 14 exactly; the compact value agrees.
    assert_eq!(fine.light[corner][0], 14.0);
    assert_eq!(top.light[corner] & 15, 14);
    let other = top
        .positions
        .iter()
        .position(|p| p.x < 5.5 && p.z < 5.5)
        .unwrap();
    // Only (5, 6, 5) is lit around this corner: 15 / 4 = 3.75, compact 3.
    assert_eq!(fine.light[other][0], 3.75);
    assert_eq!(top.light[other] & 15, 3);
    assert_eq!(fine.light[other][2], 0.75, "blue channel");
    assert_eq!(fine.light[other][1], 0.0, "green channel");
}

#[test]
fn inset_faces_blend_shading_by_depth() {
    let mut w = world();
    let slab = IVec3::new(5, 5, 5);
    w.volume.set(w.block, slab, w.slab);
    // Light 12 in the slab's own cell, 4 in the cell above.
    for c in [w.light, w.rgb[0]] {
        for x in 4..=6 {
            for z in 4..=6 {
                w.volume.set(c, IVec3::new(x, 5, z), 12);
                w.volume.set(c, IVec3::new(x, 6, z), 4);
            }
        }
    }
    let quads = extract(&w);
    let top = quads.iter().find(|q| q.normal.y > 0.5).unwrap();
    // Halfway in: half the own cell's light, half the layer above's.
    let fine = top.fine_shade();
    for (corner, light) in fine.light.iter().enumerate() {
        assert_eq!(light[0], 8.0, "corner {corner}");
    }
    // The compact value keeps the old rule (the slab's own cell).
    assert_eq!(top.light[0] & 15, 12);
}
