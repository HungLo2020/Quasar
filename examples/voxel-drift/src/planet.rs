//! A small cube planet you can land on and walk around (`G`).
//!
//! "Up" depends on where you stand: `quasar_voxel::Up::Radial` gives each
//! cell the face it lies furthest out along (for sky light and the grass
//! that grows on top of blocks) and a smooth vector at any point (for
//! gravity and the camera), so you can walk over an edge onto the next face.
//! Sky light comes from every side through `quasar-voxel-world`'s
//! `LightEngine` with a radial `Sky`, so tunnels into the planet get dark
//! while crystals in them glow with block light. Drilling and filling
//! remesh only the touched chunks. Light goes to the renderer per cell, apart
//! from the meshes, so a ship that hovers over the ground moves its shadow
//! and its lamps along without any new mesh ([`Planet::light_ships`]).
use crate::GeometryUpdate;
use crate::content::mat;
use crate::ship::Fleet;
use quasar_core::noise::{Fractal, Noise};
use quasar_math::{DVec3, IVec3, Quat, Vec3};
use quasar_voxel::{
    AIR, BlockCatalog, BlockDef, ChannelId, Chunk, ChunkLayout, Cube16, EditBatch, EditOptions,
    Face, Grid, GridId, GridTransform, Orientation, RayHit, Schema, Snapshot, StorageKind,
    TieBreak, Up, Volume, VoxelSource,
};
use quasar_voxel_mesh::{
    CatalogFaces, CatalogLayers, CulledInput, CulledModelExtractor, MeshBuffers, ModelQuad,
    ModelSource, VertexShade, cube_quad, opaque_table,
};
use quasar_voxel_world::grid_light::VolumeHost;
use quasar_voxel_world::{
    GridLightStats, GridPlace, LightChannels, LightConfig, LightEngine, LightKind, LightProperties,
    Sky, light_grids,
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// The planet's grid.
pub const PLANET: GridId = GridId(2);
/// Half the planet's edge in cells (before hills).
pub const RADIUS: i32 = 24;
/// Loaded chunks run from `-CHUNKS` to `CHUNKS - 1` on each axis.
const CHUNKS: i32 = 2;
/// The planet's up: away from the centre of the cell at the origin.
pub const UP: Up = Up::Radial {
    center: IVec3::ZERO,
};

/// Planet block ids (the catalog's order).
pub mod block {
    pub const ROCK: u32 = 1;
    /// Rock with moss on whichever side is up.
    pub const MOSS: u32 = 2;
    pub const ICE: u32 = 3;
    /// Glows (block light 13) in the tunnels.
    pub const CRYSTAL: u32 = 4;
}

fn catalog() -> BlockCatalog {
    let mut catalog = BlockCatalog::new();
    catalog.add(BlockDef::cube("rock", mat::ROCK));
    catalog.add(BlockDef::cube("moss", mat::MOSS));
    catalog.add(BlockDef::cube("ice", mat::ICE));
    catalog.add(BlockDef::cube("crystal", mat::LIGHT).with_emission(13));
    catalog
}

/// Generates the planet: a lumpy cube with moss on every face, ice caps on
/// the top and bottom faces, and crystal-lined tunnels.
pub struct PlanetSource {
    pub block: ChannelId<u32>,
    noise: Noise,
    caves: [Noise; 2],
}

impl PlanetSource {
    pub fn new(seed: u64, block: ChannelId<u32>) -> Self {
        Self {
            block,
            noise: Noise::new(seed ^ 0x91a4),
            caves: [Noise::new(seed ^ 0xca1), Noise::new(seed ^ 0xca2)],
        }
    }

    /// Height of the ground above the centre along `direction`'s up axis.
    fn ground(&self, direction: Vec3) -> f32 {
        let d = direction * 2.5;
        RADIUS as f32 - 1.5 + 3.5 * self.noise.fbm3(d.x, d.y, d.z, Fractal::new(1.0, 3))
    }

    pub fn block_at(&self, p: IVec3) -> u32 {
        let c = p.as_vec3() + 0.5;
        let up = UP.at(p);
        let height = c.dot(up.normal().as_vec3());
        let ground = self.ground(c.normalize_or_zero());
        if height > ground {
            return u32::from(AIR);
        }
        let depth = ground - height;
        // Tunnels: where two noise fields both cross zero.
        let tunnel = |n: &Noise| n.fbm3(c.x, c.y, c.z, Fractal::new(0.06, 2)).abs();
        let (a, b) = (tunnel(&self.caves[0]), tunnel(&self.caves[1]));
        if depth > 0.5 && height > 6.0 && a < 0.07 && b < 0.07 {
            return u32::from(AIR);
        }
        if a < 0.1 && b < 0.1 && quasar_core::noise::hash3(0x9c, p.x, p.y, p.z).is_multiple_of(9) {
            return block::CRYSTAL;
        }
        if depth < 1.0 {
            let polar =
                matches!(up, Face::PosY | Face::NegY) && c.x.abs() < 11.0 && c.z.abs() < 11.0;
            return if polar { block::ICE } else { block::MOSS };
        }
        block::ROCK
    }
}

impl VoxelSource<Cube16> for PlanetSource {
    fn generate(&self, schema: &Schema, coord: IVec3, _lod: u32, chunk: &mut Chunk<Cube16>) {
        let origin = coord * Cube16::EDGE as i32;
        let values: Vec<u32> = (0..Cube16::VOLUME)
            .map(|i| self.block_at(origin + Cube16::local(i).as_ivec3()))
            .collect();
        chunk.write_all(schema, self.block, &values);
    }
}

/// Opaque blocks stop light; crystals emit it.
struct PlanetLight;

impl LightProperties for PlanetLight {
    fn opacity(&self, block: u32, _: LightKind) -> u8 {
        if block == u32::from(AIR) { 0 } else { u8::MAX }
    }
    fn emission(&self, block: u32, _: usize) -> u8 {
        if block == block::CRYSTAL { 13 } else { 0 }
    }
}

/// Block models whose top depends on position: a moss block grows moss on
/// the side that is up where it sits.
struct PlanetModels<'a>(&'a BlockCatalog);

