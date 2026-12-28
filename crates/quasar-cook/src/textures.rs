//! Pictures of materials, packed for graphics cards.
use crate::{Job, Processor, Target};
use quasar_assets::model::{MipColor, ModelImage};
use quasar_assets::{AssetFiles, AssetPath};
use quasar_pictures::{PackedFormat, PackedPicture};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use texture_compressor as compressor;

/// What a picture is for.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureUse {
    /// What the materials and models say that use it. A picture that none of
    /// them uses isn't changed.
    #[default]
    Auto,
    /// Colors as pictures have them.
    Color,
    /// A normal map.
    Bumps,
    /// Plain numbers, such as how rough and how metallic something is.
    Numbers,
}

/// How pixels are packed.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Packing {
    /// `bc5` for bumps and `bc7` for all else.
    #[default]
    Auto,
    /// Not at all, only with the smaller copies made.
    None,
    /// Colors in half the space of `bc7`, with visible steps in gradients.
    /// Pixels are clear or solid.
    Bc1,
    /// Red alone, in half the space of `bc7`.
    Bc4,
    /// Red and green alone.
    Bc5,
    /// Colors and opacity, close to the original.
    Bc7,
}

/// How long the packer looks for a better result.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Fast,
    #[default]
    Balanced,
    Best,
}

/// The settings of [`Textures`], in a rule under `texture`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct TextureSettings {
    pub r#use: TextureUse,
    pub packing: Packing,
    pub effort: Effort,
    /// Make smaller copies for far away.
    pub smaller_copies: bool,
    /// Halve a larger picture until no side is longer than this. 0 is no
    /// limit.
    pub largest_side: u32,
}

impl Default for TextureSettings {
    fn default() -> Self {
        Self {
            r#use: TextureUse::Auto,
            packing: Packing::Auto,
            effort: Effort::Balanced,
            smaller_copies: true,
            largest_side: 0,
        }
    }
}

/// The most memory that the pixels of one picture may take.
const MOST: usize = 1024 * 1024 * 1024;

fn color_of(is_for: TextureUse) -> MipColor {
    match is_for {
        TextureUse::Bumps => MipColor::Normal,
        TextureUse::Numbers => MipColor::Linear,
        TextureUse::Auto | TextureUse::Color => MipColor::Srgb,
    }
}

