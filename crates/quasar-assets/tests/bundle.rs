//! Cooked bundles: format, random access, checksums, limits, manifests and
//! the `quasar-bundle` CLI.
use quasar_assets::bundle::*;
use quasar_assets::{AssetPath, AssetServer, BytesLoader, StableId};
use std::sync::Arc;

fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "textures/stone.png",
            (0..5000u32).map(|i| (i * 7) as u8).collect(),
        ),
        (
            "levels/one.json",
            br#"{"name":"one","size":[64,64]}"#.to_vec(),
        ),
        ("sounds/step.ogg", vec![0x4f; 70_000]),
        ("empty.bin", Vec::new()),
    ]
}

fn writer(order: &[usize], chunk_size: u32) -> BundleWriter {
    let mut w = BundleWriter::new(BundleOptions {
        chunk_size,
        compression: Compression::None,
    })
    .unwrap();
    let f = files();
    for &i in order {
        w.add(f[i].0, f[i].1.clone()).unwrap();
    }
    w
}

fn path(p: &str) -> AssetPath {
    AssetPath::parse(p).unwrap()
}

#[test]
fn bundles_are_deterministic_and_round_trip() {
    let a = writer(&[0, 1, 2, 3], 1024).to_bytes();
    let b = writer(&[3, 2, 1, 0], 1024).to_bytes();
    assert_eq!(a, b, "insertion order does not matter");
    let bundle = Bundle::from_bytes("test", a).unwrap();
    assert_eq!(bundle.version(), VERSION);
    let names: Vec<&str> = bundle.entries().map(|e| e.path.as_str()).collect();
    assert_eq!(
        names,
        [
            "empty.bin",
            "levels/one.json",
            "sounds/step.ogg",
            "textures/stone.png"
        ]
    );
    for (p, bytes) in files() {
        assert_eq!(bundle.read(&path(p)).unwrap(), bytes);
        let id = StableId::of(&path(p));
        assert_eq!(bundle.path_of(id), Some(&path(p)));
    }
    assert!(bundle.verify().is_empty());
}

#[test]
fn stable_ids_never_change() {
    // Pinned values: these IDs may be stored in saves and scenes.
    assert_eq!(path("a").stable_id(), StableId(0xaf63_dc4c_8601_ec8c));
    assert_eq!(
        path("textures/stone.png").stable_id().to_string().len(),
        16,
        "hex display"
    );
}

#[test]
fn ranges_read_only_their_chunks() {
    let bundle = Bundle::from_bytes("test", writer(&[0, 1, 2, 3], 1000).to_bytes()).unwrap();
    let stone: Vec<u8> = files()[0].1.clone();
    for (offset, len) in [
        (0, 10),
        (995, 10),
        (1000, 1000),
        (4990, 10),
        (0, 5000),
        (1234, 0),
    ] {
        let got = bundle
            .read_range(&path("textures/stone.png"), offset, len)
            .unwrap();
        assert_eq!(got, stone[offset as usize..(offset + len) as usize]);
    }
    assert!(
        bundle
            .read_range(&path("textures/stone.png"), 4990, 11)
            .is_err()
    );
}

#[test]
fn corruption_and_bad_headers_are_reported() {
    let good = writer(&[0, 1, 2, 3], 1024).to_bytes();
    // A flipped data byte fails that entry's chunk check, not the others.
    let mut data = good.clone();
    data[64 + 3] ^= 0xff;
    let bundle = Bundle::from_bytes("bad", data).unwrap();
    let problems = bundle.verify();
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0].to_string().contains("checksum"),
        "{}",
        problems[0]
    );
    // A flipped index byte fails at open.
    let mut index = good.clone();
    let last = index.len() - 3;
    index[last] ^= 1;
    assert!(Bundle::from_bytes("bad", index).is_err());
    // Truncation, a newer version, unknown flags.
    assert!(Bundle::from_bytes("bad", good[..good.len() - 1].to_vec()).is_err());
    let mut newer = good.clone();
    newer[8..12].copy_from_slice(&(VERSION + 1).to_le_bytes());
    let err = Bundle::from_bytes("new", newer).err().unwrap().to_string();
    assert!(err.contains("version 2 is not supported"), "{err}");
    let mut flags = good.clone();
    flags[12] = 1;
    assert!(Bundle::from_bytes("flags", flags).is_err());
    assert!(Bundle::from_bytes("short", b"QASSETBN".to_vec()).is_err());
}

