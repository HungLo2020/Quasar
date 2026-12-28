//! Shadow maps of many lights in one texture, which are only drawn again when
//! something in them changed.
use super::*;
use crate::shadow_pass::{DrawMap, Gathered, ShadowPass};
use crate::shadows::{is_valid_view, record};
use quasar_frame::DepthArea;
use quasar_math::{Mat4, Vec3};

/// The least width of a map in a [`ShadowAtlas`], in pixels.
pub const SMALLEST_MAP: u32 = 128;

/// How large a [`ShadowAtlas`] may get.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasConfig {
    /// Width of a layer in pixels, and so the most that a map can have. A
    /// power of two from 128 to 4096.
    pub page: u32,
    /// The most layers. It has only as many as it needed so far.
    pub pages: u32,
    pub raster_bias: DepthBiasState,
}

impl Default for AtlasConfig {
    fn default() -> Self {
        Self {
            page: 2048,
            pages: 6,
            raster_bias: ShadowConfig::default().raster_bias,
        }
    }
}

impl AtlasConfig {
    /// Bytes of the texture with all of its layers.
    pub fn most_bytes(&self) -> u64 {
        u64::from(self.page).pow(2) * u64::from(self.pages.max(2)) * 4
    }

    /// Which width the maps of each light can have, so that all fit. A light
    /// that should be sharp comes before others. If there is too little room,
    /// lights get less than they ask for, the last ones first and all of them
    /// in turns. If even that is too much, the last ones get 0: no shadows.
    pub fn fit(&self, wanted: &[AtlasRequest]) -> Vec<u32> {
        let round = |size: u32| {
            size.clamp(SMALLEST_MAP, self.page)
                .checked_next_power_of_two()
                .map_or(self.page, |s| s.min(self.page))
        };
        let most: Vec<u32> = wanted.iter().map(|w| round(w.size)).collect();
        let mut sizes = most.clone();
        let room = u64::from(self.page).pow(2) * u64::from(self.pages);
        let area = |maps: usize, size: u32| maps as u64 * u64::from(size).pow(2);
        let mut used: u64 = (wanted.iter().zip(&sizes))
            .map(|(w, size)| area(w.maps, *size))
            .sum();
        let mut maps: usize = wanted.iter().map(|w| w.maps).sum();
        // Halved once, twice, and so on.
        let mut turn = 1;
        while used > room {
            let mut smaller = false;
            for (i, w) in wanted.iter().enumerate().rev() {
                let least = round(w.least).min(most[i]);
                if used > room && sizes[i] > least && sizes[i] == most[i] >> (turn - 1) {
                    used -= area(w.maps, sizes[i]) - area(w.maps, sizes[i] / 2);
                    sizes[i] /= 2;
                    smaller = true;
                }
            }
            turn += 1;
            if !smaller {
                break;
            }
        }
        for (i, w) in wanted.iter().enumerate().rev() {
            if used <= room && maps <= MAX_SHADOW_MAPS {
                break;
            }
            used -= area(w.maps, sizes[i]);
            maps -= w.maps;
            sizes[i] = 0;
        }
        sizes
    }

    fn validate(&self, gpu: &Gpu) -> GraphicsResult<()> {
        let limits = gpu.device.limits();
        if !self.page.is_power_of_two()
            || !(SMALLEST_MAP..=4096.min(limits.max_texture_dimension_2d)).contains(&self.page)
            || !(1..=limits.max_texture_array_layers).contains(&self.pages)
            || !shadow_pass::is_valid_bias(&self.raster_bias)
        {
            return Err(error(
                "a shadow atlas needs a page of 128 to 4096 pixels (a power of two), at least one of them, and a finite bias",
            ));
        }
        Ok(())
    }
}

/// What a light asks [`AtlasConfig::fit`] for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtlasRequest {
    /// How many maps it needs: 1 for a spot light, 6 for a point light.
    pub maps: usize,
    /// The width of each in pixels.
    pub size: u32,
    /// Rather none than smaller than this.
    pub least: u32,
}

