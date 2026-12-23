//! Fluid surfaces: pools, slopes, columns and culling.
use quasar_math::IVec3;
use quasar_voxel::{AIR, ChannelId, Cube16, Layer, Schema, Snapshot, StorageKind, Volume};
use quasar_voxel_mesh::*;

const WATER: u8 = 1;
const STONE: u16 = 1;

struct World {
    volume: Volume<Cube16>,
    block: ChannelId<u16>,
    kind: ChannelId<u8>,
    level: ChannelId<u8>,
}

fn world() -> World {
    let mut schema = Schema::new();
    let block = schema.channel("block", StorageKind::Paletted, AIR);
    let kind = schema.channel("fluid", StorageKind::Paletted, 0u8);
    let level = schema.channel("fluid_level", StorageKind::Paletted, 0u8);
    World {
        volume: Volume::new(schema),
        block,
        kind,
        level,
    }
}

impl World {
    fn water(&mut self, p: IVec3, level: u8) {
        self.volume.set(self.kind, p, WATER);
        self.volume.set(self.level, p, level);
    }
    fn mesh(&self) -> Vec<Quad> {
        let mut kind = Snapshot::new();
        let mut level = Snapshot::new();
        let mut blocks = Snapshot::new();
        self.volume.snapshot(self.kind, IVec3::ZERO, 1, &mut kind);
        self.volume.snapshot(self.level, IVec3::ZERO, 1, &mut level);
        self.volume
            .snapshot(self.block, IVec3::ZERO, 1, &mut blocks);
        let styles = [
            None,
            Some(FluidStyle {
                still: 10,
                flowing: 11,
                side: 12,
                layer: Layer::Translucent,
            }),
        ];
        let mut out = MeshBuffers::new();
        FluidExtractor::default().extract(
            FluidInput {
                kind: &kind,
                level: &level,
                blocks: &blocks,
                opaque: &[false, true],
                block_light: None,
                sky_light: None,
            },
            &styles,
            &mut out,
        );
        out.layer(Layer::Translucent)
            .map(|l| l.quads.clone())
            .unwrap_or_default()
    }
}

fn tops(quads: &[Quad]) -> Vec<&Quad> {
    quads.iter().filter(|q| q.normal.y > 0.3).collect()
}

#[test]
fn a_pool_is_flat_and_still() {
    let mut w = world();
    for x in 4..8 {
        for z in 4..8 {
            w.water(IVec3::new(x, 5, z), 8);
            // Banked by stone on every side and below.
            w.volume.set(w.block, IVec3::new(x, 4, z), STONE);
        }
    }
    for i in 3..9 {
        for p in [
            IVec3::new(3, 5, i),
            IVec3::new(8, 5, i),
            IVec3::new(i, 5, 3),
            IVec3::new(i, 5, 8),
        ] {
            w.volume.set(w.block, p, STONE);
        }
    }
    let quads = w.mesh();
    let tops = tops(&quads);
    assert_eq!(tops.len(), 16);
    for q in &tops {
        assert_eq!(q.material, 10, "still");
        assert_eq!(q.face, Some(quasar_voxel::Face::PosY));
        // Corners against the bank average with nothing (stone is skipped).
        assert!(
            q.positions.iter().all(|p| (p.y - 5.875).abs() < 1e-5),
            "{q:?}"
        );
    }
    assert_eq!(
        quads.len(),
        16,
        "no sides against stone or water, no bottom on stone"
    );
}

#[test]
fn a_spreading_flow_slopes_downhill() {
    let mut w = world();
    for (x, level) in [(4, 8), (5, 6), (6, 4), (7, 2)] {
        w.water(IVec3::new(x, 5, 5), level);
    }
    let quads = w.mesh();
    let tops = tops(&quads);
    assert_eq!(tops.len(), 4);
    for q in &tops {
        assert_eq!(q.material, 11, "flowing");
    }
    // The surface falls towards +x: each top's east corners are lower.
    let top = tops
        .iter()
        .find(|q| q.positions.iter().all(|p| p.x >= 5.0 && p.x <= 6.0))
        .unwrap();
    let height = |x: f32| {
        top.positions
            .iter()
            .filter(|p| p.x == x)
            .map(|p| p.y)
            .fold(0f32, f32::max)
    };
    assert!(height(5.0) > height(6.0));
    // The thin edge has open sides.
    assert!(
        quads
            .iter()
            .any(|q| q.normal.x > 0.9 && q.positions.iter().all(|p| p.x == 8.0))
    );
}

#[test]
fn a_column_joins_at_full_height() {
    let mut w = world();
    w.water(IVec3::new(5, 5, 5), 8);
    w.water(IVec3::new(5, 6, 5), 8);
    let quads = w.mesh();
    // Only the upper cell has a top; the lower cell's sides reach y = 6.
    assert_eq!(tops(&quads).len(), 1);
    let side = quads
        .iter()
        .find(|q| q.normal.x < -0.9 && q.positions.iter().any(|p| p.y == 5.0))
        .unwrap();
    assert!(side.positions.iter().any(|p| (p.y - 6.0).abs() < 1e-5));
    assert_eq!(
        quads.iter().filter(|q| q.normal.y < -0.9).count(),
        1,
        "one bottom"
    );
}

