//! What is sent all the time, in few bytes: where things moved to
//! ([`Moves`]), and what a player did ([`Inputs`]).
//!
//! Both go over an unreliable channel, so any of it may get lost. A host
//! tells of every movement for a while after it ended, and of everything now
//! and then ([`Moves::is_due`]); a player sends the last ticks again and
//! again.
use crate::{Reader, Writer};
use quasar_math::{DVec3, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// Where something is.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Place {
    /// A place in the world, in the numbers of this body: where it is on the
    /// ship, wherever that goes. The body's scale doesn't matter.
    pub fn inside(&self, of: &Place) -> Place {
        let back = self.rotation.inverse();
        Place {
            translation: back * (of.translation - self.translation),
            rotation: back * of.rotation,
            scale: of.scale,
        }
    }

    /// The other way round: a place on this body as one in the world.
    pub fn outside(&self, of: &Place) -> Place {
        Place {
            translation: self.translation + self.rotation * of.translation,
            rotation: self.rotation * of.rotation,
            scale: of.scale,
        }
    }

    /// Whether this is a place at all. A body that blew up may be nowhere:
    /// it has numbers that aren't finite, or no rotation.
    pub fn is_sound(&self) -> bool {
        let turn = self.rotation.length_squared();
        self.translation.is_finite() && self.scale.is_finite() && turn.is_finite() && turn > 1e-6
    }
}

/// Where something moved to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    /// Its number, the same on every computer.
    pub id: u32,
    pub at: Place,
    /// Another number than before: it didn't pass what is in between.
    pub jumps: u8,
    /// The number of the body that it stands on, for the player who steers
    /// it: `at` is then [inside](Place::inside) that body. See
    /// [`SmoothPrediction`](crate::SmoothPrediction).
    pub on: Option<u32>,
}

/// Those that count from the same place.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MovedFrom {
    /// Which level or map they are in, as a number.
    pub level: u32,
    /// Far out, the small numbers in [`Moved`] stay exact this way. What
    /// stands [on](Moved::on) something doesn't count from here.
    pub origin: DVec3,
    pub moved: Vec<Moved>,
}

/// A piece of news about what moved.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Moves {
    /// Goes up when all that came before is over, such as with a new map.
    pub round: u32,
    /// The host's tick.
    pub tick: u32,
    /// The last tick of this player whose input the host has used.
    pub used: u32,
    pub from: Vec<MovedFrom>,
}

const TURNED: u8 = 1;
const SCALED: u8 = 2;
const ON: u8 = 4;
/// What stands before each [`MovedFrom`].
const FROM: usize = 4 + 3 * 8 + 1;
/// A [`Moved`] that is neither turned nor scaled, and on nothing.
const THING: usize = 4 + 1 + 1 + 3 * 4;

/// For how many ticks a movement is told of again after it ended.
const AGAIN: u32 = 30;
/// After how many ticks everything is told of again, moved or not.
const EVERYTHING: u32 = 256;

impl Moves {
    /// Whether what moved last in the tick `moved` is told of in `tick`, if
    /// there is news `every` so many ticks.
    pub fn is_due(id: u32, moved: u32, tick: u32, every: u32) -> bool {
        let turns = (EVERYTHING / every.max(1)).max(1);
        tick.wrapping_sub(moved) <= AGAIN || id % turns == (tick / every.max(1)) % turns
    }

