//! Building with pieces: [`BuildPlugin`] shows where a piece would go, snaps
//! it to a grid, a surface or the [`Socket`]s of other pieces, says what is
//! in the way, and builds it.
//!
//! The game says what to build by setting [`BuildMode::piece`], and sends
//! [`BuildAction`]s when the player clicks. Whatever a piece costs is its
//! own business: a system between [`BuildSystems::Aim`] and
//! [`BuildSystems::Act`] can [`refuse`](BuildMode::refuse), and [`Built`]
//! says when to pay.
//!
//! ```
//! use outpost::building::*;
//! use quasar::prelude::*;
//!
//! #[derive(Resource)]
//! struct Wood(u32);
//!
//! fn enough_wood(mut build: ResMut<BuildMode>, wood: Res<Wood>) {
//!     if wood.0 < 5 {
//!         build.refuse("Not enough wood");
//!     }
//! }
//! fn pay(mut built: MessageReader<Built>, mut wood: ResMut<Wood>) {
//!     for _ in built.read() {
//!         wood.0 -= 5;
//!     }
//! }
//! # let mut app = App::new();
//! app.add_systems(FixedTick, (
//!     enough_wood.after(BuildSystems::Aim).before(BuildSystems::Act),
//!     pay.after(BuildSystems::Act),
//! ));
//! ```
//!
//! It works with the [`Physics`] of the last tick: what has a collider is in
//! the way.
use quasar::components::level::move_to_level;
use quasar::ecs::prelude::*;
use quasar::math::{DVec3, Quat, Vec3};
use quasar::prelude::*;
use quasar::scene::ecs::SceneId;
use quasar::scene::{AssetResolver, DirAssets, FlatNode};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// A place on a piece where another one joins it. Two that join meet face to
/// face: they are at the same point and face opposite ways.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Socket {
    /// Where it is, from the piece's origin.
    pub at: [f32; 3],
    /// Which way it faces, in degrees: 0 is along Z and 90 along X.
    pub turn: f32,
    /// What it is ("floor edge", "wall foot"), for the `takes` of others.
    pub kind: String,
    /// The kinds of socket that may join here when this piece stands
    /// already.
    pub takes: Vec<String>,
    /// What joins with this one may be turned by steps of this many degrees.
    /// 0 is only the one way.
    pub spin: f32,
}

/// What a piece can stand on or hang from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    Floor,
    Wall,
    Ceiling,
}

/// Something to build.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PieceKind {
    /// What players call it.
    pub name: String,
    /// A scene in the asset folder with what it looks like and its
    /// `Collider`s. Its origin is in the middle of the bottom. Empty is for games that build it themselves, such as
    /// a block or a tile: see `Built`.
    pub scene: String,
    /// The box it needs for itself: width, height and depth.
    pub size: [f32; 3],
    /// The middle of that box. Without it, it stands on the origin.
    pub center: Option<[f32; 3]>,
    pub sockets: Vec<Socket>,
    /// It only goes where it joins another piece.
    pub needs_socket: bool,
    /// What it goes on. On a wall it faces away from it.
    pub on: Vec<Surface>,
    /// The steepest floor it stands on, in degrees.
    pub slope: f32,
    /// There has to be something below it, unless it joins another piece.
    pub support: bool,
}

impl Default for PieceKind {
    fn default() -> Self {
        Self {
            name: String::new(),
            scene: String::new(),
            size: [1.0; 3],
            center: None,
            sockets: Vec::new(),
            needs_socket: false,
            on: vec![Surface::Floor],
            slope: 35.0,
            support: false,
        }
    }
}

/// Everything there is to build, by name (a resource).
#[derive(Resource, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PieceKinds(pub BTreeMap<String, PieceKind>);

impl PieceKinds {
    pub fn from_json(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| e.to_string())
    }

    /// Reads a JSON file: an object with a [`PieceKind`] for each name.
    pub fn read(path: impl AsRef<Path>) -> Result<Self, String> {
        let path = path.as_ref();
        std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|json| Self::from_json(&json))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn get(&self, kind: &str) -> Option<&PieceKind> {
        self.0.get(kind)
    }
}

/// A piece that stands in the world. What it looks like is below it.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Piece {
    /// Its name in [`PieceKinds`].
    pub kind: String,
}

/// How many steps can be undone.
const HISTORY: usize = 200;

/// Adds the [`BuildMode`] and [`PieceKinds`] resources and their messages.
/// The game adds `PhysicsPlugin` and reads its `PieceKinds`.
pub struct BuildPlugin;

