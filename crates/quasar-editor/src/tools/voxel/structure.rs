//! Open structure files.
use super::ops::Op;
use crate::docs::Document;
use crate::tools::color_of;
use quasar_math::IVec3;
use quasar_voxel::Orientation;
use quasar_voxel_world::sculpt::sculpt;
use quasar_voxel_world::structure::{Cell, Structure};
use serde_json::{Value, json};
use std::any::Any;
use std::collections::BTreeMap;

/// An open structure file.
#[derive(Clone, Debug)]
pub struct StructureDoc {
    pub structure: Structure,
    /// The surface cells (at least one open face) and their colours, kept
    /// up to date by each edit: a region of a game's world has tens of
    /// thousands, too many to find again after every click.
    surface: BTreeMap<Cell, [u8; 4]>,
}

impl PartialEq for StructureDoc {
    fn eq(&self, other: &Self) -> bool {
        self.structure == other.structure
    }
}

const SIDES: [[i32; 3]; 6] = [
    [1, 0, 0],
    [-1, 0, 0],
    [0, 1, 0],
    [0, -1, 0],
    [0, 0, 1],
    [0, 0, -1],
];

/// What was in a cell: its block and how that was turned.
type Before = Option<(String, Orientation)>;

impl StructureDoc {
    pub fn new(structure: Structure) -> Self {
        let mut doc = Self {
            structure,
            surface: BTreeMap::new(),
        };
        let cells: Vec<Cell> = doc.structure.cells().map(|(c, _)| c).collect();
        for c in cells {
            doc.refresh(c);
        }
        doc
    }

    /// Re-checks whether `c` is a surface cell.
    fn refresh(&mut self, c: Cell) {
        let s = &self.structure;
        let shown = s.get(c).filter(|_| {
            SIDES
                .iter()
                .any(|d| s.get([c[0] + d[0], c[1] + d[1], c[2] + d[2]]).is_none())
        });
        match shown {
            Some(block) => {
                self.surface.insert(c, color_of(block));
            }
            None => {
                self.surface.remove(&c);
            }
        }
    }

    /// Cells with at least one open face, in position order, with the
    /// colour the tool draws them in.
    pub fn surface(&self) -> impl Iterator<Item = (Cell, [u8; 4])> + '_ {
        self.surface.iter().map(|(c, color)| (*c, *color))
    }

    /// Changes one cell and notes in `undo` how it was.
    fn change(
        &mut self,
        cell: Cell,
        block: Option<&str>,
        turn: Orientation,
        undo: &mut Vec<(Cell, Before)>,
    ) -> Result<(), String> {
        let old_turn = self.structure.orientation(cell);
        let old = self.structure.set(cell, block)?;
        self.structure.turn(cell, turn);
        undo.push((cell, old.map(|b| (b, old_turn))));
        Ok(())
    }

    fn run(&mut self, op: Op, undo: &mut Vec<(Cell, Before)>) -> Result<(), String> {
        match op {
            Op::Cells(cells) => {
                for (cell, block, turn) in cells {
                    self.change(cell, block.as_deref(), turn, undo)?;
                }
            }
            Op::Fill { from, to, block } => {
                let turns: Vec<_> = self
                    .structure
                    .cells()
                    .map(|(c, _)| (c, self.structure.orientation(c)))
                    .filter(|t| t.1 != Orientation::default())
                    .collect();
                let turns: BTreeMap<_, _> = turns.into_iter().collect();
                let filled = self.structure.fill(from, to, block.as_deref())?;
                undo.extend(filled.into_iter().map(|(c, old)| {
                    let turn = turns.get(&c).copied().unwrap_or_default();
                    (c, old.map(|b| (b, turn)))
                }));
            }
            Op::Sculpt {
                brush,
                centers,
                block,
            } => {
                let s = &self.structure;
                let changed = sculpt(&brush, &centers, block.as_deref(), |c: IVec3| {
                    s.get(c.to_array())
                });
                let changed: Vec<_> = changed
                    .into_iter()
                    .map(|(c, b)| (c.to_array(), b.map(str::to_owned)))
                    .collect();
                for (cell, block) in changed {
                    self.change(cell, block.as_deref(), Orientation::default(), undo)?;
                }
            }
            Op::Stamp { structure, at } => {
                for (cell, block) in structure.cells() {
                    let to = std::array::from_fn(|i| cell[i] + at[i]);
                    self.change(to, Some(block), structure.orientation(cell), undo)?;
                }
            }
            Op::Restore { .. } | Op::Changes(_) => {
                return Err("only a block world has a ground of its own".into());
            }
        }
        Ok(())
    }
}

impl Document for StructureDoc {
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        // Edits apply in place (a copy of a large structure per click would
        // cost milliseconds); a refused cell rolls back the ones before it.
        let mut undo = Vec::new();
        let result = self.run(Op::parse(op)?, &mut undo);
        if let Err(e) = result {
            for (cell, old) in undo.into_iter().rev() {
                let block = old.as_ref().map(|b| b.0.as_str());
                self.structure
                    .set(cell, block)
                    .expect("restoring a previous block");
                self.structure
                    .turn(cell, old.map(|b| b.1).unwrap_or_default());
            }
            return Err(e);
        }
        for (c, _) in &undo {
            self.refresh(*c);
            for d in SIDES {
                self.refresh([c[0] + d[0], c[1] + d[1], c[2] + d[2]]);
            }
        }
        let cell = |(c, old): (Cell, Before)| match old {
            None => json!([c[0], c[1], c[2], null]),
            Some((block, Orientation(0))) => json!([c[0], c[1], c[2], block]),
            Some((block, turn)) => json!([c[0], c[1], c[2], block, turn.0]),
        };
        let undo: Vec<Value> = undo.into_iter().rev().map(cell).collect();
        Ok(json!({ "cells": undo }))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(self.structure.to_json().into_bytes())
    }

    fn summary(&self) -> Value {
        json!({"name": self.structure.name, "cells": self.structure.len(),
               "bounds": self.structure.bounds(), "palette": self.structure.palette()})
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}
