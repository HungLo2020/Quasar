//! Aiming: a mount that turns on two axes ([`AimMount`]), and where to shoot
//! so that it hits something that moves ([`lead`]).
use crate::{Quat, Vec3, angle_delta, forward_from_yaw_pitch, wrap_angle};
use std::f32::consts::{FRAC_PI_2, TAU};

/// The smallest angle that counts, for mounts with no tolerance at all.
const LEAST: f32 = 1e-4;
/// How much nearer the other end of its limits has to be before a mount turns
/// all the way there, for a target that it can't reach.
const OTHER_END: f32 = 0.1;

/// Something that turns left and right, and up and down, to look at a target:
/// a turret, a searchlight, a crane, a camera on a wall.
///
/// Its angles are in radians, in the frame of what it stands on: at 0 it
/// looks along -Z, a higher `yaw` turns it to the left and a higher `pitch`
/// up, as in [`forward_from_yaw_pitch`].
///
/// ```
/// use quasar_math::{AimMount, Quat, Vec3};
/// let mut turret = AimMount { yaw_speed: 1.0, ..AimMount::default() };
/// // A tenth of a second on a ship that lies flat, with a target to the left.
/// let aim = turret.step(Quat::IDENTITY, Vec3::NEG_X, 0.1);
/// assert!((aim.yaw - 0.1).abs() < 1e-6);
/// assert!(aim.reachable && !aim.on_target);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct AimMount {
    /// How far it is turned to the left now.
    pub yaw: f32,
    /// How far it is turned up now.
    pub pitch: f32,
    /// The lowest and the highest `yaw`. It never turns through what is
    /// outside. `None` turns without end, and always the shorter way.
    pub yaw_limits: Option<[f32; 2]>,
    /// The lowest and the highest `pitch`, at most a quarter turn each way.
    pub pitch_limits: [f32; 2],
    /// How fast it turns left and right, in radians a second.
    pub yaw_speed: f32,
    /// How fast it turns up and down, in radians a second.
    pub pitch_speed: f32,
    /// How far off it may look and still be on target, in radians.
    pub tolerance: f32,
}

impl Default for AimMount {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.0,
            yaw_limits: None,
            pitch_limits: [-FRAC_PI_2, FRAC_PI_2],
            yaw_speed: 1.5,
            pitch_speed: 1.5,
            tolerance: 0.01,
        }
    }
}

/// Where an [`AimMount`] looks after a step.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Aim {
    /// How far it is turned to the left.
    pub yaw: f32,
    /// How far it is turned up.
    pub pitch: f32,
    /// It looks at the target, within its tolerance.
    pub on_target: bool,
    /// Its limits let it look at the target, now or after more steps.
    pub reachable: bool,
}

impl AimMount {
    /// Turns it towards `wanted`, a direction in the world of any length, for
    /// `seconds`. `base` is how what it stands on is turned in the world. So
    /// it stays on a target while a ship rolls below it, as far as its speed
    /// allows.
    ///
    /// A target outside the limits is followed as near as they allow. Straight
    /// above or below it keeps its `yaw`. Without a direction (a length of 0)
    /// it stays as it is, and is not on target.
    pub fn step(&mut self, base: Quat, wanted: Vec3, seconds: f32) -> Aim {
        let local = (base.inverse() * wanted).try_normalize();
        let Some(local) = local.filter(|_| self.yaw.is_finite() && self.pitch.is_finite()) else {
            return Aim {
                yaw: self.yaw,
                pitch: self.pitch,
                ..Aim::default()
            };
        };
        let tolerance = self.tolerance.max(LEAST);
        let flat = local.x.hypot(local.z);
        // So close to straight up that any yaw will do.
        let yaw = if flat < (tolerance / 2.0).min(1.0) {
            self.yaw
        } else {
            (-local.x).atan2(-local.z)
        };
        let yaw = self.allowed_yaw(yaw);
        let [low, high] = self.pitch_limits;
        let pitch = local
            .y
            .atan2(flat)
            .clamp(low.min(high).max(-FRAC_PI_2), high.max(low).min(FRAC_PI_2));
        let most = |speed: f32| {
            let step = speed * seconds;
            if step > 0.0 { step } else { 0.0 }
        };
        let (most_yaw, most_pitch) = (most(self.yaw_speed), most(self.pitch_speed));
        self.yaw = if self.yaw_limits.is_some() {
            towards(self.yaw, yaw, most_yaw)
        } else {
            crate::turn_towards(self.yaw, yaw, most_yaw)
        };
        self.pitch = towards(self.pitch, pitch, most_pitch);
        let near = |yaw, pitch| between(forward_from_yaw_pitch(yaw, pitch), local) <= tolerance;
        Aim {
            yaw: self.yaw,
            pitch: self.pitch,
            on_target: near(self.yaw, self.pitch),
            reachable: near(yaw, pitch),
        }
    }

