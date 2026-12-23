//! Streaming priorities and budgets (engine Phase 5).
use quasar_assets::stream::{StreamBudget, Streamer};
use quasar_assets::{AssetError, AssetPath};
use std::collections::BTreeMap;

fn p(s: &str) -> AssetPath {
    AssetPath::parse(s).unwrap()
}

/// A store of `name -> size` with a read log.
struct Store {
    sizes: BTreeMap<String, usize>,
    reads: Vec<String>,
}

impl Store {
    fn new(items: &[(&str, usize)]) -> Self {
        Self {
            sizes: items.iter().map(|(n, s)| (n.to_string(), *s)).collect(),
            reads: Vec::new(),
        }
    }
    fn read(&mut self, path: &AssetPath) -> Result<Vec<u8>, AssetError> {
        self.reads.push(path.as_str().to_string());
        match self.sizes.get(path.as_str()) {
            Some(n) => Ok(vec![7; *n]),
            None => Err(AssetError::new(
                quasar_assets::AssetErrorKind::NotFound,
                path.as_str(),
            )),
        }
    }
}

fn names(paths: &[AssetPath]) -> Vec<&str> {
    paths.iter().map(AssetPath::as_str).collect()
}

#[test]
fn loads_in_priority_order_within_per_update_budgets() {
    let mut store = Store::new(&[("a", 100), ("b", 100), ("c", 100), ("d", 100), ("e", 100)]);
    let mut s = Streamer::new(StreamBudget {
        memory_bytes: 10_000,
        io_bytes_per_update: 250,
        loads_per_update: 10,
    });
    for (name, prio) in [("a", 1.0), ("b", 5.0), ("c", 3.0), ("d", 5.0), ("e", 0.5)] {
        s.request(p(name), prio);
    }
    let r = s.update(|x| store.read(x));
    // b and d tie at 5 (path order), then c; the I/O budget stops at 300.
    assert_eq!(names(&r.loaded), ["b", "d", "c"]);
    assert_eq!(r.deferred, 2);
    let r = s.update(|x| store.read(x));
    assert_eq!(names(&r.loaded), ["a", "e"]);
    assert_eq!(s.stats().resident_bytes, 500);
    // Load count budget.
    let mut s = Streamer::new(StreamBudget {
        memory_bytes: 10_000,
        io_bytes_per_update: 10_000,
        loads_per_update: 2,
    });
    for name in ["a", "b", "c"] {
        s.request(p(name), 1.0);
    }
    assert_eq!(s.update(|x| store.read(x)).loaded.len(), 2);
}

#[test]
fn memory_budget_evicts_the_least_important_first() {
    let mut store = Store::new(&[("near", 400), ("mid", 400), ("far", 400), ("new", 400)]);
    let mut s = Streamer::new(StreamBudget {
        memory_bytes: 1000,
        io_bytes_per_update: 10_000,
        loads_per_update: 10,
    });
    s.request(p("near"), 10.0);
    s.request(p("mid"), 5.0);
    s.request(p("far"), 1.0);
    let r = s.update(|x| store.read(x));
    // Sizes are learned on load: far does not fit and is dropped again.
    assert_eq!(names(&r.loaded), ["near", "mid"]);
    assert_eq!(r.deferred, 1);
    assert!(!s.is_resident(&p("far")));
    // A more important asset evicts the least important resident one.
    s.request(p("new"), 7.0);
    let r = s.update(|x| store.read(x));
    assert_eq!(names(&r.loaded), ["new"]);
    assert_eq!(names(&r.evicted), ["mid"]);
    assert!(s.stats().resident_bytes <= 1000);
    // With sizes known, a less important asset never evicts a more
    // important one; it waits.
    let reads = store.reads.len();
    let r = s.update(|x| store.read(x));
    assert!(r.loaded.is_empty() && r.evicted.is_empty());
    assert_eq!(r.deferred, 2, "mid and far wait");
    assert_eq!(
        store.reads.len(),
        reads,
        "no wasted reads once sizes are known"
    );
}

#[test]
fn pinned_assets_stay_and_released_ones_go_first() {
    let mut store = Store::new(&[("hud", 300), ("a", 300), ("b", 300), ("c", 300)]);
    let mut s = Streamer::new(StreamBudget {
        memory_bytes: 900,
        io_bytes_per_update: 10_000,
        loads_per_update: 10,
    });
    s.pin(p("hud"));
    s.request(p("a"), 1.0);
    s.request(p("b"), 2.0);
    assert_eq!(
        names(&s.update(|x| store.read(x)).loaded),
        ["hud", "b", "a"]
    );
    // Released assets stay until memory is needed, then go first even
    // though their old priority was higher.
    s.release(&p("b"));
    assert!(s.is_resident(&p("b")));
    s.request(p("c"), 0.5);
    let r = s.update(|x| store.read(x));
    assert_eq!(names(&r.evicted), ["b"]);
    assert_eq!(names(&r.loaded), ["c"]);
    // Shrinking the budget evicts everything but the pinned asset.
    s.set_budget(StreamBudget {
        memory_bytes: 300,
        ..s.budget()
    });
    let r = s.update(|x| store.read(x));
    assert_eq!(names(&r.evicted), ["c", "a"]);
    assert!(s.is_resident(&p("hud")));
    assert_eq!(s.get(&p("hud")).unwrap().len(), 300);
    // Failed reads are reported, not retried forever silently.
    s.request(p("missing"), 100.0);
    let r = s.update(|x| store.read(x));
    assert_eq!(r.failed.len(), 1);
}