/// One map that a frame needs. A light may have several, listed best first:
/// what is lit uses the first one that covers it.
#[derive(Clone, Copy, Debug)]
pub struct AtlasMap {
    /// Which of the [`Lighting::lights`] it belongs to.
    pub light_index: usize,
    /// World to the map's clip space, depth 0 to 1.
    pub view_projection: Mat4,
    pub settings: ShadowSettings,
    /// Width in pixels, from [`AtlasConfig::fit`].
    pub size: u32,
    /// The center and radius of all that the light reaches, if it doesn't
    /// reach everything. Finds what is in the map sooner.
    pub reach: Option<(Vec3, f32)>,
    /// Stands for all that you draw into the map yourself: as long as it is
    /// the same, that looks the same. `None` if that isn't known, so that the
    /// map is drawn again. 0 if there is nothing.
    pub others: Option<u64>,
}

/// A map that was drawn again.
#[derive(Clone, Debug)]
pub struct DrawnMap {
    /// Which of the maps.
    pub index: usize,
    /// Where to draw what casts shadows in it besides the meshes.
    pub depth: DepthArea,
}

/// The maps of one [`ShadowAtlas::prepare`].
pub struct PreparedAtlas {
    pub commands: CommandBuffer,
    pub stats: ShadowStats,
    pub(crate) binding: ShadowBinding,
    /// Those that are drawn again. The others stay as they are.
    pub drawn: Vec<DrawnMap>,
}

impl PreparedAtlas {
    pub fn binding(&self) -> &ShadowBinding {
        &self.binding
    }
}

/// A square in the texture that belongs to a map.
struct Tile {
    page: u32,
    at: [u32; 2],
    size: u32,
    view_projection: Mat4,
    gathered: Gathered,
    others: Option<u64>,
    /// Whether a map of this frame is in it.
    used: bool,
}

impl Tile {
    fn overlaps(&self, page: u32, at: [u32; 2], size: u32) -> bool {
        self.page == page
            && (0..2).all(|i| self.at[i] < at[i] + size && at[i] < self.at[i] + self.size)
    }
}

/// Shadow maps of many lights in one texture. Each has a square of its own
/// size. A map is drawn again only if its light or something in it changed.
///
/// Each frame, ask [`AtlasConfig::fit`] how large the maps can be, make their
/// matrices, and [`prepare`](Self::prepare) them.
pub struct ShadowAtlas {
    config: AtlasConfig,
    pass: ShadowPass,
    target: Option<ShadowTarget>,
    tiles: Vec<Tile>,
}

impl ShadowAtlas {
    pub fn new(gpu: &Gpu, config: AtlasConfig) -> GraphicsResult<Self> {
        config.validate(gpu)?;
        Ok(Self {
            pass: ShadowPass::new(gpu, config.raster_bias)?,
            config,
            target: None,
            tiles: Vec::new(),
        })
    }

    pub fn config(&self) -> AtlasConfig {
        self.config
    }

    /// The time in seconds for every later map, for casters with a
    /// [`shader`](ShadowCaster::shader).
    pub fn set_time(&mut self, seconds: f32) {
        self.pass.time = seconds;
    }

    /// Draws what is in the maps again wherever something changed since the
    /// last time. Draw your own things into [`PreparedAtlas::drawn`] after it.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        maps: &[AtlasMap],
        casters: &[ShadowCaster<'_>],
    ) -> GraphicsResult<PreparedAtlas> {
        let prepared = checked(gpu, || self.prepare_unchecked(gpu, maps, casters)).flatten();
        if prepared.is_err() {
            // Who knows what is in them.
            self.tiles.clear();
        }
        prepared
    }