/// What building does in `FixedTick`, in this order.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuildSystems {
    /// Finds out where the piece goes and whether it fits.
    Aim,
    /// Builds, removes and shows the preview.
    Act,
}

impl Plugin for BuildPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TypeRegistry>()
            .init_resource::<BuildMode>()
            .init_resource::<PieceKinds>()
            .init_resource::<AssetRoot>()
            .init_resource::<Workshop>()
            .add_message::<BuildAction>()
            .add_message::<Built>()
            .add_message::<Unbuilt>()
            .add_systems(
                FixedTick,
                (
                    aim.in_set(BuildSystems::Aim),
                    (listen, act, preview)
                        .chain()
                        .in_set(BuildSystems::Act)
                        .after(BuildSystems::Aim),
                ),
            );
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Piece>()
            .with_default::<Piece>();
    }
}

/// Where the player points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Aim {
    /// At what is in the middle of the active camera's picture.
    #[default]
    Camera,
    /// At what is under the mouse.
    Mouse,
    /// Along a line.
    Ray { from: Vec3, way: Vec3 },
    /// At this place, on a surface that faces `normal`. For scripts, an AI,
    /// or a gamepad's cursor.
    At { point: Vec3, normal: Vec3 },
}

/// Why a piece can't be built where it is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuildProblem {
    /// This is in the way.
    Overlaps(Entity),
    /// It does not go on a floor, a wall or a ceiling.
    WrongSurface,
    /// The floor is too steep.
    TooSteep,
    /// There is nothing below it.
    NoSupport,
    /// It has to join another piece.
    NeedsSocket,
    /// What the game said: see [`BuildMode::refuse`].
    Refused(String),
}

impl std::fmt::Display for BuildProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Overlaps(_) => "Something is in the way",
            Self::WrongSurface => "It can't go on this",
            Self::TooSteep => "Too steep",
            Self::NoSupport => "Nothing holds it up",
            Self::NeedsSocket => "It has to join something",
            Self::Refused(why) => why,
        })
    }
}

/// Where the piece would go.
#[derive(Clone, Debug, PartialEq)]
pub struct Ghost {
    /// The level it is in: that of the builder, or else of the camera.
    pub level: InLevel,
    pub at: Vec3,
    pub turn: Quat,
    /// The piece it joins, if any.
    pub joins: Option<Entity>,
    /// Why it can't be built here. `None`: it can.
    pub problem: Option<BuildProblem>,
}

/// What is being built, and how (a resource).
#[derive(Resource, Clone, Debug, PartialEq)]
pub struct BuildMode {
    /// Its name in [`PieceKinds`]. `None` is not building.
    pub piece: Option<String>,
    /// Turned by so many degrees: around Y.
    pub turn: f32,
    /// Places are multiples of this in each direction; 0 is anywhere. To
    /// build along the tiles of a map or the blocks of a world, set it to
    /// their size, and `grid_offset` to half of that for X and Z, where their middles are.
    pub grid: Vec3,
    pub grid_offset: Vec3,
    /// A piece joins another one if the player points this near to where they
    /// would meet, or to where it would be. 0 never joins.
    pub snap: f32,
    /// How far away someone can build.
    pub reach: f32,
    pub aim: Aim,
    /// Who builds. Their own body is not looked at, but is in the way.
    pub builder: Option<Entity>,
    /// The preview's color where it fits, and where it doesn't.
    pub colors: [[f32; 4]; 2],
    /// Where it would go now. `None` if the player points at nothing.
    pub ghost: Option<Ghost>,
    /// The piece the player points at, to remove for example.
    pub target: Option<Entity>,
    /// What [`BuildAction::Undo`] would do.
    pub undo: Option<Undo>,
}

/// The step to take back next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Undo {
    /// Name of the piece.
    pub kind: String,
    /// It was removed and would be built anew. Or else it was built and
    /// would go.
    pub builds: bool,
    /// The piece that would go.
    pub entity: Option<Entity>,
}

impl Default for BuildMode {
    fn default() -> Self {
        Self {
            piece: None,
            turn: 0.0,
            grid: Vec3::ZERO,
            grid_offset: Vec3::ZERO,
            snap: 1.5,
            reach: 8.0,
            aim: Aim::Camera,
            builder: None,
            colors: [[0.3, 1.0, 0.45, 0.45], [1.0, 0.25, 0.2, 0.45]],
            ghost: None,
            target: None,
            undo: None,
        }
    }
}

impl BuildMode {
    /// Says why the piece can't be built now, unless something else is wrong
    /// with it already. It counts until the next tick.
    pub fn refuse(&mut self, why: impl Into<String>) {
        if let Some(ghost) = &mut self.ghost {
            ghost
                .problem
                .get_or_insert_with(|| BuildProblem::Refused(why.into()));
        }
    }

