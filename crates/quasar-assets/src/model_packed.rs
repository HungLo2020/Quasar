//! Models in the form that games read fastest.
use crate::model::*;
use crate::{AssetError, AssetErrorKind};
use quasar_pictures::PackedPicture;
use serde::{Deserialize, Serialize};

const MAGIC: &[u8; 8] = b"QMODEL\r\n";
/// Goes up when what follows it changes. A test notices.
const VERSION: u32 = 1;

/// How [`Model3D::optimize`] gets a model ready to be drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptimizeOptions {
    /// How far a corner may move, in the units of the model: rounded numbers
    /// take less space. 0 keeps every corner where it is.
    pub position_error: f32,
    /// Also makes simpler versions for far away.
    pub levels: Option<LevelOptions>,
}

impl Default for OptimizeOptions {
    fn default() -> Self {
        Self {
            position_error: 0.0,
            levels: Some(LevelOptions::default()),
        }
    }
}

fn error(message: impl Into<String>) -> AssetError {
    AssetError::new(AssetErrorKind::Loader, message)
}
fn damaged() -> AssetError {
    error("the packed model is damaged")
}
fn budget() -> AssetError {
    AssetError::new(
        AssetErrorKind::Budget,
        "the packed model exceeds the limits",
    )
}

/// Numbers of one kind, one row for each vertex or key.
trait Row: Copy + Default {
    const BYTES: usize;
    fn write(self, to: &mut Vec<u8>);
    fn read(from: &[u8]) -> Self;
}

macro_rules! rows {
    ($($number:ty),*) => {$(
        impl Row for $number {
            const BYTES: usize = size_of::<$number>();
            fn write(self, to: &mut Vec<u8>) {
                to.extend(self.to_le_bytes());
            }
            fn read(from: &[u8]) -> Self {
                from.first_chunk().map_or_else(Self::default, |b| Self::from_le_bytes(*b))
            }
        }
    )*};
}
rows!(f32, u16);

impl<T: Row, const N: usize> Row for [T; N]
where
    [T; N]: Default,
{
    const BYTES: usize = T::BYTES * N;
    fn write(self, to: &mut Vec<u8>) {
        self.into_iter().for_each(|v| v.write(to));
    }
    fn read(from: &[u8]) -> Self {
        std::array::from_fn(|n| T::read(from.get(n * T::BYTES..).unwrap_or_default()))
    }
}

impl Default for ModelVertex {
    fn default() -> Self {
        Self::read(&[])
    }
}
impl Row for ModelVertex {
    const BYTES: usize = 32;
    fn write(self, to: &mut Vec<u8>) {
        self.position.write(to);
        self.normal.write(to);
        self.uv.write(to);
    }
    fn read(from: &[u8]) -> Self {
        let [x, y, z, nx, ny, nz, u, v] = <[f32; 8]>::read(from);
        Self {
            position: [x, y, z],
            normal: [nx, ny, nz],
            uv: [u, v],
        }
    }
}

/// Rows, compressed without loss.
#[derive(Serialize, Deserialize)]
struct Rows {
    count: u32,
    bytes: Vec<u8>,
}

impl Rows {
    fn pack<T: Row>(rows: &[T]) -> Result<Self, AssetError> {
        let mut plain = Vec::with_capacity(rows.len() * T::BYTES);
        rows.iter().for_each(|row| row.write(&mut plain));
        let made = (|| {
            let most = meshoptimizer::encode_vertex_buffer_bound(rows.len(), T::BYTES)?;
            let mut bytes = vec![0; most];
            let used = meshoptimizer::encode_vertex_buffer_level(
                &mut bytes,
                most,
                &plain,
                rows.len(),
                T::BYTES,
                2,
                1,
            )?;
            bytes.truncate(used);
            Ok(bytes)
        })();
        let bytes = made.map_err(|e: meshoptimizer::Error| error(e.to_string()))?;
        Ok(Self {
            count: rows.len() as u32,
            bytes,
        })
    }