    /// Packets of up to `most` bytes that can each be read alone. There is
    /// always one: it tells the time, and which input was used. What has no
    /// [place](Place::is_sound) is left out.
    pub fn write(&self, most: usize) -> Vec<Vec<u8>> {
        let head = |out: &mut Vec<u8>| {
            let mut w = Writer(out);
            w.u32(self.round);
            w.u32(self.tick);
            w.u32(self.used);
        };
        let mut packets = Vec::new();
        let some = self
            .from
            .iter()
            .map(|p| FROM + p.moved.len() * THING)
            .sum::<usize>();
        let start = || Vec::with_capacity(most.min(some + FROM));
        let mut out = start();
        head(&mut out);
        let empty = out.len();
        for part in self.from.iter().filter(|p| p.origin.is_finite()) {
            // Where the number of things in this part is written.
            let mut count: Option<usize> = None;
            for moved in part.moved.iter().filter(|m| m.at.is_sound()) {
                if out.len() + moved.size() + FROM > most && out.len() > empty {
                    packets.push(std::mem::replace(&mut out, start()));
                    head(&mut out);
                    count = None;
                }
                let at = *count.get_or_insert_with(|| {
                    let mut w = Writer(&mut out);
                    w.u32(part.level);
                    part.origin.to_array().iter().for_each(|v| w.f64(*v));
                    w.u8(0);
                    out.len() - 1
                });
                moved.write(&mut out);
                out[at] += 1;
                if out[at] == u8::MAX {
                    count = None;
                }
            }
        }
        if out.len() > empty || packets.is_empty() {
            packets.push(out);
        }
        packets
    }

    /// What is in one of these packets. `None` if it isn't one.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader(bytes);
        let mut moves = Self {
            round: r.u32()?,
            tick: r.u32()?,
            used: r.u32()?,
            from: Vec::new(),
        };
        while !r.is_empty() {
            let level = r.u32()?;
            let origin = DVec3::new(r.f64()?, r.f64()?, r.f64()?);
            let origin = origin.is_finite().then_some(origin)?;
            let count = r.u8()?;
            let moved = (0..count).map(|_| Moved::read(&mut r));
            moves.from.push(MovedFrom {
                level,
                origin,
                moved: moved.collect::<Option<_>>()?,
            });
        }
        Some(moves)
    }
}

impl Moved {
    /// How many bytes it is written in.
    fn size(&self) -> usize {
        let turned = self.at.rotation != Quat::IDENTITY;
        let scaled = self.at.scale != Vec3::ONE;
        THING
            + if turned { 4 * 2 } else { 0 }
            + if scaled { 3 * 4 } else { 0 }
            + if self.on.is_some() { 4 } else { 0 }
    }

    fn write(&self, out: &mut Vec<u8>) {
        let turned = self.at.rotation != Quat::IDENTITY;
        let scaled = self.at.scale != Vec3::ONE;
        let mut w = Writer(out);
        w.u32(self.id);
        let flag = |is: bool, flag: u8| if is { flag } else { 0 };
        w.u8(flag(turned, TURNED) | flag(scaled, SCALED) | flag(self.on.is_some(), ON));
        w.u8(self.jumps);
        write_vector(&mut w, self.at.translation);
        if turned {
            for v in self.at.rotation.normalize().to_array() {
                w.u16((v * 32767.0).round() as i16 as u16);
            }
        }
        if scaled {
            write_vector(&mut w, self.at.scale);
        }
        if let Some(on) = self.on {
            w.u32(on);
        }
    }

    fn read(r: &mut Reader<'_>) -> Option<Self> {
        let id = r.u32()?;
        let flags = r.u8()?;
        let jumps = r.u8()?;
        let mut at = Place {
            translation: read_vector(r)?,
            ..Place::default()
        };
        if flags & TURNED != 0 {
            let mut v = [0.0; 4];
            for v in &mut v {
                *v = f32::from(r.u16()? as i16) / 32767.0;
            }
            let turn = Quat::from_array(v);
            if turn.length_squared() < 0.5 {
                return None;
            }
            at.rotation = turn.normalize();
        }
        if flags & SCALED != 0 {
            at.scale = read_vector(r)?;
        }
        let on = match flags & ON {
            0 => None,
            _ => Some(r.u32()?),
        };
        Some(Self { id, at, jumps, on })
    }
}

fn write_vector(w: &mut Writer<'_>, v: Vec3) {
    v.to_array().iter().for_each(|v| w.f32(*v));
}

