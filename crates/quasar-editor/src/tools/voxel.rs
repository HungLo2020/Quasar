//! Block editing (feature `voxel`): the block worlds of a scene, and
//! structure files (`.structure.json`) of blocks to put into them.
//!
//! Both are edited with the same tools and the same actions. They work on
//! the file at `path`, else on the world of the scene node `node`, else on
//! the active document, else on the world that is selected or the only one
//! in the scene:
//!
//! | Action | Does |
//! |---|---|
//! | `voxel.open {node?}` | makes a scene's block world the active document |
//! | `voxel.create {path, name?}` | makes a structure file and opens it |
//! | `voxel.place {cells, block?, turn?}` | puts a block into cells |
//! | `voxel.remove {cells}` | empties cells |
//! | `voxel.fill {from, to, block?, air?}` | fills a box |
//! | `voxel.sculpt {centers, radius?, mode?, shape?, block?}` | a stroke of a brush: add, remove, paint or smooth |
//! | `voxel.restore {from, to}` | puts back the ground of a world |
//! | `voxel.copy {from, to, path?}` | copies a box, also into a structure file |
//! | `voxel.stamp {at, path?, turn?}` | puts a copy or a structure file there |
//! | `voxel.inspect {cell, or origin and direction}` | tells what is there, also while the game runs |
//!
//! Every change is one undo step. The block defaults to the setting of the
//! `voxel.place` tool
//! (`tool.set {"tool": "voxel.place", "settings": {"block": "stone"}}`).
//!
//! What gets built in a world is in the file that its `VoxelWorld::changes`
//! names, as text; the game reads it without the editor. [`world`] is how
//! the editor keeps the blocks; [`ops`] are the operations of `doc.edit`.
//!
//! **Viewport tools.** With `voxel.place`, a click puts a block against the
//! face under the pointer, Shift+click removes the block there, a drag fills
//! the box between its ends and Ctrl+drag empties that. `voxel.sculpt`
//! follows the pointer with a brush; Shift removes and Ctrl smooths.
//! `voxel.copy` copies the box of a drag, and `voxel.stamp` puts the copy
//! where one clicks.
pub mod ops;
mod structure;
pub mod world;

pub use quasar_voxel_world::sculpt::{Brush, MAX_RADIUS, Mode};
pub use structure::StructureDoc;
pub use world::WorldDoc;

use super::{cell_arg, doc_path, setting, vec3_arg};
use crate::docs::{Document, DocumentKind, clean_path};
use crate::plugin::{EditorPlugin, Panel, PanelItem, ToolInput, ViewportTool};
use crate::state::{PlayMode, ViewMode};
use crate::view::{HOT, ViewCamera, ViewPaint};
use crate::xform::Xform;
use crate::{ActionInfo, ActionRequest, Editor};
use quasar_math::{IVec3, Vec3};
use quasar_voxel_world::live::VoxelChanges;
use quasar_voxel_world::structure::{Cell, Structure};
use serde_json::{Value, json};
use world::{SharedWorld, Worlds};

pub const KIND: &str = "voxel-structure";
pub const SUFFIX: &str = ".structure.json";
pub const TOOL: &str = "voxel.place";
pub const SCULPT: &str = "voxel.sculpt";
pub const COPY: &str = "voxel.copy";
pub const STAMP: &str = "voxel.stamp";
/// How many of a world's blocks the panel offers.
const OFFERED: usize = 90;

/// See the module docs. `blocks` are the block names the panel offers for
/// structures (the open structure's own are always offered too). A block
/// world offers all it has.
#[derive(Clone, Debug, Default)]
pub struct VoxelPlugin {
    pub blocks: Vec<String>,
}

impl VoxelPlugin {
    pub fn with_blocks<S: Into<String>>(blocks: impl IntoIterator<Item = S>) -> Self {
        Self {
            blocks: blocks.into_iter().map(Into::into).collect(),
        }
    }
}

/// What `voxel.copy` copied last.
struct Copied {
    structure: Structure,
    /// How many blocks it is wide, high and long.
    size: IVec3,
}

impl Copied {
    fn new(structure: Structure) -> Self {
        let size = structure.bounds().map_or(IVec3::ZERO, |(min, max)| {
            IVec3::from(max) - IVec3::from(min) + 1
        });
        Self { structure, size }
    }

    /// Its size after some quarter turns.
    fn turned_size(&self, turn: u32) -> IVec3 {
        if turn % 2 == 1 {
            IVec3::new(self.size.z, self.size.y, self.size.x)
        } else {
            self.size
        }
    }
}

/// What the tools work on.
enum Target {
    /// The structure file at this path.
    Structure(String),
    /// The block world of this node.
    World(String),
}

impl Target {
    /// See the module docs for the order.
    fn of(editor: &Editor, args: &Value) -> Result<Self, String> {
        let text = |key: &str| args.get(key).and_then(Value::as_str);
        if let Some(path) = text("path") {
            return Self::at(editor, &clean_path(path)?);
        }
        if let Some(node) = text("node") {
            return Ok(Self::World(node.to_owned()));
        }
        if let Some(path) = &editor.state().document
            && let Ok(target) = Self::at(editor, path)
        {
            return Ok(target);
        }
        let mut nodes = world::nodes(editor.scene());
        let selected = &editor.state().selection;
        let node = match nodes.clone().find(|n| selected.iter().any(|s| s == n)) {
            Some(node) => node,
            None => match (nodes.next(), nodes.next()) {
                (Some(only), None) => only,
                (None, _) => {
                    return Err("open a structure (doc.open), or add a VoxelWorld".into());
                }
                _ => return Err("the scene has several block worlds: name a 'node'".into()),
            },
        };
        Ok(Self::World(node.to_owned()))
    }

