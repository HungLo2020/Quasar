//! Models packed for loading fast are the models they came from.
use quasar_assets::model::*;
use quasar_assets::{AssetFiles, MemorySource};
use std::collections::BTreeMap;
use std::sync::Arc;

fn read(path: &str) -> Model3D {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    let model = Model3D::read(&AssetFiles::folder(root), path).unwrap();
    model.into_inner().unwrap()
}

/// What each corner of each triangle looks like, whatever the order.
fn looks(part: &ModelPrimitive, indices: &[u32]) -> BTreeMap<Vec<Vec<u32>>, usize> {
    let bits = |v: &[f32]| v.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
    let corner = |i: &u32| {
        let i = *i as usize;
        let v = part.vertices[i];
        let mut all = bits(&[&v.position[..], &v.normal, &v.uv].concat());
        if let Some(skin) = &part.skin {
            all.extend(skin.joints[i].map(u32::from));
            all.extend(bits(&skin.weights[i]));
        }
        if let Some(colors) = &part.colors {
            all.extend(bits(&colors[i]));
        }
        all
    };
    let mut out = BTreeMap::new();
    for triangle in indices.as_chunks::<3>().0 {
        let [a, b, c] = triangle.each_ref().map(corner);
        // The same way around, whichever corner is first.
        let turns = [[&a, &b, &c], [&b, &c, &a], [&c, &a, &b]];
        let first = turns.into_iter().min().unwrap();
        *out.entry(first.map(Clone::clone).to_vec()).or_default() += 1;
    }
    out
}

/// They draw the same: parts, levels, bones, clips, pictures and materials.
fn assert_same(a: &Model3D, b: &Model3D) {
    let rest = |m: &Model3D| {
        format!(
            "{:?}{:?}{:?}{:?}{:?}{:?}",
            m.instances, m.nodes, m.skins, m.materials, m.textures, m.missing_images
        )
    };
    assert_eq!(rest(a), rest(b));
    assert_eq!(a.animations, b.animations);
    assert_eq!(a.images, b.images);
    assert_eq!(a.primitives.len(), b.primitives.len());
    for (a, b) in a.primitives.iter().zip(&b.primitives) {
        assert_eq!((&a.name, a.material), (&b.name, b.material));
        assert!(looks(a, &a.indices) == looks(b, &b.indices), "{}", a.name);
        assert_eq!(a.levels.len(), b.levels.len());
        for (la, lb) in a.levels.iter().zip(&b.levels) {
            assert_eq!(la.error, lb.error);
            assert!(looks(a, &la.indices) == looks(b, &lb.indices));
        }
    }
}

#[test]
fn a_figure_with_bones_and_clips_stays_the_same() {
    let original = read("courtyard/assets/figures/hero.glb");
    assert!(!original.skins.is_empty() && !original.animations.is_empty());
    let mut model = original.clone();
    let options = OptimizeOptions {
        levels: None,
        ..Default::default()
    };
    model.optimize(&options);
    assert_same(&original, &model);
    let file = model.pack().unwrap();
    assert_eq!(file, model.pack().unwrap());

    // Its name still says that it is glTF.
    let mut source = MemorySource::new("packed");
    source.insert("hero.glb", file).unwrap();
    let files = AssetFiles::new(Arc::new(source));
    assert_same(&original, &Model3D::read(&files, "hero.glb").unwrap());

    let clips = Model3D::read_clips(&files, "hero.glb").unwrap();
    let plain = read("courtyard/assets/figures/hero.glb").animations;
    assert_eq!(clips.animations, plain);
    assert!(clips.primitives.is_empty() && clips.images.is_empty());
}

/// A ball that has each vertex once for every triangle.
fn ball(rings: u32) -> Model3D {
    let at = |ring: u32, turn: u32| {
        let up = ring as f32 / rings as f32 * std::f32::consts::PI;
        let around = (turn % (rings * 2)) as f32 / rings as f32 * std::f32::consts::PI;
        let normal = [up.sin() * around.cos(), up.cos(), up.sin() * around.sin()];
        ModelVertex {
            position: normal.map(|v| v * 1.37),
            normal,
            uv: [turn as f32 / (rings * 2) as f32, ring as f32 / rings as f32],
        }
    };
    let mut vertices = Vec::new();
    for ring in 0..rings {
        for turn in 0..rings * 2 {
            let quad = [(0, 0), (1, 0), (1, 1), (0, 0), (1, 1), (0, 1)];
            vertices.extend(quad.map(|(r, t)| at(ring + r, turn + t)));
        }
    }
    let part = ModelPrimitive {
        name: "ball".into(),
        indices: (0..vertices.len() as u32).collect(),
        colors: Some(vertices.iter().map(|v| [v.uv[0], 0.5, 0.5, 1.0]).collect()),
        vertices,
        material: 0,
        skin: None,
        levels: Vec::new(),
    };
    let node = ModelNode {
        name: "node0".into(),
        parent: None,
        children: Vec::new(),
        translation: [0.0; 3],
        rotation: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0; 3],
        world: trs_matrix([0.0; 3], [0.0, 0.0, 0.0, 1.0], [1.0; 3]),
        primitives: vec![0],
        skin: None,
    };
    let instance = ModelInstance {
        node: 0,
        name: "ball".into(),
        primitive: 0,
        transform: node.world,
        skin: None,
    };
    Model3D {
        primitives: vec![part],
        instances: vec![instance],
        nodes: vec![node],
        materials: vec![ModelMaterial::default()],
        images: vec![ModelImage::new(1, 1, vec![9, 8, 7, 255])],
        ..Model3D::default()
    }
}

