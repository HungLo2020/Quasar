//! Saving the user's files: what stays, what is refused, and what is left
//! when it goes wrong.
use quasar_storage::*;
use std::{fs, path::Path};

fn expecting(contents: &[u8]) -> SaveOptions {
    SaveOptions {
        expect: Expect::Version(FileVersion::of(contents)),
        ..Default::default()
    }
}

/// The names in a folder: no temporary file may stay behind.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_version_is_the_same_however_it_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big");
    let bytes: Vec<u8> = (0..200_001u32).map(|i| (i * 7) as u8).collect();
    fs::write(&path, &bytes).unwrap();
    let version = FileVersion::of(&bytes);
    assert_eq!(FileVersion::read(&path).unwrap(), Some(version.clone()));
    assert_eq!(version.len(), 200_001);
    assert_eq!(FileVersion::read(&dir.path().join("none")).unwrap(), None);
    // Stored versions must stay readable: this one may never change.
    assert_eq!(
        serde_json::to_string(&FileVersion::of(b"Quasar")).unwrap(),
        r#"{"len":6,"checksum":"a3fc312bc8227cafc296c98e3933b7ce"}"#
    );
}

#[test]
fn changes_by_others_are_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("made/notes.txt");
    let new = SaveOptions {
        expect: Expect::Missing,
        ..Default::default()
    };
    let first = save_file(&path, b"one", &new).unwrap();
    assert_eq!(first, FileVersion::of(b"one"));
    let problem = |options: &SaveOptions| save_file(&path, b"mine", options).unwrap_err().problem;
    assert_eq!(problem(&new), SaveProblem::Exists);
    fs::write(&path, b"two").unwrap();
    assert_eq!(problem(&expecting(b"one")), SaveProblem::Changed);
    fs::write(&path, b"longer").unwrap();
    assert_eq!(problem(&expecting(b"one")), SaveProblem::Changed);
    assert_eq!(fs::read(&path).unwrap(), b"longer");
    fs::remove_file(&path).unwrap();
    assert_eq!(problem(&expecting(b"one")), SaveProblem::Removed);
    assert!(!path.exists());
    save_file(&path, b"mine", &SaveOptions::default()).unwrap();
    assert_eq!(names(path.parent().unwrap()), ["notes.txt"]);
}

#[test]
fn a_backup_has_the_contents_from_before() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    let options = SaveOptions {
        backup: true,
        ..Default::default()
    };
    save_file(&path, b"one", &options).unwrap();
    assert_eq!(names(dir.path()), ["a.txt"], "nothing to keep yet");
    save_file(&path, b"two", &options).unwrap();
    save_file(&path, b"three", &options).unwrap();
    assert_eq!(fs::read(dir.path().join("a.txt~")).unwrap(), b"two");
    assert_eq!(names(dir.path()), ["a.txt", "a.txt~"]);
}

/// Several writers each add one, again and again, and try anew when another
/// was faster.
#[test]
fn no_save_is_lost_among_many() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("count");
    save_file(&path, b"0", &SaveOptions::default()).unwrap();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let mut left = 25;
                while left > 0 {
                    // On Windows a file can't be read while it is replaced.
                    let Ok(old) = fs::read(&path) else { continue };
                    let count: u32 = std::str::from_utf8(&old).unwrap().parse().unwrap();
                    let new = (count + 1).to_string();
                    left -= u32::from(save_file(&path, new.as_bytes(), &expecting(&old)).is_ok());
                }
            });
        }
    });
    assert_eq!(fs::read(&path).unwrap(), b"100");
}

