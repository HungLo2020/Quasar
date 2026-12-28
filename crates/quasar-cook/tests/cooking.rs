//! Cooking whole projects.
use quasar_assets::{AssetFiles, AssetPath};
use quasar_cook::*;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use tempfile::TempDir;

/// Upper case, with the texts that `@name` lines name in the middle. A line
/// `+name` makes another file.
struct Shout;

#[derive(Default, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
struct ShoutSettings {
    mark: String,
    twice: bool,
}

impl Processor for Shout {
    type Settings = ShoutSettings;
    const NAME: &'static str = "shout";
    const VERSION: u32 = 1;

    fn takes(&self, path: &AssetPath) -> bool {
        path.as_str().ends_with(".txt")
    }

    fn process(&self, job: &mut Job<'_>, settings: &ShoutSettings) -> Result<(), String> {
        let mut out = String::new();
        for line in job.text()?.lines() {
            if let Some(name) = line.strip_prefix('@') {
                out += &job.files().read_text(name).map_err(|e| e.to_string())?;
            } else if let Some(name) = line.strip_prefix('+') {
                job.put_at(name, line);
            } else if line == "bad" {
                return Err("line 1 is bad".into());
            } else {
                out += line;
            }
        }
        job.put(out.to_uppercase().repeat(1 + usize::from(settings.twice)) + &settings.mark);
        Ok(())
    }
}

fn project(files: &[(&str, &str)]) -> TempDir {
    let project = tempfile::tempdir().unwrap();
    fs::create_dir(project.path().join("assets")).unwrap();
    files
        .iter()
        .for_each(|(path, text)| put(&project, path, text));
    project
}

