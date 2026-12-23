//! What was dug, piled up, painted and cut out, kept apart from the land it
//! was done to.
use crate::grounds::{Grounds, Layers, MAX_GROUNDS, TerrainError, problem, set_ground};
use quasar_assets::AssetFiles;
use quasar_storage::{SaveOptions, save_file};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

/// Changes are kept in squares of so many points.
pub const PATCH: i32 = 64;
const POINTS: usize = (PATCH * PATCH) as usize;

/// The changes to one square.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Patch {
    /// How much higher each point is, in thousandths. Empty is not at all.
    raised: Vec<i32>,
    /// How much of what is painted there is each ground, of 255. The rest is
    /// what the rules say. Empty is nothing.
    paint: Vec<[u8; MAX_GROUNDS]>,
    /// The cells that are holes: one bit each.
    holes: Vec<u64>,
}

/// All changes to a terrain. Copies are cheap: they share what is the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Changes {
    patches: BTreeMap<(i32, i32), Arc<Patch>>,
}

fn place(i: i32, j: i32) -> ((i32, i32), usize) {
    let at = (i.div_euclid(PATCH), j.div_euclid(PATCH));
    let inside = j.rem_euclid(PATCH) * PATCH + i.rem_euclid(PATCH);
    (at, inside as usize)
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.patches.is_empty()
    }

    /// The squares that have changes.
    pub fn patches(&self) -> impl Iterator<Item = (i32, i32)> + '_ {
        self.patches.keys().copied()
    }

    pub(crate) fn patch(&self, at: (i32, i32)) -> Option<&Patch> {
        self.patches.get(&at).map(|p| &**p)
    }

    pub(crate) fn raised(&self, i: i32, j: i32) -> f32 {
        let (at, inside) = place(i, j);
        self.patch(at)
            .map_or(0.0, |p| p.raised_at(inside) as f32 / 1000.0)
    }

    pub(crate) fn raise(&mut self, i: i32, j: i32, thousandths: i32) {
        let (at, inside) = place(i, j);
        let patch = Arc::make_mut(self.patches.entry(at).or_default());
        if patch.raised.is_empty() {
            patch.raised = vec![0; POINTS];
        }
        patch.raised[inside] = patch.raised[inside].saturating_add(thousandths);
    }

    pub(crate) fn paint_at(&self, i: i32, j: i32) -> [u8; MAX_GROUNDS] {
        let (at, inside) = place(i, j);
        self.patch(at)
            .map_or([0; MAX_GROUNDS], |p| p.paint_at(inside))
    }

    pub(crate) fn set_paint(&mut self, i: i32, j: i32, paint: [u8; MAX_GROUNDS]) {
        let (at, inside) = place(i, j);
        let patch = Arc::make_mut(self.patches.entry(at).or_default());
        if patch.paint.is_empty() {
            patch.paint = vec![[0; MAX_GROUNDS]; POINTS];
        }
        patch.paint[inside] = paint;
    }

    pub(crate) fn is_hole(&self, i: i32, j: i32) -> bool {
        let (at, inside) = place(i, j);
        self.patch(at).is_some_and(|p| p.hole_at(inside))
    }

    pub(crate) fn set_hole(&mut self, i: i32, j: i32, hole: bool) {
        let (at, inside) = place(i, j);
        let patch = Arc::make_mut(self.patches.entry(at).or_default());
        if patch.holes.is_empty() {
            patch.holes = vec![0; PATCH as usize];
        }
        let line = &mut patch.holes[inside / 64];
        let bit = 1u64 << (inside % 64);
        *line = if hole { *line | bit } else { *line & !bit };
    }

    /// Puts what is in `other` in place of what is here, square by square.
    pub fn lay(&mut self, other: Changes) {
        self.patches.extend(other.patches);
    }

    /// One square as a readable file. `None` when nothing is changed there.
    pub fn to_json(&self, at: (i32, i32), grounds: &Grounds) -> Option<String> {
        let patch = self.patch(at)?;
        let lines = |value: &dyn Fn(usize) -> i64| -> Vec<String> {
            let mut lines: Vec<_> = (0..PATCH as usize)
                .map(|j| pack((0..PATCH as usize).map(|i| value(j * PATCH as usize + i))))
                .collect();
            while lines.last().is_some_and(String::is_empty) {
                lines.pop();
            }
            lines
        };
        let painted = grounds.grounds.iter().enumerate().filter_map(|(k, g)| {
            let lines = lines(&|p| i64::from(patch.paint_at(p)[k]));
            (!lines.is_empty()).then(|| (g.name.clone(), lines))
        });
        let file = File {
            format: 1,
            raised: lines(&|p| i64::from(patch.raised_at(p))),
            painted: painted.collect(),
            holes: lines(&|p| i64::from(patch.hole_at(p))),
        };
        let empty = file.raised.is_empty() && file.painted.is_empty() && file.holes.is_empty();
        (!empty).then(|| {
            let mut text = serde_json::to_string_pretty(&file).expect("plain data");
            text.push('\n');
            text
        })
    }

    /// Takes the changes of a square away.
    pub fn forget(&mut self, at: (i32, i32)) {
        self.patches.remove(&at);
    }

    /// Whether a square is the same in both.
    pub fn is_same(&self, other: &Self, at: (i32, i32)) -> bool {
        match (self.patches.get(&at), other.patches.get(&at)) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
            (a, b) => a.is_none() && b.is_none(),
        }
    }

    /// The squares that are not the same in both.
    pub(crate) fn differ<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = (i32, i32)> + 'a {
        let all: BTreeSet<_> = self.patches().chain(other.patches()).collect();
        all.into_iter().filter(|at| !self.is_same(other, *at))
    }

    /// Reads one square. What is painted with a ground that is gone is left
    /// out.
    pub fn read_json(
        &mut self,
        at: (i32, i32),
        text: &str,
        grounds: &Grounds,
    ) -> Result<(), TerrainError> {
        let file: File = serde_json::from_str(text).map_err(|e| TerrainError(e.to_string()))?;
        if file.format != 1 {
            return problem(format!("format {} is newer than this Quasar", file.format));
        }
        let mut patch = Patch::default();
        let raised = unpack(
            &file.raised,
            "raised",
            i64::from(i32::MIN)..=i64::from(i32::MAX),
        )?;
        patch.raised = raised.into_iter().map(|v| v as i32).collect();
        for (name, lines) in &file.painted {
            let values = unpack(lines, name, 0..=255)?;
            let Some(k) = grounds.find(name) else {
                continue;
            };
            if patch.paint.is_empty() && !values.is_empty() {
                patch.paint = vec![[0; MAX_GROUNDS]; POINTS];
            }
            for (paint, v) in patch.paint.iter_mut().zip(values) {
                paint[k] = v as u8;
            }
        }
        let holes = unpack(&file.holes, "holes", 0..=1)?;
        patch.holes = holes
            .chunks(64)
            .map(|line| (0..64).fold(0, |bits, i| bits | ((line[i] as u64) << i)))
            .collect();
        self.patches.insert(at, Arc::new(patch));
        Ok(())
    }

    /// Reads all squares of a folder or a file of [`Squares`], which need
    /// not be there. Files that
    /// can't be used are left out and told about.
    pub fn load(files: &AssetFiles, path: &str, grounds: &Grounds) -> (Self, Vec<String>) {
        let mut changes = Self::default();
        let mut problems = Vec::new();
        for (at, name, text) in texts(files, path) {
            let read = text.and_then(|text| changes.read_json(at, &text, grounds));
            if let Err(e) = read {
                problems.push(format!("{name}: {e}"));
            }
        }
        problems.sort();
        (changes, problems)
    }

    /// Writes the squares `which` into a folder, each in a file of its own,
    /// or into a file of [`Squares`]. One without changes loses its place.
    pub fn save(
        &self,
        folder: &Path,
        which: &BTreeSet<(i32, i32)>,
        grounds: &Grounds,
    ) -> std::io::Result<()> {
        write(folder, which, |at| self.to_json(at, grounds))
    }
}

