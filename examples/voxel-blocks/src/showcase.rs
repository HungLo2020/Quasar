//! The showcase (`--showcase`): optional voxel features this game turns on
//! to show them off. Coloured block light (three light channels, filtered
//! per channel by tinted glass and water), water meshed by
//! `FluidExtractor` that flows and falls, grass tufts and flowers with
//! random variants and offsets (`VariantModels`), a biome map in a
//! lower-resolution channel that tints the grass, and a custom vertex format
//! that carries the coloured light to the GPU.
use crate::content::{Content, tex};
use crate::world::{BlockWorld, EDGE};
use quasar_math::{IVec3, Vec3};
use quasar_render_voxel::VoxelVertexFormat;
use quasar_voxel::{AIR, EditBatch, Layer, Orientation, Snapshot};
use quasar_voxel_mesh::{
    CatalogModels, FineShade, FluidExtractor, FluidInput, FluidOptions, FluidStyle, MeshSink,
    ModelQuad, ModelSource, Quad, SmoothVertex, VariantModels,
};
use quasar_voxel_world::structure::Structure;

/// Fluid level of still water (a source). Flowing water is `1..=7`, falling
/// water [`FALLING`]; the mesher draws anything from [`FALLING`] up as full.
pub const SOURCE: u8 = 9;
/// Fluid level of water falling down a column (full, but not a source).
pub const FALLING: u8 = 8;
/// Ticks between fluid flow steps.
pub const FLOW_INTERVAL: u64 = 5;

/// Biome ids stored in the coarse `biome` channel.
pub mod biome {
    pub const MEADOW: u8 = 0;
    pub const DRY: u8 = 1;
    pub const FROST: u8 = 2;
}

pub fn biome_name(biome: u8) -> &'static str {
    match biome {
        biome::MEADOW => "meadow",
        biome::DRY => "dry steppe",
        biome::FROST => "frost",
        _ => "?",
    }
}

/// RGBA8 tint of grass and tufts in a biome (over grey textures). Tints
/// multiply linear colour, so these are linear values.
pub fn grass_tint(biome: u8) -> u32 {
    let [r, g, b] = match biome {
        biome::DRY => [173u32, 140, 26],
        biome::FROST => [94, 173, 140],
        _ => [34, 125, 16],
    };
    r | (g << 8) | (b << 16) | (255 << 24)
}

/// Seed of the plant variants and offsets.
const PLANT_SEED: u64 = 0x91a7;

/// Block models with the showcase's position-dependent looks: plants pick a
/// random variant and offset ([`VariantModels`]), and grass tops and tufts
/// take their biome's tint from the coarse biome channel (grass tops switch
/// to a grey tile so the tint sets their colour).
pub struct ShowcaseModels<'a> {
    variants: VariantModels<'a, CatalogModels<'a>>,
    content: &'a Content,
    /// The biome channel around the chunk being meshed.
    biome: &'a Snapshot<u8>,
}

impl<'a> ShowcaseModels<'a> {
    pub fn new(content: &'a Content, biome: &'a Snapshot<u8>) -> Self {
        let b = content.blocks;
        let p = content.plants;
        let variants = VariantModels::new(
            CatalogModels {
                catalog: &content.catalog,
                library: &content.library,
            },
            &content.library,
            PLANT_SEED,
        )
        .variants(b.tuft, &[(3, p.tuft_short), (1, p.tuft_tall)])
        .jitter(b.tuft, Vec3::new(0.3, 0.0, 0.3))
        .variants(
            b.flower,
            &[(2, p.flower_red), (2, p.flower_yellow), (1, p.flower_blue)],
        )
        .jitter(b.flower, Vec3::new(0.25, 0.0, 0.25));
        Self {
            variants,
            content,
            biome,
        }
    }
}

