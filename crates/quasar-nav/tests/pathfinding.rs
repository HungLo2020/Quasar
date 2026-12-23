use quasar_nav::{Graph, Grid, GridCell, Neighbor, SearchOptions, SearchOutcome, astar, dijkstra};
use std::sync::{Arc, atomic::AtomicBool};

struct Chain(usize);
impl Graph for Chain {
    type Node = usize;
    fn neighbors(&self, node: usize, output: &mut Vec<Neighbor<usize>>) {
        if node + 1 < self.0 {
            output.push(Neighbor::new(node + 1, 1.0));
        }
        if node > 0 {
            output.push(Neighbor::new(node - 1, 1.0));
        }
    }
}

#[test]
fn generic_astar_and_dijkstra_find_optimal_chain_paths() {
    let graph = Chain(12);
    let a = astar(
        &graph,
        0,
        11,
        |node| (11 - node) as f32,
        SearchOptions::default(),
    )
    .path()
    .unwrap();
    let d = dijkstra(&graph, 0, 11, SearchOptions::default())
        .path()
        .unwrap();
    assert_eq!(a, d);
    assert_eq!(a.nodes.len(), 12);
    assert_eq!(a.cost, 11.0);
    assert!(matches!(
        astar(
            &graph,
            0,
            11,
            |_| 0.0,
            SearchOptions {
                max_visited: 2,
                ..Default::default()
            }
        ),
        SearchOutcome::LimitReached { .. }
    ));
}

#[test]
fn cost_budgets_return_limit_reached() {
    let graph = Chain(20);
    let outcome = astar(
        &graph,
        0,
        19,
        |_| 0.0,
        SearchOptions {
            max_cost: 5.0,
            ..SearchOptions::default()
        },
    );
    assert!(matches!(outcome, SearchOutcome::LimitReached { .. }));
}

#[test]
fn cancellation_is_checked_before_searching() {
    let graph = Chain(100);
    let cancel = Arc::new(AtomicBool::new(true));
    let outcome = astar(
        &graph,
        0,
        99,
        |_| 0.0,
        SearchOptions::default().with_cancel(cancel),
    );
    assert!(matches!(outcome, SearchOutcome::Cancelled { visited: 0 }));
}

#[test]
fn grid_astar_and_dijkstra_agree_and_respect_blocked_goals() {
    let mut grid = Grid::<2>::new([12, 9]).unwrap();
    for y in 0..9 {
        if y != 4 {
            grid.set_blocked(GridCell::new2(6, y), true).unwrap();
        }
    }
    let start = GridCell::new2(0, 0);
    let goal = GridCell::new2(11, 8);
    let a = grid.find_path(start, goal, SearchOptions::default());
    let d = grid.find_path_dijkstra(start, goal, SearchOptions::default());
    let (Some(a), Some(d)) = (a.path(), d.path()) else {
        panic!("expected paths");
    };
    assert!((a.cost - d.cost).abs() < 1e-4);
    assert!(a.cost < f64::INFINITY);
    assert!(a.nodes.iter().all(|cell| !grid.is_blocked(*cell)));

    grid.set_blocked(goal, true).unwrap();
    assert!(matches!(
        grid.find_path(start, goal, SearchOptions::default()),
        SearchOutcome::NotFound { .. }
    ));
}

#[test]
fn dynamic_obstacles_invalidate_paths_and_the_version() {
    let mut grid = Grid::<2>::new([10, 10]).unwrap();
    let start = GridCell::new2(0, 0);
    let goal = GridCell::new2(9, 9);
    let version = grid.version();
    assert!(
        grid.find_path(start, goal, SearchOptions::default())
            .path()
            .is_some()
    );
    for y in 0..10 {
        grid.set_blocked(GridCell::new2(5, y), true).unwrap();
    }
    assert!(grid.version() > version);
    assert!(matches!(
        grid.find_path(start, goal, SearchOptions::default()),
        SearchOutcome::NotFound { .. }
    ));
    grid.set_blocked(GridCell::new2(5, 5), false).unwrap();
    let path = grid
        .find_path(start, goal, SearchOptions::default())
        .path()
        .unwrap();
    assert!(path.nodes.contains(&GridCell::new2(5, 5)));
}

#[test]
fn astar_uses_the_goal_heuristic_instead_of_expanding_the_whole_grid() {
    let grid = Grid::<2>::new([64, 64]).unwrap();
    let start = GridCell::new2(0, 0);
    let goal = GridCell::new2(63, 63);
    let a = grid
        .find_path(start, goal, SearchOptions::default())
        .path()
        .unwrap();
    let d = grid
        .find_path_dijkstra(start, goal, SearchOptions::default())
        .path()
        .unwrap();
    assert!(
        a.visited <= a.nodes.len() + 2,
        "A* visited {} for {} nodes",
        a.visited,
        a.nodes.len()
    );
    assert!(d.visited > a.visited);
    assert!((a.cost - d.cost).abs() < 1e-6);
}

