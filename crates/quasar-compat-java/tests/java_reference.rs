//! Checks against vectors from a real JVM (JDK 21) and fastutil 8.5.12.
//! Regenerate with `tests/data/Gen.java` (see its header in the README).

use quasar_compat_java::*;

fn data() -> &'static str {
    include_str!("data/java_reference.txt")
}

#[test]
fn java_random_matches_the_jdk() {
    let bounds = [1, 2, 3, 7, 10, 100, 1 << 20, 1_000_000_007, i32::MAX];
    let mut lines = 0;
    for line in data().lines().filter(|l| l.starts_with("random ")) {
        lines += 1;
        let mut words = line.split(' ').skip(1);
        let seed: i64 = words.next().unwrap().parse().unwrap();
        let mut r = JavaRandom::new(seed);
        let mut bound = bounds.iter().cycle();
        for w in words {
            let (tag, v) = w.split_at(1);
            match tag {
                "i" => assert_eq!(r.next_int(), v.parse::<i32>().unwrap(), "seed {seed}"),
                "b" => assert_eq!(
                    r.next_int_bounded(*bound.next().unwrap()),
                    v.parse::<i32>().unwrap(),
                    "seed {seed}"
                ),
                "l" => assert_eq!(r.next_long(), v.parse::<i64>().unwrap()),
                "z" => assert_eq!(r.next_boolean(), v == "1"),
                "f" => assert_eq!(r.next_float().to_bits() as i32, v.parse::<i32>().unwrap()),
                "d" => assert_eq!(r.next_double().to_bits() as i64, v.parse::<i64>().unwrap()),
                "g" => assert_eq!(
                    r.next_gaussian().to_bits() as i64,
                    v.parse::<i64>().unwrap(),
                    "seed {seed}"
                ),
                _ => panic!("unknown tag {tag}"),
            }
        }
    }
    assert_eq!(lines, 5);
}

#[test]
fn strict_log_matches_strictmath() {
    let line = data().lines().find(|l| l.starts_with("log ")).unwrap();
    let mut n = 0;
    for pair in line.split(' ').skip(1) {
        let (x, y) = pair.split_once(':').unwrap();
        let x = f64::from_bits(x.parse::<i64>().unwrap() as u64);
        let want = y.parse::<i64>().unwrap() as u64;
        assert_eq!(strict_log(x).to_bits(), want, "log({x:e})");
        n += 1;
    }
    assert!(n > 2000);
}

#[test]
fn fastutil_sets_iterate_like_fastutil() {
    let mut lines = data().lines().skip_while(|l| !l.starts_with("ops"));
    let mut rounds = 0;
    while let Some(ops) = lines.next() {
        if !ops.starts_with("ops") {
            break;
        }
        rounds += 1;
        let ints = lines.next().unwrap();
        let longs = lines.next().unwrap();
        let objs = lines.next().unwrap();
        let mut is = FastutilSet::<i32>::new();
        let mut ls = FastutilSet::<i64>::new();
        let mut os = FastutilSet::<JavaObject<String>>::new();
        for op in ops.split(' ').skip(1) {
            let (sign, k) = op.split_at(1);
            let k: i32 = k.parse().unwrap();
            let l = i64::from(k).wrapping_mul(2_654_435_761);
            let o = JavaObject::string(&format!("k{k}"));
            if sign == "+" {
                is.insert(k);
                ls.insert(l);
                os.insert(o);
            } else {
                is.remove(&k);
                ls.remove(&l);
                os.remove(&o);
            }
        }
        let got: Vec<String> = is.iter().map(|k| k.to_string()).collect();
        assert_eq!(
            got.join(" "),
            ints.trim_start_matches("int").trim(),
            "round {rounds} int"
        );
        let got: Vec<String> = ls.iter().map(|k| k.to_string()).collect();
        assert_eq!(
            got.join(" "),
            longs.trim_start_matches("long").trim(),
            "round {rounds} long"
        );
        let got: Vec<String> = os.iter().map(|k| k.value.clone()).collect();
        assert_eq!(
            got.join(" "),
            objs.trim_start_matches("obj").trim(),
            "round {rounds} obj"
        );
    }
    assert_eq!(rounds, 6);
}

#[test]
fn mth_sine_table_matches_minecraft() {
    let line = data().lines().find(|l| l.starts_with("mthsin ")).unwrap();
    let want: i64 = line[7..].parse().unwrap();
    let mut h: u64 = 0xcbf29ce484222325;
    for v in MthTable::new().table() {
        for b in v.to_bits().to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    assert_eq!(h as i64, want);
    let t = MthTable::new();
    assert_eq!(t.sin(0.0), 0.0);
    assert!((t.cos(0.0) - 1.0).abs() < 1e-6);
}

#[test]
fn xoroshiro_core_matches_reference_algorithm() {
    // xoroshiro128++ from the authors' reference implementation, state (1, 2).
    let mut x = Xoroshiro128PlusPlus::from_state(1, 2);
    let s0: u64 = 1;
    let s1: u64 = 2;
    let want = (s0.wrapping_add(s1)).rotate_left(17).wrapping_add(s0);
    assert_eq!(x.next_long() as u64, want);
    // Bounded draws stay in range and are reproducible.
    let mut a = Xoroshiro128PlusPlus::new(42);
    let mut b = Xoroshiro128PlusPlus::new(42);
    for bound in [1, 2, 7, 100, i32::MAX] {
        let v = a.next_int_bounded(bound);
        assert!((0..bound).contains(&v));
        assert_eq!(v, b.next_int_bounded(bound));
    }
    assert!((0.0..1.0).contains(&a.next_double()));
}