    /// Whether the piece can be built where it is shown.
    pub fn fits(&self) -> bool {
        self.ghost.as_ref().is_some_and(|g| g.problem.is_none())
    }
}

/// What the player wants (a message). Send it from a tick or a frame.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildAction {
    /// Build the piece where it is shown, if it fits.
    Place,
    /// Take a piece away, such as [`BuildMode::target`].
    Remove(Entity),
    /// Take back the last step. A removed piece is built anew if there is
    /// still room.
    Undo,
}

/// A piece was built (a message).
#[derive(Message, Clone, Debug, PartialEq)]
pub struct Built {
    /// `None` for a kind without a scene: the game puts its own block, tile
    /// or entity there.
    pub entity: Option<Entity>,
    pub kind: String,
    pub level: InLevel,
    pub at: Vec3,
    pub turn: Quat,
    /// Because the removal was taken back.
    pub undo: bool,
}

/// A piece is gone (a message), which `Built` told about before.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct Unbuilt {
    /// It does not exist any more. `None` for a kind without a scene: the
    /// game takes away what it put there.
    pub entity: Option<Entity>,
    pub kind: String,
    pub level: InLevel,
    pub at: Vec3,
    pub turn: Quat,
    /// Because the building was taken back, and not on purpose later.
    pub undo: bool,
}

#[derive(Clone, Debug)]
struct Step {
    entity: Option<Entity>,
    kind: String,
    level: InLevel,
    at: Vec3,
    turn: Quat,
    /// It was built then, or else removed.
    built: bool,
}

/// What building remembers between ticks.
#[derive(Resource, Default)]
struct Workshop {
    /// `None` is one that can't be used.
    scenes: HashMap<String, Option<Vec<FlatNode>>>,
    todo: Vec<BuildAction>,
    history: Vec<Step>,
    /// The preview: what it shows, and its entities. The first is the root.
    shown: Option<(String, Vec<Entity>)>,
    /// The number in the last piece's [`SceneId`].
    number: u32,
}

/// A place to stand or hang: where, which way it faces, and whose it is.
#[derive(Clone, Copy, Debug)]
struct Spot {
    point: Vec3,
    normal: Vec3,
}

/// The world as pieces see it.
struct Site<'a> {
    world: &'a World,
    level: InLevel,
    physics: &'a Physics,
}

impl<'a> Site<'a> {
    fn new(world: &'a World, level: InLevel) -> Option<Self> {
        let physics = world.get_resource::<Physics>()?.level(level)?;
        Some(Self {
            world,
            level,
            physics,
        })
    }

    fn above(&self, entity: Entity) -> impl Iterator<Item = Entity> + '_ {
        std::iter::successors(Some(entity), |e| {
            self.world.get::<ChildOf>(*e).map(ChildOf::parent)
        })
    }

    /// The piece something belongs to.
    fn piece(&self, entity: Entity) -> Option<Entity> {
        self.above(entity)
            .find(|e| self.world.get::<Piece>(*e).is_some())
    }

    /// The land itself: neither a piece nor something that moves.
    fn is_ground(&self, entity: Entity) -> bool {
        !self.above(entity).any(|e| {
            self.world.get::<Piece>(e).is_some()
                || self.world.get::<Body>(e).is_some()
                || self.world.get::<Character>(e).is_some()
        })
    }

    fn center(&self, kind: &PieceKind) -> Vec3 {
        let standing = kind.size[1] / 2.0;
        kind.center
            .map_or(Vec3::new(0.0, standing, 0.0), Vec3::from_array)
    }

    /// What is in the way of a piece.
    fn clash(&self, kind: &PieceKind, at: Vec3, turn: Quat) -> Option<Entity> {
        let half = Vec3::from_array(kind.size) / 2.0;
        // Things that only touch are fine.
        let half = half - Vec3::splat((half.min_element() * 0.04).max(1e-4));
        let center = self.center(kind);
        let look = |center: Vec3, half: Vec3| {
            let found = self.physics.within_box(at + turn * center, half, turn);
            found.into_iter()
        };
        // The land is not even: it may reach into the lower half.
        let quarter = Vec3::new(half.x, half.y / 2.0, half.z);
        let up = Vec3::Y * quarter.y;
        look(center + up, quarter)
            .next()
            .or_else(|| look(center - up, quarter).find(|e| !self.is_ground(*e)))
    }

    /// Whether anything is right below a piece.
    fn supported(&self, kind: &PieceKind, at: Vec3, turn: Quat) -> bool {
        let size = Vec3::from_array(kind.size);
        let thin = size.y * 0.05;
        let half = Vec3::new(size.x * 0.4, thin, size.z * 0.4);
        let foot = self.center(kind) - Vec3::Y * (size.y / 2.0 + thin);
        let below = at + turn * foot;
        !self.physics.within_box(below, half, turn).is_empty()
    }

    /// The nearest thing a ray hits, besides the builder.
    fn cast(&self, from: Vec3, way: Vec3, far: f32, but: Option<Entity>) -> Option<(Entity, Spot)> {
        let wanted = |e: Entity| but.is_none_or(|b| !self.above(e).any(|a| a == b));
        let hit = self.physics.cast_ray_where(from, way, far, wanted)?;
        let spot = Spot {
            point: hit.point,
            normal: hit.normal,
        };
        Some((hit.collider, spot))
    }
}

