//! Save slots, and what happens to them when things go wrong.
use quasar_storage::slots::{SaveInfo, Slots};
use std::fs;
use std::path::Path;

fn slots() -> (tempfile::TempDir, Slots) {
    let folder = tempfile::tempdir().unwrap();
    let slots = Slots::new(folder.path().join("saves"));
    (folder, slots)
}

fn save(slots: &Slots, slot: &str, name: &str, text: &str, keep: usize) {
    let base = slots.newest(slot).unwrap().map(|s| s.path);
    let mut copy = slots.begin(slot, base.as_deref()).unwrap();
    copy.write("world.json", text.as_bytes()).unwrap();
    copy.finish(SaveInfo::new(name), keep).unwrap();
}

fn text(slots: &Slots, slot: &str) -> String {
    let saved = slots.newest(slot).unwrap().unwrap();
    fs::read_to_string(saved.path.join("world.json")).unwrap()
}

#[test]
fn slots_are_listed_copied_and_deleted() {
    let (_folder, slots) = slots();
    assert!(slots.list().unwrap().is_empty());
    assert_eq!(slots.free("My World!"), "my-world");
    save(&slots, "my-world", "My World!", "one", 3);
    assert_eq!(slots.free("My World!"), "my-world-2");
    assert_eq!(slots.free("../?"), "save");
    slots.copy("my-world", "other", "Another").unwrap();
    assert!(slots.copy("my-world", "other", "Again").is_err());
    assert!(slots.copy("nothing", "new", "New").is_err());
    save(&slots, "my-world", "My World!", "two", 3);
    assert_eq!(text(&slots, "my-world"), "two");
    assert_eq!(text(&slots, "other"), "one");
    let all = slots.list().unwrap();
    let mut names: Vec<_> = all.into_iter().map(|s| s.info.name).collect();
    names.sort();
    assert_eq!(names, ["Another", "My World!"]);
    slots.delete("my-world").unwrap();
    assert_eq!(slots.list().unwrap().len(), 1);
    for bad in ["", ".", "..", "a/b", ".hidden", "c:"] {
        assert!(slots.begin(bad, None).is_err(), "{bad:?}");
    }
}

#[test]
fn older_copies_stay_until_there_are_enough() {
    let (_folder, slots) = slots();
    for i in 0..5 {
        save(&slots, "a", "A", &i.to_string(), 3);
    }
    let copies = slots.copies("a").unwrap();
    assert_eq!(copies.iter().map(|c| c.copy).collect::<Vec<_>>(), [5, 4, 3]);

    // The newest is damaged: the one before counts.
    assert!(!slots.is_damaged("a").unwrap());
    fs::write(copies[0].path.join("world.json"), "").unwrap();
    assert_eq!(text(&slots, "a"), "3");
    assert!(slots.is_damaged("a").unwrap());
    fs::write(copies[1].path.join("save.json"), "{").unwrap();
    assert_eq!(text(&slots, "a"), "2");
}

/// Stopped at any point, a save leaves the one before.
#[test]
fn half_a_save_is_none() {
    let (_folder, slots) = slots();
    let count = || fs::read_dir(slots.root().join("a")).unwrap().count();
    save(&slots, "a", "A", "old", 1);
    let mut copy = slots.begin("a", None).unwrap();
    copy.write("world.json", b"new").unwrap();
    // The program ends here.
    std::mem::forget(copy);
    assert_eq!(text(&slots, "a"), "old");
    // The one that this continues is still there until the next.
    save(&slots, "a", "A", "newer", 1);
    assert_eq!(text(&slots, "a"), "newer");
    assert_eq!(count(), 2);
    // One that fails cleans up after itself.
    drop(slots.begin("a", None).unwrap());
    assert_eq!(count(), 2);
}

#[test]
fn files_go_on_in_the_next_copy() {
    let (_folder, slots) = slots();
    let mut copy = slots.begin("a", None).unwrap();
    copy.write("land/1.json", b"hills").unwrap();
    assert!(copy.write("../out.json", b"").is_err());
    assert!(copy.reuse("land/1.json").is_err());
    let first = copy.finish(SaveInfo::new("A"), 2).unwrap();
    let mut copy = slots.begin("b", Some(&first)).unwrap();
    copy.reuse("land/1.json").unwrap();
    copy.finish(SaveInfo::new("B"), 2).unwrap();
    slots.delete("a").unwrap();
    let saved = slots.newest("b").unwrap().unwrap();
    assert_eq!(fs::read(saved.path.join("land/1.json")).unwrap(), b"hills");
}

