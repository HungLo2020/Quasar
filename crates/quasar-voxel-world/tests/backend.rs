use quasar_jobs::{JobPool, JobPoolConfig};
use quasar_math::IVec3;
use quasar_test::conformance::{self, LightBlocks};
use quasar_voxel::{
    BitPacking, Chunk, Cube16, Cube32, Face, PaletteGrowth, QueueDiscipline, ThresholdPalette,
    Volume,
};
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
    fn opacity(&self, block: u32, _: LightKind) -> u8 {
        match block {
            STONE | GLOWSTONE => u8::MAX,
            LEAVES => 1,
            _ => 0,
        }
    }
    fn emission(&self, block: u32, _: usize) -> u8 {
        match block {
            TORCH => 14,
            GLOWSTONE => 15,
            _ => 0,
        }
    }
}

const IDS: LightBlocks = LightBlocks {
    air: AIR,
    opaque: STONE,
    clear: GLASS,
    filter: LEAVES,
    emitter: TORCH,
    opaque_emitter: GLOWSTONE,
};

fn palette(direct_bits: u8, packing: BitPacking) -> ThresholdPalette {
    ThresholdPalette {
        min_bits: 4,
        max_indexed_bits: 8,
        direct_bits,
        packing,
        growth: PaletteGrowth::KeepOrder,
    }
}

fn policy(light: LightConfig) -> SectionPolicy {
    SectionPolicy {
        light,
        ..SectionPolicy::new("test", palette(15, BitPacking::NonSpanning))
    }
}

#[test]
fn sections_conform_to_their_policy() {
    for packing in [BitPacking::NonSpanning, BitPacking::Spanning] {
        for bits in [15, 12, 9] {
            let policy = SectionPolicy::new("test", palette(bits, packing));
            let report = conformance::sections::<Cube16>(&policy);
            report.assert_passed();
            assert!(report.checks.len() > 40, "{report}");
            conformance::sections::<Cube32>(&policy).assert_passed();
        }
    }
}

#[test]
fn light_conforms_with_many_configs() {
    let configs = [
        LightConfig::default(),
        LightConfig {
            bounds: Some(Bounds::height(0, 28)),
            ..LightConfig::default()
        },
        LightConfig {
            sky: Some(Sky {
                up: Up::Y,
                keeps_full_strength: false,
            }),
            ..LightConfig::default()
        },
        LightConfig {
            sky: Some(Sky::on(Face::NegX)),
            ..LightConfig::default()
        },
        LightConfig {
            sky: Some(Sky {
                up: Up::Radial {
                    center: IVec3::new(0, 4, 0),
                },
                keeps_full_strength: true,
            }),
            ..LightConfig::default()
        },
        LightConfig {
            sky: None,
            order: QueueDiscipline::Fifo,
            ..LightConfig::default()
        },
        LightConfig {
            max_level: 31,
            step: 2,
            ..LightConfig::default()
        },
    ];
    for config in configs {
        let nibble = config.max_level <= 15;
        let policy = SectionPolicy {
            nibble_light: nibble,
            ..policy(config)
        };
        let report = conformance::light(&policy, &Props, IDS);
        assert!(report.passed(), "{config:?}\n{report}");
    }
}

#[test]
fn the_kit_catches_wrong_properties() {
    // Leaves that let light through like glass are not a filter.
    struct Wrong;
    impl LightProperties for Wrong {
        fn opacity(&self, block: u32, kind: LightKind) -> u8 {
            if block == LEAVES {
                0
            } else {
                Props.opacity(block, kind)
            }
        }
        fn emission(&self, block: u32, channel: usize) -> u8 {
            Props.emission(block, channel)
        }
    }
    let report = conformance::light(&policy(LightConfig::default()), &Wrong, IDS);
    let failed: Vec<_> = report.failures().map(|c| c.name.as_str()).collect();
    assert!(failed.contains(&"filter properties"), "{report}");
    assert!(
        failed
            .iter()
            .any(|n| n.starts_with("sky in a filter block")),
        "{report}"
    );
}

/// Slabs stop light through their bottom face only.
const SLAB: u32 = 6;
/// Red glass: passes red, stops green and blue.
const RED_GLASS: u32 = 7;
/// A lamp emitting white light in all three channels.
const LAMP: u32 = 8;

struct Rich;
impl LightProperties for Rich {
    fn opacity(&self, block: u32, kind: LightKind) -> u8 {
        match (block, kind) {
            (RED_GLASS, LightKind::Block(1 | 2)) => 15,
            (RED_GLASS, LightKind::Sky) => 2,
            _ => Props.opacity(block, kind),
        }
    }
    fn emission(&self, block: u32, channel: usize) -> u8 {
        match block {
            LAMP => 15,
            _ => Props.emission(block, channel),
        }
    }
    fn blocks_face(&self, block: u32, face: Face) -> bool {
        block == SLAB && face == Face::NegY
    }
    fn has_face_blocking(&self) -> bool {
        true
    }
}