#[test]
fn a_change_that_was_told_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    let options = SaveOptions::default();
    fs::write(&path, b"old").unwrap();
    let mut watch = FileWatch::new(&path).unwrap();
    let refused = |watch: &mut FileWatch| {
        let refused = watch.save(b"mine", &SaveOptions::default());
        refused.unwrap_err().problem
    };

    // However often somebody looks, while the person decides.
    fs::write(&path, b"theirs").unwrap();
    assert_eq!(watch.check().unwrap(), Some(FileChange::Changed));
    for _ in 0..3 {
        assert_eq!(watch.check().unwrap(), None);
        assert!(watch.is_outdated());
        assert_eq!(refused(&mut watch), SaveProblem::Changed);
    }
    assert_eq!(watch.base(), Some(&FileVersion::of(b"old")));

    // Keep mine: but not over what came after that.
    watch.accept();
    fs::write(&path, b"theirs, again").unwrap();
    assert_eq!(refused(&mut watch), SaveProblem::Changed);
    assert_eq!(watch.check().unwrap(), Some(FileChange::Changed));
    watch.accept();
    watch.save(b"mine", &options).unwrap();
    assert!(!watch.is_outdated());

    // Use theirs.
    fs::write(&path, b"new ones").unwrap();
    assert_eq!(watch.read().unwrap().as_deref(), Some(&b"new ones"[..]));
    assert_eq!(watch.check().unwrap(), None);
    watch.save(b"mine", &options).unwrap();

    // The same contents came back: nothing to decide.
    fs::write(&path, b"others").unwrap();
    watch.check().unwrap();
    fs::write(&path, b"mine").unwrap();
    watch.check().unwrap();
    assert!(!watch.is_outdated());
    watch.save(b"mine", &options).unwrap();

    // A deleted file doesn't come back by itself either.
    fs::remove_file(&path).unwrap();
    assert_eq!(watch.check().unwrap(), Some(FileChange::Removed));
    assert_eq!(refused(&mut watch), SaveProblem::Removed);
    assert!(!path.exists());
    watch.overwrite(b"mine", &options).unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(watch.read().unwrap(), None);
    watch.save(b"mine", &options).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"mine");
}