    fn unpack<T: Row>(&self, room: &mut usize) -> Result<Vec<T>, AssetError> {
        let count = self.count as usize;
        *room = room.checked_sub(count).ok_or_else(budget)?;
        let mut plain = vec![0; count * T::BYTES];
        let (bytes, size) = (&self.bytes, self.bytes.len());
        meshoptimizer::decode_vertex_buffer(&mut plain, count, T::BYTES, bytes, size)
            .map_err(|_| damaged())?;
        Ok(plain.chunks_exact(T::BYTES).map(T::read).collect())
    }
}

/// Triangles, compressed. Each may start at another of its corners.
#[derive(Serialize, Deserialize)]
struct Triangles {
    count: u32,
    bytes: Vec<u8>,
}

impl Triangles {
    fn pack(indices: &[u32], vertices: usize) -> Result<Self, AssetError> {
        let made = (|| {
            let most = meshoptimizer::encode_index_buffer_bound(indices.len(), vertices)?;
            let mut bytes = vec![0; most];
            let used =
                meshoptimizer::encode_index_buffer(&mut bytes, most, indices, indices.len())?;
            bytes.truncate(used);
            Ok(bytes)
        })();
        let bytes = made.map_err(|e: meshoptimizer::Error| error(e.to_string()))?;
        Ok(Self {
            count: indices.len() as u32,
            bytes,
        })
    }

    fn unpack(&self, vertices: usize, room: &mut usize) -> Result<Vec<u32>, AssetError> {
        let count = self.count as usize;
        *room = room.checked_sub(count).ok_or_else(budget)?;
        let mut indices = vec![0u32; count];
        let (bytes, size) = (&self.bytes, self.bytes.len());
        meshoptimizer::decode_index_buffer(&mut indices, count, bytes, size)
            .map_err(|_| damaged())?;
        if indices.iter().any(|i| *i as usize >= vertices) {
            return Err(damaged());
        }
        Ok(indices)
    }
}

#[derive(Serialize, Deserialize)]
struct Part {
    name: String,
    material: usize,
    vertices: Rows,
    joints: Option<[Rows; 2]>,
    colors: Option<Rows>,
    indices: Triangles,
    levels: Vec<(f32, Triangles)>,
}

#[derive(Serialize, Deserialize)]
struct Channel {
    node: usize,
    target: ModelChannelTarget,
    interpolation: ModelInterpolation,
    times: Rows,
    values: Rows,
}

#[derive(Serialize, Deserialize)]
struct Clip {
    name: String,
    duration: f32,
    channels: Vec<Channel>,
}

#[derive(Serialize, Deserialize)]
enum Picture {
    Rgba(u32, u32, Vec<u8>),
    /// A KTX2 file.
    Packed(Vec<u8>),
}

/// What is needed for the clips alone comes first.
#[derive(Serialize, Deserialize)]
struct Bones {
    nodes: Vec<ModelNode>,
    clips: Vec<Clip>,
}

#[derive(Serialize, Deserialize)]
struct Shape {
    parts: Vec<Part>,
    instances: Vec<ModelInstance>,
    skins: Vec<ModelSkin>,
    materials: Vec<ModelMaterial>,
    textures: Vec<ModelTexture>,
    pictures: Vec<Picture>,
    warnings: Vec<String>,
    missing: Vec<(String, String)>,
    has_levels: bool,
}

impl Model3D {
    /// Whether a file starts like one that [`unpack`](Self::unpack) reads.
    pub fn is_packed(file: &[u8]) -> bool {
        file.starts_with(MAGIC)
    }

