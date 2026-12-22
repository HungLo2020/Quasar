//! What host and players say to each other, and how that is written
//! ([`NetFormat`]).
use crate::saves::record::{Above, Record};
use crate::scenes::Opened;
use quasar_components::Transform;
use quasar_components::multiplayer::PlayerId;
use quasar_ecs::prelude::NetworkId;
use quasar_math::{DVec3, Quat, Vec3};
use quasar_replicate::{FRAGMENT, Reader, Writer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Goes up when old and new versions of the engine can't play together.
pub const VERSION: u32 = 1;

/// What the first byte of a message says it is.
pub(super) const SAID: u8 = 0;
pub(super) const MOVES: u8 = 1;
pub(super) const INPUTS: u8 = 2;

/// Bytes that fit into one packet, after the first.
pub const PACKET: usize = FRAGMENT - 1;

/// How messages are written, for a game that has a format already or wants a
/// smaller one: [`MultiplayerPlugin::format`]. What a method isn't there for
/// stays as in [`UsualMessages`], so a format can be about the moves alone.
/// All who play together need the same one: change
/// [`MultiplayerPlugin::version`] with it.
///
/// Quasar sends them ([`quasar_replicate`]): some in order and without loss,
/// the moves and inputs quickly. `None` is a message that can't be read;
/// whoever sent it is sent away, or leaves.
///
/// [`MultiplayerPlugin::format`]: super::MultiplayerPlugin::format
/// [`MultiplayerPlugin::version`]: super::MultiplayerPlugin::version
pub trait NetFormat: std::fmt::Debug + Send + Sync + 'static {
    fn write_from_host(&self, message: &FromHost) -> Vec<u8> {
        serde_json::to_vec(message).expect("plain data")
    }
    fn read_from_host(&self, bytes: &[u8]) -> Option<FromHost> {
        serde_json::from_slice(bytes).ok()
    }
    fn write_from_player(&self, message: &FromPlayer) -> Vec<u8> {
        serde_json::to_vec(message).expect("plain data")
    }
    fn read_from_player(&self, bytes: &[u8]) -> Option<FromPlayer> {
        serde_json::from_slice(bytes).ok()
    }
    /// Packets of up to [`PACKET`] bytes that can each be read alone.
    fn write_moves(&self, moves: &Moves) -> Vec<Vec<u8>> {
        moves.write()
    }
    /// What is in one of these packets.
    fn read_moves(&self, bytes: &[u8]) -> Option<Moves> {
        Moves::read(bytes)
    }
    /// Up to [`PACKET`] bytes. The oldest ticks are left out if there is no
    /// room for all.
    fn write_inputs(&self, inputs: &Inputs) -> Vec<u8> {
        inputs.write()
    }
    fn read_inputs(&self, bytes: &[u8]) -> Option<Inputs> {
        Inputs::read(bytes)
    }
}

/// Quasar's own format: JSON for what happens now and then, few bytes for
/// what is sent all the time.
#[derive(Clone, Copy, Debug, Default)]
pub struct UsualMessages;

impl NetFormat for UsualMessages {}

/// Reads again all that `F` writes, and stops the program with a message if
/// it says something else. For tests, and while a format is new. Where
/// something moved to may be a little off, since that is how formats save
/// bytes, but nothing may be missing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Checked<F>(pub F);

impl<F> Checked<F> {
    fn same<T: Serialize>(what: &str, was: &T, now: Option<T>) {
        let now = now.unwrap_or_else(|| panic!("the network format can't read its own {what}"));
        let text = |v: &T| serde_json::to_value(v).expect("plain data");
        let (was, now) = (text(was), text(&now));
        assert_eq!(was, now, "the network format changes {what}");
    }
}

