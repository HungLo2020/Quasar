//! Checks Minecraft's random sources against vectors recorded from a real
//! Minecraft 1.21.10 server jar on JDK 21 (x86-64 HotSpot). Regenerate with
//! `tests/data/MinecraftGen.java` (instructions in its header).
//!
//! Gaussians use `Math.log` values recorded from the same JVM (the
//! `mathlog` line), since HotSpot's log isn't part of this crate (see
//! `LogFn`).

use quasar_compat_java::*;
use std::collections::HashMap;
use std::sync::OnceLock;

fn data() -> &'static str {
    include_str!("data/minecraft_reference.txt")
}

fn logs() -> &'static HashMap<u64, u64> {
    static LOGS: OnceLock<HashMap<u64, u64>> = OnceLock::new();
    LOGS.get_or_init(|| {
        let line = data().lines().find(|l| l.starts_with("mathlog ")).unwrap();
        line.split(' ')
            .skip(1)
            .map(|p| {
                let (x, y) = p.split_once(':').unwrap();
                (
                    x.parse::<i64>().unwrap() as u64,
                    y.parse::<i64>().unwrap() as u64,
                )
            })
            .collect()
    })
}

/// `Math.log` as the JVM computed it, for the arguments the vectors need.
fn recorded_log(x: f64) -> f64 {
    let bits = logs().get(&x.to_bits()).unwrap_or_else(|| {
        panic!("no recorded Math.log({x:e}): the Gaussian drew different doubles")
    });
    f64::from_bits(*bits)
}

const BOUNDS: [i32; 9] = [1, 2, 3, 7, 10, 100, 1 << 20, 1_000_000_007, i32::MAX];

/// Replays the draw tags of one line.
fn check(r: &mut dyn MinecraftRandomSource, words: &[&str], what: &str) -> usize {
    let mut bound = BOUNDS.iter().cycle();
    let mut n = 0;
    for w in words {
        let (tag, v) = w.split_at(1);
        n += 1;
        match tag {
            "i" => assert_eq!(r.next_int(), v.parse::<i32>().unwrap(), "{what} i"),
            "b" => {
                let b = *bound.next().unwrap();
                assert_eq!(
                    r.next_int_bounded(b),
                    v.parse::<i32>().unwrap(),
                    "{what} bound {b}"
                );
            }
            "l" => assert_eq!(r.next_long(), v.parse::<i64>().unwrap(), "{what} l"),
            "z" => assert_eq!(r.next_boolean(), v == "1", "{what} z"),
            "f" => assert_eq!(
                r.next_float().to_bits() as i32,
                v.parse::<i32>().unwrap(),
                "{what} f"
            ),
            "d" => assert_eq!(
                r.next_double().to_bits() as i64,
                v.parse::<i64>().unwrap(),
                "{what} d"
            ),
            "g" => assert_eq!(
                r.next_gaussian(recorded_log).to_bits() as i64,
                v.parse::<i64>().unwrap(),
                "{what} g"
            ),
            "s" => r.set_seed(v.parse().unwrap()),
            "n" => n -= 1,
            _ => panic!("unknown tag {tag}"),
        }
    }
    n
}

fn lines(prefix: &str) -> Vec<Vec<&'static str>> {
    let p = format!("{prefix} ");
    data()
        .lines()
        .filter(|l| l.starts_with(&p))
        .map(|l| l.split(' ').skip(1).collect())
        .collect()
}

#[test]
fn xoroshiro_matches_minecraft() {
    let ls = lines("xoro");
    assert_eq!(ls.len(), 6);
    for w in ls {
        let seed: i64 = w[0].parse().unwrap();
        assert!(
            check(
                &mut Xoroshiro128PlusPlus::new(seed),
                &w[1..],
                &format!("xoro {seed}")
            ) > 40
        );
    }
}

#[test]
fn xoroshiro_from_state_matches_minecraft_including_zero() {
    let ls = lines("xororaw");
    assert_eq!(ls.len(), 5);
    for w in ls {
        let lo: i64 = w[0].parse().unwrap();
        let hi: i64 = w[1].parse().unwrap();
        let mut r = Xoroshiro128PlusPlus::from_state(lo as u64, hi as u64);
        check(&mut r, &w[2..], &format!("xororaw {lo} {hi}"));
    }
}

#[test]
fn xoroshiro_from_raw_continues_the_exact_state() {
    let mut a = Xoroshiro128PlusPlus::new(42);
    a.next_long();
    a.next_gaussian(strict_log);
    let (lo, hi) = a.state();
    let mut b = Xoroshiro128PlusPlus::from_raw(lo, hi).with_cached_gaussian(a.cached_gaussian());
    for _ in 0..10 {
        assert_eq!(a.next_long(), b.next_long());
    }
    assert_eq!(a.next_gaussian(strict_log), b.next_gaussian(strict_log));
    // An all-zero raw state stays zero (from_state would replace it).
    assert_eq!(Xoroshiro128PlusPlus::from_raw(0, 0).state(), (0, 0));
    assert_ne!(Xoroshiro128PlusPlus::from_state(0, 0).state(), (0, 0));
}

#[test]
fn legacy_matches_minecraft() {
    let ls = lines("legacy");
    assert_eq!(ls.len(), 6);
    for w in ls {
        let seed: i64 = w[0].parse().unwrap();
        assert!(
            check(
                &mut LegacyRandomSource::new(seed),
                &w[1..],
                &format!("legacy {seed}")
            ) > 40
        );
    }
}

