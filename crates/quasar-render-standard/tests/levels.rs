//! Simpler versions of models far away.
use quasar_components::render::{Camera, Light, LightKind, Mesh, Shape};
use quasar_components::{AssetRoot, MeshDetail, Transform};
use quasar_frame::{Gpu, OffscreenTarget};
use quasar_math::Vec3;
use quasar_render_graph::Composer;
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_standard::StandardRenderPlugin;
use quasar_runtime::Extract;
use quasar_runtime::prelude::*;
use std::path::Path;

const SIZE: (u32, u32) = (320, 240);
/// The triangles of the ball.
const WHOLE: u64 = 96 * 48 * 2;

/// Writes a ball with a radius of 1 as glTF. With `bone`, it hangs on one
/// that is that much larger, but its own points are smaller to match.
fn write_ball(folder: &Path, name: &str, color: [f32; 3], bone: Option<f32>) {
    let (rows, columns) = (48u32, 96u32);
    let size = 1.0 / bone.unwrap_or(1.0);
    let mut bin: Vec<u8> = Vec::new();
    let mut points = Vec::new();
    for y in 0..=rows {
        for x in 0..=columns {
            let around = (x % columns) as f32 / columns as f32 * std::f32::consts::TAU;
            let down = y as f32 / rows as f32 * std::f32::consts::PI;
            points.push([
                down.sin() * around.cos(),
                down.cos(),
                down.sin() * around.sin(),
            ]);
        }
    }
    let count = points.len();
    let floats = |bin: &mut Vec<u8>, v: &[f32]| bin.extend(v.iter().flat_map(|v| v.to_le_bytes()));
    for p in &points {
        floats(&mut bin, &p.map(|v| v * size));
    }
    for p in &points {
        floats(&mut bin, p);
    }
    let indices_at = bin.len();
    for y in 0..rows {
        for x in 0..columns {
            let at = |x: u32, y: u32| y * (columns + 1) + x;
            let [a, b, c, d] = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
            for i in [a, b, c, a, c, d] {
                bin.extend(i.to_le_bytes());
            }
        }
    }
    let bones_at = bin.len();
    for _ in 0..count {
        bin.extend([0u8; 4]);
    }
    for _ in 0..count {
        floats(&mut bin, &[1.0, 0.0, 0.0, 0.0]);
    }
    let points_size = count * 12;
    let indices = (rows * columns * 6) as usize;
    let [r, g, b] = color;
    let (skin, node, more) = match bone {
        None => ("", r#"{"mesh": 0}"#.to_string(), ""),
        Some(scale) => (
            r#""skins": [{"joints": [1]}],"#,
            format!(r#"{{"mesh": 0, "skin": 0}}, {{"scale": [{scale}, {scale}, {scale}]}}"#),
            r#", "JOINTS_0": 3, "WEIGHTS_0": 4"#,
        ),
    };
    let roots = if bone.is_some() { "0, 1" } else { "0" };
    let json = format!(
        r#"{{"asset": {{"version": "2.0"}}, "scene": 0, "scenes": [{{"nodes": [{roots}]}}],
        "nodes": [{node}], {skin}
        "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0, "NORMAL": 1{more}}},
            "indices": 2, "material": 0}}]}}],
        "materials": [{{"pbrMetallicRoughness": {{"baseColorFactor": [{r}, {g}, {b}, 1]}}}}],
        "buffers": [{{"uri": "{name}.bin", "byteLength": {}}}],
        "bufferViews": [
            {{"buffer": 0, "byteOffset": 0, "byteLength": {points_size}}},
            {{"buffer": 0, "byteOffset": {points_size}, "byteLength": {points_size}}},
            {{"buffer": 0, "byteOffset": {indices_at}, "byteLength": {}}},
            {{"buffer": 0, "byteOffset": {bones_at}, "byteLength": {}}},
            {{"buffer": 0, "byteOffset": {}, "byteLength": {}}}],
        "accessors": [
            {{"bufferView": 0, "componentType": 5126, "count": {count}, "type": "VEC3",
              "min": [-{size}, -{size}, -{size}], "max": [{size}, {size}, {size}]}},
            {{"bufferView": 1, "componentType": 5126, "count": {count}, "type": "VEC3"}},
            {{"bufferView": 2, "componentType": 5125, "count": {indices}, "type": "SCALAR"}},
            {{"bufferView": 3, "componentType": 5121, "count": {count}, "type": "VEC4"}},
            {{"bufferView": 4, "componentType": 5126, "count": {count}, "type": "VEC4"}}]}}"#,
        bin.len(),
        indices * 4,
        count * 4,
        bones_at + count * 4,
        count * 16,
    );
    std::fs::write(folder.join(format!("{name}.gltf")), json).unwrap();
    std::fs::write(folder.join(format!("{name}.bin")), bin).unwrap();
}

