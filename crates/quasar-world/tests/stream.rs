use quasar_world::*;

const PLAYER: TicketKind = TicketKind::new("player");
const FORCED: TicketKind = TicketKind::new("forced");

fn config(budget: Budget) -> StreamConfig {
    StreamConfig {
        neighborhood: Neighborhood::Plane,
        max_level: 10,
        load_level: 8,
        budget,
    }
}

#[test]
fn loads_go_strongest_first_then_in_cell_order() {
    let mut s = Streamer::new(config(Budget {
        loads_per_update: 4,
        ..Budget::default()
    }));
    s.add_source(PLAYER, Cell::planar(0, 0), 1);
    let first = s.update(1);
    assert_eq!(
        first.load,
        vec![
            Cell::planar(0, 0),
            Cell::planar(-1, -1),
            Cell::planar(-1, 0),
            Cell::planar(-1, 1)
        ]
    );
    assert!(first.unload.is_empty());
    let second = s.update(2);
    assert_eq!(second.load.len(), 4);
    let third = s.update(3);
    assert_eq!(third.load, vec![Cell::planar(1, 1)]);
    assert!(s.update(4).load.is_empty());
    assert_eq!(s.stats().resident, 9);
    assert_eq!(s.stats().loading, 9);
}

#[test]
fn unloads_go_weakest_first_and_are_capped() {
    let mut s = Streamer::new(config(Budget {
        unloads_per_update: 3,
        ..Budget::default()
    }));
    let t = s.add_source(PLAYER, Cell::planar(0, 0), 2);
    assert_eq!(s.update(1).load.len(), 25);
    // Shrink to radius 1: the 16 outer cells go, but only 3 per update.
    s.move_ticket(t, Cell::planar(0, 0), s.config().source_level(1));
    let plan = s.update(2);
    assert_eq!(
        plan.unload,
        vec![
            Cell::planar(-2, -2),
            Cell::planar(-2, -1),
            Cell::planar(-2, 0)
        ]
    );
    // Removing the ticket entirely makes every cell levelless; they unload
    // before cells that merely dropped below the load level.
    s.remove_ticket(t);
    let plan = s.update(3);
    assert_eq!(plan.unload.len(), 3);
    let mut total = 6;
    while s.stats().resident > 0 {
        total += s.update(4).unload.len();
    }
    assert_eq!(total, 25);
}

#[test]
fn the_memory_budget_keeps_the_cells_nearest_the_sources() {
    let budget = Budget {
        max_cells: Some(12),
        ..Budget::default()
    };
    let mut s = Streamer::new(config(budget));
    let a = s.add_source(PLAYER, Cell::planar(0, 0), 2);
    let plan = s.update(1);
    // 25 wanted, 12 fit: the 9 strongest plus 3 of the ring, in cell order.
    assert_eq!(plan.load.len(), 12);
    assert!(
        plan.load[..9]
            .iter()
            .all(|c| c.chebyshev(Cell::planar(0, 0)) <= 1)
    );
    assert_eq!(s.stats().over_budget, 13);

    // A forced cell far away at level 7 outranks the outer ring (level 8):
    // the last resident ring cell in cell order is evicted for it.
    s.add_ticket(FORCED, Cell::planar(40, 40), 7);
    let plan = s.update(2);
    assert_eq!(plan.unload, vec![Cell::planar(-2, 0)]);
    assert_eq!(plan.load, vec![Cell::planar(40, 40)]);
    assert_eq!(s.stats().resident, 12);
    s.remove_ticket(a);
    let plan = s.update(3);
    assert!(
        plan.unload
            .iter()
            .all(|c| c.chebyshev(Cell::planar(0, 0)) <= 2)
    );
}