fn read_vector(r: &mut Reader<'_>) -> Option<Vec3> {
    let v = Vec3::new(r.f32()?, r.f32()?, r.f32()?);
    v.is_finite().then_some(v)
}

/// What a player did, for some ticks in a row: the last ones again, in case
/// they got lost. `T` is all of one tick.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Inputs<T> {
    /// As in [`Moves::round`].
    pub round: u32,
    /// The tick of the host that the player saw during the last of these
    /// ([`HostClock::shown`](crate::HostClock::shown)).
    pub seen: f64,
    /// The player's tick of the first.
    pub first: u32,
    pub ticks: Vec<T>,
}

impl<T> Inputs<T> {
    /// With their ticks, oldest first.
    pub fn each(self) -> impl Iterator<Item = (u32, T)> {
        let first = self.first;
        let ticks = (0..).zip(self.ticks);
        ticks.map_while(move |(i, input)| Some((first.checked_add(i)?, input)))
    }
}

impl<T: Serialize> Inputs<T> {
    /// Up to `most` bytes. The oldest ticks are left out if there is no room
    /// for all.
    pub fn write(&self, most: usize) -> Vec<u8> {
        let mut without = 0;
        loop {
            let ticks = &self.ticks[without..];
            let some = (self.round, self.seen, self.first + without as u32, ticks);
            let out = postcard::to_allocvec(&some).expect("plain data");
            if out.len() <= most || ticks.len() <= 1 {
                return out;
            }
            without += 1;
        }
    }
}

