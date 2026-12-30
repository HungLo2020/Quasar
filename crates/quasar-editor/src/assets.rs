//! The asset browser: files under an asset root, as the paths scenes use.
use quasar_assets::MODEL_FILE;
use quasar_assets::{AssetFiles, AssetPath};
use std::path::{Path, PathBuf};

/// One asset file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetEntry {
    /// Relative path with `/` separators (how scenes reference it).
    pub path: String,
    pub bytes: u64,
    /// Whether it is a scene document (`.scene.json`), usable as a prefab.
    pub scene: bool,
}

/// How the name of a sprite sheet file ends.
pub const SHEET: &str = ".sprites.json";

/// How the name of a file with clips for `PropertyClips` ends.
pub const CLIPS: &str = ".clips.json";

/// What an asset becomes when it is added to a scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placeable {
    /// A scene (`.scene.json`): a prefab instance.
    Scene,
    /// A model (`.glb`, `.gltf`, `.model.json`): a node with a `Mesh`.
    Model,
    /// A picture (`.png`): a node with a `Sprite`.
    Picture,
    /// A sprite sheet (`.sprites.json`): a node with a `Sprite`, and an
    /// `Animation` when it has clips.
    Sheet,
    /// A tile map (`.tmj`, `.tilemap.json`): a node with a `TileMap`.
    TileMap,
    /// Sound files: a node with `Sound`.
    Sound,
    /// Particle effects (`.particles.json`): a node with `Particles`.
    Particles,
    /// A material (`.material.json`): a ball with a `Material`.
    Material,
    /// A shader (`.wgsl`, `.shader.json`): a ball with a `Material` that uses
    /// it.
    Shader,
}

impl Placeable {
    /// What the file at `path` can become, going by its extension.
    pub fn of(path: &str) -> Option<Self> {
        let path = path.to_ascii_lowercase();
        if path.ends_with(".scene.json") {
            Some(Self::Scene)
        } else if is_model(&path) {
            Some(Self::Model)
        } else if is_picture(&path) {
            Some(Self::Picture)
        } else if path.ends_with(SHEET) {
            Some(Self::Sheet)
        } else if path.ends_with(".tmj") || path.ends_with(".tilemap.json") {
            Some(Self::TileMap)
        } else if path.ends_with(".particles.json") {
            Some(Self::Particles)
        } else if is_sound(&path) {
            Some(Self::Sound)
        } else if path.ends_with(".material.json") {
            Some(Self::Material)
        } else if path.ends_with(".wgsl") || path.ends_with(".shader.json") {
            Some(Self::Shader)
        } else {
            None
        }
    }
}

/// Whether the file at `path` is a picture that this editor and its game can
/// show, going by its extension: PNG and, with the feature `pictures`, what
/// `quasar-pictures` reads.
pub fn is_picture(path: &str) -> bool {
    let Some((_, extension)) = path.rsplit_once('.') else {
        return false;
    };
    #[cfg(feature = "pictures")]
    let readable = quasar_pictures::can_read(extension);
    #[cfg(not(feature = "pictures"))]
    let readable = extension.eq_ignore_ascii_case("png");
    readable
}

/// Whether the file at `path` is a model, going by its extension.
pub fn is_model(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let known = [".glb", ".gltf", MODEL_FILE];
    known.iter().any(|k| path.ends_with(k))
}

/// The files of the model at `path` in the asset folder `root`: its shapes,
/// which are the file itself unless it is a [`MODEL_FILE`], and others whose
/// clips it shares.
fn model_files(root: &Path, path: &str) -> Result<(PathBuf, Vec<PathBuf>), String> {
    if !path.ends_with(MODEL_FILE) {
        return Ok((root.join(path), Vec::new()));
    }
    let text = std::fs::read_to_string(root.join(path)).map_err(|e| e.to_string())?;
    let about: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let model = about["model"].as_str().ok_or("it doesn't name a model")?;
    let clips = about["clips"].as_array().into_iter().flatten();
    let clips = clips.filter_map(|c| Some(root.join(c["from"].as_str()?)));
    Ok((root.join(model), clips.collect()))
}

