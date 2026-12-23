//! Unsaved work is never lost without a word: not to another program, an
//! agent, a crash, a missing file or the editor's own bookkeeping.
use quasar_editor::docs::DiskChange;
use quasar_editor::{
    ActionRequest, DataSchema, Document, DocumentKind, EditCommand, Editor, OpenSchema,
};
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;

/// A document that is one line of text; `{"set": "text"}` replaces it.
struct Note(String);

impl Document for Note {
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let text = op["set"].as_str().ok_or("no text")?.to_owned();
        Ok(json!({"set": std::mem::replace(&mut self.0, text)}))
    }
    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.clone().into_bytes())
    }
    fn summary(&self) -> Value {
        json!(self.0)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// An editor of the project in `root`, with nothing open.
fn editor(root: &Path) -> Editor {
    let mut e = Editor::new(
        Scene::new("untitled"),
        Arc::new(OpenSchema),
        root.join("assets"),
    )
    .unwrap();
    e.set_project_root(Some(root.to_path_buf()));
    e.register_document(DocumentKind::new("note", ".note", |_, bytes| {
        Ok(Box::new(Note(
            String::from_utf8(bytes.to_vec()).map_err(|e| e.to_string())?,
        )))
    }))
    .unwrap();
    quasar_editor::code::install(&mut e).unwrap();
    e
}

fn act(e: &mut Editor, action: &str, args: Value) -> Value {
    e.perform(ActionRequest::new(action, args.clone()))
        .unwrap_or_else(|err| panic!("{action} {args}: {err}"))
}

fn refused(e: &mut Editor, action: &str, args: Value) -> String {
    match e.perform(ActionRequest::new(action, args.clone())) {
        Ok(done) => panic!("{action} {args} gave {done}"),
        Err(e) => e,
    }
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

/// The text of a scene with these nodes.
fn scene(nodes: Value) -> String {
    let scene = json!({"format": 1, "name": "level", "nodes": nodes});
    Scene::from_text(&scene.to_string()).unwrap().to_text()
}

fn note(e: &Editor) -> &str {
    &e.documents().get_as::<Note>("a.note").unwrap().0
}

fn set(e: &mut Editor, text: &str) {
    let edit = json!({"path": "a.note", "op": {"set": text}});
    act(e, "doc.edit", edit);
}

/// A project with a scene and a note, both open.
fn project() -> (tempfile::TempDir, Editor) {
    let dir = tempfile::tempdir().unwrap();
    write(&dir.path().join("assets/a.note"), "one");
    write(
        &dir.path().join("main.scene.json"),
        &scene(json!([{"id": "a"}])),
    );
    let mut e = editor(dir.path());
    act(&mut e, "scene.open", json!({"path": "main.scene.json"}));
    act(&mut e, "doc.open", json!({"path": "a.note"}));
    (dir, e)
}

#[test]
fn a_new_edit_after_save_and_undo_is_unsaved() {
    let (dir, mut e) = project();
    let file = dir.path().join("assets/a.note");
    set(&mut e, "two");
    act(&mut e, "doc.save", json!({}));
    act(&mut e, "undo", json!({}));
    assert!(e.documents().is_dirty("a.note"));
    set(&mut e, "three");
    assert!(e.documents().is_dirty("a.note"));
    assert_eq!(act(&mut e, "doc.autosave", json!({})), json!(["a.note"]));
    assert_eq!(act(&mut e, "doc.save", json!({})), json!(["a.note"]));
    assert_eq!(read(&file), "three");
    // Back at what is in the file, nothing is.
    act(&mut e, "undo", json!({}));
    assert!(e.documents().is_dirty("a.note"));
    act(&mut e, "redo", json!({}));
    assert!(!e.documents().is_dirty("a.note"));
}

#[test]
fn a_scene_changed_by_another_program_is_not_overwritten() {
    let (dir, mut e) = project();
    let file = dir.path().join("main.scene.json");
    act(&mut e, "node.create", json!({"id": "mine"}));
    let theirs = scene(json!([{"id": "theirs"}]));
    write(&file, &theirs);
    let why = refused(&mut e, "scene.save", json!({}));
    assert!(
        why.contains("scene.save force=true") && why.contains("discard=true"),
        "{why}"
    );
    assert_eq!(read(&file), theirs);
    assert!(e.scene_conflict() && e.session().is_dirty());
    act(&mut e, "scene.save", json!({"force": true}));
    assert!(read(&file).contains("mine") && !e.scene_conflict());

    // With nothing unsaved the scene is read again, and keeps its place.
    act(&mut e, "select", json!({"ids": ["a"]}));
    write(&file, &scene(json!([{"id": "a"}, {"id": "theirs"}])));
    let reloaded = DiskChange::Reloaded("main.scene.json".into());
    assert_eq!(e.check_documents(), [reloaded]);
    assert!(e.scene().node("theirs").is_some() && !e.session().is_dirty());
    assert_eq!(e.state().primary(), Some("a"));
    assert!(!e.session().can_undo());
    assert_eq!(e.check_documents(), []);

    // A deleted one is written again only on request.
    std::fs::remove_file(&file).unwrap();
    assert_eq!(e.check_documents().len(), 1);
    let why = refused(&mut e, "scene.save", json!({}));
    assert!(why.contains("force=true writes it again"), "{why}");
    act(&mut e, "scene.save", json!({"force": true}));
    assert!(file.exists());
}

#[test]
fn a_document_changed_by_another_program_is_not_overwritten() {
    let (dir, mut e) = project();
    let file = dir.path().join("assets/a.note");
    write(&dir.path().join("assets/b.note"), "b");
    act(&mut e, "doc.open", json!({"path": "b.note"}));
    act(
        &mut e,
        "doc.edit",
        json!({"path": "b.note", "op": {"set": "bb"}}),
    );
    set(&mut e, "mine");
    write(&file, "their");
    // Nobody has asked `doc.check`; the other document is saved.
    let why = refused(&mut e, "doc.save", json!({}));
    assert!(
        why.contains("doc.reload") && why.contains("force=true"),
        "{why}"
    );
    assert_eq!(read(&file), "their");
    assert_eq!(read(&dir.path().join("assets/b.note")), "bb");
    assert!(e.documents().has_conflict("a.note"));
    act(&mut e, "doc.save", json!({"path": "a.note", "force": true}));
    assert_eq!(read(&file), "mine");
}

#[test]
fn another_scene_opens_over_unsaved_changes_only_on_request() {
    let (_dir, mut e) = project();
    act(&mut e, "node.create", json!({"id": "mine"}));
    let open = json!({"path": "main.scene.json"});
    for (action, args) in [("scene.open", open), ("scene.new", json!({"name": "x"}))] {
        let why = refused(&mut e, action, args);
        assert!(why.contains("discard=true"), "{why}");
    }
    assert!(e.scene().node("mine").is_some());
    let before = e.revision();
    act(
        &mut e,
        "scene.open",
        json!({"path": "main.scene.json", "discard": true}),
    );
    assert!(e.scene().node("mine").is_none());
    // Also after exactly one edit, whose count starts again.
    assert!(e.revision() > before);
}

#[test]
fn a_scene_takes_the_place_of_another_file_only_on_request() {
    let (dir, mut e) = project();
    let other = dir.path().join("other.scene.json");
    write(&other, "theirs");
    for (action, args) in [
        ("scene.save", json!({"path": "other.scene.json"})),
        (
            "scene.new",
            json!({"name": "x", "path": "other.scene.json"}),
        ),
    ] {
        let why = refused(&mut e, action, args);
        assert!(why.contains("replace=true"), "{why}");
    }
    assert_eq!(read(&other), "theirs");
    // Its own file isn't another one, however it is written.
    act(&mut e, "scene.save", json!({"path": "./main.scene.json"}));
    act(
        &mut e,
        "scene.save",
        json!({"path": "other.scene.json", "replace": true}),
    );
    assert!(read(&other).contains("\"a\""));
    // One that appears after the new scene was made is another's too.
    act(
        &mut e,
        "scene.new",
        json!({"name": "x", "path": "new.scene.json"}),
    );
    let new = dir.path().join("new.scene.json");
    write(&new, "theirs");
    refused(&mut e, "scene.save", json!({}));
    assert_eq!(read(&new), "theirs");
}

#[test]
fn a_copy_that_waits_survives_autosave_and_save() {
    let (dir, mut e) = project();
    set(&mut e, "an hour of work");
    act(&mut e, "node.create", json!({"id": "work"}));
    e.autosave().unwrap();
    // The editor stops; nobody looks at the copies in the next one.
    drop(e);
    let next = || {
        let mut e = editor(dir.path());
        act(&mut e, "scene.open", json!({"path": "main.scene.json"}));
        act(&mut e, "doc.open", json!({"path": "a.note"}));
        e
    };
    let mut e = next();
    set(&mut e, "a word");
    act(&mut e, "node.create", json!({"id": "other"}));
    assert_eq!(e.autosave().unwrap(), Vec::<String>::new());
    act(&mut e, "scene.save", json!({}));
    act(&mut e, "doc.save", json!({}));
    drop(e);

    let mut e = next();
    act(&mut e, "scene.recover", json!({}));
    act(&mut e, "doc.recover", json!({"path": "a.note"}));
    assert_eq!(note(&e), "an hour of work");
    assert!(e.scene().node("work").is_some());
    // The files were saved since: neither version goes without a word.
    assert!(e.scene_conflict() && e.documents().has_conflict("a.note"));
    refused(&mut e, "scene.save", json!({}));
    refused(&mut e, "doc.save", json!({}));
    act(&mut e, "doc.save", json!({"force": true}));
    act(&mut e, "scene.save", json!({"force": true}));
    let copies = dir.path().join(".quasar/recovery");
    assert_eq!(std::fs::read_dir(copies).unwrap().count(), 0);
}

#[test]
fn unsaved_code_comes_back_without_replacing_newer_code() {
    let (dir, mut e) = project();
    let file = dir.path().join("player.rs");
    write(&file, "fn a() {}\n");
    act(&mut e, "code.open", json!({"path": "player.rs"}));
    let edit = json!({"path": "player.rs", "text": "fn b() {}\n", "save": false});
    act(&mut e, "code.write", edit);
    let kept = e.keep_unsaved().unwrap();
    assert_eq!(kept, ["player.rs"]);
    drop(e);
    write(&file, "fn newer() {}\n");
    let mut e = editor(dir.path());
    let left = quasar_editor::session::unsaved_code(dir.path());
    quasar_editor::session::restore_file(&mut e, &left[0]).unwrap();
    let why = refused(&mut e, "code.save", json!({"path": "player.rs"}));
    assert!(why.contains("force=true"), "{why}");
    assert_eq!(read(&file), "fn newer() {}\n");
}

#[test]
fn a_new_code_file_does_not_replace_one_that_appeared() {
    let (dir, mut e) = project();
    let file = dir.path().join("new.rs");
    act(&mut e, "code.open", json!({"path": "new.rs"}));
    let edit = json!({"path": "new.rs", "text": "fn mine() {}\n", "save": false});
    act(&mut e, "code.write", edit);
    write(&file, "fn theirs() {}\n");
    refused(&mut e, "code.save", json!({"path": "new.rs"}));
    assert_eq!(read(&file), "fn theirs() {}\n");
    act(
        &mut e,
        "code.save",
        json!({"path": "new.rs", "force": true}),
    );
    assert_eq!(read(&file), "fn mine() {}\n");
}

#[test]
fn a_redo_that_needs_a_missing_file_can_be_done_later() {
    let (dir, mut e) = project();
    act(&mut e, "node.create", json!({"id": "child", "parent": "a"}));
    let made = act(
        &mut e,
        "prefab.save",
        json!({"id": "a", "path": "p.scene.json"}),
    );
    assert_eq!(made["path"], "p.scene.json");
    act(&mut e, "undo", json!({}));
    let file = dir.path().join("assets/p.scene.json");
    let text = read(&file);
    std::fs::remove_file(&file).unwrap();
    refused(&mut e, "redo", json!({}));
    assert!(e.scene().node("a").unwrap().instance.is_none());
    write(&file, &text);
    act(&mut e, "redo", json!({}));
    assert!(e.scene().node("a").unwrap().instance.is_some());
}

#[test]
fn what_is_open_moves_with_a_renamed_folder() {
    let (dir, mut e) = project();
    let assets = dir.path().join("assets");
    write(&assets.join("levels/one.scene.json"), &scene(json!([])));
    write(&assets.join("levels/a.note"), "one");
    act(
        &mut e,
        "scene.open",
        json!({"path": "assets/levels/one.scene.json"}),
    );
    act(&mut e, "doc.open", json!({"path": "levels/a.note"}));
    act(&mut e, "node.create", json!({"id": "mine"}));
    let edit = json!({"path": "levels/a.note", "op": {"set": "two"}});
    act(&mut e, "doc.edit", edit);
    act(
        &mut e,
        "asset.rename",
        json!({"from": "levels", "to": "maps"}),
    );
    assert_eq!(e.state().document.as_deref(), Some("maps/a.note"));
    act(&mut e, "scene.save", json!({}));
    act(&mut e, "doc.save", json!({}));
    assert!(read(&assets.join("maps/one.scene.json")).contains("mine"));
    assert_eq!(read(&assets.join("maps/a.note")), "two");
    assert!(!assets.join("levels").exists());
    act(&mut e, "undo", json!({}));
    let docs = e.documents();
    assert_eq!(docs.get_as::<Note>("maps/a.note").unwrap().0, "one");
}

#[test]
fn renaming_a_picture_reaches_the_files_that_name_it() {
    let (dir, mut e) = project();
    let assets = dir.path().join("assets");
    write(&assets.join("hero.png"), "png");
    let sheet = "{ \"image\": \"hero.png\",\n  \"frame\": [16, 16] }\n";
    write(&assets.join("hero.sprites.json"), sheet);
    write(
        &assets.join("wall.material.json"),
        r#"{"normal_map": "hero.png"}"#,
    );
    let hero = json!({"path": "hero.png"});
    let found = act(&mut e, "asset.references", hero.clone());
    assert_eq!(found["files"].as_array().unwrap().len(), 2, "{found}");
    let r = act(
        &mut e,
        "asset.rename",
        json!({"from": "hero.png", "to": "art/hero.png"}),
    );
    assert_eq!((&r["files"], &r["references"]), (&json!(2), &json!(2)));
    let now = read(&assets.join("hero.sprites.json"));
    assert_eq!(now, sheet.replace("hero.png", "art/hero.png"));
    let r = act(&mut e, "asset.delete", json!({"path": "art/hero.png"}));
    assert_eq!(r["uses"], 2);
}

#[test]
fn a_scene_with_a_missing_prefab_opens_and_can_be_edited() {
    let (dir, mut e) = project();
    let prefab = dir.path().join("assets/crate.scene.json");
    write(&prefab, &scene(json!([{"id": "box"}])));
    let crates = json!({"path": "crate.scene.json"});
    act(&mut e, "asset.instance", crates.clone());
    act(&mut e, "scene.save", json!({}));
    act(&mut e, "asset.delete", crates);

    // Edits of other nodes go on, in this editor and the next.
    act(&mut e, "node.create", json!({"id": "b"}));
    act(&mut e, "scene.save", json!({}));
    let mut e = editor(dir.path());
    let opened = act(&mut e, "scene.open", json!({"path": "main.scene.json"}));
    let problem = opened["problems"][0].as_str().unwrap();
    assert!(problem.contains("crate.scene.json"), "{problem}");
    assert_eq!(e.state_json()["problems"], opened["problems"]);
    act(&mut e, "node.create", json!({"id": "c"}));
    act(&mut e, "node.rename", json!({"id": "crate", "to": "chest"}));
    // What is wrong anew is refused as ever.
    let instance = json!({"path": "nowhere.scene.json"});
    refused(&mut e, "asset.instance", instance);
    act(&mut e, "node.delete", json!({"ids": ["chest"]}));
    act(&mut e, "scene.save", json!({}));
    act(&mut e, "scene.open", json!({"path": "main.scene.json"}));
    assert_eq!(e.session().problems().count(), 0);
}

#[test]
fn a_value_that_is_only_dragged_is_not_saved() {
    let schema = r#"{"components": {"Size": {"x": 1}}}"#;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("main.scene.json");
    let text = scene(json!([{"id": "a", "components": {"Size": {"x": 1}}}]));
    write(&file, &text);
    let schema = DataSchema::from_json(schema).unwrap();
    let open = Scene::from_text(&text).unwrap();
    let mut e = Editor::new(open, Arc::new(schema), dir.path()).unwrap();
    e.state_mut().scene_path = Some(file.clone());
    let drag = EditCommand::SetField {
        address: "a:Size.x".into(),
        value: json!(7),
    };
    e.session_mut().try_out(Some(&drag)).unwrap();
    assert!(!e.autosave_scene().unwrap());
    e.session_mut().try_out(Some(&drag)).unwrap();
    act(&mut e, "scene.save", json!({}));
    assert_eq!(read(&file), text);
}

#[test]
fn another_scene_forgets_where_a_prefab_was_opened_from() {
    let (dir, mut e) = project();
    write(
        &dir.path().join("assets/crate.scene.json"),
        &scene(json!([{"id": "box"}])),
    );
    act(&mut e, "prefab.open", json!({"path": "crate.scene.json"}));
    assert!(e.scene_before().is_some());
    act(&mut e, "scene.new", json!({"name": "other"}));
    assert!(e.scene_before().is_none());
}