struct Stage {
    app: App,
    gpu: Gpu,
    composer: Composer,
    ball: Entity,
    _folder: tempfile::TempDir,
}

impl Stage {
    fn new(file: Option<&str>, bone: Option<f32>) -> Self {
        let folder = tempfile::tempdir().unwrap();
        write_ball(folder.path(), "ball", [0.8, 0.1, 0.1], bone);
        write_ball(folder.path(), "other", [0.1, 0.8, 0.1], None);
        let kinds = r#"{"format": 1, "plants": [
            {"name": "ball", "shape": {"model": "ball.gltf"}, "distance": 200, "wind": 0}]}"#;
        std::fs::write(folder.path().join("plants.json"), kinds).unwrap();
        if let Some(text) = file {
            std::fs::write(folder.path().join("ball.model.json"), text).unwrap();
        }
        let shown = file.map_or("ball.gltf", |_| "ball.model.json");
        let mut app = App::new();
        app.insert_resource(AssetRoot::folder(folder.path()));
        app.add_plugins(StandardRenderPlugin::default());
        let w = app.world_mut();
        w.spawn((
            Transform::default(),
            Camera {
                clear_color: [0.0, 0.0, 0.0, 1.0],
                ambient: [0.1; 3],
                ..Camera::default()
            },
        ));
        w.spawn((
            Transform::from_xyz(3.0, 5.0, 4.0).looking_at(Vec3::ZERO),
            Light {
                kind: LightKind::Directional,
                shadows: false,
                ..Light::default()
            },
        ));
        let mesh = Mesh {
            shape: Shape::Model(shown.into()),
            ..Mesh::default()
        };
        let ball = w.spawn((Transform::from_xyz(0.0, 0.0, -3.0), mesh)).id();
        let gpu = Gpu::headless().unwrap();
        let setup = app.world().resource::<RenderSetup>().clone();
        let mut stage = Self {
            composer: setup.build(&gpu).unwrap(),
            app,
            gpu,
            ball,
            _folder: folder,
        };
        // From then on it moves in every picture. What rests is counted later.
        stage.at(2.5);
        stage
    }

    /// The picture and how many triangles it took.
    fn at(&mut self, distance: f32) -> (Vec<u8>, u64) {
        let world = self.app.world_mut();
        world.get_mut::<Transform>(self.ball).unwrap().translation.z = -distance;
        quasar_components::propagate_transforms(world);
        world.insert_resource(Extracted::default());
        world.run_schedule(Extract);
        let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
        let target = OffscreenTarget::new(&self.gpu, SIZE.0, SIZE.1).unwrap();
        let composer = &mut self.composer;
        let picture = composer
            .render_offscreen(&self.gpu, &target, &snapshot.view())
            .unwrap()
            .rgba;
        (picture, composer.last_report().totals().triangles)
    }
}

/// The two may differ only in pixels where the ball ends, and not in all.
fn assert_only_edges(a: &[u8], b: &[u8]) {
    let (a, b) = (a.as_chunks::<4>().0, b.as_chunks::<4>().0);
    let shown = a.iter().filter(|p| p[0] > 20).count();
    assert!(shown > 0);
    let around = 2.0 * (shown as f32 * std::f32::consts::PI).sqrt();
    let far = |(a, b): &(&[u8; 4], &[u8; 4])| (0..3).any(|i| a[i].abs_diff(b[i]) > 24);
    let differ = a.iter().zip(b).filter(far).count();
    assert!(differ as f32 <= around / 2.0, "{differ} of {around}");
}

