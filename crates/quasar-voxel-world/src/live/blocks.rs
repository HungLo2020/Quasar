//! The blocks of a world and how they look, shine and collide.
use quasar_math::{Vec2, Vec3};
use quasar_voxel::{BlockCatalog, BlockDef, FaceShape, Layer};
use quasar_voxel_mesh::{ModelLibrary, ModelQuad};
use serde::Deserialize;

/// Where the picture of a [`Tile`] comes from.
#[derive(Clone, Debug, PartialEq)]
pub enum TileImage {
    /// One colour (sRGB with alpha).
    Color([u8; 4]),
    /// A PNG in the asset folder, square.
    File(String),
    /// Square sRGB RGBA8 pixels made by the game.
    Pixels(Vec<u8>),
}

/// The picture on a block's face.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub image: TileImage,
    /// Pixels at least half see-through are not drawn at all.
    pub cutout: bool,
    /// Light the tile seems to give off (linear RGB).
    pub glow: [f32; 3],
    /// Only the bright parts of this picture glow.
    pub glow_mask: Option<TileImage>,
}

impl Tile {
    pub fn new(image: TileImage) -> Self {
        Self {
            image,
            cutout: false,
            glow: [0.0; 3],
            glow_mask: None,
        }
    }
}

/// The blocks of a world. [`BlockDef::materials`] are indices into
/// [`Self::tiles`]. Block 0 is air; the others are numbered in the order
/// they were added.
#[derive(Clone, Debug)]
pub struct BlockSet {
    pub catalog: BlockCatalog,
    pub models: ModelLibrary,
    pub tiles: Vec<Tile>,
    opaque: Vec<bool>,
    light: Vec<[u8; 3]>,
    dims: Vec<[u8; 3]>,
}

impl Default for BlockSet {
    fn default() -> Self {
        Self::new()
    }
}

impl BlockSet {
    /// Only air.
    pub fn new() -> Self {
        Self::from_parts(BlockCatalog::new(), ModelLibrary::new(), Vec::new())
    }

    /// Blocks a game defined itself. They glow in white by
    /// [`BlockDef::emission`]; [`Self::set_light`] changes that.
    pub fn from_parts(catalog: BlockCatalog, models: ModelLibrary, tiles: Vec<Tile>) -> Self {
        let defs = catalog.defs();
        Self {
            opaque: defs.iter().map(|d| d.opaque).collect(),
            light: defs.iter().map(|d| [d.emission; 3]).collect(),
            dims: vec![[0; 3]; defs.len()],
            catalog,
            models,
            tiles,
        }
    }

    /// Adds a block and returns its number.
    pub fn add(&mut self, def: BlockDef) -> u16 {
        self.opaque.push(def.opaque);
        self.light.push([def.emission; 3]);
        self.dims.push([0; 3]);
        self.catalog.add(def)
    }

    /// Adds a tile, or finds the same one, and returns its material number.
    pub fn tile(&mut self, tile: Tile) -> u32 {
        let known = self.tiles.iter().position(|t| *t == tile);
        known.unwrap_or_else(|| {
            self.tiles.push(tile);
            self.tiles.len() - 1
        }) as u32
    }

    /// The red, green and blue light a block gives off, and how much of
    /// each it takes from light passing through (0 to 15).
    pub fn set_light(&mut self, block: u16, light: [u8; 3], dims: [u8; 3]) {
        let i = usize::from(block);
        self.light[i] = light.map(|l| l.min(15));
        self.dims[i] = dims.map(|d| d.min(15));
    }

    /// The number of the block called `name`.
    pub fn find(&self, name: &str) -> Option<u16> {
        self.catalog.find(name)
    }

    /// The block's name; an unknown number is `"?"`.
    pub fn name(&self, block: u16) -> &str {
        self.catalog.get(block).map_or("?", |d| &d.name)
    }

    /// How many blocks there are, air included.
    pub fn len(&self) -> usize {
        self.opaque.len()
    }

    /// Whether there is nothing but air.
    pub fn is_empty(&self) -> bool {
        self.len() <= 1
    }

    /// By block number: whether it stops light and hides what is behind.
    pub fn opaque(&self) -> &[bool] {
        &self.opaque
    }

    /// The red, green and blue light a block gives off.
    pub fn light_of(&self, block: u16) -> [u8; 3] {
        self.light
            .get(usize::from(block))
            .copied()
            .unwrap_or_default()
    }

    /// How much light a block takes from what passes through.
    pub fn dims_of(&self, block: u16) -> [u8; 3] {
        self.dims
            .get(usize::from(block))
            .copied()
            .unwrap_or_default()
    }