#[test]
fn nothing_is_evicted_for_an_asset_that_still_would_not_fit() {
    let mut store = Store::new(&[("low", 30), ("high", 60), ("middle", 50)]);
    let mut s = Streamer::new(StreamBudget {
        memory_bytes: 100,
        ..StreamBudget::default()
    });
    s.request(p("low"), 1.0);
    s.request(p("high"), 10.0);
    s.update(|x| store.read(x));
    s.request(p("middle"), 5.0);
    for _ in 0..5 {
        let r = s.update(|x| store.read(x));
        assert_eq!((r.loaded.len(), r.evicted.len(), r.deferred), (0, 0, 1));
    }
    assert_eq!(store.reads, ["high", "low", "middle"]);
}

#[test]
fn missing_files_take_no_more_than_their_share() {
    let mut store = Store::new(&[("a", 1), ("b", 1)]);
    let mut s = Streamer::new(StreamBudget {
        loads_per_update: 3,
        ..StreamBudget::default()
    });
    let missing: Vec<_> = (0..5).map(|i| format!("missing/{i}")).collect();
    for path in &missing {
        s.request(p(path), 10.0);
    }
    s.request(p("a"), 1.0);
    s.request(p("b"), 1.0);
    for _ in 0..4 {
        store.reads.clear();
        let r = s.update(|x| store.read(x));
        assert_eq!(store.reads.len(), 3);
        assert_eq!(r.loaded.len() + r.failed.len(), 3);
    }
    assert!(s.is_resident(&p("a")) && s.is_resident(&p("b")));
    // Each has its turn, so one that appears later is found.
    store.sizes.insert("missing/4".into(), 1);
    s.update(|x| store.read(x));
    s.update(|x| store.read(x));
    assert!(s.is_resident(&p("missing/4")));
}

#[test]
fn what_is_no_longer_asked_for_is_released() {
    let mut store = Store::new(&[("asked", 1), ("used", 1), ("once", 1), ("pinned", 1)]);
    let mut s = Streamer::new(StreamBudget {
        memory_bytes: 4,
        ..StreamBudget::default()
    });
    s.pin(p("pinned"));
    for name in ["asked", "used", "once", "nowhere"] {
        s.request(p(name), 1.0);
    }
    for updates in 1..=4 {
        s.request(p("asked"), 1.0);
        s.update(|x| store.read(x));
        assert!(s.get(&p("used")).is_some());
        s.release_stale(1);
        // Asked for before the first update, so kept until the second.
        let reads = store.reads.iter().filter(|r| *r == "nowhere").count();
        assert_eq!(reads, updates.min(3));
    }
    store.sizes.insert("new".into(), 1);
    s.request(p("new"), 0.0);
    let r = s.update(|x| store.read(x));
    assert_eq!(names(&r.evicted), ["once"]);
    assert_eq!(names(&r.loaded), ["new"]);
}

#[test]
fn streaming_order_replays_exactly() {
    let run = || {
        let mut store = Store::new(
            &(0..40)
                .map(|i| {
                    (
                        Box::leak(format!("chunk/{i:02}").into_boxed_str()) as &str,
                        100 + i * 13,
                    )
                })
                .collect::<Vec<_>>(),
        );
        let mut s = Streamer::new(StreamBudget {
            memory_bytes: 2500,
            io_bytes_per_update: 600,
            loads_per_update: 4,
        });
        let mut log = Vec::new();
        for frame in 0..30u32 {
            // A camera moving along the chunks: priority is closeness.
            for i in 0..40u32 {
                let d = (i as f32 - frame as f32).abs();
                if d < 10.0 {
                    s.request(p(&format!("chunk/{i:02}")), 10.0 - d);
                } else {
                    s.release(&p(&format!("chunk/{i:02}")));
                }
            }
            let r = s.update(|x| store.read(x));
            log.push((r.loaded, r.evicted));
            assert!(s.stats().resident_bytes <= 2500);
        }
        log
    };
    assert_eq!(run(), run());
}

#[test]
fn resource_packs_override_single_files() {
    use quasar_assets::{AssetServer, BytesLoader, LayeredSource, MemorySource};
    use std::sync::Arc;
    let mut base = MemorySource::new("base");
    base.insert("textures/stone.png", b"base stone".to_vec())
        .unwrap();
    base.insert("textures/dirt.png", b"base dirt".to_vec())
        .unwrap();
    let mut pack = MemorySource::new("hd");
    pack.insert("textures/stone.png", b"hd stone".to_vec())
        .unwrap();
    let mut layers = LayeredSource::new("resources");
    layers
        .push("base", Arc::new(base))
        .push("hd", Arc::new(pack));
    assert_eq!(layers.provider(&p("textures/stone.png")), Some("hd"));
    assert_eq!(layers.provider(&p("textures/dirt.png")), Some("base"));
    let mut server = AssetServer::new();
    server.register(BytesLoader);
    server.mount("", Arc::new(layers)).unwrap();
    assert_eq!(
        server
            .load::<BytesLoader>("textures/stone.png")
            .unwrap()
            .as_slice(),
        b"hd stone"
    );
    assert_eq!(
        server
            .load::<BytesLoader>("textures/dirt.png")
            .unwrap()
            .as_slice(),
        b"base dirt"
    );
    assert!(server.load::<BytesLoader>("textures/none.png").is_err());
}
