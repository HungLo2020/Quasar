//! Budgets under concurrency.
use quasar_memory::MemoryBudget;

#[test]
fn concurrent_charges_never_exceed_a_limit_and_all_come_back() {
    let budget = MemoryBudget::new();
    budget.set_limit("chunks", 10_000);
    std::thread::scope(|s| {
        for _ in 0..8 {
            let budget = budget.clone();
            s.spawn(move || {
                let mut held = Vec::new();
                for i in 0..2000u64 {
                    if let Ok(c) = budget.try_charge("chunks", 100 + i % 7) {
                        held.push(c);
                    }
                    if held.len() > 5 {
                        held.remove(0);
                    }
                    assert!(budget.current("chunks") <= 10_000);
                }
            });
        }
    });
    let report = budget.report();
    let c = &report.categories[0];
    assert_eq!(c.current, 0, "every charge came back");
    assert!(c.peak <= 10_000 && c.peak > 0);
    assert!(!c.exceeded());
    assert!(report.exceeded().is_empty());
}

#[test]
fn forced_charges_and_resizes_report_overruns() {
    let budget = MemoryBudget::new();
    budget.set_limit("textures", 1000);
    let mut t = budget.charge("textures", 900);
    t.resize(1500);
    assert_eq!(budget.current("textures"), 1500);
    let report = budget.report();
    assert_eq!(report.categories[0].overruns, 1);
    assert_eq!(report.exceeded().len(), 1);
    assert!(
        report
            .to_text()
            .contains("textures 1500/1000 (peak 1500) OVER")
    );
    t.resize(200);
    budget.reset_peaks();
    assert!(budget.report().exceeded().is_empty());
    drop(t);
    assert_eq!(budget.current("textures"), 0);
    let err = budget.try_charge("textures", 1001).unwrap_err();
    assert_eq!((err.requested, err.limit), (1001, 1000));
    // Unlimited categories never refuse.
    assert!(budget.try_charge("audio", u64::MAX / 2).is_ok());
}