    fn prepare_unchecked(
        &mut self,
        gpu: &Gpu,
        maps: &[AtlasMap],
        casters: &[ShadowCaster<'_>],
    ) -> GraphicsResult<PreparedAtlas> {
        let page = self.config.page;
        let is_valid = |m: &AtlasMap| {
            is_valid_view(m.light_index, &m.view_projection)
                && m.settings.is_valid()
                && m.size.is_power_of_two()
                && (SMALLEST_MAP..=page).contains(&m.size)
        };
        if maps.is_empty()
            || maps.len() > MAX_SHADOW_MAPS
            || !maps.iter().all(is_valid)
            || !casters.iter().all(ShadowCaster::is_valid)
        {
            return Err(error("invalid shadow map or caster"));
        }
        let mut seen = self.gather(maps, casters);
        let places = self.place(gpu, maps)?;
        let target = self.target.as_ref().expect("made by `place`");
        let mut drawn = Vec::new();
        let mut stats = ShadowStats {
            maps: maps.len(),
            allocated_depth_bytes: u64::from(page).pow(2) * target.layer_count() as u64 * 4,
            ..ShadowStats::default()
        };
        for (index, (map, tile)) in maps.iter().zip(&places).enumerate() {
            let tile = &mut self.tiles[*tile];
            let same =
                tile.others.is_some() && tile.others == map.others && tile.gathered == seen[index];
            if same {
                continue;
            }
            tile.others = map.others;
            std::mem::swap(&mut tile.gathered, &mut seen[index]);
            stats.draws += tile.gathered.draws();
            stats.triangles += tile.gathered.triangles();
            drawn.push(DrawnMap {
                index,
                depth: DepthArea {
                    view: target
                        .layer_view(tile.page as usize)
                        .expect("its layer")
                        .clone(),
                    area: Some([tile.at[0], tile.at[1], tile.size, tile.size]),
                },
            });
        }
        let mut encoder = gpu.encoder("shadow maps");
        if !drawn.is_empty() {
            let mut again: Vec<usize> = drawn.iter().map(|d| places[d.index]).collect();
            again.sort_unstable();
            let is_kept = |tile: &usize| again.binary_search(tile).is_err();
            let mut kept = vec![false; target.layer_count()];
            for tile in (0..self.tiles.len()).filter(is_kept) {
                kept[self.tiles[tile].page as usize] = true;
            }
            let page = |d: &&DrawnMap| self.tiles[places[d.index]].page as usize;
            let mut order: Vec<&DrawnMap> = drawn.iter().collect();
            order.sort_by_key(page);
            let to: Vec<_> = (order.iter())
                .map(|d| DrawMap {
                    gathered: &self.tiles[places[d.index]].gathered,
                    depth: d.depth.clone(),
                    clear: !kept[page(d)],
                })
                .collect();
            stats.uniform_upload_bytes = self.pass.draw(gpu, &mut encoder, &to)?;
        }
        let records = (maps.iter().zip(&places)).map(|(m, tile)| {
            let tile = &self.tiles[*tile];
            let part = |pixels: u32| pixels as f32 / page as f32;
            let area = [part(tile.at[0]), part(tile.at[1]), part(tile.size)];
            let place = (tile.page as usize, area, tile.size);
            record(m.light_index, &m.view_projection, &m.settings, place)
        });
        Ok(PreparedAtlas {
            binding: ShadowBinding {
                view: target.texture_view().clone(),
                records: records.collect(),
            },
            commands: encoder.finish(),
            stats,
            drawn,
        })
    }

    /// What each map shows.
    fn gather(&self, maps: &[AtlasMap], casters: &[ShadowCaster<'_>]) -> Vec<Gathered> {
        let spheres: Vec<(Vec3, f32)> = casters.iter().map(sphere).collect();
        let mut out = Vec::with_capacity(maps.len());
        // The maps of a light mostly follow each other and reach as far.
        for of_light in maps.chunk_by(|a, b| a.reach.is_some() && a.reach == b.reach) {
            let near: Vec<&ShadowCaster<'_>> = match of_light[0].reach {
                Some((center, radius)) => (casters.iter().zip(&spheres))
                    .filter(|(_, (at, size))| {
                        at.distance_squared(center) <= (size + radius).powi(2)
                    })
                    .map(|(c, _)| c)
                    .collect(),
                None => casters.iter().collect(),
            };
            for map in of_light {
                let frustum = quasar_math::Frustum::new(map.view_projection);
                let sees = |c: &&ShadowCaster<'_>| {
                    let (min, max) = c.mesh.local_bounds();
                    frustum.sees_box_in(&c.model, min.into(), max.into())
                };
                let seen = near.iter().copied().filter(sees);
                out.push(self.pass.gather(map.view_projection, seen, true));
            }
        }
        out
    }