impl<F: NetFormat> NetFormat for Checked<F> {
    fn write_from_host(&self, message: &FromHost) -> Vec<u8> {
        let bytes = self.0.write_from_host(message);
        Self::same("host's message", message, self.0.read_from_host(&bytes));
        bytes
    }
    fn read_from_host(&self, bytes: &[u8]) -> Option<FromHost> {
        self.0.read_from_host(bytes)
    }
    fn write_from_player(&self, message: &FromPlayer) -> Vec<u8> {
        let bytes = self.0.write_from_player(message);
        Self::same("player's message", message, self.0.read_from_player(&bytes));
        bytes
    }
    fn read_from_player(&self, bytes: &[u8]) -> Option<FromPlayer> {
        self.0.read_from_player(bytes)
    }
    fn write_moves(&self, moves: &Moves) -> Vec<Vec<u8>> {
        let packets = self.0.write_moves(moves);
        let read = |packet: &Vec<u8>| {
            assert!(packet.len() <= PACKET, "{} bytes in a packet", packet.len());
            let now = self.0.read_moves(packet);
            let now = now.expect("the network format can't read its own moves");
            let head = |m: &Moves| (m.round, m.tick, m.used);
            assert_eq!(head(&now), head(moves), "the network format changes moves");
            now
        };
        let ids = |moves: &[Moves]| {
            let from = moves.iter().flat_map(|m| &m.from);
            let all = from.flat_map(|f| f.moved.iter().map(|m| (m.id, f.level, m.jumps)));
            let mut all: Vec<_> = all.collect();
            all.sort_unstable();
            all
        };
        let now: Vec<Moves> = packets.iter().map(read).collect();
        let was = ids(std::slice::from_ref(moves));
        assert_eq!(ids(&now), was, "the network format changes what moved");
        packets
    }
    fn read_moves(&self, bytes: &[u8]) -> Option<Moves> {
        self.0.read_moves(bytes)
    }
    fn write_inputs(&self, inputs: &Inputs) -> Vec<u8> {
        let bytes = self.0.write_inputs(inputs);
        let now = self.0.read_inputs(&bytes);
        let mut was = inputs.clone();
        if let Some(now) = &now {
            // The oldest may be left out.
            let without = now.first.saturating_sub(was.first) as usize;
            was.first = now.first;
            was.ticks.drain(..without.min(was.ticks.len()));
        }
        Self::same("inputs", &was, now);
        bytes
    }
    fn read_inputs(&self, bytes: &[u8]) -> Option<Inputs> {
        self.0.read_inputs(bytes)
    }
}

/// A host tells a player. In this order, and nothing gets lost.
#[derive(Serialize, Deserialize, Debug)]
pub enum FromHost {
    Welcome {
        you: PlayerId,
    },
    /// Everyone who plays, by name.
    Players(BTreeMap<PlayerId, String>),
    /// Which scenes are open. What came before is over: `round` tells this
    /// from the last time.
    Scenes {
        round: u32,
        open: Vec<Opened>,
    },
    /// What there is, or changed.
    Things {
        round: u32,
        things: Vec<Thing>,
    },
    /// All that was there when the player came has been sent.
    AllThere {
        round: u32,
    },
    /// A shared resource is this now (as JSON).
    Resource {
        name: String,
        value: String,
    },
    /// A message of the game.
    Note {
        name: String,
        what: Vec<u8>,
    },
}

/// A player tells the host.
#[derive(Serialize, Deserialize, Debug)]
pub enum FromPlayer {
    /// The scenes of that round are open here.
    Ready { round: u32 },
    /// Something the game asks for.
    Ask { name: String, what: Vec<u8> },
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub enum Thing {
    /// An entity with what is below it. `ids` are theirs, in the order they
    /// come in the record.
    Here {
        ids: Vec<NetworkId>,
        record: Box<Record>,
        /// What it hangs on, if that is shared too.
        on: Option<NetworkId>,
    },
    Gone(NetworkId),
    /// A component, by name, is this now (as JSON).
    Set(NetworkId, String, String),
    Without(NetworkId, String),
    Hangs(NetworkId, Option<Above>),
    /// What was changed in the blocks or tiles of this entity (as JSON).
    Ground(NetworkId, String),
}

/// A message with its first byte.
pub(super) fn packet(kind: u8, message: &[u8]) -> Vec<u8> {
    [&[kind], message].concat()
}

/// Where something moved to.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    pub id: NetworkId,
    pub at: Transform,
    /// Another number than before: it didn't pass what is in between.
    pub jumps: u8,
}