/// Pieces are turned around Y.
fn turned(degrees: f32) -> Quat {
    Quat::from_rotation_y(degrees.to_radians())
}

/// The nearest multiple of `step`, shifted by `offset`.
fn round_to(v: f32, step: f32, offset: f32) -> f32 {
    if step > 0.0 {
        ((v - offset) / step).round() * step + offset
    } else {
        v
    }
}

/// A place next to another piece.
struct Join {
    to: Entity,
    at: Vec3,
    turn: Quat,
    /// How far from where the player points, and a little for how far it is
    /// turned from what they asked for.
    cost: f32,
}

/// `FixedTick`: see [`BuildSystems::Aim`].
fn aim(
    world: &mut World,
    pieces: &mut QueryState<(Entity, &Piece, &GlobalTransform)>,
    cameras: &mut QueryState<Eye>,
) {
    let mut build = world.remove_resource::<BuildMode>().unwrap_or_default();
    (build.ghost, build.target) = (None, None);
    pieces.update_archetypes(world);
    cameras.update_archetypes(world);
    let builder = build.builder.and_then(|b| world.get::<InLevel>(b));
    let level = builder.copied().or_else(|| {
        let eye = active_camera(world, cameras, None);
        eye.map(|(_, _, level)| *level)
    });
    if let Some(site) = Site::new(world, level.unwrap_or_default())
        && let Some((from, way)) = line_of_sight(&build, world, cameras, level)
    {
        find_place(&mut build, &site, from, way, pieces);
    }
    world.insert_resource(build);
}

type Eye = (&'static Camera, &'static GlobalTransform, &'static InLevel);

/// The camera the player sees with, in one level or in any.
fn active_camera<'w>(
    world: &'w World,
    cameras: &QueryState<Eye>,
    level: Option<InLevel>,
) -> Option<(&'w Camera, &'w GlobalTransform, &'w InLevel)> {
    let cameras = cameras.iter_manual(world);
    let active = cameras.filter(|(c, _, l)| c.active && level.is_none_or(|level| **l == level));
    active.min_by_key(|(c, _, _)| c.order)
}

/// From where the player looks, and which way.
fn line_of_sight(
    build: &BuildMode,
    world: &World,
    cameras: &QueryState<Eye>,
    level: Option<InLevel>,
) -> Option<(Vec3, Vec3)> {
    let camera = || active_camera(world, cameras, level);
    match build.aim {
        Aim::Camera => {
            let (camera, place, _) = camera()?;
            Some(camera.ray(place, [0.5, 0.5], [1.0, 1.0]))
        }
        Aim::Mouse => {
            let (camera, place, _) = camera()?;
            let size = world.get_resource::<WindowSize>()?;
            let (x, y) = world.get_resource::<Input>()?.0.cursor_physical()?;
            let size = [size.width as f32, size.height as f32];
            Some(camera.ray(place, [x as f32, y as f32], size))
        }
        Aim::Ray { from, way } => Some((from, way.normalize_or_zero())),
        Aim::At { point, normal } => {
            let normal = normal.normalize_or(Vec3::Y);
            Some((point + normal * 0.01, -normal))
        }
    }
}