#[test]
#[ignore = "requires a wgpu device"]
fn far_models_have_fewer_triangles_and_look_the_same() {
    let mut stage = Stage::new(None, None);
    let mut last = u64::MAX;
    for distance in [1.6, 4.0, 10.0, 30.0, 80.0] {
        stage.app.insert_resource(MeshDetail(0.0));
        let (whole, all) = stage.at(distance);
        assert_eq!(all, WHOLE, "0 keeps every triangle");
        stage.app.insert_resource(MeshDetail::default());
        let (simple, fewer) = stage.at(distance);
        assert!(fewer <= last);
        last = fewer;
        assert_only_edges(&whole, &simple);
    }
    assert!(last < WHOLE / 16, "{last}");
    let (_, near) = stage.at(1.6);
    assert!(near > last * 8, "{near}");
}

#[test]
#[ignore = "requires a wgpu device"]
fn a_level_stays_while_the_camera_trembles() {
    let mut stage = Stage::new(None, None);
    // Where it first changes.
    let mut distance = 2.0;
    let (_, first) = stage.at(distance);
    while stage.at(distance).1 == first {
        distance *= 1.01;
    }
    let (_, there) = stage.at(distance);
    for i in 0..20 {
        let near = distance * if i % 2 == 0 { 0.98 } else { 1.02 };
        assert_eq!(stage.at(near).1, there);
    }
    assert_eq!(stage.at(distance * 0.5).1, first, "but not for ever");
}

#[test]
#[ignore = "requires a wgpu device"]
fn large_bones_count() {
    // Its points are a hundredth of what it looks like.
    let mut plain = Stage::new(None, None);
    let mut boned = Stage::new(None, Some(100.0));
    for distance in [3.0, 10.0, 40.0] {
        let (a, b) = (plain.at(distance), boned.at(distance));
        let (few, many) = (a.1.min(b.1), a.1.max(b.1));
        assert!(many <= few * 2, "{} {}", a.1, b.1);
        assert_only_edges(&a.0, &b.0);
    }
}

#[test]
#[ignore = "requires a wgpu device"]
fn a_model_file_names_its_own_far_models_and_can_switch_levels_off() {
    let mut stage = Stage::new(
        Some(r#"{"model": "ball.gltf", "detail": {"automatic": false}}"#),
        None,
    );
    assert_eq!(stage.at(50.0).1, WHOLE);
    let file =
        r#"{"model": "ball.gltf", "detail": {"models": [{"model": "other.gltf", "below": 0.1}]}}"#;
    let mut stage = Stage::new(Some(file), None);
    let sum = |picture: &[u8], channel: usize| -> usize {
        let pixels = picture.as_chunks::<4>().0.iter();
        pixels.map(|p| p[channel] as usize).sum()
    };
    let (near, _) = stage.at(4.0);
    assert!(sum(&near, 0) > sum(&near, 1) * 2, "red");
    let (far, _) = stage.at(40.0);
    assert!(sum(&far, 1) > sum(&far, 0) * 2, "green");
    let (near, _) = stage.at(4.0);
    assert!(sum(&near, 0) > sum(&near, 1) * 2, "red again");
}

#[cfg(feature = "terrain")]
#[test]
#[ignore = "requires a wgpu device"]
fn plants_made_from_models_are_simpler_far_away() {
    let mut stage = Stage::new(None, None);
    let world = stage.app.world_mut();
    let plant = quasar_components::LoosePlant {
        plants: "plants.json".into(),
        kind: "ball".into(),
    };
    world.entity_mut(stage.ball).remove::<Mesh>().insert(plant);
    stage.app.startup();
    assert_eq!(stage.at(30.0).1, WHOLE);
    let (_, far) = stage.at(60.0);
    assert!(far > 0 && far < WHOLE / 4, "{far}");
}