/// A slot can be a folder that the game keeps other files in.
#[test]
fn files_of_the_game_stay() {
    let (_folder, slots) = slots();
    let world = slots.root().join("world");
    let own = ["level.dat", "12/a", "000001/a", "000003/a", ".deleted-it/a"];
    for file in own {
        let file = world.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "mine").unwrap();
    }
    let all_there = || own.iter().all(|f| world.join(f).exists());
    assert_eq!(slots.newest("world").unwrap(), None);
    for text in ["one", "two", "three"] {
        save(&slots, "world", "World", text, 1);
        assert!(all_there());
    }
    assert_eq!(text(&slots, "world"), "three");

    // Neither is a save, but both are from here.
    let mut half = slots.begin("world", None).unwrap();
    half.write("world.json", b"half").unwrap();
    std::mem::forget(half);
    fs::create_dir(world.join(".deleted-000002")).unwrap();
    slots.delete("world").unwrap();
    assert!(all_there());
    assert_eq!(fs::read_dir(&world).unwrap().count(), own.len());
    assert!(slots.list().unwrap().is_empty());
    assert!(slots.delete("nothing").is_err());

    save(&slots, "alone", "Alone", "one", 1);
    slots.delete("alone").unwrap();
    assert!(!slots.root().join("alone").exists());
}

#[test]
fn a_format_cannot_write_over_the_files_that_make_a_save() {
    let (_folder, slots) = slots();
    let mut copy = slots.begin("a", None).unwrap();
    for file in ["save.json", "Save.json", "unfinished"] {
        assert!(copy.write(file, b"{}").is_err(), "{file}");
    }
}

fn worlds() -> (tempfile::TempDir, Slots) {
    let folder = tempfile::tempdir().unwrap();
    let slots = Slots::new(folder.path()).in_place(".quasar");
    fs::create_dir(folder.path().join("north")).unwrap();
    fs::write(folder.path().join("north/level.dat"), "mine").unwrap();
    (folder, slots)
}

/// Every file in a slot with its text, but for those of the save itself.
fn all_files(slots: &Slots) -> Vec<(String, String)> {
    fn add(folder: &Path, name: &str, all: &mut Vec<(String, String)>) {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let name = format!("{name}{}", entry.file_name().display());
            if entry.path().is_dir() {
                add(&entry.path(), &format!("{name}/"), all);
            } else if name != ".quasar/save.json" {
                all.push((name, fs::read_to_string(entry.path()).unwrap()));
            }
        }
    }
    let mut all = Vec::new();
    add(&slots.root().join("north"), "", &mut all);
    all.sort();
    all
}

fn commit(slots: &Slots, files: &[(&str, &str)], gone: &[&str]) {
    let base = slots.newest("north").unwrap().map(|s| s.path);
    let mut copy = slots.begin("north", base.as_deref()).unwrap();
    for (file, text) in files {
        copy.write(file, text.as_bytes()).unwrap();
    }
    copy.reuse_rest(|f| !gone.contains(&f)).unwrap();
    copy.finish(SaveInfo::new("North"), 3).unwrap();
}

fn expect(slots: &Slots, files: &[(&str, &str)]) {
    let files = files.iter().map(|(f, t)| ((*f).into(), (*t).into()));
    assert_eq!(all_files(slots), files.collect::<Vec<_>>());
}

