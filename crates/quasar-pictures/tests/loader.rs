use quasar_pictures::{Fit, PictureConfig, PictureLoader, PictureState};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, mpsc};
use std::time::Duration;

const SIZE: (u32, u32) = (20, 30);
const BYTES: usize = 20 * 30 * 4;

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut file = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255]))
        .write_to(&mut file, image::ImageFormat::Png)
        .unwrap();
    file.into_inner()
}

/// Loads only in `run`, from memory, and counts what it reads.
fn loader(memory: usize) -> (PictureLoader, Arc<AtomicUsize>) {
    loader_from(memory, png(200, 300))
}

fn loader_from(memory: usize, file: Vec<u8>) -> (PictureLoader, Arc<AtomicUsize>) {
    let reads = Arc::new(AtomicUsize::new(0));
    let counted = reads.clone();
    let config = PictureConfig {
        workers: 0,
        memory,
        ..Default::default()
    };
    let loader = PictureLoader::new(config)
        .unwrap()
        .with_reader(move |name, _| {
            counted.fetch_add(1, SeqCst);
            match name {
                "broken" => Ok(file[..file.len() / 2].to_vec()),
                "missing" => Err(std::io::ErrorKind::NotFound.into()),
                _ => Ok(file.clone()),
            }
        });
    (loader, reads)
}

fn frame(loader: &mut PictureLoader, names: &[&str]) -> Vec<PictureState> {
    loader.begin_frame();
    let states = names
        .iter()
        .map(|name| loader.want(name, SIZE, Fit::Cover))
        .collect();
    loader.end_frame();
    states
}

#[test]
fn pictures_load_shrink_and_are_kept() {
    let (mut loader, reads) = loader(1 << 20);
    assert_eq!(frame(&mut loader, &["a", "a"]), [PictureState::Loading; 2]);
    loader.run();
    let ready = frame(&mut loader, &["a"]);
    let PictureState::Ready(picture) = ready[0] else {
        panic!("{ready:?}");
    };
    assert_eq!((picture.width, picture.height), SIZE);
    let pixels = loader.pixels(picture.id).unwrap();
    assert_eq!(pixels.rgba.len(), BYTES);
    assert_eq!(pixels.rgba[..4], [10, 20, 30, 255]);
    // Uploaded: the pixels leave, the picture stays.
    assert_eq!(loader.take_pixels().len(), 1);
    assert_eq!(loader.take_pixels().len(), 0);
    assert_eq!(frame(&mut loader, &[]), []);
    assert_eq!(frame(&mut loader, &["a"]), ready);
    assert_eq!((reads.load(SeqCst), loader.stats().bytes), (1, BYTES));
}

#[test]
fn a_broken_picture_fails_once_and_the_others_load() {
    let (mut loader, reads) = loader(1 << 20);
    let names = ["broken", "a", "missing"];
    frame(&mut loader, &names);
    loader.run();
    for _ in 0..3 {
        let states = frame(&mut loader, &names);
        assert_eq!(states[0], PictureState::Failed);
        assert!(matches!(states[1], PictureState::Ready(_)));
        assert_eq!(states[2], PictureState::Failed);
        loader.run();
    }
    assert_eq!(reads.load(SeqCst), 3);
    let mut failed: Vec<_> = loader.failures().map(|(name, _)| name.to_owned()).collect();
    failed.sort();
    assert_eq!(failed, ["broken", "missing"]);
    // The file was repaired.
    loader.forget("missing");
    assert_eq!(frame(&mut loader, &["missing"]), [PictureState::Loading]);
}

#[test]
fn what_scrolled_away_is_not_loaded() {
    let (mut loader, reads) = loader(1 << 20);
    let names: Vec<String> = (0..1000).map(|i| i.to_string()).collect();
    for page in names.chunks(10) {
        let page: Vec<&str> = page.iter().map(String::as_str).collect();
        frame(&mut loader, &page);
        assert_eq!(loader.stats().loading, 10);
    }
    loader.run();
    assert_eq!(reads.load(SeqCst), 10, "only the last page");
}