    /// How it is turned on what it stands on. What only turns left and right
    /// has `Quat::from_rotation_y(yaw)`, and what goes up and down on it
    /// `Quat::from_rotation_x(pitch)`.
    pub fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.yaw) * Quat::from_rotation_x(self.pitch)
    }

    /// The `yaw` to turn to for a target at `wanted`. With limits it also
    /// brings `self.yaw` to the turn that they are in.
    fn allowed_yaw(&mut self, wanted: f32) -> f32 {
        let Some([a, b]) = self.yaw_limits.filter(|l| l.iter().all(|l| l.is_finite())) else {
            return wrap_angle(wanted);
        };
        let (low, high) = (a.min(b), a.max(b));
        // Of all the angles that are the same way, the one between the limits
        // that is closest to `near`.
        let inside = |angle: f32, near: f32| {
            let first = low + (angle - low).rem_euclid(TAU);
            let more = ((high - first) / TAU).floor();
            (first <= high).then(|| first + ((near - first) / TAU).round().clamp(0.0, more) * TAU)
        };
        if self.yaw < low || self.yaw > high {
            self.yaw = inside(self.yaw, self.yaw).unwrap_or_else(|| {
                let (below, above) = (angle_delta(self.yaw, low), angle_delta(high, self.yaw));
                if below.abs() <= above.abs() {
                    low - below
                } else {
                    high + above
                }
            });
        }
        inside(wanted, self.yaw).unwrap_or_else(|| {
            let (below, above) = (
                angle_delta(wanted, low).abs(),
                angle_delta(high, wanted).abs(),
            );
            // A target in the middle of what it can't reach must not send it
            // from one end to the other and back.
            let at_low = (self.yaw - low).abs() < (high - self.yaw).abs();
            let for_low = if at_low { OTHER_END } else { -OTHER_END };
            if below - for_low <= above { low } else { high }
        })
    }
}

fn towards(now: f32, wanted: f32, most: f32) -> f32 {
    let way = wanted - now;
    if way.abs() <= most {
        wanted
    } else {
        now + most.copysign(way)
    }
}

/// The angle between two directions, also exact when it is very small.
fn between(a: Vec3, b: Vec3) -> f32 {
    a.cross(b).length().atan2(a.dot(b))
}

/// How a shot flies, for [`lead`].
///
/// This is smooth flight. A game that moves its shots in steps hits a little
/// beside it, by about half a step of falling: [`lead_by`] takes its own
/// formula.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct Shot {
    /// How fast it starts, in units a second.
    pub speed: f32,
    /// What pulls at it, in units a second, each second.
    pub gravity: Vec3,
    /// How much of its speed the air takes, as the `drag` of a `Body`: 0.1
    /// takes about a tenth in the first second.
    pub drag: f32,
    /// How long it flies at most, in seconds.
    pub lasts: f32,
    /// How far in front of the muzzle it starts. This is the length of the
    /// barrel if positions are taken from where the barrel turns.
    pub barrel: f32,
}

impl Default for Shot {
    fn default() -> Self {
        Self {
            speed: 50.0,
            gravity: Vec3::ZERO,
            drag: 0.0,
            lasts: 10.0,
            barrel: 0.0,
        }
    }
}

impl Shot {
    /// How far it got from where it started, after `seconds`.
    pub fn flight(&self, seconds: f32) -> Flight {
        let (k, t) = (self.drag.max(0.0), seconds);
        // Close to no drag the exact formula loses all its digits.
        let (reach, fall) = if k * t < 0.02 {
            let x = k * t;
            (
                t * (1.0 - x / 2.0 + x * x / 6.0),
                t * t * (0.5 - x / 6.0 + x * x / 24.0),
            )
        } else {
            let reach = -(-k * t).exp_m1() / k;
            (reach, (t - reach) / k)
        };
        Flight {
            reach,
            drop: self.gravity * fall,
        }
    }
}

