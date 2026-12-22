//! The blocks, and what this game wants to know about each.
//!
//! `assets/content/base/data/blocks.toml` says how they look, shine and
//! collide; the engine reads that. Its `own` tables are for this game, and
//! are read here.
use quasar_config::content::{ContentError, ContentErrors, ContentRecord, ContentRegistry};
use quasar_config::packs::{Pack, PackStack};
use quasar_math::{Vec2, Vec3};
use quasar_voxel::{BlockCatalog, FaceShape};
use quasar_voxel_mesh::{ModelLibrary, ModelQuad, opaque_table};
use quasar_voxel_world::live::{BlockSet, Tile, TileImage};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The asset folder.
pub fn assets() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")
}

/// The game's own pack, in the asset folder.
pub const BASE: &str = "content/base";

/// Block IDs (indices into [`Content::catalog`]).
#[derive(Clone, Copy, Debug)]
pub struct Blocks {
    pub stone: u16,
    pub dirt: u16,
    pub grass: u16,
    pub sand: u16,
    pub log: u16,
    pub leaves: u16,
    pub glass: u16,
    pub lamp: u16,
    pub planks: u16,
    pub slab: u16,
    /// Glowing crystal ore (emissive mask), seamed through deep stone.
    pub ore: u16,
    /// A small light (emission 14, lets light through); worldgen places none.
    pub torch: u16,
    /// A full light block (emission 15, opaque); worldgen places none.
    pub glowstone: u16,
    /// Showcase blocks: a fluid, coloured lamps, tinted glass and plants.
    pub water: u16,
    pub red_lamp: u16,
    pub green_lamp: u16,
    pub blue_lamp: u16,
    pub rose_glass: u16,
    pub tuft: u16,
    pub flower: u16,
}

/// Pictures (materials) that the far ground and the showcase put on faces
/// themselves.
#[derive(Clone, Copy, Debug, Default)]
pub struct Faces {
    pub stone: u32,
    pub dirt: u32,
    pub grass_top: u32,
    pub grass_side: u32,
    /// Grey, for the showcase's biome colours.
    pub grass_grey: u32,
    pub sand: u32,
    pub log_top: u32,
    pub log_side: u32,
    pub leaves: u32,
    pub water: u32,
    pub water_flow: u32,
}

/// The looks of a plant, picked by place
/// ([`quasar_voxel_mesh::VariantModels`]).
#[derive(Clone, Debug)]
pub struct Plant {
    pub block: u16,
    /// How often, and which model in [`Content::library`].
    pub looks: Vec<(u32, u32)>,
    /// How far from the middle of the cell it may stand.
    pub moves: f32,
}

/// Everything meshing, lighting and collision need about blocks. Shared
/// read-only with meshing jobs.
pub struct Content {
    pub catalog: BlockCatalog,
    pub library: ModelLibrary,
    pub tiles: Vec<Tile>,
    pub blocks: Blocks,
    pub faces: Faces,
    /// Per block ID: fully blocks light and ambient occlusion.
    pub opaque: Vec<bool>,
    /// Per block ID: light emitted (white; the brightest channel of a
    /// coloured light).
    pub emission: Vec<u8>,
    /// Per block ID: extra light attenuation (leaves).
    pub filter: Vec<u8>,
    /// Per block ID: emitted red, green and blue light levels (coloured
    /// light, `--showcase`).
    pub light_colour: Vec<[u8; 3]>,
    /// Per block ID: extra attenuation per red, green and blue channel.
    pub light_filter: Vec<[u8; 3]>,
    /// Per block ID: a fluid, meshed by `FluidExtractor` (no collision).
    pub fluid: Vec<bool>,
    /// Per block ID: a plant of crossed quads (no collision).
    pub plant: Vec<bool>,
    pub plants: Vec<Plant>,
    /// The hotbar of the showcase.
    pub showcase_hotbar: Vec<u16>,
    /// Show off the optional voxel features: coloured light, water, plant
    /// variants and biomes (`--showcase`).
    pub showcase: bool,
    /// Per block ID: collision box height (0 = passable).
    pub collision: Vec<f32>,
    pub hotbar: Vec<u16>,
    /// Per block ID for the sculpted style: `Some(scale)` meshes the block
    /// with bevelled edges ([`quasar_voxel_mesh::BevelExtractor`]), `None`
    /// with the classic per-block models.
    pub bevel: Vec<Option<f32>>,
    /// Mesh with bevelled stone instead of sharp cubes.
    pub sculpted: bool,
}