fn find_place(
    build: &mut BuildMode,
    site: &Site,
    from: Vec3,
    way: Vec3,
    pieces: &QueryState<(Entity, &Piece, &GlobalTransform)>,
) {
    let kinds = site.world.resource::<PieceKinds>();
    let kind = build.piece.as_ref().and_then(|name| kinds.get(name));
    // What the player looks at.
    let spot = if let Aim::At { point, normal } = build.aim {
        let hit = site.cast(from, way, 0.05, build.builder);
        build.target = hit.and_then(|(e, _)| site.piece(e));
        Some(Spot { point, normal })
    } else {
        // A camera behind the builder sees further.
        let behind = build.builder.and_then(|b| {
            let place = site.world.get::<GlobalTransform>(b)?.translation();
            Some(place.distance(from))
        });
        let far = build.reach + behind.unwrap_or(0.0);
        let hit = site.cast(from, way, far, build.builder);
        build.target = hit.and_then(|(e, _)| site.piece(e));
        hit.map(|(_, spot)| spot)
    };
    let Some(kind) = kind else { return };

    let line_end = from + way * build.reach;
    let away = |place: Vec3| match spot {
        Some(spot) => spot.point.distance(place),
        None => {
            let along = (place - from).dot(way).clamp(0.0, build.reach);
            (from + way * along).distance(place)
        }
    };
    let near = if kind.needs_socket && spot.is_some() && build.snap > 0.0 {
        build.snap.max(build.reach)
    } else {
        build.snap
    };
    let mut joins = joins(build, site, kind, kinds, pieces, &away, near);
    joins.sort_by(|a, b| a.cost.total_cmp(&b.cost).then(a.to.cmp(&b.to)));
    // The nearest one with room; else the nearest, to show what is wrong.
    let room = joins
        .iter()
        .take(16)
        .position(|j| site.clash(kind, j.at, j.turn).is_none());
    if !joins.is_empty() {
        let join = joins.swap_remove(room.unwrap_or(0));
        // Where someone points at open land, a crowded edge nearby is no
        // reason to refuse.
        if room.is_some() || kind.needs_socket || spot.is_none() {
            let problem = site.clash(kind, join.at, join.turn);
            build.ghost = Some(Ghost {
                level: site.level,
                at: join.at,
                turn: join.turn,
                joins: Some(join.to),
                problem: problem.map(BuildProblem::Overlaps),
            });
            return;
        }
    }
    let Some(spot) = spot else {
        // Shown in the air, so that the player sees what they hold.
        if kind.needs_socket {
            build.ghost = Some(Ghost {
                level: site.level,
                at: line_end,
                turn: turned(build.turn),
                joins: None,
                problem: Some(BuildProblem::NeedsSocket),
            });
        }
        return;
    };
    let (at, turn, mut problem) = on_surface(build, site, kind, spot);
    if kind.needs_socket {
        problem = Some(BuildProblem::NeedsSocket);
    }
    let problem = problem
        .or_else(|| site.clash(kind, at, turn).map(BuildProblem::Overlaps))
        .or_else(|| {
            let held = !kind.support || site.supported(kind, at, turn);
            (!held).then_some(BuildProblem::NoSupport)
        });
    build.ghost = Some(Ghost {
        level: site.level,
        at,
        turn,
        joins: None,
        problem,
    });
}

/// Where a piece goes that joins no other.
fn on_surface(
    build: &BuildMode,
    site: &Site,
    kind: &PieceKind,
    spot: Spot,
) -> (Vec3, Quat, Option<BuildProblem>) {
    let grid = build.grid;
    // The grid stays where it is in the world when the origin moves.
    let origin = site.world.get_resource::<Origins>();
    let origin = origin.map_or(DVec3::ZERO, |o| o.of(site.level));
    let offset = Vec3::from_array(std::array::from_fn(|axis| {
        let (step, offset) = (f64::from(grid[axis]), f64::from(build.grid_offset[axis]));
        if origin[axis] == 0.0 || step <= 0.0 {
            build.grid_offset[axis]
        } else {
            (offset - origin[axis]).rem_euclid(step) as f32
        }
    }));
    let turn = turned(build.turn);
    let half = Vec3::from_array(kind.size) / 2.0;
    let center = site.center(kind);
    let normal = spot.normal;
    // In front of the surface, in the cell the player sees.
    let cell = spot.point + normal * grid * 0.5;
    let mut at = Vec3::new(
        if grid.x > 0.0 {
            round_to(cell.x, grid.x, offset.x)
        } else {
            spot.point.x
        },
        if grid.y > 0.0 {
            ((cell.y - offset.y) / grid.y + 1e-3).floor() * grid.y + offset.y
        } else {
            spot.point.y
        },
        if grid.z > 0.0 {
            round_to(cell.z, grid.z, offset.z)
        } else {
            spot.point.z
        },
    );
    let steep = normal.y.clamp(-1.0, 1.0).acos().to_degrees();
    let surface = if steep <= kind.slope.max(1.0) {
        Surface::Floor
    } else if steep >= 135.0 {
        Surface::Ceiling
    } else {
        Surface::Wall
    };
    let problem = if kind.on.contains(&surface) {
        None
    } else if surface == Surface::Wall && steep < 80.0 {
        Some(BuildProblem::TooSteep)
    } else {
        Some(BuildProblem::WrongSurface)
    };
    match surface {
        Surface::Floor | Surface::Wall if surface == Surface::Floor || problem.is_some() => {
            if grid.y <= 0.0 && (at.x, at.z) != (spot.point.x, spot.point.z) {
                // The land is higher or lower where the grid moved it.
                let above = grid.max_element().max(kind.size[1]) + 0.1;
                let from = Vec3::new(at.x, spot.point.y + above, at.z);
                let hit = site.cast(from, Vec3::NEG_Y, above * 2.0, build.builder);
                if let Some((_, there)) = hit {
                    at.y = there.point.y;
                }
            }
            at.y -= center.y - half.y;
            (at, turn, problem)
        }
        Surface::Ceiling => {
            if grid.y <= 0.0 {
                at.y -= center.y + half.y;
            }
            (at, turn, problem)
        }
        // Its back to the wall.
        _ => {
            let out = Vec3::new(normal.x, 0.0, normal.z).normalize_or(Vec3::Z);
            let turn = Quat::from_rotation_y(out.x.atan2(out.z));
            let away = half.z - center.z;
            for axis in [0, 2] {
                if grid[axis] <= 0.0 || normal[axis].abs() > 0.7 {
                    at[axis] = spot.point[axis] + out[axis] * away;
                }
            }
            (at, turn, problem)
        }
    }
}