/// How far a shot got after some time. It is at
/// `direction * speed * reach + drop` from where it was fired.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    /// The time it would have needed for the same way at its first speed:
    /// without drag, the time itself.
    pub reach: f32,
    /// How far gravity moved it.
    pub drop: Vec3,
}

/// Where to shoot, and when that hits: what [`lead`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lead {
    /// The direction to fire in, of length 1.
    pub direction: Vec3,
    /// How long the shot flies, in seconds.
    pub time: f32,
}

/// Where to shoot to hit something that moves steadily. `target` is where it
/// is, and `velocity` how it moves, both as seen from the muzzle: if shots
/// start with the speed of the ship they are fired from, take that off the
/// target's.
///
/// With gravity it is the flatter of the two arcs. `None` if no direction
/// hits it while the shot lasts.
///
/// ```
/// use quasar_math::{Shot, Vec3, lead};
/// let shot = Shot { speed: 50.0, ..Shot::default() };
/// // 40 ahead, and moving to the right.
/// let lead = lead(Vec3::new(0.0, 0.0, -40.0), Vec3::new(30.0, 0.0, 0.0), &shot).unwrap();
/// assert!((lead.time - 1.0).abs() < 1e-5);
/// assert!(lead.direction.abs_diff_eq(Vec3::new(0.6, 0.0, -0.8), 1e-5));
/// ```
pub fn lead(target: Vec3, velocity: Vec3, shot: &Shot) -> Option<Lead> {
    if !(target.is_finite() && velocity.is_finite() && shot.speed > 0.0)
        || target.length() <= shot.barrel
    {
        return None;
    }
    if shot.gravity != Vec3::ZERO || shot.drag > 0.0 {
        let start = shot.barrel / shot.speed;
        return lead_by(target, velocity, shot.speed, shot.lasts, |t| {
            let flight = shot.flight(t);
            Flight {
                reach: start + flight.reach,
                ..flight
            }
        });
    }
    // |target + velocity t| = barrel + speed t, for the first t after now.
    let (target, velocity) = (target.as_dvec3(), velocity.as_dvec3());
    let speed = f64::from(shot.speed);
    let a = speed * speed - velocity.length_squared();
    let barrel = f64::from(shot.barrel);
    let half = target.dot(velocity) - speed * barrel;
    let c = target.length_squared() - barrel * barrel;
    let root = half * half + a * c;
    if root < 0.0 {
        return None;
    }
    // This form also works for a target as fast as the shot, where `a` is 0.
    let time = c / (root.sqrt() - half);
    if !(time > 0.0 && time <= f64::from(shot.lasts)) {
        return None;
    }
    let direction = (target + velocity * time).as_vec3().try_normalize()?;
    Some(Lead {
        direction,
        time: time as f32,
    })
}