impl ModelSource for ShowcaseModels<'_> {
    fn quads(&self, block: u16, orientation: Orientation, out: &mut Vec<ModelQuad>) {
        self.variants.quads(block, orientation, out);
    }
    fn quads_at(
        &self,
        block: u16,
        orientation: Orientation,
        position: IVec3,
        out: &mut Vec<ModelQuad>,
    ) {
        let start = out.len();
        self.variants.quads_at(block, orientation, position, out);
        let b = self.content.blocks;
        if block != b.grass && block != b.tuft {
            return;
        }
        let local = position - self.biome.coord() * EDGE;
        let tint = grass_tint(self.biome.at(local.x, local.y, local.z));
        for q in &mut out[start..] {
            if q.material == tex::GRASS_TOP {
                // Grass tops take the biome's colour over a grey tile.
                q.material = tex::GRASS_GREY;
                q.tint = tint;
            } else if block == b.tuft {
                q.tint = tint;
            }
        }
    }
}

/// Passes quads on, giving each one the coloured light of the cell in front
/// of it (fluid surfaces, which the fluid mesher lights in white).
struct ColourLightSink<'a> {
    out: &'a mut dyn MeshSink,
    colour: [&'a Snapshot<u8>; 3],
    sky: &'a Snapshot<u8>,
}

impl MeshSink for ColourLightSink<'_> {
    fn quad(&mut self, layer: Layer, quad: &Quad) {
        let centre = quad.positions.iter().copied().sum::<Vec3>() / 4.0;
        let p = (centre + quad.normal * 0.5).floor().as_ivec3();
        let edge = self.sky.edge() as i32 - 2 * self.sky.pad() as i32;
        let p = p.clamp(IVec3::splat(-1), IVec3::splat(edge));
        let light = [
            f32::from(self.colour[0].at(p.x, p.y, p.z)),
            f32::from(self.colour[1].at(p.x, p.y, p.z)),
            f32::from(self.colour[2].at(p.x, p.y, p.z)),
            f32::from(self.sky.at(p.x, p.y, p.z)),
        ];
        let mut quad = *quad;
        quad.fine = Some(FineShade {
            ao: [1.0; 4],
            light: [light; 4],
        });
        self.out.quad(layer, &quad);
    }
    fn smooth(&mut self, layer: Layer, vertices: &[SmoothVertex], indices: &[u32]) {
        self.out.smooth(layer, vertices, indices);
    }
}

/// Snapshots the fluid mesher reads for one chunk.
pub struct FluidSnapshots<'a> {
    pub blocks: &'a Snapshot<u16>,
    pub level: &'a Snapshot<u8>,
    /// Red, green and blue block light.
    pub colour: [&'a Snapshot<u8>; 3],
    pub sky: &'a Snapshot<u8>,
}

/// Meshes the chunk's water with `FluidExtractor`.
pub fn mesh_fluids(content: &Content, input: FluidSnapshots<'_>, out: &mut dyn MeshSink) {
    let blocks = input.blocks;
    if !blocks.data().iter().any(|&b| content.fluid[usize::from(b)]) {
        return;
    }
    // Fluid kind 1 is water; the level channel holds its level.
    let kind: Vec<u8> = blocks
        .data()
        .iter()
        .map(|&b| u8::from(b == content.blocks.water))
        .collect();
    let mut kinds = Snapshot::new();
    kinds.fill_with(blocks.edge(), blocks.pad(), blocks.coord(), kind);
    let styles = [
        None,
        Some(FluidStyle {
            still: tex::WATER,
            flowing: tex::WATER_FLOW,
            side: tex::WATER,
            layer: Layer::Translucent,
        }),
    ];
    let mut sink = ColourLightSink {
        out,
        colour: input.colour,
        sky: input.sky,
    };
    FluidExtractor::new(FluidOptions {
        max_level: FALLING,
        ..FluidOptions::default()
    })
    .extract(
        FluidInput {
            kind: &kinds,
            level: input.level,
            blocks,
            opaque: &content.opaque,
            block_light: Some(input.colour[0]),
            sky_light: Some(input.sky),
        },
        &styles,
        &mut sink,
    );
}

/// 32-bit words per quad of [`vertex_format`].
const WORDS: u32 = 24;