/// Every way to join a piece that stands near where the player points.
fn joins(
    build: &BuildMode,
    site: &Site,
    kind: &PieceKind,
    kinds: &PieceKinds,
    pieces: &QueryState<(Entity, &Piece, &GlobalTransform)>,
    away: &dyn Fn(Vec3) -> f32,
    near: f32,
) -> Vec<Join> {
    let mut found = Vec::new();
    if near <= 0.0 || kind.sockets.is_empty() {
        return found;
    }
    let far = kind.sockets.iter().map(|s| Vec3::from_array(s.at).length());
    let reach = far.fold(0.0, f32::max);
    for (entity, piece, place) in pieces.iter_manual(site.world) {
        if site.world.get::<InLevel>(entity) != Some(&site.level) {
            continue;
        }
        let Some(standing) = kinds.get(&piece.kind) else {
            continue;
        };
        let (_, its_turn, its_place) = place.0.to_scale_rotation_translation();
        for theirs in &standing.sockets {
            let point = its_place + its_turn * Vec3::from_array(theirs.at);
            let distance = away(point);
            // Pointing at where the piece will be counts as much as pointing
            // at where they meet.
            if distance > near + reach {
                continue;
            }
            for ours in kind
                .sockets
                .iter()
                .filter(|s| theirs.takes.contains(&s.kind))
            {
                // Face to face, or turned from there as far as it may.
                let facing = theirs.turn + 180.0 - ours.turn;
                let wanted = turned(build.turn);
                let step = theirs.spin.max(ours.spin);
                let ways = if step > 0.0 {
                    (360.0 / step).round().clamp(1.0, 360.0) as u32
                } else {
                    1
                };
                let turns = (0..ways).map(|i| its_turn * turned(facing + i as f32 * step));
                let off = |turn: &Quat| turn.angle_between(wanted);
                let Some(turn) = turns.min_by(|a, b| off(a).total_cmp(&off(b))) else {
                    continue;
                };
                let at = point - turn * Vec3::from_array(ours.at);
                let there = away(at);
                let distance = distance.min(there);
                if distance > near {
                    continue;
                }
                found.push(Join {
                    to: entity,
                    at,
                    turn,
                    // Of two that meet at the same place, the one on this side.
                    cost: distance + there * 0.01 + off(&turn) * 0.01 * near,
                });
            }
        }
    }
    found
}

/// `FixedTick`, in [`BuildSystems::Act`]: what the player wants.
fn listen(mut actions: MessageReader<BuildAction>, mut workshop: ResMut<Workshop>) {
    workshop.todo.extend(actions.read().copied());
}