    /// What the document at `path` is.
    fn at(editor: &Editor, path: &str) -> Result<Self, String> {
        if path.ends_with(SUFFIX) {
            return Ok(Self::Structure(path.to_owned()));
        }
        let of = |node: &&str| {
            world::component(editor, node)
                .is_ok_and(|w| clean_path(&w.changes).is_ok_and(|p| p == path))
        };
        world::nodes(editor.scene())
            .find(of)
            .map(|node| Self::World(node.to_owned()))
            .ok_or_else(|| format!("'{path}' is no structure, and no block world has it"))
    }

    /// Makes the document ready and applies `op` as one undo step. Returns
    /// how many cells changed.
    fn edit(&self, editor: &mut Editor, op: &Value) -> Result<Value, String> {
        let path = match self {
            Self::Structure(path) => path.clone(),
            Self::World(node) => world::open(editor, node)?,
        };
        let steps = editor.documents().undo.len();
        editor.edit_document(Some(&path), op)?;
        let docs = editor.documents();
        let undo = match docs.undo.last() {
            Some(crate::docs::Step::Doc { undo, .. }) if docs.undo.len() > steps => undo,
            _ => return Ok(json!({"path": path, "changed": 0})),
        };
        let changed = match undo["cells"].as_array() {
            Some(cells) => cells.len() as u64,
            None => world::count(undo),
        };
        Ok(json!({"path": path, "changed": changed}))
    }

    /// The box from `from` to `to` as a structure.
    fn copy(&self, editor: &mut Editor, from: Cell, to: Cell) -> Result<Structure, String> {
        let (a, b) = (IVec3::from(from), IVec3::from(to));
        match self {
            Self::World(node) => {
                let shared = world::live(editor, node)?;
                let mut world = shared.lock().unwrap_or_else(|e| e.into_inner());
                let voxels = world.voxels()?;
                voxels.load_box(a, b);
                let copy = voxels.copy("copy", a, b);
                voxels.forget_strays();
                copy
            }
            Self::Structure(path) => {
                editor.perform(ActionRequest::new("doc.open", json!({"path": path})))?;
                let doc = editor.documents().get_as::<StructureDoc>(path);
                let from = &doc.ok_or("that is no structure")?.structure;
                let (min, max) = (a.min(b), a.max(b));
                let mut copy = Structure::new("copy");
                for (cell, block) in from.cells() {
                    let at = IVec3::from(cell);
                    if at == at.clamp(min, max) {
                        let to = (at - min).to_array();
                        copy.set(to, Some(block))?;
                        copy.turn(to, from.orientation(cell));
                    }
                }
                Ok(copy)
            }
        }
    }
}

/// What the pointer is over.
enum Blocks<'a> {
    Structure(Option<&'a Structure>),
    World(SharedWorld, Xform),
}

impl<'a> Blocks<'a> {
    fn of(editor: &'a Editor) -> Self {
        match Target::of(editor, &Value::Null) {
            Ok(Target::World(node)) => match world::live(editor, &node) {
                Ok(world) => Self::World(world, world::place(editor, &node)),
                Err(_) => Self::Structure(None),
            },
            _ => Self::Structure(
                editor
                    .active_as::<StructureDoc>()
                    .map(|(_, d)| &d.structure),
            ),
        }
    }

    /// Where a cell's corner is in the scene.
    fn place(&self) -> Xform {
        match self {
            Self::Structure(_) => Xform::IDENTITY,
            Self::World(_, at) => *at,
        }
    }

    /// What a pointer ray points at: the block there (if any) and the empty
    /// cell a new one would go into. `load` looks further than what the
    /// viewport shows.
    fn aim(
        &self,
        mode: ViewMode,
        ray: ([f32; 3], [f32; 3]),
        ground: Option<[f32; 3]>,
        load: bool,
    ) -> Option<(Option<Cell>, Cell)> {
        let hit = match self {
            Self::Structure(s) => s
                .and_then(|s| raycast(s, ray.0, ray.1, 4096.0))
                .map(|(hit, before)| (Some(hit), before)),
            Self::World(world, at) => {
                let back = world::affine(at).inverse();
                let from = back.transform_point3(Vec3::from(ray.0));
                let along = back.transform_vector3(Vec3::from(ray.1));
                let mut world = world.lock().unwrap_or_else(|e| e.into_inner());
                world
                    .pick(from, along, load)
                    .map(|h| (Some(h.voxel.to_array()), h.adjacent().to_array()))
            }
        };
        if hit.is_some() {
            return hit;
        }
        let g = self.place().inverse_point(ground?);
        let cell = match mode {
            ViewMode::ThreeD => [g[0].floor() as i32, 0, g[2].floor() as i32],
            ViewMode::TwoD => [g[0].floor() as i32, g[1].floor() as i32, 0],
        };
        Some((None, cell))
    }

    /// [`aim`](Self::aim) for the first and last point of a gesture.
    fn aim_ends(&self, input: &ToolInput, load: bool) -> Option<[(Option<Cell>, Cell); 2]> {
        let aim = |i: usize| self.aim(input.mode, *input.rays.get(i)?, *input.ground.get(i)?, load);
        let first = aim(0)?;
        let last = aim(input.rays.len() - 1).unwrap_or(first);
        Some([first, last])
    }
}

