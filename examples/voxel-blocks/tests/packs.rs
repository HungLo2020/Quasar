//! Engine Phase 5: the voxel fixture loads its blocks from a content
//! registry, and a data pack overrides one.
use quasar_voxel::Layer;
use voxel_blocks::content::Content;
use voxel_blocks::session::Session;
use voxel_blocks::settings::Settings;

fn pack_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/packs/brighter")
}

#[test]
fn a_data_pack_overrides_and_adds_blocks() {
    let base = Content::new();
    let packed = Content::from_settings(&[pack_dir()], false).unwrap();
    let glass = packed.blocks.glass;
    assert_eq!(glass, base.blocks.glass, "overrides keep their ID");
    assert_eq!(base.catalog.get(glass).unwrap().emission, 0);
    assert_eq!(packed.catalog.get(glass).unwrap().emission, 6);
    assert_eq!(packed.emission[glass as usize], 6);
    assert_eq!(packed.catalog.get(glass).unwrap().layer, Layer::Translucent);
    // The new block comes after every base block and joins the hotbar.
    let marble = packed.catalog.defs().len() as u16 - 1;
    assert_eq!(packed.name(marble), "marble");
    assert_eq!(marble as usize, base.catalog.defs().len());
    assert_eq!(packed.hotbar.len(), base.hotbar.len() + 1);
    assert_eq!(*packed.hotbar.last().unwrap(), marble);
    // Every other block is unchanged.
    for id in 0..base.catalog.defs().len() as u16 {
        if id != glass {
            assert_eq!(
                format!("{:?}", base.catalog.get(id)),
                format!("{:?}", packed.catalog.get(id))
            );
        }
    }
    // A world runs on the packed content.
    let mut world = Session::of(Settings {
        packs: vec![pack_dir()],
        seed: 0x00c0_ffee,
        radius: 2,
        workers: 2,
        ..Settings::default()
    });
    for _ in 0..20 {
        world.update(voxel_blocks::world::autoplay_input(world.tick()));
    }
    assert!(world.stats().chunks > 0);
}

#[test]
fn bad_packs_are_rejected_with_their_problems() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    std::fs::write(
        dir.path().join("data/blocks.toml"),
        "[[blocks]]\nid = \"glass\"\ntexture = \"chrome\"\nemission = 40\n",
    )
    .unwrap();
    let err = Content::from_settings(&[dir.path().to_path_buf()], false)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("unknown texture `chrome`"), "{err}");
    assert!(err.contains("emission"), "{err}");
}

#[test]
fn removing_a_block_the_game_needs_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    std::fs::create_dir_all(dir.path().join("tags/blocks")).unwrap();
    std::fs::write(dir.path().join("data/blocks.toml"), "remove = [\"sand\"]\n").unwrap();
    let err = Content::from_settings(&[dir.path().to_path_buf()], false)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("sand"), "{err}");
}