/// Those that count from the same place.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MovedFrom {
    /// Which level, see [`level_number`].
    pub level: u32,
    pub origin: DVec3,
    pub moved: Vec<Moved>,
}

/// A piece of news about what moved. It may get lost.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Moves {
    pub round: u32,
    /// The host's tick.
    pub tick: u32,
    /// The last tick of this player whose input the host has used.
    pub used: u32,
    pub from: Vec<MovedFrom>,
}

const TURNED: u8 = 1;
const SCALED: u8 = 2;
/// What stands before each [`MovedFrom`].
const FROM: usize = 4 + 3 * 8 + 1;

/// A level's name as a number. The main level is 0.
pub fn level_number(name: &str) -> u32 {
    let fnv = |n: u32, b: u8| (n ^ u32::from(b)).wrapping_mul(0x0100_0193);
    if name.is_empty() {
        0
    } else {
        name.bytes().fold(0x811c_9dc5, fnv).max(1)
    }
}

fn float(w: &mut Writer<'_>, v: f32) {
    w.u32(v.to_bits());
}

fn read_float(r: &mut Reader<'_>) -> Option<f32> {
    r.u32().map(f32::from_bits).filter(|v| v.is_finite())
}

fn vector(w: &mut Writer<'_>, v: Vec3) {
    v.to_array().iter().for_each(|v| float(w, *v));
}

fn read_vector(r: &mut Reader<'_>) -> Option<Vec3> {
    Some(Vec3::new(read_float(r)?, read_float(r)?, read_float(r)?))
}

fn long(w: &mut Writer<'_>, v: f64) {
    let v = v.to_bits();
    w.u32(v as u32);
    w.u32((v >> 32) as u32);
}

fn read_long(r: &mut Reader<'_>) -> Option<f64> {
    let low = u64::from(r.u32()?);
    let v = f64::from_bits(low | u64::from(r.u32()?) << 32);
    v.is_finite().then_some(v)
}

impl Moves {
    /// In [`UsualMessages`].
    fn write(&self) -> Vec<Vec<u8>> {
        let head = |out: &mut Vec<u8>| {
            let mut w = Writer(out);
            w.u32(self.round);
            w.u32(self.tick);
            w.u32(self.used);
        };
        let mut packets = Vec::new();
        let mut out = Vec::new();
        head(&mut out);
        let empty = out.len();
        for part in self.from.iter().filter(|p| !p.moved.is_empty()) {
            // Where the number of things in this part is written.
            let mut count: Option<usize> = None;
            for moved in &part.moved {
                let mut one = Vec::new();
                moved.write(&mut one);
                if out.len() + one.len() + FROM > PACKET && out.len() > empty {
                    packets.push(std::mem::take(&mut out));
                    head(&mut out);
                    count = None;
                }
                let at = *count.get_or_insert_with(|| {
                    let mut w = Writer(&mut out);
                    w.u32(part.level);
                    part.origin.to_array().iter().for_each(|v| long(&mut w, *v));
                    w.u8(0);
                    out.len() - 1
                });
                out.extend(one);
                out[at] += 1;
                if out[at] == u8::MAX {
                    count = None;
                }
            }
        }
        // Also without any: it tells the time, and which input was used.
        if out.len() > empty || packets.is_empty() {
            packets.push(out);
        }
        packets
    }