#[test]
fn a_watch_tells_each_change_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    let mut watch = FileWatch::new(&path).unwrap();
    assert_eq!(watch.check().unwrap(), None);
    watch.save(b"mine", &SaveOptions::default()).unwrap();
    assert_eq!(watch.check().unwrap(), None, "the program's own save");
    fs::write(&path, b"theirs, longer").unwrap();
    let refused = watch.save(b"mine", &SaveOptions::default()).unwrap_err();
    assert_eq!(refused.problem, SaveProblem::Changed);
    assert_eq!(watch.check().unwrap(), Some(FileChange::Changed));
    assert_eq!(watch.check().unwrap(), None);
    // The same contents again, only newer.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_modified(later).unwrap();
    assert_eq!(watch.check().unwrap(), None);
    fs::remove_file(&path).unwrap();
    assert_eq!(watch.check().unwrap(), Some(FileChange::Removed));
    assert_eq!(watch.check().unwrap(), None);
    assert!(watch.version().is_none());
    fs::write(&path, b"back").unwrap();
    assert_eq!(watch.check().unwrap(), Some(FileChange::Changed));
    watch.overwrite(b"mine", &SaveOptions::default()).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"mine");
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        ffi::CString,
        os::unix::{ffi::OsStrExt, fs::*},
        path::PathBuf,
        process::Command,
    };

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().mode() & 0o7777
    }
    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    fn is_root() -> bool {
        unsafe { libc::geteuid() == 0 }
    }

    #[test]
    fn permissions_stay_and_new_files_get_the_usual_ones() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.sh");
        save_file(&path, b"a", &SaveOptions::default()).unwrap();
        let usual = dir.path().join("usual");
        fs::write(&usual, b"").unwrap();
        assert_eq!(mode(&path), mode(&usual));
        set_mode(&path, 0o751);
        save_file(&path, b"b", &SaveOptions::default()).unwrap();
        assert_eq!(
            (mode(&path), fs::read(&path).unwrap()),
            (0o751, b"b".into())
        );
    }

    #[test]
    fn links_are_followed_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("real/file");
        let link = dir.path().join("link");
        // The link leads through another one, to a file that is not there.
        symlink("other", &link).unwrap();
        symlink("real/file", dir.path().join("other")).unwrap();
        save_file(&link, b"a", &SaveOptions::default()).unwrap();
        save_file(&link, b"b", &expecting(b"a")).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"b");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());

        let twin = dir.path().join("twin");
        fs::hard_link(&file, &twin).unwrap();
        let id = fs::metadata(&file).unwrap().ino();
        save_file(&twin, b"both", &expecting(b"b")).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"both");
        assert_eq!(fs::metadata(&twin).unwrap().ino(), id);
        assert_eq!(names(&dir.path().join("real")), ["file"]);

        let ring = dir.path().join("ring");
        symlink("ring", &ring).unwrap();
        assert!(save_file(&ring, b"x", &SaveOptions::default()).is_err());
    }

    #[test]
    fn a_backup_does_not_write_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let (path, other) = (dir.path().join("a"), dir.path().join("other"));
        fs::write(&path, b"old").unwrap();
        fs::write(&other, b"keep").unwrap();
        symlink(&other, dir.path().join("a~")).unwrap();
        let options = SaveOptions {
            backup: true,
            ..Default::default()
        };
        save_file(&path, b"new", &options).unwrap();
        assert_eq!(fs::read(&other).unwrap(), b"keep");
        assert_eq!(fs::read(dir.path().join("a~")).unwrap(), b"old");
    }

    #[test]
    fn read_only_files_need_a_yes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        fs::write(&path, b"old").unwrap();
        set_mode(&path, 0o444);
        // The administrator may write everywhere.
        if !is_root() {
            let refused = save_file(&path, b"new", &SaveOptions::default()).unwrap_err();
            assert_eq!(refused.problem, SaveProblem::ReadOnly);
            assert_eq!(fs::read(&path).unwrap(), b"old");
        }
        let yes = SaveOptions {
            replace_read_only: true,
            ..Default::default()
        };
        for hard_link in [false, true] {
            if hard_link {
                fs::hard_link(&path, dir.path().join("b")).unwrap();
            }
            save_file(&path, b"new", &yes).unwrap();
            assert_eq!(
                (mode(&path), fs::read(&path).unwrap()),
                (0o444, b"new".into())
            );
        }
    }

    #[test]
    fn a_folder_that_takes_no_new_files_is_no_problem() {
        if is_root() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("locked");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a"), b"old").unwrap();
        set_mode(&folder, 0o555);
        let saved = save_file(&folder.join("a"), b"new", &SaveOptions::default());
        let new = save_file(&folder.join("b"), b"new", &SaveOptions::default());
        set_mode(&folder, 0o755);
        saved.unwrap();
        assert_eq!(new.unwrap_err().problem, SaveProblem::NotAllowed);
        assert_eq!(fs::read(folder.join("a")).unwrap(), b"new");
    }

    #[test]
    fn pipes_and_folders_are_refused_without_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let pipe = dir.path().join("pipe");
        let name = CString::new(pipe.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        for path in [&pipe, dir.path()] {
            assert!(FileVersion::read(path).is_err());
            assert!(save_file(path, b"x", &SaveOptions::default()).is_err());
        }
    }

    #[test]
    fn a_full_disk_is_told_apart() {
        let of = |code| SaveProblem::of(&std::io::Error::from_raw_os_error(code));
        assert_eq!(of(libc::ENOSPC), SaveProblem::DiskFull);
        assert_eq!(of(libc::EDQUOT), SaveProblem::DiskFull);
        assert_eq!(of(libc::EACCES), SaveProblem::NotAllowed);
        assert_eq!(of(libc::EIO), SaveProblem::Failed);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn extended_attributes_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        fs::write(&path, b"a").unwrap();
        let file = CString::new(path.as_os_str().as_bytes()).unwrap();
        let name = c"user.quasar";
        let set =
            unsafe { libc::setxattr(file.as_ptr(), name.as_ptr(), b"yes".as_ptr().cast(), 3, 0) };
        if set != 0 {
            return; // This file system has none.
        }
        save_file(&path, b"b", &SaveOptions::default()).unwrap();
        let mut value = [0u8; 8];
        let len =
            unsafe { libc::getxattr(file.as_ptr(), name.as_ptr(), value.as_mut_ptr().cast(), 8) };
        assert_eq!(&value[..len as usize], b"yes");
    }

    /// The test starts itself again with a limit on the size of files, which
    /// fails writes like a full disk does.
    #[test]
    fn a_full_disk_leaves_the_old_contents() {
        const FOLDER: &str = "QUASAR_TEST_FULL_DISK";
        let test = "unix::a_full_disk_leaves_the_old_contents";
        if let Some(folder) = std::env::var_os(FOLDER) {
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                let limit = libc::rlimit {
                    rlim_cur: 64,
                    rlim_max: 64,
                };
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            for name in ["alone", "linked", "new"] {
                let path = PathBuf::from(&folder).join(name);
                let failed = save_file(&path, &[b'x'; 200], &SaveOptions::default());
                assert_eq!(failed.unwrap_err().problem, SaveProblem::Failed, "{name}");
            }
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        for name in ["alone", "linked"] {
            fs::write(dir.path().join(name), b"old").unwrap();
        }
        fs::hard_link(dir.path().join("linked"), dir.path().join("twin")).unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(FOLDER, dir.path())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(names(dir.path()), ["alone", "linked", "twin"]);
        for name in names(dir.path()) {
            assert_eq!(fs::read(dir.path().join(name)).unwrap(), b"old");
        }
    }
}
