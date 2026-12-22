//! Liquid in tile maps that flows while the game plays.
use super::*;
use quasar_components::multiplayer::Replica;
use quasar_components::physics::{Collider, ColliderShape};
use quasar_components::{Floats, InLevel, InLiquid, Sprite};
use quasar_ecs::message::MessageWriter;
use quasar_runtime::Clock;
use quasar_tilemap::{Layout, LiquidRules, Liquids};

/// Two different liquids touch, and one of them would like to flow to where
/// the other is. What comes of it, such as stone, is up to the game.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct LiquidsMet {
    pub map: Entity,
    pub at: (i32, i32),
    pub liquid: String,
    pub other_at: (i32, i32),
    pub other: String,
}

/// Liquid came to a place that has a tile which isn't solid: a torch goes
/// out, a flower is washed away.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct LiquidReached {
    pub map: Entity,
    pub at: (i32, i32),
    pub liquid: String,
}

/// Something that [`Floats`] came into a liquid or left it.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct LiquidTouched {
    pub entity: Entity,
    pub liquid: String,
    /// It came in; otherwise it left.
    pub entered: bool,
}

/// The liquid of the [`TileGrid`] on the same entity, as it flows. It is
/// there when the map names a file of liquids.
#[derive(Component)]
pub struct TileLiquids {
    liquids: Liquids,
    rules: LiquidRules,
    /// Which loading of the map it is for.
    id: u64,
    /// The grid as it was left in the last tick.
    seen: Option<Grid>,
    work: usize,
}

impl TileLiquids {
    /// How many places may still change. 0 when all liquid is still.
    pub fn awake(&self) -> usize {
        self.liquids.awake()
    }

    /// How many places were looked at in the last tick.
    pub fn work(&self) -> usize {
        self.work
    }
}

/// `PreTick`, after the chunks of worlds came in: moves the liquids.
#[allow(clippy::type_complexity)]
pub(super) fn flow_liquids(
    clock: Option<Res<Clock>>,
    mut maps: Query<(Entity, &mut TileGrid, Option<&mut TileLiquids>), Without<Replica>>,
    orphans: Query<Entity, (With<TileLiquids>, Without<TileGrid>)>,
    mut met: MessageWriter<LiquidsMet>,
    mut reached: MessageWriter<LiquidReached>,
    mut commands: Commands,
) {
    for entity in &orphans {
        commands.entity(entity).remove::<TileLiquids>();
    }
    let ticks = clock.map_or(60.0, |c| 1.0 / c.step_duration().as_secs_f32().max(1e-6));
    for (map, mut grid, state) in &mut maps {
        let Some(rules) = grid.liquid_rules() else {
            if state.is_some() {
                commands.entity(map).remove::<TileLiquids>();
            }
            continue;
        };
        let start = || TileLiquids {
            liquids: Liquids::new(Layout::Tiles, rules.flows(ticks)),
            rules: rules.clone(),
            id: grid.id,
            seen: None,
            work: 0,
        };
        let mut new = None;
        let mut state = state;
        let state = match &mut state {
            Some(state) => {
                if state.id != grid.id {
                    **state = start();
                }
                &mut **state
            }
            None => new.insert(start()),
        };
        // What flows doesn't make the map look changed: its tiles are not.
        let grid = &mut grid.bypass_change_detection().grid;
        let same = state.seen.as_ref().is_some_and(|seen| {
            (seen.version(), seen.liquid_version()) == (grid.version(), grid.liquid_version())
                && seen.loaded().count() == grid.loaded().count()
        });
        if !same {
            grid.wake_since(state.seen.as_ref(), &mut state.liquids);
        }
        let done = state.liquids.tick(grid, state.rules.work.max(1) as usize);
        state.work = done.work;
        if !same || done.work > 0 {
            state.seen = Some(grid.clone());
        }
        let name = |kind: u8| {
            let kind = state.rules.kind(kind);
            kind.map_or_else(String::new, |(name, _)| name.to_owned())
        };
        for m in state.liquids.take_meetings() {
            met.write(LiquidsMet {
                map,
                at: (m.at[0], m.at[1]),
                liquid: name(m.kind),
                other_at: (m.other_at[0], m.other_at[1]),
                other: name(m.other),
            });
        }
        for [x, y, _] in state.liquids.take_reached() {
            if (0..grid.layers().len()).any(|l| grid.tile(l, x, y) != 0) {
                let liquid = name(grid.liquid(x, y).kind());
                reached.write(LiquidReached {
                    map,
                    at: (x, y),
                    liquid,
                });
            }
        }
        if let Some(new) = new {
            commands.entity(map).insert(new);
        }
    }
}

