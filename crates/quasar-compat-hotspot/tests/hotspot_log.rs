//! Checks `hotspot_log` against `Math.log` recorded from OpenJDK 21 on
//! x86-64 (`tests/data/LogGen.java`).
use quasar_compat_hotspot::hotspot_log;

#[test]
fn matches_recorded_math_log_bit_for_bit() {
    check(include_str!("data/hotspot_log.txt"));
    // A larger recording from LogGen.java, when given.
    if let Some(path) = std::env::var_os("HOTSPOT_LOG_DATA") {
        check(&std::fs::read_to_string(path).unwrap());
    }
}

fn check(data: &str) {
    let mut checked = 0;
    let mut wrong = Vec::new();
    for line in data.lines() {
        let (x, y) = line.split_once(':').unwrap();
        let x = f64::from_bits(x.parse::<i64>().unwrap() as u64);
        let want = y.parse::<i64>().unwrap() as u64;
        let got = hotspot_log(x).to_bits();
        // NaN payloads aside, every bit must match.
        let same = got == want || (f64::from_bits(got).is_nan() && f64::from_bits(want).is_nan());
        if !same {
            wrong.push((x, f64::from_bits(want), f64::from_bits(got)));
        }
        checked += 1;
    }
    assert!(checked > 5000);
    assert!(
        wrong.is_empty(),
        "{} of {checked} differ, first {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(5)]
    );
}