#[test]
fn chunks_that_do_not_fit_the_index_are_refused() {
    let one = |chunk_size| {
        let mut w = BundleWriter::new(BundleOptions {
            chunk_size,
            compression: Compression::None,
        })
        .unwrap();
        w.add("a", b"abcd".to_vec()).unwrap();
        w.to_bytes()
    };
    // Four chunks of one byte, in a bundle that says they hold 65536.
    let mut short = one(1);
    short[20..24].copy_from_slice(&65536u32.to_le_bytes());
    assert!(Bundle::from_bytes("short", short).is_err());
    // A length of the data that overflows with the header.
    let mut long = one(4);
    long[48..56].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(Bundle::from_bytes("long", long).is_err());
    // An uncompressed chunk of four bytes that claims to hold three. The
    // index: path_len 2, path 1, id 8, size 8, sum 8, count 4, offset 8,
    // stored_len 4, raw_len 4.
    let mut index = one(4);
    let start = 64 + 4;
    index[start + 11..][..8].copy_from_slice(&3u64.to_le_bytes());
    index[start + 43..][..4].copy_from_slice(&3u32.to_le_bytes());
    let sum = (index[start..].iter()).fold(0xcbf2_9ce4_8422_2325u64, |sum, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    });
    index[40..48].copy_from_slice(&sum.to_le_bytes());
    let error = Bundle::from_bytes("index", index).err().unwrap();
    assert!(error.to_string().contains("bad chunk"), "{error}");
}

#[test]
fn limits_and_paths_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("b.qbundle");
    writer(&[0, 1, 2, 3], 1024).write(&file).unwrap();
    let limits = BundleLimits {
        max_entries: 2,
        ..BundleLimits::default()
    };
    assert!(Bundle::open_with(&file, limits).is_err());
    let limits = BundleLimits {
        max_entry_bytes: 10_000,
        ..BundleLimits::default()
    };
    assert!(Bundle::open_with(&file, limits).is_err());
    let mut w = BundleWriter::new(BundleOptions::default()).unwrap();
    for bad in ["../escape", "/abs", "a//b", "c:\\x"] {
        assert!(w.add(bad, vec![]).is_err(), "{bad}");
    }
}

#[test]
fn bundles_mount_as_asset_sources() {
    let bundle = Bundle::from_bytes("pack", writer(&[0, 1, 2, 3], 4096).to_bytes()).unwrap();
    let mut server = AssetServer::new();
    server.register(BytesLoader);
    server
        .mount("game", Arc::new(BundleSource::new(bundle)))
        .unwrap();
    let level = server.load::<BytesLoader>("game/levels/one.json").unwrap();
    assert_eq!(level.as_slice(), files()[1].1.as_slice());
    assert!(server.exists("game/sounds/step.ogg"));
    assert!(!server.exists("game/missing.txt"));
}

#[test]
fn directories_pack_and_extract() {
    let src = tempfile::tempdir().unwrap();
    for (p, bytes) in files() {
        let target = src.path().join(p);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, bytes).unwrap();
    }
    let mut w = BundleWriter::new(BundleOptions::default()).unwrap();
    assert_eq!(w.add_dir(src.path()).unwrap(), 4);
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("game.qbundle");
    let info = w.write(&file).unwrap();
    assert_eq!(info.entries, 4);
    let back = tempfile::tempdir().unwrap();
    assert_eq!(
        Bundle::open(&file).unwrap().extract(back.path()).unwrap(),
        4
    );
    for (p, bytes) in files() {
        assert_eq!(std::fs::read(back.path().join(p)).unwrap(), bytes);
    }
}

#[cfg(feature = "bundle-lz4")]
#[test]
fn lz4_chunks_are_smaller_and_round_trip() {
    let mut w = BundleWriter::new(BundleOptions {
        chunk_size: 16 * 1024,
        compression: Compression::Lz4,
    })
    .unwrap();
    for (p, bytes) in files() {
        w.add(p, bytes).unwrap();
    }
    let packed = w.to_bytes();
    let plain = writer(&[0, 1, 2, 3], 16 * 1024).to_bytes();
    assert!(
        packed.len() < plain.len() / 2,
        "{} vs {}",
        packed.len(),
        plain.len()
    );
    let bundle = Bundle::from_bytes("lz4", packed).unwrap();
    let step = bundle.entry(&path("sounds/step.ogg")).unwrap();
    assert!(step.stored < step.size / 10);
    for (p, bytes) in files() {
        assert_eq!(bundle.read(&path(p)).unwrap(), bytes);
    }
    assert_eq!(
        bundle
            .read_range(&path("sounds/step.ogg"), 16_000, 1000)
            .unwrap(),
        vec![0x4f; 1000]
    );
}

