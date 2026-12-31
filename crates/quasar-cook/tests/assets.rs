//! What the cooker makes of pictures, models and shaders.
use quasar_assets::AssetFiles;
use quasar_assets::model::{Model3D, ModelImage};
use quasar_cook::*;
use quasar_pictures::{PackedFormat, PackedPicture};
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

fn png(size: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(size, size, |x, y| image::Rgba(pixel(x, y)));
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

struct Project(TempDir);

impl Project {
    fn new() -> Self {
        let project = Self(tempfile::tempdir().unwrap());
        fs::create_dir(project.path("assets")).unwrap();
        project
    }
    fn path(&self, path: &str) -> PathBuf {
        self.0.path().join(path)
    }
    fn put(&self, path: &str, content: impl AsRef<[u8]>) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    fn cook(&self) -> CookReport {
        let settings = CookSettings::load(self.0.path()).unwrap();
        Cooker::new()
            .cook(&settings, &CookOptions::default())
            .unwrap()
    }
    fn picture(&self, path: &str) -> Option<PackedPicture> {
        let file = fs::read(self.path("cooked").join(path)).unwrap();
        let is_packed = PackedPicture::is(&file);
        is_packed.then(|| PackedPicture::read(&file, 1 << 30).unwrap())
    }
}

#[test]
fn pictures_are_packed_for_what_they_are_used_for() {
    let project = Project::new();
    let colors = png(64, |x, y| [x as u8 * 4, y as u8 * 4, 90, 255]);
    let bumps = png(64, |x, _| [100 + x as u8, 128, 240, 255]);
    let numbers = png(64, |x, y| [255, x as u8 * 4, y as u8 * 4, 255]);
    for (name, picture) in [
        ("color", &colors),
        ("bumps", &bumps),
        ("numbers", &numbers),
        ("rough", &numbers),
        ("sprite", &colors),
        ("both", &colors),
        ("in_scene", &colors),
    ] {
        project.put(&format!("assets/{name}.png"), picture);
    }
    project.put("assets/odd.png", png(63, |x, _| [x as u8, 0, 0, 255]));
    project.put(
        "assets/wall.material.json",
        r#"{"texture": "color.png", "normal_map": "bumps.png", "occlusion_map": "numbers.png",
            "roughness_map": "numbers.png", "metal_map": "numbers.png"}"#,
    );
    project.put(
        "assets/floor.material.json",
        r#"{"texture": "odd.png", "normal_map": "both.png", "roughness_map": "rough.png",
            "glow_map": "both.png"}"#,
    );
    project.put(
        "scenes/a.scene.json",
        r#"{"entities": [{"Mesh": {"texture": "in_scene.png"}}, {"Sprite": {"texture": "sprite.png"}}]}"#,
    );
    let report = project.cook();
    assert_eq!(report.failed().count(), 0, "{:?}", report.files);

    let color = project.picture("color.png").unwrap();
    assert_eq!(
        (color.format(), color.is_colors()),
        (PackedFormat::Bc7, true)
    );
    assert_eq!(color.levels().len(), 7);
    let near = |a: &[u8], b: [u8; 4], by: i16| {
        a.iter()
            .zip(b)
            .all(|(a, b)| (i16::from(*a) - i16::from(b)).abs() <= by)
    };
    let pixels = color.unpack(0);
    let at = |x: usize, y: usize| &pixels.rgba[(y * 64 + x) * 4..][..4];
    assert!(near(at(10, 50), [40, 200, 90, 255], 6), "{:?}", at(10, 50));
    let bumps = project.picture("bumps.png").unwrap();
    assert_eq!(
        (bumps.format(), bumps.is_colors()),
        (PackedFormat::Bc5, false)
    );
    let numbers = project.picture("numbers.png").unwrap();
    assert_eq!(
        (numbers.format(), numbers.is_colors()),
        (PackedFormat::Bc7, false)
    );
    let scene = project.picture("in_scene.png").unwrap();
    assert_eq!(scene.format(), PackedFormat::Bc7);
    // Not a multiple of 4.
    let odd = project.picture("odd.png").unwrap();
    assert_eq!((odd.format(), odd.width()), (PackedFormat::Rgba8, 63));
    for same in ["sprite.png", "both.png", "rough.png"] {
        assert!(project.picture(same).is_none(), "{same}");
    }
    let notes = |name: &str| {
        let file = report.files.iter().find(|f| f.path == name).unwrap();
        file.notes.join("; ")
    };
    assert!(notes("odd.png").contains("multiples of 4"));
    assert!(notes("both.png").contains("different ways"));

    // A rule wins over what the materials say.
    project.put(
        "cook.toml",
        r#"
        [[rule]]
        files = "sprite.png"
        texture = { use = "color", packing = "bc1", smaller_copies = false }
        [[rule]]
        files = "color.png"
        texture.largest_side = 16
        "#,
    );
    project.cook();
    let sprite = project.picture("sprite.png").unwrap();
    assert_eq!(
        (sprite.format(), sprite.levels().len()),
        (PackedFormat::Bc1, 1)
    );
    assert_eq!(project.picture("color.png").unwrap().width(), 16);
    // For cards that can't read packed ones.
    project.put("cook.toml", "target = \"any\"");
    project.cook();
    assert_eq!(
        project.picture("color.png").unwrap().format(),
        PackedFormat::Rgba8
    );
}