/// A model that reads its neighbour: one translucent top quad carrying the
/// block above as its payload and a colour per corner.
struct Weed;
impl ModelSource for Weed {
    fn quads(&self, _: u16, _: quasar_voxel::Orientation, _: &mut Vec<ModelQuad>) {
        unreachable!("the extractor asks quads_in");
    }
    fn quads_in(&self, cell: &CellContext<'_>, out: &mut Vec<ModelQuad>) {
        let mut q = cube_quad(quasar_voxel::Face::PosY, 5);
        q.cull = None;
        q.user = u64::from(cell.block_at(IVec3::Y)) << 32 | 0xfeed;
        q.colors = Some([0xff0000ff, 0xff00ff00, 0xffff0000, cell.position.x as u32]);
        out.push(q);
    }
}

struct Never;
impl FacePolicy for Never {
    fn hidden(&self, _: CellInfo, _: CellInfo, _: quasar_voxel::Face) -> bool {
        false
    }
}

#[test]
fn fluid_faces_interleave_with_models_in_one_walk() {
    let mut w = world();
    w.volume.set(w.block, IVec3::new(4, 5, 4), 2);
    w.volume.set(w.block, IVec3::new(7, 5, 4), 2);
    w.volume.set(w.block, IVec3::new(7, 6, 4), STONE);
    for x in 5..7 {
        w.water(IVec3::new(x, 5, 4), 8);
    }
    let alone = w.mesh();
    let mut kind = Snapshot::new();
    let mut level = Snapshot::new();
    let mut blocks = Snapshot::new();
    w.volume.snapshot(w.kind, IVec3::ZERO, 1, &mut kind);
    w.volume.snapshot(w.level, IVec3::ZERO, 1, &mut level);
    w.volume.snapshot(w.block, IVec3::ZERO, 1, &mut blocks);
    let styles = [
        None,
        Some(FluidStyle {
            still: 10,
            flowing: 11,
            side: 12,
            layer: Layer::Translucent,
        }),
    ];
    let opaque = [false, true, false];
    let mut fluids = FluidCells::new(
        FluidExtractor::default(),
        FluidInput {
            kind: &kind,
            level: &level,
            blocks: &blocks,
            opaque: &opaque,
            block_light: None,
            sky_light: None,
        },
        &styles,
    );
    struct Translucent;
    impl LayerRouter for Translucent {
        fn layer(&self, _: u16, _: &ModelQuad) -> Layer {
            Layer::Translucent
        }
    }
    let mut out = MeshBuffers::new();
    let stats = CulledModelExtractor::default().extract_with(
        CulledInput {
            blocks: &blocks,
            orientation: None,
            block_light: None,
            sky_light: None,
            colour_light: None,
            opaque: &opaque,
        },
        &Weed,
        &Never,
        &VertexShade::default(),
        &Translucent,
        |b| b == 2,
        &mut fluids,
        &mut out,
    );
    let quads = &out.layer(Layer::Translucent).unwrap().quads;
    assert_eq!(stats.quads, quads.len());
    assert_eq!(quads.len(), alone.len() + 2);
    // Walk order: each quad's cell x never goes back.
    let xs: Vec<f32> = quads
        .iter()
        .map(|q| q.positions.iter().map(|p| p.x).fold(f32::MAX, f32::min))
        .collect();
    assert!(xs.windows(2).all(|w| w[0] <= w[1] + 1.0), "{xs:?}");
    assert_eq!(quads.first().unwrap().material, 5);
    assert_eq!(quads.last().unwrap().material, 5);
    // The fluid quads are exactly what the fluid extractor makes alone.
    let water: Vec<String> = quads
        .iter()
        .filter(|q| q.material != 5)
        .map(|q| format!("{q:?}"))
        .collect();
    let expected: Vec<String> = alone.iter().map(|q| format!("{q:?}")).collect();
    assert_eq!(water, expected);
    // Neighbour-aware payload and per-vertex colour reach the output.
    assert_eq!(quads[0].user, 0xfeed);
    assert_eq!(quads.last().unwrap().user, u64::from(STONE) << 32 | 0xfeed);
    assert_eq!(quads[0].colors.unwrap()[3], 4);
    assert_eq!(quads.last().unwrap().colors.unwrap()[3], 7);
}

#[test]
fn texture_coordinates_survive_the_vertex_format_whichever_way_it_flows() {
    let mut w = world();
    // High in the middle, so that the four around it flow to the corners too.
    for (x, z) in [(4, 4), (4, 6), (6, 4), (6, 6)] {
        w.water(IVec3::new(x, 5, z), 1);
    }
    for (x, z) in [(5, 4), (4, 5), (5, 6), (6, 5)] {
        w.water(IVec3::new(x, 5, z), 4);
    }
    w.water(IVec3::new(5, 5, 5), 8);
    let quads = w.mesh();
    let turned = |q: &&Quad| q.material == 11 && q.uv.iter().any(|uv| uv.x.fract() != 0.0);
    assert!(quads.iter().any(|q| turned(&q)));
    for q in &quads {
        for (vertex, uv) in ModelVertex::quad(q).iter().zip(q.uv) {
            assert!((vertex.decode().2 - uv).length() < 1e-3, "{uv} in {q:?}");
        }
    }
}
