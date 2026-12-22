use quasar_math::IVec3;
use quasar_voxel::Snapshot;
use voxel_blocks::session::Session;
use voxel_blocks::settings::Settings;

#[test]
fn snapshots_match_volume_reads_on_generated_terrain() {
    let world = Session::small(7, 2, 2);
    let mut snap = Snapshot::new();
    for coord in [
        IVec3::new(0, 1, 0),
        IVec3::new(0, 0, 0),
        IVec3::new(-1, 1, 1),
    ] {
        world
            .volume()
            .snapshot(world.rules.ch.block, coord, 1, &mut snap);
        for y in -1..17 {
            for z in -1..17 {
                for x in -1..17 {
                    let world_cell = coord * 16 + IVec3::new(x, y, z);
                    assert_eq!(
                        snap.at(x, y, z),
                        world.volume().get(world.rules.ch.block, world_cell),
                        "{coord} {x},{y},{z}"
                    );
                }
            }
        }
    }
}

#[test]
fn chunk_meshes_contain_the_surface_and_pack_losslessly() {
    use quasar_math::Vec3;
    use quasar_voxel::{AIR, Face};
    use quasar_voxel_mesh::*;
    let world = Session::small(0xb10c, 2, 2);
    let coord = IVec3::new(0, 1, 0);
    let mut blocks = Snapshot::new();
    world
        .volume()
        .snapshot(world.rules.ch.block, coord, 1, &mut blocks);
    let content = &world.rules.content;
    let mut out = MeshBuffers::new();
    CulledModelExtractor::default().extract(
        CulledInput {
            blocks: &blocks,
            orientation: None,
            block_light: None,
            sky_light: None,
            colour_light: None,
            opaque: &content.opaque,
        },
        &CatalogModels {
            catalog: &content.catalog,
            library: &content.library,
        },
        &CatalogFaces(&content.catalog),
        &VertexShade::default(),
        &CatalogLayers(&content.catalog),
        |_| true,
        &mut out,
    );
    // Every exposed top face of a surface column appears exactly once.
    let mut tops = 0;
    for z in 0..16 {
        for x in 0..16 {
            for y in 0..16 {
                let cell = coord * 16 + IVec3::new(x, y, z);
                let b = world.volume().get(world.rules.ch.block, cell);
                if b != AIR
                    && content.opaque[b as usize]
                    && world.volume().get(world.rules.ch.block, cell + IVec3::Y) == AIR
                {
                    let top = Vec3::new(x as f32, y as f32 + 1.0, z as f32);
                    let found = out.layers.iter().flat_map(|(_, l)| &l.quads).any(|q| {
                        q.face == Some(Face::PosY)
                            && q.positions.iter().all(|p| (p.y - top.y).abs() < 1e-5)
                            && q.positions.iter().any(|p| (*p - top).length() < 1e-5)
                    });
                    assert!(found, "missing top face at {cell}");
                    tops += 1;
                }
            }
        }
    }
    assert!(tops > 0);
    for (_, layer) in &out.layers {
        for q in &layer.quads {
            if let Ok(p) = PackedQuad::encode(q) {
                let d = p.decode();
                for c in q.positions {
                    assert!(
                        d.positions.iter().any(|p| (*p - c).length() < 1e-5),
                        "{q:?} -> {d:?}"
                    );
                }
            }
        }
    }
}

fn run(seed: u64, ticks: u64, workers: usize) -> Session {
    let mut world = Session::small(seed, 3, workers);
    for _ in 0..ticks {
        let input = voxel_blocks::world::autoplay_input(world.tick());
        world.update(input);
    }
    world
}

#[test]
fn autoplay_is_deterministic_across_thread_counts_and_edits_the_world() {
    let a = run(3, 330, 1);
    let b = run(3, 330, 4);
    assert_eq!(a.state_hash(), b.state_hash());
    assert!(a.player().placed > 0 && a.player().removed > 0);
    assert!(!a.volume().edited_chunks().is_empty());
    assert!(a.stats().meshed > 0 && a.stats().quads > 0);
}