/// [`lead`] for a shot that flies in its own way: `flight` says how far it
/// got after a time, at most `lasts`. It is asked about a hundred times.
///
/// For a game that moves its shots in steps it is the sum of these steps:
///
/// ```
/// use quasar_math::{Flight, Vec3, lead_by};
/// // 20 steps a second. Each moves the shot, then takes 1 % of its speed,
/// // then adds gravity.
/// const STEP: f32 = 0.05;
/// const KEPT: f32 = 0.99;
/// let gravity = Vec3::new(0.0, -20.0, 0.0);
/// let flight = |seconds: f32| {
///     let steps = seconds / STEP;
///     let sum = (1.0 - KEPT.powf(steps)) / (1.0 - KEPT);
///     Flight {
///         reach: sum * STEP,
///         drop: gravity * STEP * STEP * (steps - sum) / (1.0 - KEPT),
///     }
/// };
/// let lead = lead_by(Vec3::new(0.0, 5.0, -60.0), Vec3::ZERO, 60.0, 10.0, flight).unwrap();
///
/// let (mut at, mut speed) = (Vec3::ZERO, lead.direction * 60.0);
/// for _ in 0..(lead.time / STEP).round() as usize {
///     at += speed * STEP;
///     speed = speed * KEPT + gravity * STEP;
/// }
/// assert!(at.distance(Vec3::new(0.0, 5.0, -60.0)) < 2.0);
/// ```
pub fn lead_by(
    target: Vec3,
    velocity: Vec3,
    speed: f32,
    lasts: f32,
    flight: impl Fn(f32) -> Flight,
) -> Option<Lead> {
    const LOOKS: u32 = 64;
    let valid = [speed, lasts].iter().all(|v| v.is_finite() && *v > 0.0);
    if !(valid && target.is_finite() && velocity.is_finite()) || target == Vec3::ZERO {
        return None;
    }
    // Where the shot has to get on its own, and how much of that is missing.
    let way = |t: f32| {
        let flight = flight(t);
        (target + velocity * t - flight.drop, flight.reach)
    };
    let missing = |t: f32| {
        let (way, reach) = way(t);
        way.length() - speed * reach
    };
    // Look along the time for the first moment when nothing is missing.
    // Early moments closer together, as shots at near targets need.
    let moment = |i: u32| {
        let part = i as f32 / LOOKS as f32;
        lasts * part * part
    };
    let (mut before, mut last) = ([f32::INFINITY; 2], [missing(0.0), 0.0]);
    let mut hit = None;
    for i in 1..=LOOKS {
        let t = moment(i);
        let now = missing(t);
        if now <= 0.0 {
            hit = Some((last[1], t));
            break;
        }
        // It was closest somewhere around the last look: maybe it got there.
        if last[0] <= before[0]
            && last[0] <= now
            && i > 1
            && let Some(low) = lowest(&missing, before[1], t)
        {
            hit = Some((before[1], low));
            break;
        }
        before = last;
        last = [now, t];
    }
    let (mut early, mut late) = hit?;
    for _ in 0..32 {
        let middle = (early + late) / 2.0;
        if missing(middle) > 0.0 {
            early = middle;
        } else {
            late = middle;
        }
    }
    Some(Lead {
        direction: way(late).0.try_normalize()?,
        time: late,
    })
}

