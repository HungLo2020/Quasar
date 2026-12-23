// What the colliders of entities are made from.
// Part of `simulation.rs`, which includes it.

impl Simulation {
    /// Makes or updates an entity's collider. Returns the bodies whose
    /// weight changed.
    fn place_collider(&mut self, world: &World, e: Entity, root: &AssetFiles) -> Vec<Entity> {
        let (Some(collider), Some(global)) =
            (world.get::<Collider>(e), world.get::<GlobalTransform>(e))
        else {
            return Vec::new();
        };
        let body = std::iter::successors(Some(e), |e| world.get::<ChildOf>(*e).map(ChildOf::parent))
            .find(|e| self.bodies.contains_key(e));
        let (scale, turn, at) = global.0.to_scale_rotation_translation();
        if !at.is_finite() || !turn.is_finite() || !scale.is_finite() {
            self.failed
                .insert(e, format!("{}: its transform is not a number", name(world, e)));
            return Vec::new();
        }
        let scale = scale.abs();
        let mut now = Place { at, turn };
        if let Some(body) = body {
            let base = world
                .get::<GlobalTransform>(body)
                .map_or(Quat::IDENTITY, |g| g.0.to_scale_rotation_translation().1);
            let from = world
                .get::<GlobalTransform>(body)
                .map_or(Vec3::ZERO, |g| g.translation());
            now = Place {
                at: base.inverse() * (at - from),
                turn: base.inverse() * turn,
            };
        }
        let source = Source {
            drawn: match collider.shape {
                #[cfg(feature = "tilemap")]
                ColliderShape::Auto if world.get::<quasar_components::TileMap>(e).is_some() => {
                    drawn_tiles(world, e)
                }
                ColliderShape::Auto => world
                    .get::<Mesh>(e)
                    .map(|m| Drawn::Mesh(m.shape.clone()))
                    .or_else(|| world.get::<Sprite>(e).map(|s| Drawn::Sprite(s.size))),
                _ => None,
            },
            exact: !(collider.trigger || collider.climb)
                && body.is_none_or(|b| self.bodies[&b].kind == BodyKind::Static),
            collider: collider.clone(),
            body,
        };
        let same = self.colliders.get_mut(&e).filter(|entry| {
            entry.source == source && close(entry.scale, scale) && !self.failed.contains_key(&e)
        });
        if let Some(entry) = same {
            let moved = !entry.place.near(&now);
            if moved {
                entry.place = now;
                let offset = offset_of(collider, &source, scale);
                if let Some(c) = self.world.raw_mut().colliders.get_mut(entry.handle) {
                    let at = pose(now) * offset;
                    if body.is_some() {
                        c.set_position_wrt_parent(at);
                    } else {
                        c.set_position(at);
                    }
                }
            }
            #[cfg(feature = "tilemap")]
            if let (Some(grid), Some(Drawn::Tiles(..))) =
                (world.get::<crate::tilemap::TileGrid>(e), &entry.source.drawn)
                && let Some(c) = self.world.raw_mut().colliders.get_mut(entry.handle)
            {
                let dug = dig(grid, &mut entry.tiles, c);
                if moved {
                    self.tile_extras(grid, e, None);
                } else if !dug.is_empty() {
                    self.tile_extras(grid, e, Some(&dug));
                }
                return body.filter(|_| !dug.is_empty()).into_iter().collect();
            }
            return Vec::new();
        }
        let mut weigh: Vec<Entity> = body.into_iter().collect();
        if let Some(old) = self.colliders.remove(&e) {
            self.remove(&old);
            weigh.extend(old.source.body.filter(|b| self.bodies.contains_key(b)));
        }
        #[cfg(feature = "tilemap")]
        let mut tiles = SeenTiles::new();
        let made = match &source.drawn {
            #[cfg(feature = "tilemap")]
            Some(Drawn::Tiles(size, _)) => world
                .get::<crate::tilemap::TileGrid>(e)
                .ok_or_else(|| "its map is not loaded".to_owned())
                .and_then(|grid| {
                    tiles = seen(grid);
                    solid(grid, *size, scale)
                }),
            _ => shape(&source, scale, &mut self.hulls, root),
        };
        let shape = match made {
            Ok(shape) => shape,
            Err(why) => {
                self.failed
                    .insert(e, format!("{}: no collider: {why}", name(world, e)));
                return weigh;
            }
        };
        self.failed.remove(&e);
        let groups = self.groups(collider);
        let built = ColliderBuilder::new(shape)
            .position(pose(now) * offset_of(collider, &source, scale))
            .sensor(collider.trigger || collider.climb)
            .friction(collider.friction.max(0.0))
            .friction_combine_rule(CoefficientCombineRule::Min)
            .restitution(collider.bounce.max(0.0))
            .restitution_combine_rule(CoefficientCombineRule::Max)
            .collision_groups(groups)
            .active_collision_types(
                ActiveCollisionTypes::all() - ActiveCollisionTypes::FIXED_FIXED,
            )
            .active_hooks(if collider.one_way {
                ONE_WAY
            } else {
                ActiveHooks::empty()
            })
            .user_data(data(e, collider.climb));
        let parent = body.map(|b| self.bodies[&b].handle);
        let handle = self.world.raw_mut().insert_collider(built, parent);
        self.colliders.insert(
            e,
            ColliderEntry {
                handle,
                source,
                scale,
                place: now,
                #[cfg(feature = "tilemap")]
                tiles,
                #[cfg(feature = "tilemap")]
                extras: BTreeMap::new(),
            },
        );
        #[cfg(feature = "tilemap")]
        if let Some(grid) = world.get::<crate::tilemap::TileGrid>(e) {
            self.tile_extras(grid, e, None);
        }
        weigh
    }

