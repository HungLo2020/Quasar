//! How an entity moves and what it bumps into: bodies, colliders,
//! characters and joints.
//!
//! These are plain data. A physics engine acts on them; Quasar's own is
//! `PhysicsPlugin` in `quasar-systems` (umbrella
//! features `physics-2d` and `physics-3d`), which also registers them for
//! scenes and the editor. The same components work in 2D and 3D: a 2D game
//! moves in X and Y and turns around Z, and ignores the rest. Sizes are in
//! world units, times in seconds and angles in degrees.
//!
//! ```
//! use quasar_components::physics::{Body, Collider, ColliderShape};
//! use quasar_components::Transform;
//! # use quasar_ecs::prelude::*;
//! # let mut world = World::new();
//! // A floor: a collider without a body never moves.
//! world.spawn((Collider::cuboid(20.0, 1.0, 20.0), Transform::from_xyz(0.0, -0.5, 0.0)));
//! // A ball that falls on it and bounces.
//! world.spawn((
//!     Body::default(),
//!     Collider { bounce: 0.6, ..Collider::sphere(0.5) },
//!     Transform::from_xyz(0.0, 5.0, 0.0),
//! ));
//! ```
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::Transform;

/// What moves a [`Body`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    /// Gravity, forces and collisions.
    #[default]
    Dynamic,
    /// The game: its [`Velocity`], or changes to its [`Transform`]. It
    /// pushes dynamic bodies and nothing pushes it (lifts, doors).
    Kinematic,
    /// Nothing.
    Static,
}

/// Something that moves. Its [`Collider`], and those of its children, are
/// its shape. A collider without a body never moves by itself.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform, Velocity)]
#[serde(default)]
pub struct Body {
    pub kind: BodyKind,
    /// How heavy it is; 0 works it out from its colliders' size and
    /// [`Collider::density`].
    pub mass: f32,
    /// How strongly gravity pulls: 0 floats, 1 is normal.
    pub gravity: f32,
    /// How quickly it slows down by itself, like air drag.
    pub drag: f32,
    /// How quickly it stops turning by itself.
    pub turn_drag: f32,
    /// Axes (X, Y, Z) it can't move along.
    pub lock_move: [bool; 3],
    /// Axes (X, Y, Z) it can't turn around. All three keep it upright.
    pub lock_turn: [bool; 3],
    /// Never passes through thin things however fast it goes (bullets).
    pub fast: bool,
    /// Works out its [`Joint`]s this many times more in every tick, and those
    /// of all it touches or is tied to. 0 is enough for doors and wheels. A
    /// crane of many parts sags without: 8 to 32 on one part hold it, and
    /// take longer only there.
    pub joint_steps: u8,
}

impl Default for Body {
    fn default() -> Self {
        Self {
            kind: BodyKind::Dynamic,
            mass: 0.0,
            gravity: 1.0,
            drag: 0.0,
            turn_drag: 0.05,
            lock_move: [false; 3],
            lock_turn: [false; 3],
            fast: false,
            joint_steps: 0,
        }
    }
}

impl Body {
    /// A body the game moves: see [`BodyKind::Kinematic`].
    pub fn kinematic() -> Self {
        Self {
            kind: BodyKind::Kinematic,
            ..Self::default()
        }
    }

    /// A dynamic body that never turns.
    pub fn upright() -> Self {
        Self {
            lock_turn: [true; 3],
            ..Self::default()
        }
    }
}

/// How fast a [`Body`] goes. Physics updates it after every tick; change it
/// to steer the body (`velocity.linear.y = 5.0` jumps).
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Velocity {
    /// World units a second.
    pub linear: Vec3,
    /// Degrees a second around each axis. 2D turns around Z.
    pub angular: Vec3,
}

/// Pushes a dynamic [`Body`] every tick until it is changed or removed
/// (engines, wind). For one push, change its [`Velocity`].
///
/// A body that the same push holds still falls asleep like any other. It
/// wakes when the push, its weight or the gravity changes by more than about
/// a thousandth of its weight.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Force {
    /// Push at the centre of mass, along the world's axes.
    pub push: Vec3,
    /// Turning push around the world's axes.
    pub turn: Vec3,
}

fn one() -> f32 {
    1.0
}
fn half() -> f32 {
    0.5
}
fn two() -> f32 {
    2.0
}
fn unit() -> [f32; 3] {
    [1.0; 3]
}