fn put(project: &TempDir, path: &str, content: impl AsRef<[u8]>) {
    let path = project.path().join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn cooker() -> Cooker {
    Cooker::new().with(Shout)
}

fn cook_with(project: &TempDir, options: &CookOptions<'_>) -> Result<CookReport, String> {
    cooker().cook(&CookSettings::load(project.path())?, options)
}

fn cook(project: &TempDir) -> CookReport {
    let report = cook_with(project, &CookOptions::default()).unwrap();
    let failed: Vec<_> = report.failed().map(|f| &f.error).collect();
    assert!(failed.is_empty(), "{failed:?}");
    report
}

/// All files in a folder, with what is in them.
fn all(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let files = AssetFiles::folder(folder);
    let list = files.list("", true).unwrap();
    let read = |path: AssetPath| (path.to_string(), files.read(path.as_str()).unwrap());
    list.into_iter().map(read).collect()
}

fn cooked(project: &TempDir, path: &str) -> String {
    fs::read_to_string(project.path().join("cooked").join(path)).unwrap_or_default()
}

fn made(report: &CookReport) -> Vec<&str> {
    let made = report.files.iter().filter(|f| f.state == CookState::Made);
    made.map(|f| f.path.as_str()).collect()
}

#[test]
fn only_what_changed_is_made_again() {
    let project = project(&[
        ("assets/a.txt", "hello\n@part.txt\n+more/extra.dat"),
        ("assets/part.txt", " you"),
        ("assets/lone.txt", "alone"),
        ("assets/raw.bin", "raw"),
    ]);
    let first = cook(&project);
    assert_eq!(made(&first), ["a.txt", "lone.txt", "part.txt"]);
    assert_eq!(cooked(&project, "a.txt"), "HELLO YOU");
    assert_eq!(cooked(&project, "more/extra.dat"), "+more/extra.dat");
    assert_eq!(cooked(&project, "raw.bin"), "raw");

    assert!(cook(&project).is_current());
    // The one that reads it is made again too.
    put(&project, "assets/part.txt", " there");
    assert_eq!(made(&cook(&project)), ["a.txt", "part.txt"]);
    assert_eq!(cooked(&project, "a.txt"), "HELLO THERE");

    // What a changed file no longer makes goes, with its empty folder.
    put(&project, "assets/a.txt", "bye");
    let report = cook(&project);
    assert_eq!(made(&report), ["a.txt"]);
    assert_eq!(report.removed, ["more/extra.dat"]);
    assert!(!project.path().join("cooked/more").exists());
    fs::remove_file(project.path().join("assets/raw.bin")).unwrap();
    assert_eq!(cook(&project).removed, ["raw.bin"]);

    // A clean run has the same result, to the byte.
    let before = all(&project.path().join("cooked"));
    fs::remove_dir_all(project.path().join("cooked")).unwrap();
    fs::remove_dir_all(project.path().join(".quasar")).unwrap();
    let one = CookOptions {
        threads: 1,
        ..Default::default()
    };
    cook_with(&project, &one).unwrap();
    assert!(before == all(&project.path().join("cooked")));
}

#[test]
fn settings_reach_the_files_they_are_for() {
    let project = project(&[
        ("assets/a.txt", "a"),
        ("assets/deep/b.txt", "b"),
        ("assets/deep/note.txt", "n"),
        ("assets/deep/same.txt", "same"),
    ]);
    cook(&project);
    let rules = r#"
        [[rule]]
        files = "**/*.txt"
        shout.mark = "!"

        [[rule]]
        files = ["deep/b.txt", "deep/x.txt"]
        shout = { mark = "?", twice = true }

        [[rule]]
        files = "**/*.txt"
        leave_out = true

        [[rule]]
        files = ["a.txt", "deep/b.txt", "deep/same.txt"]
        leave_out = false

        [[rule]]
        files = "deep/same.*"
        keep = true
    "#;
    put(&project, "cook.toml", rules);
    let report = cook(&project);
    assert_eq!(made(&report), ["a.txt", "deep/b.txt"]);
    assert_eq!(cooked(&project, "a.txt"), "A!");
    assert_eq!(cooked(&project, "deep/b.txt"), "BB?");
    assert_eq!(cooked(&project, "deep/same.txt"), "same");
    assert!(!project.path().join("cooked/deep/note.txt").exists());

    let settings = CookSettings::load(project.path()).unwrap();
    let why = |path| cooker().explain(&settings, path).unwrap();
    assert!(why("deep/b.txt").contains("mark = \"?\"  (rule 2)"));
    assert!(why("a.txt").contains("twice = false  (default)"));
    assert!(why("deep/note.txt").contains("left out by rule 3"));
    assert!(cooker().explain(&settings, "none.txt").is_err());

    // Only the one whose settings changed.
    put(
        &project,
        "cook.toml",
        rules.replace("twice = true", "twice = false"),
    );
    assert_eq!(made(&cook(&project)), ["deep/b.txt"]);

    for (wrong, says) in [
        (
            "[[rule]]\nfiles = \"*\"\nshuot.mark = \"!\"",
            "no processor",
        ),
        ("[[rule]]\nfiles = \"*\"\nshout.mrak = \"!\"", "mrak"),
        ("[[rule]]\nfiles = \"*\"\nkeep = 3", "true or false"),
        ("[[rule]]\nkeep = true", "files"),
        ("outptu = \"x\"", "outptu"),
    ] {
        put(&project, "cook.toml", wrong);
        let error = cook_with(&project, &CookOptions::default()).unwrap_err();
        let says = if says == "no processor" {
            "there are the processors"
        } else {
            says
        };
        assert!(error.contains(says), "{error}");
    }
}

#[test]
fn mistakes_leave_the_output_as_it_was() {
    let project = project(&[("assets/a.txt", "one"), ("assets/b.txt", "two")]);
    cook(&project);
    put(&project, "assets/a.txt", "bad");
    put(&project, "assets/b.txt", "three");
    let report = cook_with(&project, &CookOptions::default()).unwrap();
    let failed: Vec<_> = report
        .failed()
        .map(|f| (&*f.path, f.error.as_deref()))
        .collect();
    assert_eq!(failed, [("a.txt", Some("line 1 is bad"))]);
    assert_eq!(cooked(&project, "b.txt"), "TWO");
    // Work that was done isn't lost.
    put(&project, "assets/a.txt", "one");
    let check = CookOptions {
        only_check: true,
        ..Default::default()
    };
    let report = cook_with(&project, &check).unwrap();
    assert!(report.failed().next().is_none() && report.written.is_empty());
    assert_eq!(cooked(&project, "b.txt"), "TWO");
    let report = cook(&project);
    assert!(made(&report).is_empty());
    assert_eq!(cooked(&project, "b.txt"), "THREE");

    // Lenient ships the file as it is.
    put(&project, "assets/a.txt", "bad");
    let lenient = CookOptions {
        lenient: true,
        ..Default::default()
    };
    let report = cook_with(&project, &lenient).unwrap();
    assert_eq!(report.failed().count(), 1);
    assert_eq!(cooked(&project, "a.txt"), "bad");

    // Two that make the same file.
    put(&project, "assets/a.txt", "+b.txt");
    let report = cook_with(&project, &CookOptions::default()).unwrap();
    let error = report.failed().next().unwrap().error.clone().unwrap();
    assert!(error.contains("both make b.txt"), "{error}");
    // A file outside of the output.
    put(&project, "assets/a.txt", "+../../away");
    let report = cook_with(&project, &CookOptions::default()).unwrap();
    assert_eq!(report.failed().count(), 1);
}

#[test]
fn damage_and_interruptions_heal() {
    let project = project(&[("assets/a.txt", "one"), ("assets/b.txt", "two")]);
    cook(&project);
    let folder = project.path().join("cooked");
    let good = all(&folder);
    // The output.
    fs::remove_file(folder.join("a.txt")).unwrap();
    assert_eq!(cook(&project).written, ["a.txt"]);
    // A list from the middle of writing, with a file of the same length.
    let list = cooked(&project, MANIFEST);
    let mut manifest: Manifest = serde_json::from_str(&list).unwrap();
    manifest.files.get_mut("a.txt").unwrap().sum.clear();
    put(
        &project,
        "cooked/cooked.json",
        serde_json::to_vec(&manifest).unwrap(),
    );
    put(&project, "cooked/a.txt", "XXX");
    cook(&project);
    assert!(good == all(&folder));
    // Results in the cache that rotted.
    let mut rotten = 0;
    let cache = project.path().join(".quasar/cook/made");
    for folder in fs::read_dir(&cache).unwrap().flatten() {
        for file in fs::read_dir(folder.path()).unwrap().flatten() {
            fs::write(file.path(), "XXX").unwrap();
            rotten += 1;
        }
    }
    assert_eq!(rotten, 2);
    fs::remove_dir_all(&folder).unwrap();
    cook(&project);
    assert!(good == all(&folder));
    // The list of the cache.
    put(&project, ".quasar/cook/index.json", "{");
    assert!(cook(&project).written.is_empty());
    // Stopped by the user.
    put(&project, "assets/a.txt", "new");
    let stop = AtomicBool::new(true);
    let options = CookOptions {
        cancel: Some(&stop),
        ..Default::default()
    };
    assert!(cook_with(&project, &options).is_err());
    assert!(good == all(&folder));
}

#[test]
fn a_dry_run_changes_nothing() {
    let project = project(&[("assets/a.txt", "one"), ("assets/raw.bin", "raw")]);
    let dry = CookOptions {
        dry_run: true,
        ..Default::default()
    };
    let report = cook_with(&project, &dry).unwrap();
    assert_eq!(report.written, ["a.txt", "raw.bin"]);
    assert!(!report.is_current());
    assert!(!project.path().join("cooked").exists());
    assert!(!project.path().join(".quasar").exists());
    cook(&project);
    assert!(cook_with(&project, &dry).unwrap().is_current());
}

#[test]
fn folders_that_are_not_its_own_stay() {
    let project = project(&[("assets/a.txt", "one"), ("notes/mine.md", "mine")]);
    let refused = |output: &str| {
        let mut settings = CookSettings::new(project.path());
        settings.output = output.into();
        cooker()
            .cook(&settings, &CookOptions::default())
            .unwrap_err()
    };
    assert!(refused("notes").contains("didn't make"));
    assert!(refused("assets/out").contains("folder of the assets"));
    assert!(refused(".").contains("around it"));
    put(&project, "game.qbundle", "mine");
    assert!(refused("game.qbundle").contains("didn't make"));
    // A list that names files elsewhere isn't believed.
    put(
        &project,
        "notes/cooked.json",
        r#"{"version": 1, "target": "desktop", "lz4": true,
        "files": {"../assets/a.txt": {"bytes": 1, "sum": ""}}}"#,
    );
    let mut settings = CookSettings::new(project.path());
    settings.output = "notes".into();
    let _ = cooker().cook(&settings, &CookOptions::default());
    assert!(project.path().join("assets/a.txt").exists());
}

#[test]
fn a_bundle_has_the_same_files_as_the_folder() {
    let project = project(&[("assets/a.txt", "one"), ("assets/deep/raw.bin", "raw")]);
    cook(&project);
    let folder = all(&project.path().join("cooked"));
    put(&project, "cook.toml", "output = \"game.qbundle\"");
    cook(&project);
    let bundle = AssetFiles::open(project.path().join("game.qbundle")).unwrap();
    for (path, content) in &folder {
        assert_eq!(&bundle.read(path).unwrap(), content, "{path}");
    }
    assert!(cook(&project).is_current());
    let before = fs::read(project.path().join("game.qbundle")).unwrap();
    put(&project, "assets/a.txt", "changed");
    cook(&project);
    put(&project, "assets/a.txt", "one");
    cook(&project);
    assert!(before == fs::read(project.path().join("game.qbundle")).unwrap());
}