#[test]
fn a_save_in_place() {
    let (_folder, slots) = worlds();
    assert_eq!(slots.newest("north").unwrap(), None);
    commit(
        &slots,
        &[("a/1", "one"), ("a/2", "two"), ("picture.png", "p")],
        &[],
    );
    let level = ("level.dat", "mine");
    let picture = (".quasar/picture.png", "p");
    expect(&slots, &[picture, ("a/1", "one"), ("a/2", "two"), level]);
    let saved = slots.newest("north").unwrap().unwrap();
    assert_eq!(fs::read(saved.picture().unwrap()).unwrap(), b"p");

    // Only what changed is touched.
    let time = || {
        fs::metadata(saved.path.join("a/2"))
            .unwrap()
            .modified()
            .unwrap()
    };
    let before = time();
    commit(&slots, &[("a/1", "new"), ("b/c/3", "three")], &[]);
    assert_eq!(time(), before);
    commit(&slots, &[], &["b/c/3"]);
    expect(&slots, &[picture, ("a/1", "new"), ("a/2", "two"), level]);
    assert!(!saved.path.join("b").exists());
    assert_eq!(slots.list().unwrap().len(), 1);
    assert_eq!(slots.copies("north").unwrap().len(), 1);

    // A file of the game is not written over, and the save stays.
    let mut copy = slots.begin("north", Some(&saved.path)).unwrap();
    copy.write("level.dat", b"yours").unwrap();
    assert!(copy.write(".quasar/save.json", b"").is_err());
    copy.reuse_rest(|_| true).unwrap();
    let e = copy.finish(SaveInfo::new("North"), 1).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
    expect(&slots, &[picture, ("a/1", "new"), ("a/2", "two"), level]);

    slots.copy("north", "south", "South").unwrap();
    let south = slots.newest("south").unwrap().unwrap();
    assert_eq!(fs::read(south.path.join("a/1")).unwrap(), b"new");
    assert!(south.picture().is_some());

    fs::write(saved.path.join("a/1"), "").unwrap();
    assert!(slots.is_damaged("north").unwrap());
    // Still the only one there is.
    assert!(slots.newest("north").unwrap().is_some());
    assert!(slots.check("north", "new").is_ok());
    for bad in ["level.dat", ".quasar/x", "../x"] {
        assert!(slots.check("north", bad).is_err(), "{bad}");
    }
    slots.delete("north").unwrap();
    expect(&slots, &[level]);
    slots.delete("south").unwrap();
    assert!(!slots.root().join("south").exists());
}

/// Stopped after any number of steps, it is the save before or the new one.
#[test]
fn a_save_in_place_is_cut_short() {
    let new = [("a/1", "new"), ("b/3", "three")];
    for steps in 0..6 {
        let (_folder, slots) = worlds();
        commit(&slots, &[("a/1", "one"), ("a/2", "two")], &[]);
        let north = slots.root().join("north");
        let own = north.join(".quasar");
        // Another slot gives what `next.json` says.
        let (_other, done) = worlds();
        commit(&done, &[("a/1", "one"), ("a/2", "two")], &[]);
        commit(&done, &new, &["a/2"]);

        let mut copy = slots.begin("north", Some(&north)).unwrap();
        for (file, text) in new {
            copy.write(file, text.as_bytes()).unwrap();
        }
        std::mem::forget(copy);
        let to = own.join("next.json");
        let step: [&dyn Fn(); 5] = [
            &|| {
                fs::copy(done.root().join("north/.quasar/save.json"), &to).unwrap();
            },
            &|| fs::rename(own.join("new/a/1"), north.join("a/1")).unwrap(),
            &|| {
                fs::create_dir(north.join("b")).unwrap();
                fs::rename(own.join("new/b/3"), north.join("b/3")).unwrap();
            },
            &|| fs::remove_file(north.join("a/2")).unwrap(),
            &|| fs::rename(&to, own.join("save.json")).unwrap(),
        ];
        step[..steps].iter().for_each(|step| step());

        let level = ("level.dat", "mine");
        let saved = slots.newest("north").unwrap().expect("one or the other");
        if steps == 0 {
            assert_eq!(saved.info.files.len(), 2);
            commit(&slots, &[], &[]);
            expect(&slots, &[("a/1", "one"), ("a/2", "two"), level]);
        } else {
            commit(&slots, &[], &[]);
            expect(&slots, &[("a/1", "new"), ("b/3", "three"), level]);
        }
    }
}

/// Names in a file that comes from somebody else never lead out of the slot.
#[test]
fn names_from_the_disk_stay_in_the_slot() {
    let bad = |info: &Path, name: &Path| {
        let text = serde_json::json!({"name": "Bad", "files": {name.to_str().unwrap(): 4}});
        fs::write(info, text.to_string()).unwrap();
    };
    let (folder, slots) = worlds();
    let outside = folder.path().join("notes.txt");
    fs::write(&outside, "mine").unwrap();
    for name in [Path::new("../notes.txt"), &outside] {
        commit(&slots, &[("a/1", "one")], &[]);
        let own = slots.root().join("north/.quasar");
        for info in ["save.json", "next.json"] {
            bad(&own.join(info), name);
            let _ = slots.newest("north");
        }
        let mut copy = slots.begin("north", None).unwrap();
        copy.write("a/1", b"new").unwrap();
        copy.finish(SaveInfo::new("North"), 1).unwrap();
        bad(&own.join("save.json"), name);
        assert_eq!(slots.newest("north").unwrap(), None);
        slots.delete("north").unwrap();
        assert_eq!(fs::read(&outside).unwrap(), b"mine");
        fs::remove_file(slots.root().join("north/a/1")).unwrap();
    }

    let (_folder, slots) = self::slots();
    save(&slots, "a", "A", "one", 2);
    save(&slots, "a", "A", "two", 2);
    let newest = slots.newest("a").unwrap().unwrap().path;
    fs::write(slots.root().join("a/x"), "mine").unwrap();
    bad(&newest.join("save.json"), Path::new("../x"));
    assert_eq!(text(&slots, "a"), "one");
}