    /// The model as a file that loads faster than glTF. Nothing is lost. The
    /// same model always gives the same bytes. Another version of Quasar may
    /// not read it, so make it from the original with each build of the game.
    ///
    /// [`GltfLoader`](crate::GltfLoader) and [`read`](Self::read) recognize
    /// such a file whatever its name is.
    pub fn pack(&self) -> Result<Vec<u8>, AssetError> {
        let part = |p: &ModelPrimitive| {
            let count = p.vertices.len();
            let joints = match &p.skin {
                Some(s) => Some([Rows::pack(&s.joints)?, Rows::pack(&s.weights)?]),
                None => None,
            };
            let level = |l: &ModelLevel| Ok((l.error, Triangles::pack(&l.indices, count)?));
            Ok(Part {
                name: p.name.clone(),
                material: p.material,
                vertices: Rows::pack(&p.vertices)?,
                joints,
                colors: p.colors.as_deref().map(Rows::pack).transpose()?,
                indices: Triangles::pack(&p.indices, count)?,
                levels: p.levels.iter().map(level).collect::<Result<_, _>>()?,
            })
        };
        let channel = |c: &ModelChannel| {
            Ok(Channel {
                node: c.node,
                target: c.target,
                interpolation: c.interpolation,
                times: Rows::pack(&c.times)?,
                values: Rows::pack(&c.values)?,
            })
        };
        let clip = |a: &ModelAnimation| {
            Ok(Clip {
                name: a.name.clone(),
                duration: a.duration,
                channels: a.channels.iter().map(channel).collect::<Result<_, _>>()?,
            })
        };
        let picture = |i: &ModelImage| match &i.pixels {
            ModelPixels::Rgba(rgba) => Picture::Rgba(i.width, i.height, rgba.clone()),
            ModelPixels::Packed(packed) => Picture::Packed(packed.write()),
        };
        let bones = Bones {
            nodes: self.nodes.clone(),
            clips: self
                .animations
                .iter()
                .map(clip)
                .collect::<Result<_, AssetError>>()?,
        };
        let parts = self.primitives.iter().map(part);
        let shape = Shape {
            parts: parts.collect::<Result<_, AssetError>>()?,
            instances: self.instances.clone(),
            skins: self.skins.clone(),
            materials: self.materials.clone(),
            textures: self.textures.clone(),
            pictures: self.images.iter().map(picture).collect(),
            warnings: self.warnings.clone(),
            missing: self.missing_images.clone(),
            has_levels: self.has_levels,
        };
        let wrong = |e: postcard::Error| error(e.to_string());
        let mut file = MAGIC.to_vec();
        file.extend(VERSION.to_le_bytes());
        file.extend(postcard::to_stdvec(&bones).map_err(wrong)?);
        file.extend(postcard::to_stdvec(&shape).map_err(wrong)?);
        Ok(file)
    }

    /// Reads what [`pack`](Self::pack) made. With `clips_only` it has only the
    /// nodes and the clips.
    pub fn unpack(file: &[u8], limits: &ModelLimits, clips_only: bool) -> Result<Self, AssetError> {
        let rest = file.strip_prefix(MAGIC).ok_or_else(damaged)?;
        let (version, rest) = rest.split_first_chunk().ok_or_else(damaged)?;
        let version = u32::from_le_bytes(*version);
        if version != VERSION {
            return Err(error(format!(
                "the packed model has version {version}, and this game reads version {VERSION}: \
                 pack it again from the original"
            )));
        }
        let (bones, rest) = postcard::take_from_bytes::<Bones>(rest).map_err(|_| damaged())?;
        let nodes = bones.nodes.len();
        if nodes > limits.max_nodes {
            return Err(budget());
        }
        let wrong_node = |n: &ModelNode| {
            let mut near = n.parent.iter().chain(&n.children);
            near.any(|n| *n >= nodes)
        };
        if bones.nodes.iter().any(wrong_node) {
            return Err(damaged());
        }
        let mut model = Self {
            nodes: bones.nodes,
            ..Self::default()
        };
        let mut keys = limits.max_keyframes;
        for clip in bones.clips {
            let mut channels = Vec::with_capacity(clip.channels.len());
            for c in clip.channels {
                let times: Vec<f32> = c.times.unpack(&mut keys)?;
                let each = match c.interpolation {
                    ModelInterpolation::CubicSpline => 3,
                    ModelInterpolation::Step | ModelInterpolation::Linear => 1,
                };
                let mut room = times.len() * each;
                let values = c.values.unpack(&mut room).map_err(|_| damaged())?;
                if room != 0 || c.node >= nodes {
                    return Err(damaged());
                }
                channels.push(ModelChannel {
                    node: c.node,
                    target: c.target,
                    interpolation: c.interpolation,
                    times,
                    values,
                });
            }
            model.animations.push(ModelAnimation {
                name: clip.name,
                channels,
                duration: clip.duration,
            });
        }
        if clips_only {
            for node in &mut model.nodes {
                (node.primitives, node.skin) = (Vec::new(), None);
            }
            return Ok(model);
        }
        let shape = postcard::from_bytes::<Shape>(rest).map_err(|_| damaged())?;
        model.read_shape(shape, limits)?;
        Ok(model)
    }

