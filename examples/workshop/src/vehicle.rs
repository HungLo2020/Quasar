//! The vehicle: what is bolted to what, and what can be set on each piece.
use crate::parts::{Kind, Part};
use quasar_ui::inspector::{Edit, Field};
use quasar_ui::property::PropertyValue;
use quasar_ui::tree::TreeItem;
use serde::{Deserialize, Serialize};

/// Nothing gets further from the middle than this, in metres.
const REACH: f64 = 4.0;
const DUTIES: [&str; 3] = ["Always", "While driving", "On demand"];

/// A part that is fitted.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Piece {
    pub id: u32,
    /// The piece it is bolted to.
    pub parent: Option<u32>,
    pub part: u32,
    pub name: String,
    /// Along the vehicle and across it, in metres.
    pub at: [f64; 2],
    pub color: [f64; 3],
    pub on: bool,
    /// How much of its power it uses, in percent.
    pub level: f64,
    pub duty: usize,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Vehicle {
    /// Those on one piece are shown in this order.
    pub pieces: Vec<Piece>,
    pub next: u32,
}

impl Vehicle {
    /// The buggy that the workshop opens with.
    pub fn buggy(parts: &[Part]) -> Self {
        let mut buggy = Self::default();
        let mut add = |kind: Kind, name: &str, parent: Option<u32>, at: [f64; 2]| {
            let part = parts
                .iter()
                .find(|part| part.kind == kind)
                .expect("in stock");
            let id = buggy.fit(part, parent);
            let piece = buggy.piece_mut(id).expect("just fitted");
            (piece.name, piece.at) = (name.into(), at);
            id
        };
        let frame = add(Kind::Frame, "Frame", None, [0.0, 0.0]);
        let engine = add(Kind::Engine, "Engine", Some(frame), [-1.1, 0.0]);
        add(Kind::Battery, "Starter battery", Some(engine), [-0.4, 0.35]);
        for (name, at) in [
            ("Front left wheel", [1.2, -0.8]),
            ("Front right wheel", [1.2, 0.8]),
            ("Rear left wheel", [-1.2, -0.8]),
            ("Rear right wheel", [-1.2, 0.8]),
        ] {
            add(Kind::Wheel, name, Some(frame), at);
        }
        let seat = add(Kind::Seat, "Driver's seat", Some(frame), [0.2, -0.3]);
        add(Kind::Lamp, "Dashboard lamp", Some(seat), [0.7, -0.3]);
        add(Kind::Lamp, "Left headlamp", Some(frame), [1.7, -0.4]);
        add(Kind::Lamp, "Right headlamp", Some(frame), [1.7, 0.4]);
        buggy
    }

    pub fn piece(&self, id: u32) -> Option<&Piece> {
        self.pieces.iter().find(|piece| piece.id == id)
    }

    pub fn piece_mut(&mut self, id: u32) -> Option<&mut Piece> {
        self.pieces.iter_mut().find(|piece| piece.id == id)
    }

    /// Bolts a part to a piece and returns its id.
    pub fn fit(&mut self, part: &Part, parent: Option<u32>) -> u32 {
        let id = self.next;
        self.next += 1;
        let at = parent
            .and_then(|parent| self.piece(parent))
            .map_or([0.0; 2], |p| p.at);
        self.pieces.push(Piece {
            id,
            parent,
            part: part.id,
            name: part.name.clone(),
            at,
            color: match part.kind {
                Kind::Frame => [0.08, 0.1, 0.13],
                Kind::Wheel => [0.02, 0.02, 0.02],
                Kind::Lamp => [0.9, 0.7, 0.2],
                Kind::Engine => [0.35, 0.05, 0.03],
                _ => [0.1, 0.25, 0.4],
            },
            on: true,
            level: 100.0,
            duty: 0,
        });
        id
    }