/// The shape of a [`Collider`], centred on it. The entity's scale applies.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ColliderShape {
    /// The shape the entity is drawn with: its `Mesh` or `Sprite`. A model
    /// is exact where it stands still, and wrapped tightly on a moving body.
    #[default]
    Auto,
    /// A box. 2D uses X and Y.
    Box {
        #[serde(default = "unit")]
        size: [f32; 3],
    },
    /// A sphere, or a circle in 2D.
    Sphere {
        #[serde(default = "half")]
        radius: f32,
    },
    /// An upright capsule: a cylinder with round ends. `height` is the
    /// whole height. The best shape for characters.
    Capsule {
        #[serde(default = "half")]
        radius: f32,
        #[serde(default = "two")]
        height: f32,
    },
    /// An upright cylinder, or a box in 2D.
    Cylinder {
        #[serde(default = "half")]
        radius: f32,
        #[serde(default = "one")]
        height: f32,
    },
}

/// Something others bump into, or walk through if it is a
/// [`trigger`](Collider::trigger).
///
/// [`Touching`], added along with this, lists what touches it.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform, Touching)]
#[serde(default)]
pub struct Collider {
    pub shape: ColliderShape,
    /// Where the shape's centre is, from the entity's.
    pub offset: [f32; 3],
    /// 0 slides like ice; 1 grips. The more slippery of two decides.
    pub friction: f32,
    /// 0 doesn't bounce; 1 bounces back as high as it fell. The bouncier
    /// of two decides.
    pub bounce: f32,
    /// Weight for its size, used when [`Body::mass`] is 0.
    pub density: f32,
    /// Only notices what touches it: nothing bumps into it (pickups, doorways).
    pub trigger: bool,
    /// Things land on it from above (its own Y axis) and go through it from
    /// everywhere else: a platform to jump up onto.
    pub one_way: bool,
    /// A ladder, a rope or a vine: a trigger that a [`Character`] can climb.
    pub climb: bool,
    /// The name of the group it belongs to, such as `enemy`. May be empty.
    pub layer: String,
    /// Layers it neither bumps into nor notices.
    pub ignores: Vec<String>,
}

impl Default for Collider {
    fn default() -> Self {
        Self {
            shape: ColliderShape::Auto,
            offset: [0.0; 3],
            friction: 0.5,
            bounce: 0.0,
            density: 1.0,
            trigger: false,
            one_way: false,
            climb: false,
            layer: String::new(),
            ignores: Vec::new(),
        }
    }
}

impl Collider {
    fn of(shape: ColliderShape) -> Self {
        Self {
            shape,
            ..Self::default()
        }
    }

    /// A box.
    pub fn cuboid(x: f32, y: f32, z: f32) -> Self {
        Self::of(ColliderShape::Box { size: [x, y, z] })
    }

    /// A 2D box.
    pub fn rectangle(x: f32, y: f32) -> Self {
        Self::cuboid(x, y, 1.0)
    }

    /// A sphere (a circle in 2D).
    pub fn sphere(radius: f32) -> Self {
        Self::of(ColliderShape::Sphere { radius })
    }

    /// An upright capsule; `height` is the whole height.
    pub fn capsule(radius: f32, height: f32) -> Self {
        Self::of(ColliderShape::Capsule { radius, height })
    }

    /// An upright cylinder.
    pub fn cylinder(radius: f32, height: f32) -> Self {
        Self::of(ColliderShape::Cylinder { radius, height })
    }

    /// Makes it a [`trigger`](Self::trigger).
    pub fn as_trigger(mut self) -> Self {
        self.trigger = true;
        self
    }

    /// Makes it [`one_way`](Self::one_way).
    pub fn as_one_way(mut self) -> Self {
        self.one_way = true;
        self
    }

    /// Makes it something to [`climb`](Self::climb).
    pub fn as_ladder(mut self) -> Self {
        self.climb = true;
        self
    }

    /// Puts it in a [`layer`](Self::layer).
    pub fn in_layer(mut self, layer: impl Into<String>) -> Self {
        self.layer = layer.into();
        self
    }

    /// Adds a layer to the ones it [`ignores`](Self::ignores).
    pub fn ignoring(mut self, layer: impl Into<String>) -> Self {
        self.ignores.push(layer.into());
        self
    }
}