/// `FixedTick`, in [`BuildSystems::Act`]: does it.
fn act(world: &mut World) {
    if world.resource::<Workshop>().todo.is_empty() {
        return;
    }
    world.resource_scope(|world, mut shop: Mut<Workshop>| {
        for action in std::mem::take(&mut shop.todo) {
            match action {
                BuildAction::Place => {
                    let mut build = world.resource_mut::<BuildMode>();
                    if !build.fits() {
                        continue;
                    }
                    let kind = build.piece.clone();
                    let (Some(ghost), Some(kind)) = (&mut build.ghost, kind) else {
                        continue;
                    };
                    // Once a tick: physics does not know this one yet.
                    let built = BuildProblem::Refused("Just built".into());
                    ghost.problem = Some(built);
                    let step = Step {
                        entity: None,
                        kind,
                        level: ghost.level,
                        at: ghost.at,
                        turn: ghost.turn,
                        built: true,
                    };
                    if let Some(entity) = shop.raise(world, &step, false) {
                        shop.remember(Step { entity, ..step });
                    }
                }
                BuildAction::Remove(entity) => {
                    let place = world.get::<GlobalTransform>(entity).copied();
                    let (Some(piece), Some(place)) = (world.get::<Piece>(entity), place) else {
                        continue;
                    };
                    let (_, turn, at) = place.0.to_scale_rotation_translation();
                    let step = Step {
                        entity: Some(entity),
                        kind: piece.kind.clone(),
                        level: world.get(entity).copied().unwrap_or_default(),
                        at,
                        turn,
                        built: false,
                    };
                    raze(world, &step, false);
                    shop.remember(step);
                }
                BuildAction::Undo => shop.undo(world),
            }
        }
        world.resource_mut::<BuildMode>().undo = shop.history.last().map(|step| Undo {
            kind: step.kind.clone(),
            builds: !step.built,
            entity: step.entity.filter(|_| step.built),
        });
    });
}

/// Takes a piece away.
fn raze(world: &mut World, step: &Step, undo: bool) {
    if let Some(entity) = step.entity {
        world.despawn(entity);
    }
    world.write_message(Unbuilt {
        entity: step.entity,
        kind: step.kind.clone(),
        level: step.level,
        at: step.at,
        turn: step.turn,
        undo,
    });
}

impl Workshop {
    fn remember(&mut self, step: Step) {
        if self.history.len() >= HISTORY {
            self.history.remove(0);
        }
        self.history.push(step);
    }

    fn undo(&mut self, world: &mut World) {
        while let Some(step) = self.history.pop() {
            if step.built {
                let gone = step.entity.is_some_and(|e| world.get::<Piece>(e).is_none());
                if gone {
                    // Something else took it away.
                    continue;
                }
                raze(world, &step, true);
                return;
            }
            let kinds = world.resource::<PieceKinds>();
            let free = kinds.get(&step.kind).is_some_and(|kind| {
                Site::new(world, step.level)
                    .is_none_or(|s| s.clash(kind, step.at, step.turn).is_none())
            });
            if !free {
                continue;
            }
            if let Some(Some(new)) = self.raise(world, &step, true) {
                // Older steps are about the same piece.
                for old in &mut self.history {
                    if old.entity == step.entity {
                        old.entity = Some(new);
                    }
                }
            }
            return;
        }
    }

    /// Builds a piece. `None` if its scene can't be used.
    #[allow(clippy::option_option)]
    fn raise(&mut self, world: &mut World, step: &Step, undo: bool) -> Option<Option<Entity>> {
        let kind = world.resource::<PieceKinds>().get(&step.kind)?.clone();
        let mut entity = None;
        if !kind.scene.is_empty() {
            let nodes = self.nodes(world, &kind.scene)?.to_vec();
            let mut ids = world.query::<&SceneId>();
            let taken: HashSet<&str> = ids.iter(world).map(|id| id.0.as_str()).collect();
            let id = loop {
                self.number += 1;
                let id = format!("{}-{}", step.kind, self.number);
                if !taken.contains(id.as_str()) {
                    break id;
                }
            };
            let place = Transform {
                translation: step.at,
                rotation: step.turn,
                ..Transform::default()
            };
            let piece = Piece {
                kind: step.kind.clone(),
            };
            let root = world.spawn((piece, place, SceneId(id.clone()))).id();
            if let Some(level) = step.level.entity() {
                world.entity_mut(root).insert(ChildOf(level));
            }
            let within = nodes.into_iter().map(|mut node| {
                node.path = format!("{id}/{}", node.path);
                node.parent = node.parent.map(|p| format!("{id}/{p}"));
                node
            });
            if let Err(e) = hang(world, root, &within.collect::<Vec<_>>()) {
                eprintln!("pieces: {}: {e}", kind.scene);
                world.despawn(root);
                return None;
            }
            entity = Some(root);
        }
        world.write_message(Built {
            entity,
            kind: step.kind.clone(),
            level: step.level,
            at: step.at,
            turn: step.turn,
            undo,
        });
        Some(entity)
    }

