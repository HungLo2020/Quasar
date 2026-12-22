//! Block definitions, procedural textures and per-block tables.
use quasar_math::{Vec2, Vec3};
use quasar_voxel::{BlockCatalog, BlockDef, FaceShape, Layer};
use quasar_voxel_mesh::{ModelLibrary, ModelQuad, opaque_table};
use quasar_voxel_world::live::{BlockSet, Tile, TileImage};

/// Texture tile edge in texels.
pub const TILE: u32 = 16;

pub mod tex {
    pub const STONE: u32 = 0;
    pub const DIRT: u32 = 1;
    pub const GRASS_TOP: u32 = 2;
    pub const GRASS_SIDE: u32 = 3;
    pub const GLASS: u32 = 4;
    pub const LEAVES: u32 = 5;
    pub const LAMP: u32 = 6;
    pub const PLANKS: u32 = 7;
    pub const SAND: u32 = 8;
    pub const LOG_SIDE: u32 = 9;
    pub const LOG_TOP: u32 = 10;
    /// Stone with crystal flecks, and the mask of the flecks that glow.
    pub const ORE: u32 = 11;
    pub const ORE_GLOW: u32 = 12;
    /// Showcase tiles (`--showcase`).
    pub const WATER: u32 = 13;
    pub const WATER_FLOW: u32 = 14;
    pub const LAMP_RED: u32 = 15;
    pub const LAMP_GREEN: u32 = 16;
    pub const LAMP_BLUE: u32 = 17;
    pub const ROSE_GLASS: u32 = 18;
    pub const TUFT: u32 = 19;
    pub const TUFT_TALL: u32 = 20;
    pub const FLOWER_RED: u32 = 21;
    pub const FLOWER_YELLOW: u32 = 22;
    pub const FLOWER_BLUE: u32 = 23;
    /// Grey grass for the showcase's biome tints.
    pub const GRASS_GREY: u32 = 24;
    pub const COUNT: u32 = 25;
}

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

/// Plant models in [`Content::library`], picked per position by
/// [`quasar_voxel_mesh::VariantModels`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PlantModels {
    pub tuft_short: u32,
    pub tuft_tall: u32,
    pub flower_red: u32,
    pub flower_yellow: u32,
    pub flower_blue: u32,
}