/// Writes a readable file for each square, and takes away those that have
/// nothing to say.
pub(crate) fn write(
    folder: &Path,
    which: &BTreeSet<(i32, i32)>,
    text: impl Fn((i32, i32)) -> Option<String>,
) -> std::io::Result<()> {
    if is_one_file(folder) {
        // A file that can't be read holds squares that would be lost.
        let mut all = match std::fs::read_to_string(folder) {
            Ok(old) => Squares::from_json(&old).map_err(std::io::Error::other)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Squares::default(),
            Err(e) => return Err(e),
        };
        for &at in which {
            all.set(at, text(at).and_then(|t| serde_json::from_str(&t).ok()));
        }
        return whole(folder, &all.to_json());
    }
    std::fs::create_dir_all(folder)?;
    for &at in which {
        let path = folder.join(file_of(at));
        match text(at) {
            Some(text) => whole(&path, &text)?,
            None if path.exists() => std::fs::remove_file(path)?,
            None => {}
        }
    }
    Ok(())
}

/// Writes a file whole or not at all, also when the power goes.
fn whole(path: &Path, text: &str) -> std::io::Result<()> {
    save_file(path, text.as_bytes(), &SaveOptions::default())
        .map(drop)
        .map_err(std::io::Error::other)
}

/// Whether changes are in one file, and not in a folder.
fn is_one_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "json")
}