    fn remove(&mut self, entry: &ColliderEntry) {
        self.world.remove_collider(entry.handle);
        #[cfg(feature = "tilemap")]
        for handle in entry.extras.values().flatten() {
            self.world.remove_collider(*handle);
        }
    }

    /// The groups a collider is in and meets: a bit for each layer name.
    fn groups(&mut self, collider: &Collider) -> InteractionGroups {
        if self.layers.is_empty() {
            self.layers.push(String::new());
        }
        let mut bit = |name: &String| {
            let at = self.layers.iter().position(|l| l == name).unwrap_or_else(|| {
                self.layers.push(name.clone());
                if self.layers.len() == 33 {
                    eprintln!("physics: more than 31 layers; the later ones act as one");
                }
                self.layers.len() - 1
            });
            Group::from_bits_truncate(1 << at.min(31))
        };
        let own = bit(&collider.layer);
        let ignored = collider
            .ignores
            .iter()
            .fold(Group::empty(), |all, l| all | bit(l));
        InteractionGroups::new(own, !ignored, InteractionTestMode::And)
    }
}

/// Where a shape's centre is from its entity.
fn offset_of(collider: &Collider, source: &Source, scale: Vec3) -> Pose {
    let mut at = Vec3::from_array(collider.offset) * scale;
    // The top of a plane is its surface.
    if source.drawn == Some(Drawn::Mesh(Shape::Plane)) {
        at.y -= SHEET / 2.0;
    }
    // Tiles are as deep as they are wide, half of it in front.
    #[cfg(feature = "tilemap")]
    if let Some(Drawn::Tiles([wide, _], _)) = source.drawn {
        at.z -= wide * scale.x / 2.0;
    }
    Pose::from_translation(vector(at))
}

/// How thick a flat shape's collider is.
const SHEET: f32 = 0.1;

fn shape(
    source: &Source,
    scale: Vec3,
    hulls: &mut Hulls,
    root: &AssetFiles,
) -> Result<SharedShape, String> {
    let wide = if DIM == 2 {
        scale.x
    } else {
        scale.x.max(scale.z)
    };
    let round = |radius: f32, height: f32| (radius * wide, height * scale.y);
    let sizes = |values: &[f32]| {
        if values.iter().all(|v| v.is_finite() && *v > 1e-5) {
            Ok(())
        } else {
            Err("its size must be more than 0".to_owned())
        }
    };
    let cuboid = |size: Vec3| {
        sizes(&size.to_array()[..DIM])?;
        Ok(cuboid(size))
    };
    let sphere = |radius: f32| {
        let radius = radius * if DIM == 2 { wide.max(scale.y) } else { scale.max_element() };
        sizes(&[radius])?;
        Ok(SharedShape::ball(radius))
    };
    let cylinder = |radius: f32, height: f32| {
        let (radius, height) = round(radius, height);
        sizes(&[radius, height])?;
        Ok(cylinder(radius, height))
    };
    match &source.collider.shape {
        ColliderShape::Box { size } => cuboid(Vec3::from_array(*size) * scale),
        ColliderShape::Sphere { radius } => sphere(*radius),
        ColliderShape::Cylinder { radius, height } => cylinder(*radius, *height),
        ColliderShape::Capsule { radius, height } => {
            let (radius, height) = round(*radius, *height);
            sizes(&[radius, height])?;
            let half = height / 2.0 - radius;
            Ok(if half > 1e-5 {
                SharedShape::capsule_y(half, radius)
            } else {
                SharedShape::ball(radius)
            })
        }
        ColliderShape::Auto => match &source.drawn {
            #[cfg(feature = "tilemap")]
            Some(Drawn::Tiles(..)) => Err("its tiles are made elsewhere".into()),
            None => Err("its shape is `auto`, and it has no Mesh or Sprite to take it from".into()),
            Some(Drawn::Sprite(size)) => {
                cuboid(Vec3::new(size[0] * scale.x, size[1] * scale.y, SHEET))
            }
            Some(Drawn::Mesh(Shape::Cube)) => cuboid(scale),
            Some(Drawn::Mesh(Shape::Sphere)) => sphere(0.5),
            Some(Drawn::Mesh(Shape::Cylinder)) => cylinder(0.5, 1.0),
            Some(Drawn::Mesh(Shape::Plane)) => cuboid(Vec3::new(scale.x, SHEET, scale.z)),
            Some(Drawn::Mesh(Shape::Quad)) => cuboid(Vec3::new(scale.x, scale.y, SHEET)),
            Some(Drawn::Mesh(Shape::Model(path))) => {
                let hull = hulls
                    .get(root, path, models::load)
                    .content
                    .clone()
                    .map_err(|e| format!("{path}: {e}"))?;
                model(&hull, scale, source.exact).map_err(|e| format!("{path}: {e}"))
            }
        },
    }
}