/// The showcase's vertex format: full-precision positions, texture
/// coordinates in 1/256 steps, and per-corner red, green, blue and sky light with ambient
/// occlusion (from `Quad::fine_shade`), 96 bytes per quad. Where block light
/// outshines the sky the vertex tint takes the light's colour, so lamps
/// cast coloured pools of light.
pub fn vertex_format() -> VoxelVertexFormat {
    let wgsl = r#"
fn custom_vertex(quad: u32, corner: u32, instance: u32) -> VertexOutput {
    let base = quad * 24u;
    let at = base + corner * 3u;
    let position = vec3<f32>(
        bitcast<f32>(geometry[at]),
        bitcast<f32>(geometry[at + 1u]),
        bitcast<f32>(geometry[at + 2u]),
    );
    let normal = unpack4x8snorm(geometry[base + 12u]).xyz;
    var out = place(instance, position, normal);
    let uv = geometry[base + 13u + corner];
    out.uv = vec2<f32>(f32(uv & 0xffffu), f32(uv >> 16u)) / 256.0 - 64.0;
    out.material0 = geometry[base + 17u];
    out.material1 = out.material0;
    // Red, green, blue and sky light, 0..1.
    let light = unpack4x8unorm(geometry[base + 18u + corner]);
    let ao = unpack4x8unorm(geometry[base + 22u]);
    out.ao = ao[corner];
    let block = max(light.r, max(light.g, light.b));
    out.light = vec2<f32>(block, light.a);
    var hue = vec3<f32>(1.0);
    if (block > 0.001) {
        hue = light.rgb / block;
    }
    // Coloured where the block light outshines the sky.
    let weight = clamp((block - light.a * frame.shading.z) * 3.0, 0.0, 1.0);
    let tint = unpack_tint(geometry[base + 23u]);
    out.tint = vec4<f32>(tint.rgb * mix(vec3<f32>(1.0), hue, weight), tint.a);
    out.custom = light;
    return out;
}
"#;
    VoxelVertexFormat::new(WORDS, wgsl, |quad: &Quad, words: &mut Vec<u32>| {
        let shade = quad.fine_shade();
        // A flipped quad splits along its other diagonal: start one corner on.
        let start = usize::from(quad.flipped);
        let corner = |i: usize| (i + start) % 4;
        for i in 0..4 {
            let p = quad.positions[corner(i)];
            words.extend([p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]);
        }
        let snorm = |v: f32| u32::from((v.clamp(-1.0, 1.0) * 127.0).round() as i8 as u8);
        let n = quad.normal;
        words.push(snorm(n.x) | (snorm(n.y) << 8) | (snorm(n.z) << 16));
        for i in 0..4 {
            let uv = quad.uv[corner(i)];
            // Fixed point, 1/256 steps over -64..192 tiles.
            let fixed = |v: f32| ((v + 64.0) * 256.0).round().clamp(0.0, 65535.0) as u32;
            words.push(fixed(uv.x) | (fixed(uv.y) << 16));
        }
        words.push(quad.material);
        let unorm = |level: f32| (level / 15.0 * 255.0).round().clamp(0.0, 255.0) as u32;
        for i in 0..4 {
            let l = shade.light[corner(i)];
            words
                .push(unorm(l[0]) | (unorm(l[1]) << 8) | (unorm(l[2]) << 16) | (unorm(l[3]) << 24));
        }
        let mut ao = 0;
        for i in 0..4 {
            ao |= ((shade.ao[corner(i)].clamp(0.0, 1.0) * 255.0).round() as u32) << (8 * i);
        }
        words.push(ao);
        words.push(quad.tint);
    })
}

/// The rock arch the editor's sculpt brush made
/// (`assets/structures/arch.structure.json`).
pub fn arch() -> Structure {
    Structure::from_json(include_str!("../assets/structures/arch.structure.json"))
        .expect("the committed arch structure parses")
}

