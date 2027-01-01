use proptest::prelude::*;
use quasar_nav::{Grid, GridCell, SearchOptions, SearchOutcome};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn astar_matches_dijkstra_cost_on_random_grids(
        blocked in proptest::collection::vec(any::<bool>(), 10 * 10),
        costs in proptest::collection::vec((1u8..80).prop_map(|c| f32::from(c) * 0.05), 10 * 10),
        start_x in 0i32..10,
        start_y in 0i32..10,
        goal_x in 0i32..10,
        goal_y in 0i32..10,
    ) {
        let mut grid = Grid::<2>::from_blocked([10, 10], blocked).unwrap();
        for (i, cost) in costs.into_iter().enumerate() {
            grid.set_cost(GridCell::new2(i as i32 % 10, i as i32 / 10), cost).unwrap();
        }
        let start = GridCell::new2(start_x, start_y);
        let goal = GridCell::new2(goal_x, goal_y);
        if grid.is_blocked(start) || grid.is_blocked(goal) {
            let outcome = grid.find_path(start, goal, SearchOptions::default());
            prop_assert!(outcome.path().is_none());
            return Ok(());
        }
        let options = SearchOptions { max_visited: 100_000, ..Default::default() };
        let a = grid.find_path(start, goal, options.clone());
        let d = grid.find_path_dijkstra(start, goal, options);
        match (a, d) {
            (SearchOutcome::Found(a), SearchOutcome::Found(d)) => {
                prop_assert!((a.cost - d.cost).abs() < 1e-3);
                prop_assert_eq!(a.nodes.first(), Some(&start));
                prop_assert_eq!(a.nodes.last(), Some(&goal));
                for cell in &a.nodes {
                    prop_assert!(!grid.is_blocked(*cell));
                }
            }
            (SearchOutcome::NotFound { .. }, SearchOutcome::NotFound { .. }) => {}
            other => prop_assert!(false, "path mismatch: {:?}", other),
        }
    }

    #[test]
    fn blocking_never_creates_an_invalid_path(
        blocked in proptest::collection::vec(any::<bool>(), 8 * 8),
        update_x in 0i32..8,
        update_y in 0i32..8,
        block in any::<bool>(),
    ) {
        let mut grid = Grid::<2>::from_blocked([8, 8], blocked).unwrap();
        grid.set_blocked(GridCell::new2(update_x, update_y), block).unwrap();
        let outcome = grid.find_path(
            GridCell::new2(0, 0),
            GridCell::new2(7, 7),
            SearchOptions::default(),
        );
        if let SearchOutcome::Found(path) = outcome {
            for window in path.nodes.windows(2) {
                prop_assert!(window[0].coords != window[1].coords);
                prop_assert!(!grid.is_blocked(window[1]));
            }
        }
    }
}

#[test]
fn large_map_stress_remains_bounded_and_deterministic() {
    let mut grid = Grid::<2>::new([96, 96]).unwrap();
    let mut state = 0x1234_5678u64;
    for y in 0..96 {
        for x in 0..96 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            if state % 100 < 20 {
                grid.set_blocked(GridCell::new2(x, y), true).unwrap();
            }
        }
    }
    let mut first = Vec::new();
    for index in 0..20 {
        let start = GridCell::new2(index % 10, index);
        let goal = GridCell::new2(90, 95 - index);
        let outcome = grid.find_path(
            start,
            goal,
            SearchOptions {
                max_visited: 500_000,
                ..Default::default()
            },
        );
        first.push(match outcome {
            SearchOutcome::Found(path) => Some((path.cost, path.nodes)),
            SearchOutcome::NotFound { .. } => None,
            other => panic!("unexpected {other:?}"),
        });
    }
    for index in 0..20 {
        let start = GridCell::new2(index % 10, index);
        let goal = GridCell::new2(90, 95 - index);
        let outcome = grid.find_path(
            start,
            goal,
            SearchOptions {
                max_visited: 500_000,
                ..Default::default()
            },
        );
        let again = match outcome {
            SearchOutcome::Found(path) => Some((path.cost, path.nodes)),
            SearchOutcome::NotFound { .. } => None,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(first[index as usize], again);
    }
}

/// The same grid with dense indexing hidden, so searches use hash maps.
struct Sparse<'a>(&'a Grid<2>);
impl quasar_nav::Graph for Sparse<'_> {
    type Node = GridCell<2>;
    fn neighbors(&self, node: GridCell<2>, output: &mut Vec<quasar_nav::Neighbor<GridCell<2>>>) {
        self.0.neighbors_into(node, output);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// Flat-array search state must not change a single result: same path,
    /// same cost bits, same visited count, same outcome kind.
    #[test]
    fn dense_and_hashed_search_state_agree_exactly(
        blocked in proptest::collection::vec(prop::bool::weighted(0.3), 16 * 16),
        start_x in 0i32..16,
        start_y in 0i32..16,
        goal_x in 0i32..16,
        goal_y in 0i32..16,
        max_visited in 1usize..400,
        diagonal in any::<bool>(),
    ) {
        let mut grid = Grid::<2>::from_blocked([16, 16], blocked).unwrap();
        grid.set_diagonal(diagonal);
        let start = GridCell::new2(start_x, start_y);
        let goal = GridCell::new2(goal_x, goal_y);
        let options = SearchOptions { max_visited, ..Default::default() };
        let heuristic = |node| grid.heuristic(node, goal);
        let dense = quasar_nav::astar(&grid, start, goal, heuristic, options.clone());
        let hashed = quasar_nav::astar(&Sparse(&grid), start, goal, heuristic, options);
        match (&dense, &hashed) {
            (SearchOutcome::Found(a), SearchOutcome::Found(b)) => {
                prop_assert_eq!(&a.nodes, &b.nodes);
                prop_assert_eq!(a.cost.to_bits(), b.cost.to_bits());
                prop_assert_eq!(a.visited, b.visited);
            }
            _ => prop_assert_eq!(dense, hashed),
        }
    }
}