/// Makes the smaller copies of a picture and packs all of them. A picture
/// whose sides aren't multiples of 4 stays unpacked, because graphics cards
/// want whole blocks; the second result says so.
pub fn pack(
    image: &ModelImage,
    settings: &TextureSettings,
    target: Target,
) -> Result<(PackedPicture, Option<String>), String> {
    let mut levels = image
        .mip_chain(color_of(settings.r#use), true, MOST)
        .map_err(|e| e.message().to_owned())?;
    let is_large =
        |l: &ModelImage| settings.largest_side > 0 && l.width.max(l.height) > settings.largest_side;
    let large = levels.iter().take_while(|l| is_large(l)).count();
    levels.drain(..large.min(levels.len() - 1));
    if !settings.smaller_copies {
        levels.truncate(1);
    }
    let size = (levels[0].width, levels[0].height);
    let colors = matches!(settings.r#use, TextureUse::Auto | TextureUse::Color);
    let wanted = match (settings.packing, settings.r#use) {
        (Packing::Auto, TextureUse::Bumps) | (Packing::Bc5, _) => PackedFormat::Bc5,
        (Packing::Auto | Packing::Bc7, _) => PackedFormat::Bc7,
        (Packing::Bc1, _) => PackedFormat::Bc1,
        (Packing::Bc4, _) => PackedFormat::Bc4,
        (Packing::None, _) => PackedFormat::Rgba8,
    };
    let whole = size.0 % 4 == 0 && size.1 % 4 == 0;
    let packs = wanted != PackedFormat::Rgba8 && target == Target::Desktop;
    let note = (packs && !whole).then(|| {
        let (w, h) = size;
        format!("{w} by {h} pixels stay unpacked: only multiples of 4 can be packed")
    });
    let format = if packs && whole {
        wanted
    } else {
        PackedFormat::Rgba8
    };
    let packed: Result<Vec<_>, String> = levels
        .iter()
        .map(|level| blocks(level, format, settings.effort))
        .collect();
    let colors = colors && !matches!(format, PackedFormat::Bc4 | PackedFormat::Bc5);
    let packed = PackedPicture::new(size, format, colors, packed?).map_err(|e| e.to_string())?;
    Ok((packed, note))
}

fn blocks(level: &ModelImage, format: PackedFormat, effort: Effort) -> Result<Vec<u8>, String> {
    let rgba = level.rgba();
    let (width, height) = (level.width, level.height);
    let effort = match effort {
        Effort::Fast => compressor::Effort::Fast,
        Effort::Balanced => compressor::Effort::Balanced,
        Effort::Best => compressor::Effort::Quality,
    };
    // The packer wants to be given only the numbers that it packs.
    let few = |count: usize| -> Vec<u8> {
        let pixels = rgba.as_chunks::<4>().0;
        pixels.iter().flat_map(|p| &p[..count]).copied().collect()
    };
    let row = width as usize;
    let (own, format, count) = match format {
        PackedFormat::Rgba8 => return Ok(rgba.into_owned()),
        PackedFormat::Bc1 => (None, compressor::Format::Bc1, 4),
        PackedFormat::Bc3 => (None, compressor::Format::Bc3, 4),
        PackedFormat::Bc7 => (None, compressor::Format::Bc7, 4),
        PackedFormat::Bc4 => (Some(few(1)), compressor::Format::Bc4, 1),
        PackedFormat::Bc5 => (Some(few(2)), compressor::Format::Bc5, 2),
    };
    let bytes = own.as_deref().unwrap_or(&rgba);
    let view = match count {
        1 => compressor::ImageView::r8(bytes, width, height, row),
        2 => compressor::ImageView::rg8(bytes, width, height, row * 2),
        _ => compressor::ImageView::rgba8(bytes, width, height, row * 4),
    };
    let wrong = |e: compressor::Error| e.to_string();
    let settings = compressor::Settings::new(format, effort);
    compressor::encode(view.map_err(wrong)?, &settings).map_err(wrong)
}

/// Makes KTX2 pictures of those that materials and models use. The rest, such
/// as sprites, tiles and pictures of menus, stays as it is unless a rule says
/// what it is used for.
pub struct Textures;

impl Processor for Textures {
    type Settings = TextureSettings;
    const NAME: &'static str = "texture";
    const VERSION: u32 = 1;

    fn takes(&self, path: &AssetPath) -> bool {
        let name = path.as_str().rsplit('.').next().unwrap_or_default();
        ["png", "jpg", "jpeg"]
            .iter()
            .any(|e| e.eq_ignore_ascii_case(name))
    }

    fn look_around(&self, files: &AssetFiles, others: &[String]) -> BTreeMap<String, String> {
        let mut uses = Uses::default();
        for path in files.list("", true).unwrap_or_default() {
            let path = path.as_str();
            if path.ends_with(".gltf") {
                uses.model(path, &files.read_text(path).unwrap_or_default());
            } else if path.ends_with(".json") {
                uses.json(&files.read_text(path).unwrap_or_default());
            }
        }
        others.iter().for_each(|text| uses.json(text));
        uses.found
    }

    fn process(&self, job: &mut Job<'_>, settings: &TextureSettings) -> Result<(), String> {
        let mut settings = settings.clone();
        if settings.r#use == TextureUse::Auto {
            settings.r#use = match job.hint() {
                Some("color") => TextureUse::Color,
                Some("bumps") => TextureUse::Bumps,
                Some("numbers") => TextureUse::Numbers,
                Some(other) => {
                    job.note(format!("stays as it is: {other}"));
                    job.keep();
                    return Ok(());
                }
                None => {
                    job.keep();
                    return Ok(());
                }
            };
        }
        let read = quasar_pictures::decode(job.source(), MOST as u64).map_err(|e| e.to_string())?;
        let image = ModelImage::new(read.width, read.height, read.rgba);
        let (packed, note) = pack(&image, &settings, job.target())?;
        if let Some(note) = note {
            job.note(note);
        }
        job.put(packed.write());
        Ok(())
    }
}

/// Which material wants what of a picture.
#[derive(Default)]
struct Uses {
    found: BTreeMap<String, String>,
}

impl Uses {
    fn add(&mut self, path: &str, what: &str) {
        if path.is_empty() {
            return;
        }
        let old = self.found.entry(path.to_owned());
        let now = old.or_insert_with(|| what.to_owned());
        if now != what {
            // The engine mixes parts of several pictures itself.
            *now = "materials use it in different ways".to_owned();
        }
    }

    /// Finds what looks like a material or a mesh, wherever it is.
    fn json(&mut self, text: &str) {
        if let Ok(value) = serde_json::from_str(text) {
            self.value(&value, false);
        }
    }

    fn value(&mut self, value: &Value, is_mesh: bool) {
        let all = match value {
            Value::Array(all) => {
                all.iter().for_each(|v| self.value(v, false));
                return;
            }
            Value::Object(all) => all,
            _ => return,
        };
        let text = |key: &str| all.get(key).and_then(Value::as_str).unwrap_or_default();
        let maps = ["occlusion_map", "roughness_map", "metal_map"].map(text);
        let is_material = [
            "normal_map",
            "roughness",
            "metal",
            "glow_map",
            "shader",
            "tiles",
        ];
        let is_material = is_material.iter().any(|key| all.contains_key(*key))
            || maps.iter().any(|m| !m.is_empty());
        self.add(text("normal_map"), "bumps");
        self.add(text("glow_map"), "color");
        if is_mesh || is_material {
            self.add(text("texture"), "color");
        }
        for map in maps {
            // One picture for all three is read as it is.
            let what = if maps == [map; 3] {
                "numbers"
            } else {
                "the engine joins it with others: put openness, roughness and metal into one picture"
            };
            self.add(map, what);
        }
        if let Some(Value::Object(parameters)) = all.get("parameters").filter(|_| is_material) {
            let pictures = parameters.values().filter_map(Value::as_str);
            for path in pictures.filter(|p| Textures.takes_text(p)) {
                self.add(path, "color");
            }
        }
        for (key, value) in all {
            self.value(value, key.eq_ignore_ascii_case("mesh"));
        }
    }

    /// The pictures beside a glTF file.
    fn model(&mut self, path: &str, text: &str) {
        let Ok(file) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let Ok(path) = AssetPath::parse(path) else {
            return;
        };
        let mut found = Vec::new();
        for material in file["materials"].as_array().into_iter().flatten() {
            let metal = &material["pbrMetallicRoughness"];
            found.push((&metal["baseColorTexture"], "color"));
            found.push((&material["emissiveTexture"], "color"));
            found.push((&material["normalTexture"], "bumps"));
            found.push((&metal["metallicRoughnessTexture"], "numbers"));
            found.push((&material["occlusionTexture"], "numbers"));
        }
        for (texture, what) in found {
            let index = |value: &Value| value.as_u64().map(|v| v as usize);
            let image =
                index(&texture["index"]).and_then(|t| index(&file["textures"][t]["source"]));
            let uri = image.and_then(|i| file["images"][i]["uri"].as_str());
            // Those in the file itself are its own.
            if let Some(uri) = uri.filter(|uri| !uri.starts_with("data:"))
                && let Ok(picture) = path.resolve_relative(&plain(uri))
            {
                self.add(picture.as_str(), what);
            }
        }
    }
}

impl Textures {
    fn takes_text(&self, path: &str) -> bool {
        AssetPath::parse(path).is_ok_and(|path| Processor::takes(self, &path))
    }
}

/// An address without its `%20`s.
fn plain(uri: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = uri.bytes();
    while let Some(byte) = bytes.next() {
        let code = (byte == b'%').then(|| {
            let text = [bytes.next()?, bytes.next()?];
            u8::from_str_radix(std::str::from_utf8(&text).ok()?, 16).ok()
        });
        out.push(code.flatten().unwrap_or(byte));
    }
    String::from_utf8_lossy(&out).into_owned()
}