/// Builds the showcase garden in front of the spawn point: a sand terrace
/// with red, green and blue lamp posts, a white lamp in a rose-glass
/// lantern, and a spring on a stone pillar whose water falls onto the
/// terrace and spreads, under a rock arch sculpted in the editor. Moves the player to overlook it (flying) and
/// returns the water sources placed.
pub fn build_garden(world: &mut BlockWorld) -> Vec<IVec3> {
    let b = world.content.blocks;
    let ch = world.ch;
    let level = ch.showcase.map(|s| s.level);
    let forward = world.player.forward();
    let ahead = Vec3::new(forward.x, 0.0, forward.z).normalize_or_zero();
    let centre = (world.player.position + ahead * 11.0).floor().as_ivec3();
    let floor = world
        .terrain
        .height(centre.x, centre.z)
        .max(world.terrain.shape.sea)
        + 1;
    let mut batch = EditBatch::new();
    let set = |batch: &mut EditBatch, p: IVec3, block: u16| {
        batch.set(ch.block, p, block);
        batch.set(ch.orientation, p, 0u8);
        batch.set(ch.part, p, 0u32);
        if let Some(level) = level {
            batch.set(level, p, 0u8);
        }
    };
    const R: i32 = 5;
    for z in -R..=R {
        for x in -R..=R {
            let column = centre.with_y(0) + IVec3::new(x, 0, z);
            // A solid terrace under the floor, cleared above.
            for y in floor - 3..floor {
                set(&mut batch, column.with_y(y), b.stone);
            }
            let edge = x.abs() == R || z.abs() == R;
            set(
                &mut batch,
                column.with_y(floor),
                if edge { b.stone } else { b.sand },
            );
            for y in floor + 1..floor + 9 {
                set(&mut batch, column.with_y(y), AIR);
            }
            // A low wall round the edge holds the water.
            if edge {
                set(&mut batch, column.with_y(floor + 1), b.stone);
            }
        }
    }
    // Terrace axes: `back` points away from the viewer, `right` across.
    let back = if ahead.x.abs() > ahead.z.abs() {
        IVec3::new(ahead.x.signum() as i32, 0, 0)
    } else {
        IVec3::new(0, 0, ahead.z.signum() as i32)
    };
    let right = IVec3::new(-back.z, 0, back.x);
    let at = |r: i32, y: i32, d: i32| centre.with_y(floor + y) + right * r + back * d;
    // Red, green and blue lamps on posts across the middle.
    for (r, d, lamp) in [
        (-3, 0, b.red_lamp),
        (0, 1, b.green_lamp),
        (3, 0, b.blue_lamp),
    ] {
        set(&mut batch, at(r, 1, d), b.log);
        set(&mut batch, at(r, 2, d), b.log);
        set(&mut batch, at(r, 3, d), lamp);
    }
    // At the back left, a white lamp inside rose glass casts pink light.
    for y in 1..=3 {
        for d in 2..=4 {
            for r in -4..=-2 {
                set(&mut batch, at(r, y, d), b.rose_glass);
            }
        }
    }
    set(&mut batch, at(-3, 1, 3), b.planks);
    set(&mut batch, at(-3, 2, 3), b.lamp);
    // At the back right, a spring on a pillar: it falls and spreads over
    // the terrace.
    for y in 1..=3 {
        set(&mut batch, at(3, y, 3), b.stone);
    }
    let spring = at(3, 4, 3);
    set(&mut batch, spring, b.water);
    if let Some(level) = level {
        batch.set(level, spring, SOURCE);
    }
    // Across the back wall, a rock arch sculpted in the editor
    // (`tests/editor/arch.actions`), with rock filled in under its feet.
    let arch = arch();
    let mut feet: std::collections::BTreeMap<(i32, i32), i32> = Default::default();
    for (cell, name) in arch.cells() {
        let Some(id) = world.content.catalog.find(name).filter(|&id| id != AIR) else {
            continue;
        };
        set(&mut batch, at(cell[0], cell[1] + 1, R + cell[2]), id);
        let low = feet.entry((cell[0], cell[2])).or_insert(cell[1]);
        *low = (*low).min(cell[1]);
    }
    for ((r, d), low) in feet {
        if low > 0 {
            continue; // under the span, not a foot
        }
        let mut below = at(r, low, R + d);
        for _ in 0..12 {
            if below.y < floor - 3 && world.is_solid(below) {
                break;
            }
            set(&mut batch, below, b.stone);
            below.y -= 1;
        }
    }
    world.apply(&batch);
    // Hover in front of the terrace, looking square across it at the arch.
    let back_f = back.as_vec3();
    let player = &mut world.player;
    player.position = Vec3::new(
        centre.x as f32 + 0.5,
        floor as f32 + 5.0,
        centre.z as f32 + 0.5,
    ) - back_f * 12.5;
    player.yaw = back_f.x.atan2(-back_f.z);
    player.pitch = -0.3;
    player.flying = true;
    player.velocity = Vec3::ZERO;
    vec![spring]
}
