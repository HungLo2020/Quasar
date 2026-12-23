//! The map: brushes, cells, portals and static props, and its JSON format.

use super::geom::{Aabb, Plane, inside, solid_bounds};
use super::tree::CollisionTree;
use quasar_math::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::fmt;

/// Content flags. Traces take a mask and hit brushes whose contents
/// intersect it.
pub mod contents {
    pub const SOLID: u32 = 1;
    pub const WINDOW: u32 = 1 << 1;
    pub const WATER: u32 = 1 << 5;
    pub const PLAYER_CLIP: u32 = 1 << 16;
    pub const MONSTER_CLIP: u32 = 1 << 17;
    /// Solid props.
    pub const PROP: u32 = 1 << 20;
    /// What blocks player movement.
    pub const MASK_PLAYER: u32 = SOLID | WINDOW | PLAYER_CLIP | PROP;
    /// What blocks bullets.
    pub const MASK_SHOT: u32 = SOLID | WINDOW | PROP;
}

/// A brush's shape.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    /// An axis-aligned box.
    Box { min: Vec3, max: Vec3 },
    /// A convex solid: the space behind every plane.
    Planes(Vec<Plane>),
}

/// A convex brush.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Brush {
    pub shape: Shape,
    #[serde(default = "solid")]
    pub contents: u32,
}

fn solid() -> u32 {
    contents::SOLID
}

impl Brush {
    pub fn cuboid(min: Vec3, max: Vec3, contents: u32) -> Self {
        Self {
            shape: Shape::Box { min, max },
            contents,
        }
    }

    pub fn planes(&self) -> Vec<Plane> {
        match &self.shape {
            Shape::Box { min, max } => Aabb::new(*min, *max).planes(),
            Shape::Planes(planes) => planes.clone(),
        }
    }
}

/// A convex visibility cell (a room or area).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cell {
    pub name: String,
    pub shape: Shape,
}

/// A convex polygon joining two cells. Seen from either side.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Portal {
    /// Cell names.
    pub cells: [String; 2],
    pub points: Vec<Vec3>,
}

/// A static model placed in the map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StaticProp {
    pub model: String,
    pub position: Vec3,
    #[serde(default)]
    pub rotation: Quat,
    #[serde(default = "one")]
    pub scale: f32,
    /// Model-space bounds.
    pub bounds: Aabb,
    /// Blocks movement and shots (as its world bounds).
    #[serde(default)]
    pub solid: bool,
}

fn one() -> f32 {
    1.0
}

impl StaticProp {
    /// World-space bounds of the placed model.
    pub fn world_bounds(&self) -> Aabb {
        let mut b = Aabb::EMPTY;
        let (min, max) = (self.bounds.min, self.bounds.max);
        for i in 0..8 {
            let corner = Vec3::new(
                if i & 1 == 0 { min.x } else { max.x },
                if i & 2 == 0 { min.y } else { max.y },
                if i & 4 == 0 { min.z } else { max.z },
            );
            b.include(self.position + self.rotation * (corner * self.scale));
        }
        b
    }
}

/// A map file (version 1).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MapFile {
    pub format: u32,
    pub name: String,
    #[serde(default)]
    pub brushes: Vec<Brush>,
    #[serde(default)]
    pub cells: Vec<Cell>,
    #[serde(default)]
    pub portals: Vec<Portal>,
    #[serde(default)]
    pub props: Vec<StaticProp>,
}

/// What is wrong with a map.
#[derive(Debug, Clone, PartialEq)]
pub enum MapError {
    Json(String),
    Format(u32),
    BadPlane { what: String },
    EmptySolid { what: String },
    UnknownCell { portal: usize, cell: String },
    DuplicateCell(String),
    BadPortal { portal: usize, reason: &'static str },
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MapError::Json(e) => write!(f, "map json: {e}"),
            MapError::Format(v) => write!(f, "unsupported map format {v}"),
            MapError::BadPlane { what } => write!(f, "{what}: plane normal is not unit length"),
            MapError::EmptySolid { what } => write!(f, "{what}: empty or unbounded solid"),
            MapError::UnknownCell { portal, cell } => {
                write!(f, "portal {portal}: unknown cell {cell:?}")
            }
            MapError::DuplicateCell(name) => write!(f, "duplicate cell {name:?}"),
            MapError::BadPortal { portal, reason } => write!(f, "portal {portal}: {reason}"),
        }
    }
}