/// A moment between two others at which nothing is missing.
fn lowest(missing: &impl Fn(f32) -> f32, mut from: f32, mut to: f32) -> Option<f32> {
    for _ in 0..24 {
        let third = (to - from) / 3.0;
        let (a, b) = (from + third, to - third);
        let (at_a, at_b) = (missing(a), missing(b));
        if at_a <= 0.0 {
            return Some(a);
        }
        if at_b <= 0.0 {
            return Some(b);
        }
        if at_a < at_b {
            to = b;
        } else {
            from = a;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    const DT: f32 = 0.05;

    fn towards_yaw(yaw: f32) -> Vec3 {
        forward_from_yaw_pitch(yaw, 0.0)
    }

    /// Steps until it stands still, and every yaw on the way.
    fn settle(mount: &mut AimMount, wanted: Vec3) -> (Aim, Vec<f32>) {
        let mut way = vec![mount.yaw];
        let mut aim = Aim::default();
        for _ in 0..400 {
            aim = mount.step(Quat::IDENTITY, wanted, DT);
            way.push(aim.yaw);
        }
        (aim, way)
    }

    #[test]
    fn without_limits_it_takes_the_shorter_way_round() {
        let mut mount = AimMount {
            yaw: 3.0,
            ..Default::default()
        };
        let (aim, way) = settle(&mut mount, towards_yaw(-3.0));
        assert!(aim.on_target && aim.reachable);
        assert!(way.iter().all(|yaw| yaw.abs() > 2.99), "{way:?}");
    }

    #[test]
    fn with_limits_it_never_turns_through_the_blocked_sector() {
        // All but a sector of 60 degrees behind it.
        let end = PI - 0.5;
        let mut mount = AimMount {
            yaw: end - 0.1,
            yaw_limits: Some([-end, end]),
            ..Default::default()
        };
        let (aim, way) = settle(&mut mount, towards_yaw(-end + 0.1));
        assert!(aim.on_target && aim.reachable);
        assert!(way.iter().all(|yaw| yaw.abs() <= end));
        assert!(way.iter().any(|yaw| yaw.abs() < 0.1), "the long way");

        // Limits around the back, where angles start again at half a turn.
        let mut mount = AimMount {
            yaw: -PI + 0.3,
            yaw_limits: Some([PI - 0.5, PI + 0.5]),
            ..Default::default()
        };
        let (aim, way) = settle(&mut mount, towards_yaw(PI - 0.4));
        assert!(aim.on_target && aim.reachable);
        assert!(
            way[1..].iter().all(|yaw| (yaw - PI).abs() <= 0.5),
            "{way:?}"
        );
    }

    #[test]
    fn a_target_outside_the_limits_is_followed_as_near_as_they_allow() {
        let mut mount = AimMount {
            yaw_limits: Some([-1.0, 1.0]),
            pitch_limits: [-0.1, 0.8],
            ..Default::default()
        };
        let (aim, _) = settle(&mut mount, towards_yaw(2.0));
        assert!(!aim.reachable && !aim.on_target);
        assert_eq!(aim.yaw, 1.0);
        let (aim, _) = settle(&mut mount, forward_from_yaw_pitch(-0.5, 1.2));
        assert!(!aim.reachable && !aim.on_target);
        assert!((aim.yaw + 0.5).abs() < 1e-5 && aim.pitch == 0.8);
        // Behind it, trembling from one side to the other.
        mount.yaw = 1.0;
        for i in 0..200 {
            let side = if i % 2 == 0 { 0.04 } else { -0.04 };
            mount.step(Quat::IDENTITY, towards_yaw(PI + side), DT);
            assert_eq!(mount.yaw, 1.0);
        }
        // Nearer to the other end by far: now it goes there.
        let (aim, _) = settle(&mut mount, towards_yaw(-2.0));
        assert_eq!(aim.yaw, -1.0);
    }

    #[test]
    fn it_comes_back_into_limits_at_its_own_speed() {
        for (yaw, back) in [(1.5, 1.0), (-1.5, -1.0), (1.5 - TAU, 1.0)] {
            let mut mount = AimMount {
                yaw,
                yaw_limits: Some([-1.0, 1.0]),
                yaw_speed: 1.0,
                ..Default::default()
            };
            let before = forward_from_yaw_pitch(mount.yaw, 0.0);
            let aim = mount.step(Quat::IDENTITY, towards_yaw(back), DT);
            let turned = between(before, towards_yaw(aim.yaw));
            assert!((turned - DT).abs() < 1e-4, "{turned} from {yaw}");
            assert!((aim.yaw - back).abs() < 0.5);
        }
    }

    #[test]
    fn straight_above_it_keeps_its_yaw() {
        let mut mount = AimMount {
            yaw: 0.7,
            ..Default::default()
        };
        for i in 0..200 {
            let shake = 0.003 * if i % 2 == 0 { 1.0 } else { -1.0 };
            let aim = mount.step(Quat::IDENTITY, Vec3::new(shake, 1.0, -shake), DT);
            assert!((aim.yaw - 0.7).abs() < 1e-6);
        }
        let aim = mount.step(Quat::IDENTITY, Vec3::Y, DT);
        assert!(aim.on_target && aim.reachable);
        // Not when it can't look up so far.
        mount.pitch_limits = [0.0, 1.0];
        let (aim, _) = settle(&mut mount, Vec3::Y);
        assert!(!aim.reachable && !aim.on_target && (aim.yaw - 0.7).abs() < 1e-6);
    }

    #[test]
    fn it_stays_on_target_while_the_ship_rolls() {
        let mut mount = AimMount::default();
        let wanted = Vec3::new(3.0, 1.0, -2.0);
        for i in 0..400 {
            let t = i as f32 * DT;
            let base = Quat::from_rotation_y(0.5 * t) * Quat::from_rotation_z(0.3 * t.sin());
            let aim = mount.step(base, wanted, DT);
            if i > 60 {
                assert!(aim.on_target, "{i}");
                let looks = base * mount.rotation() * Vec3::NEG_Z;
                assert!(between(looks, wanted) < 0.001);
            }
        }
    }

    #[test]
    fn it_keeps_to_its_speeds_and_bears_odd_input() {
        let mut mount = AimMount {
            yaw_speed: 1.0,
            pitch_speed: 0.5,
            ..Default::default()
        };
        let aim = mount.step(Quat::IDENTITY, forward_from_yaw_pitch(1.0, 1.0), 0.1);
        assert!((aim.yaw - 0.1).abs() < 1e-6 && (aim.pitch - 0.05).abs() < 1e-6);
        let before = mount;
        for wanted in [Vec3::ZERO, Vec3::NAN, Vec3::INFINITY] {
            let aim = mount.step(Quat::IDENTITY, wanted, 0.1);
            assert!(!aim.on_target && !aim.reachable);
        }
        for seconds in [0.0, -1.0, f32::NAN] {
            mount.step(Quat::IDENTITY, Vec3::NEG_X, seconds);
        }
        assert_eq!(mount, before);
        mount.yaw_speed = f32::INFINITY;
        mount.pitch_speed = f32::INFINITY;
        assert!(mount.step(Quat::IDENTITY, Vec3::NEG_X, 0.1).on_target);
    }

    /// How far off `lead` is when its shot is where it should hit.
    fn miss(target: Vec3, velocity: Vec3, shot: &Shot, lead: Lead) -> f32 {
        let flight = shot.flight(lead.time);
        let at = lead.direction * (shot.barrel + shot.speed * flight.reach) + flight.drop;
        at.distance(target + velocity * lead.time)
    }

    #[test]
    fn a_led_shot_hits() {
        let pull = Vec3::new(0.0, -9.81, 0.0);
        let mut hits = 0;
        for (gravity, drag) in [
            (Vec3::ZERO, 0.0),
            (pull, 0.0),
            (Vec3::ZERO, 0.3),
            (pull, 0.2),
        ] {
            let shot = Shot {
                speed: 60.0,
                gravity,
                drag,
                lasts: 10.0,
                barrel: 0.0,
            };
            for i in 0..500 {
                let shot = Shot {
                    barrel: (i % 4) as f32 * 0.3,
                    ..shot
                };
                let turn = i as f32 * 2.399;
                let far = 1.0 + (i % 50) as f32 * 2.0;
                let target = Vec3::new(
                    turn.sin() * far,
                    (i % 7) as f32 * 3.0 - 9.0,
                    turn.cos() * far,
                );
                let velocity = Vec3::new((i % 11) as f32 * 4.0 - 20.0, (i % 3) as f32 - 1.0, 7.0);
                if let Some(lead) = lead(target, velocity, &shot) {
                    hits += 1;
                    let miss = miss(target, velocity, &shot, lead);
                    assert!(miss < 0.01, "{target} {velocity} {shot:?}: {miss}");
                    assert!((lead.direction.length() - 1.0).abs() < 1e-5);
                }
            }
        }
        assert!(hits > 1700, "{hits}");
    }

    #[test]
    fn with_gravity_it_takes_the_flat_arc_up_to_the_last_bit_of_range() {
        let shot = Shot {
            speed: 30.0,
            gravity: Vec3::new(0.0, -10.0, 0.0),
            lasts: 20.0,
            ..Default::default()
        };
        // At 45 degrees a shot gets speed² / gravity = 90 far.
        let at = |far: f32| lead(Vec3::new(0.0, 0.0, -far), Vec3::ZERO, &shot);
        let near = at(45.0).unwrap();
        let pitch = near.direction.y.asin();
        assert!((pitch - 15.0_f32.to_radians()).abs() < 1e-3, "{pitch}");
        let most = at(89.99).unwrap();
        assert!(most.direction.y.asin() < 46.0_f32.to_radians());
        assert!(at(90.1).is_none());
    }

    #[test]
    fn what_cannot_be_hit_gives_nothing() {
        let shot = Shot {
            speed: 20.0,
            ..Default::default()
        };
        let ahead = Vec3::new(0.0, 0.0, -50.0);
        let away = Vec3::new(0.0, 0.0, -20.0);
        assert!(lead(ahead, away, &shot).is_none(), "as fast as the shot");
        assert!(lead(ahead, away * 2.0, &shot).is_none());
        // As fast, but coming closer.
        assert!((lead(ahead, -away, &shot).unwrap().time - 1.25).abs() < 1e-4);
        // Faster than the shot, and passing by.
        assert!(lead(ahead, Vec3::new(2.0, 0.0, 40.0), &shot).is_some());
        assert!(lead(ahead * 10.0, Vec3::ZERO, &shot).is_none(), "too far");
        assert!(lead(Vec3::ZERO, Vec3::ZERO, &shot).is_none());
        assert!(lead(Vec3::NAN, Vec3::ZERO, &shot).is_none());
        let still = Shot { speed: 0.0, ..shot };
        assert!(lead(ahead, Vec3::ZERO, &still).is_none());
        // Drag stops it before it is there.
        let slowed = Shot { drag: 0.5, ..shot };
        assert!(lead(Vec3::new(0.0, 0.0, -39.0), Vec3::ZERO, &slowed).is_some());
        assert!(lead(Vec3::new(0.0, 0.0, -41.0), Vec3::ZERO, &slowed).is_none());
    }
}