#[test]
fn clear_pixels_stay_clear() {
    let project = Project::new();
    project.put(
        "assets/leaf.png",
        png(16, |x, _| [40, 160, 60, if x < 8 { 0 } else { 255 }]),
    );
    project.put(
        "assets/leaf.material.json",
        r#"{"texture": "leaf.png", "roughness": 1.0}"#,
    );
    project.cook();
    let leaf = project.picture("leaf.png").unwrap().unpack(0);
    assert!(
        leaf.rgba
            .chunks(4)
            .enumerate()
            .all(|(n, p)| (p[3] > 128) == (n % 16 >= 8))
    );
}

fn triangles(model: &Model3D) -> usize {
    let count = |p: &quasar_assets::model::ModelPrimitive| p.indices.len() / 3;
    model.primitives.iter().map(count).sum()
}

/// A model of the courtyard, with bones and clips.
fn courtyard(path: &str) -> Vec<u8> {
    let folder = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/courtyard/assets/"
    );
    fs::read(format!("{folder}{path}")).unwrap()
}

#[test]
fn a_cooked_model_is_the_same_model() {
    let project = Project::new();
    project.put("assets/hero.glb", courtyard("figures/hero.glb"));
    project.put("assets/takes.glb", courtyard("figures/takes.glb"));
    let report = project.cook();
    assert_eq!(report.failed().count(), 0, "{:?}", report.files);
    let read = |folder: &str| {
        let files = AssetFiles::folder(project.path(folder));
        Model3D::read(&files, "hero.glb")
            .unwrap()
            .into_inner()
            .unwrap()
    };
    let (raw, cooked) = (read("assets"), read("cooked"));
    assert_eq!(triangles(&raw), triangles(&cooked));
    assert_eq!(raw.skins.len(), cooked.skins.len());
    let clips = |m: &Model3D| -> Vec<_> { m.animations.iter().map(|a| a.name.clone()).collect() };
    assert_eq!(clips(&raw), clips(&cooked));
    let names = |m: &Model3D| -> Vec<_> { m.nodes.iter().map(|n| n.name.clone()).collect() };
    assert_eq!(names(&raw), names(&cooked));
    assert!(cooked.has_levels);
    let takes = AssetFiles::folder(project.path("cooked"));
    let takes = Model3D::read_clips(&takes, "takes.glb").unwrap();
    assert!(!takes.animations.is_empty());

    project.put("assets/hero.glb", "broken");
    let report = project.cook();
    assert_eq!(report.failed().count(), 1);
}

