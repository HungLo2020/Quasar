// What the game asks about the world.
// Part of `simulation.rs`, which includes it.

impl Simulation {
    fn touching(&self, mut pairs: Vec<Pair>) -> Vec<Pair> {
        let raw = self.world.raw();
        pairs.extend(
            raw.narrow_phase
                .contact_pairs()
                .filter(|p| p.has_any_active_contact())
                .filter_map(|p| pair(raw, p.collider1, p.collider2)),
        );
        pairs.extend(
            raw.narrow_phase
                .intersection_pairs()
                .filter(|(_, _, touching)| *touching)
                .filter_map(|(a, b, _)| pair(raw, a, b)),
        );
        pairs
    }

    pub fn cast_ray(
        &self,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        wanted: &dyn Fn(Entity) -> bool,
    ) -> Option<RayHit> {
        let raw = self.world.raw();
        let block = self.blocks.cast_ray(from, direction, distance, wanted);
        let distance = block.map_or(distance, |hit| hit.distance);
        let land = self.lands.cast_ray(from, direction, distance, wanted);
        let block = land.or(block);
        let distance = block.map_or(distance, |hit| hit.distance);
        let wanted = |handle: ColliderHandle, _: &rapier::geometry::Collider| {
            owner(raw, handle).is_some_and(|(own, e)| !self.is_ground(own, handle) && wanted(e))
        };
        let hit = self.world.raycast_filtered(
            vector(from).to_array(),
            vector(direction).to_array(),
            distance,
            true,
            QueryFilter {
                flags: QueryFilterFlags::EXCLUDE_SENSORS,
                predicate: Some(&wanted),
                ..Default::default()
            },
        );
        let Some(hit) = hit else {
            return block;
        };
        let (collider, entity) = owner(raw, hit.collider)?;
        let mut point = vec3(Vector::from_array(hit.point));
        if DIM == 2 {
            point.z = from.z;
        }
        Some(RayHit {
            entity,
            collider,
            distance: hit.distance,
            point,
            normal: vec3(Vector::from_array(hit.normal)),
        })
    }

    pub fn within(&self, center: Vec3, radius: f32) -> Vec<Entity> {
        if !center.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return Vec::new();
        }
        let at = Pose::from_translation(vector(center));
        self.within_shape(at, &SharedShape::ball(radius))
            .chain(self.blocks.within(center, radius))
            .chain(self.lands.within(center, radius))
            .collect()
    }

    pub fn within_box(&self, center: Vec3, half: Vec3, turn: Quat) -> Vec<Entity> {
        let fine = center.is_finite() && half.is_finite() && turn.is_finite();
        if !fine || half.min_element() <= 0.0 {
            return Vec::new();
        }
        let at = pose(Place { at: center, turn });
        self.within_shape(at, &cuboid(half * 2.0))
            .chain(self.blocks.within_box(center, half, turn))
            .chain(self.lands.within_box(center, half, turn))
            .collect()
    }

    /// Whether a collider of an entity is part of a block world or a
    /// landscape. Those are not everywhere, and hollow.
    fn is_ground(&self, e: Entity, handle: ColliderHandle) -> bool {
        (self.blocks.contains(e) || self.lands.contains(e))
            && !is_own(&self.colliders, e, handle)
    }

    /// Where the weight of an entity's body is.
    pub fn center_of_mass(&self, e: Entity) -> Option<Vec3> {
        let body = self.world.raw().bodies.get(self.bodies.get(&e)?.handle)?;
        Some(vec3(body.center_of_mass()))
    }

    /// The middle and half the size of an entity's collider, from the entity
    /// and turned with it.
    #[cfg(any(feature = "water", all(feature = "liquid", feature = "tilemap")))]
    pub fn bounds(&self, e: Entity) -> Option<(Vec3, Vec3)> {
        let entry = self.colliders.get(&e)?;
        let bounds = (self.world.raw().colliders.get(entry.handle)?.shape()).compute_local_aabb();
        let middle = offset_of(&entry.source.collider, &entry.source, entry.scale).translation;
        Some((
            vec3(middle) + vec3(bounds.center()),
            vec3(bounds.half_extents()),
        ))
    }

    /// The entities in a shape, other than those.
    fn within_shape(&self, at: Pose, shape: &SharedShape) -> impl Iterator<Item = Entity> + '_ {
        let raw = self.world.raw();
        let filter = QueryFilter {
            flags: QueryFilterFlags::EXCLUDE_SENSORS,
            ..Default::default()
        };
        let found: Vec<_> = raw
            .intersect_shape(at, shape.as_ref(), filter)
            .map(|(handle, _)| handle)
            .collect();
        let found = found.into_iter().filter_map(|h| Some((h, owner(raw, h)?)));
        found
            .filter(|(h, (own, _))| !self.is_ground(*own, *h))
            .map(|(_, (_, e))| e)
    }
}

/// Whether a collider is that of the entity's [`Collider`].
fn is_own(all: &BTreeMap<Entity, ColliderEntry>, e: Entity, handle: ColliderHandle) -> bool {
    all.get(&e).is_some_and(|own| own.handle == handle)
}

/// The entities of a collider and of what it belongs to.
fn owner(raw: &rapier::pipeline::PhysicsWorld, handle: ColliderHandle) -> Option<(Entity, Entity)> {
    let collider = raw.colliders.get(handle)?;
    let own = entity(collider.user_data)?;
    let body = collider
        .parent()
        .and_then(|b| entity(raw.bodies.get(b)?.user_data));
    Some((own, body.unwrap_or(own)))
}

fn pair(
    raw: &rapier::pipeline::PhysicsWorld,
    a: ColliderHandle,
    b: ColliderHandle,
) -> Option<Pair> {
    let trigger = raw.colliders.get(a)?.is_sensor() || raw.colliders.get(b)?.is_sensor();
    Some(Pair::new(owner(raw, a)?, owner(raw, b)?, trigger))
}
