use quasar_world::*;

const PLAYER: TicketKind = TicketKind::new("player");
const PORTAL: TicketKind = TicketKind::expiring("portal", 300);

#[test]
fn levels_grow_by_one_per_chebyshev_step() {
    let mut g = DistanceGraph::new(Neighborhood::Columns, 44);
    let center = Cell::column(3, -2);
    g.add_ticket(PLAYER, center, 31);
    assert_eq!(g.level(center), Some(31));
    assert_eq!(g.level(Cell::column(4, -1)), Some(32)); // diagonal is one step
    assert_eq!(g.level(Cell::column(3 + 13, -2 - 5)), Some(44));
    assert_eq!(g.level(Cell::column(3 + 14, -2)), None);
    // Columns ignore y.
    assert_eq!(g.level(Cell::new(3, 7, -2)), None);
    assert_eq!(g.len(), 27 * 27);
    for (cell, level) in g.cells() {
        assert_eq!(level, 31 + cell.chebyshev(center));
    }
}

#[test]
fn the_strongest_ticket_wins_and_removal_restores_the_rest() {
    let mut g = DistanceGraph::new(Neighborhood::Plane, 40);
    let weak = g.add_ticket(PLAYER, Cell::planar(0, 0), 33);
    let strong = g.add_ticket(PLAYER, Cell::planar(4, 0), 30);
    assert_eq!(g.level(Cell::planar(0, 0)), Some(33));
    assert_eq!(g.level(Cell::planar(1, 0)), Some(33));
    assert_eq!(g.level(Cell::planar(2, 0)), Some(32));
    g.drain_changes();
    g.remove_ticket(strong).unwrap();
    assert_eq!(g.level(Cell::planar(2, 0)), Some(35));
    assert_eq!(g.level(Cell::planar(4, 0)), Some(37));
    assert_eq!(g.cells(), g.recompute());
    let changes = g.drain_changes();
    assert!(changes.windows(2).all(|w| w[0].cell < w[1].cell));
    assert!(changes.iter().all(|c| c.old != c.new));
    g.remove_ticket(weak).unwrap();
    assert!(g.is_empty());
    assert!(g.remove_ticket(weak).is_none());
}

#[test]
fn equal_tickets_on_one_cell_hold_it_until_the_last_goes() {
    let mut g = DistanceGraph::new(Neighborhood::Columns, 40);
    let a = g.add_ticket(PLAYER, Cell::column(0, 0), 35);
    let b = g.add_ticket(PLAYER, Cell::column(0, 0), 35);
    g.remove_ticket(a);
    assert_eq!(g.level(Cell::column(5, 5)), Some(40));
    g.remove_ticket(b);
    assert!(g.is_empty());
}

#[test]
fn expiring_tickets_leave_at_their_tick() {
    let mut g = DistanceGraph::new(Neighborhood::Columns, 33);
    g.advance(100);
    let portal = g.add_ticket(PORTAL, Cell::column(9, 9), 30);
    let held = g.add_ticket(PLAYER, Cell::column(0, 0), 33);
    assert_eq!(g.ticket(portal).unwrap().expires_at, Some(400));
    assert!(g.advance(399).is_empty());
    let expired = g.advance(400);
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].0, portal);
    assert_eq!(g.cells(), vec![(Cell::column(0, 0), 33)]);
    assert!(g.ticket(held).is_some());
}

#[test]
fn moving_a_ticket_keeps_its_id() {
    let mut g = DistanceGraph::new(Neighborhood::Volume, 34);
    let t = g.add_ticket(PLAYER, Cell::new(0, 0, 0), 33);
    assert_eq!(g.len(), 27);
    assert!(g.move_ticket(t, Cell::new(10, 0, 0), 32));
    assert_eq!(g.ticket(t).unwrap().cell, Cell::new(10, 0, 0));
    assert_eq!(g.level(Cell::new(0, 0, 0)), None);
    assert_eq!(g.len(), 125);
    assert_eq!(g.cells(), g.recompute());
}

/// Small deterministic generator for the stress test.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn stress(neighborhood: Neighborhood, seed: u64) -> Vec<LevelChange> {
    let mut rng = Lcg(seed);
    let mut g = DistanceGraph::new(neighborhood, 12);
    let mut live: Vec<TicketId> = Vec::new();
    let mut log = Vec::new();
    for step in 0..200 {
        let op = rng.next(10);
        if op < 4 || live.is_empty() {
            let c = |r: &mut Lcg| r.next(17) as i32 - 8;
            let cell = Cell::new(c(&mut rng), c(&mut rng), c(&mut rng));
            let level = 7 + rng.next(6) as u32;
            live.push(g.add_ticket(PLAYER, cell, level));
        } else if op < 8 || live.len() > 12 {
            let i = rng.next(live.len() as u64) as usize;
            g.remove_ticket(live.swap_remove(i));
        } else {
            let i = rng.next(live.len() as u64) as usize;
            let c = |r: &mut Lcg| r.next(17) as i32 - 8;
            let cell = Cell::new(c(&mut rng), c(&mut rng), c(&mut rng));
            g.move_ticket(live[i], cell, 7 + rng.next(6) as u32);
        }
        if step % 4 == 3 {
            assert_eq!(g.cells(), g.recompute(), "{neighborhood:?} step {step}");
        }
        log.extend(g.drain_changes());
    }
    log
}