impl ModelSource for PlanetModels<'_> {
    fn quads(&self, block: u16, orientation: Orientation, out: &mut Vec<ModelQuad>) {
        self.quads_at(block, orientation, IVec3::new(0, RADIUS, 0), out);
    }
    fn quads_at(&self, block: u16, _: Orientation, position: IVec3, out: &mut Vec<ModelQuad>) {
        let Some(def) = self.0.get(block).filter(|_| block != AIR) else {
            return;
        };
        let up = UP.at(position);
        for face in Face::ALL {
            let material = if u32::from(block) == block::MOSS && face != up {
                mat::ROCK
            } else {
                def.materials[face.index()]
            };
            out.push(cube_quad(face, material));
        }
    }
}

/// The planet: its grid, light and meshes.
pub struct Planet {
    pub grid: Grid<Cube16>,
    pub block: ChannelId<u32>,
    pub block_light: ChannelId<u8>,
    pub sky_light: ChannelId<u8>,
    catalog: BlockCatalog,
    opaque: Vec<bool>,
    light: LightEngine,
    channels: LightChannels,
    dirty: BTreeSet<(i32, i32, i32)>,
    /// Chunks with other light than the renderer has.
    relit: BTreeSet<(i32, i32, i32)>,
    meshed: BTreeSet<(i32, i32, i32)>,
    extractor: CulledModelExtractor,
}

fn key(c: IVec3) -> (i32, i32, i32) {
    (c.x, c.y, c.z)
}