#[test]
fn old_pictures_make_room_but_never_those_in_view() {
    let (mut loader, _) = loader(BYTES * 5 / 2);
    let show = |loader: &mut PictureLoader, names: &[&str]| {
        frame(loader, names);
        loader.run();
        frame(loader, names)
    };
    let first = show(&mut loader, &["a"]);
    show(&mut loader, &["b"]);
    assert!(loader.take_removed().is_empty());
    show(&mut loader, &["c"]);
    let PictureState::Ready(a) = first[0] else {
        panic!("{first:?}");
    };
    assert_eq!(loader.take_removed(), [a.id], "the oldest goes first");
    assert_eq!(loader.stats().bytes, 2 * BYTES);
    // More in view than the limit allows: all stay, and nothing is loaded
    // over and over.
    let all = ["a", "b", "c", "d"];
    let shown = show(&mut loader, &all);
    assert!(shown.iter().all(|s| matches!(s, PictureState::Ready(_))));
    assert_eq!(frame(&mut loader, &all), shown);
    assert_eq!(loader.stats().bytes, 4 * BYTES);
}

#[test]
fn another_size_shows_until_the_right_one_is_ready() {
    let (mut loader, _) = loader(1 << 20);
    frame(&mut loader, &["a"]);
    loader.run();
    let small = frame(&mut loader, &["a"])[0];
    let mut want = |size| {
        loader.begin_frame();
        let state = loader.want("a", size, Fit::Cover);
        loader.end_frame();
        loader.run();
        state
    };
    assert_eq!(want((40, 60)), small);
    let PictureState::Ready(large) = want((40, 60)) else {
        panic!("loaded");
    };
    assert_eq!((large.width, large.height), (40, 60));
}

#[test]
fn more_than_the_queue_holds_loads_in_turn() {
    // This checks queue pressure, not shrinking. Decode a small real PNG
    // for each distinct task; the other tests still exercise larger images.
    let (mut loader, reads) = loader_from(1 << 30, png(SIZE.0, SIZE.1));
    let names: Vec<String> = (0..700).map(|i| i.to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    for round in 0..4 {
        frame(&mut loader, &names);
        if round == 0 {
            let queued = loader.stats().loading;
            assert!(
                queued > 0 && queued < names.len(),
                "fixture must saturate the queue"
            );
        }
        loader.run();
    }
    assert_eq!(loader.stats().ready + loader.stats().loading, 700);
    frame(&mut loader, &names);
    assert_eq!(loader.stats().ready, 700);
    assert_eq!(reads.load(SeqCst), 700, "each picture is read exactly once");
}

#[test]
fn workers_read_files_and_wake_the_window() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("cover.png");
    std::fs::write(&path, png(64, 64)).unwrap();
    let path = path.to_str().unwrap();
    let mut loader = PictureLoader::new(PictureConfig {
        max_file: 10_000,
        ..Default::default()
    })
    .unwrap();
    let (sender, woken) = mpsc::channel();
    loader.on_ready(move || {
        let _ = sender.send(());
    });
    assert_eq!(frame(&mut loader, &[path]), [PictureState::Loading]);
    woken.recv_timeout(Duration::from_secs(20)).unwrap();
    let state = frame(&mut loader, &[path])[0];
    assert!(matches!(state, PictureState::Ready(_)), "{state:?}");

    let large = folder.path().join("large.png");
    std::fs::write(&large, vec![0; 10_001]).unwrap();
    let large = large.to_str().unwrap();
    frame(&mut loader, &[large]);
    woken.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(frame(&mut loader, &[large]), [PictureState::Failed]);
    let (_, error) = loader.failures().next().unwrap();
    assert!(error.to_string().contains("limit"), "{error}");
}