impl<T: for<'a> Deserialize<'a>> Inputs<T> {
    /// `None` if it isn't one.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let read: Self = postcard::from_bytes(bytes).ok()?;
        let last = u32::try_from(read.ticks.len()).ok()?;
        let sound = read.seen.is_finite() && read.first.checked_add(last).is_some();
        sound.then_some(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: usize = 1000;

    #[test]
    fn moves_arrive_as_they_were_sent() {
        let moved = |i: u32| Moved {
            id: i,
            at: Place {
                translation: Vec3::new(i as f32, -0.5, 1e4),
                rotation: if i.is_multiple_of(3) {
                    Quat::IDENTITY
                } else {
                    Quat::from_rotation_y(i as f32)
                },
                scale: if i.is_multiple_of(5) {
                    Vec3::splat(2.0)
                } else {
                    Vec3::ONE
                },
            },
            jumps: i as u8,
            on: i.is_multiple_of(7).then_some(i * 3),
        };
        let all = Moves {
            round: 3,
            tick: 70_000,
            used: 12,
            from: vec![
                MovedFrom {
                    level: 7,
                    origin: DVec3::new(1e9, 0.0, -4096.0),
                    moved: (0..300).map(moved).collect(),
                },
                MovedFrom {
                    level: 0,
                    origin: DVec3::ZERO,
                    moved: (300..303).map(moved).collect(),
                },
            ],
        };
        let mut seen = Vec::new();
        let packets = all.write(MOST);
        assert!(packets.len() > 5);
        for packet in packets {
            assert!(packet.len() <= MOST);
            // Cut short, it is nothing.
            assert!(Moves::read(&packet[..packet.len() - 1]).is_none());
            let read = Moves::read(&packet).unwrap();
            assert_eq!((read.round, read.tick, read.used), (3, 70_000, 12));
            for part in read.from {
                assert_eq!(part.level == 0, part.origin == DVec3::ZERO);
                seen.extend(part.moved.into_iter().map(|m| (part.origin, m)));
            }
        }
        assert_eq!(seen.len(), 303);
        for i in 0..8 {
            let mut out = Vec::new();
            moved(i).write(&mut out);
            assert_eq!(out.len(), moved(i).size());
        }
        for (i, (origin, m)) in seen.iter().enumerate() {
            let was = moved(i as u32);
            assert_eq!(*origin, all.from[usize::from(i >= 300)].origin);
            assert_eq!(
                (m.id, m.jumps, m.on, m.at.translation),
                (was.id, was.jumps, was.on, was.at.translation)
            );
            assert!(m.at.rotation.dot(was.at.rotation).abs() > 0.9999);
            assert_eq!(m.at.scale, was.at.scale);
        }
        let nothing = Moves::default().write(MOST);
        assert_eq!(Moves::read(&nothing[0]), Some(Moves::default()));
    }

    #[test]
    fn what_is_nowhere_is_left_out_and_the_rest_arrives() {
        let at = |change: fn(&mut Place)| {
            let mut at = Place::default();
            change(&mut at);
            at
        };
        let places = [
            at(|p| p.translation.x = 1.0),
            at(|p| p.translation.y = f32::NAN),
            at(|p| p.scale.z = f32::INFINITY),
            at(|p| p.rotation = Quat::from_xyzw(0.0, 0.0, 0.0, 0.0)),
            at(|p| p.rotation = Quat::from_xyzw(0.0, f32::NAN, 0.0, 1.0)),
            // Not of length 1, but it can be made so.
            at(|p| p.rotation = Quat::from_xyzw(0.0, 0.3, 0.0, 0.0)),
        ];
        let moved = |(id, at): (usize, &Place)| Moved {
            id: id as u32,
            at: *at,
            jumps: 0,
            on: None,
        };
        let from = |origin: DVec3| MovedFrom {
            level: 0,
            origin,
            moved: places.iter().enumerate().map(moved).collect(),
        };
        let all = Moves {
            from: vec![from(DVec3::ZERO), from(DVec3::splat(f64::NAN))],
            ..Moves::default()
        };
        let packets = all.write(MOST);
        let read = Moves::read(&packets[0]).expect("it can be read");
        let came: Vec<u32> = read.from[0].moved.iter().map(|m| m.id).collect();
        assert_eq!((packets.len(), read.from.len(), came), (1, 1, vec![0, 5]));
        let turn = read.from[0].moved[1].at.rotation;
        assert!(turn.dot(Quat::from_xyzw(0.0, 1.0, 0.0, 0.0)) > 0.9999);
    }

    #[test]
    fn inputs_at_the_end_of_time_are_read() {
        let packet = |first| {
            let inputs = Inputs {
                first,
                ticks: vec![1u8],
                ..Inputs::default()
            };
            Inputs::<u8>::read(&inputs.write(MOST))
        };
        assert!(packet(u32::MAX).is_none());
        let last = packet(u32::MAX - 1).unwrap();
        assert_eq!(last.each().collect::<Vec<_>>(), [(u32::MAX - 1, 1)]);
        let past = Inputs {
            first: u32::MAX,
            ticks: vec![1, 2],
            ..Inputs::default()
        };
        assert_eq!(past.each().collect::<Vec<_>>(), [(u32::MAX, 1)]);
    }

    #[test]
    fn old_inputs_make_room() {
        let tick = |i: u8| vec![i; 300];
        let inputs = Inputs {
            round: 1,
            seen: 7.5,
            first: 10,
            ticks: (0..8).map(tick).collect(),
        };
        let packet = inputs.write(MOST);
        assert!(packet.len() <= MOST);
        let read = Inputs::<Vec<u8>>::read(&packet).unwrap();
        assert_eq!((read.seen, read.first, read.ticks.len()), (7.5, 15, 3));
        assert_eq!(read.each().last(), Some((17, tick(7))));
    }

    #[test]
    fn everything_is_told_of_now_and_then() {
        for id in [0, 77, 255, 1000] {
            let told = |t: &u32| t.is_multiple_of(3) && Moves::is_due(id, 0, *t, 3);
            assert_eq!(
                (1000..1000 + EVERYTHING / 3 * 3).filter(told).count(),
                1,
                "{id}"
            );
        }
        assert!(Moves::is_due(5, 990, 1000, 3));
    }
}