    /// The entities of a piece's scene.
    fn nodes(&mut self, world: &World, scene: &str) -> Option<&[FlatNode]> {
        let read = || {
            let assets = DirAssets(world.resource::<AssetRoot>().0.clone());
            let nodes = assets.scene(scene).and_then(|s| s.flatten(&assets));
            nodes
                .inspect_err(|e| eprintln!("pieces: {scene}: {e}"))
                .ok()
        };
        let nodes = self.scenes.entry(scene.to_owned()).or_insert_with(read);
        nodes.as_deref()
    }
}

/// Spawns nodes below `root`. Returns their entities.
fn hang(world: &mut World, root: Entity, nodes: &[FlatNode]) -> Result<Vec<Entity>, String> {
    let spawned = quasar::scene::ecs::spawn(world, nodes).map_err(|e| e.to_string())?;
    let mut all = Vec::with_capacity(nodes.len());
    for node in nodes {
        let entity = spawned.entities[&node.path];
        if node.parent.is_none() {
            world.entity_mut(entity).insert(ChildOf(root));
        }
        all.push(entity);
    }
    Ok(all)
}

/// The preview a [`BuildMode`] shows (a component of its first entity).
#[derive(Component, Clone, Copy, Debug)]
pub struct Preview;

/// `FixedTick`, in [`BuildSystems::Act`]: shows where the piece goes.
fn preview(world: &mut World) {
    let build = world.resource::<BuildMode>();
    let ghost = build.ghost.clone();
    let color = build.colors[usize::from(!build.fits())];
    let wanted = build.piece.clone();
    world.resource_scope(|world, mut shop: Mut<Workshop>| {
        let shows = shop.shown.as_ref().map(|(kind, _)| kind);
        if ghost.is_none() && shows.is_none() {
            return;
        }
        if shows != wanted.as_ref()
            && let Some((_, entities)) = shop.shown.take()
        {
            world.despawn(entities[0]);
        }
        let Some(kind) = wanted else { return };
        let Some(ghost) = ghost else {
            if let Some((_, entities)) = &shop.shown
                && let Some(mut place) = world.get_mut::<Transform>(entities[0])
            {
                place.scale = Vec3::ZERO;
            }
            return;
        };
        if shop.shown.is_none() {
            shop.shown = shop.model(world, &kind).map(|all| (kind, all));
        }
        let Some((_, entities)) = &shop.shown else {
            return;
        };
        if world.get::<InLevel>(entities[0]) != Some(&ghost.level) {
            move_to_level(world, entities[0], ghost.level, Transform::IDENTITY);
        }
        for entity in entities {
            if let Some(mut mesh) = world.get_mut::<Mesh>(*entity)
                && mesh.color != color
            {
                mesh.color = color;
            }
        }
        if let Some(mut place) = world.get_mut::<Transform>(entities[0]) {
            place.translation = ghost.at;
            place.rotation = ghost.turn;
            place.scale = Vec3::ONE;
        }
    });
}

impl Workshop {
    /// Something that looks like a piece and does nothing.
    fn model(&mut self, world: &mut World, name: &str) -> Option<Vec<Entity>> {
        let kind = world.resource::<PieceKinds>().get(name)?.clone();
        let mut nodes = match kind.scene.as_str() {
            "" => Vec::new(),
            scene => self.nodes(world, scene)?.to_vec(),
        };
        let root = world.spawn((Preview, Transform::default())).id();
        let mut all = vec![root];
        if kind.scene.is_empty() {
            // A box of its size.
            let center = kind.center.unwrap_or([0.0, kind.size[1] / 2.0, 0.0]);
            let place = Transform {
                translation: Vec3::from_array(center),
                scale: Vec3::from_array(kind.size),
                ..Transform::default()
            };
            let child = world.spawn((ChildOf(root), place, Mesh::default()));
            all.push(child.id());
        } else {
            for node in &mut nodes {
                node.name.clear();
                let looks = ["Transform", "Mesh"];
                node.components.retain(|c, _| looks.contains(&c.as_str()));
            }
            match hang(world, root, &nodes) {
                Ok(entities) => all.extend(entities),
                Err(_) => {
                    world.despawn(root);
                    return None;
                }
            }
        }
        for entity in &all {
            let mut entity = world.entity_mut(*entity);
            // It is no part of the scene.
            entity.remove::<SceneId>();
            if let Some(mut mesh) = entity.get_mut::<Mesh>() {
                (mesh.shadows, mesh.unlit) = (false, true);
                mesh.texture = Default::default();
            }
        }
        Some(all)
    }
}
