//! A finished game runs from any folder: the program with its `scenes` and
//! `assets` beside it needs neither the project nor the working directory.
use std::path::Path;
use std::process::Command;

#[test]
fn a_moved_build_reads_the_files_beside_it() {
    let dist = tempfile::tempdir().unwrap();
    let program = Path::new(env!("CARGO_BIN_EXE_editor-hello"));
    let moved = dist.path().join(program.file_name().unwrap());
    std::fs::copy(program, &moved).unwrap();
    std::fs::create_dir_all(dist.path().join("scenes")).unwrap();
    std::fs::create_dir_all(dist.path().join("assets")).unwrap();
    // A scene only this copy has.
    std::fs::write(
        dist.path().join("scenes/main.scene.json"),
        r#"{"format": 1, "name": "shipped", "nodes": [
            {"id": "only_here", "components": {"Transform": {}}}
        ]}"#,
    )
    .unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let run = |args: &[&str]| {
        Command::new(&moved)
            .args(args)
            .current_dir(elsewhere.path())
            .output()
            .unwrap()
    };
    let out = run(&["--ticks", "2"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    assert!(text.contains("only_here"), "{text}");

    // A scene that isn't there is named, not a crash.
    let out = run(&["--ticks", "2", "--scene", "missing.scene.json"]);
    let text = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1));
    assert!(text.contains("missing.scene.json"), "{text}");
    assert!(!text.contains("panicked"), "{text}");
}
