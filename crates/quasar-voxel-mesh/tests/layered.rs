//! Layered far terrain: overhangs, islands and caves survive at every level.
use quasar_voxel::Face;
use quasar_voxel_mesh::*;

/// Ground at 0..=20, a floating island at 40..=47 over x in 4..12, and a
/// cave (gap 8..=12) under the ground everywhere.
fn world(x: i32, _z: i32, step: i32, out: &mut Vec<Segment>) {
    let cx = x + step / 2;
    out.push(Segment::solid(-16, 7, 1));
    out.push(Segment {
        bottom: 13,
        top: 20,
        top_material: 2,
        side_material: 3,
        bottom_material: 4,
    });
    if (4..12).contains(&cx) {
        out.push(Segment::solid(40, 47, 5));
    }
}

fn quads(tile: &LayeredTile) -> Vec<(i32, Quad)> {
    tile.slices
        .iter()
        .flat_map(|s| {
            s.mesh
                .layers
                .iter()
                .flat_map(move |(_, b)| b.quads.iter().map(move |q| (s.origin.y, *q)))
        })
        .collect()
}

#[test]
fn every_span_keeps_its_top_and_exposed_bottom() {
    let mesher = LayeredMesher::default();
    for step in [1, 2, 4] {
        let tile = mesher.mesh(0, 0, step, &world);
        let all = quads(&tile);
        assert_eq!(all.len(), tile.quads);
        let area = |face: Face, material: u32| -> i32 {
            all.iter()
                .filter(|(_, q)| q.face == Some(face) && q.material == material)
                .map(|(_, q)| i32::from(q.size[0]) * i32::from(q.size[1]))
                .sum()
        };
        let cells = 16 * 16;
        assert_eq!(area(Face::PosY, 2), cells, "step {step}: ground tops");
        assert_eq!(area(Face::NegY, 4), cells, "step {step}: cave ceilings");
        assert_eq!(area(Face::PosY, 1), cells, "step {step}: cave floors");
        let island = 16 * (8 / step);
        assert_eq!(area(Face::PosY, 5), island, "step {step}: island tops");
        assert_eq!(area(Face::NegY, 5), island, "step {step}: island bottoms");
        // The world floor is not drawn by default.
        assert_eq!(area(Face::NegY, 1), 0);
        for (_, q) in &all {
            PackedQuad::encode(q).expect("layered quads pack");
        }
    }
}

#[test]
fn inner_sides_only_where_the_neighbour_is_open() {
    let mesher = LayeredMesher {
        skirt: 0,
        ..LayeredMesher::default()
    };
    let tile = mesher.mesh(0, 0, 1, &world);
    let all = quads(&tile);
    // Island sides: two x faces (at x 4 and 12) one cell each per z row,
    // 8 high; z faces only on the tile border.
    let island_x: Vec<_> = all
        .iter()
        .filter(|(_, q)| q.material == 5 && matches!(q.face, Some(Face::NegX | Face::PosX)))
        .collect();
    assert_eq!(island_x.len(), 2 * 16);
    for (base, q) in island_x {
        let lo = q.positions.iter().map(|p| p.y).fold(f32::MAX, f32::min) as i32 + base;
        let hi = q.positions.iter().map(|p| p.y).fold(f32::MIN, f32::max) as i32 + base;
        assert_eq!((lo, hi), (40, 48));
    }
}

#[test]
fn identical_input_gives_identical_tiles() {
    let mesher = LayeredMesher::default();
    let a = quads(&mesher.mesh(-32, 48, 2, &world));
    let b = quads(&mesher.mesh(-32, 48, 2, &world));
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(&b) {
        assert_eq!(x.0, y.0);
        assert_eq!(x.1.positions, y.1.positions);
    }
}

#[test]
fn border_skirts_are_bands_not_full_walls() {
    // Flat ground 0..=200: inside the tile no sides at all; on the border
    // only a skirt band under the top (and none down the whole column).
    let flat = |_x: i32, _z: i32, _s: i32, out: &mut Vec<Segment>| {
        out.push(Segment::solid(0, 199, 1));
    };
    let tile = LayeredMesher::default().mesh(0, 0, 1, &flat);
    let sides: Vec<_> = quads(&tile)
        .into_iter()
        .filter(|(_, q)| q.face != Some(Face::PosY))
        .collect();
    assert_eq!(sides.len(), 4 * 16, "one band per border cell edge");
    for (base, q) in sides {
        let lo = q.positions.iter().map(|p| p.y).fold(f32::MAX, f32::min) as i32 + base;
        let hi = q.positions.iter().map(|p| p.y).fold(f32::MIN, f32::max) as i32 + base;
        assert_eq!((lo, hi), (198, 200));
    }
}