impl std::error::Error for MapError {}

pub(crate) struct Solid {
    pub planes: Vec<Plane>,
    pub bounds: Aabb,
    pub contents: u32,
}

pub(crate) struct BuiltPortal {
    pub cells: [usize; 2],
    pub points: Vec<Vec3>,
    pub plane: Plane,
}

/// A loaded, validated map ready for traces and visibility.
pub struct BrushMap {
    pub(crate) file: MapFile,
    /// Brushes, then solid props as boxes.
    pub(crate) solids: Vec<Solid>,
    pub(crate) tree: CollisionTree,
    pub(crate) cells: Vec<Solid>,
    pub(crate) portals: Vec<BuiltPortal>,
    /// Portal indices per cell, ascending.
    pub(crate) cell_portals: Vec<Vec<usize>>,
    /// Prop indices per cell, ascending.
    pub(crate) cell_props: Vec<Vec<usize>>,
    /// Trace epsilon (Quake's `SURFACE_CLIP_EPSILON`).
    pub epsilon: f32,
}

fn check_planes(planes: &[Plane], what: impl Fn() -> String) -> Result<(), MapError> {
    if planes
        .iter()
        .any(|p| (p.normal.length() - 1.0).abs() > 1e-3 || !p.dist.is_finite())
    {
        return Err(MapError::BadPlane { what: what() });
    }
    Ok(())
}