    fn read_shape(&mut self, shape: Shape, limits: &ModelLimits) -> Result<(), AssetError> {
        if shape.parts.len() > limits.max_primitives
            || shape.instances.len() > limits.max_instances
            || shape.materials.len() > limits.max_materials
            || shape.pictures.len() > limits.max_images
            || shape
                .skins
                .iter()
                .any(|s| s.joints.len() > limits.max_joints)
        {
            return Err(budget());
        }
        let nodes = self.nodes.len();
        let [parts, skins, textures] = [shape.parts.len(), shape.skins.len(), shape.textures.len()];
        let beyond = |index: Option<usize>, count: usize| index.is_some_and(|i| i >= count);
        let is_wrong = self
            .nodes
            .iter()
            .any(|n| beyond(n.skin, skins) || n.primitives.iter().any(|p| *p >= parts))
            || shape
                .instances
                .iter()
                .any(|i| i.primitive >= parts || i.node >= nodes || beyond(i.skin, skins))
            || shape.skins.iter().any(|s| {
                s.joints.iter().any(|j| *j >= nodes)
                    || s.inverse_bind_matrices.len() != s.joints.len()
                    || beyond(s.skeleton, nodes)
            })
            || shape.materials.iter().any(|m| {
                let maps = [
                    m.base_texture,
                    m.normal_texture,
                    m.metallic_roughness_texture,
                    m.emissive_texture,
                    m.occlusion_texture,
                ];
                maps.into_iter().any(|t| beyond(t, textures))
            })
            || shape
                .textures
                .iter()
                .any(|t| t.image >= shape.pictures.len());
        if is_wrong {
            return Err(damaged());
        }
        let (mut vertices, mut indices) = (limits.max_vertices, limits.max_indices);
        for p in shape.parts {
            let corners: Vec<ModelVertex> = p.vertices.unpack(&mut vertices)?;
            let count = corners.len();
            // The others have to have as many rows.
            let same = |rows: Rows| (rows.count as usize == count).then_some(rows);
            let skin = match p.joints {
                Some([joints, weights]) => Some(ModelSkinWeights {
                    joints: same(joints)
                        .ok_or_else(damaged)?
                        .unpack(&mut count.clone())?,
                    weights: same(weights)
                        .ok_or_else(damaged)?
                        .unpack(&mut count.clone())?,
                }),
                None => None,
            };
            let colors = match p.colors {
                Some(colors) => Some(
                    same(colors)
                        .ok_or_else(damaged)?
                        .unpack(&mut count.clone())?,
                ),
                None => None,
            };
            let mut levels = Vec::new();
            // Each has at most two thirds of the triangles of the last.
            let mut room = limits.max_indices.saturating_mul(3);
            for (error, triangles) in p.levels {
                let indices = triangles.unpack(count, &mut room)?;
                levels.push(ModelLevel { indices, error });
            }
            if p.material >= shape.materials.len() {
                return Err(damaged());
            }
            self.primitives.push(ModelPrimitive {
                name: p.name,
                vertices: corners,
                indices: p.indices.unpack(count, &mut indices)?,
                material: p.material,
                skin,
                colors,
                levels,
            });
        }
        let mut room = limits.max_decoded_image_bytes;
        for picture in shape.pictures {
            let image: ModelImage = match picture {
                Picture::Packed(file) => PackedPicture::read(&file, room)
                    .map_err(|e| error(e.to_string()))?
                    .into(),
                Picture::Rgba(width, height, rgba) => {
                    if width as usize * height as usize * 4 != rgba.len() {
                        return Err(damaged());
                    }
                    ModelImage::new(width, height, rgba)
                }
            };
            if image.width.max(image.height) > limits.max_image_dimension {
                return Err(budget());
            }
            room = room.checked_sub(image.bytes()).ok_or_else(budget)?;
            self.images.push(image);
        }
        self.instances = shape.instances;
        self.skins = shape.skins;
        self.materials = shape.materials;
        self.textures = shape.textures;
        self.warnings = shape.warnings;
        self.missing_images = shape.missing;
        self.has_levels = shape.has_levels;
        Ok(())
    }

