// The colliders of tile maps.
// Part of `simulation.rs`, which includes it.

impl Simulation {
    /// Makes the platforms and ladders of a tile map anew: all of them, or
    /// those in chunks that `changed`.
    fn tile_extras(
        &mut self,
        grid: &quasar_tilemap::Grid,
        e: Entity,
        changed: Option<&BTreeSet<(i32, i32)>>,
    ) {
        let Some(entry) = self.colliders.get_mut(&e) else {
            return;
        };
        let Some(Drawn::Tiles(size, _)) = entry.source.drawn else {
            return;
        };
        let raw = self.world.raw_mut();
        let Some(tiles) = raw.colliders.get(entry.handle) else {
            return;
        };
        let (groups, material) = (tiles.collision_groups(), *tiles.material());
        let collider = &entry.source.collider;
        let base = pose(entry.place) * offset_of(collider, &entry.source, entry.scale);
        let size = Vec3::new(size[0], size[1], size[0])
            * Vec3::new(entry.scale.x, entry.scale.y, entry.scale.x);
        let parent = entry.source.body.and_then(|b| self.bodies.get(&b)).map(|b| b.handle);
        let chunks: BTreeSet<(i32, i32)> = match changed {
            // What is on top of a ladder may be in the chunk above.
            Some(changed) => changed.iter().flat_map(|&(x, y)| [(x, y), (x, y + 1)]).collect(),
            None => {
                let all = entry.tiles.keys().map(|(_, at)| *at);
                all.chain(entry.extras.keys().copied()).collect()
            }
        };
        for at in chunks {
            for old in entry.extras.remove(&at).into_iter().flatten() {
                raw.remove_collider(old);
            }
            if collider.trigger || collider.climb {
                continue;
            }
            let part = |x: i32, y: i32, wide: i32, high: i32| {
                let tiles = Vec3::new(wide as f32, high as f32, 1.0);
                let middle = Vec3::new(
                    x as f32 + tiles.x / 2.0,
                    -(y as f32 + tiles.y / 2.0),
                    0.5,
                );
                ColliderBuilder::new(cuboid(tiles * size))
                    .position(base * Pose::from_translation(vector(middle * size)))
            };
            let platforms = grid.platforms_in_chunk(at).into_iter().map(|(x, y, count)| {
                part(x, y, count, 1)
                    .friction(material.friction)
                    .friction_combine_rule(material.friction_combine_rule)
                    .restitution(material.restitution)
                    .restitution_combine_rule(material.restitution_combine_rule)
                    .density(0.0)
                    .collision_groups(groups)
                    .active_collision_types(
                        ActiveCollisionTypes::all() - ActiveCollisionTypes::FIXED_FIXED,
                    )
                    .active_hooks(ONE_WAY)
                    .user_data(data(e, false))
            });
            // Climbing asks for them; they don't have to notice anything.
            let ladders = grid.ladders_in_chunk(at).into_iter().map(|(x, y, count)| {
                part(x, y, 1, count)
                    .sensor(true)
                    .collision_groups(InteractionGroups::none())
                    .user_data(data(e, true))
            });
            let made: Vec<ColliderHandle> = platforms
                .chain(ladders)
                .map(|built| raw.insert_collider(built, parent))
                .collect();
            if !made.is_empty() {
                entry.extras.insert(at, made);
            }
        }
    }
}

/// The tiles of a map as something to collide with.
fn drawn_tiles(world: &World, e: Entity) -> Option<Drawn> {
    let map = world.get::<quasar_components::TileMap>(e)?;
    let size = map.tile_size.abs();
    // Without its grid, the map is missing or on its way.
    let (shape, id) = world
        .get::<crate::tilemap::TileGrid>(e)
        .map_or((1.0, u64::MAX), |g| (g.shape(), g.id()));
    Some(Drawn::Tiles([size, size * shape], id))
}

/// The solid tiles in a chunk's area and whether each place is one.
fn solid_tiles(
    grid: &quasar_tilemap::Grid,
    at: (i32, i32),
) -> impl Iterator<Item = (rapier::parry::math::IVector, bool)> {
    use quasar_tilemap::CHUNK_SIZE as SIZE;
    let all = grid.solid_in_chunk(at).into_iter().enumerate();
    all.map(move |(i, solid)| {
        let i = i as i32;
        (tile(at.0 * SIZE + i % SIZE, at.1 * SIZE + i / SIZE), solid)
    })
}

/// The solid tiles of a map as one shape. Rapier knows which of their sides
/// touch another tile, so nothing gets caught on the seams.
fn solid(
    grid: &quasar_tilemap::Grid,
    size: [f32; 2],
    scale: Vec3,
) -> Result<SharedShape, String> {
    let size = Vec3::new(size[0], size[1], size[0]) * Vec3::new(scale.x, scale.y, scale.x);
    if !size.is_finite() || size.min_element() <= 1e-5 {
        return Err("its size must be more than 0".into());
    }
    let chunks: BTreeSet<_> = seen(grid).into_keys().map(|(_, at)| at).collect();
    let tiles: Vec<_> = chunks
        .into_iter()
        .flat_map(|at| solid_tiles(grid, at))
        .filter_map(|(at, solid)| solid.then_some(at))
        .collect();
    Ok(SharedShape::voxels(vector(size), &tiles))
}

/// Brings a map's collider up to date with the tiles that changed. Returns
/// the chunks they are in.
fn dig(
    grid: &quasar_tilemap::Grid,
    old: &mut SeenTiles,
    collider: &mut rapier::geometry::Collider,
) -> BTreeSet<(i32, i32)> {
    let now = seen(grid);
    if now == *old {
        return BTreeSet::new();
    }
    let changed: BTreeSet<_> = now
        .iter()
        .filter(|(k, v)| old.get(k) != Some(v))
        .chain(old.iter().filter(|(k, _)| !now.contains_key(k)))
        .map(|((_, at), _)| *at)
        .collect();
    *old = now;
    if let Some(voxels) = collider.shape_mut().as_voxels_mut() {
        for (at, solid) in changed.iter().flat_map(|at| solid_tiles(grid, *at)) {
            let was = voxels.voxel_state(at).is_some_and(|s| !s.is_empty());
            if was != solid {
                voxels.set_voxel(at, solid);
            }
        }
    }
    changed
}