impl Planet {
    /// Generates and lights the planet with its centre at `position`.
    pub fn new(seed: u64, position: DVec3) -> Self {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, u32::from(AIR));
        let block_light = schema.derived_channel("block_light", StorageKind::Nibble, 0u8);
        let sky_light = schema.derived_channel("sky_light", StorageKind::Nibble, 0u8);
        let mut volume = Volume::new(schema).with_source(Arc::new(PlanetSource::new(seed, block)));
        let mut coords = Vec::new();
        for z in -CHUNKS..CHUNKS {
            for y in -CHUNKS..CHUNKS {
                for x in -CHUNKS..CHUNKS {
                    let c = IVec3::new(x, y, z);
                    volume.ensure_chunk(c);
                    coords.push(c);
                }
            }
        }
        let channels = LightChannels {
            block,
            block_light: vec![block_light],
            sky_light: Some(sky_light),
        };
        // The sky surrounds the planet: each cell's sky is on its own up side.
        let mut light = LightEngine::new(LightConfig {
            sky: Some(Sky {
                up: UP,
                keeps_full_strength: true,
            }),
            ..LightConfig::default()
        });
        light.light_chunks(&mut volume, &channels, &PlanetLight, &coords);
        let catalog = catalog();
        let opaque = opaque_table(&catalog);
        let grid = Grid::new(PLANET, volume, 1.0).with_transform(GridTransform {
            position,
            ..GridTransform::default()
        });
        Self {
            grid,
            block,
            block_light,
            sky_light,
            opaque,
            catalog,
            light,
            channels,
            dirty: coords.iter().map(|&c| key(c)).collect(),
            relit: BTreeSet::new(),
            meshed: BTreeSet::new(),
            extractor: CulledModelExtractor::default(),
        }
    }

    /// Whether the cell holds a block (cells outside the planet are empty).
    pub fn solid(&self, cell: IVec3) -> bool {
        self.grid.volume.get(self.block, cell) != u32::from(AIR)
    }

    /// The smooth up vector at a point in planet (voxel) space.
    ///
    /// [`Up::vector`] points straight away from the centre, which on a cube
    /// makes every face a bowl that tilts up towards its edges. Walking uses
    /// the normal of a rounded cube instead (the gradient of
    /// `x^8 + y^8 + z^8`): square to the face over most of it, turning over
    /// to the next face within the last few blocks of an edge.
    pub fn up(&self, point: Vec3) -> Vec3 {
        let d = point.as_dvec3() - DVec3::splat(0.5);
        let scale = d.abs().max_element().max(1e-6);
        let n = d / scale;
        let gradient = n.signum() * n.abs().powf(7.0);
        gradient
            .try_normalize()
            .unwrap_or_else(|| UP.vector(point.as_dvec3()))
            .as_vec3()
    }

    /// The first solid cell along a ray in planet space.
    pub fn raycast(&self, origin: Vec3, direction: Vec3, max: f32) -> Option<RayHit> {
        self.grid.volume.raycast(
            self.block,
            origin,
            direction,
            max,
            TieBreak::default(),
            |_, b| b != u32::from(AIR),
        )
    }

    /// A standing point on the ground above `direction` from the centre.
    pub fn surface_point(&self, direction: Vec3) -> Vec3 {
        let direction = direction.normalize_or(Vec3::Y);
        let start = direction * (RADIUS as f32 * 2.0);
        match self.raycast(start, -direction, RADIUS as f32 * 2.0) {
            Some(hit) => start - direction * hit.t + direction * 0.05,
            None => direction * RADIUS as f32,
        }
    }

    /// Sets (or clears, with `None`) the cells within `radius` of `centre`
    /// and relights them. Returns the cells changed.
    pub fn brush(&mut self, centre: Vec3, radius: f32, fill: Option<u32>) -> usize {
        let lo = (centre - radius).floor().as_ivec3();
        let hi = (centre + radius).ceil().as_ivec3();
        let extent = CHUNKS * Cube16::EDGE as i32;
        let mut batch = EditBatch::new();
        for z in lo.z..=hi.z {
            for y in lo.y..=hi.y {
                for x in lo.x..=hi.x {
                    let p = IVec3::new(x, y, z);
                    let inside =
                        p.cmpge(IVec3::splat(-extent)).all() && p.cmplt(IVec3::splat(extent)).all();
                    if inside && (p.as_vec3() + 0.5 - centre).length() <= radius {
                        batch.set(self.block, p, fill.unwrap_or(u32::from(AIR)));
                    }
                }
            }
        }
        let result = self.grid.volume.apply(&batch, EditOptions::default());
        let cells: Vec<IVec3> = result.changes.iter().map(|c| c.voxel).collect();
        let light = self
            .light
            .on_edit(&mut self.grid.volume, &self.channels, &PlanetLight, &cells);
        self.dirty.extend(result.dirty.iter().copied().map(key));
        self.relit.extend(light.dirty().into_iter().map(key));
        cells.len()
    }

    /// The light of the planet and of the ships around it: the ships are in
    /// the planet's light and give theirs back, with their shadows.
    pub fn light_ships(&mut self, fleet: &mut Fleet) -> GridLightStats {
        let place = GridPlace::new(self.grid.transform, self.grid.cell_size);
        let mut host = VolumeHost::new(
            &mut self.grid.volume,
            &mut self.light,
            &self.channels,
            &PlanetLight,
        );
        let stats = light_grids(&mut host, place, &mut fleet.lit());
        self.relit.extend(host.dirty.into_iter().map(key));
        stats
    }

    /// Meshes the dirty chunks and reports the grid's placement and light.
    pub fn update_meshes(&mut self, out: &mut Vec<GeometryUpdate>) {
        out.push(GeometryUpdate::Grid {
            grid: PLANET,
            transform: self.grid.transform,
            cell_size: self.grid.cell_size,
        });
        for c in std::mem::take(&mut self.dirty) {
            let coord = IVec3::new(c.0, c.1, c.2);
            if !self.grid.volume.contains(coord) {
                continue;
            }
            let mut ids = Snapshot::new();
            self.grid.volume.snapshot(self.block, coord, 1, &mut ids);
            // The mesher reads 16-bit block ids.
            let mut blocks = Snapshot::new();
            let narrow = ids.data().iter().map(|&b| b as u16).collect();
            blocks.fill_with(ids.edge(), ids.pad(), ids.coord(), narrow);
            let mut mesh = MeshBuffers::new();
            self.extractor.extract(
                CulledInput {
                    blocks: &blocks,
                    orientation: None,
                    block_light: None,
                    sky_light: None,
                    colour_light: None,
                    opaque: &self.opaque,
                },
                &PlanetModels(&self.catalog),
                &CatalogFaces(&self.catalog),
                &VertexShade::default(),
                &CatalogLayers(&self.catalog),
                |_| true,
                &mut mesh,
            );
            if mesh.is_empty() {
                if self.meshed.remove(&c) {
                    out.push(GeometryUpdate::Remove {
                        grid: PLANET,
                        chunk: coord,
                        level: 0,
                    });
                }
                continue;
            }
            self.meshed.insert(c);
            self.relit.insert(c);
            out.push(GeometryUpdate::Upload {
                grid: PLANET,
                chunk: coord,
                level: 0,
                origin: coord * Cube16::EDGE as i32,
                scale: 1.0,
                mesh,
            });
        }
        for c in std::mem::take(&mut self.relit) {
            let chunk = IVec3::new(c.0, c.1, c.2);
            let light = self
                .light
                .brick(&self.grid.volume, &self.channels, &PlanetLight, chunk);
            if let Some(light) = light.filter(|_| self.meshed.contains(&c)) {
                out.push(GeometryUpdate::Light {
                    grid: PLANET,
                    chunk,
                    light,
                });
            }
        }
    }

    /// Block and sky light recomputed from scratch (a reference for tests of
    /// incremental relighting after edits).
    #[doc(hidden)]
    pub fn reference_light(&self) -> Volume<Cube16> {
        let mut volume = self.grid.volume.clone();
        let coords = volume.chunk_coords();
        for &c in &coords {
            if let Some(chunk) = volume.chunk_mut(c) {
                chunk.fill(self.block_light, 0);
                chunk.fill(self.sky_light, 0);
            }
        }
        LightEngine::new(self.light.config).light_chunks(
            &mut volume,
            &self.channels,
            &PlanetLight,
            &coords,
        );
        volume
    }

    /// Re-meshes every chunk (after the renderer was recreated).
    pub fn mark_all_dirty(&mut self) {
        self.meshed.clear();
        for c in self.grid.volume.chunk_coords() {
            self.dirty.insert(key(c));
        }
    }
}

