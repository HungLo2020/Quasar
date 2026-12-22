//! Liquid in a channel of a volume.
#![cfg(feature = "liquid")]
use quasar_liquid::{FULL, Flow, Layout, Liquid, LiquidSpace, Liquids};
use quasar_math::IVec3;
use quasar_voxel::{Cube16, LiquidVoxels, Schema, Snapshot, StorageKind, Volume, liquid_levels};

#[test]
fn water_stays_in_loaded_chunks_and_tells_what_to_draw() {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, 0u16);
    let liquid = schema.channel("liquid", StorageKind::Paletted, 0u16);
    let mut world = Volume::<Cube16>::new(schema);
    // Two chunks with a floor; nothing is loaded around them.
    for x in 0..32 {
        for z in 0..16 {
            world.set(block, IVec3::new(x, 0, z), 1u16);
        }
    }
    let open = |world: &Volume<Cube16>, at| world.get(block, at) == 0;
    let mut liquids = Liquids::new(Layout::Voxels, vec![Flow::default()]);
    let mut space = LiquidVoxels::new(&mut world, liquid, open);
    for _ in 0..64 {
        assert_eq!(liquids.pour(&mut space, [14, 1, 8], 1, FULL), 0);
        for _ in 0..10 {
            liquids.tick(&mut space, 1000);
        }
    }
    for _ in 0..5000 {
        liquids.tick(&mut space, 1000);
    }
    assert!(liquids.is_still());
    let level = space.liquid([31, 1, 15]);
    // 64 cells over 512.
    assert!((120..=130).contains(&level.amount()), "{level:?}");
    assert_eq!(space.into_dirty(), [IVec3::ZERO, IVec3::X]);
    assert_eq!(world.chunk_count(), 2);
    let mut snapshot = Snapshot::new();
    world.snapshot(liquid, IVec3::ZERO, 1, &mut snapshot);
    let [kinds, levels] = liquid_levels(&snapshot, 8);
    assert_eq!((kinds.at(3, 1, 3), levels.at(3, 1, 3)), (1, 1));
    assert_eq!((kinds.at(3, 2, 3), levels.at(3, 2, 3)), (0, 0));
    assert_eq!(Liquid::from_bits(u16::MAX), Liquid::NONE);
}
