//! Simpler versions of a model for when it is far away.
use crate::model::{Model3D, ModelLevel, ModelPrimitive};
use std::collections::{HashMap, HashSet};

/// How [`Model3D::add_levels`] simplifies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LevelOptions {
    /// The most levels of a part, each with half of the triangles of the one
    /// before.
    pub most: usize,
    /// Parts with fewer triangles than this get no levels, and no level has
    /// fewer than half as many.
    pub least_triangles: usize,
    /// The most that a surface may be off, as a share of the part's size.
    pub most_error: f32,
}

impl Default for LevelOptions {
    fn default() -> Self {
        Self {
            most: 6,
            least_triangles: 256,
            most_error: 0.1,
        }
    }
}

/// A level that saves less than this isn't worth its memory.
const WORTH: f32 = 0.7;
/// How much a turned normal, a shifted texture and another color count
/// against a moved corner.
const NORMAL: f32 = 0.5;
const PICTURE: f32 = 0.5;
const COLOR: f32 = 1.0;
/// Parts with this many triangles are worth several threads.
const MANY: usize = 4096;

/// The same for corners in the same place.
fn place(position: [f32; 3]) -> [u32; 3] {
    position.map(|v| (v + 0.0).to_bits())
}

impl Model3D {
    /// Makes [`ModelPrimitive::levels`] for the parts that have none, once. The same
    /// model always gets the same ones. Where two parts touch, their edges
    /// stay as they are, so that no gaps open between them.
    pub fn add_levels(&mut self, options: &LevelOptions) {
        let wants = |p: &ModelPrimitive| {
            p.levels.is_empty() && p.indices.len() / 3 >= options.least_triangles
        };
        if std::mem::replace(&mut self.has_levels, true) || !self.primitives.iter().any(wants) {
            return;
        }
        let touching = self.touching();
        for (part, touching) in self.primitives.iter_mut().zip(&touching) {
            if wants(part) {
                part.levels = levels(part, touching, options);
            }
        }
    }

    /// Which vertices of each part are where another part has some, too.
    fn touching(&self) -> Vec<Vec<bool>> {
        // Parts of one node, and those that one skin moves, are in one space.
        let mut together: HashMap<[u32; 16], HashSet<usize>> = HashMap::new();
        for i in &self.instances {
            let space = match i.skin {
                Some(skin) => {
                    let mut own = [u32::MAX; 16];
                    own[0] = skin as u32;
                    own
                }
                None => {
                    let columns = i.transform.map(|c| c.map(f32::to_bits));
                    std::array::from_fn(|n| columns[n / 4][n % 4])
                }
            };
            together.entry(space).or_default().insert(i.primitive);
        }
        let mut out: Vec<Vec<bool>> = (self.primitives.iter())
            .map(|p| vec![false; p.vertices.len()])
            .collect();
        for parts in together.values().filter(|parts| parts.len() > 1) {
            let mut seen: HashMap<[u32; 3], Option<usize>> = HashMap::new();
            for part in parts {
                for v in &self.primitives[*part].vertices {
                    let first = seen.entry(place(v.position)).or_insert(Some(*part));
                    if *first != Some(*part) {
                        *first = None;
                    }
                }
            }
            for part in parts {
                for (v, out) in self.primitives[*part].vertices.iter().zip(&mut out[*part]) {
                    *out |= seen[&place(v.position)].is_none();
                }
            }
        }
        out
    }
}

fn levels(part: &ModelPrimitive, touching: &[bool], options: &LevelOptions) -> Vec<ModelLevel> {
    let corners: Vec<f32> = part.vertices.iter().flat_map(|v| v.position).collect();
    let mut looks = Vec::with_capacity(part.vertices.len() * 9);
    for (i, v) in part.vertices.iter().enumerate() {
        looks.extend(v.normal.iter().chain(&v.uv));
        let color = part.colors.as_ref().and_then(|c| c.get(i));
        looks.extend(color.unwrap_or(&[1.0; 4]));
    }
    let weights = [
        NORMAL, NORMAL, NORMAL, PICTURE, PICTURE, COLOR, COLOR, COLOR, COLOR,
    ];
    // Hard edges may be smoothed, but a picture stays cut where it is.
    let mut seen = HashMap::with_capacity(part.vertices.len());
    for v in &part.vertices {
        let first = seen.entry(place(v.position)).or_insert(Some(v.uv));
        if *first != Some(v.uv) {
            *first = None;
        }
    }
    let locked: Vec<u8> = (part.vertices.iter().zip(touching))
        .map(|(v, touching)| match seen[&place(v.position)] {
            _ if *touching => meshoptimizer::SIMPLIFY_VERTEX_LOCK,
            None => meshoptimizer::SIMPLIFY_VERTEX_PROTECT,
            Some(_) => 0,
        })
        .collect();
    let count = part.vertices.len();
    let Ok(size) = meshoptimizer::simplify_scale(&corners, count, 12) else {
        return Vec::new();
    };
    let triangles = part.indices.len() / 3;
    let targets = (1..=options.most.min(31)).map(|level| triangles >> level);
    let targets: Vec<usize> = targets
        .take_while(|t| *t >= (options.least_triangles / 2).max(1))
        .collect();
    // From the whole part, not from the last level: errors would add up.
    let simplify = |target: usize| {
        let mut indices = vec![0u32; part.indices.len()];
        let mut error = 0.0;
        let made = meshoptimizer::simplify_with_attributes(
            &mut indices,
            &part.indices,
            part.indices.len(),
            &corners,
            count,
            12,
            &looks,
            weights.len() * 4,
            &weights,
            weights.len(),
            Some(&locked),
            target * 3,
            options.most_error,
            meshoptimizer::SIMPLIFY_PERMISSIVE,
            Some(&mut error),
        );
        // What it can't simplify has no levels.
        indices.truncate(made.unwrap_or(0));
        let error = error * size;
        ModelLevel { indices, error }
    };
    let mut out: Vec<ModelLevel> = Vec::new();
    for level in at_once(&targets, triangles >= MANY, simplify) {
        let before = out.last().map_or(&part.indices, |l| &l.indices).len();
        if level.indices.is_empty() || level.indices.len() as f32 > before as f32 * WORTH {
            break;
        }
        let error = level.error.max(out.last().map_or(0.0, |l| l.error));
        out.push(ModelLevel { error, ..level });
    }
    out
}

/// What `simplify` makes of each target, on several processors if there is a
/// lot to do.
fn at_once(
    targets: &[usize],
    many: bool,
    simplify: impl Fn(usize) -> ModelLevel + Sync,
) -> Vec<ModelLevel> {
    let simplify = &simplify;
    std::thread::scope(|scope| {
        let work = targets.iter().map(|target| {
            let threads = std::thread::Builder::new();
            let thread = many.then(|| threads.spawn_scoped(scope, || simplify(*target)));
            (target, thread.and_then(Result::ok))
        });
        let work: Vec<_> = work.collect();
        let done = work.into_iter().map(|(target, thread)| {
            let done = thread.and_then(|t| t.join().ok());
            // Not every system has threads.
            done.unwrap_or_else(|| simplify(*target))
        });
        done.collect()
    })
}
