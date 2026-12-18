//! Engine gate 4 (shooter half): 64 bots play a 60 Hz match against an
//! authoritative server over a simulated network with latency, jitter,
//! loss and duplication.

use nightwatch::net::{ArenaConfig, run_arena};

#[test]
fn gate4_sixty_four_bots_at_60_hz_over_simulated_latency() {
    let config = ArenaConfig::default();
    let report = run_arena(config);
    println!("{report:#?}");
    assert_eq!(report.connected, 64);
    assert_eq!(report.ticks, config.ticks);
    // Snapshots are unreliable; most still arrive.
    assert!(report.min_received as f64 > 0.9 * f64::from(config.ticks));
    // Redundant commands hide most loss; the rest is guessed, mispredicted
    // and corrected, and every bot ends exactly where the server has it.
    assert!(
        report.corrections <= report.missing_inputs + 64,
        "{report:?}"
    );
    assert_eq!(report.converged, 64, "{report:?}");
    // Lag compensation: shots aimed at what the shooter saw hit after the
    // server rewinds, and mostly would not without it.
    let s = report.shots;
    assert!(s.shots > 1000 && s.shots <= report.fired, "{s:?}");
    assert_eq!(s.clamped, 0, "{s:?}");
    assert!(
        f64::from(s.rewound_hits) > 0.95 * f64::from(s.shots),
        "{s:?}"
    );
    assert!(
        f64::from(s.present_hits) < 0.6 * f64::from(s.shots),
        "{s:?}"
    );
    // The server keeps up with 60 Hz (even in a debug build).
    assert!(report.server_ms_mean < 1000.0 / 60.0, "{report:?}");
    // The same seed replays the same match.
    let again = run_arena(config);
    assert_eq!(report.match_hash, again.match_hash);
}
