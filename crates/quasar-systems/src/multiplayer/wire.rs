//! What host and players say to each other, and how that is written
//! ([`NetFormat`]).
use crate::saves::record::{Above, Record};
use crate::scenes::Opened;
use quasar_components::multiplayer::PlayerId;
use quasar_ecs::prelude::NetworkId;
use quasar_replicate::FRAGMENT;
pub use quasar_replicate::{Moved, MovedFrom, Moves, Place};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Goes up when old and new versions of the engine can't play together.
pub const VERSION: u32 = 4;

/// What the first byte of a message says it is.
pub(super) const SAID: u8 = 0;
pub(super) const MOVES: u8 = 1;
pub(super) const INPUTS: u8 = 2;

/// What a [`FromHost::Ground`] begins with, as no JSON does.
const GROUND: u8 = 0;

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
        if let FromHost::Ground { round, id, changes } = message {
            let head = postcard::to_extend(&(round, id), vec![GROUND]);
            return [&head.expect("plain data"), &changes[..]].concat();
        }
        serde_json::to_vec(message).expect("plain data")
    }
    fn read_from_host(&self, bytes: &[u8]) -> Option<FromHost> {
        if let Some(ground) = bytes.strip_prefix(&[GROUND]) {
            let ((round, id), changes) = postcard::take_from_bytes(ground).ok()?;
            let changes = changes.to_vec();
            return Some(FromHost::Ground { round, id, changes });
        }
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
        moves.write(PACKET)
    }
    /// What is in one of these packets.
    fn read_moves(&self, bytes: &[u8]) -> Option<Moves> {
        Moves::read(bytes)
    }
    /// Up to [`PACKET`] bytes. The oldest ticks are left out if there is no
    /// room for all. If even one tick is larger, it is not sent.
    fn write_inputs(&self, inputs: &Inputs) -> Vec<u8> {
        inputs.write(PACKET)
    }
    fn read_inputs(&self, bytes: &[u8]) -> Option<Inputs> {
        Inputs::read(bytes)
    }
}

/// Quasar's own format: JSON for what happens now and then, few bytes for
/// what is long or sent all the time.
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
            let all = from.flat_map(|f| f.moved.iter().map(|m| (m.id, f.level, m.jumps, m.on)));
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
        assert!(bytes.len() <= PACKET, "{} bytes in a packet", bytes.len());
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
    /// What was changed in the blocks, tiles or landscape of an entity:
    /// [`VoxelChanges::to_bytes`] for blocks, else JSON. It can be long.
    ///
    /// [`VoxelChanges::to_bytes`]: crate::voxel::VoxelChanges::to_bytes
    Ground {
        round: u32,
        id: NetworkId,
        changes: Vec<u8>,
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
}

/// A message with its first byte.
pub(super) fn packet(kind: u8, message: &[u8]) -> Vec<u8> {
    [&[kind], message].concat()
}

/// A level's name as a number. The main level is 0.
pub fn level_number(name: &str) -> u32 {
    let fnv = |n: u32, b: u8| (n ^ u32::from(b)).wrapping_mul(0x0100_0193);
    if name.is_empty() {
        0
    } else {
        name.bytes().fold(0x811c_9dc5, fnv).max(1)
    }
}

/// What a player did, for some ticks in a row.
pub type Inputs = quasar_replicate::Inputs<Input>;

/// One tick's input components: whose, which kind (in the order the game
/// added them), and what is in them.
pub type Input = Vec<(NetworkId, u8, Vec<u8>)>;