    fn read(bytes: &[u8]) -> Option<Self> {
        let mut r = Reader(bytes);
        let mut moves = Self {
            round: r.u32()?,
            tick: r.u32()?,
            used: r.u32()?,
            from: Vec::new(),
        };
        while !r.is_empty() {
            let level = r.u32()?;
            let origin = DVec3::new(read_long(&mut r)?, read_long(&mut r)?, read_long(&mut r)?);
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
    fn write(&self, out: &mut Vec<u8>) {
        let turned = self.at.rotation != Quat::IDENTITY;
        let scaled = self.at.scale != Vec3::ONE;
        let mut w = Writer(out);
        w.u32(self.id.0);
        w.u8(if turned { TURNED } else { 0 } | if scaled { SCALED } else { 0 });
        w.u8(self.jumps);
        vector(&mut w, self.at.translation);
        if turned {
            for v in self.at.rotation.to_array() {
                w.u16((v.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16);
            }
        }
        if scaled {
            vector(&mut w, self.at.scale);
        }
    }

    fn read(r: &mut Reader<'_>) -> Option<Self> {
        let id = NetworkId(r.u32()?);
        let flags = r.u8()?;
        let jumps = r.u8()?;
        let translation = read_vector(r)?;
        let mut rotation = Quat::IDENTITY;
        if flags & TURNED != 0 {
            let mut v = [0.0; 4];
            for v in &mut v {
                *v = f32::from(r.u16()? as i16) / 32767.0;
            }
            let turn = Quat::from_array(v);
            if turn.length_squared() < 0.5 {
                return None;
            }
            rotation = turn.normalize();
        }
        let scale = if flags & SCALED != 0 {
            read_vector(r)?
        } else {
            Vec3::ONE
        };
        Some(Self {
            id,
            at: Transform {
                translation,
                rotation,
                scale,
            },
            jumps,
        })
    }
}

/// What a player did, for some ticks in a row: the last ones again, in case
/// they got lost. It may get lost.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Inputs {
    pub round: u32,
    /// The player's tick of the first.
    pub first: u32,
    pub ticks: Vec<Input>,
}

/// One tick's input components: whose, which kind (in the order the game
/// added them), and what is in them.
pub type Input = Vec<(NetworkId, u8, Vec<u8>)>;

impl Inputs {
    /// In [`UsualMessages`].
    fn write(&self) -> Vec<u8> {
        let mut without = 0;
        loop {
            let ticks = &self.ticks[without..];
            let some = (self.round, self.first + without as u32, ticks);
            let out = postcard::to_allocvec(&some).expect("plain data");
            if out.len() <= PACKET || ticks.len() <= 1 {
                return out;
            }
            without += 1;
        }
    }

    fn read(bytes: &[u8]) -> Option<Self> {
        postcard::from_bytes(bytes).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_arrive_as_they_were_sent() {
        let moved = |i: u32| Moved {
            id: NetworkId(i),
            at: Transform {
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
        };
        let all = Moves {
            round: 3,
            tick: 70_000,
            used: 12,
            from: vec![
                MovedFrom {
                    level: level_number("deep"),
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
        let packets = all.write();
        assert!(packets.len() > 5);
        for packet in packets {
            assert!(packet.len() <= PACKET);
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
        for (i, (origin, m)) in seen.iter().enumerate() {
            let was = moved(i as u32);
            assert_eq!(*origin, all.from[usize::from(i >= 300)].origin);
            assert_eq!(
                (m.id, m.jumps, m.at.translation),
                (was.id, was.jumps, was.at.translation)
            );
            assert!(m.at.rotation.dot(was.at.rotation).abs() > 0.9999);
            assert_eq!(m.at.scale, was.at.scale);
        }
        let nothing = Moves::default().write();
        assert_eq!(Moves::read(&nothing[0]), Some(Moves::default()));
    }

    #[test]
    fn old_inputs_make_room() {
        let tick = |i: u8| vec![(NetworkId(1), 0, vec![i; 300])];
        let inputs = Inputs {
            round: 1,
            first: 10,
            ticks: (0..8).map(tick).collect(),
        };
        let packet = inputs.write();
        assert!(packet.len() <= PACKET);
        let read = Inputs::read(&packet).unwrap();
        assert_eq!((read.first, read.ticks.len()), (15, 3));
        assert_eq!(read.ticks[2], tick(7));
    }
}