/// Everything meshing, lighting and collision need about blocks. Shared
/// read-only with meshing jobs.
pub struct Content {
    pub catalog: BlockCatalog,
    pub library: ModelLibrary,
    pub blocks: Blocks,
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
    pub plants: PlantModels,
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

/// One block record of the `blocks` content table.
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockRecord {
    pub id: String,
    /// Display name (defaults to the id).
    #[serde(default)]
    pub name: Option<String>,
    /// One tile for every face.
    #[serde(default)]
    pub texture: Option<String>,
    #[serde(default)]
    pub side: Option<String>,
    #[serde(default)]
    pub top: Option<String>,
    #[serde(default)]
    pub bottom: Option<String>,
    /// `solid` (default), `cutout` or `translucent`.
    #[serde(default)]
    pub layer: Option<String>,
    #[serde(default)]
    pub emission: u8,
    /// Partial height (a slab is 0.5).
    #[serde(default)]
    pub height: Option<f32>,
    /// Box `[[min], [max]]` in block space.
    #[serde(default)]
    pub bounds: Option<[[f32; 3]; 2]>,
    /// Coloured light: red, green and blue levels (instead of `emission`).
    #[serde(default)]
    pub light: Option<[u8; 3]>,
    /// Extra light lost per red, green and blue channel passing through.
    #[serde(default)]
    pub filter: Option<[u8; 3]>,
    /// `cube` (default), `fluid` or `plant`.
    #[serde(default)]
    pub form: Option<String>,
}

/// Texture tiles by name.
pub fn texture_index(name: &str) -> Option<u32> {
    Some(match name {
        "stone" => tex::STONE,
        "dirt" => tex::DIRT,
        "grass_top" => tex::GRASS_TOP,
        "grass_side" => tex::GRASS_SIDE,
        "glass" => tex::GLASS,
        "leaves" => tex::LEAVES,
        "lamp" => tex::LAMP,
        "planks" => tex::PLANKS,
        "sand" => tex::SAND,
        "log_side" => tex::LOG_SIDE,
        "log_top" => tex::LOG_TOP,
        "ore" => tex::ORE,
        "ore_glow" => tex::ORE_GLOW,
        "water" => tex::WATER,
        "lamp_red" => tex::LAMP_RED,
        "lamp_green" => tex::LAMP_GREEN,
        "lamp_blue" => tex::LAMP_BLUE,
        "rose_glass" => tex::ROSE_GLASS,
        "tuft" => tex::TUFT,
        "flower_red" => tex::FLOWER_RED,
        _ => return None,
    })
}

impl quasar_config::content::ContentRecord for BlockRecord {
    fn id(&self) -> &str {
        &self.id
    }
    fn validate(&self, v: &mut quasar_config::content::Validator) {
        v.non_empty("id", &self.id);
        v.range("emission", self.emission, 0, 15);
        for (field, values) in [("light", &self.light), ("filter", &self.filter)] {
            if let Some(values) = values {
                v.check(
                    values.iter().all(|&l| l <= 15),
                    field,
                    "levels must be in 0..=15",
                );
            }
        }
        v.check(
            !(self.light.is_some() && self.emission > 0),
            "light",
            "give `emission` or `light`, not both",
        );
        if let Some(form) = &self.form {
            v.check(
                matches!(form.as_str(), "cube" | "fluid" | "plant"),
                "form",
                format!("unknown form `{form}`"),
            );
        }
        let faces = [&self.side, &self.top, &self.bottom];
        v.check(
            self.texture.is_some() != faces.iter().any(|f| f.is_some()),
            "texture",
            "give either `texture` or `side`/`top`/`bottom`",
        );
        for (field, tile) in [
            ("texture", &self.texture),
            ("side", &self.side),
            ("top", &self.top),
            ("bottom", &self.bottom),
        ] {
            if let Some(t) = tile {
                v.check(
                    texture_index(t).is_some(),
                    field,
                    format!("unknown texture `{t}`"),
                );
            }
        }
        if let Some(layer) = &self.layer {
            v.check(
                matches!(layer.as_str(), "solid" | "cutout" | "translucent"),
                "layer",
                format!("unknown layer `{layer}`"),
            );
        }
        if let Some(h) = self.height {
            v.check(h > 0.0 && h <= 1.0, "height", "must be in (0, 1]");
        }
        v.check(
            !(self.height.is_some() && self.bounds.is_some()),
            "bounds",
            "give `height` or `bounds`, not both",
        );
    }
}

impl BlockRecord {
    fn def(&self) -> BlockDef {
        let tile = |t: &Option<String>| t.as_deref().and_then(texture_index);
        let name = self.name.as_deref().unwrap_or(&self.id);
        let mut def = match tile(&self.texture) {
            Some(t) => BlockDef::cube(name, t),
            None => {
                let (s, top, bottom) = (
                    tile(&self.side).unwrap_or(0),
                    tile(&self.top).unwrap_or(0),
                    tile(&self.bottom).unwrap_or(0),
                );
                BlockDef::cube(name, s).with_materials([s, s, bottom, top, s, s])
            }
        };
        match self.layer.as_deref() {
            Some("cutout") => def = def.with_layer(Layer::Cutout),
            Some("translucent") => def = def.with_layer(Layer::Translucent),
            _ => {}
        }
        if let Some(h) = self.height {
            def = def.with_height(h);
        }
        if let Some([min, max]) = self.bounds {
            def = def.with_bounds(min, max);
        }
        let emission = self
            .light
            .map_or(self.emission, |l| l.into_iter().max().unwrap_or(0));
        if emission > 0 {
            def = def.with_emission(emission);
        }
        if matches!(self.form.as_deref(), Some("fluid" | "plant")) {
            // Drawn by the fluid mesher or as crossed quads, and walked through.
            def.faces = [FaceShape::None; 6];
            def.opaque = false;
            def.full_cube = false;
            def.collision = false;
        }
        def
    }
}

/// The base content pack, embedded so the game runs without files.
pub fn base_pack() -> quasar_config::packs::Pack {
    quasar_config::packs::Pack::new("base")
        .with_file("pack.toml", include_str!("../content/base/pack.toml"))
        .with_file(
            "data/blocks.toml",
            include_str!("../content/base/data/blocks.toml"),
        )
        .with_file(
            "tags/blocks/hotbar.toml",
            include_str!("../content/base/tags/blocks/hotbar.toml"),
        )
        .with_file(
            "tags/blocks/sculpted.toml",
            include_str!("../content/base/tags/blocks/sculpted.toml"),
        )
        .with_file(
            "tags/blocks/showcase_hotbar.toml",
            include_str!("../content/base/tags/blocks/showcase_hotbar.toml"),
        )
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

impl Content {
    /// The base content.
    pub fn new() -> Self {
        Self::with_packs(Vec::new()).expect("the embedded base content is valid")
    }

    /// The base content with data packs layered on top (lowest priority
    /// first). Blocks keep their numeric IDs unless a pack removes one.
    pub fn with_packs(
        packs: Vec<quasar_config::packs::Pack>,
    ) -> Result<Self, quasar_config::content::ContentErrors> {
        use quasar_config::content::{ContentError, ContentErrors, ContentRegistry};
        let mut registry = ContentRegistry::new();
        registry.register::<BlockRecord>("blocks");
        let mut stack = quasar_config::packs::PackStack::new();
        stack.push(base_pack());
        for pack in packs {
            stack.push(pack);
        }
        let load = stack.load(&registry)?;
        let snapshot = registry.snapshot();
        let table = snapshot
            .table::<BlockRecord>("blocks")
            .expect("blocks table loaded");
        let ids = &load.ids["blocks"];
        let mut library = ModelLibrary::new();
        let plants = PlantModels {
            tuft_short: library.add(cross_model(tex::TUFT, 0.5)),
            tuft_tall: library.add(cross_model(tex::TUFT_TALL, 0.9)),
            flower_red: library.add(cross_model(tex::FLOWER_RED, 0.7)),
            flower_yellow: library.add(cross_model(tex::FLOWER_YELLOW, 0.6)),
            flower_blue: library.add(cross_model(tex::FLOWER_BLUE, 0.75)),
        };
        let mut catalog = BlockCatalog::new();
        for id in ids.ids() {
            let record = table.get(id).expect("merged record");
            let mut def = record.def();
            if record.form.as_deref() == Some("plant") {
                // A plant's own model is its first variant; the showcase
                // picks among the others by position.
                def.model = match id.as_str() {
                    "flower" => plants.flower_red,
                    _ => plants.tuft_short,
                };
            }
            catalog.add(def);
        }
        let need = |id: &str| -> Result<u16, ContentErrors> {
            ids.number(id).map(|n| n as u16 + 1).ok_or_else(|| {
                ContentErrors(vec![ContentError {
                    table: "blocks".into(),
                    record: Some(id.into()),
                    field: None,
                    message: "the game needs this block".into(),
                }])
            })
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

        let opaque = opaque_table(&catalog);
        let emission = catalog.defs().iter().map(|d| d.emission).collect();
        let collision = catalog
            .defs()
            .iter()
            .map(|d| if d.collision { d.bounds[1][1] } else { 0.0 })
            .collect();
        // Records by block ID (block 0 is air).
        let records: Vec<Option<&BlockRecord>> = std::iter::once(None)
            .chain(ids.ids().iter().map(|id| table.get(id)))
            .collect();
        let light_colour = catalog
            .defs()
            .iter()
            .zip(&records)
            .map(|(d, r)| r.and_then(|r| r.light).unwrap_or([d.emission; 3]))
            .collect();
        let light_filter = catalog
            .defs()
            .iter()
            .zip(&records)
            .map(|(d, r)| {
                let base = u8::from(d.layer == Layer::Cutout);
                r.and_then(|r| r.filter)
                    .map_or([base; 3], |f| f.map(|c| c + base))
            })
            .collect::<Vec<[u8; 3]>>();
        // White light passes as well as the clearest channel lets it.
        let filter = light_filter
            .iter()
            .map(|f| f.iter().copied().min().unwrap_or(0))
            .collect();
        let form = |name: &str| -> Vec<bool> {
            records
                .iter()
                .map(|r| r.and_then(|r| r.form.as_deref()) == Some(name))
                .collect()
        };
        let (fluid, plant) = (form("fluid"), form("plant"));
        // Block 0 is air; registry record `n` is block `n + 1`.
        let bevel = std::iter::once(None)
            .chain(
                ids.ids()
                    .iter()
                    .map(|id| load.has_tag("blocks", "sculpted", id).then_some(1.0)),
            )
            .collect();
        let tagged = |tag: &str| -> Vec<u16> {
            load.tag("blocks", tag)
                .iter()
                .filter_map(|id| ids.number(id).map(|n| n as u16 + 1))
                .collect()
        };
        let hotbar = tagged("hotbar");
        let showcase_hotbar = tagged("showcase_hotbar");
        Ok(Self {
            library,
            blocks,
            opaque,
            emission,
            filter,
            collision,
            hotbar,
            bevel,
            catalog,
            sculpted: false,
            light_colour,
            light_filter,
            fluid,
            plant,
            plants,
            showcase_hotbar,
            showcase: false,
        })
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
    pub fn from_settings(
        packs: &[std::path::PathBuf],
        sculpted: bool,
    ) -> Result<Self, quasar_config::content::ContentErrors> {
        let packs = packs.iter().map(quasar_config::packs::Pack::dir).collect();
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
        let tiles = texture_layers()
            .iter()
            .zip(0..)
            .map(|(pixels, layer)| Tile {
                cutout: matches!(
                    layer,
                    tex::LEAVES
                        | tex::TUFT
                        | tex::TUFT_TALL
                        | tex::FLOWER_RED
                        | tex::FLOWER_YELLOW
                        | tex::FLOWER_BLUE
                ),
                glow: match layer {
                    tex::LAMP => [0.55, 0.42, 0.2],
                    tex::LAMP_RED => [0.7, 0.12, 0.08],
                    tex::LAMP_GREEN => [0.12, 0.6, 0.16],
                    tex::LAMP_BLUE => [0.1, 0.25, 0.75],
                    tex::ORE => [0.25, 0.9, 0.75],
                    _ => [0.0; 3],
                },
                // Only the crystal flecks glow.
                glow_mask: (layer == tex::ORE).then(|| {
                    TileImage::Pixels(texture_layers().swap_remove(tex::ORE_GLOW as usize))
                }),
                ..Tile::new(TileImage::Pixels(pixels.clone()))
            })
            .collect();
        let mut set = BlockSet::from_parts(self.catalog.clone(), self.library.clone(), tiles);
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

fn hash(x: u32, y: u32, salt: u32) -> u32 {
    let mut h =
        x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca77) ^ salt.wrapping_mul(0xc2b2_ae3d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h
}

/// Crystal flecks of the ore texture (and its glow mask).
fn crystal_fleck(x: u32, y: u32) -> bool {
    let (cx, cy) = (x / 4, y / 4);
    let seed = hash(cx, cy, 41);
    let (fx, fy) = (cx * 4 + seed % 3, cy * 4 + (seed >> 8) % 3);
    !seed.is_multiple_of(3) && (x == fx || x == fx + 1) && (y == fy || y == fy + 1)
}

/// Procedural sRGB RGBA8 texture layers, one per [`tex`] constant.
pub fn texture_layers() -> Vec<Vec<u8>> {
    (0..tex::COUNT)
        .map(|layer| {
            let mut pixels = Vec::with_capacity((TILE * TILE * 4) as usize);
            for y in 0..TILE {
                for x in 0..TILE {
                    let n = (hash(x, y, layer) & 0xff) as f32 / 255.0;
                    let jitter = |c: [f32; 3], amount: f32| {
                        c.map(|v| (v * (1.0 - amount + 2.0 * amount * n)).clamp(0.0, 1.0))
                    };
                    let (rgb, alpha) = match layer {
                        tex::STONE => (jitter([0.50, 0.50, 0.52], 0.18), 1.0),
                        tex::DIRT => (jitter([0.45, 0.31, 0.20], 0.2), 1.0),
                        tex::GRASS_TOP => (jitter([0.33, 0.62, 0.22], 0.18), 1.0),
                        tex::GRASS_SIDE => {
                            let edge = 3 + (hash(x, 0, 99) % 3);
                            if y < edge {
                                (jitter([0.33, 0.62, 0.22], 0.18), 1.0)
                            } else {
                                (jitter([0.45, 0.31, 0.20], 0.2), 1.0)
                            }
                        }
                        tex::GLASS => {
                            let frame = x == 0 || y == 0 || x == TILE - 1 || y == TILE - 1;
                            if frame {
                                ([0.85, 0.92, 0.95], 0.9)
                            } else {
                                ([0.70, 0.85, 0.95], 0.22)
                            }
                        }
                        tex::LEAVES => {
                            if hash(x, y, 7).is_multiple_of(5) {
                                ([0.0; 3], 0.0)
                            } else {
                                (jitter([0.22, 0.48, 0.16], 0.3), 1.0)
                            }
                        }
                        tex::LAMP => {
                            let border = x < 2 || y < 2 || x >= TILE - 2 || y >= TILE - 2;
                            if border {
                                ([0.55, 0.42, 0.25], 1.0)
                            } else {
                                (jitter([1.0, 0.86, 0.52], 0.08), 1.0)
                            }
                        }
                        tex::PLANKS => {
                            let seam = y % 4 == 3 || (x + (y / 4) * 5) % 16 == 0;
                            if seam {
                                ([0.42, 0.30, 0.17], 1.0)
                            } else {
                                (jitter([0.70, 0.53, 0.32], 0.1), 1.0)
                            }
                        }
                        tex::SAND => (jitter([0.86, 0.80, 0.58], 0.08), 1.0),
                        tex::ORE | tex::ORE_GLOW => {
                            let fleck = crystal_fleck(x, y);
                            match (layer, fleck) {
                                (tex::ORE, true) => ([0.55, 0.95, 0.88], 1.0),
                                (tex::ORE, false) => (jitter([0.46, 0.46, 0.50], 0.18), 1.0),
                                (_, true) => ([1.0, 1.0, 1.0], 1.0),
                                (_, false) => ([0.0, 0.0, 0.0], 1.0),
                            }
                        }
                        tex::LOG_SIDE => {
                            let stripe = (x + hash(0, y, 5) % 2).is_multiple_of(4);
                            if stripe {
                                ([0.30, 0.21, 0.12], 1.0)
                            } else {
                                (jitter([0.42, 0.30, 0.18], 0.1), 1.0)
                            }
                        }
                        tex::WATER => (jitter([0.16, 0.36, 0.66], 0.06), 0.72),
                        tex::WATER_FLOW => {
                            // Streaks along v: the mesher turns them downhill.
                            let streak = (x + hash(0, y / 3, 17) % 4).is_multiple_of(5);
                            let c = if streak {
                                [0.42, 0.62, 0.86]
                            } else {
                                [0.18, 0.40, 0.70]
                            };
                            (jitter(c, 0.05), 0.75)
                        }
                        tex::LAMP_RED | tex::LAMP_GREEN | tex::LAMP_BLUE => {
                            let glow = match layer {
                                tex::LAMP_RED => [1.0, 0.36, 0.30],
                                tex::LAMP_GREEN => [0.45, 1.0, 0.50],
                                _ => [0.40, 0.62, 1.0],
                            };
                            let border = x < 2 || y < 2 || x >= TILE - 2 || y >= TILE - 2;
                            if border {
                                ([0.30, 0.30, 0.33], 1.0)
                            } else {
                                (jitter(glow, 0.08), 1.0)
                            }
                        }
                        tex::ROSE_GLASS => {
                            let frame = x == 0 || y == 0 || x == TILE - 1 || y == TILE - 1;
                            if frame {
                                ([0.85, 0.55, 0.65], 0.95)
                            } else {
                                ([0.95, 0.45, 0.62], 0.35)
                            }
                        }
                        tex::GRASS_GREY => (jitter([0.86, 0.86, 0.86], 0.14), 1.0),
                        tex::TUFT | tex::TUFT_TALL => {
                            // Blades: light grey so the biome tint colours
                            // them.
                            let blade = hash(x, 0, layer).is_multiple_of(5)
                                || hash(x, 1, layer).is_multiple_of(7);
                            let top = 2 + hash(x, 2, layer) % 8;
                            if blade && y >= top {
                                (jitter([0.80, 0.84, 0.78], 0.15), 1.0)
                            } else {
                                ([0.0; 3], 0.0)
                            }
                        }
                        tex::FLOWER_RED | tex::FLOWER_YELLOW | tex::FLOWER_BLUE => {
                            let petals = match layer {
                                tex::FLOWER_RED => [0.88, 0.16, 0.18],
                                tex::FLOWER_YELLOW => [0.98, 0.82, 0.20],
                                _ => [0.35, 0.48, 0.95],
                            };
                            let (dx, dy) = (x as f32 - 7.5, y as f32 - 4.5);
                            if dx * dx + dy * dy < 9.0 {
                                if dx * dx + dy * dy < 1.5 {
                                    ([0.95, 0.85, 0.35], 1.0)
                                } else {
                                    (jitter(petals, 0.1), 1.0)
                                }
                            } else if (x == 7 || x == 8) && y > 6 {
                                ([0.25, 0.52, 0.18], 1.0)
                            } else if y > 10 && (x as i32 - 7).abs() + (13 - y as i32).abs() < 3 {
                                ([0.30, 0.58, 0.20], 1.0)
                            } else {
                                ([0.0; 3], 0.0)
                            }
                        }
                        _ => {
                            let d = ((x as f32 - 7.5).powi(2) + (y as f32 - 7.5).powi(2)).sqrt();
                            if (d as u32).is_multiple_of(3) {
                                ([0.50, 0.37, 0.22], 1.0)
                            } else {
                                ([0.66, 0.52, 0.32], 1.0)
                            }
                        }
                    };
                    // Colours above are sRGB already.
                    let byte = |v: f32| (v * 255.0).round() as u8;
                    pixels.extend([byte(rgb[0]), byte(rgb[1]), byte(rgb[2]), byte(alpha)]);
                }
            }
            pixels
        })
        .collect()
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