#[test]
fn lamps_light_their_surroundings_and_removal_restores_darkness() {
    use quasar_voxel::{EditBatch, Orientation};
    let mut world = Session::small(11, 2, 2);
    // Carve a sealed pocket deep underground and light it.
    let centre = IVec3::new(8, 6, 8);
    let mut batch = EditBatch::new();
    batch.fill(
        world.rules.ch.block,
        centre - IVec3::splat(2),
        centre + IVec3::splat(2),
        world.rules.content.blocks.stone,
    );
    batch.fill(
        world.rules.ch.block,
        centre - IVec3::ONE,
        centre + IVec3::ONE,
        quasar_voxel::AIR,
    );
    world.apply(&batch);
    assert_eq!(
        world.volume().get(world.rules.ch.sky_light, centre),
        0,
        "sealed from the sky"
    );
    assert_eq!(world.volume().get(world.rules.ch.block_light, centre), 0);
    let lamp = world.rules.content.blocks.lamp;
    let mut place = EditBatch::new();
    world
        .rules
        .content
        .catalog
        .place(
            &mut place,
            world.volume(),
            world.rules.ch.blocks(),
            lamp,
            Orientation::IDENTITY,
            centre,
        )
        .unwrap();
    world.apply(&place);
    assert_eq!(
        world
            .volume()
            .get(world.rules.ch.block_light, centre + IVec3::X),
        13
    );
    assert_eq!(
        world
            .volume()
            .get(world.rules.ch.block_light, centre + IVec3::new(1, 1, 1)),
        11
    );
    let mut remove = EditBatch::new();
    world
        .rules
        .content
        .catalog
        .remove(&mut remove, world.volume(), world.rules.ch.blocks(), centre)
        .unwrap();
    world.apply(&remove);
    assert_eq!(
        world
            .volume()
            .get(world.rules.ch.block_light, centre + IVec3::X),
        0
    );
}

#[test]
fn incremental_column_lighting_matches_a_full_recompute() {
    let world = Session::small(21, 3, 2);
    let reference = world.reference_light();
    let mut checked = 0;
    for (cx, cz) in world.columns() {
        for y in 0..voxel_blocks::terrain::WORLD_TOP {
            for z in 0..16 {
                for x in 0..16 {
                    let p = IVec3::new(cx * 16 + x, y, cz * 16 + z);
                    assert_eq!(
                        world.volume().get(world.rules.ch.sky_light, p),
                        reference.get(world.rules.ch.sky_light, p),
                        "{p}"
                    );
                    checked += 1;
                }
            }
        }
    }
    assert!(checked > 100_000);
}

#[test]
fn background_streaming_in_a_tall_world_keeps_light_exact() {
    // The MattMC-sized shape, flown through with generation in the
    // background and columns lit within a per-tick budget, then settled.
    use voxel_blocks::world::travel_input;
    let mut world = Session::of(Settings {
        tall: true,
        seed: 0x7a11,
        radius: 2,
        workers: 2,
        ..Settings::default()
    });
    drop(world.take_meshes());
    world.set_wait(false);
    let full = world.columns().len();
    let start = world.position();
    for _ in 0..240 {
        world.update(travel_input(
            &world.rules,
            &world.player(),
            world.position(),
        ));
        drop(world.take_meshes());
    }
    assert!(
        (world.position() - start).length() > 30.0,
        "the player flew on"
    );
    world.settle_with(|w| drop(w.take_meshes()));
    assert!(world.columns().len() >= full, "a full view");
    assert_light_is_exact(&world, "after flying through a tall world");
}