#[test]
fn incremental_updates_match_a_full_recompute() {
    for neighborhood in [
        Neighborhood::Columns,
        Neighborhood::Plane,
        Neighborhood::Volume,
    ] {
        for seed in 1..4 {
            let a = stress(neighborhood, seed);
            let b = stress(neighborhood, seed);
            assert_eq!(a, b, "change lists are reproducible");
        }
    }
}

/// Random ticket edits on a deferred graph, run in batches with small
/// budgets, compared with an immediate graph after each batch.
fn deferred_stress(neighborhood: Neighborhood, seed: u64) -> Vec<LevelChange> {
    let mut rng = Lcg(seed);
    let mut deferred = DistanceGraph::with_mode(neighborhood, 12, UpdateMode::Deferred);
    deferred.set_write_log(true);
    let mut immediate = DistanceGraph::new(neighborhood, 12);
    let mut live: Vec<TicketId> = Vec::new();
    let mut log = Vec::new();
    for step in 0..40 {
        for _ in 0..1 + rng.next(3) {
            let c = |r: &mut Lcg| r.next(17) as i32 - 8;
            if rng.next(10) < 5 || live.is_empty() {
                let cell = Cell::new(c(&mut rng), c(&mut rng), c(&mut rng));
                let level = 7 + rng.next(6) as u32;
                let id = deferred.add_ticket(PLAYER, cell, level);
                assert_eq!(immediate.add_ticket(PLAYER, cell, level), id);
                live.push(id);
            } else {
                let i = rng.next(live.len() as u64) as usize;
                let id = live.swap_remove(i);
                deferred.remove_ticket(id);
                immediate.remove_ticket(id);
            }
        }
        // Spread the run over several small budgets.
        let mut runs = 0;
        while deferred.has_work() {
            let left = deferred.run(1 + rng.next(40) as usize);
            assert!(left == 0 || !deferred.has_work());
            runs += 1;
            assert!(runs < 100_000, "deferred run does not converge");
        }
        assert_eq!(
            deferred.cells(),
            immediate.cells(),
            "{neighborhood:?} step {step}"
        );
        // Net changes match the write log replayed.
        let writes = deferred.drain_writes();
        let mut net = std::collections::BTreeMap::new();
        for w in &writes {
            net.entry(w.cell).or_insert(w.old);
        }
        let changes = deferred.drain_changes();
        for change in &changes {
            assert_eq!(net.get(&change.cell), Some(&change.old));
        }
        immediate.drain_changes();
        log.extend(writes);
    }
    log
}

#[test]
fn deferred_runs_converge_to_the_immediate_levels() {
    for neighborhood in [
        Neighborhood::Columns,
        Neighborhood::Plane,
        Neighborhood::Volume,
    ] {
        for seed in 1..3 {
            let a = deferred_stress(neighborhood, seed);
            let b = deferred_stress(neighborhood, seed);
            assert_eq!(a, b, "write logs are reproducible");
        }
    }
}

#[test]
fn deferred_edits_wait_for_run_and_log_every_write() {
    let mut g = DistanceGraph::with_mode(Neighborhood::Columns, 3, UpdateMode::Deferred);
    g.set_write_log(true);
    let a = g.add_ticket(PLAYER, Cell::column(0, 0), 2);
    assert_eq!(g.level(Cell::column(0, 0)), None);
    assert!(g.has_work());
    // One unit sets the ticket cell; its neighbors then wait in bucket 3.
    assert_eq!(g.run(1), 0);
    assert_eq!(g.level(Cell::column(0, 0)), Some(2));
    assert_eq!(g.pending(), 8);
    assert_eq!(g.run(100), 92);
    assert!(!g.has_work());
    assert_eq!(g.len(), 9);
    let writes = g.drain_writes();
    assert_eq!(writes.len(), 9);
    // Bucket FIFO: neighbors in Neighborhood::neighbors order.
    let order: Vec<Cell> = writes.iter().map(|w| w.cell).collect();
    let mut expected = vec![Cell::column(0, 0)];
    expected.extend(Neighborhood::Columns.neighbors(Cell::column(0, 0)));
    assert_eq!(order, expected);
    // Removing it raises every cell to "no level"; a stronger ticket added
    // in the same batch wins without the cell ever being cleared.
    g.remove_ticket(a);
    let b = g.add_ticket(PLAYER, Cell::column(1, 0), 2);
    g.run(usize::MAX);
    assert_eq!(g.cells(), g.recompute());
    let writes = g.drain_writes();
    assert!(
        writes
            .iter()
            .all(|w| w.cell != Cell::column(1, 0) || w.new == Some(2))
    );
    g.remove_ticket(b);
    // Switching to immediate finishes queued work first.
    g.set_mode(UpdateMode::Immediate);
    assert!(g.is_empty() && !g.has_work());
    g.set_write_log(false);
    g.add_ticket(PLAYER, Cell::column(0, 0), 3);
    assert_eq!(g.len(), 1);
    assert!(g.drain_writes().is_empty());
}

#[test]
fn change_tracking_can_be_turned_off_for_write_log_readers() {
    let mut g = DistanceGraph::with_mode(Neighborhood::Columns, 6, UpdateMode::Deferred);
    g.set_write_log(true);
    g.set_change_tracking(false);
    let id = g.add_ticket(PLAYER, Cell::column(0, 0), 3);
    g.run(usize::MAX);
    assert!(g.drain_changes().is_empty());
    assert_eq!(g.drain_writes().len(), g.len());
    g.set_change_tracking(true);
    g.remove_ticket(id);
    g.run(usize::MAX);
    assert_eq!(g.drain_changes().len(), 49);
    assert!(g.is_empty() && g.cells().is_empty());
}
