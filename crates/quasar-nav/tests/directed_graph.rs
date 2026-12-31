use quasar_nav::{Graph, Neighbor, SearchOptions, SearchOutcome, astar, dijkstra};

const N: usize = 8;
type Edges = [[Option<f32>; N]; N];

struct Directed<'a> {
    edges: &'a Edges,
    dense: bool,
}

impl Graph for Directed<'_> {
    type Node = usize;

    fn neighbors(&self, node: usize, output: &mut Vec<Neighbor<usize>>) {
        for (to, cost) in self.edges[node].iter().enumerate() {
            if let Some(cost) = cost {
                output.push(Neighbor::new(to, *cost));
            }
        }
    }

    fn dense_len(&self) -> usize {
        if self.dense { N } else { 0 }
    }

    fn dense_index(&self, node: usize) -> Option<usize> {
        (self.dense && node < N).then_some(node)
    }

    fn dense_node(&self, index: usize) -> Option<usize> {
        self.dense_index(index)
    }
}

// Independent all-pairs oracle: neither the engine's neighbor generation nor
// its priority queue, heuristic or shared A*/Dijkstra search is used here.
fn shortest_costs(edges: &Edges) -> [[f64; N]; N] {
    let mut costs = [[f64::INFINITY; N]; N];
    for from in 0..N {
        costs[from][from] = 0.0;
        for to in 0..N {
            if let Some(cost) = edges[from][to]
                && cost.is_finite()
                && cost >= 0.0
            {
                costs[from][to] = costs[from][to].min(f64::from(cost));
            }
        }
    }
    for via in 0..N {
        for from in 0..N {
            for to in 0..N {
                costs[from][to] = costs[from][to].min(costs[from][via] + costs[via][to]);
            }
        }
    }
    costs
}

fn check_outcome(
    edges: &Edges,
    from: usize,
    to: usize,
    expected: f64,
    outcome: SearchOutcome<usize>,
) {
    match outcome {
        SearchOutcome::Found(path) => {
            assert!(expected.is_finite(), "unexpected path {from}->{to}");
            assert_eq!(path.nodes.first(), Some(&from));
            assert_eq!(path.nodes.last(), Some(&to));
            assert!(path.nodes.len() <= N, "path contains a cycle");
            let actual: f64 = path
                .nodes
                .windows(2)
                .map(|p| {
                    let cost = edges[p[0]][p[1]].expect("path used an absent directed edge");
                    assert!(cost.is_finite() && cost >= 0.0, "path used an invalid edge");
                    f64::from(cost)
                })
                .sum();
            assert_eq!(actual, expected, "wrong path {from}->{to}");
            assert_eq!(path.cost, actual, "reported cost differs from its edges");
        }
        SearchOutcome::NotFound { .. } => {
            assert!(!expected.is_finite(), "missed path {from}->{to}");
        }
        other => panic!("unexpected result {from}->{to}: {other:?}"),
    }
}

#[test]
fn directed_graph_searches_match_an_independent_all_pairs_oracle() {
    let mut state = 0x8da9_7f32_u64;
    for _ in 0..16 {
        let mut edges = [[None; N]; N];
        // Keep the final vertex separate to ensure unreachable pairs, with
        // unequal directed edges and occasional free edges elsewhere.
        for (from, row) in edges.iter_mut().enumerate().take(N - 1) {
            for (to, entry) in row.iter_mut().enumerate().take(N - 1) {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                let sample = state >> 32;
                if from != to && sample % 3 == 0 {
                    *entry = Some((sample % 13) as f32);
                }
            }
        }
        let expected = shortest_costs(&edges);
        for dense in [false, true] {
            let graph = Directed {
                edges: &edges,
                dense,
            };
            for from in 0..N {
                for to in 0..N {
                    let cost = expected[from][to];
                    check_outcome(
                        &edges,
                        from,
                        to,
                        cost,
                        dijkstra(&graph, from, to, SearchOptions::default()),
                    );
                    check_outcome(
                        &edges,
                        from,
                        to,
                        cost,
                        astar(
                            &graph,
                            from,
                            to,
                            |node| {
                                let remaining = expected[node][to];
                                if remaining.is_finite() {
                                    remaining as f32
                                } else {
                                    0.0
                                }
                            },
                            SearchOptions::default(),
                        ),
                    );
                }
            }
        }
    }
}

#[test]
fn zero_cost_edges_are_valid_but_negative_and_nonfinite_edges_are_ignored() {
    let mut edges = [[None; N]; N];
    edges[0][1] = Some(0.0);
    edges[1][2] = Some(0.0);
    edges[0][2] = Some(4.0);
    edges[0][3] = Some(-1.0);
    edges[0][4] = Some(f32::NAN);
    edges[0][5] = Some(f32::INFINITY);
    for dense in [false, true] {
        let graph = Directed {
            edges: &edges,
            dense,
        };
        // Invalid heuristics must be ignored just like a zero estimate.
        for estimate in [-2.0, f32::NAN, f32::INFINITY, 0.0] {
            let path = astar(&graph, 0, 2, |_| estimate, SearchOptions::default())
                .path()
                .unwrap();
            assert_eq!(path.nodes, [0, 1, 2]);
            assert_eq!(path.cost, 0.0);
        }
        for to in 3..=5 {
            assert!(matches!(
                dijkstra(&graph, 0, to, SearchOptions::default()),
                SearchOutcome::NotFound { .. }
            ));
        }
    }
}