const WALK: f32 = 5.0;
const GRAVITY: f32 = 18.0;
const JUMP: f32 = 7.5;
const EYE: f32 = 1.6;
/// The walker's body: spheres at these heights along up.
const BODY: [f32; 3] = [0.4, 0.95, 1.45];
const BODY_RADIUS: f32 = 0.38;

/// A person walking on the planet, in planet (voxel) space. Gravity pulls
/// toward the centre along the smooth radial up, so walking over an edge
/// tips you onto the next face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Walker {
    /// Feet position.
    pub position: Vec3,
    pub velocity: Vec3,
    /// The up the walker stands along (follows the planet's up).
    pub up: Vec3,
    /// The walking direction, kept perpendicular to `up`.
    pub heading: Vec3,
    /// Look angle above the heading (radians).
    pub pitch: f32,
    pub on_ground: bool,
    /// A wall stopped the last step's walk (the next step hops up it).
    pub blocked: bool,
}

impl Walker {
    /// A walker standing on the ground above `direction` from the centre,
    /// facing along `toward` (projected onto the ground).
    pub fn land(planet: &Planet, direction: Vec3, toward: Vec3) -> Self {
        let position = planet.surface_point(direction);
        let up = planet.up(position);
        let mut heading = toward - up * toward.dot(up);
        if heading.length_squared() < 1e-6 {
            heading = up.any_orthonormal_vector();
        }
        Self {
            position,
            velocity: Vec3::ZERO,
            up,
            heading: heading.normalize(),
            pitch: -0.15,
            on_ground: false,
            blocked: false,
        }
    }

