//! Against the real rust-analyzer. Needs `rustup component add
//! rust-analyzer`, so it runs only when asked for (`--ignored`).
use quasar_document::Document;
use quasar_lsp::{Answer, Client, ClientOptions, Event, LanguageTools};
use std::{path::Path, time::Duration};

#[test]
#[ignore = "needs rust-analyzer"]
fn completes_finds_and_renames_in_a_real_project() {
    const LONG: Duration = Duration::from_secs(120);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"trial\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    let text = "struct Wheel { radius: f32 }\nfn turn(w: &Wheel) -> f32 { w. }\nfn main() { turn(&Wheel { radius: 1.0 }); }\n";
    let path = root.join("src/main.rs");
    std::fs::write(&path, text).unwrap();
    let tools = LanguageTools::builtin();
    let rust = LanguageTools::find(&tools, &path, "Rust").unwrap();
    let command = rust.server().unwrap();
    let mut client = Client::start(&command, &root, ClientOptions::default()).unwrap();
    let mut d = Document::new(text);
    client.open(&path, &rust.id(), &d);
    client.wait_until_loaded(LONG).unwrap();

    let dot = text.find("w. ").unwrap() + 2;
    let id = client.complete(&path, &d, dot).unwrap();
    let Ok(Answer::Completions(list)) = client.wait(id, LONG) else {
        panic!()
    };
    let field = list.items.iter().find(|i| i.label == "radius").unwrap();
    let edit = quasar_document::Edit::insert(dot, field.plain_text());
    d.apply(&[edit], &[], quasar_document::EditKind::Other)
        .unwrap();

    let call = d.text().rfind("turn").unwrap();
    let id = client.hover(&path, &d, call).unwrap();
    let Ok(Answer::Hover(hover)) = client.wait(id, LONG) else {
        panic!()
    };
    assert!(hover.contains("fn turn(w: &Wheel) -> f32"), "{hover}");
    let id = client.rename(&path, &d, call, "spin").unwrap();
    let Ok(Answer::WorkspaceEdit(edit)) = client.wait(id, LONG) else {
        panic!()
    };
    assert_eq!(edit.edit_count(), 2);

    // A mistake is found as it is typed.
    let end = d.len();
    let edit = quasar_document::Edit::insert(end, "fn (");
    d.apply(&[edit], &[], quasar_document::EditKind::Other)
        .unwrap();
    client.sync(Path::new(&path), &d);
    let until = std::time::Instant::now() + LONG;
    while !client.poll().contains(&Event::Diagnostics(path.clone())) {
        assert!(std::time::Instant::now() < until);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!client.diagnostics(&path).is_empty());
}