/// When the files behind `path` in the asset folder `root` were last changed,
/// and how large they are.
pub(crate) fn stamp(root: &Path, path: &str) -> Vec<Option<(std::time::SystemTime, u64)>> {
    let about = |file: &PathBuf| {
        let about = std::fs::metadata(file).ok()?;
        Some((about.modified().ok()?, about.len()))
    };
    let (model, clips) = model_files(root, path).unwrap_or_default();
    let files = [root.join(path), model].into_iter().chain(clips);
    files.map(|file| about(&file)).collect()
}

/// Whether the file at `path` is a sound, going by its extension.
pub fn is_sound(path: &str) -> bool {
    let known = ["wav", "ogg", "mp3", "flac", "aac", "m4a"];
    let ending = path.rsplit_once('.').map_or("", |(_, ending)| ending);
    known.iter().any(|k| ending.eq_ignore_ascii_case(k))
}

/// A picture's width and height, from the start of its file.
pub fn picture_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    #[cfg(feature = "pictures")]
    if path
        .extension()
        .is_none_or(|e| !e.eq_ignore_ascii_case("png"))
    {
        let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
        return quasar_pictures::size(file).ok();
    }
    let mut head = [0; 24];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    let number = |i: usize| Some(u32::from_be_bytes(head[i..i + 4].try_into().ok()?));
    let size = (number(16)?, number(20)?);
    (head.starts_with(b"\x89PNG\r\n\x1a\n") && size.0 > 0 && size.1 > 0).then_some(size)
}

/// How many pixels the picture `path` shows at once: all of it, or a frame
/// of a sprite sheet.
pub fn shown_size(path: &Path) -> Option<(u32, u32)> {
    if !path.to_string_lossy().ends_with(SHEET) {
        return picture_size(path);
    }
    let sheet: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let side = |i: usize| u32::try_from(sheet["frame"][i].as_u64()?).ok();
    Some((side(0)?, side(1)?))
}

/// The likely size of the frames in the picture at `path`: squares as high as
/// a strip, or else the largest usual size that divides it.
/// `unit` is how many pixels the project has to a unit.
pub fn guess_frame(path: &Path, unit: Option<u32>) -> [u32; 2] {
    let Some((w, h)) = picture_size(path) else {
        return [16, 16];
    };
    let (long, short) = (w.max(h), w.min(h));
    if long > short && long % short == 0 {
        return [short, short];
    }
    // A row of figures that are one unit wide and not as high as two.
    let unit = unit.filter(|u| w > h && w.is_multiple_of(*u) && !h.is_multiple_of(*u));
    if let Some(unit) = unit {
        return [unit, h];
    }
    let usual = [64, 48, 32, 24, 16, 8];
    let fits = |s: &&u32| short > **s && w % **s == 0 && h % **s == 0;
    match usual.iter().find(fits) {
        Some(side) => [*side, *side],
        None => [w, h],
    }
}

/// How large the tiles in a picture may be: 16 pixels where that fits.
pub fn guess_tile(path: &Path) -> [u32; 2] {
    let fits = |side: &u32| {
        picture_size(path).is_some_and(|(w, h)| {
            w.min(h) > 0 && w.is_multiple_of(*side) && h.is_multiple_of(*side)
        })
    };
    let side = [16, 32, 24, 18, 8].into_iter().find(fits);
    side.map_or_else(|| guess_frame(path, None), |side| [side; 2])
}

/// How many pixels wide the tiles of the tile map at `path` are.
pub fn tile_width(path: &Path) -> Option<u32> {
    let map: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let width = map.get("tile_width").or_else(|| map.get("tilewidth"))?;
    u32::try_from(width.as_u64()?).ok().filter(|w| *w > 0)
}

/// How many layers the tile map at `path` has.
pub fn map_layers(path: &Path) -> Option<usize> {
    let map: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    map.get("layers")?.as_array().map(Vec::len)
}

