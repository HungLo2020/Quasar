use quasar_spatial::{Aabb, ClipDepth, Frustum};

#[test]
fn perspective_frustum_matches_homogeneous_clip_inequalities() {
    // Column-major asymmetric perspective transform, including a translation.
    // w = z, so points behind the camera must not be accepted.
    let matrix = [
        [2.0, 0.0, 0.0, 0.0],
        [0.5, 3.0, 0.0, 0.0],
        [0.25, -0.5, 1.25, 1.0],
        [1.0, -2.0, -2.5, 0.0],
    ];
    for depth in [ClipDepth::ZeroToOne, ClipDepth::NegativeOneToOne] {
        let frustum = Frustum::from_view_projection(matrix, depth).unwrap();
        assert_eq!(frustum.planes().len(), 6);
        let (mut inside, mut outside) = (0, 0);
        for ix in -12..=12 {
            for iy in -12..=12 {
                for iz in -4..=24 {
                    let p = [ix as f64 * 0.5, iy as f64 * 0.5, iz as f64 * 0.5];
                    let [x, y, z, w] = [
                        2.0 * p[0] + 0.5 * p[1] + 0.25 * p[2] + 1.0,
                        3.0 * p[1] - 0.5 * p[2] - 2.0,
                        1.25 * p[2] - 2.5,
                        p[2],
                    ];
                    let near = match depth {
                        ClipDepth::ZeroToOne => z,
                        ClipDepth::NegativeOneToOne => w + z,
                    };
                    let margins = [w + x, w - x, w + y, w - y, near, w - z];
                    // Exact clip boundaries are covered by spatial.rs. Avoid
                    // comparing rounding signs after plane normalization here.
                    if margins.contains(&0.0) {
                        continue;
                    }
                    let expected = margins.iter().all(|&m| m > 0.0);
                    assert_eq!(frustum.contains_point(&p), expected, "{depth:?}: {p:?}");
                    assert_eq!(
                        frustum.intersects_aabb(&Aabb::point(p).unwrap()),
                        expected,
                        "{depth:?}: {p:?}"
                    );
                    if expected {
                        inside += 1;
                    } else {
                        outside += 1;
                    }
                }
            }
        }
        assert!(inside > 100 && outside > 100);
    }
}

#[test]
fn affine_world_bounds_match_all_eight_transformed_corners() {
    // Integer / binary-fraction coordinates keep the oracle exact. Include
    // reflections, non-uniform scales, shear, and zero extents.
    for i in -4..=4 {
        for j in -4..=4 {
            let (i, j) = (f64::from(i), f64::from(j));
            let matrix = [
                [i, 0.5, j, 0.0],
                [j, -2.0, 0.5, 0.0],
                [0.0, i, -j, 0.0],
                [7.0, -3.0, 2.5, 1.0],
            ];
            for bounds in [
                Aabb::new([-2.0, -1.0, -3.0], [1.0, 4.0, 2.0]).unwrap(),
                Aabb::new([1.0, -4.0, 2.0], [1.0, -2.0, 2.0]).unwrap(),
            ] {
                let (mut min, mut max) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
                for bits in 0..8 {
                    let corner = std::array::from_fn::<_, 3, _>(|axis| {
                        if bits & (1 << axis) == 0 {
                            bounds.min[axis]
                        } else {
                            bounds.max[axis]
                        }
                    });
                    for axis in 0..3 {
                        let value = matrix[3][axis]
                            + matrix[0][axis] * corner[0]
                            + matrix[1][axis] * corner[1]
                            + matrix[2][axis] * corner[2];
                        min[axis] = min[axis].min(value);
                        max[axis] = max[axis].max(value);
                    }
                }
                assert_eq!(
                    bounds.transformed_affine(matrix).unwrap(),
                    Aabb::new(min, max).unwrap(),
                    "matrix {matrix:?}, bounds {bounds:?}"
                );
            }
        }
    }
}
