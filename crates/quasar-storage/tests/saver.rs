use quasar_storage::{
    Expect, FileSaver, FileVersion, SaveError, SaveOptions, SaveProblem, save_file,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const NONE: &[(PathBuf, SaveError)] = &[];

fn expecting(expect: Expect) -> SaveOptions {
    SaveOptions {
        expect,
        ..Default::default()
    }
}

#[test]
fn the_newest_contents_are_read_and_end_on_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let saver = FileSaver::new().unwrap();
    let file = dir.path().join("world/player.dat");
    assert!(!saver.exists(&file));
    assert_eq!(saver.read(&file).unwrap(), None);
    for n in 0..500u32 {
        saver.save(&file, n.to_le_bytes().to_vec(), SaveOptions::default());
        assert!(saver.exists(&file));
        assert_eq!(saver.read(&file).unwrap().unwrap(), n.to_le_bytes());
    }
    assert_eq!(saver.finish(dir.path()), NONE);
    assert!(!saver.is_saving(dir.path()));
    assert_eq!(fs::read(&file).unwrap(), 499u32.to_le_bytes());
}

#[test]
fn what_failed_is_kept_tried_again_or_forgotten() {
    let dir = tempfile::tempdir().unwrap();
    let saver = FileSaver::new().unwrap();
    let (world, other) = (dir.path().join("world"), dir.path().join("other"));
    // A file where the folder should be.
    fs::write(&world, "in the way").unwrap();
    let file = world.join("level.json");
    saver.save(&file, b"one".to_vec(), SaveOptions::default());
    saver.save(&other.join("a"), b"a".to_vec(), SaveOptions::default());
    assert_eq!(saver.finish(&other), NONE);
    let failed = saver.finish(&world);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].0, file);
    assert_eq!(failed, saver.failed(Path::new("")));
    assert_eq!(saver.read(&file).unwrap().unwrap(), b"one");

    saver.retry(&world);
    assert_eq!(saver.finish(&world).len(), 1, "still in the way");
    fs::remove_file(&world).unwrap();
    saver.retry(&world);
    assert_eq!(saver.finish(&world), NONE);
    assert_eq!(fs::read(&file).unwrap(), b"one");

    saver.save(&file, b"two".to_vec(), expecting(Expect::Missing));
    assert_eq!(saver.finish(&world)[0].1.problem, SaveProblem::Exists);
    assert_eq!(saver.read(&file).unwrap().unwrap(), b"two");
    saver.forget(&other);
    assert_eq!(saver.failed(&world).len(), 1);
    saver.forget(&world);
    assert_eq!(saver.failed(&world), NONE);
    assert_eq!(saver.read(&file).unwrap().unwrap(), b"one");
}

/// Every save names the one before it, which may be on the disk by then,
/// be on its way, still wait or have failed.
#[test]
fn a_save_can_expect_the_one_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let saver = FileSaver::new().unwrap();
    let file = dir.path().join("notes.txt");
    let mut expect = Expect::Missing;
    for n in 0..300 {
        let bytes = format!("version {n}").into_bytes();
        let version = FileVersion::of(&bytes);
        saver.save(&file, bytes, expecting(expect));
        expect = Expect::Version(version);
    }
    assert_eq!(saver.finish(dir.path()), NONE);
    assert_eq!(fs::read(&file).unwrap(), b"version 299");

    // Another program's change stops all that follow, not only the first.
    save_file(&file, b"theirs", &SaveOptions::default()).unwrap();
    for n in 300..320 {
        let bytes = format!("version {n}").into_bytes();
        let version = FileVersion::of(&bytes);
        saver.save(&file, bytes, expecting(expect));
        expect = Expect::Version(version);
    }
    let failed = saver.finish(dir.path());
    assert_eq!(failed[0].1.problem, SaveProblem::Changed);
    assert_eq!(fs::read(&file).unwrap(), b"theirs");
    // The user says to keep their own.
    saver.save(&file, b"mine".to_vec(), SaveOptions::default());
    assert_eq!(saver.finish(dir.path()), NONE);
    assert_eq!(fs::read(&file).unwrap(), b"mine");
}

#[test]
fn dropping_it_saves_what_waits() {
    let dir = tempfile::tempdir().unwrap();
    let saver = FileSaver::new().unwrap();
    for n in 0..50 {
        let file = dir.path().join(format!("{n}"));
        saver.save(&file, vec![n], SaveOptions::default());
    }
    drop(saver);
    for n in 0..50 {
        assert_eq!(fs::read(dir.path().join(format!("{n}"))).unwrap(), [n]);
    }
}

/// Exercise the public finish API with a producer that has actually
/// submitted work. Its finite workload also lets a broken cutoff test
/// terminate rather than waiting for a stop signal that cannot be sent.
#[test]
fn finish_can_run_while_saves_are_submitted() {
    let dir = tempfile::tempdir().unwrap();
    let saver = FileSaver::new().unwrap();
    let file = dir.path().join("busy");
    let (started, ready) = std::sync::mpsc::sync_channel(0);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            saver.save(&file, 0u32.to_le_bytes().to_vec(), SaveOptions::default());
            started.send(()).unwrap();
            for n in 1..=500u32 {
                saver.save(&file, n.to_le_bytes().to_vec(), SaveOptions::default());
            }
        });
        ready.recv().unwrap();
        for _ in 0..20 {
            assert_eq!(saver.finish(dir.path()), NONE);
        }
    });
    assert_eq!(saver.finish(dir.path()), NONE);
    assert!(!saver.is_saving(dir.path()));
    assert_eq!(fs::read(&file).unwrap(), 500u32.to_le_bytes());
}
