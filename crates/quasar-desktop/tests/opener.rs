//! What the system's opener is given, with a program of our own in its place.
#![cfg(all(unix, not(target_os = "macos")))]
use quasar_desktop::{OpenError, Opener};
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

/// Runs itself again with `PATH` set, which a test must not change in its own
/// process.
#[test]
fn the_systems_opener_gets_exactly_what_was_given() {
    const INSIDE: &str = "QUASAR_OPENER_TEST";
    if let Some(folder) = std::env::var_os(INSIDE) {
        let folder = std::path::PathBuf::from(folder);
        let opener = Opener::system();
        let link = "https://example.org/?a=$(touch%20x)&b='c';d";
        opener.open_link(link).unwrap();
        let file = folder.join("-ä b;$HOME");
        std::fs::write(&file, "").unwrap();
        opener.open_path(&file).unwrap();
        let said = std::fs::read_to_string(folder.join("said")).unwrap();
        assert_eq!(said, format!("1 {link}\n1 {}\n", file.display()));
        // Nobody can open it.
        std::fs::remove_file(folder.join("xdg-open")).unwrap();
        let none = opener.open_link("https://example.org");
        assert!(matches!(none, Err(OpenError::Failed(_))), "{none:?}");
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("xdg-open");
    let said = folder.path().join("said");
    let script = format!("#!/bin/sh\necho \"$# $1\" >> '{}'\n", said.display());
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
    let start = Instant::now();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_systems_opener_gets_exactly_what_was_given"])
        .env(INSIDE, folder.path())
        .env("PATH", folder.path())
        .status()
        .unwrap();
    assert!(status.success());
    assert!(start.elapsed() < Duration::from_secs(20));
}