/// How wide and high the tile map at `path` is, for tiles one wide.
pub fn map_shape(path: &Path) -> Option<[f32; 2]> {
    let map: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let get = |names: [&str; 2]| {
        let value = names.iter().find_map(|n| map.get(n))?.as_f64()?;
        Some(value as f32).filter(|v| *v > 0.0)
    };
    let shape = get(["tile_height", "tileheight"])? / get(["tile_width", "tilewidth"])?;
    Some([get(["width"; 2])?, get(["height"; 2])? * shape])
}

/// An animation clip in a model file.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Clip {
    /// What `Animation.clip` calls it; empty for one without a name.
    pub name: String,
    pub seconds: f64,
}

/// The triangles of the model at `path` in `files` (see [`is_model`]), as they stand
/// before any animation. Only shapes are read, no pictures.
pub fn model_triangles(files: &AssetFiles, path: &str) -> Result<Vec<[[f32; 3]; 3]>, String> {
    use crate::xform::{Xform, read_n};
    use serde_json::Value;
    type Matrix = [f32; 16];
    let bad = || "a broken glTF model".to_owned();
    let of = |e: quasar_assets::AssetError| e.message().to_owned();
    let mut path = path;
    let named: serde_json::Value;
    if path.ends_with(MODEL_FILE) {
        named = serde_json::from_slice(&files.read(path).map_err(of)?).map_err(|_| bad())?;
        path = named["model"].as_str().ok_or_else(bad)?;
    }
    let file = files.read(path).map_err(of)?;
    let model = gltf_json(&file[..])?;
    let list = |name: &str| model[name].as_array().cloned().unwrap_or_default();
    let number = |v: &Value| v.as_u64().and_then(|v| usize::try_from(v).ok());
    let mut buffers = Vec::new();
    for buffer in list("buffers") {
        buffers.push(match buffer["uri"].as_str() {
            // The second part of a `.glb`.
            None => {
                let length = file.get(12..16).ok_or_else(bad)?;
                let length = u32::from_le_bytes(length.try_into().expect("four")) as usize;
                file.get(length + 28..).ok_or_else(bad)?.to_vec()
            }
            Some(uri) => match uri.split_once(";base64,") {
                Some((_, data)) => base64(data).ok_or_else(bad)?,
                None => {
                    let path = AssetPath::parse(path).map_err(of)?;
                    let uri = percent_encoding::percent_decode_str(uri).decode_utf8();
                    let part = path.resolve_relative(&uri.map_err(|_| bad())?);
                    let part = part.map_err(of)?;
                    let read = files.read(part.as_str());
                    read.map_err(|e| format!("{part}: {}", e.message()))?
                }
            },
        });
    }
    let (views, accessors) = (list("bufferViews"), list("accessors"));
    // The bytes of each element of an accessor.
    let elements = |accessor: &Value, size: usize| -> Option<Vec<&[u8]>> {
        let view = views.get(number(&accessor["bufferView"])?)?;
        let start =
            number(&view["byteOffset"]).unwrap_or(0) + number(&accessor["byteOffset"]).unwrap_or(0);
        let stride = number(&view["byteStride"]).unwrap_or(size);
        let bytes = buffers.get(number(&view["buffer"])?)?.get(start..)?;
        (0..number(&accessor["count"])?)
            .map(|i| bytes.get(i.checked_mul(stride)?..)?.get(..size))
            .collect()
    };
    let primitive = |primitive: &Value| -> Option<Vec<[[f32; 3]; 3]>> {
        if primitive["mode"].as_u64().is_some_and(|mode| mode != 4) {
            return Some(Vec::new());
        }
        let points = accessors.get(number(&primitive["attributes"]["POSITION"])?)?;
        let points: Vec<[f32; 3]> = elements(points, 12)?
            .into_iter()
            .map(|b| [0, 4, 8].map(|i| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])))
            .collect();
        let order: Vec<usize> = match number(&primitive["indices"]) {
            None => (0..points.len()).collect(),
            Some(indices) => {
                let indices = accessors.get(indices)?;
                let size = match indices["componentType"].as_u64()? {
                    5121 => 1,
                    5123 => 2,
                    _ => 4,
                };
                let whole = |b: &[u8]| b.iter().rev().fold(0, |n, b| n << 8 | usize::from(*b));
                elements(indices, size)?.into_iter().map(whole).collect()
            }
        };
        order
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| Some([*points.get(t[0])?, *points.get(t[1])?, *points.get(t[2])?]))
            .collect()
    };
    let nodes = list("nodes");
    let local = |node: &Value| -> Matrix {
        if node["matrix"].is_array() {
            return read_n(node.get("matrix"), [0.0; 16]);
        }
        let place = Xform {
            translation: read_n(node.get("translation"), [0.0; 3]),
            rotation: read_n(node.get("rotation"), [0.0, 0.0, 0.0, 1.0]),
            scale: read_n(node.get("scale"), [1.0; 3]),
        };
        let origin = place.translation;
        let mut out = [0.0; 16];
        for (i, axis) in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
            .into_iter()
            .enumerate()
        {
            out[i * 4..i * 4 + 3].copy_from_slice(&crate::xform::sub(place.apply(axis), origin));
        }
        out[12..15].copy_from_slice(&origin);
        out[15] = 1.0;
        out
    };
    let times = |a: &Matrix, b: &Matrix| -> Matrix {
        std::array::from_fn(|i| (0..4).map(|k| a[k * 4 + i % 4] * b[i / 4 * 4 + k]).sum())
    };
    let scene = &model["scenes"][number(&model["scene"]).unwrap_or(0)]["nodes"];
    let start: Vec<usize> = match scene.as_array() {
        Some(roots) => roots.iter().filter_map(number).collect(),
        None => (0..nodes.len()).collect(),
    };
    let identity: Matrix = std::array::from_fn(|i| if i % 5 == 0 { 1.0 } else { 0.0 });
    let mut waiting: Vec<(usize, Matrix, usize)> =
        start.into_iter().map(|n| (n, identity, 0)).collect();
    let mut out = Vec::new();
    while let Some((index, parent, depth)) = waiting.pop() {
        // Deeper than that is a node inside itself.
        let node = nodes.get(index).filter(|_| depth <= nodes.len());
        let node = node.ok_or_else(bad)?;
        let place = times(&parent, &local(node));
        for child in node["children"].as_array().into_iter().flatten() {
            waiting.push((number(child).ok_or_else(bad)?, place, depth + 1));
        }
        let Some(mesh) = number(&node["mesh"]) else {
            continue;
        };
        let parts = &model["meshes"][mesh]["primitives"];
        for part in parts.as_array().into_iter().flatten() {
            for triangle in primitive(part).ok_or_else(bad)? {
                out.push(triangle.map(|p| {
                    std::array::from_fn(|i| {
                        (0..3).map(|k| place[k * 4 + i] * p[k]).sum::<f32>() + place[12 + i]
                    })
                }));
            }
        }
    }
    Ok(out)
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0_u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        held = held << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    Some(out)
}