#[test]
fn weighted_costs_prefer_the_cheap_route() {
    let mut grid = Grid::<2>::new([5, 5]).unwrap();
    // Make the central row expensive but passable; the path should go around.
    for x in 0..5 {
        grid.set_cost(GridCell::new2(x, 2), 20.0).unwrap();
    }
    let path = grid
        .find_path(
            GridCell::new2(0, 2),
            GridCell::new2(4, 2),
            SearchOptions::default(),
        )
        .path()
        .unwrap();
    assert!(path.cost < 60.0);
    assert!(
        path.nodes
            .iter()
            .all(|cell| cell.coords[1] != 2 || cell.coords[0] == 0 || cell.coords[0] == 4)
    );
}

#[test]
fn diagonal_corner_policy_is_explicit() {
    let mut grid = Grid::<2>::new([3, 3]).unwrap();
    grid.set_blocked(GridCell::new2(1, 0), true).unwrap();
    grid.set_blocked(GridCell::new2(0, 1), true).unwrap();
    grid.set_corner_cutting(true);
    assert!(
        grid.find_path(
            GridCell::new2(0, 0),
            GridCell::new2(1, 1),
            SearchOptions::default()
        )
        .path()
        .is_some()
    );
    grid.set_corner_cutting(false);
    assert!(matches!(
        grid.find_path(
            GridCell::new2(0, 0),
            GridCell::new2(1, 1),
            SearchOptions::default()
        ),
        SearchOutcome::NotFound { .. }
    ));
}

#[test]
fn smoothing_collapses_navigable_straight_runs() {
    let grid = Grid::<2>::new([9, 9]).unwrap();
    let path = grid
        .find_path(
            GridCell::new2(0, 0),
            GridCell::new2(8, 0),
            SearchOptions::default(),
        )
        .path()
        .unwrap();
    let smoothed = quasar_nav::smooth_path(&path.nodes, |a, b| grid.line_of_sight(a, b));
    assert_eq!(smoothed, vec![GridCell::new2(0, 0), GridCell::new2(8, 0)]);
    let outcome = grid.find_smoothed_path(
        GridCell::new2(0, 0),
        GridCell::new2(8, 8),
        SearchOptions::default(),
    );
    let smoothed = outcome.path().unwrap();
    assert_eq!(smoothed.nodes.len(), 2);
}

#[test]
fn three_dimensional_voxel_paths_work() {
    let mut grid = Grid::<3>::new([8, 6, 5]).unwrap();
    for x in 0..8 {
        for z in 0..5 {
            if x != 4 {
                grid.set_blocked(GridCell::new3(x, 2, z), true).unwrap();
            }
        }
    }
    let path = grid
        .find_path(
            GridCell::new3(0, 0, 0),
            GridCell::new3(7, 5, 4),
            SearchOptions::default(),
        )
        .path()
        .unwrap();
    assert_eq!(path.nodes.first(), Some(&GridCell::new3(0, 0, 0)));
    assert_eq!(path.nodes.last(), Some(&GridCell::new3(7, 5, 4)));
    assert!(path.nodes.iter().all(|cell| !grid.is_blocked(*cell)));
}

#[test]
fn repeated_multi_agent_requests_are_deterministic() {
    let mut grid = Grid::<2>::new([30, 30]).unwrap();
    for y in 5..25 {
        grid.set_blocked(GridCell::new2(15, y), true).unwrap();
    }
    let mut first = Vec::new();
    for index in 0..20 {
        let start = GridCell::new2(index % 10, index);
        let goal = GridCell::new2(25, 29 - index);
        first.push(
            grid.find_path(start, goal, SearchOptions::default())
                .path()
                .unwrap()
                .nodes,
        );
    }
    for index in 0..20 {
        let start = GridCell::new2(index % 10, index);
        let goal = GridCell::new2(25, 29 - index);
        let again = grid
            .find_path(start, goal, SearchOptions::default())
            .path()
            .unwrap()
            .nodes;
        assert_eq!(first[index as usize], again);
    }
}

#[test]
fn every_diagonal_direction_is_available_so_paths_are_symmetric() {
    // Regression: the all-negative offset (-1, -1[, -1]) used to be skipped.
    let grid = quasar_nav::Grid::<2>::new([3, 3]).unwrap();
    let a = quasar_nav::GridCell::new2(0, 0);
    let b = quasar_nav::GridCell::new2(2, 2);
    let options = quasar_nav::SearchOptions::default;
    let forward = grid.find_path(a, b, options()).path().unwrap();
    let backward = grid.find_path(b, a, options()).path().unwrap();
    assert!((forward.cost - backward.cost).abs() < 1e-6);
    assert_eq!(backward.nodes.len(), 3);
    let mut neighbors = Vec::new();
    grid.neighbors_into(quasar_nav::GridCell::new2(1, 1), &mut neighbors);
    assert_eq!(neighbors.len(), 8);
    let grid3 = quasar_nav::Grid::<3>::new([3, 3, 3]).unwrap();
    let mut neighbors3 = Vec::new();
    grid3.neighbors_into(quasar_nav::GridCell::new3(1, 1, 1), &mut neighbors3);
    assert_eq!(neighbors3.len(), 26);
}

