//! Pieces a player puts together: floors, walls, machines, furniture.
//!
//! A [`PieceKind`] says how large a piece is, where it may stand and where
//! others join it. [`Piece`] marks one that stands in the world. The
//! `BuildPlugin` of `quasar-systems` shows where a piece would go, snaps it
//! into place and builds it.
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// A place on a piece where another one joins it. Two that join meet face to
/// face: they are at the same point and face opposite ways.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Socket {
    /// Where it is, from the piece's origin.
    pub at: [f32; 3],
    /// Which way it faces, in degrees: 0 is along Z and 90 along X. In a 2D
    /// game 0 is along X and 90 is up.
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
    /// `Collider`s. Its origin is in the middle of the bottom, or of all of
    /// it in a 2D game. Empty is for games that build it themselves, such as
    /// a block or a tile: see `Built`.
    pub scene: String,
    /// The box it needs for itself: width, height and depth.
    pub size: [f32; 3],
    /// The middle of that box. Without it, it stands on the origin, or in a
    /// 2D game has it in its middle.
    pub center: Option<[f32; 3]>,
    pub sockets: Vec<Socket>,
    /// It only goes where it joins another piece.
    pub needs_socket: bool,
    /// What it goes on, in a 3D game. On a wall it faces away from it.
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