    /// Finds the tile of each map, or makes one.
    fn place(&mut self, gpu: &Gpu, maps: &[AtlasMap]) -> GraphicsResult<Vec<usize>> {
        self.tiles.iter_mut().for_each(|t| t.used = false);
        let mut places = vec![usize::MAX; maps.len()];
        for (place, map) in places.iter_mut().zip(maps) {
            let own = |t: &Tile| {
                !t.used && t.size == map.size && t.view_projection == map.view_projection
            };
            if let Some(i) = self.tiles.iter().position(own) {
                self.tiles[i].used = true;
                *place = i;
            }
        }
        // Large ones first: then there is always room for the small ones.
        let mut new: Vec<usize> = (0..maps.len())
            .filter(|i| places[*i] == usize::MAX)
            .collect();
        new.sort_by_key(|i| std::cmp::Reverse(maps[*i].size));
        let mut there = self.target.as_ref().map_or(0, |t| t.layer_count() as u32);
        let mut wanted = there;
        for i in new {
            let map = &maps[i];
            let found = self.find_room(map.size, wanted).or_else(|| {
                // What another frame needed, before more memory.
                self.tiles.iter().any(|t| !t.used).then(|| {
                    self.forget_unused(&mut places);
                    self.find_room(map.size, wanted)
                })?
            });
            let found = found.or_else(|| {
                let one_more = (wanted < self.config.pages).then_some((wanted, [0, 0]));
                wanted += u32::from(one_more.is_some());
                one_more
            });
            let Some((page, at)) = found else {
                // There is room, but in pieces.
                return self.start_over(gpu, maps);
            };
            places[i] = self.tiles.len();
            self.tiles.push(Tile::new(map, page, at));
        }
        if wanted > there {
            there = wanted.max(2);
            self.grow(gpu, there)?;
        }
        Ok(places)
    }

    fn forget_unused(&mut self, places: &mut [usize]) {
        let mut kept = 0;
        let new: Vec<usize> = (self.tiles.iter())
            .map(|t| {
                kept += usize::from(t.used);
                kept.wrapping_sub(1)
            })
            .collect();
        self.tiles.retain(|t| t.used);
        for place in places.iter_mut().filter(|p| **p != usize::MAX) {
            *place = new[*place];
        }
    }

    /// Puts all maps next to each other.
    fn start_over(&mut self, gpu: &Gpu, maps: &[AtlasMap]) -> GraphicsResult<Vec<usize>> {
        self.tiles.clear();
        let mut order: Vec<usize> = (0..maps.len()).collect();
        order.sort_by_key(|i| std::cmp::Reverse(maps[*i].size));
        let mut places = vec![0; maps.len()];
        for i in order {
            let map = &maps[i];
            let Some((page, at)) = self.find_room(map.size, self.config.pages) else {
                self.tiles.clear();
                return Err(error(
                    "the shadow maps don't fit: ask `AtlasConfig::fit` first",
                ));
            };
            places[i] = self.tiles.len();
            self.tiles.push(Tile::new(map, page, at));
        }
        let pages = self.tiles.iter().map(|t| t.page + 1).max().unwrap_or(0);
        if self
            .target
            .as_ref()
            .is_none_or(|t| t.layer_count() < pages as usize)
        {
            self.grow(gpu, pages.max(2))?;
        }
        Ok(places)
    }

    /// A free square in the first `pages` layers.
    fn find_room(&self, size: u32, pages: u32) -> Option<(u32, [u32; 2])> {
        let places = self.config.page / size;
        let all = (0..pages)
            .flat_map(|page| (0..places * places).map(move |i| (page, i)))
            .map(|(page, i)| (page, [i % places * size, i / places * size]));
        let mut free =
            all.filter(|(page, at)| !self.tiles.iter().any(|t| t.overlaps(*page, *at, size)));
        free.next()
    }