/// The entities touching a [`Collider`] after the last tick, in a stable
/// order. Each is the one with the [`Body`] or [`Character`], or the
/// collider's own entity when it has neither.
///
/// An entity with a body lists what touches any of its colliders. The
/// `Touch` messages of `quasar-systems` tell when touching starts and stops.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
pub struct Touching(pub Vec<Entity>);

impl std::ops::Deref for Touching {
    type Target = [Entity];
    fn deref(&self) -> &[Entity] {
        &self.0
    }
}

/// A character that walks: it slides along walls, climbs steps and slopes,
/// falls and jumps, without tipping over. It needs a [`Collider`], usually
/// a capsule, and no [`Body`].
///
/// Every tick the game sets where it wants to go; [`CharacterState`], added
/// along with this, tells how that went.
///
/// ```
/// use quasar_components::physics::{Character, CharacterState};
/// use quasar_ecs::prelude::*;
/// use quasar_math::Vec3;
/// # #[derive(Resource)] struct Controls { right: f32, jump: bool }
/// fn walk(controls: Res<Controls>, mut players: Query<(&mut Character, &CharacterState)>) {
///     for (mut player, state) in &mut players {
///         player.walk = Vec3::new(controls.right * 4.0, 0.0, 0.0);
///         if controls.jump && state.on_ground {
///             player.jump = 6.0;
///         }
///     }
/// }
/// # let _ = walk;
/// ```
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform, CharacterState)]
#[serde(default)]
pub struct Character {
    /// Where to go, in world units a second. Stays until changed.
    pub walk: Vec3,
    /// Take off at this speed on the next tick, which sets it back to 0.
    pub jump: f32,
    /// Fall through [`one_way`](Collider::one_way) colliders and `platform`
    /// tiles, and let go of a ladder that it isn't climbing. One key for
    /// down can set both this and `climb`. Stays until changed.
    pub drop: bool,
    /// How fast to climb the ladder it is at (a [`climb`](Collider::climb)
    /// collider or tile): up, or down when negative. It holds on until it
    /// jumps, drops, steps off or reaches the ground, and hangs still at 0. Stays
    /// until changed.
    pub climb: f32,
    /// How fast to swim up, or down when negative, while it is in a liquid
    /// and [`Floats`](crate::Floats). It stays in the liquid; jump to leave
    /// it. Stays until changed.
    pub swim: f32,
    /// How strongly gravity pulls: 0 floats, 1 is normal.
    pub gravity: f32,
    /// The steepest slope it can walk up.
    pub max_slope: f32,
    /// The highest step it can walk up.
    pub step_height: f32,
    /// How heavy it is when it pushes dynamic bodies; 0 doesn't push them.
    pub mass: f32,
}

impl Default for Character {
    fn default() -> Self {
        Self {
            walk: Vec3::ZERO,
            jump: 0.0,
            drop: false,
            climb: 0.0,
            swim: 0.0,
            gravity: 1.0,
            max_slope: 45.0,
            step_height: 0.3,
            mass: 70.0,
        }
    }
}

/// How a [`Character`]'s last tick went.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct CharacterState {
    pub on_ground: bool,
    /// It holds on to a ladder.
    pub climbing: bool,
    /// What it really moved, in world units a second, without what carried
    /// it.
    pub velocity: Vec3,
    /// How fast the ground or ladder it is on takes it along: a lift, a ship,
    /// a raft. In the air it goes on like that. Set it to throw a character.
    pub carried: Vec3,
    /// The body that takes it along, if it is on one that can move. In the
    /// air it is still the last one. In a multiplayer game players keep their
    /// place on it. A game that moves its players itself can give them this
    /// component and set it at the host.
    pub on: Option<Entity>,
    /// How far the ground turned under it, in degrees around the way up. It
    /// doesn't turn by itself: add this to where it looks, if it should turn
    /// along.
    pub turned: f32,
    /// How fast it is rising (or falling, when negative). Set it to bounce
    /// or stop a fall.
    pub rise: f32,
}