/// What a block's `own` table says.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Own {
    form: Form,
    smooth: bool,
    /// The picture of a fluid that flows.
    flowing: Option<String>,
    grey_top: Option<String>,
    looks: Vec<Look>,
    moves: f32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Form {
    #[default]
    Cube,
    Fluid,
    Plant,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Look {
    picture: String,
    height: f32,
    often: u32,
}

/// Any record of a table, for reading packs without the engine around.
#[derive(Deserialize)]
struct AnyRecord {
    id: String,
}
impl ContentRecord for AnyRecord {
    fn id(&self) -> &str {
        &self.id
    }
}

/// Two crossed, double-sided quads `height` tall (a plant), textured with
/// `material`.
fn cross_model(material: u32, height: f32) -> Vec<ModelQuad> {
    let (a, b) = (0.15, 0.85);
    let mut quads = Vec::new();
    for [from, to] in [[[a, a], [b, b]], [[a, b], [b, a]]] {
        let p = |x: f32, y: f32, z: f32| Vec3::new(x, y, z);
        let front = [
            p(from[0], 0.0, from[1]),
            p(to[0], 0.0, to[1]),
            p(to[0], height, to[1]),
            p(from[0], height, from[1]),
        ];
        let uv = [
            Vec2::new(0.0, 1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(1.0, 1.0 - height),
            Vec2::new(0.0, 1.0 - height),
        ];
        for (positions, uv) in [
            (front, uv),
            (
                [front[1], front[0], front[3], front[2]],
                [uv[1], uv[0], uv[3], uv[2]],
            ),
        ] {
            quads.push(ModelQuad {
                positions,
                uv,
                cull: None,
                face: None,
                material,
                shade: true,
                tint: u32::MAX,
                colors: None,
                user: 0,
            });
        }
    }
    quads
}

fn wrong(id: &str, message: impl Into<String>) -> ContentErrors {
    ContentErrors(vec![ContentError {
        table: "blocks".into(),
        record: Some(id.into()),
        field: None,
        message: message.into(),
    }])
}

impl Content {
    /// The base content.
    pub fn new() -> Self {
        Self::with_packs(&[]).expect("the game's own content is valid")
    }

    /// The base content with data packs layered on top (lowest priority
    /// first). Blocks keep their numeric IDs unless a pack removes one.
    pub fn with_packs(packs: &[PathBuf]) -> Result<Self, ContentErrors> {
        let mut registry = ContentRegistry::new();
        registry
            .register::<AnyRecord>("blocks")
            .register::<AnyRecord>("kinds");
        let mut stack = PackStack::new();
        stack.push(Pack::dir(assets().join(BASE)).with_place(BASE));
        for pack in packs {
            stack.push(Pack::dir(pack).with_place(pack.to_string_lossy()));
        }
        let load = stack.load(&registry)?;
        Self::of(&load.records["blocks"], |tag| load.tag("blocks", tag))
    }

    /// The content that the engine has loaded.
    pub fn from_engine(content: &quasar_systems::content::Content) -> Result<Self, ContentErrors> {
        let ids = content.ids("blocks").iter();
        let records: Vec<Value> = ids
            .filter_map(|id| content.record("blocks", id).cloned())
            .collect();
        Self::of(&records, |tag| content.tag("blocks", tag))
    }

    /// The table of blocks, and its tags.
    fn of<'a>(
        records: &[Value],
        tag: impl Fn(&str) -> &'a [String],
    ) -> Result<Self, ContentErrors> {
        let mut read = BlockSet::new();
        let mut catalog = BlockCatalog::new();
        let mut library = ModelLibrary::new();
        let mut plants = Vec::new();
        let mut faces = Faces::default();
        // Block 0 is air.
        let (mut fluid, mut plant, mut bevel) = (vec![false], vec![false], vec![None]);
        for record in records {
            let id = record["id"].as_str().unwrap_or_default();
            let block = read.add_record(record).map_err(|e| wrong(id, e))?;
            let own = record
                .get("own")
                .map_or(Ok(Own::default()), Own::deserialize);
            let own = own.map_err(|e| wrong(id, format!("own: {e}")))?;
            let mut def = read.catalog.get(block).expect("just added").clone();
            if own.form != Form::Cube {
                // Drawn by the fluid mesher or as crossed quads, and walked
                // through.
                def.faces = [FaceShape::None; 6];
                def.opaque = false;
                def.full_cube = false;
                def.collision = false;
            }
            let mut picture = |file: &str, cutout: bool| {
                read.tile(Tile {
                    cutout,
                    ..Tile::new(TileImage::File(file.into()))
                })
            };
            if own.form == Form::Plant {
                let looks: Vec<(u32, u32)> = own
                    .looks
                    .iter()
                    .map(|look| {
                        let material = picture(&look.picture, true);
                        (look.often, library.add(cross_model(material, look.height)))
                    })
                    .collect();
                let first = looks.first();
                def.model = first.ok_or_else(|| wrong(id, "a plant needs `looks`"))?.1;
                plants.push(Plant {
                    block,
                    looks,
                    moves: own.moves,
                });
            }
            if let Some(file) = &own.flowing {
                faces.water_flow = picture(file, false);
            }
            if let Some(file) = &own.grey_top {
                faces.grass_grey = picture(file, false);
            }
            fluid.push(own.form == Form::Fluid);
            plant.push(own.form == Form::Plant);
            bevel.push(own.smooth.then_some(1.0));
            catalog.add(def);
        }
        let need = |id: &str| {
            let block = catalog.find(id);
            block.ok_or_else(|| wrong(id, "the game needs this block"))
        };
        let blocks = Blocks {
            stone: need("stone")?,
            dirt: need("dirt")?,
            grass: need("grass")?,
            sand: need("sand")?,
            log: need("log")?,
            leaves: need("leaves")?,
            glass: need("glass")?,
            lamp: need("lamp")?,
            planks: need("planks")?,
            slab: need("slab")?,
            ore: need("ore")?,
            torch: need("torch")?,
            glowstone: need("glowstone")?,
            water: need("water")?,
            red_lamp: need("red_lamp")?,
            green_lamp: need("green_lamp")?,
            blue_lamp: need("blue_lamp")?,
            rose_glass: need("rose_glass")?,
            tuft: need("tuft")?,
            flower: need("flower")?,
        };
        let materials = |block: u16| catalog.get(block).expect("found").materials;
        let ([_, _, _, top, side, _], log) = (materials(blocks.grass), materials(blocks.log));
        let faces = Faces {
            stone: materials(blocks.stone)[0],
            dirt: materials(blocks.dirt)[0],
            grass_top: top,
            grass_side: side,
            sand: materials(blocks.sand)[0],
            log_top: log[3],
            log_side: log[0],
            leaves: materials(blocks.leaves)[0],
            water: materials(blocks.water)[0],
            ..faces
        };
        let all = || 0..read.len() as u16;
        let light_filter: Vec<_> = all().map(|b| read.dims_of(b)).collect();
        let tagged = |name: &str| tag(name).iter().filter_map(|id| catalog.find(id)).collect();
        Ok(Self {
            opaque: opaque_table(&catalog),
            emission: catalog.defs().iter().map(|d| d.emission).collect(),
            collision: catalog
                .defs()
                .iter()
                .map(|d| if d.collision { d.bounds[1][1] } else { 0.0 })
                .collect(),
            light_colour: all().map(|b| read.light_of(b)).collect(),
            // White light passes as well as the clearest channel lets it.
            filter: light_filter
                .iter()
                .map(|f| f.iter().copied().min().unwrap_or(0))
                .collect(),
            light_filter,
            hotbar: tagged("hotbar"),
            showcase_hotbar: tagged("showcase_hotbar"),
            tiles: read.tiles,
            library,
            blocks,
            faces,
            bevel,
            catalog,
            sculpted: false,
            fluid,
            plant,
            plants,
            showcase: false,
        })
    }

    /// In the look of `other`: the showcase and the sculpted style.
    pub fn like(self, other: &Self) -> Self {
        Self {
            sculpted: other.sculpted,
            ..self.with_showcase(other.showcase)
        }
    }

    /// This content with the showcase on or off: coloured light, water,
    /// plant variants and biomes, and the showcase hotbar.
    pub fn with_showcase(mut self, showcase: bool) -> Self {
        self.showcase = showcase;
        if showcase && !self.showcase_hotbar.is_empty() {
            self.hotbar = self.showcase_hotbar.clone();
        }
        self
    }

    /// The base content with the data pack directories `packs` (lowest
    /// first), in the classic or sculpted style.
    pub fn from_settings(packs: &[PathBuf], sculpted: bool) -> Result<Self, ContentErrors> {
        Ok(Self {
            sculpted,
            ..Self::with_packs(packs)?
        })
    }

    /// The same content meshed in the sculpted style.
    pub fn sculpted() -> Self {
        Self {
            sculpted: true,
            ..Self::new()
        }
    }

    /// The blocks as the engine's block worlds take them.
    pub fn block_set(&self) -> BlockSet {
        let (catalog, library) = (self.catalog.clone(), self.library.clone());
        let mut set = BlockSet::from_parts(catalog, library, self.tiles.clone());
        for block in 0..set.len() {
            let (light, dims) = if self.showcase {
                (self.light_colour[block], self.light_filter[block])
            } else {
                ([self.emission[block]; 3], [self.filter[block]; 3])
            };
            set.set_light(block as u16, light, dims);
        }
        set
    }

    pub fn name(&self, id: u16) -> &str {
        self.catalog.get(id).map_or("?", |d| d.name.as_str())
    }
}

impl Default for Content {
    fn default() -> Self {
        Self::new()
    }
}

/// Light properties of this content for `quasar-voxel-world`'s light engine
/// and conformance kit: opaque blocks stop light, cutout blocks (leaves) dim
/// it by their filter, everything else lets light through. The world lights
/// itself with its own rules over `quasar-voxel`'s propagator (`world.rs`).
impl quasar_voxel_world::LightProperties for Content {
    fn opacity(&self, block: u32, _: quasar_voxel_world::LightKind) -> u8 {
        let b = block as usize;
        if self.opaque.get(b).copied().unwrap_or(false) {
            u8::MAX
        } else {
            self.filter.get(b).copied().unwrap_or(0)
        }
    }

    fn emission(&self, block: u32, _: usize) -> u8 {
        self.emission.get(block as usize).copied().unwrap_or(0)
    }
}
