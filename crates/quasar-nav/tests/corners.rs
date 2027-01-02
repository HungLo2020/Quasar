//! Steps along several axes beside blocked cells, and grids of many
//! dimensions.

use quasar_nav::{
    DistanceField, FieldOptions, Grid, GridCell, MAX_GRID_DIMENSIONS, NavError, Neighbor,
    SearchOptions,
};

fn cells<const N: usize>(grid: &Grid<N>) -> Vec<GridCell<N>> {
    (0..grid.len()).map(|i| grid.cell(i).unwrap()).collect()
}

fn steps<const N: usize>(grid: &Grid<N>, from: GridCell<N>) -> Vec<Neighbor<GridCell<N>>> {
    let mut steps = Vec::new();
    grid.neighbors_into(from, &mut steps);
    steps
}

fn may_step<const N: usize>(grid: &Grid<N>, from: GridCell<N>, to: GridCell<N>) -> bool {
    steps(grid, from).iter().any(|step| step.node == to)
}

fn field<const N: usize>(grid: &Grid<N>, goal: GridCell<N>) -> DistanceField<N> {
    grid.distance_field(&[goal], &FieldOptions::default())
        .unwrap()
}

#[test]
fn every_cell_beside_a_step_along_three_axes_counts_both_ways() {
    let (low, high) = (GridCell::new3(0, 0, 0), GridCell::new3(1, 1, 1));
    for beside in cells(&Grid::new([2, 2, 2]).unwrap()) {
        if beside == low || beside == high {
            continue;
        }
        let mut grid = Grid::new([2, 2, 2]).unwrap();
        assert!(may_step(&grid, low, high) && may_step(&grid, high, low));
        grid.set_blocked(beside, true).unwrap();
        for (from, to) in [(low, high), (high, low)] {
            assert!(!may_step(&grid, from, to), "{beside} {from}");
            assert!(!grid.line_of_sight(from, to));
            let path = field(&grid, to).path_from(&grid, from);
            assert_eq!(path.len(), 3, "{beside} {path:?}");
        }
        grid.set_corner_cutting(true);
        for (from, to) in [(low, high), (high, low)] {
            assert!(may_step(&grid, from, to) && grid.line_of_sight(from, to));
            assert_eq!(field(&grid, to).next_cell(&grid, from), Some(to));
        }
    }
}

#[test]
fn steps_lines_and_fields_agree_in_three_dimensions() {
    let mut rng = quasar_core::Rng::seed_from_u64(11);
    for round in 0..60 {
        let mut grid = Grid::new([5, 4, 4]).unwrap();
        grid.set_corner_cutting(round % 3 == 0);
        for cell in cells(&grid) {
            grid.set_blocked(cell, rng.next_f32() < 0.3).unwrap();
        }
        let goal = GridCell::new3(2, 1, 1);
        grid.set_blocked(goal, false).unwrap();
        let open: Vec<_> = cells(&grid)
            .into_iter()
            .filter(|c| !grid.is_blocked(*c))
            .collect();
        let check = |grid: &Grid<3>, field: &DistanceField<3>| {
            for &from in &open {
                if grid.is_blocked(from) {
                    continue;
                }
                let way = grid
                    .find_path_dijkstra(from, goal, SearchOptions::default())
                    .path();
                match (way, field.distance(from)) {
                    (Some(way), Some(far)) => assert!((way.cost - f64::from(far)).abs() < 1e-3),
                    (None, None) => {}
                    other => panic!("{from}: {other:?}"),
                }
            }
        };
        for &a in &open {
            for step in steps(&grid, a) {
                assert!(may_step(&grid, step.node, a), "{a} {}", step.node);
                assert!(grid.line_of_sight(a, step.node));
            }
            for &b in &open {
                assert_eq!(
                    grid.line_of_sight(a, b),
                    grid.line_of_sight(b, a),
                    "{a} {b}"
                );
            }
        }
        let mut field = field(&grid, goal);
        check(&grid, &field);
        // Repairs after a change find what a new field finds.
        for _ in 0..6 {
            let cell = open[(rng.next_f32() * open.len() as f32) as usize];
            if cell != goal {
                grid.set_blocked(cell, !grid.is_blocked(cell)).unwrap();
                field.update_region(&grid, &[cell]).unwrap();
                check(&grid, &field);
            }
        }
    }
}

#[test]
fn grids_have_a_limited_number_of_dimensions() {
    let mut line = [1; 20];
    line[7] = 2;
    assert_eq!(Grid::new(line).unwrap_err(), NavError::InvalidDimensions);
    let blocked = Grid::from_blocked([1; 40], vec![false]);
    assert_eq!(blocked.unwrap_err(), NavError::InvalidDimensions);
    assert!(Grid::new([1; MAX_GRID_DIMENSIONS + 1]).is_err());

    let mut grid = Grid::new([2; MAX_GRID_DIMENSIONS]).unwrap();
    let (low, high) = (GridCell::new([0; 6]), GridCell::new([1; 6]));
    assert_eq!(steps(&grid, low).len(), 63);
    assert_eq!(field(&grid, high).path_from(&grid, low), [low, high]);
    grid.set_diagonal(false);
    assert_eq!(steps(&grid, low).len(), 6);
    assert_eq!(field(&grid, high).distance(low), Some(6.0));
}