/// Nobody knows any more which files are of the save, but it goes on.
#[test]
fn a_save_in_place_without_its_info() {
    for file in ["save.json", "next.json"] {
        let (_folder, slots) = worlds();
        commit(&slots, &[("a/1", "one"), ("a/2", "two")], &[]);
        let north = slots.root().join("north");
        let own = north.join(".quasar");
        fs::remove_file(own.join("save.json")).unwrap();
        fs::write(own.join(file), "{").unwrap();
        assert_eq!(slots.newest("north").unwrap(), None);
        assert!(slots.list().unwrap().is_empty());
        assert_eq!(slots.damaged().unwrap(), ["north"]);

        // The game still runs, and knows that `a/2` did not change.
        let mut copy = slots.begin("north", Some(&north)).unwrap();
        copy.write("a/1", b"new").unwrap();
        copy.reuse("a/2").unwrap();
        copy.finish(SaveInfo::new("North"), 1).unwrap();
        let saved = slots.newest("north").unwrap().unwrap();
        assert_eq!(saved.info.files.len(), 2);
        assert!(!slots.is_damaged("north").unwrap());
        assert!(slots.damaged().unwrap().is_empty());

        // One that does not know of `a/2` leaves it, and may have one later.
        fs::write(own.join("save.json"), "{").unwrap();
        for files in [&["a/1"][..], &["a/1", "a/2"]] {
            let mut copy = slots.begin("north", None).unwrap();
            for file in files {
                copy.write(file, b"last").unwrap();
            }
            copy.finish(SaveInfo::new("North"), 1).unwrap();
        }
        assert_eq!(fs::read(north.join("a/2")).unwrap(), b"last");

        fs::write(own.join("save.json"), "{").unwrap();
        slots.delete("north").unwrap();
        assert!(!own.exists());
        assert_eq!(fs::read(north.join("level.dat")).unwrap(), b"mine");
    }
}

/// What can't be cleared away does not make a save that is there a failed
/// one.
#[test]
fn a_save_counts_when_tidying_up_fails() {
    let (_folder, slots) = slots();
    save(&slots, "a", "A", "one", 1);
    let blocked = slots.root().join("a/.deleted-000001");
    fs::write(&blocked, "in the way").unwrap();
    save(&slots, "a", "A", "two", 1);
    save(&slots, "a", "A", "three", 1);
    assert_eq!(text(&slots, "a"), "three");
    fs::remove_file(&blocked).unwrap();
    save(&slots, "a", "A", "four", 1);
    let copies = slots.copies("a").unwrap();
    assert_eq!(copies.iter().map(|c| c.copy).collect::<Vec<_>>(), [4, 3]);

    let (_folder, slots) = worlds();
    commit(&slots, &[("a/1", "one")], &[]);
    let file = slots.root().join("north/a/1");
    fs::remove_file(&file).unwrap();
    fs::create_dir_all(file.join("x")).unwrap();
    let mut copy = slots.begin("north", None).unwrap();
    copy.write("a/1", b"new").unwrap();
    let e = copy.finish(SaveInfo::new("New"), 1).unwrap_err();
    assert!(e.to_string().contains("the save is whole"), "{e}");
    fs::remove_dir_all(&file).unwrap();
    let saved = slots.newest("north").unwrap().unwrap();
    assert_eq!(saved.info.name, "New");
    assert_eq!(fs::read(file).unwrap(), b"new");
}

/// Older versions of Windows can't make folders with these names.
#[test]
fn slots_are_not_called_like_devices() {
    let (_folder, slots) = slots();
    for (name, slot) in [
        ("Con", "con-2"),
        ("nul", "nul-2"),
        ("COM1", "com1-2"),
        ("Lpt9", "lpt9-2"),
        ("Comet", "comet"),
        ("com10", "com10"),
        ("com", "com"),
        ("Aux in", "aux-in"),
    ] {
        assert_eq!(slots.free(name), slot);
    }
}