    /// Joins vertices that are the same, and puts triangles and vertices in
    /// the order in which graphics cards draw them fastest. It takes a while,
    /// so do it before the game ships. The model looks the same.
    pub fn optimize(&mut self, options: &OptimizeOptions) {
        for part in &mut self.primitives {
            round(part, options.position_error);
            join(part);
        }
        if let Some(levels) = &options.levels {
            self.add_levels(levels);
        }
        self.primitives.iter_mut().for_each(order);
    }
}

/// Moves corners onto a grid so fine that none moves further than `most`.
/// Corners in one place stay together.
fn round(part: &mut ModelPrimitive, most: f32) {
    if !(most > 0.0 && most.is_finite()) {
        return;
    }
    // A power of two, so that the results are short numbers.
    let step = (most * 2.0).log2().floor().exp2();
    let grid = |v: f32| {
        let on = (v / step).round() * step;
        if on.is_finite() { on + 0.0 } else { v }
    };
    for v in &mut part.vertices {
        v.position = v.position.map(grid);
    }
}

/// Keeps one of the vertices that are the same in everything.
fn join(part: &mut ModelPrimitive) {
    let mut seen = std::collections::HashMap::with_capacity(part.vertices.len());
    let mut first = Vec::new();
    let mut to = Vec::with_capacity(part.vertices.len());
    let mut row = Vec::new();
    for (i, v) in part.vertices.iter().enumerate() {
        row.clear();
        v.write(&mut row);
        if let Some(skin) = &part.skin {
            skin.joints[i].write(&mut row);
            skin.weights[i].write(&mut row);
        }
        if let Some(colors) = &part.colors {
            colors[i].write(&mut row);
        }
        let next = first.len() as u32;
        let own = *seen.entry(row.clone()).or_insert(next);
        if own == next {
            first.push(i as u32);
        }
        to.push(own);
    }
    if first.len() < part.vertices.len() {
        rearrange(part, &first, &to);
    }
}

/// Orders triangles so that their corners were used just before, and vertices
/// by when they are first used.
fn order(part: &mut ModelPrimitive) {
    let count = part.vertices.len();
    let levels = part.levels.iter_mut().map(|l| &mut l.indices);
    for indices in levels.chain([&mut part.indices]) {
        let all = indices.len();
        // One it can't sort stays as it is.
        let _ = meshoptimizer::optimize_vertex_cache_in_place(indices, all, count);
    }
    let mut to = vec![u32::MAX; count];
    let mut first = Vec::with_capacity(count);
    let levels = part.levels.iter().map(|l| &l.indices);
    for i in std::iter::once(&part.indices).chain(levels).flatten() {
        let to = &mut to[*i as usize];
        if *to == u32::MAX {
            *to = first.len() as u32;
            first.push(*i);
        }
    }
    rearrange(part, &first, &to);
}

/// Keeps the vertices `from`, in that order. `to` is where each went.
fn rearrange(part: &mut ModelPrimitive, from: &[u32], to: &[u32]) {
    fn pick<T: Copy>(rows: &mut Vec<T>, from: &[u32]) {
        *rows = from.iter().map(|i| rows[*i as usize]).collect();
    }
    pick(&mut part.vertices, from);
    if let Some(skin) = &mut part.skin {
        pick(&mut skin.joints, from);
        pick(&mut skin.weights, from);
    }
    if let Some(colors) = &mut part.colors {
        pick(colors, from);
    }
    let levels = part.levels.iter_mut().map(|l| &mut l.indices);
    for i in levels.chain([&mut part.indices]).flatten() {
        *i = to[*i as usize];
    }
}