struct Small {
    volume: Volume<Cube16>,
    ch: LightChannels,
    engine: LightEngine,
}

impl Small {
    fn new(config: LightConfig, chunks: &[IVec3]) -> Self {
        let policy = policy(config);
        let (schema, ch) = policy.schema();
        let mut volume = Volume::<Cube16>::new(schema);
        for &c in chunks {
            volume.insert_chunk(c, Chunk::new(volume.schema()));
        }
        Self {
            volume,
            ch: ch.light,
            engine: LightEngine::new(config),
        }
    }
    fn set(&mut self, p: IVec3, b: u32) {
        self.volume.set(self.ch.block, p, b);
    }
    fn light(&mut self, chunks: &[IVec3]) {
        let ch = self.ch.clone();
        self.engine
            .light_chunks(&mut self.volume, &ch, &Rich, chunks);
    }
    fn edit(&mut self, p: IVec3, b: u32) {
        self.set(p, b);
        let ch = self.ch.clone();
        self.engine.on_edit(&mut self.volume, &ch, &Rich, &[p]);
    }
    fn sky(&self, p: IVec3) -> u8 {
        self.volume.get(self.ch.sky_light.unwrap(), p)
    }
    fn block(&self, channel: usize, p: IVec3) -> u8 {
        self.volume.get(self.ch.block_light[channel], p)
    }
}

#[test]
fn a_slab_stops_light_on_its_blocking_side_only() {
    let mut w = Small::new(LightConfig::default(), &[IVec3::ZERO]);
    // A slab roof: sky cannot come down through it, but light still enters
    // a slab cell sideways and from above.
    for x in 0..16 {
        for z in 0..16 {
            w.set(IVec3::new(x, 10, z), SLAB);
        }
    }
    w.light(&[IVec3::ZERO]);
    assert_eq!(w.sky(IVec3::new(8, 11, 8)), 15);
    assert_eq!(
        w.sky(IVec3::new(8, 10, 8)),
        15,
        "light enters the slab from above"
    );
    assert_eq!(w.sky(IVec3::new(8, 9, 8)), 0, "but not through its bottom");
    // Opening one slab lets light in, fading sideways under the roof.
    w.edit(IVec3::new(8, 10, 8), AIR);
    assert_eq!(w.sky(IVec3::new(8, 9, 8)), 15);
    assert_eq!(w.sky(IVec3::new(10, 9, 8)), 13);
}

#[test]
fn coloured_light_filters_per_channel() {
    let config = LightConfig {
        block_channels: 3,
        sky: None,
        ..LightConfig::default()
    };
    let mut w = Small::new(config, &[IVec3::ZERO]);
    assert_eq!(w.ch.block_light.len(), 3);
    assert!(w.ch.sky_light.is_none());
    // A lamp in a stone box with a red glass window on +x.
    let lamp = IVec3::new(8, 8, 8);
    for x in 7..=9 {
        for y in 7..=9 {
            for z in 7..=9 {
                w.set(IVec3::new(x, y, z), STONE);
            }
        }
    }
    w.set(lamp, LAMP);
    w.set(IVec3::new(9, 8, 8), RED_GLASS);
    w.light(&[IVec3::ZERO]);
    let outside = IVec3::new(10, 8, 8);
    assert_eq!(w.block(0, outside), 13, "red passes the glass");
    assert_eq!(w.block(1, outside), 0, "green does not");
    assert_eq!(w.block(2, outside), 0, "blue does not");
    assert_eq!(w.block(1, lamp), 15);
}

#[test]
fn a_world_without_fixed_height_lets_the_sky_in_above_loaded_chunks() {
    // Two stacked chunks, nothing loaded above: the top one gets sky.
    let mut w = Small::new(LightConfig::default(), &[IVec3::ZERO, IVec3::new(0, -1, 0)]);
    w.set(IVec3::new(4, 0, 4), STONE);
    w.light(&[IVec3::ZERO, IVec3::new(0, -1, 0)]);
    assert_eq!(w.sky(IVec3::new(8, -10, 8)), 15);
    // Loading a solid chunk above closes the sky: light below is taken back.
    let above = IVec3::new(0, 1, 0);
    w.volume.insert_chunk(above, Chunk::new(w.volume.schema()));
    for x in 0..16 {
        for z in 0..16 {
            w.set(IVec3::new(x, 16, z), STONE);
        }
    }
    let ch = w.ch.clone();
    let stats = w.engine.light_chunks(&mut w.volume, &ch, &Rich, &[above]);
    assert_eq!(w.sky(IVec3::new(8, 20, 8)), 15, "the new chunk is lit");
    assert_eq!(
        w.sky(IVec3::new(8, 15, 8)),
        0,
        "under its stone floor is dark"
    );
    assert_eq!(w.sky(IVec3::new(8, -10, 8)), 0);
    assert!(stats.dirty().contains(&IVec3::ZERO));
}