#[test]
fn manifests_check_downloaded_bundles() {
    let dir = tempfile::tempdir().unwrap();
    writer(&[0, 1], 1024)
        .write(dir.path().join("base.qbundle"))
        .unwrap();
    writer(&[2, 3], 1024)
        .write(dir.path().join("audio.qbundle"))
        .unwrap();
    let mut manifest = Manifest::from_dir(dir.path()).unwrap();
    assert_eq!(manifest.bundles.len(), 2);
    assert!(manifest.verify(dir.path()).is_empty());
    // An external bundle that has not been downloaded yet.
    manifest.bundles.push(ManifestBundle {
        name: "hd.qbundle".into(),
        location: Some("https://assets.example/hd.qbundle".into()),
        size: 10,
        sum: 1,
        entries: 1,
    });
    let json = manifest.to_json();
    let parsed = Manifest::from_json(&json).unwrap();
    assert_eq!(parsed.bundles.len(), 3);
    assert_eq!(
        parsed.verify(dir.path()),
        vec![ManifestProblem::Missing("hd.qbundle".into())]
    );
    // A bundle replaced on disk no longer matches.
    writer(&[0], 1024)
        .write(dir.path().join("base.qbundle"))
        .unwrap();
    assert!(
        parsed
            .verify(dir.path())
            .contains(&ManifestProblem::Mismatch("base.qbundle".into()))
    );
    assert!(
        Manifest::from_json(
            r#"{"format":1,"bundles":[{"name":"../x","size":1,"sum":"fnv1a64:1"}]}"#
        )
        .is_err()
    );
}

#[test]
fn cli_packs_lists_verifies_and_extracts() {
    let exe = env!("CARGO_BIN_EXE_quasar-bundle");
    let src = tempfile::tempdir().unwrap();
    for (p, bytes) in files() {
        let target = src.path().join(p);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, bytes).unwrap();
    }
    let out = tempfile::tempdir().unwrap();
    let bundle = out.path().join("game.qbundle");
    let run = |args: &[&str]| {
        let o = std::process::Command::new(exe).args(args).output().unwrap();
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
        )
    };
    let s = |p: &std::path::Path| p.to_str().unwrap().to_string();
    // Mistakes are errors, so that a build script notices.
    assert_eq!(run(&["verfiy", &s(&bundle)]).0, Some(2));
    let huge = (32 << 20).to_string();
    let pack = ["pack", &s(src.path()), &s(&bundle)];
    assert_eq!(run(&[&pack[..], &["--chunk", &huge]].concat()).0, Some(2));
    assert_eq!(run(&[&pack[..], &["--lz5"]].concat()).0, Some(2));
    assert!(!bundle.exists());
    assert_eq!(run(&["--help"]).0, Some(0));
    // Options may come first.
    let (code, text) = run(&["pack", "--chunk", "4096", &s(src.path()), &s(&bundle)]);
    assert_eq!(code, Some(0), "{text}");
    assert!(text.starts_with("packed entries=4"), "{text}");
    let (_, text) = run(&["list", &s(&bundle)]);
    assert_eq!(text.lines().count(), 4);
    assert!(text.contains("levels/one.json"));
    let (code, text) = run(&["verify", &s(&bundle)]);
    assert_eq!(
        (code, text.trim()),
        (Some(0), "verified entries=4 problems=0")
    );
    let back = tempfile::tempdir().unwrap();
    let (code, _) = run(&["extract", &s(&bundle), &s(back.path())]);
    assert_eq!(code, Some(0));
    assert_eq!(
        std::fs::read(back.path().join("sounds/step.ogg")).unwrap(),
        files()[2].1
    );
    let manifest = out.path().join("assets.manifest.json");
    run(&["manifest", &s(out.path()), &s(&manifest)]);
    let (code, text) = run(&["check-manifest", &s(&manifest), &s(out.path())]);
    assert_eq!(
        (code, text.trim()),
        (Some(0), "checked bundles=1 problems=0")
    );
    // Corrupt the bundle: verify fails with exit code 1.
    let mut bytes = std::fs::read(&bundle).unwrap();
    bytes[100] ^= 0xff;
    std::fs::write(&bundle, bytes).unwrap();
    let (code, _) = run(&["verify", &s(&bundle)]);
    assert_eq!(code, Some(1));
}