/// The first solid cell along a ray and the cell before it.
pub fn raycast(s: &Structure, origin: [f32; 3], dir: [f32; 3], max: f32) -> Option<(Cell, Cell)> {
    let mut cell = [0i32; 3];
    let mut step = [0i32; 3];
    let mut t_max = [f32::INFINITY; 3];
    let mut t_delta = [f32::INFINITY; 3];
    for i in 0..3 {
        cell[i] = origin[i].floor() as i32;
        if dir[i] > 0.0 {
            step[i] = 1;
            t_max[i] = ((cell[i] + 1) as f32 - origin[i]) / dir[i];
            t_delta[i] = 1.0 / dir[i];
        } else if dir[i] < 0.0 {
            step[i] = -1;
            t_max[i] = (cell[i] as f32 - origin[i]) / dir[i];
            t_delta[i] = -1.0 / dir[i];
        }
    }
    let mut prev = cell;
    for _ in 0..16384 {
        if s.get(cell).is_some() {
            return Some((cell, prev));
        }
        let axis = if t_max[0] <= t_max[1] && t_max[0] <= t_max[2] {
            0
        } else if t_max[1] <= t_max[2] {
            1
        } else {
            2
        };
        if t_max[axis] > max {
            return None;
        }
        prev = cell;
        cell[axis] += step[axis];
        t_max[axis] += t_delta[axis];
    }
    None
}

/// The block to use: what the action says, what the tool is set to, or the
/// first there is.
fn current_block(editor: &Editor, args: &Value, blocks: &[String]) -> Result<String, String> {
    if let Some(b) = args.get("block").and_then(Value::as_str) {
        return Ok(b.to_owned());
    }
    if let Some(b) = setting(editor, TOOL, "block").and_then(Value::as_str) {
        return Ok(b.to_owned());
    }
    if let Ok(Target::World(node)) = Target::of(editor, args)
        && let Some(first) = world_blocks(editor, &node).into_iter().next()
    {
        return Ok(first);
    }
    blocks
        .first()
        .cloned()
        .ok_or_else(|| "no block: pass 'block' or tool.set one".into())
}

/// The names of the blocks in a node's world, without air.
fn world_blocks(editor: &Editor, node: &str) -> Vec<String> {
    let Ok(shared) = world::live(editor, node) else {
        return Vec::new();
    };
    let mut world = shared.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(voxels) = world.voxels() else {
        return Vec::new();
    };
    let defs = &voxels.blocks().catalog.defs()[1..];
    defs.iter().map(|d| d.name.clone()).collect()
}

fn cells_arg(args: &Value) -> Result<Vec<Cell>, String> {
    if let Some(c) = args.get("cell") {
        return Ok(vec![
            serde_json::from_value(c.clone()).map_err(|_| "'cell' must be [x, y, z]")?,
        ]);
    }
    serde_json::from_value(args.get("cells").cloned().unwrap_or(Value::Null))
        .map_err(|_| "'cells' must be a list of [x, y, z]".into())
}

// ── The tools ──────────────────────────────────────────────────────────

fn place_gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    let [first, last] = Blocks::of(editor).aim_ends(input, true)?;
    Some(match (input.dragged, input.shift, input.control) {
        (false, true, _) => ActionRequest::new("voxel.remove", json!({"cells": [first.0?]})),
        (false, false, _) => ActionRequest::new(TOOL, json!({"cells": [first.1]})),
        (true, _, true) => {
            let (a, b) = (first.0.unwrap_or(first.1), last.0.unwrap_or(last.1));
            ActionRequest::new("voxel.fill", json!({"from": a, "to": b, "air": true}))
        }
        (true, _, false) => {
            ActionRequest::new("voxel.fill", json!({"from": first.1, "to": last.1}))
        }
    })
}

/// What the brush is set to.
fn brush_settings(editor: &Editor) -> Brush {
    let set = |key| setting(editor, SCULPT, key);
    let standard = Brush::default();
    let mode = set("mode").and_then(|m| serde_json::from_value(m.clone()).ok());
    Brush {
        radius: set("radius")
            .and_then(Value::as_f64)
            .map_or(standard.radius, |r| r as f32),
        cube: set("shape").and_then(Value::as_str) == Some("cube"),
        mode: mode.unwrap_or(standard.mode),
    }
}

fn mode_name(mode: Mode) -> Value {
    serde_json::to_value(mode).expect("a name")
}

/// The brush for a gesture, and where it goes for one pointer ray: in front
/// of the surface when adding, on it otherwise.
struct Stroke<'a> {
    blocks: Blocks<'a>,
    brush: Brush,
}

impl<'a> Stroke<'a> {
    fn of(editor: &'a Editor, input: &ToolInput) -> Self {
        let mut brush = brush_settings(editor);
        if input.shift {
            brush.mode = Mode::Remove;
        } else if input.control {
            brush.mode = Mode::Smooth;
        }
        Self {
            blocks: Blocks::of(editor),
            brush,
        }
    }

    fn center(&self, input: &ToolInput, i: usize, load: bool) -> Option<[f32; 3]> {
        let (ray, ground) = (*input.rays.get(i)?, *input.ground.get(i)?);
        let (hit, before) = self.blocks.aim(input.mode, ray, ground, load)?;
        let cell = match hit {
            Some(hit) if self.brush.mode != Mode::Add => hit,
            _ => before,
        };
        Some(cell.map(|v| v as f32 + 0.5))
    }
}