#[test]
fn sky_can_shine_from_the_side() {
    let config = LightConfig {
        sky: Some(Sky::on(Face::NegX)),
        bounds: Some(Bounds::new(IVec3::splat(0), IVec3::splat(16))),
        ..LightConfig::default()
    };
    let mut w = Small::new(config, &[IVec3::ZERO]);
    w.set(IVec3::new(4, 8, 8), STONE);
    w.light(&[IVec3::ZERO]);
    assert_eq!(
        w.sky(IVec3::new(15, 3, 3)),
        15,
        "light crosses the whole chunk"
    );
    assert_eq!(w.sky(IVec3::new(3, 8, 8)), 15);
    assert_eq!(w.sky(IVec3::new(5, 8, 8)), 14, "shadow east of the stone");
    assert_eq!(w.sky(IVec3::new(15, 8, 8)), 14, "the shadow runs on");
}

#[test]
fn a_planet_is_lit_on_every_side() {
    // A 12-block cube planet centred in a 2x2x2 block of chunks, with the
    // sky all around it; light is bounded to those chunks.
    let center = IVec3::splat(16);
    let config = LightConfig {
        sky: Some(Sky {
            up: Up::Radial { center },
            keeps_full_strength: true,
        }),
        bounds: Some(Bounds::new(IVec3::ZERO, IVec3::splat(32))),
        ..LightConfig::default()
    };
    let chunks: Vec<IVec3> = (0..8)
        .map(|i| IVec3::new(i & 1, (i >> 1) & 1, i >> 2))
        .collect();
    let mut w = Small::new(config, &chunks);
    for x in 10..22 {
        for y in 10..22 {
            for z in 10..22 {
                w.set(IVec3::new(x, y, z), STONE);
            }
        }
    }
    w.light(&chunks);
    // Every face's surface sees the full sky, the core none.
    for face in Face::ALL {
        // The first open cell outside the planet on that side.
        let n = face.normal();
        let above = center + n * 6 + if face.is_positive() { IVec3::ZERO } else { n };
        assert_eq!(w.sky(above), 15, "{face:?} side is sunlit at {above}");
    }
    assert_eq!(w.sky(center), 0, "the core is dark");
    // A shaft dug into the -X side from the outside stays fully lit.
    for x in 10..14 {
        w.edit(IVec3::new(x, 16, 16), AIR);
    }
    assert_eq!(w.sky(IVec3::new(13, 16, 16)), 15, "shaft lit to its floor");
    assert_eq!(w.sky(IVec3::new(14, 16, 16)), 0, "solid beyond the shaft");
}

#[test]
fn light_is_reproducible() {
    let run = || {
        let chunks: Vec<IVec3> = (-1..=1)
            .flat_map(|x| (-1..=1).flat_map(move |z| (0..2).map(move |y| IVec3::new(x, y, z))))
            .collect();
        let mut w = Small::new(
            LightConfig {
                bounds: Some(Bounds::height(0, 32)),
                ..LightConfig::default()
            },
            &chunks,
        );
        for i in 0..200 {
            let p = IVec3::new((i * 7) % 48 - 16, 2 + (i * 5) % 28, (i * 11) % 48 - 16);
            let b = [STONE, TORCH, LEAVES, GLOWSTONE][i as usize % 4];
            w.set(p, b);
        }
        w.light(&chunks);
        for i in 0..50 {
            let p = IVec3::new((i * 13) % 48 - 16, 3 + (i * 3) % 26, (i * 17) % 48 - 16);
            w.edit(p, if i % 3 == 0 { AIR } else { STONE });
        }
        conformance::light_bytes(&w.volume, &w.ch)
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
fn asking_again_finishes_a_cell_whose_neighbor_was_forgotten() {
    let stages = [Stage::new("height", 0), Stage::new("smooth", 1)];
    let mut pipeline = Pipeline::new(Neighborhood::Columns, stages);
    let cell = Cell::column(0, 0);
    let mut data = BTreeMap::new();
    let work = |ctx: &StageCtx<'_, usize>| ctx.stage;
    pipeline.request(cell, usize::MAX);
    pipeline.run_wave(None, &mut data, &work).unwrap();
    pipeline.forget(Cell::column(1, 0));
    pipeline.request(cell, usize::MAX);
    pipeline.run(None, &mut data, &work).unwrap();
    assert!(pipeline.is_complete(cell));
}

#[test]
fn columns_round_trip_through_a_store() {
    let policy = SectionPolicy::new("test", palette(6, BitPacking::NonSpanning));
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
            ch.light.sky_light.unwrap(),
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
        assert_eq!(
            b.get(ch.light.sky_light.unwrap(), quasar_math::UVec3::ZERO),
            15
        );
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
    assert_eq!(
        back[0]
            .1
            .get(ch.light.sky_light.unwrap(), quasar_math::UVec3::ZERO),
        0
    );
    store
        .write("overworld", Cell::column(9, 9), b"QVC1\x05")
        .unwrap();
    assert!(p.load("overworld", Cell::column(9, 9)).is_err());
}
