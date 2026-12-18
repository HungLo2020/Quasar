use quasar_jobs::{JobPool, JobPoolConfig};
use quasar_math::IVec3;
use quasar_voxel::{Chunk, Cube16, Volume};
use quasar_voxel_world::conformance::{self, LightBlocks};
use quasar_voxel_world::*;
use quasar_world::{Cell, CellStore, DirStore, Neighborhood, Persistence};
use std::collections::BTreeMap;
use std::sync::Arc;

const AIR: u32 = 0;
const STONE: u32 = 1;
const GLASS: u32 = 2;
const LEAVES: u32 = 3;
const TORCH: u32 = 4;
const GLOWSTONE: u32 = 5;

struct Props;
impl LightProperties for Props {
    fn light_block(&self, block: u32) -> u8 {
        match block {
            STONE | GLOWSTONE => 15,
            LEAVES => 1,
            _ => 0,
        }
    }
    fn emission(&self, block: u32) -> u8 {
        match block {
            TORCH => 14,
            GLOWSTONE => 15,
            _ => 0,
        }
    }
}

const IDS: LightBlocks = LightBlocks {
    air: AIR,
    stone: STONE,
    glass: GLASS,
    leaves: LEAVES,
    torch: TORCH,
    glowstone: GLOWSTONE,
};

#[test]
fn minecraft_sections_conform() {
    for states in [27_914, 4_096, 300] {
        let policy = SectionPolicy::minecraft(states);
        let report = conformance::sections(&policy, states);
        report.assert_passed();
        assert!(report.checks.len() > 40, "{report}");
    }
    assert_eq!(SectionPolicy::minecraft(27_914).palette.direct_bits, 15);
}

#[test]
fn minecraft_light_conforms() {
    let report = conformance::light(&SectionPolicy::minecraft(27_914), &Props, IDS);
    report.assert_passed();
}

#[test]
fn the_kit_catches_wrong_rules() {
    // Leaves that block like glass and a torch at 15: both must be caught.
    struct Wrong;
    impl LightProperties for Wrong {
        fn light_block(&self, block: u32) -> u8 {
            if block == LEAVES {
                0
            } else {
                Props.light_block(block)
            }
        }
        fn emission(&self, block: u32) -> u8 {
            if block == TORCH {
                15
            } else {
                Props.emission(block)
            }
        }
    }
    let report = conformance::light(&SectionPolicy::minecraft(27_914), &Wrong, IDS);
    let failed: Vec<_> = report.failures().map(|c| c.name.as_str()).collect();
    assert!(failed.iter().any(|n| n.starts_with("leaves properties")));
    assert!(failed.iter().any(|n| n.starts_with("sky under a canopy")));
    assert!(failed.iter().any(|n| n.starts_with("torch at 5 blocks")));
}

#[test]
fn light_is_reproducible() {
    let run = || {
        let policy = SectionPolicy::minecraft(16);
        let (schema, ch) = policy.schema();
        let mut volume = Volume::<Cube16>::new(schema);
        let mut chunks = Vec::new();
        for x in -1..=1 {
            for z in -1..=1 {
                for y in 0..2 {
                    let c = IVec3::new(x, y, z);
                    volume.insert_chunk(c, Chunk::new(volume.schema()));
                    chunks.push(c);
                }
            }
        }
        let mut engine = LightEngine::new(
            Height {
                min_y: 0,
                max_y: 32,
            },
            true,
        );
        for i in 0..200 {
            let p = IVec3::new((i * 7) % 48 - 16, 2 + (i * 5) % 28, (i * 11) % 48 - 16);
            let b = [STONE, TORCH, LEAVES, GLOWSTONE][i as usize % 4];
            volume.set(ch.block, p, b);
        }
        engine.light_chunks(&mut volume, &ch, &Props, &chunks);
        for i in 0..50 {
            let p = IVec3::new((i * 13) % 48 - 16, 3 + (i * 3) % 26, (i * 17) % 48 - 16);
            volume.set(ch.block, p, if i % 3 == 0 { AIR } else { STONE });
            engine.on_edit(&mut volume, &ch, &Props, &[p]);
        }
        conformance::light_bytes(&volume, &ch)
    };
    assert_eq!(run(), run());
}