#[test]
fn byte_budgets_use_reported_costs_and_loads_wait_for_evictions() {
    let budget = Budget {
        max_bytes: Some(1_000),
        estimated_cell_bytes: 100,
        unloads_per_update: 1,
        max_in_flight: 2,
        ..Budget::default()
    };
    let mut s = Streamer::new(config(budget));
    s.add_source(PLAYER, Cell::planar(0, 0), 1);
    let plan = s.update(1);
    assert_eq!(plan.load.len(), 2, "in-flight limit");
    for c in plan.load {
        s.complete(c, 300);
    }
    let plan = s.update(2);
    // 600 bytes resident; two more at an estimated 100 each fit.
    assert_eq!(plan.load.len(), 2);
    for c in &plan.load {
        s.complete(*c, 300);
    }
    // 1,200 bytes: over budget, the weakest resident cell is evicted, one
    // per update.
    let plan = s.update(3);
    assert_eq!(plan.unload.len(), 1);
    assert!(plan.load.is_empty(), "no room until evictions finish");
    assert!(s.stats().resident_bytes <= 1_000);
}

#[test]
fn failed_loads_retry_and_late_completions_are_ignored() {
    let mut s = Streamer::new(config(Budget::default()));
    let t = s.add_source(PLAYER, Cell::planar(0, 0), 0);
    assert_eq!(s.update(1).load, vec![Cell::planar(0, 0)]);
    s.fail(Cell::planar(0, 0));
    assert_eq!(s.update(2).load, vec![Cell::planar(0, 0)]);
    s.remove_ticket(t);
    assert_eq!(s.update(3).unload, vec![Cell::planar(0, 0)]);
    assert!(!s.complete(Cell::planar(0, 0), 10));
}

#[test]
fn a_ladder_names_statuses() {
    // A game's own statuses: simulated near the source, generated further
    // out, then only kept in the graph.
    let ladder = StatusLadder::new([
        (31, "entity_ticking"),
        (32, "block_ticking"),
        (33, "full"),
        (44, "inaccessible"),
    ]);
    let mut s = Streamer::new(StreamConfig::new(Neighborhood::Columns, 33, 11));
    s.add_ticket(PLAYER, Cell::column(0, 0), 31);
    s.update(1);
    let status = |x| ladder.status(s.level(Cell::column(x, 0)));
    assert_eq!(status(0), Some("entity_ticking"));
    assert_eq!(status(1), Some("block_ticking"));
    assert_eq!(status(2), Some("full"));
    assert_eq!(status(3), Some("inaccessible"));
    assert_eq!(status(14), None);
    assert!(s.is_wanted(Cell::column(2, 0)));
    assert!(!s.is_wanted(Cell::column(3, 0)));
}

/// Two players walking, a forced cell, a portal ticket and a tight budget:
/// the full plan sequence must be the same every run.
fn scripted_run() -> String {
    let mut s = Streamer::new(StreamConfig {
        budget: Budget {
            loads_per_update: 7,
            unloads_per_update: 5,
            max_in_flight: 20,
            max_cells: Some(150),
            ..Budget::default()
        },
        ..StreamConfig::new(Neighborhood::Columns, 33, 11)
    });
    let portal = TicketKind::expiring("portal", 40);
    let a = s.add_source(PLAYER, Cell::column(0, 0), 4);
    let b = s.add_source(PLAYER, Cell::column(20, -3), 6);
    s.add_ticket(FORCED, Cell::column(-30, 12), 31);
    let mut plans = Vec::new();
    for tick in 1..=200u64 {
        let t = tick as i32;
        s.move_ticket(a, Cell::column(t / 3, t / 5), s.config().source_level(4));
        s.move_ticket(b, Cell::column(20 - t / 4, -3), s.config().source_level(6));
        if tick == 50 {
            s.add_ticket(portal, Cell::column(100, 100), 30);
        }
        let plan = s.update(tick);
        // Loads complete at once, in plan order.
        for c in &plan.load {
            s.complete(*c, 1);
        }
        plans.push(plan);
    }
    serde_json::to_string(&plans).unwrap()
}

#[test]
fn streaming_is_deterministic() {
    let a = scripted_run();
    let b = scripted_run();
    assert_eq!(a, b);
    assert!(a.len() > 10_000);
}