/// Asserts both light channels equal a from-scratch recompute everywhere.
fn assert_light_is_exact(world: &Session, context: &str) {
    let reference = world.reference_light();
    for (cx, cz) in world.columns() {
        for y in 0..world.rules.top() {
            for z in 0..16 {
                for x in 0..16 {
                    let p = IVec3::new(cx * 16 + x, y, cz * 16 + z);
                    for (name, channel) in [
                        ("sky", world.rules.ch.sky_light),
                        ("block", world.rules.ch.block_light),
                    ] {
                        assert_eq!(
                            world.volume().get(channel, p),
                            reference.get(channel, p),
                            "{context}: {name} light at {p}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn player_edit_sequences_keep_light_exact() {
    // Seeded, player-like edits across chunk borders (x and z = 16): dig and
    // tunnel, build with opaque, translucent, filtering, emitting and partial
    // blocks, seal pockets and reopen them. Both light channels must equal a
    // full recompute at every checkpoint.
    use quasar_voxel::{AIR, EditBatch, Orientation};
    let top = voxel_blocks::terrain::WORLD_TOP;
    let mut world = Session::small(5, 1, 1);
    let b = world.rules.content.blocks;
    let palette = [b.stone, b.glass, b.leaves, b.lamp, b.slab, b.planks, b.lamp];
    let surface = |world: &Session, x: i32, z: i32| {
        (0..top)
            .rev()
            .find(|&y| {
                world
                    .volume()
                    .get(world.rules.ch.block, IVec3::new(x, y, z))
                    != AIR
            })
            .unwrap_or(0)
    };
    let mut rng = quasar_core::Rng::seed_from_u64(9);
    let mut dug: Vec<IVec3> = Vec::new();
    let (mut removed, mut placed) = (0, 0);
    for step in 0..96 {
        let x = rng.range_i32(10..22);
        let z = rng.range_i32(10..22);
        let s = surface(&world, x, z);
        let mut batch = EditBatch::new();
        let catalog = &world.rules.content.catalog;
        let ch = world.rules.ch.blocks();
        let edit = match rng.range_u32(0..6) {
            // Dig down, or tunnel sideways under the surface.
            0 | 1 => Some((IVec3::new(x, s, z), None)),
            2 => Some((IVec3::new(x, (s - 2).max(1), z), None)),
            // Build on the surface.
            3 | 4 => Some((
                IVec3::new(x, s + 1, z),
                Some(palette[rng.range_u32(0..palette.len() as u32) as usize]),
            )),
            // Seal or refill an earlier hole (lamps light sealed pockets).
            _ => dug.pop().map(|p| (p, Some(palette[step % palette.len()]))),
        };
        let Some((cell, block)) = edit else {
            continue;
        };
        let applied = match block {
            None => catalog
                .remove(&mut batch, world.volume(), ch, cell)
                .is_some(),
            Some(id) => catalog
                .place(
                    &mut batch,
                    world.volume(),
                    ch,
                    id,
                    Orientation::IDENTITY,
                    cell,
                )
                .is_ok(),
        };
        if applied {
            world.apply(&batch);
            match block {
                None => {
                    dug.push(cell);
                    removed += 1;
                }
                Some(_) => placed += 1,
            }
        }
        if step % 32 == 31 {
            assert_light_is_exact(&world, &format!("after step {step}"));
        }
    }
    assert!(
        removed > 20 && placed > 20,
        "removed={removed} placed={placed}"
    );
}

#[test]
fn sculpted_worlds_bevel_stone_and_seam_glowing_ore() {
    let mut classic = Session::small(0xb10c, 2, 2);
    let mut sculpted = Session::of(Settings {
        sculpted: true,
        seed: 0xb10c,
        radius: 2,
        workers: 2,
        ..Settings::default()
    });
    // Same blocks either way; only meshing differs.
    assert_eq!(classic.state_hash(), sculpted.state_hash());
    let count = |world: &mut Session| {
        let updates = world.take_meshes();
        let quads: usize = updates
            .iter()
            .map(|(_, mesh)| {
                mesh.layers
                    .iter()
                    .map(|(_, l)| l.quads.len())
                    .sum::<usize>()
            })
            .sum();
        let bevelled = updates
            .iter()
            .flat_map(|(_, mesh)| mesh.layers.iter().flat_map(|(_, l)| l.quads.iter()))
            .filter(|q| q.face.is_none())
            .count();
        (quads, bevelled)
    };
    let (plain, plain_bevels) = count(&mut classic);
    let (rounded, bevels) = count(&mut sculpted);
    assert!(rounded > plain, "chamfers add quads: {plain} -> {rounded}");
    assert!(bevels > plain_bevels + 100, "{plain_bevels} -> {bevels}");
    // Ore seams exist below the surface: scan a dense copy of the deep
    // layer instead of hashing chunks per read.
    let ore = sculpted.rules.content.blocks.ore;
    let (min, max) = (IVec3::new(-16, 2, -16), IVec3::new(32, 18, 32));
    let view = sculpted
        .volume()
        .dense_view(sculpted.rules.ch.block, min, max);
    let found = view.values().iter().filter(|b| **b == ore).count();
    assert!(found > 20, "ore seams: {found}");
    assert_eq!(
        view.get(IVec3::new(0, 10, 0)),
        sculpted
            .volume()
            .get(sculpted.rules.ch.block, IVec3::new(0, 10, 0))
    );
}