    /// Whether any block gives off or takes light of one colour more than
    /// another. Such worlds keep three light levels a cell instead of one.
    pub fn has_colored_light(&self) -> bool {
        let mixed = |l: &[u8; 3]| l[0] != l[1] || l[1] != l[2];
        self.light.iter().chain(&self.dims).any(mixed)
    }

    /// Reads a block file.
    ///
    /// ```toml
    /// [[block]]
    /// name = "grass"
    /// top = "blocks/grass_top.png"    # pictures in the asset folder
    /// side = "blocks/grass_side.png"
    /// bottom = "blocks/dirt.png"
    ///
    /// [[block]]
    /// name = "lamp"
    /// color = "#ffd890"               # instead of pictures
    /// light = 14                      # 0 to 15, or [red, green, blue]
    /// glow = [0.6, 0.5, 0.3]          # looks bright itself
    ///
    /// [[block]]
    /// name = "glass"
    /// texture = "blocks/glass.png"    # the same on every side
    /// draw = "blend"                  # or "cutout" for leaves
    /// dims = 1                        # light lost passing through
    ///
    /// [[block]]
    /// name = "slab"
    /// texture = "blocks/stone.png"
    /// height = 0.5                    # or box = [[min], [max]]
    /// density = 2.5                   # weight for its size in a moving grid
    ///                                 # (mass = 2.5: whatever its size)
    ///
    /// [[block]]
    /// name = "stair"
    /// texture = "blocks/stone.png"
    /// boxes = [                       # several boxes in one block
    ///     [[0, 0, 0], [1, 0.5, 1]],
    ///     [[0.5, 0.5, 0], [1, 1, 1]],
    /// ]
    ///
    /// [[block]]
    /// name = "fence"
    /// texture = "blocks/planks.png"
    /// box = [[0, 0, 0.4], [1, 1, 0.6]]
    /// solid_boxes = [[[0, 0, 0.4], [1, 1.5, 0.6]]]    # too high to jump over
    ///
    /// [[block]]
    /// name = "flower"
    /// texture = "blocks/flower.png"
    /// shape = "cross"                 # two crossed pictures
    /// own = { hardness = 2 }          # what only the game itself reads
    /// ```
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut set = Self::new();
        for record in file.block {
            let name = record.name.clone();
            set.read(record)
                .map_err(|e| format!("block \"{name}\": {e}"))?;
        }
        Ok(set)
    }

    /// Adds a block that is written like one in a [block file](Self::from_toml),
    /// from a game's own files or content packs. Its name may be called `id`.
    pub fn add_record(&mut self, record: &serde_json::Value) -> Result<u16, String> {
        let record = Record::deserialize(record).map_err(|e| e.to_string())?;
        self.read(record)?;
        Ok((self.len() - 1) as u16)
    }

    fn read(&mut self, r: Record) -> Result<(), String> {
        if r.name.trim().is_empty() {
            return Err("it needs a name".into());
        }
        if self.find(&r.name).is_some() {
            return Err("there is already one with this name".into());
        }
        if self.len() > usize::from(u16::MAX) {
            return Err("too many blocks".into());
        }
        let draw = r.draw.unwrap_or(match r.shape {
            Form::Cube => Draw::Solid,
            Form::Cross => Draw::Cutout,
        });
        let mut material = |own: &Option<String>| -> Result<Option<u32>, String> {
            let image = match (own, &r.texture, &r.color) {
                (Some(path), _, None) | (None, Some(path), None) => TileImage::File(path.clone()),
                (None, None, Some(color)) => TileImage::Color(parse_color(color)?),
                (None, None, None) => return Ok(None),
                _ => return Err("give pictures or a color, not both".into()),
            };
            Ok(Some(self.tile(Tile {
                cutout: draw == Draw::Cutout,
                glow: r.glow,
                glow_mask: r.glow_mask.clone().map(TileImage::File),
                ..Tile::new(image)
            })))
        };
        let (side, top, bottom) = (material(&r.side)?, material(&r.top)?, material(&r.bottom)?);
        let any = side.or(top).or(bottom);
        let any = any.ok_or("give it a texture or a color")?;
        let (side, top, bottom) = (
            side.unwrap_or(any),
            top.unwrap_or(any),
            bottom.unwrap_or(any),
        );
        let light = r.light.levels("light")?;
        let mut def = BlockDef::cube(&r.name, side)
            .with_materials([side, side, bottom, top, side, side])
            .with_layer(match draw {
                Draw::Solid => Layer::Opaque,
                Draw::Cutout => Layer::Cutout,
                Draw::Blend => Layer::Translucent,
            })
            .with_emission(light.into_iter().max().unwrap_or(0));
        let is_box = |[min, max]: &[[f32; 3]; 2]| {
            (0..3).all(|i| 0.0 <= min[i] && min[i] < max[i] && max[i] <= 1.0)
        };
        match (r.height, r.bounds, r.boxes) {
            (None, None, None) => {}
            (Some(h), None, None) if h > 0.0 && h <= 1.0 => def = def.with_height(h),
            (Some(_), None, None) => return Err("height must be over 0 and at most 1".into()),
            (None, Some(b), None) if is_box(&b) => def = def.with_bounds(b[0], b[1]),
            (None, None, Some(b)) if !b.is_empty() && b.iter().all(is_box) => {
                def = def.with_boxes(b);
            }
            (None, Some(_), None) | (None, None, Some(_)) => {
                return Err("a box must be [[min], [max]] within 0 and 1".into());
            }
            _ => return Err("give only one of height, box and boxes".into()),
        }
        if let Some(solid) = r.solid_boxes {
            let fits = |[min, max]: &[[f32; 3]; 2]| {
                let most = [1.0, 2.0, 1.0];
                (0..3).all(|i| 0.0 <= min[i] && min[i] < max[i] && max[i] <= most[i])
            };
            if solid.is_empty() || !solid.iter().all(fits) {
                return Err(
                    "a solid box must be [[min], [max]] within 0 and 1, and at most 2 high".into(),
                );
            }
            def = def.with_solid_boxes(solid);
        }
        if r.shape == Form::Cross {
            def.faces = [FaceShape::None; 6];
            def.opaque = false;
            def.full_cube = false;
            def.model = self.models.add(cross(side));
        }
        if !(r.density.is_finite() && r.density >= 0.0) {
            return Err("density must be 0 or more".into());
        }
        if r.mass.is_some_and(|m| !(m.is_finite() && m >= 0.0)) {
            return Err("mass must be 0 or more".into());
        }
        if r.friction.is_some_and(|f| !(f.is_finite() && f >= 0.0)) {
            return Err("friction must be 0 or more".into());
        }
        def.friction = r.friction;
        def.density = r.density;
        def.mass = r.mass;
        def.collision = r.solid.unwrap_or(r.shape == Form::Cube);
        let dims = r.dims.levels("dims")?;
        let id = self.add(def);
        self.set_light(id, light, dims);
        Ok(())
    }
}