    /// Bolts pieces to another one, in front of `before` or after the rest.
    pub fn move_to(&mut self, ids: &[u32], parent: Option<u32>, before: Option<u32>) {
        let (mut moved, mut rest): (Vec<Piece>, Vec<Piece>) =
            (self.pieces.drain(..)).partition(|piece| ids.contains(&piece.id));
        moved.iter_mut().for_each(|piece| piece.parent = parent);
        let place = rest.iter().position(|piece| Some(piece.id) == before);
        let place = place.unwrap_or(rest.len());
        rest.splice(place..place, moved);
        self.pieces = rest;
    }

    pub fn items(&self) -> impl Iterator<Item = TreeItem<u32>> {
        (self.pieces.iter()).map(|piece| TreeItem::new(piece.id, piece.parent, piece.name.clone()))
    }

    /// What the inspector shows of a piece.
    pub fn fields(piece: &Piece, part: &Part) -> Vec<Field> {
        let mut fields = vec![
            Field::new("name", "Name", PropertyValue::Text(piece.name.clone()))
                .default(PropertyValue::Text(part.name.clone())),
            Field::new("part", "Part", PropertyValue::ReadOnly(part.name.clone())).section("Part"),
            Field::new(
                "mass",
                "Mass",
                PropertyValue::ReadOnly(format!("{} kg", part.mass)),
            )
            .section("Part"),
            Field::new("at", "Place", PropertyValue::numbers(piece.at))
                .section("Place and look")
                .range(-REACH, REACH)
                .about("Along the vehicle and across it, in metres"),
            Field::new("color", "Paint", PropertyValue::color(piece.color))
                .section("Place and look")
                .keywords("colour"),
        ];
        // A frame has nothing to switch.
        if part.power != 0.0 {
            let level = PropertyValue::whole(piece.level as i64);
            fields.extend([
                Field::new("on", "Switched on", PropertyValue::Bool(piece.on)).section("Power"),
                Field::new("level", "Level (%)", level)
                    .section("Power")
                    .range(0.0, 100.0)
                    .step(5.0)
                    .default(PropertyValue::whole(100))
                    .keywords("strength percent"),
                Field::new("duty", "Runs", PropertyValue::choice(DUTIES, piece.duty))
                    .section("Power")
                    .default(PropertyValue::choice(DUTIES, 0)),
            ]);
        }
        fields
    }

    /// Whether a piece can have a value, for the inspector.
    pub fn check(field: &str, value: &PropertyValue) -> Result<(), String> {
        match (field, value) {
            ("name", PropertyValue::Text(name)) if name.trim().is_empty() => {
                Err("Every piece needs a name".into())
            }
            _ => Ok(()),
        }
    }

    /// Puts what an edit says into the pieces.
    pub fn apply(&mut self, edit: &Edit<u32>) {
        for change in &edit.changes {
            let Some(piece) = self.piece_mut(change.object) else {
                continue;
            };
            match (edit.field.as_str(), &change.after) {
                ("name", PropertyValue::Text(name)) => piece.name.clone_from(name),
                ("at", PropertyValue::Numbers { values, .. }) => piece.at = [values[0], values[1]],
                ("color", PropertyValue::Numbers { values, .. }) => {
                    piece.color = [values[0], values[1], values[2]];
                }
                ("on", PropertyValue::Bool(on)) => piece.on = *on,
                ("level", PropertyValue::Number { value, .. }) => piece.level = *value,
                ("duty", PropertyValue::Choice { selected, .. }) => piece.duty = *selected,
                _ => {}
            }
        }
    }

    /// Kilograms, and kilowatts that are given and taken.
    pub fn totals(&self, parts: &[Part]) -> (f64, f64, f64) {
        let (mut mass, mut gives, mut takes) = (0.0, 0.0, 0.0);
        for piece in &self.pieces {
            let part = &parts[piece.part as usize];
            mass += part.mass;
            if piece.on {
                let power = part.power * piece.level / 100.0;
                gives += power.max(0.0);
                takes -= power.min(0.0);
            }
        }
        (mass, gives, takes)
    }
}