impl BrushMap {
    pub fn from_json(text: &str) -> Result<Self, MapError> {
        let file: MapFile =
            serde_json::from_str(text).map_err(|e| MapError::Json(e.to_string()))?;
        Self::build(file)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.file).expect("map serializes")
    }

    /// Validates a map and builds its collision tree and cell tables.
    pub fn build(file: MapFile) -> Result<Self, MapError> {
        if file.format != 1 {
            return Err(MapError::Format(file.format));
        }
        let mut solids = Vec::new();
        for (i, brush) in file.brushes.iter().enumerate() {
            let planes = brush.planes();
            check_planes(&planes, || format!("brush {i}"))?;
            let bounds = solid_bounds(&planes).ok_or(MapError::EmptySolid {
                what: format!("brush {i}"),
            })?;
            solids.push(Solid {
                planes,
                bounds,
                contents: brush.contents,
            });
        }
        for prop in file.props.iter().filter(|p| p.solid) {
            let bounds = prop.world_bounds();
            solids.push(Solid {
                planes: bounds.planes(),
                bounds,
                contents: contents::PROP,
            });
        }
        let mut cells = Vec::new();
        for (i, cell) in file.cells.iter().enumerate() {
            if file.cells[..i].iter().any(|c| c.name == cell.name) {
                return Err(MapError::DuplicateCell(cell.name.clone()));
            }
            let planes = match &cell.shape {
                Shape::Box { min, max } => Aabb::new(*min, *max).planes(),
                Shape::Planes(p) => p.clone(),
            };
            check_planes(&planes, || format!("cell {}", cell.name))?;
            let bounds = solid_bounds(&planes).ok_or(MapError::EmptySolid {
                what: format!("cell {}", cell.name),
            })?;
            cells.push(Solid {
                planes,
                bounds,
                contents: 0,
            });
        }
        let mut portals = Vec::new();
        let mut cell_portals = vec![Vec::new(); cells.len()];
        for (i, portal) in file.portals.iter().enumerate() {
            let mut ids = [0; 2];
            for (k, name) in portal.cells.iter().enumerate() {
                ids[k] = file.cells.iter().position(|c| &c.name == name).ok_or(
                    MapError::UnknownCell {
                        portal: i,
                        cell: name.clone(),
                    },
                )?;
            }
            if ids[0] == ids[1] {
                return Err(MapError::BadPortal {
                    portal: i,
                    reason: "joins a cell to itself",
                });
            }
            let p = &portal.points;
            if p.len() < 3 {
                return Err(MapError::BadPortal {
                    portal: i,
                    reason: "fewer than 3 points",
                });
            }
            let normal = (1..p.len() - 1)
                .map(|k| (p[k] - p[0]).cross(p[k + 1] - p[0]))
                .fold(Vec3::ZERO, |a, b| a + b);
            if normal.length() < 1e-6 {
                return Err(MapError::BadPortal {
                    portal: i,
                    reason: "degenerate polygon",
                });
            }
            let plane = Plane::through(p[0], normal);
            if p.iter().any(|q| plane.distance(*q).abs() > 1e-3) {
                return Err(MapError::BadPortal {
                    portal: i,
                    reason: "points are not coplanar",
                });
            }
            for id in ids {
                cell_portals[id].push(i);
            }
            portals.push(BuiltPortal {
                cells: ids,
                points: p.clone(),
                plane,
            });
        }
        let mut cell_props = vec![Vec::new(); cells.len()];
        for (i, prop) in file.props.iter().enumerate() {
            let b = prop.world_bounds();
            for (c, cell) in cells.iter().enumerate() {
                if cell.bounds.overlaps(&b) {
                    cell_props[c].push(i);
                }
            }
        }
        let tree = CollisionTree::build(&solids);
        Ok(Self {
            file,
            solids,
            tree,
            cells,
            portals,
            cell_portals,
            cell_props,
            epsilon: 0.125,
        })
    }

    pub fn file(&self) -> &MapFile {
        &self.file
    }

    pub fn name(&self) -> &str {
        &self.file.name
    }

    pub fn props(&self) -> &[StaticProp] {
        &self.file.props
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    pub fn cell_name(&self, cell: usize) -> &str {
        &self.file.cells[cell].name
    }

    pub fn cell_id(&self, name: &str) -> Option<usize> {
        self.file.cells.iter().position(|c| c.name == name)
    }

    /// The lowest-numbered cell containing `point`.
    pub fn cell_at(&self, point: Vec3) -> Option<usize> {
        self.cells
            .iter()
            .position(|c| c.bounds.contains(point) && inside(&c.planes, point, 1e-4))
    }

    /// Props overlapping a cell, ascending.
    pub fn props_in_cell(&self, cell: usize) -> &[usize] {
        &self.cell_props[cell]
    }

    /// Bounds of all brushes and props.
    pub fn bounds(&self) -> Aabb {
        self.solids
            .iter()
            .fold(Aabb::EMPTY, |a, s| a.union(&s.bounds))
    }

    /// Contents at a point: the union of every brush containing it.
    pub fn point_contents(&self, point: Vec3) -> u32 {
        let query = Aabb::new(point, point);
        let mut out = 0;
        self.tree.query(&query, &mut |i| {
            let s = &self.solids[i];
            if inside(&s.planes, point, 0.0) {
                out |= s.contents;
            }
        });
        out
    }

    /// Props grouped by streaming region: each prop goes in the region of
    /// its bounds' center, `region_size` units per region (a volume grid of
    /// `quasar_world` cells), props ascending within a region.
    pub fn prop_regions(
        &self,
        region_size: f32,
    ) -> std::collections::BTreeMap<quasar_world::Cell, Vec<usize>> {
        let mut regions: std::collections::BTreeMap<quasar_world::Cell, Vec<usize>> =
            std::collections::BTreeMap::new();
        for (i, prop) in self.file.props.iter().enumerate() {
            let c = prop.world_bounds().center();
            let cell = quasar_world::Cell::containing(
                [c.x as f64, c.y as f64, c.z as f64],
                region_size as f64,
                quasar_world::Neighborhood::Volume,
            );
            regions.entry(cell).or_default().push(i);
        }
        regions
    }
}