/// Two crossed double-sided squares with the picture `material`.
fn cross(material: u32) -> Vec<ModelQuad> {
    let (a, b) = (0.15, 0.85);
    let mut quads = Vec::new();
    for [[x0, z0], [x1, z1]] in [[[a, a], [b, b]], [[a, b], [b, a]]] {
        let front = [
            Vec3::new(x0, 0.0, z0),
            Vec3::new(x1, 0.0, z1),
            Vec3::new(x1, 1.0, z1),
            Vec3::new(x0, 1.0, z0),
        ];
        let uv = [
            Vec2::new(0.0, 1.0),
            Vec2::ONE,
            Vec2::new(1.0, 0.0),
            Vec2::ZERO,
        ];
        for back in [false, true] {
            let pick = |i: usize| if back { 3 - i } else { i };
            quads.push(ModelQuad {
                positions: std::array::from_fn(|i| front[pick(i)]),
                uv: std::array::from_fn(|i| uv[pick(i)]),
                cull: None,
                face: None,
                material,
                shade: false,
                tint: u32::MAX,
                colors: None,
                user: 0,
            });
        }
    }
    quads
}

/// `#rrggbb` or `#rrggbbaa`.
fn parse_color(text: &str) -> Result<[u8; 4], String> {
    let bad = || format!("\"{text}\" is not a color such as \"#8a5f3c\"");
    let hex = text.strip_prefix('#').ok_or_else(bad)?;
    if !hex.is_ascii() || !matches!(hex.len(), 6 | 8) {
        return Err(bad());
    }
    let mut color = [255; 4];
    for (i, c) in color.iter_mut().take(hex.len() / 2).enumerate() {
        *c = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| bad())?;
    }
    Ok(color)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    block: Vec<Record>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Form {
    #[default]
    Cube,
    Cross,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Draw {
    Solid,
    Cutout,
    Blend,
}

/// One level, or one each for red, green and blue.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(untagged)]
enum Levels {
    One(u8),
    Rgb([u8; 3]),
}

impl Default for Levels {
    fn default() -> Self {
        Self::One(0)
    }
}

impl Levels {
    fn levels(self, what: &str) -> Result<[u8; 3], String> {
        let levels = match self {
            Self::One(l) => [l; 3],
            Self::Rgb(l) => l,
        };
        if levels.iter().any(|l| *l > 15) {
            return Err(format!("{what} goes from 0 to 15"));
        }
        Ok(levels)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    #[serde(alias = "id")]
    name: String,
    texture: Option<String>,
    top: Option<String>,
    side: Option<String>,
    bottom: Option<String>,
    color: Option<String>,
    draw: Option<Draw>,
    #[serde(default)]
    light: Levels,
    #[serde(default)]
    dims: Levels,
    #[serde(default)]
    glow: [f32; 3],
    glow_mask: Option<String>,
    height: Option<f32>,
    #[serde(rename = "box")]
    bounds: Option<[[f32; 3]; 2]>,
    boxes: Option<Vec<[[f32; 3]; 2]>>,
    solid_boxes: Option<Vec<[[f32; 3]; 2]>>,
    #[serde(default)]
    shape: Form,
    /// Whether things bump into it.
    solid: Option<bool>,
    #[serde(default = "one")]
    density: f32,
    mass: Option<f32>,
    friction: Option<f32>,
    /// What the game wants to know about it.
    #[serde(default, rename = "own")]
    _own: serde::de::IgnoredAny,
}

fn one() -> f32 {
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_file_says_how_blocks_look_shine_and_collide() {
        let set = BlockSet::from_toml(
            r##"
            [[block]]
            name = "grass"
            texture = "dirt.png"
            top = "grass.png"
            [[block]]
            name = "lamp"
            color = "#ff8000"
            light = [15, 8, 0]
            glow = [1.0, 0.5, 0.0]
            [[block]]
            name = "slab"
            texture = "dirt.png"
            height = 0.5
            density = 2.5
            friction = 0.03
            [[block]]
            name = "fern"
            texture = "fern.png"
            shape = "cross"
            mass = 0.2
            [[block]]
            name = "water"
            color = "#2040ff80"
            draw = "blend"
            solid = false
            dims = 2
            "##,
        )
        .unwrap();
        assert_eq!(set.len(), 6);
        let def = |name: &str| set.catalog.get(set.find(name).unwrap()).unwrap();
        // The dirt picture is one tile for all that use it.
        assert_eq!(set.tiles.len(), 5);
        assert_eq!(def("grass").materials, [0, 0, 0, 1, 0, 0]);
        assert_eq!(def("slab").materials, [0; 6]);
        assert!(def("grass").opaque && !def("slab").opaque && !def("water").opaque);
        assert!(def("slab").collision && !def("fern").collision && !def("water").collision);
        assert_eq!(set.tiles[2].image, TileImage::Color([255, 128, 0, 255]));
        assert_eq!((def("slab").density, def("grass").density), (2.5, 1.0));
        assert_eq!((def("slab").mass, def("fern").mass), (None, Some(0.2)));
        assert_eq!(def("slab").friction, Some(0.03));
        assert_eq!(def("grass").friction, None);
        assert_eq!(def("fern").layer, Layer::Cutout);
        assert!(set.tiles[3].cutout && set.models.get(def("fern").model).is_some());
        assert_eq!(set.light_of(2), [15, 8, 0]);
        assert_eq!(set.dims_of(5), [2; 3]);
        assert!(set.has_colored_light());
        assert_eq!(set.name(0), "air");
    }

    #[test]
    fn mistakes_in_a_block_file_name_the_block() {
        for (text, says) in [
            ("name = \"a\"", "texture or a color"),
            ("name = \"a\"\ncolor = \"red\"", "not a color"),
            (
                "name = \"a\"\ncolor = \"#fff000\"\ntexture = \"a.png\"",
                "not both",
            ),
            ("name = \"a\"\ncolor = \"#fff000\"\nlight = 16", "0 to 15"),
            ("name = \"a\"\ncolor = \"#fff000\"\nheight = 2.0", "height"),
            ("name = \"a\"\ncolor = \"#fff000\"\ndensity = -1", "density"),
            ("name = \"a\"\ncolor = \"#fff000\"\nmass = -1", "mass"),
            (
                "name = \"a\"\ncolor = \"#fff000\"\nfriction = -1",
                "friction",
            ),
            (
                "name = \"a\"\ncolor = \"#fff000\"\nboxes = [[[0, 0, 0], [1, 2, 1]]]",
                "within 0 and 1",
            ),
            (
                "name = \"a\"\ncolor = \"#fff000\"\nsolid_boxes = [[[0, 0, 0], [1, 2.5, 1]]]",
                "at most 2 high",
            ),
            (
                "name = \"a\"\ncolor = \"#fff000\"\nheight = 0.5\nboxes = []",
                "only one",
            ),
            ("name = \"air\"\ncolor = \"#fff000\"", "already"),
        ] {
            let error = BlockSet::from_toml(&format!("[[block]]\n{text}")).unwrap_err();
            assert!(error.contains(says), "{error}");
            assert!(error.starts_with("block \"a"), "{error}");
        }
        let error = BlockSet::from_toml("[[block]]\nname = \"a\"\ncolour = 1").unwrap_err();
        assert!(error.contains("colour"), "{error}");
    }
}