/// The JSON of a glTF model: all of a `.gltf`, the first part of a `.glb`.
fn gltf_json(mut file: impl std::io::Read) -> Result<serde_json::Value, String> {
    use std::io::Read as _;
    let mut json = Vec::new();
    let mut read = |most: u64, json: &mut Vec<u8>| {
        let read = (&mut file).take(most).read_to_end(json);
        read.map_err(|e| e.to_string())
    };
    read(20, &mut json)?;
    let mut most = u64::MAX;
    if json.starts_with(b"glTF") {
        if json.get(16..) != Some(b"JSON") {
            return Err("not a glTF 2.0 file".into());
        }
        most = u32::from_le_bytes([json[12], json[13], json[14], json[15]]).into();
        json.clear();
    }
    read(most, &mut json)?;
    serde_json::from_slice(&json).map_err(|e| format!("not a glTF model: {e}"))
}

/// A sprite sheet file.
#[cfg(feature = "tools")]
pub fn sheet(path: &Path) -> Result<quasar_components::SpriteSheet, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| format!("not a sprite sheet: {e}"))
}

/// A sheet as its file has it: only what differs from the defaults, a clip
/// to a line.
#[cfg(feature = "tools")]
pub fn sheet_text(sheet: &quasar_components::SpriteSheet) -> String {
    use serde_json::json;
    let default = quasar_components::SpriteClip::default();
    let list = |parts: Vec<String>| format!("[{}]", parts.join(", "));
    // As written by hand: 0.1, and not 0.10000000149011612.
    let number = |n: &f32| {
        if n.fract() == 0.0 && n.abs() < 1e9 {
            format!("{n:.0}")
        } else {
            n.to_string()
        }
    };
    let mut fields = vec![format!("\"image\": {}", json!(sheet.image))];
    if sheet.areas.is_empty() || sheet.frame != [0, 0] {
        let [w, h] = sheet.frame;
        fields.push(format!("\"frame\": [{w}, {h}]"));
    }
    for (name, value) in [
        ("margin", sheet.margin),
        ("spacing", sheet.spacing),
        ("columns", sheet.columns),
        ("count", sheet.count),
    ] {
        if value > 0 {
            fields.push(format!("\"{name}\": {value}"));
        }
    }
    if !sheet.areas.is_empty() {
        let areas: Vec<String> = (sheet.areas.iter())
            .map(|[x, y, w, h]| format!("    [{x}, {y}, {w}, {h}]"))
            .collect();
        fields.push(format!("\"areas\": [\n{}\n  ]", areas.join(",\n")));
    }
    let clips: Vec<String> = (sheet.clips.iter())
        .map(|(name, clip)| {
            let frames = clip.frames.iter().map(u32::to_string).collect();
            let mut parts = vec![format!("\"frames\": {}", list(frames))];
            if clip.fps != default.fps {
                parts.push(format!("\"fps\": {}", number(&clip.fps)));
            }
            if !clip.times.is_empty() {
                let times = clip.times.iter().map(number).collect();
                parts.push(format!("\"times\": {}", list(times)));
            }
            if !clip.events.is_empty() {
                let events: Vec<String> = (clip.events.iter())
                    .map(|(at, event)| format!("\"{at}\": {}", json!(event)))
                    .collect();
                parts.push(format!("\"events\": {{ {} }}", events.join(", ")));
            }
            format!("    {}: {{ {} }}", json!(name), parts.join(", "))
        })
        .collect();
    if !clips.is_empty() {
        fields.push(format!("\"clips\": {{\n{}\n  }}", clips.join(",\n")));
    }
    format!("{{\n  {}\n}}\n", fields.join(",\n  "))
}