    /// A texture with more layers. All maps have to be drawn again.
    fn grow(&mut self, gpu: &Gpu, pages: u32) -> GraphicsResult<()> {
        let texture = gpu.device.create_texture(&TextureDescriptor {
            label: Some("shadow atlas"),
            size: Extent3d {
                width: self.config.page,
                height: self.config.page,
                depth_or_array_layers: pages,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Depth32Float,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        self.target = Some(ShadowTarget::from_texture(&texture)?);
        self.tiles.iter_mut().for_each(|t| t.others = None);
        Ok(())
    }

    /// Forgets a texture, so that its memory is free once nothing else holds
    /// it.
    pub fn remove_texture(&mut self, view: &TextureView) {
        self.pass.forget(view);
        self.tiles.retain(|t| !t.gathered.shows(view));
    }

    /// Draws all maps again the next time, and frees the texture until then.
    pub fn clear(&mut self) {
        self.pass.clear();
        self.tiles.clear();
        self.target = None;
    }
}

impl Tile {
    fn new(map: &AtlasMap, page: u32, at: [u32; 2]) -> Self {
        Self {
            page,
            at,
            size: map.size,
            view_projection: map.view_projection,
            gathered: Gathered::default(),
            others: None,
            used: true,
        }
    }
}

/// A sphere around a mesh, in the world.
fn sphere(c: &ShadowCaster<'_>) -> (Vec3, f32) {
    let (min, max) = c.mesh.local_bounds();
    let (min, max) = (Vec3::from(min), Vec3::from(max));
    let half = (max - min) / 2.0;
    let side = |along: Vec3| c.model.transform_vector3(along).length();
    // No corner is further away, whatever the matrix does.
    let radius = side(Vec3::X * half.x) + side(Vec3::Y * half.y) + side(Vec3::Z * half.z);
    (c.model.transform_point3((min + max) / 2.0), radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(maps: usize, size: u32, least: u32) -> AtlasRequest {
        AtlasRequest { maps, size, least }
    }

    #[test]
    fn what_fits_gets_what_it_asks_for() {
        let config = AtlasConfig::default();
        let wanted = [ask(3, 2048, 512), ask(6, 900, 128), ask(1, 5000, 128)];
        assert_eq!(config.fit(&wanted), [2048, 1024, 2048]);
        assert_eq!(config.fit(&[ask(1, 1, 1)]), [SMALLEST_MAP]);
        assert!(config.fit(&[]).is_empty());
    }

    #[test]
    fn the_least_important_shrink_first_and_all_in_turns() {
        let config = AtlasConfig::default();
        let sun = ask(3, 2048, 512);
        let lamp = ask(6, 1024, 128);
        // Three layers are left, and a lamp takes one and a half.
        assert_eq!(config.fit(&[sun, lamp, lamp]), [2048, 1024, 1024]);
        assert_eq!(config.fit(&[sun, lamp, lamp, lamp]), [2048, 1024, 512, 512],);
        let many = config.fit(&[&[sun][..], &[lamp; 40]].concat());
        assert!(many.iter().all(|s| *s > 0), "{many:?}");
        let used = |sizes: &[u32], maps: &[usize]| -> u64 {
            let area = |(s, m): (&u32, &usize)| u64::from(*s).pow(2) * *m as u64;
            sizes.iter().zip(maps).map(area).sum()
        };
        let maps = [&[3][..], &[6; 40]].concat();
        assert!(used(&many, &maps) <= 6 * 2048 * 2048);
        assert!(many[1..].is_sorted_by(|a, b| a >= b));
    }

    #[test]
    fn without_room_the_last_ones_have_none() {
        let config = AtlasConfig {
            page: 512,
            pages: 1,
            ..AtlasConfig::default()
        };
        // 16 maps of 128 pixels.
        let sizes = config.fit(&[ask(6, 512, 128); 4]);
        assert_eq!(sizes, [128, 128, 0, 0]);
        // Never more than a pass can have.
        let sizes = AtlasConfig {
            pages: 64,
            ..AtlasConfig::default()
        }
        .fit(&[ask(6, 128, 128); 100]);
        assert_eq!(
            sizes.iter().filter(|s| **s > 0).count(),
            MAX_SHADOW_MAPS / 6
        );
    }
}