#[test]
fn what_is_in_the_model_does_not_ship_twice() {
    let project = Project::new();
    let mut bin = Vec::new();
    for corner in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        corner.iter().for_each(|v| bin.extend(v.to_le_bytes()));
    }
    project.put("assets/tri.bin", &bin);
    project.put("assets/skin.png", png(8, |x, _| [x as u8 * 30, 0, 0, 255]));
    let gltf = r#"{"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"mesh": 0}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "material": 0}]}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
        "textures": [{"source": 0}], "images": [{"uri": "skin.png"}],
        "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
            "min": [0, 0, 0], "max": [1, 1, 0]}],
        "bufferViews": [{"buffer": 0, "byteLength": 36}],
        "buffers": [{"uri": "tri.bin", "byteLength": 36}]}"#;
    project.put("assets/tri.gltf", gltf);
    let report = project.cook();
    assert_eq!(report.failed().count(), 0, "{:?}", report.files);
    assert!(!project.path("cooked/tri.bin").exists());
    let files = AssetFiles::folder(project.path("cooked"));
    let model = Model3D::read(&files, "tri.gltf").unwrap();
    assert_eq!(triangles(&model), 1);
    let image: &ModelImage = &model.images[0];
    assert_eq!((image.width, image.height), (8, 8));
    // A change of the picture reaches the model.
    project.put("assets/skin.png", png(16, |_, _| [9, 9, 9, 255]));
    let report = project.cook();
    let made = report.files.iter().filter(|f| f.state == CookState::Made);
    assert_eq!(made.count(), 2);
    let files = AssetFiles::folder(project.path("cooked"));
    assert_eq!(
        Model3D::read(&files, "tri.gltf").unwrap().images[0].width,
        16
    );
}

#[cfg(feature = "shaders")]
#[test]
fn shaders_with_mistakes_do_not_ship() {
    let project = Project::new();
    project.put(
        "assets/shaders/patches.shader.json",
        courtyard("shaders/patches.shader.json"),
    );
    project.put(
        "assets/shaders/mossy.shader.json",
        courtyard("shaders/mossy_stone.shader.json"),
    );
    project.put(
        "assets/shaders/embers.wgsl",
        courtyard("shaders/embers.wgsl"),
    );
    project.put(
        "assets/shaders/part.wgsl",
        "fn half(x: f32) -> f32 { return x * 0.5; }",
    );
    project.put(
        "assets/hot.material.json",
        r#"{"shader": "shaders/embers.wgsl", "parameters": {"scale": 3.0}}"#,
    );
    let report = project.cook();
    let errors = |report: &CookReport| -> Vec<String> {
        let say = |f: &CookedFile| format!("{}: {}", f.path, f.error.as_deref().unwrap());
        report.failed().map(say).collect()
    };
    assert!(errors(&report).is_empty(), "{:?}", errors(&report));
    let graph = fs::read_to_string(project.path("cooked/shaders/mossy.shader.json")).unwrap();
    assert!(graph.contains("fn surface"));
    // The game reads it by its old name.
    let mut read = |_: &str| Ok(graph.clone());
    let source = quasar_shader_graph::source_of("shaders/mossy.shader.json", &mut read);
    assert_eq!(source.unwrap(), graph);

    // A mistake in the shader, with its line, and one in a material.
    let text = String::from_utf8(courtyard("shaders/embers.wgsl")).unwrap();
    project.put(
        "assets/shaders/embers.wgsl",
        format!("{text}fn wrong() -> f32 {{ return nothing; }}\n"),
    );
    let line = text.lines().count() + 1;
    let report = project.cook();
    let all = errors(&report);
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(
        all[0].starts_with("shaders/embers.wgsl") && all[0].contains(&line.to_string()),
        "{all:?}"
    );
    project.put("assets/shaders/embers.wgsl", text);
    project.put(
        "assets/hot.material.json",
        r#"{"shader": "shaders/embers.wgsl", "parameters": {"scael": 3.0, "glow_color": 1}}"#,
    );
    let all = errors(&project.cook());
    assert!(all[0].contains("scael"), "{all:?}");
    // One in a node of a graph reaches the graph that uses it.
    project.put("assets/hot.material.json", "{}");
    project.put("assets/shaders/patches.shader.json", "{}");
    let all = errors(&project.cook());
    assert!(
        all.iter().any(|e| e.starts_with("shaders/mossy")),
        "{all:?}"
    );
}

