//! Zip archives as sources (#264).
use quasar_assets::{
    AssetErrorKind, AssetPath, AssetServer, AssetSource, LayeredSource, MemorySource, ZipSource,
};
use std::{io::Write, sync::Arc};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn p(path: &str) -> AssetPath {
    AssetPath::parse(path).unwrap()
}

/// Bytes that pack a little, not to nothing.
fn noise(seed: u32, len: usize) -> Vec<u8> {
    let mut x = seed | 1;
    let next = |_| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x % 32) as u8
    };
    (0..len).map(next).collect()
}

fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (i, (name, bytes)) in files.iter().enumerate() {
        let method = [CompressionMethod::Deflated, CompressionMethod::Stored][i % 2];
        let options = SimpleFileOptions::default().compression_method(method);
        zip.start_file(*name, options).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn a_zip_file_reads_like_a_directory() {
    let big = [noise(1, 300_000), noise(2, 300_000)];
    let bytes = archive(&[
        ("pack.json", b"{}"),
        ("textures/block/stone.png", &big[0]),
        ("textures/block/dirt.png", &big[1]),
        ("textures/empty", b""),
    ]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("pack.zip");
    std::fs::write(&path, &bytes).unwrap();
    for zip in [
        ZipSource::open(&path).unwrap(),
        ZipSource::from_bytes("embedded", bytes).unwrap(),
    ] {
        assert_eq!((zip.len(), zip.skipped().len()), (4, 0));
        assert_eq!(zip.read(&p("pack.json")).unwrap(), b"{}");
        assert_eq!(zip.read(&p("textures/empty")).unwrap(), b"");
        assert!(zip.exists(&p("textures/block/stone.png")));
        assert!(!zip.exists(&p("textures/block")));
        let error = zip.read(&p("textures/block")).unwrap_err();
        assert_eq!(error.kind(), AssetErrorKind::NotFound);
        let blocks = ["textures/block/dirt.png", "textures/block/stone.png"].map(p);
        assert_eq!(zip.list(Some(&p("textures/block")), false).unwrap(), blocks);
        assert_eq!(
            zip.list(Some(&p("textures")), false).unwrap(),
            [p("textures/empty")]
        );
        assert_eq!(zip.list(None, true).unwrap().len(), 4);

        // Several threads at once, each at its own place in the file.
        std::thread::scope(|scope| {
            for i in 0..8 {
                let (zip, big, blocks) = (&zip, &big, &blocks);
                scope.spawn(move || {
                    for _ in 0..5 {
                        assert!(zip.read(&blocks[i % 2]).unwrap() == big[1 - i % 2]);
                    }
                });
            }
        });

        // Limits: the caller's and the source's own.
        let stone = &blocks[1];
        assert_eq!(zip.read_limited(stone, 300_000).unwrap().len(), 300_000);
        let error = zip.read_limited(stone, 299_999).unwrap_err();
        assert_eq!(error.kind(), AssetErrorKind::Budget);
        let error = zip.with_max_file_bytes(1000).read(stone).unwrap_err();
        assert_eq!(error.kind(), AssetErrorKind::Budget);
    }
}

#[test]
fn a_zipped_pack_goes_into_a_stack() {
    let mut base = MemorySource::new("base");
    base.insert("lang/en.json", "base").unwrap();
    base.insert("a.png", "base").unwrap();
    let pack = ZipSource::from_bytes("pack.zip", archive(&[("lang/en.json", b"pack")])).unwrap();
    let mut stack = LayeredSource::new("game");
    stack
        .push("base", Arc::new(base))
        .push("pack", Arc::new(pack));
    let mut server = AssetServer::new();
    server.mount("", Arc::new(stack)).unwrap();
    assert_eq!(server.read("lang/en.json").unwrap(), b"pack");
    assert_eq!(server.read_all("lang/en.json").unwrap().len(), 2);
    assert_eq!(
        server.list("", true).unwrap(),
        ["a.png", "lang/en.json"].map(p)
    );
}

#[test]
fn bad_archives_are_refused_and_bad_entries_left_out() {
    assert!(ZipSource::open("/does/not/exist.zip").is_err());
    let error = ZipSource::from_bytes("text", "this is no zip file").unwrap_err();
    assert_eq!(error.kind(), AssetErrorKind::Io);
    assert!(error.to_string().contains("text"));

    let good = archive(&[
        ("good", b"good"),
        ("../evil", b"x"),
        ("a\\b", b"x"),
        ("/abs", b"x"),
    ]);
    let zip = ZipSource::from_bytes("mixed", good.clone()).unwrap();
    assert_eq!(zip.list(None, true).unwrap(), [p("good")]);
    assert_eq!(zip.skipped().len(), 3, "{:?}", zip.skipped());

    // An archive cut short, or damaged anywhere, never panics and never
    // gives wrong bytes.
    let bytes = archive(&[("stored-second", b"first"), ("file", &noise(3, 2000))]);
    for cut in (0..bytes.len()).step_by(7) {
        let _ = ZipSource::from_bytes("cut", &bytes[..cut]);
    }
    for at in 0..bytes.len() {
        let mut bytes = bytes.clone();
        bytes[at] ^= 0x55;
        let Ok(zip) = ZipSource::from_bytes("damaged", bytes) else {
            continue;
        };
        if let Ok(read) = zip.read(&p("file")) {
            assert!(read == noise(3, 2000), "byte {at}");
        }
    }
}

#[test]
fn an_entry_that_lies_about_its_size_stays_in_its_limit() {
    // 10 MB of zeros that claim to be 10 bytes, in both headers.
    let mut bytes = archive(&[("bomb", &vec![0; 10_000_000])]);
    let size = 10_000_000u32.to_le_bytes();
    let at: Vec<usize> = (0..bytes.len() - 4)
        .filter(|&i| bytes[i..i + 4] == size)
        .collect();
    assert!(!at.is_empty());
    for i in at {
        bytes[i..i + 4].copy_from_slice(&10u32.to_le_bytes());
    }
    let zip = ZipSource::from_bytes("bomb", bytes).unwrap();
    assert!(zip.read_limited(&p("bomb"), 1000).is_err());
}