/// The middle and half the size of something that floats, in the world.
fn bounds(
    floats: &Floats,
    place: &GlobalTransform,
    collider: Option<&Collider>,
    sprite: Option<&Sprite>,
) -> (Vec3, Vec3) {
    let (scale, _, at) = place.0.to_scale_rotation_translation();
    let mut middle = at;
    let shape = collider.map_or(&ColliderShape::Auto, |c| &c.shape);
    let size = match (floats.size, shape) {
        ([w, h], _) if w > 0.0 && h > 0.0 => return (at, Vec3::new(w, h, 0.0) / 2.0),
        (_, ColliderShape::Box { size }) => [size[0], size[1]],
        (_, ColliderShape::Sphere { radius }) => [radius * 2.0; 2],
        (_, ColliderShape::Capsule { radius, height })
        | (_, ColliderShape::Cylinder { radius, height }) => [radius * 2.0, *height],
        (_, ColliderShape::Auto) => sprite.map_or([1.0; 2], |s| s.size),
    };
    if let Some(collider) = collider {
        middle = place.0.transform_point3(Vec3::from_array(collider.offset));
    }
    let half = Vec3::new(size[0], size[1], 0.0) * scale.abs() / 2.0;
    (middle, half)
}

/// `PreTick`, after the liquids moved: tells what floats how deep it is in.
#[allow(clippy::type_complexity)]
pub(super) fn wet(
    maps: Query<(&TileMap, &TileGrid, &GlobalTransform, &InLevel), With<TileLiquids>>,
    mut things: Query<(
        Entity,
        &Floats,
        &mut InLiquid,
        &GlobalTransform,
        Option<&Collider>,
        Option<&Sprite>,
        &InLevel,
    )>,
    mut touched: MessageWriter<LiquidTouched>,
) {
    if maps.is_empty() {
        return;
    }
    for (entity, floats, mut state, place, collider, sprite, level) in &mut things {
        let (middle, half) = bounds(floats, place, collider, sprite);
        let mut now = InLiquid::default();
        for (map, grid, at, _) in maps.iter().filter(|(.., l)| *l == level) {
            let inverse = at.0.inverse();
            let size = Vec3::new(map.tile_size, map.tile_size * grid.shape(), 1.0);
            let middle = inverse.transform_point3(middle) / size * Vec3::new(1.0, -1.0, 1.0);
            let across = at.0.matrix3.x_axis.length().max(1e-6);
            let half = half / across / size.abs();
            if !(middle.is_finite() && half.is_finite()) || half.max_element() > 1e3 {
                continue;
            }
            let (least, most) = ((middle - half).to_array(), (middle + half).to_array());
            let found = Layout::Tiles.in_liquid(&grid.grid, least, most);
            if let Some((kind, depth)) = found.filter(|(_, depth)| *depth > now.depth)
                && let Some((name, kind)) = grid.liquid_rules().and_then(|r| r.kind(kind))
            {
                now = InLiquid {
                    liquid: name.to_owned(),
                    depth,
                    density: kind.density,
                    drag: kind.drag,
                };
            }
        }
        // A film on the ground wets no feet.
        if now.depth < 0.02 {
            now = InLiquid::default();
        }
        if state.liquid != now.liquid {
            for (liquid, entered) in [(&state.liquid, false), (&now.liquid, true)] {
                if !liquid.is_empty() {
                    touched.write(LiquidTouched {
                        entity,
                        liquid: liquid.clone(),
                        entered,
                    });
                }
            }
        }
        state.set_if_neq(now);
    }
}
