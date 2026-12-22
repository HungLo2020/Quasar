//! Save slots, and what happens to them when things go wrong.
use quasar_storage::slots::{SaveInfo, Slots};
use std::fs;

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