fn sculpt_gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    let stroke = Stroke::of(editor, input);
    let mut centers: Vec<_> = (0..input.rays.len())
        .filter_map(|i| stroke.center(input, i, true))
        .collect();
    centers.dedup();
    if centers.is_empty() {
        return None;
    }
    let mode = mode_name(stroke.brush.mode);
    Some(ActionRequest::new(
        SCULPT,
        json!({"centers": centers, "mode": mode}),
    ))
}

/// The box a drag of the copy tool covers.
fn copy_box(
    editor: &Editor,
    blocks: &Blocks,
    input: &ToolInput,
    load: bool,
) -> Option<(Cell, Cell)> {
    let ends = blocks.aim_ends(input, load)?;
    let [a, b] = ends.map(|(hit, before)| IVec3::from(hit.unwrap_or(before)));
    let height = setting(editor, COPY, "height").and_then(Value::as_i64);
    let up = height.unwrap_or(8).clamp(1, 256) as i32 - 1;
    let max = a.max(b) + IVec3::Y * up;
    Some((a.min(b).to_array(), max.to_array()))
}

fn copy_gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    let (from, to) = copy_box(editor, &Blocks::of(editor), input, true)?;
    Some(ActionRequest::new(COPY, json!({"from": from, "to": to})))
}

fn stamp_turn(editor: &Editor, args: &Value) -> Result<u32, String> {
    let turn = args.get("turn").or_else(|| setting(editor, STAMP, "turn"));
    let quarters = turn.map_or(Some(0), Value::as_u64).filter(|t| *t < 4);
    quarters
        .map(|t| t as u32)
        .ok_or_else(|| "'turn' is a number of quarter turns, 0 to 3".into())
}

/// The box of `size` that is stamped into, resting on the cell the pointer
/// is at.
fn stamp_box(size: IVec3, blocks: &Blocks, input: &ToolInput, load: bool) -> Option<(Cell, Cell)> {
    if size == IVec3::ZERO {
        return None;
    }
    let last = input.rays.len().checked_sub(1)?;
    let (_, at) = blocks.aim(input.mode, input.rays[last], *input.ground.get(last)?, load)?;
    let to = size - 1;
    let from = IVec3::from(at) - IVec3::new(to.x / 2, 0, to.z / 2);
    Some((from.to_array(), (from + to).to_array()))
}

fn stamp_gesture(editor: &Editor, input: &ToolInput) -> Option<ActionRequest> {
    let turn = stamp_turn(editor, &Value::Null).unwrap_or(0);
    let copied = editor.extension::<Copied>()?;
    let size = copied.turned_size(turn);
    let (from, _) = stamp_box(size, &Blocks::of(editor), input, true)?;
    // Its lowest corner goes there, wherever its origin is.
    let (min, _) = copied.structure.turned(turn).bounds()?;
    let at: Cell = std::array::from_fn(|i| from[i] - min[i]);
    Some(ActionRequest::new(STAMP, json!({"at": at, "turn": turn})))
}

/// The edges of a box of cells.
fn outline(view: &ViewCamera, at: &Xform, from: Cell, to: Cell, out: &mut Vec<ViewPaint>) {
    let (a, b) = (IVec3::from(from), IVec3::from(to));
    let (min, max) = (a.min(b).as_vec3(), (a.max(b) + 1).as_vec3());
    turned_box(view, at, min, max, out);
}

const RIM: [u8; 4] = [30, 26, 10, 160];

/// The edges of a box that is placed by `at`.
fn turned_box(view: &ViewCamera, at: &Xform, min: Vec3, max: Vec3, out: &mut Vec<ViewPaint>) {
    let corner = |i: usize| {
        let pick = |axis: usize| if i >> axis & 1 == 0 { min } else { max };
        at.apply([pick(0).x, pick(1).y, pick(2).z])
    };
    for a in 0..8usize {
        for axis in 0..3 {
            let b = a | 1 << axis;
            if a != b
                && let Some((a, b)) = view.project_segment(corner(a), corner(b))
            {
                // A dark rim, to be seen on any ground.
                for (width, color) in [(4.0, RIM), (2.0, HOT)] {
                    let line = ViewPaint::Line { a, b, width, color };
                    out.push(line);
                }
            }
        }
    }
}

/// The active structure's surface cells, drawn solid.
fn paint_structure(editor: &Editor) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    if let Some((_, doc)) = editor.active_as::<StructureDoc>() {
        out.extend(doc.surface().map(|(c, color)| {
            let min = c.map(|v| v as f32);
            let max = min.map(|v| v + 1.0);
            ViewPaint::Solid { min, max, color }
        }));
    }
    out
}

fn place_paint(editor: &Editor, view: &ViewCamera, input: Option<&ToolInput>) -> Vec<ViewPaint> {
    let mut out = paint_structure(editor);
    if let Some(input) = input {
        let blocks = Blocks::of(editor);
        if let Some([first, last]) = blocks.aim_ends(input, false) {
            let to = if input.dragged { last.1 } else { first.1 };
            outline(view, &blocks.place(), first.1, to, &mut out);
        }
    }
    out
}

// The other tools draw no blocks: the voxel tool's drawing is always there.

fn sculpt_paint(editor: &Editor, view: &ViewCamera, input: Option<&ToolInput>) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    if let Some(input) = input {
        let stroke = Stroke::of(editor, input);
        if let Some(c) = stroke.center(input, input.rays.len().saturating_sub(1), false) {
            let (c, r) = (Vec3::from(c), stroke.brush.radius);
            turned_box(view, &stroke.blocks.place(), c - r, c + r, &mut out);
        }
    }
    out
}