#[test]
fn a_ball_gets_small_and_keeps_its_looks() {
    // More corners than 16 bits can count.
    let original = ball(80);
    assert!(original.primitives[0].vertices.len() > 1 << 16);
    let mut model = original.clone();
    model.optimize(&OptimizeOptions {
        levels: None,
        ..Default::default()
    });
    assert_same(&original, &model);
    let part = &model.primitives[0];
    assert!(part.vertices.len() <= 81 * 161, "{}", part.vertices.len());
    // Three corners a triangle before.
    let count = part.indices.len();
    let cache =
        meshoptimizer::analyze_vertex_cache(&part.indices, count, part.vertices.len(), 16, 0, 0);
    let cache = cache.unwrap();
    assert!(cache.acmr < 0.75, "{}", cache.acmr);

    model.optimize(&OptimizeOptions::default());
    assert!(model.primitives[0].levels.len() > 3);
    let read = |file: &[u8]| Model3D::unpack(file, &ModelLimits::default(), false);
    let file = model.pack().unwrap();
    let again = read(&file).unwrap();
    assert_same(&model, &again);
    let raw = again.primitives[0].vertices.len() * 48 + count * 4;
    assert!(file.len() < raw / 2, "{} of {raw}", file.len());

    // It has its levels, so nobody makes them again.
    let mut again = again;
    again.primitives[0].levels.clear();
    again.add_levels(&LevelOptions::default());
    assert!(again.primitives[0].levels.is_empty());

    // Rounded corners take less, and are as near as asked.
    let mut rounded = original.clone();
    rounded.optimize(&OptimizeOptions {
        position_error: 0.001,
        levels: None,
    });
    assert!(rounded.pack().unwrap().len() < file.len() * 9 / 10);
    let near = |v: &ModelVertex| {
        let part = &original.primitives[0];
        part.vertices.iter().any(|o| {
            let off = |i: usize| (o.position[i] - v.position[i]).abs();
            o.uv == v.uv && (0..3).all(|i| off(i) <= 0.001)
        })
    };
    let some = rounded.primitives[0].vertices.iter().step_by(997);
    some.for_each(|v| assert!(near(v)));
}

#[test]
fn wrong_files_are_errors() {
    let mut model = ball(8);
    model.optimize(&OptimizeOptions::default());
    let file = model.pack().unwrap();
    let limits = ModelLimits::default();
    let read = |file: &[u8]| Model3D::unpack(file, &limits, false);
    for length in 0..file.len() {
        assert!(read(&file[..length]).is_err(), "{length}");
    }
    let mut old = file.clone();
    old[8] = 200;
    let error = read(&old).unwrap_err();
    assert!(error.message().contains("version 200"), "{error}");
    // Whatever a byte says, it is no crash, and no index is out of range.
    for at in 12..file.len() {
        let mut file = file.clone();
        file[at] ^= 0xa5;
        if let Ok(model) = read(&file) {
            for part in &model.primitives {
                let count = part.vertices.len();
                let mut all = part.indices.iter();
                assert!(all.all(|i| (*i as usize) < count));
            }
        }
    }
    let few = ModelLimits {
        max_vertices: 10,
        ..limits
    };
    assert!(Model3D::unpack(&file, &few, false).is_err());
}

/// Fails when the format changes: raise its `VERSION`, then the number here.
#[test]
fn the_format_has_a_new_version_when_it_changes() {
    let mut model = ball(2);
    for v in &mut model.primitives[0].vertices {
        // Other systems have another sine.
        let round = |v: f32| (v * 16.0).round() / 16.0 + 0.0;
        (v.position, v.normal) = (v.position.map(round), v.normal.map(round));
    }
    let file = model.pack().unwrap();
    let sum = file.iter().fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    });
    assert_eq!(
        (file[8], format!("{sum:016x}")),
        (1, "358d8f269885046f".to_owned())
    );
}