/// Writes a sheet of all frames of the picture `path` in `root` beside it.
/// Returns the sheet's path and how many frames it has.
#[cfg(feature = "tools")]
pub fn make_sheet(
    root: &Path,
    path: &str,
    frame: [u32; 2],
    margin: u32,
    spacing: u32,
) -> Result<(String, u32), String> {
    use quasar_components::{SpriteClip, SpriteSheet};
    let (width, height) =
        picture_size(&root.join(path)).ok_or_else(|| format!("{path}: not a picture"))?;
    let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
    let file = format!("{stem}{SHEET}");
    if root.join(&file).exists() {
        return Err(format!("{file} is there already"));
    }
    let mut sheet = SpriteSheet {
        image: path.to_owned(),
        frame,
        margin,
        spacing,
        ..Default::default()
    };
    sheet.fit([width, height])?;
    let count = sheet.count;
    sheet.clips = vec![(
        "all".to_owned(),
        SpriteClip {
            frames: (0..count).collect(),
            ..Default::default()
        },
    )];
    let written = SpriteSheet {
        columns: 0,
        count: 0,
        ..sheet
    };
    let json = sheet_text(&written);
    crate::docs::save(&root.join(&file), json.as_bytes())?;
    Ok((file, count))
}

/// The animation clips in the model (see [`is_model`]), sprite sheet
/// (`.sprites.json`) or file of clips (`.clips.json`) at `path` in the asset folder `root`, in the file's
/// order.
pub fn clips(root: &Path, path: &str) -> Result<Vec<Clip>, String> {
    #[cfg(feature = "tools")]
    if path.ends_with(SHEET) {
        let clip = |(name, clip): (String, quasar_components::SpriteClip)| Clip {
            name,
            seconds: clip.duration().into(),
        };
        return Ok(sheet(&root.join(path))?
            .clips
            .into_iter()
            .map(clip)
            .collect());
    }
    if path.ends_with(CLIPS) {
        let text = std::fs::read_to_string(root.join(path)).map_err(|e| e.to_string())?;
        let set = serde_json::from_str::<serde_json::Map<_, _>>(&text);
        let set = set.map_err(|e| format!("not a file of clips: {e}"))?;
        let clip = |(name, clip): (String, serde_json::Value)| {
            let tracks = clip["tracks"].as_object().into_iter().flatten();
            let last =
                |(_, track): (_, &serde_json::Value)| track["keys"].as_array()?.last()?[0].as_f64();
            let end = tracks.filter_map(last).fold(0.0, f64::max);
            Clip {
                name,
                seconds: clip["duration"].as_f64().unwrap_or(end),
            }
        };
        return Ok(set.into_iter().map(clip).collect());
    }
    let (model, shared) = model_files(root, path)?;
    let mut clips = clips_in(&model)?;
    for file in shared {
        for clip in clips_in(&file)? {
            if !clips.iter().any(|c| c.name == clip.name) {
                clips.push(clip);
            }
        }
    }
    Ok(clips)
}