/// How a [`Joint`] lets its body move.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum JointKind {
    /// Not at all: the two are stuck together.
    #[default]
    Fixed,
    /// Turns around `axis` (doors, wheels). 2D always turns around Z.
    Hinge {
        #[serde(default = "up")]
        axis: [f32; 3],
        /// The smallest and largest angle from where it started; equal
        /// numbers mean no limit.
        #[serde(default)]
        limits: [f32; 2],
    },
    /// Slides along `axis` (lifts, drawers).
    Slider {
        #[serde(default = "up")]
        axis: [f32; 3],
        /// The smallest and largest distance from where it started; equal
        /// numbers mean no limit.
        #[serde(default)]
        limits: [f32; 2],
    },
    /// Turns any way (chains), or no further than its limits (the parts of a
    /// ragdoll).
    Ball {
        /// The way the body is long, in its own directions.
        #[serde(default = "up")]
        axis: [f32; 3],
        /// The most degrees that `axis` turns away from where it started; none
        /// for no limit.
        #[serde(default)]
        swing: Option<f32>,
        /// The most degrees that the body turns around `axis`, either way.
        #[serde(default)]
        twist: Option<f32>,
    },
    /// Stays within `length` of it.
    Rope {
        #[serde(default = "one")]
        length: f32,
    },
    /// Pulls and pushes towards `length` away from it.
    Spring {
        #[serde(default = "one")]
        length: f32,
        #[serde(default = "stiffness")]
        stiffness: f32,
        #[serde(default = "one")]
        damping: f32,
    },
}

fn up() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}
fn stiffness() -> f32 {
    50.0
}

/// Ties a [`Body`] to the closest body, character or collider above it in
/// the hierarchy, or to the spot it is at when it has none. [`Tie`] ties it to
/// any other.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Joint {
    pub joint: JointKind,
    /// Where it is tied, from this entity's centre, in its own units and
    /// directions.
    pub anchor: [f32; 3],
    /// Where it is tied on the other one, from its centre; only ropes and
    /// springs use it (the others are tied where the two meet).
    pub parent_anchor: [f32; 3],
    /// How fast a motor turns a hinge (degrees a second) or moves a slider.
    pub motor_speed: f32,
    /// The most force (or torque, for a hinge) that the motor has; 0 has none.
    /// Up to there it keeps its speed or place under any load.
    pub motor_force: f32,
    /// Where the motor goes and stays: an angle in degrees, or a distance, from
    /// where the joint started. It gets there at `motor_speed`. Without one it
    /// goes on and on.
    pub motor_target: Option<f32>,
    /// Whether the two bump into each other.
    pub collide: bool,
    /// With `collide`, how far from the joint they start to: from the line
    /// that a hinge turns around or a slider moves along, or from where others
    /// are tied. Edges next to a hinge would jam it otherwise: 0.75 is enough
    /// for doors and ramps one unit thick.
    pub collide_beyond: f32,
    /// With `collide`, how deep they get into each other before they push each
    /// other apart. Parts that fit a gap exactly, such as a piston in its shaft,
    /// jam without: 0.1 is enough for most.
    pub collide_slack: f32,
    /// How the body is turned on the other one where the joint's angles are 0.
    /// Without it that is how it is turned when the joint is made. With it, a
    /// door can start half open.
    pub rest: Option<Quat>,
}

/// Ties two bodies that are not in one hierarchy: two ships that dock, a truck
/// and its trailer, a magnet and what it picked up. Insert it on either of
/// them, and remove it to let go.
///
/// They are tied as they are when both are there. While `to` is gone, has no
/// body or is in another level, it holds nothing. An end that has no body of
/// its own, such as a hook on a ship, stands for the closest body above it. So
/// for several ties, put each on a child of the body.
///
/// It is not part of scene files or saved games, because it names an entity of
/// this run: insert it again after loading.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct Tie {
    /// The other one. The joint sees it as it sees the body above.
    pub to: Entity,
    pub joint: Joint,
}

impl Tie {
    /// Holds the two fast, as they are.
    pub fn new(to: Entity) -> Self {
        Self::with(to, Joint::default())
    }

    /// Ties them with any joint.
    pub fn with(to: Entity, joint: Joint) -> Self {
        Self { to, joint }
    }
}

impl JointKind {
    /// Turns any way.
    pub const BALL: Self = Self::Ball {
        axis: [0.0, 1.0, 0.0],
        swing: None,
        twist: None,
    };
}

impl Default for Joint {
    fn default() -> Self {
        Self {
            joint: JointKind::Fixed,
            anchor: [0.0; 3],
            parent_anchor: [0.0; 3],
            motor_speed: 0.0,
            motor_force: 0.0,
            motor_target: None,
            collide: false,
            collide_beyond: 0.0,
            collide_slack: 0.0,
            rest: None,
        }
    }
}