/// A toy generator: stage 0 writes a height, stage 1 averages neighbors'
/// heights (radius 1), stage 2 adds a feature count from radius-2 neighbors.
fn generate(pool: Option<&JobPool>) -> (BTreeMap<Cell, Vec<i64>>, usize) {
    let mut pipeline = Pipeline::new(
        Neighborhood::Columns,
        [
            Stage::new("height", 0),
            Stage::new("smooth", 1),
            Stage::new("features", 2),
        ],
    );
    for (x, z) in [(0, 0), (5, 1), (-3, -4)] {
        pipeline.request(Cell::column(x, z), usize::MAX);
    }
    let mut data = BTreeMap::new();
    let work = |ctx: &StageCtx<'_, Vec<i64>>| -> Vec<i64> {
        let c = ctx.cell;
        let mut own = ctx.own().cloned().unwrap_or_default();
        let value = match ctx.stage {
            0 => i64::from((c.x * 31 + c.z * 17).rem_euclid(64)),
            s => Neighborhood::Columns
                .within(c, pipeline_radius(s))
                .map(|n| ctx.get(n).map_or(0, |d| d[s - 1]))
                .sum(),
        };
        own.push(value);
        own
    };
    let waves = pipeline.run(pool, &mut data, &work).unwrap();
    for (x, z) in [(0, 0), (5, 1), (-3, -4)] {
        assert!(pipeline.is_complete(Cell::column(x, z)));
    }
    (data, waves)
}

fn pipeline_radius(stage: usize) -> u32 {
    [0, 1, 2][stage]
}

#[test]
fn generation_runs_the_pyramid_and_ignores_thread_count() {
    let (inline, waves) = generate(None);
    // The requested cells finish all 3 stages; their radius-2 ring stops
    // at stage 2 and the next ring at stage 1.
    assert_eq!(inline[&Cell::column(0, 0)].len(), 3);
    assert_eq!(inline[&Cell::column(2, 0)].len(), 2);
    assert_eq!(inline[&Cell::column(-3, 0)].len(), 1);
    assert!(!inline.contains_key(&Cell::column(0, 4)));
    assert!(waves >= 3);
    for workers in [1, 4] {
        let pool = JobPool::new(JobPoolConfig::new(workers, 4096)).unwrap();
        assert_eq!(generate(Some(&pool)).0, inline, "{workers} workers");
    }
}

#[test]
fn minecraft_stage_list_requests_a_wide_pyramid() {
    let mut pipeline = Pipeline::new(Neighborhood::Columns, minecraft_stages());
    pipeline.request(Cell::column(0, 0), usize::MAX);
    let ready = pipeline.ready();
    // Only structure starts can run first, over the whole pyramid.
    assert!(ready.iter().all(|(_, s)| *s == 0));
    assert!(ready.len() >= 17 * 17);
}

#[test]
fn columns_round_trip_through_a_store() {
    let policy = SectionPolicy::minecraft(64);
    let (schema, ch) = policy.schema();
    let schema = Arc::new(schema);
    let mut column = Vec::new();
    for y in [-1, 0, 3] {
        let mut chunk = Chunk::<Cube16>::new(&schema);
        chunk.set(
            &schema,
            ch.block,
            quasar_math::UVec3::new(1, 2, 3),
            (y + 10) as u32,
        );
        chunk.set(
            &schema,
            ch.sky_light,
            quasar_math::UVec3::new(0, 0, 0),
            15u8,
        );
        column.push((y, chunk));
    }
    let dir = tempfile::tempdir().unwrap();
    let mut with_light = Persistence::new(
        ColumnCodec::<Cube16>::new(schema.clone(), true),
        DirStore::new(dir.path()),
    );
    with_light
        .save("overworld", Cell::column(2, -5), &column)
        .unwrap();
    let back = with_light
        .load("overworld", Cell::column(2, -5))
        .unwrap()
        .unwrap();
    assert_eq!(back.len(), 3);
    for ((y, a), (by, b)) in column.iter().zip(&back) {
        assert_eq!(y, by);
        assert_eq!(
            a.get(ch.block, quasar_math::UVec3::new(1, 2, 3)),
            b.get(ch.block, quasar_math::UVec3::new(1, 2, 3))
        );
        assert_eq!(b.get(ch.sky_light, quasar_math::UVec3::ZERO), 15);
    }
    // Without derived channels, light is left for the engine to rebuild.
    let mut store = with_light.store;
    let without = Persistence::new(
        ColumnCodec::<Cube16>::new(schema.clone(), false),
        store.clone(),
    );
    let mut p = without;
    p.save("overworld", Cell::column(0, 0), &column).unwrap();
    let back = p.load("overworld", Cell::column(0, 0)).unwrap().unwrap();
    assert_eq!(back[0].1.get(ch.sky_light, quasar_math::UVec3::ZERO), 0);
    store
        .write("overworld", Cell::column(9, 9), b"QVC1\x05")
        .unwrap();
    assert!(p.load("overworld", Cell::column(9, 9)).is_err());
}