fn copy_paint(editor: &Editor, view: &ViewCamera, input: Option<&ToolInput>) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    if let Some(input) = input {
        let blocks = Blocks::of(editor);
        if let Some((from, to)) = copy_box(editor, &blocks, input, false) {
            outline(view, &blocks.place(), from, to, &mut out);
        }
    }
    out
}

fn stamp_paint(editor: &Editor, view: &ViewCamera, input: Option<&ToolInput>) -> Vec<ViewPaint> {
    let mut out = Vec::new();
    if let (Some(input), Some(copied)) = (input, editor.extension::<Copied>()) {
        let blocks = Blocks::of(editor);
        let size = copied.turned_size(stamp_turn(editor, &Value::Null).unwrap_or(0));
        if let Some((from, to)) = stamp_box(size, &blocks, input, false) {
            outline(view, &blocks.place(), from, to, &mut out);
        }
    }
    out
}

// ── The panel ──────────────────────────────────────────────────────────

/// A button that changes a setting of a tool.
fn set_button(tool: &str, label: impl Into<String>, on: bool, settings: Value) -> PanelItem {
    let request = json!({"tool": tool, "settings": settings});
    PanelItem::toggle(label, on, ActionRequest::new("tool.set", request))
}

fn tool_button(editor: &Editor, tool: &str, label: &str) -> PanelItem {
    PanelItem::toggle(
        label,
        editor.state().tool.as_deref() == Some(tool),
        ActionRequest::new("tool.select", json!({ "tool": tool })),
    )
}

/// What is being edited, with the blocks to choose from.
fn about(editor: &Editor, offered: &[String], items: &mut Vec<PanelItem>) -> Vec<String> {
    match Target::of(editor, &Value::Null) {
        Ok(Target::World(node)) => {
            items.push(PanelItem::heading(format!("Blocks of {node}")));
            let shared = world::live(editor, &node);
            let problem = match &shared {
                Err(e) => Some(e.clone()),
                Ok(shared) => {
                    let mut world = shared.lock().unwrap_or_else(|e| e.into_inner());
                    match world.voxels() {
                        Err(e) => Some(e),
                        Ok(voxels) => {
                            let (h, stats) = (voxels.height(), voxels.stats());
                            items.push(PanelItem::text(format!(
                                "height {} to {}, {} chunks here",
                                h.start,
                                h.end - 1,
                                stats.chunks
                            )));
                            None
                        }
                    }
                }
            };
            if let Some(problem) = problem {
                items.push(PanelItem::text(problem));
            }
            world_blocks(editor, &node)
        }
        Ok(Target::Structure(path)) => {
            items.push(PanelItem::heading("Voxel structure"));
            let mut names = offered.to_vec();
            if let Some(doc) = editor.documents().get_as::<StructureDoc>(&path) {
                let s = &doc.structure;
                items.push(PanelItem::text(format!("{path}  ({} cells)", s.len())));
                if let Some((lo, hi)) = s.bounds() {
                    items.push(PanelItem::text(format!("bounds {lo:?} to {hi:?}")));
                }
                let own = s.palette().into_iter().map(str::to_owned);
                let new: Vec<_> = own.filter(|b| !offered.contains(b)).collect();
                names.extend(new);
            }
            names
        }
        Err(_) => Vec::new(),
    }
}

fn panel(editor: &Editor, offered: &[String]) -> Vec<PanelItem> {
    let mut items = Vec::new();
    let names = about(editor, offered, &mut items);
    let active = editor.state().document.as_deref();
    let worlds: Vec<&str> = world::nodes(editor.scene()).collect();
    if items.is_empty() && worlds.is_empty() {
        return vec![
            PanelItem::heading("Blocks"),
            PanelItem::text("Give a node a VoxelWorld, open a"),
            PanelItem::text(".structure.json (doc.open), or make"),
            PanelItem::text("one with voxel.create."),
        ];
    }
    if worlds.len() > 1 || active.is_some_and(|d| d.ends_with(SUFFIX)) {
        for node in worlds {
            items.push(PanelItem::button(
                format!("Edit block world {node}"),
                ActionRequest::new("voxel.open", json!({ "node": node })),
            ));
        }
    }
    let current = current_block(editor, &Value::Null, offered).ok();
    items.push(PanelItem::text("Block"));
    for row in names[..names.len().min(OFFERED)].chunks(3) {
        let button = |n: &String| {
            let on = current.as_deref() == Some(n.as_str());
            set_button(TOOL, n.clone(), on, json!({ "block": n }))
        };
        items.push(PanelItem::Row(row.iter().map(button).collect()));
    }
    if names.len() > OFFERED {
        items.push(PanelItem::text(format!(
            "and {} more: tool.set the block's name",
            names.len() - OFFERED
        )));
    }

    items.push(tool_button(editor, TOOL, "Use the voxel tool"));
    items.push(PanelItem::text("Click places, Shift+click removes,"));
    items.push(PanelItem::text("drag fills a box, Ctrl+drag clears one."));

    let brush = brush_settings(editor);
    items.push(tool_button(editor, SCULPT, "Use the sculpt brush"));
    let mode = |m: Mode| {
        let name = mode_name(m);
        let label = name.as_str().unwrap_or_default().to_owned();
        set_button(SCULPT, label, brush.mode == m, json!({ "mode": name }))
    };
    let modes = [Mode::Add, Mode::Remove, Mode::Paint, Mode::Smooth];
    items.push(PanelItem::Row(modes.map(mode).into()));
    let radius = |r: f32| {
        let on = brush.radius == r;
        set_button(SCULPT, format!("r {r}"), on, json!({ "radius": r }))
    };
    let shape = |name: &str, cube: bool| {
        set_button(SCULPT, name, brush.cube == cube, json!({ "shape": name }))
    };
    items.push(PanelItem::Row(
        [1.0, 2.0, 4.0, 8.0]
            .map(radius)
            .into_iter()
            .chain([shape("sphere", false), shape("cube", true)])
            .collect(),
    ));
    items.push(PanelItem::text(
        "Drag sculpts, Shift removes, Ctrl smooths.",
    ));

    items.push(tool_button(editor, COPY, "Copy an area"));
    let height = setting(editor, COPY, "height").and_then(Value::as_i64);
    let up = |h: i64| {
        let on = height.unwrap_or(8) == h;
        set_button(COPY, format!("{h} high"), on, json!({ "height": h }))
    };
    items.push(PanelItem::Row([1, 4, 8, 16, 32].map(up).into()));
    if let Some(copied) = editor.extension::<Copied>() {
        items.push(tool_button(editor, STAMP, "Stamp the copy"));
        items.push(PanelItem::text(format!(
            "{} blocks",
            copied.structure.len()
        )));
        let turn = stamp_turn(editor, &Value::Null).unwrap_or(0);
        let quarter = |t: u32| {
            let label = format!("{}°", t * 90);
            set_button(STAMP, label, turn == t, json!({ "turn": t }))
        };
        items.push(PanelItem::Row([0, 1, 2, 3].map(quarter).into()));
    } else {
        items.push(PanelItem::text("Drag over it, then stamp it elsewhere."));
    }
    items
}