/// A square, what to call it in a message, and what it says.
type Text = ((i32, i32), String, Result<String, TerrainError>);

/// The squares of a folder or a file.
pub(crate) fn texts(files: &AssetFiles, path: &str) -> Vec<Text> {
    let read = |path: &str| {
        files
            .read_text(path)
            .map_err(|e| TerrainError(e.to_string()))
    };
    if is_one_file(Path::new(path)) {
        if !files.exists(path) {
            return Vec::new();
        }
        let name = path;
        return match read(path).and_then(|t| Squares::from_json(&t)) {
            Err(e) => vec![((0, 0), name.to_owned(), Err(e))],
            Ok(all) => {
                let one = |(at, v): (&(i32, i32), &Value)| {
                    (*at, format!("{name}, {} {}", at.0, at.1), Ok(v.to_string()))
                };
                all.0.iter().map(one).collect()
            }
        };
    }
    let all = files.list(path, false).unwrap_or_default();
    all.iter()
        .filter_map(|file| {
            let place = place_of(Path::new(file.as_str()))?;
            Some((place, file.as_str().to_owned(), read(file)))
        })
        .collect()
}

/// Changes to a land or its plants in one readable file, which is what
/// editors work on: each square as [`Changes::to_json`] writes it, by its
/// place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Squares(pub BTreeMap<(i32, i32), Value>);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SquaresFile {
    format: u32,
    /// By place, as `x z`.
    squares: BTreeMap<String, Value>,
}

