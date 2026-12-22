//! Engine Phase 5: the voxel fixture loads its blocks from a content
//! registry, and a data pack overrides one.
use quasar_components::{Behaviours, Kind};
use quasar_ecs::prelude::*;
use quasar_math::IVec3;
use quasar_systems::voxel::Voxels;
use quasar_voxel::{EditBatch, Layer};
use std::path::Path;
use voxel_blocks::content::Content;
use voxel_blocks::creatures::{Creature, Shy, Wanders};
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
    // Rose glass is `like` glass, so it glows too. No other block does.
    let rose = base.catalog.find("rose_glass").unwrap();
    assert_eq!(packed.emission[rose as usize], 6);
    for id in 0..base.catalog.defs().len() as u16 {
        if id != glass && id != rose {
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

/// `foxes` is nothing but files: a new creature, one that is changed and a
/// new block.
#[test]
fn a_pack_brings_a_creature_with_files_alone() {
    let foxes = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/packs/foxes");
    let mut world = Session::of(Settings {
        packs: vec![foxes],
        creatures: Some(16),
        radius: 5,
        workers: 2,
        ..Settings::default()
    });
    for _ in 0..60 {
        world.advance();
    }
    assert!(world.rules.content.catalog.find("den").is_some());
    let app = world.app.world_mut();
    let mut all = app.query::<(Entity, &Kind, &Wanders, Has<Shy>, &Creature)>();
    let all: Vec<_> = all
        .iter(app)
        .map(|(e, k, w, s, c)| (e, k.name.clone(), *w, s, *c))
        .collect();
    let foxes: Vec<_> = all.iter().filter(|(_, name, ..)| name == "fox").collect();
    let sheep: Vec<_> = all.iter().filter(|(_, name, ..)| name == "sheep").collect();
    assert!(!foxes.is_empty() && !sheep.is_empty(), "{all:?}");
    for (fox, _, wanders, shy, creature) in foxes {
        // Like a cat, but shy, and faster.
        assert!(*shy && wanders.pace == 3.0 && creature.pace > 0.0);
        let does: Vec<_> = app.resource::<Behaviours>().of(app, *fox).collect();
        assert_eq!(does, ["Wanders", "Shy", "Falls", "Walks"]);
    }
    // The pack says that sheep are slow, and nothing else about them.
    assert!(
        sheep
            .iter()
            .all(|(_, _, w, ..)| (w.pace, w.turns) == (0.5, 200))
    );
}

#[test]
fn a_block_that_changes_in_the_game_keeps_what_was_built() {
    let dir = tempfile::tempdir().unwrap();
    let write = |file: &str, text: &str| {
        let file = dir.path().join("data/blocks").join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    write("marble.toml", "like = \"stone\"\n");
    let mut world = Session::of(Settings {
        packs: vec![dir.path().to_owned()],
        radius: 3,
        workers: 2,
        ..Settings::default()
    });
    let at = IVec3::new(3, 60, 3);
    let marble = world.rules.content.catalog.find("marble").unwrap();
    let mut edit = EditBatch::new();
    edit.set(world.rules.ch.block, at, marble);
    world.apply(&edit);
    world.advance();
    // It glows from now on, and another one comes before it.
    write("marble.toml", "like = \"stone\"\nlight = 9\n");
    write("agate.toml", "like = \"stone\"\n");
    quasar_systems::content::reload(world.app.world_mut()).unwrap();
    world.settle();
    let voxels: &Voxels = &world;
    assert_eq!(voxels.name(at), "marble");
    assert_eq!(voxels.light(at + IVec3::Y).block, 8);
    let (_, rules) = voxel_blocks::game::home(world.app.world());
    assert_eq!(rules.content.catalog.find("marble"), Some(marble + 1));
}

#[test]
fn bad_packs_are_rejected_with_their_problems() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("data")).unwrap();
    std::fs::write(
        dir.path().join("data/blocks.toml"),
        "[[blocks]]\nid = \"glass\"\ndraw = \"shiny\"\n",
    )
    .unwrap();
    let err = Content::from_settings(&[dir.path().to_path_buf()], false)
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("glass") && err.contains("shiny"), "{err}");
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
