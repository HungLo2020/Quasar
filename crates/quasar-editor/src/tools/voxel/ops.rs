//! What can be done to blocks, as JSON: the operations of the voxel
//! documents (`doc.edit`) and of their undo steps.
use quasar_math::{IVec3, Vec3};
use quasar_voxel::Orientation;
use quasar_voxel_world::live::VoxelChanges;
use quasar_voxel_world::sculpt::{Brush, Mode};
use quasar_voxel_world::structure::{Cell, MAX_FILL, Structure, cells_in};
use serde_json::{Value, json};

/// Most stamps in one stroke of a brush.
const MAX_CENTERS: usize = 4096;

/// One operation on a structure or a block world.
pub enum Op {
    /// `{"cells": [[x, y, z, block or null, turn?], ...]}`
    Cells(Vec<(Cell, Option<String>, Orientation)>),
    /// `{"fill": {"from": cell, "to": cell, "block": block or null}}`
    Fill {
        from: Cell,
        to: Cell,
        block: Option<String>,
    },
    /// `{"sculpt": {"mode", "radius", "cube", "centers", "block"}}`
    Sculpt {
        brush: Brush,
        centers: Vec<Vec3>,
        block: Option<String>,
    },
    /// `{"stamp": {"structure": {...}, "at": cell}}`
    Stamp { structure: Structure, at: Cell },
    /// `{"restore": {"from": cell, "to": cell}}`
    Restore { from: Cell, to: Cell },
    /// `{"changes": {...}}`, as in a world's file.
    Changes(VoxelChanges),
}

fn block(v: Option<&Value>) -> Result<Option<String>, String> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.clone())),
        _ => Err("a block is a name or null (air)".into()),
    }
}

fn cell(v: &Value, key: &str) -> Result<Cell, String> {
    crate::tools::cell_arg(v, key)
}

/// A box of cells that is not too large for one step.
fn area(v: &Value) -> Result<(Cell, Cell), String> {
    let (from, to) = (cell(v, "from")?, cell(v, "to")?);
    fits(from, to)?;
    Ok((from, to))
}

/// Fails for a box with more cells than one step may have.
pub(super) fn fits(from: Cell, to: Cell) -> Result<(), String> {
    match cells_in(from, to) {
        count if count > MAX_FILL => Err(format!("a box of {count} cells is over {MAX_FILL}")),
        _ => Ok(()),
    }
}

impl Op {
    pub fn parse(op: &Value) -> Result<Self, String> {
        let known = [
            ("cells", Self::cells as fn(&Value) -> _),
            ("fill", Self::fill),
            ("sculpt", Self::sculpt),
            ("stamp", Self::stamp),
            ("restore", Self::restore),
            ("changes", Self::changes),
        ];
        for (name, parse) in known {
            if let Some(value) = op.get(name) {
                return parse(value);
            }
        }
        let names = known.map(|(name, _)| name).join(", ");
        Err(format!("an operation on blocks has one of: {names}"))
    }

    fn cells(v: &Value) -> Result<Self, String> {
        let one = |c: &Value| {
            let a = c
                .as_array()
                .filter(|a| matches!(a.len(), 4 | 5))
                .ok_or("cells are [x, y, z, block]")?;
            let mut at = [0; 3];
            for (i, v) in a[..3].iter().enumerate() {
                at[i] = v
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .ok_or("cell coordinates are integers")?;
            }
            Ok((at, block(a.get(3))?, turn(a.get(4))?))
        };
        let cells = v.as_array().ok_or("'cells' is a list")?;
        let cells: Result<_, String> = cells.iter().map(one).collect();
        Ok(Self::Cells(cells?))
    }

    fn fill(v: &Value) -> Result<Self, String> {
        let (from, to) = area(v)?;
        let block = block(v.get("block"))?;
        Ok(Self::Fill { from, to, block })
    }

    fn sculpt(v: &Value) -> Result<Self, String> {
        let brush: Brush = serde_json::from_value(v.clone()).map_err(|e| e.to_string())?;
        let centers = v.get("centers").cloned().unwrap_or_default();
        let centers: Vec<[f32; 3]> =
            serde_json::from_value(centers).map_err(|_| "'centers' is a list of [x, y, z]")?;
        if centers.is_empty() || centers.len() > MAX_CENTERS {
            return Err(format!("a stroke has 1 to {MAX_CENTERS} centres"));
        }
        let block = block(v.get("block"))?;
        if block.is_none() && matches!(brush.mode, Mode::Add | Mode::Paint) {
            return Err("this brush needs a block".into());
        }
        Ok(Self::Sculpt {
            brush,
            centers: centers.into_iter().map(Vec3::from).collect(),
            block,
        })
    }

    fn stamp(v: &Value) -> Result<Self, String> {
        let structure = v.get("structure").ok_or("a stamp has a 'structure'")?;
        Ok(Self::Stamp {
            structure: Structure::from_json(&structure.to_string())?,
            at: cell(v, "at")?,
        })
    }

    fn restore(v: &Value) -> Result<Self, String> {
        let (from, to) = area(v)?;
        Ok(Self::Restore { from, to })
    }

    fn changes(v: &Value) -> Result<Self, String> {
        VoxelChanges::from_json(&v.to_string()).map(Self::Changes)
    }
}

/// The turn of a block: one of the 24 ways it can lie.
pub fn turn(v: Option<&Value>) -> Result<Orientation, String> {
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return Ok(Orientation::default());
    };
    v.as_u64()
        .and_then(|v| u8::try_from(v).ok())
        .map(Orientation)
        .filter(|o| o.is_valid())
        .ok_or_else(|| "a block is turned by a number from 0 to 23".into())
}

/// The operation that stamps a structure with its origin at `at`.
pub fn stamp(structure: &Structure, at: IVec3) -> Result<Value, String> {
    let structure: Value = serde_json::from_str(&structure.to_json()).map_err(|e| e.to_string())?;
    Ok(json!({"stamp": {"structure": structure, "at": at.to_array()}}))
}