impl Squares {
    /// Nothing at all is no squares.
    pub fn from_json(text: &str) -> Result<Self, TerrainError> {
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        let file: SquaresFile =
            serde_json::from_str(text).map_err(|e| TerrainError(e.to_string()))?;
        if file.format != 1 {
            return problem(format!("format {} is newer than this Quasar", file.format));
        }
        let read = |(at, square): (String, Value)| match Self::place(&at) {
            Some(place) => Ok((place, square)),
            None => problem(format!("'{at}' is not the place of a square")),
        };
        file.squares
            .into_iter()
            .map(read)
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// Reads a file, or a folder with a file for each square. What is not
    /// there has none. Also returns what could not be used.
    pub fn load(files: &AssetFiles, path: &str) -> (Self, Vec<String>) {
        let (mut all, mut problems) = (Self::default(), Vec::new());
        for (at, name, text) in texts(files, path) {
            let read = text
                .and_then(|t| serde_json::from_str(&t).map_err(|e| TerrainError(e.to_string())));
            match read {
                Ok(square) => {
                    all.0.insert(at, square);
                }
                Err(e) => problems.push(format!("{name}: {e}")),
            }
        }
        (all, problems)
    }

    /// Reads `x z`.
    pub fn place(text: &str) -> Option<(i32, i32)> {
        let (x, z) = text.split_once(' ')?;
        Some((x.parse().ok()?, z.parse().ok()?))
    }

    pub fn to_json(&self) -> String {
        let squares = self.0.iter();
        let file = SquaresFile {
            format: 1,
            squares: squares
                .map(|((x, z), v)| (format!("{x} {z}"), v.clone()))
                .collect(),
        };
        let mut text = serde_json::to_string_pretty(&file).expect("plain data");
        text.push('\n');
        text
    }

    /// Changes a square, and returns what it was.
    pub fn set(&mut self, at: (i32, i32), square: Option<Value>) -> Option<Value> {
        match square {
            Some(square) => self.0.insert(at, square),
            None => self.0.remove(&at),
        }
    }
}

/// The name of a square's file, such as `3_-2.json`.
pub(crate) fn file_of((x, z): (i32, i32)) -> String {
    format!("{x}_{z}.json")
}

pub(crate) fn place_of(path: &Path) -> Option<(i32, i32)> {
    let name = path.file_name()?.to_str()?.strip_suffix(".json")?;
    let (x, z) = name.split_once('_')?;
    Some((x.parse().ok()?, z.parse().ok()?))
}

impl Patch {
    fn raised_at(&self, inside: usize) -> i32 {
        self.raised.get(inside).copied().unwrap_or(0)
    }
    fn paint_at(&self, inside: usize) -> [u8; MAX_GROUNDS] {
        self.paint.get(inside).copied().unwrap_or_default()
    }
    fn hole_at(&self, inside: usize) -> bool {
        self.holes
            .get(inside / 64)
            .is_some_and(|line| line >> (inside % 64) & 1 == 1)
    }
}

/// Lays what is painted at a point over what the rules say.
pub(crate) fn lay_paint(layers: &mut Layers, paint: [u8; MAX_GROUNDS]) {
    let mut above: f32 = paint.iter().map(|p| f32::from(*p)).sum::<f32>() / 255.0;
    let all = above.max(1.0);
    for (k, p) in paint.into_iter().enumerate().filter(|(_, p)| *p > 0) {
        // The part of it that those after it leave to be seen.
        let part = f32::from(p) / 255.0;
        above -= part;
        set_ground(layers, k, part / (all - above).max(part));
    }
}

#[derive(Serialize, Deserialize)]
struct File {
    format: u32,
    /// Thousandths of a unit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    raised: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    painted: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    holes: Vec<String>,
}

/// Numbers in a line, `5 x12` being twelve fives. Zeros at the end are left
/// out.
pub(crate) fn pack(values: impl Iterator<Item = i64>) -> String {
    let mut runs: Vec<(i64, usize)> = Vec::new();
    for v in values {
        match runs.last_mut() {
            Some((last, n)) if *last == v => *n += 1,
            _ => runs.push((v, 1)),
        }
    }
    if runs.last().is_some_and(|(v, _)| *v == 0) {
        runs.pop();
    }
    let words = runs.into_iter().map(|(v, n)| match n {
        1 => v.to_string(),
        n => format!("{v} x{n}"),
    });
    words.collect::<Vec<_>>().join(" ")
}

fn unpack(
    lines: &[String],
    what: &str,
    range: std::ops::RangeInclusive<i64>,
) -> Result<Vec<i64>, TerrainError> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let mut values = Vec::with_capacity(POINTS);
    if lines.len() > PATCH as usize {
        return problem(format!("{what}: there are more than {PATCH} lines"));
    }
    for (n, line) in lines.iter().enumerate() {
        let end = (n + 1) * PATCH as usize;
        for word in line.split_whitespace() {
            let times = match word.strip_prefix('x') {
                Some(times) => times.parse::<usize>().ok().and_then(|t| t.checked_sub(1)),
                None => word.parse().ok().filter(|v| range.contains(v)).map(|v| {
                    values.push(v);
                    0
                }),
            };
            let last = (values.len() > n * PATCH as usize).then(|| values[values.len() - 1]);
            match (times, last) {
                (Some(times), Some(last)) if times <= end.saturating_sub(values.len()) => {
                    values.extend(std::iter::repeat_n(last, times));
                }
                _ => return problem(format!("{what}: line {} has a wrong '{word}'", n + 1)),
            }
        }
        values.resize(end, 0);
    }
    values.resize(POINTS, 0);
    Ok(values)
}