    pub fn eye(&self) -> Vec3 {
        self.position + self.up * EYE
    }

    pub fn forward(&self) -> Vec3 {
        (self.heading * self.pitch.cos() + self.up * self.pitch.sin()).normalize()
    }

    /// One step: turn, walk, jump, fall toward the planet and push out of
    /// blocks. `look` is (yaw, pitch) in radians. Walking into a one-block
    /// step hops up it.
    pub fn step(&mut self, planet: &Planet, walk: [f32; 2], look: [f32; 2], jump: bool, dt: f32) {
        // Carry the heading round as up turns under the walker.
        let up = planet.up(self.position);
        let turn = Quat::from_rotation_arc(self.up, up);
        self.heading = turn * self.heading;
        self.up = up;
        self.heading = Quat::from_axis_angle(up, -look[0]) * self.heading;
        self.heading =
            (self.heading - up * self.heading.dot(up)).normalize_or(up.any_orthonormal_vector());
        self.pitch = (self.pitch + look[1]).clamp(-1.5, 1.5);
        let right = self.heading.cross(up);
        let wish = (self.heading * walk[0] + right * walk[1]).clamp_length_max(1.0) * WALK;
        let mut fall = self.velocity.dot(up) - GRAVITY * dt;
        let hop = self.blocked && wish != Vec3::ZERO;
        if (jump || hop) && self.on_ground {
            fall = JUMP;
        }
        self.velocity = wish + up * fall.max(-40.0);
        self.position += self.velocity * dt;
        self.on_ground = false;
        self.blocked = false;
        for _ in 0..3 {
            for height in BODY {
                let centre = self.position + up * height;
                let cell = centre.floor().as_ivec3();
                for dz in -1..=1 {
                    for dy in -1..=1 {
                        for dx in -1..=1 {
                            let c = cell + IVec3::new(dx, dy, dz);
                            if !planet.solid(c) {
                                continue;
                            }
                            let min = c.as_vec3();
                            let closest = centre.clamp(min, min + 1.0);
                            let away = centre - closest;
                            let distance = away.length();
                            if distance >= BODY_RADIUS {
                                continue;
                            }
                            let normal = if distance > 1e-5 { away / distance } else { up };
                            let push = normal * (BODY_RADIUS - distance);
                            self.position += push;
                            if normal.dot(up) > 0.5 {
                                self.on_ground = true;
                            } else if normal.dot(up).abs() < 0.5 && normal.dot(wish) < 0.0 {
                                self.blocked = true;
                            }
                            // Stop moving into the block.
                            let into = self.velocity.dot(normal);
                            if into < 0.0 {
                                self.velocity -= normal * into;
                            }
                        }
                    }
                }
            }
        }
    }
}
