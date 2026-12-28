//! Simpler versions of models.
use quasar_assets::model::*;

/// A ball of `rows` times twice as many squares, with a seam in its picture.
fn ball(rows: usize, material: usize, keep: impl Fn(usize) -> bool) -> ModelPrimitive {
    let columns = rows * 2;
    let mut vertices = Vec::new();
    for y in 0..=rows {
        for x in 0..=columns {
            let (u, v) = (x as f32 / columns as f32, y as f32 / rows as f32);
            let around = (x % columns) as f32 / columns as f32 * std::f32::consts::TAU;
            let down = v * std::f32::consts::PI;
            let normal = [
                down.sin() * around.cos(),
                down.cos(),
                down.sin() * around.sin(),
            ];
            vertices.push(ModelVertex {
                position: normal,
                normal,
                uv: [u, v],
            });
        }
    }
    let mut indices = Vec::new();
    let at = |x: usize, y: usize| (y * (columns + 1) + x) as u32;
    for y in (0..rows).filter(|y| keep(*y)) {
        for x in 0..columns {
            let [a, b, c, d] = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
            indices.extend([a, b, c, a, c, d]);
        }
    }
    ModelPrimitive {
        name: "ball".into(),
        vertices,
        indices,
        material,
        skin: None,
        colors: None,
        levels: Vec::new(),
    }
}

fn model(primitives: Vec<ModelPrimitive>) -> Model3D {
    let still = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [0., 0., 0., 1.],
    ];
    let instances = (0..primitives.len()).map(|primitive| ModelInstance {
        node: 0,
        name: "ball".into(),
        primitive,
        transform: still,
        skin: None,
    });
    Model3D {
        instances: instances.collect(),
        primitives,
        ..Model3D::default()
    }
}

/// The middle of each triangle and its normal.
fn triangles(part: &ModelPrimitive, indices: &[u32]) -> Vec<([f32; 3], [f32; 3])> {
    let corners = indices.as_chunks::<3>().0.iter();
    let of = |t: &[u32; 3]| {
        let [a, b, c] = t.map(|i| part.vertices[i as usize].position);
        let less = |a: [f32; 3], b: [f32; 3]| std::array::from_fn::<f32, 3, _>(|i| a[i] - b[i]);
        let (u, v) = (less(b, a), less(c, a));
        let across = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        (std::array::from_fn(|i| (a[i] + b[i] + c[i]) / 3.0), across)
    };
    corners.map(of).collect()
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| a[i] * b[i]).sum()
}

#[test]
fn each_level_has_half_the_triangles_and_tells_how_far_it_is_off() {
    let mut model = model(vec![ball(64, 0, |_| true)]);
    model.add_levels(&LevelOptions::default());
    let part = &model.primitives[0];
    assert!(part.levels.len() >= 5, "{}", part.levels.len());
    let mut before = (part.indices.len(), 0.0);
    for level in &part.levels {
        let share = level.indices.len() as f32 / before.0 as f32;
        assert!((0.3..0.8).contains(&share), "{share}");
        assert!(level.error >= before.1);
        before = (level.indices.len(), level.error);
        for (middle, normal) in triangles(part, &level.indices) {
            // The ball has a radius of 1.
            let off = 1.0 - dot(middle, middle).sqrt();
            assert!(off < level.error * 2.0 + 0.002, "{off} {}", level.error);
            // None is turned over. Those at the poles have no area.
            assert!(dot(middle, normal) >= -1e-6);
        }
    }
    assert!(before.1 < 0.1, "{}", before.1);
    let first = model.primitives[0].levels.clone();
    model.add_levels(&LevelOptions::default());
    assert_eq!(first, model.primitives[0].levels, "made once");
    model.primitives[0].levels.clear();
    model.has_levels = false;
    model.add_levels(&LevelOptions::default());
    assert_eq!(first, model.primitives[0].levels, "always the same");
}

#[test]
fn small_parts_get_none_and_limits_are_kept() {
    let mut small = model(vec![ball(6, 0, |_| true)]);
    small.add_levels(&LevelOptions::default());
    assert!(small.primitives[0].levels.is_empty());
    let mut exact = model(vec![ball(32, 0, |_| true)]);
    let options = LevelOptions {
        most: 2,
        ..LevelOptions::default()
    };
    exact.add_levels(&options);
    assert_eq!(exact.primitives[0].levels.len(), 2);
    exact.primitives[0].levels.clear();
    exact.has_levels = false;
    let most_error = 0.002;
    exact.add_levels(&LevelOptions {
        most_error,
        ..options
    });
    let levels = &exact.primitives[0].levels;
    assert!(levels.iter().all(|l| l.error <= most_error * 2.01));
    // Broken ones too.
    let mut odd = model(vec![ball(32, 0, |_| true)]);
    odd.primitives[0].vertices[40].position[1] = f32::NAN;
    odd.add_levels(&options);
    Model3D::default().add_levels(&options);
}

/// The upper and the lower half have materials of their own.
#[test]
fn no_gap_opens_between_two_materials() {
    let half = |lower: bool, material| ball(48, material, move |y| (y >= 24) == lower);
    let mut model = model(vec![half(false, 0), half(true, 1)]);
    // Only what is drawn counts.
    for part in &mut model.primitives {
        let mut used = vec![None; part.vertices.len()];
        let mut vertices = Vec::new();
        for i in &mut part.indices {
            let new = used[*i as usize].get_or_insert_with(|| {
                vertices.push(part.vertices[*i as usize]);
                vertices.len() as u32 - 1
            });
            *i = *new;
        }
        part.vertices = vertices;
    }
    model.add_levels(&LevelOptions::default());
    let edge = |part: &ModelPrimitive, indices: &[u32]| {
        let corners = indices.iter().map(|i| part.vertices[*i as usize].position);
        let mut edge: Vec<_> = corners
            .filter(|p| p[1].abs() < 1e-4)
            .map(|p| p.map(|v| (v * 1e4).round() as i32))
            .collect();
        edge.sort_unstable();
        edge.dedup();
        edge
    };
    let whole = edge(&model.primitives[0], &model.primitives[0].indices);
    assert_eq!(whole.len(), 96);
    for part in &model.primitives {
        assert!(part.levels.len() >= 3);
        for level in &part.levels {
            assert_eq!(edge(part, &level.indices), whole);
        }
    }
}