#[test]
fn legacy_from_state_continues_with_the_cached_gaussian() {
    let mut a = LegacyRandomSource::new(7);
    a.next_gaussian(strict_log);
    let mut b = LegacyRandomSource::from_state(a.state(), a.cached_gaussian());
    for _ in 0..3 {
        assert_eq!(a.next_gaussian(strict_log), b.next_gaussian(strict_log));
    }
    assert_eq!(a.next_long(), b.next_long());
    let mut j = JavaRandom::new(7);
    j.next_int();
    let mut k = JavaRandom::from_state(j.state(), j.cached_gaussian());
    assert_eq!(j.next_long(), k.next_long());
}

#[test]
fn positional_factories_match_minecraft() {
    let xs = lines("xoropos");
    let ls = lines("legacypos");
    assert_eq!(xs.len(), 15);
    assert_eq!(ls.len(), 15);
    for w in xs {
        let (s, x, y, z): (i64, i32, i32, i32) = (
            w[0].parse().unwrap(),
            w[1].parse().unwrap(),
            w[2].parse().unwrap(),
            w[3].parse().unwrap(),
        );
        let mut r = Xoroshiro128PlusPlus::new(s).fork_positional().at(x, y, z);
        check(&mut r, &w[4..], &format!("xoropos {s} {x} {y} {z}"));
    }
    for w in ls {
        let (s, x, y, z): (i64, i32, i32, i32) = (
            w[0].parse().unwrap(),
            w[1].parse().unwrap(),
            w[2].parse().unwrap(),
            w[3].parse().unwrap(),
        );
        let mut r = LegacyRandomSource::new(s).fork_positional().at(x, y, z);
        check(&mut r, &w[4..], &format!("legacypos {s} {x} {y} {z}"));
    }
}

#[test]
fn mth_get_seed_matches_minecraft() {
    let line = data().lines().find(|l| l.starts_with("getseed ")).unwrap();
    let mut n = 0;
    for q in line.split(' ').skip(1) {
        let v: Vec<i64> = q.split(':').map(|p| p.parse().unwrap()).collect();
        assert_eq!(
            mth_get_seed(v[0] as i32, v[1] as i32, v[2] as i32),
            v[3],
            "getSeed {q}"
        );
        n += 1;
    }
    assert_eq!(n, 200);
}

#[test]
fn worldgen_random_seeding_matches_minecraft() {
    let ls = lines("worldgen");
    assert_eq!(ls.len(), 2 * 3 * 4 * 4);
    for w in ls {
        let (kind, how) = (w[0], w[1]);
        let s: i64 = w[2].parse().unwrap();
        let x: i32 = w[3].parse().unwrap();
        let z: i32 = w[4].parse().unwrap();
        let ret: i64 = w[5].parse().unwrap();
        let what = format!("worldgen {kind} {how} {s} {x} {z}");
        let count = w
            .last()
            .unwrap()
            .strip_prefix('n')
            .unwrap()
            .parse::<i32>()
            .unwrap();
        let draws = &w[6..];
        if kind == "legacy" {
            let mut r = WorldgenRandom::new(LegacyRandomSource::new(0));
            seed(&mut r, how, s, x, z, ret);
            check(&mut r, draws, &what);
            assert_eq!(r.count(), count, "{what} count");
        } else {
            let mut r = WorldgenRandom::new(Xoroshiro128PlusPlus::new(0));
            seed(&mut r, how, s, x, z, ret);
            check(&mut r, draws, &what);
            assert_eq!(r.count(), count, "{what} count");
        }
    }
}

fn seed<R: MinecraftRandomSource>(
    r: &mut WorldgenRandom<R>,
    how: &str,
    s: i64,
    x: i32,
    z: i32,
    ret: i64,
) {
    match how {
        "decoration" => assert_eq!(r.set_decoration_seed(s, x, z), ret),
        "feature" => r.set_feature_seed(s, x, z),
        "large" => r.set_large_feature_seed(s, x, z),
        "salt" => r.set_large_feature_with_salt(s, x, z, 10_387_313),
        _ => panic!("unknown seeding {how}"),
    }
}

#[test]
fn hotspot_log_reproduces_every_recorded_math_log() {
    for (x, y) in logs() {
        let got = quasar_compat_hotspot::hotspot_log(f64::from_bits(*x)).to_bits();
        assert_eq!(got, *y, "Math.log({:e})", f64::from_bits(*x));
    }
    // So Gaussians drawn with it match Minecraft with no recorded values.
    let ls = lines("legacy");
    let w = &ls[1];
    let seed: i64 = w[0].parse().unwrap();
    let mut r = LegacyRandomSource::new(seed);
    let mut bound = BOUNDS.iter().cycle();
    for word in &w[1..] {
        let (tag, v) = word.split_at(1);
        match tag {
            "g" => assert_eq!(
                r.next_gaussian(quasar_compat_hotspot::hotspot_log)
                    .to_bits() as i64,
                v.parse::<i64>().unwrap()
            ),
            "b" => {
                r.next_int_bounded(*bound.next().unwrap());
            }
            "i" => {
                r.next_int();
            }
            "l" => {
                r.next_long();
            }
            "z" => {
                r.next_boolean();
            }
            "f" => {
                r.next_float();
            }
            "d" => {
                r.next_double();
            }
            "s" => r.set_seed(v.parse().unwrap()),
            _ => {}
        }
    }
}

#[test]
fn hotspot_log_differs_from_strict_log_on_some_recorded_arguments() {
    // Why `LogFn` exists: StrictMath.log is not Math.log on HotSpot x86-64.
    let differ = logs()
        .iter()
        .filter(|(x, y)| strict_log(f64::from_bits(**x)).to_bits() != **y)
        .count();
    assert!(logs().len() > 100);
    assert!(
        differ > 0,
        "expected some Math.log values to differ from StrictMath.log"
    );
}