fn clips_in(path: &Path) -> Result<Vec<Clip>, String> {
    let model = gltf_json(std::fs::File::open(path).map_err(|e| e.to_string())?)?;
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    let clip = |clip: &serde_json::Value| {
        let end = |sampler: &serde_json::Value| {
            let times = usize::try_from(sampler["input"].as_u64()?).ok()?;
            model["accessors"][times]["max"][0].as_f64()
        };
        Clip {
            name: clip["name"].as_str().unwrap_or_default().to_owned(),
            seconds: (list(&clip["samplers"]).iter())
                .filter_map(end)
                .fold(0.0, f64::max),
        }
    };
    Ok(list(&model["animations"]).iter().map(clip).collect())
}

/// The names of the bones in the model at `path` in the asset folder `root`,
/// sorted. A model without a skeleton has the names of all its nodes.
pub fn bones(root: &Path, path: &str) -> Result<Vec<String>, String> {
    let (model, _) = model_files(root, path)?;
    let model = gltf_json(std::fs::File::open(model).map_err(|e| e.to_string())?)?;
    let list = |v: &serde_json::Value| v.as_array().cloned().unwrap_or_default();
    let nodes = list(&model["nodes"]);
    let joints = |skin: &serde_json::Value| list(&skin["joints"]);
    let index = |v: &serde_json::Value| usize::try_from(v.as_u64()?).ok();
    let mut bones: Vec<_> = list(&model["skins"]).iter().flat_map(joints).collect();
    if bones.is_empty() {
        bones = (0..nodes.len()).map(serde_json::Value::from).collect();
    }
    let name = |bone| Some(nodes.get(index(bone)?)?["name"].as_str()?.to_owned());
    let mut names: Vec<String> = bones.iter().filter_map(name).collect();
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

/// Lists the files under an asset root (hidden files and folders skipped),
/// sorted by path, optionally filtered by a substring.
#[derive(Clone, Debug)]
pub struct AssetBrowser {
    root: PathBuf,
    entries: Vec<AssetEntry>,
}

impl AssetBrowser {
    /// Scans `root` (a missing root lists nothing).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let mut browser = Self {
            root: root.into(),
            entries: Vec::new(),
        };
        browser.refresh();
        browser
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Scans the root again.
    pub fn refresh(&mut self) {
        fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<AssetEntry>) {
            let Ok(read) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in read.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                if meta.is_dir() {
                    if depth < 16 {
                        walk(root, &path, depth + 1, out);
                    }
                } else if let Ok(rel) = path.strip_prefix(root) {
                    let rel = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    out.push(AssetEntry {
                        scene: rel.ends_with(".scene.json"),
                        path: rel,
                        bytes: meta.len(),
                    });
                }
            }
        }
        self.entries.clear();
        let root = self.root.clone();
        walk(&root, &root, 0, &mut self.entries);
        self.entries.sort_by(|a, b| a.path.cmp(&b.path));
    }

    /// Every asset, sorted by path.
    pub fn entries(&self) -> &[AssetEntry] {
        &self.entries
    }

    /// Assets whose path contains `filter` (case-insensitive).
    pub fn filtered(&self, filter: &str) -> Vec<&AssetEntry> {
        let filter = quasar_ui::search::Search::new(filter);
        self.entries
            .iter()
            .filter(|e| filter.matches(&e.path))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(triangles: &[[[f32; 3]; 3]]) -> ([f32; 3], [f32; 3]) {
        crate::shapes::extent(triangles.iter().flatten().copied()).unwrap()
    }

    #[test]
    fn models_are_read_as_triangles() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        // A binary model, against what the file says of itself.
        let kit = root.join("examples/nightwatch/assets/survival-kit");
        let model = gltf_json(std::fs::File::open(kit.join("barrel.glb")).unwrap()).unwrap();
        let triangles = model_triangles(&AssetFiles::folder(&kit), "barrel.glb").unwrap();
        let indices: u64 = model["meshes"][0]["primitives"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["indices"].as_u64().unwrap() as usize)
            .map(|i| model["accessors"][i]["count"].as_u64().unwrap())
            .sum();
        assert_eq!(triangles.len() as u64, indices / 3);
        let (low, high) = span(&triangles);
        assert!(low[1].abs() < 0.01 && high[1] > 0.1, "{low:?} {high:?}");
        // One in text, with its data inside.
        let files = AssetFiles::folder(&root);
        let bar = "crates/quasar-assets/tests/fixtures/skinned_bar.gltf";
        let (low, high) = span(&model_triangles(&files, bar).unwrap());
        assert_eq!(bones(&root, bar).unwrap(), ["root", "tip"]);
        // A model file has the shapes and bones of its model.
        let dir = tempfile::tempdir().unwrap();
        let door = r#"{"open": {"tracks": {"Light.range": {"keys": [[0, 1], [2, 5]]}}},
            "shut": {"duration": 0.5, "tracks": {}}}"#;
        std::fs::write(dir.path().join("door.clips.json"), door).unwrap();
        let door = clips(dir.path(), "door.clips.json").unwrap();
        let door: Vec<_> = door.iter().map(|c| (c.name.as_str(), c.seconds)).collect();
        assert_eq!(door, [("open", 2.0), ("shut", 0.5)]);
        std::fs::copy(root.join(bar), dir.path().join("bar.gltf")).unwrap();
        let about = r#"{"model": "bar.gltf", "clips": [{"from": "bar.gltf"}]}"#;
        let file = "a.model.json";
        std::fs::write(dir.path().join(file), about).unwrap();
        assert_eq!(Placeable::of(file), Some(Placeable::Model));
        assert_eq!(bones(dir.path(), file).unwrap(), ["root", "tip"]);
        assert_eq!(clips(dir.path(), file), clips(dir.path(), "bar.gltf"));
        assert!(!clips(dir.path(), file).unwrap().is_empty());
        assert!(model_triangles(&AssetFiles::folder(dir.path()), file).is_ok());
        assert!(high[1] - low[1] > 0.5, "{low:?} {high:?}");
        assert!(model_triangles(&files, "README.md").is_err());
    }

    #[test]
    fn a_model_finds_its_data_under_any_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let points = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let points: Vec<u8> = points.iter().flat_map(|v| v.to_le_bytes()).collect();
        std::fs::write(dir.path().join("Bär 1.bin"), points).unwrap();
        let model = serde_json::json!({
            "asset": {"version": "2.0"},
            "buffers": [{"uri": "B%C3%A4r%201.bin", "byteLength": 36}],
            "bufferViews": [{"buffer": 0, "byteLength": 36}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3"}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "nodes": [{"mesh": 0}],
        });
        std::fs::write(dir.path().join("a.gltf"), model.to_string()).unwrap();
        let files = AssetFiles::folder(dir.path());
        assert_eq!(model_triangles(&files, "a.gltf").unwrap().len(), 1);
    }
}