#[test]
fn toward_goes_as_near_as_it_can() {
    use quasar_nav::astar_toward;
    let to = |goal: usize| {
        astar_toward(
            &Chain(12),
            2,
            Some(goal),
            |node| goal.abs_diff(node) as f32,
            SearchOptions::default(),
        )
        .unwrap()
    };
    let found = to(5);
    assert!(found.reached);
    assert_eq!(found.path.nodes, [2, 3, 4, 5]);
    // The chain ends at 11.
    let short = to(20);
    assert!(!short.reached);
    assert_eq!(short.path.nodes.last(), Some(&11));
    assert_eq!(short.path.cost, 9.0);
    let cancel = SearchOptions::default().with_cancel(Arc::new(AtomicBool::new(true)));
    assert!(astar_toward(&Chain(12), 2, Some(5), |_| 0.0, cancel).is_none());
}

fn cell(x: i32, y: i32) -> GridCell<2> {
    GridCell::new2(x, y)
}

#[test]
fn a_line_does_not_cut_corners_the_grid_forbids() {
    let mut grid = Grid::<2>::new([4, 4]).unwrap();
    grid.set_blocked(cell(0, 1), true).unwrap();
    assert!(!grid.line_of_sight(cell(0, 0), cell(1, 1)));
    assert!(!grid.line_of_sight(cell(1, 1), cell(0, 0)));
    let path = grid
        .find_smoothed_path(cell(0, 0), cell(1, 1), SearchOptions::default())
        .path()
        .unwrap();
    assert_eq!(path.nodes, [cell(0, 0), cell(1, 0), cell(1, 1)]);
    grid.set_corner_cutting(true);
    assert!(grid.line_of_sight(cell(0, 0), cell(1, 1)));
}

#[test]
fn a_line_sees_every_cell_it_passes_through() {
    // It clips (6, 2) for less than a hundredth of its way.
    let mut grid = Grid::<2>::new([32, 8]).unwrap();
    assert!(grid.line_of_sight(cell(0, 0), cell(17, 4)));
    grid.set_blocked(cell(6, 2), true).unwrap();
    assert!(!grid.line_of_sight(cell(0, 0), cell(17, 4)));
    assert!(!grid.line_of_sight(cell(17, 4), cell(0, 0)));
}

#[test]
fn smoothing_stays_out_of_dear_ground() {
    let mut grid = Grid::<2>::new([11, 5]).unwrap();
    for x in 2..9 {
        for y in 0..3 {
            grid.set_cost(cell(x, y), 10.0).unwrap();
        }
    }
    let (from, to) = (cell(0, 1), cell(10, 1));
    let options = SearchOptions::default();
    let plain = grid.find_path(from, to, options.clone()).path().unwrap();
    let smooth = grid.find_smoothed_path(from, to, options).path().unwrap();
    assert!(smooth.nodes.len() < plain.nodes.len());
    for pair in smooth.nodes.windows(2) {
        assert!(
            pair.iter().all(|c| grid.cost(*c) == Some(1.0)),
            "{:?}",
            smooth.nodes
        );
    }
    assert!(smooth.nodes.len() > 2, "{:?}", smooth.nodes);
}

#[test]
fn a_smoothed_path_costs_what_its_way_costs() {
    let grid = Grid::<2>::new([9, 9]).unwrap();
    let path = grid
        .find_smoothed_path(cell(0, 0), cell(8, 8), SearchOptions::default())
        .path()
        .unwrap();
    assert!(
        (path.cost - 8.0 * 2f64.sqrt()).abs() < 1e-3,
        "{}",
        path.cost
    );
}

#[test]
fn a_cheap_road_is_worth_a_detour() {
    let mut grid = Grid::<2>::new([11, 5]).unwrap();
    for x in 0..11 {
        grid.set_cost(cell(x, 3), 0.1).unwrap();
    }
    let (from, to) = (cell(0, 0), cell(10, 0));
    let options = SearchOptions::default();
    let found = grid.find_path(from, to, options.clone()).path().unwrap();
    let best = grid.find_path_dijkstra(from, to, options).path().unwrap();
    assert!((found.cost - best.cost).abs() < 1e-3);
    assert!(found.nodes.contains(&cell(5, 3)));
}