/// A triangle that moves, and its buffer. Its last corner is `last`.
fn moving_triangle(last: u16) -> (serde_json::Value, Vec<u8>) {
    let mut bin = Vec::new();
    let floats = |values: &[f32]| {
        values
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>()
    };
    bin.extend(floats(&[0., 0., 0., 1., 0., 0., 0., 1., 0.]));
    for index in [0u16, 1, last, 0] {
        bin.extend(index.to_le_bytes());
    }
    bin.extend(floats(&[0., 1.]));
    bin.extend(floats(&[0., 0., 0., 0., 0., 1.]));
    let document = serde_json::json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "part", "mesh": 0}],
        "extensionsUsed": ["KHR_materials_specular"],
        "materials": [{"name": "Tin", "extensions": {"KHR_materials_specular": {}}}],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "material": 0}]}],
        "animations": [{"name": "Slide", "samplers": [{"input": 2, "output": 3}],
            "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}]}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5123, "count": 3, "type": "SCALAR"},
            {"bufferView": 2, "componentType": 5126, "count": 2, "type": "SCALAR",
                "min": [0], "max": [1]},
            {"bufferView": 3, "componentType": 5126, "count": 2, "type": "VEC3"}],
        "bufferViews": [{"buffer": 0, "byteLength": 36}, {"buffer": 0, "byteOffset": 36, "byteLength": 6},
            {"buffer": 0, "byteOffset": 44, "byteLength": 8}, {"buffer": 0, "byteOffset": 52, "byteLength": 24}],
        "buffers": [{"byteLength": 76, "uri": "part.bin"}]
    });
    (document, bin)
}

#[test]
fn a_broken_model_with_clips_is_no_file_of_clips() {
    let project = Project::new();
    let (mut document, bin) = moving_triangle(2);
    project.put("assets/part.gltf", document.to_string());
    project.put("assets/part.bin", bin);
    let report = project.cook();
    assert_eq!(report.failed().count(), 0, "{:?}", report.files);
    // The report names what the model has and the engine doesn't.
    let model = report.files.iter().find(|f| !f.notes.is_empty()).unwrap();
    let notes = &model.notes;
    let unread = "the extension KHR_materials_specular of Tin is not supported and left out";
    assert!(notes.iter().any(|n| n == unread), "{notes:?}");
    let read = || {
        let files = AssetFiles::folder(project.path("cooked"));
        Model3D::read(&files, "part.gltf").map(|m| (triangles(&m), m.animations.len()))
    };
    assert_eq!(read().unwrap(), (1, 1));

    // The corner 9 doesn't exist: the good one stays.
    project.put("assets/part.bin", moving_triangle(9).1);
    let report = project.cook();
    let failed: Vec<_> = report.failed().collect();
    assert_eq!(failed.len(), 1);
    let error = failed[0].error.as_deref().unwrap();
    assert!(error.contains("invalid positions or indices"), "{error}");
    assert_eq!(read().unwrap(), (1, 1));

    // Who wants only the clips can say so.
    project.put(
        "cook.toml",
        "[[rule]]\nfiles = \"*.gltf\"\nmodel = { clips_only = true }\n",
    );
    let report = project.cook();
    assert_eq!(report.failed().count(), 0, "{:?}", report.files);
    assert!(read().is_err());
    let files = AssetFiles::folder(project.path("cooked"));
    let clips = Model3D::read_clips(&files, "part.gltf").unwrap();
    assert_eq!(clips.animations[0].name, "Slide");

    // Without a mesh it has nothing but clips.
    fs::remove_file(project.path("cook.toml")).unwrap();
    for key in ["meshes", "materials", "extensionsUsed"] {
        document.as_object_mut().unwrap().remove(key);
    }
    document["nodes"][0].as_object_mut().unwrap().remove("mesh");
    project.put("assets/part.gltf", document.to_string());
    let report = project.cook();
    assert_eq!(report.failed().count(), 0, "{:?}", report.files);
    let files = AssetFiles::folder(project.path("cooked"));
    assert_eq!(
        Model3D::read_clips(&files, "part.gltf")
            .unwrap()
            .animations
            .len(),
        1
    );
}