// ── The actions ────────────────────────────────────────────────────────

/// The schema of an action: what all of them take, and `own`.
fn schema(own: Value, required: &[&str]) -> Value {
    let mut properties = json!({"path": {"type": "string"}, "node": {"type": "string"}});
    if let (Some(all), Value::Object(own)) = (properties.as_object_mut(), own) {
        all.extend(own);
    }
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

fn create_structure(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let path = clean_path(doc_path(args).ok_or("'path' is required")?)?;
    let name = args.get("name").and_then(Value::as_str);
    let name = name.unwrap_or_else(|| {
        let file = path.rsplit('/').next().unwrap_or("");
        file.trim_end_matches(SUFFIX)
    });
    write_structure(editor, &path, &Structure::new(name), false)?;
    editor.perform(ActionRequest::new("doc.open", json!({"path": path})))
}

fn write_structure(
    editor: &Editor,
    path: &str,
    structure: &Structure,
    replace: bool,
) -> Result<(), String> {
    if !path.ends_with(SUFFIX) {
        return Err(format!("a structure file name ends in {SUFFIX}"));
    }
    let file = editor.assets_root().join(path);
    if !replace && file.exists() {
        return Err(format!("'{path}' exists"));
    }
    if editor.documents().is_dirty(path) {
        return Err(format!("'{path}' has unsaved changes"));
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, structure.to_json()).map_err(|e| e.to_string())
}

fn copy(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let (from, to) = (cell_arg(args, "from")?, cell_arg(args, "to")?);
    // Here the path is where the copy goes.
    let mut source = args.clone();
    if let Some(source) = source.as_object_mut() {
        source.remove("path");
    }
    let mut copied = Target::of(editor, &source)?.copy(editor, from, to)?;
    if copied.is_empty() {
        return Err("there are no blocks in that box".into());
    }
    let mut result = json!({"blocks": copied.len(), "bounds": copied.bounds()});
    if let Some(path) = doc_path(args) {
        let path = clean_path(path)?;
        let file = path.rsplit('/').next().unwrap_or("");
        copied.name = file.trim_end_matches(SUFFIX).to_owned();
        let replace = args.get("replace").and_then(Value::as_bool) == Some(true);
        write_structure(editor, &path, &copied, replace)?;
        result["path"] = json!(path);
    }
    editor.set_extension(Copied::new(copied));
    editor.touch();
    Ok(result)
}

fn stamp(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let at = cell_arg(args, "at")?;
    let turn = stamp_turn(editor, args)?;
    let mut to = args.clone();
    let structure = match doc_path(args) {
        Some(path) => {
            if let Some(to) = to.as_object_mut() {
                to.remove("path");
            }
            let path = clean_path(path)?;
            match editor.documents().get_as::<StructureDoc>(&path) {
                Some(open) => open.structure.clone(),
                None => {
                    let file = editor.assets_root().join(&path);
                    let text =
                        std::fs::read_to_string(&file).map_err(|e| format!("{path}: {e}"))?;
                    Structure::from_json(&text).map_err(|e| format!("{path}: {e}"))?
                }
            }
        }
        None => {
            let copied = editor.extension::<Copied>();
            let copied = copied.ok_or("nothing was copied (voxel.copy); or pass a 'path'")?;
            copied.structure.clone()
        }
    };
    let op = ops::stamp(&structure.turned(turn), at.into())?;
    Target::of(editor, &to)?.edit(editor, &op)
}

fn sculpt(editor: &mut Editor, args: &Value, blocks: &[String]) -> Result<Value, String> {
    let centers: Vec<[f32; 3]> = if args.get("center").is_some() {
        vec![vec3_arg(args, "center")?]
    } else {
        serde_json::from_value(args.get("centers").cloned().unwrap_or(Value::Null))
            .map_err(|_| "pass 'center' [x, y, z] or 'centers'")?
    };
    let mut brush = brush_settings(editor);
    if let Some(r) = args.get("radius") {
        brush.radius = r.as_f64().ok_or("'radius' is a number")? as f32;
    }
    if !(0.5..=MAX_RADIUS).contains(&brush.radius) {
        return Err(format!("'radius' must be 0.5..={MAX_RADIUS}"));
    }
    if let Some(s) = args.get("shape").and_then(Value::as_str) {
        brush.cube = match s {
            "cube" => true,
            "sphere" => false,
            _ => return Err("'shape' is sphere or cube".into()),
        };
    }
    if let Some(m) = args.get("mode") {
        brush.mode = serde_json::from_value(m.clone())
            .map_err(|_| format!("unknown sculpt mode {m} (add, remove, paint, smooth)"))?;
    }
    let mut op = serde_json::to_value(brush).map_err(|e| e.to_string())?;
    op["centers"] = json!(centers);
    if matches!(brush.mode, Mode::Add | Mode::Paint) {
        let own = setting(editor, SCULPT, "block").and_then(Value::as_str);
        op["block"] = match (args.get("block").and_then(Value::as_str), own) {
            (Some(b), _) | (None, Some(b)) => json!(b),
            (None, None) => json!(current_block(editor, args, blocks)?),
        };
    }
    Target::of(editor, args)?.edit(editor, &json!({ "sculpt": op }))
}

fn inspect(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    if editor.state().play.mode != PlayMode::Stopped {
        return editor.ask_play("voxel.inspect", args);
    }
    match Target::of(editor, args)? {
        Target::World(node) => world::inspect(editor, &node, args),
        Target::Structure(path) => {
            let doc = editor.documents().get_as::<StructureDoc>(&path);
            let s = &doc
                .ok_or_else(|| format!("'{path}' is not open"))?
                .structure;
            let cell = match cell_arg(args, "cell") {
                Ok(cell) => cell,
                Err(_) => {
                    let ray = (vec3_arg(args, "origin")?, vec3_arg(args, "direction")?);
                    match raycast(s, ray.0, ray.1, 4096.0) {
                        Some((hit, _)) => hit,
                        None => return Ok(Value::Null),
                    }
                }
            };
            let block = s.get(cell).unwrap_or("air");
            Ok(json!({"cell": cell, "block": block, "turn": s.orientation(cell).0}))
        }
    }
}

impl EditorPlugin for VoxelPlugin {
    fn name(&self) -> &str {
        "voxel"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.set_extension(Worlds::default());
        editor.register_document(DocumentKind::new(KIND, SUFFIX, |_, bytes| {
            let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
            Ok(Box::new(StructureDoc::new(Structure::from_json(text)?)) as Box<dyn Document>)
        }))?;
        editor.register_document(DocumentKind::new(world::KIND, world::SUFFIX, |_, bytes| {
            let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
            let changes = VoxelChanges::from_json(text)?;
            Ok(Box::new(WorldDoc::new(changes)) as Box<dyn Document>)
        }))?;

        let point =
            json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
        let cell =
            json!({"type": "array", "items": {"type": "integer"}, "minItems": 3, "maxItems": 3});
        let cells = json!({"type": "array", "items": cell});
        let block = json!({"type": "string"});
        // Every action that takes a block may take it from the tool.
        let with_blocks = |run: fn(&mut Editor, &Value, &[String]) -> Result<Value, String>| {
            let blocks = self.blocks.clone();
            move |editor: &mut Editor, args: &Value| run(editor, args, &blocks)
        };

        editor.register_action(
            ActionInfo::new(
                "voxel.open",
                "Makes the block world of a scene node (its VoxelWorld) the active document, so that the voxel tools edit it. What gets built goes into the file its 'changes' names; it gets one if it has none. Without a node it is the only block world, or the one of the main level.",
                json!({"type": "object", "properties": {"node": {"type": "string"}}, "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let node = match (args.get("node").and_then(Value::as_str), Target::of(editor, args)) {
                    (Some(node), _) => node.to_owned(),
                    (None, Ok(Target::World(node))) => node,
                    // A structure is open.
                    _ => match world::usual(editor.scene()) {
                        Some(node) => node.to_owned(),
                        None => {
                            let all: Vec<&str> = world::nodes(editor.scene()).collect();
                            let all = all.join(", ");
                            return Err(format!("name the 'node' of a block world: {all}"));
                        }
                    },
                };
                let path = world::open(editor, &node)?;
                Ok(json!({"path": path, "node": node, "blocks": world_blocks(editor, &node)}))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "voxel.create",
                "Creates an empty voxel structure file (path ends in .structure.json) and opens it as the active document.",
                json!({"type": "object", "properties": {"path": {"type": "string"}, "name": {"type": "string"}}, "required": ["path"], "additionalProperties": false}),
                false,
            ),
            create_structure,
        )?;
        editor.register_action(
            ActionInfo::new(
                TOOL,
                "Sets cells (or one cell) of a block world or structure to a block (default: the voxel.place tool's block), turned one of 24 ways; undoable.",
                schema(json!({"cells": cells, "cell": cell, "block": block, "turn": {"type": "integer", "minimum": 0, "maximum": 23}}), &[]),
                false,
            ),
            with_blocks(|editor, args, blocks| {
                let block = current_block(editor, args, blocks)?;
                let turn = ops::turn(args.get("turn"))?.0;
                let cells = cells_arg(args)?;
                let one = |c: Cell| json!([c[0], c[1], c[2], block, turn]);
                let cells: Vec<Value> = cells.into_iter().map(one).collect();
                Target::of(editor, args)?.edit(editor, &json!({ "cells": cells }))
            }),
        )?;
        editor.register_action(
            ActionInfo::new(
                "voxel.remove",
                "Clears cells (or one cell) of a block world or structure to air; undoable.",
                schema(json!({"cells": cells, "cell": cell}), &[]),
                false,
            ),
            |editor, args| {
                let cells = cells_arg(args)?;
                let one = |c: Cell| json!([c[0], c[1], c[2], null]);
                let cells: Vec<Value> = cells.into_iter().map(one).collect();
                Target::of(editor, args)?.edit(editor, &json!({ "cells": cells }))
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "voxel.fill",
                "Fills the box between two cells (inclusive) with a block, or with air when air is true; undoable.",
                schema(json!({"from": cell, "to": cell, "block": block, "air": {"type": "boolean"}}), &["from", "to"]),
                false,
            ),
            with_blocks(|editor, args, blocks| {
                let block = if args.get("air").and_then(Value::as_bool) == Some(true) {
                    Value::Null
                } else {
                    Value::String(current_block(editor, args, blocks)?)
                };
                let op = json!({"fill": {"from": cell_arg(args, "from")?, "to": cell_arg(args, "to")?, "block": block}});
                Target::of(editor, args)?.edit(editor, &op)
            }),
        )?;
        editor.register_action(
            ActionInfo::new(
                SCULPT,
                "Sculpts blocks with a sphere or cube brush at a centre (or along centres, one undoable stroke): mode add, remove, paint or smooth; radius, shape and mode default to the voxel.sculpt tool's settings (2, sphere, add). Centres are in cells.",
                schema(json!({"center": point, "centers": {"type": "array", "items": point}, "radius": {"type": "number"}, "mode": {"type": "string", "enum": ["add", "remove", "paint", "smooth"]}, "shape": {"type": "string", "enum": ["sphere", "cube"]}, "block": block}), &[]),
                false,
            ),
            with_blocks(sculpt),
        )?;
        editor.register_action(
            ActionInfo::new(
                "voxel.restore",
                "Puts back the ground of a block world in the box between two cells (inclusive), as if nobody had built there; undoable.",
                json!({"type": "object", "properties": {"node": {"type": "string"}, "from": cell, "to": cell}, "required": ["from", "to"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let op = json!({"restore": {"from": cell_arg(args, "from")?, "to": cell_arg(args, "to")?}});
                Target::of(editor, args)?.edit(editor, &op)
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                COPY,
                "Copies the blocks in the box between two cells (inclusive) for voxel.stamp; with a path (ending in .structure.json) also into that structure file, which must not exist unless replace is true.",
                schema(json!({"from": cell, "to": cell, "replace": {"type": "boolean"}}), &["from", "to"]),
                false,
            ),
            copy,
        )?;
        editor.register_action(
            ActionInfo::new(
                STAMP,
                "Puts what voxel.copy copied, or the structure file at path, into a block world or structure with its origin at a cell, turned by quarter turns (0 to 3); undoable.",
                schema(json!({"at": cell, "turn": {"type": "integer", "minimum": 0, "maximum": 3}}), &["at"]),
                false,
            ),
            stamp,
        )?;
        editor.register_action(
            ActionInfo::new(
                "voxel.inspect",
                "Tells which block is in a cell (or is hit by a ray from origin along direction, in the scene), how it is turned and lit, and about its chunk; while playing, in the running game.",
                schema(json!({"cell": cell, "origin": point, "direction": point}), &[]),
                false,
            ),
            inspect,
        )?;

        editor.add_tool(ViewportTool::new(TOOL, "Voxel", place_gesture).with_paint(place_paint));
        editor
            .add_tool(ViewportTool::new(SCULPT, "Sculpt", sculpt_gesture).with_paint(sculpt_paint));
        editor.add_tool(ViewportTool::new(COPY, "Copy", copy_gesture).with_paint(copy_paint));
        editor.add_tool(ViewportTool::new(STAMP, "Stamp", stamp_gesture).with_paint(stamp_paint));
        let offered = self.blocks.clone();
        editor.add_panel(Panel::new("Voxels", move |editor| panel(editor, &offered)));
        editor.add_inspector(world::COMPONENT, |editor, node, _| {
            let mut items = vec![PanelItem::button(
                "Edit its blocks",
                ActionRequest::new("voxel.open", json!({ "node": node })),
            )];
            if let Ok(shared) = world::live(editor, node) {
                let mut world = shared.lock().unwrap_or_else(|e| e.into_inner());
                items.extend(world.voxels().err().map(PanelItem::text));
            }
            items
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rays_hit_the_first_block_and_report_the_cell_before_it() {
        let mut s = Structure::new("t");
        s.set([0, 0, 0], Some("stone")).unwrap();
        let (hit, before) = raycast(&s, [0.5, 5.5, 0.5], [0.0, -1.0, 0.0], 100.0).unwrap();
        assert_eq!((hit, before), ([0, 0, 0], [0, 1, 0]));
        assert!(raycast(&s, [3.5, 5.5, 0.5], [0.0, -1.0, 0.0], 100.0).is_none());
    }
}
