//! Data packs on top of the content of a game.
use quasar_config::content::{ContentRecord, ContentRegistry, Validator};
use quasar_config::packs::{Pack, PackStack};
use serde::Deserialize;

#[derive(Debug, Deserialize, PartialEq)]
struct Item {
    id: String,
    value: u32,
    #[serde(default)]
    material: Option<String>,
}

impl ContentRecord for Item {
    fn id(&self) -> &str {
        &self.id
    }
    fn validate(&self, v: &mut Validator) {
        v.range("value", self.value, 1, 1000);
        v.optional_reference("material", "items", self.material.as_deref());
    }
}

fn base() -> Pack {
    Pack::new("base")
        .with_file(
            "data/items.toml",
            r#"
[[items]]
id = "stick"
value = 1
[[items]]
id = "plank"
value = 2
[[items]]
id = "sword"
value = 10
material = "plank"
"#,
        )
        .with_file("tags/items/wooden.toml", r#"values = ["stick", "plank"]"#)
        .with_file("tags/items/weapons.json", r#"{"values": ["sword"]}"#)
        .with_file(
            "tags/items/all.toml",
            r##"values = ["#wooden", "#weapons", "plank"]"##,
        )
}

fn registry() -> ContentRegistry {
    let mut r = ContentRegistry::new();
    r.register::<Item>("items");
    r
}

#[test]
fn packs_override_add_remove_and_tag() {
    let registry = registry();
    let mut stack = PackStack::new();
    stack.push(base()).push(
        Pack::new("better")
            .with_file(
                "data/items.json",
                r#"{"items": [{"id": "plank", "value": 5}, {"id": "gem", "value": 100}], "remove": ["stick"]}"#,
            )
            .with_file("tags/items/wooden.toml", "values = [\"plank\"]\nreplace = true")
            .with_file("tags/items/weapons.toml", r#"values = ["gem"]"#),
    );
    let load = stack.load(&registry).unwrap();
    let snap = registry.snapshot();
    let items = snap.table::<Item>("items").unwrap();
    assert_eq!(items.get("plank").unwrap().value, 5, "overridden in place");
    assert!(items.get("stick").is_none(), "removed");
    let ids = &load.ids["items"];
    assert_eq!(ids.ids(), ["plank", "sword", "gem"]);
    assert_eq!(ids.number("gem"), Some(2));
    assert_eq!(ids.id(0), Some("plank"));
    assert_eq!(load.tag("items", "wooden"), ["plank"]);
    assert_eq!(load.tag("items", "weapons"), ["sword", "gem"]);
    assert_eq!(load.tag("items", "all"), ["plank", "sword", "gem"]);
    assert_eq!(load.origin["items"]["plank"], "better");
    assert_eq!(load.origin["items"]["sword"], "base");
}

#[test]
fn base_numbers_stay_when_packs_only_add() {
    let registry = registry();
    let mut stack = PackStack::new();
    stack.push(base());
    let a = stack.load(&registry).unwrap();
    stack.push(
        Pack::new("extra").with_file("data/items.toml", "[[items]]\nid = \"rope\"\nvalue = 3\n"),
    );
    let b = stack.load(&registry).unwrap();
    for id in a.ids["items"].ids() {
        assert_eq!(a.ids["items"].number(id), b.ids["items"].number(id));
    }
    assert_eq!(b.ids["items"].number("rope"), Some(3));
    assert!(b.revision > a.revision);
}

#[test]
fn broken_packs_change_nothing() {
    let registry = registry();
    let mut stack = PackStack::new();
    stack.push(base());
    let good = stack.load(&registry).unwrap();
    // A bad value, a dangling reference, a cycle and a missing removal.
    for pack in [
        Pack::new("bad").with_file("data/items.toml", "[[items]]\nid = \"stick\"\nvalue = 0\n"),
        Pack::new("bad").with_file(
            "data/items.toml",
            "[[items]]\nid = \"axe\"\nvalue = 4\nmaterial = \"iron\"\n",
        ),
        Pack::new("bad")
            .with_file("tags/items/a.toml", "values = [\"#b\"]")
            .with_file("tags/items/b.toml", "values = [\"#a\"]"),
        Pack::new("bad").with_file("data/items.toml", "remove = [\"nothing\"]"),
        Pack::new("bad").with_file("readme.txt", "hi"),
        // Mistakes that would otherwise do nothing.
        Pack::new("bad").with_file("data/items.toml", "[items]\nid = \"axe\"\nvalue = 4\n"),
        Pack::new("bad").with_file("data/items.toml", "remove = \"stick\""),
        Pack::new("bad").with_file("data/items.toml", "remove = [1]"),
        Pack::new("bad").with_file("tags/items/a.toml", "values = \"stick\""),
        Pack::new("bad").with_file("tags/items/a.toml", "vaules = [\"stick\"]"),
        Pack::new("bad").with_file("tags/items/a.toml", "values = [1]"),
        Pack::new("bad").with_file("tags/items/a.toml", "replace = \"yes\""),
    ] {
        let mut s = stack.clone();
        s.push(pack);
        let err = s.load(&registry).unwrap_err();
        assert!(!err.0.is_empty());
        assert_eq!(registry.snapshot().revision(), good.revision, "{err}");
    }
}

#[test]
fn directory_packs_reload_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("my_pack");
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(root.join("pack.toml"), "name = \"My Pack\"\n").unwrap();
    std::fs::write(
        root.join("data/items.toml"),
        "[[items]]\nid = \"stick\"\nvalue = 7\n",
    )
    .unwrap();
    let registry = registry();
    let mut stack = PackStack::new();
    stack.push(base()).push(Pack::dir(&root));
    let load = stack.load(&registry).unwrap();
    assert_eq!(load.packs, ["base", "My Pack"]);
    let value = |r: &ContentRegistry| {
        r.snapshot()
            .table::<Item>("items")
            .unwrap()
            .get("stick")
            .unwrap()
            .value
    };
    assert_eq!(value(&registry), 7);
    std::fs::write(
        root.join("data/items.toml"),
        "[[items]]\nid = \"stick\"\nvalue = 9\n",
    )
    .unwrap();
    stack.load(&registry).unwrap();
    assert_eq!(value(&registry), 9, "reload re-reads the directory");
    // By the name that is shown, or that of the folder.
    assert!(!stack.clone().remove("Your Pack"));
    assert!(stack.clone().remove("my_pack"));
    assert!(stack.remove("My Pack"));
    stack.load(&registry).unwrap();
    assert_eq!(value(&registry), 1);
}

#[test]
fn a_folder_can_have_files_of_its_own() {
    let folder = tempfile::tempdir().unwrap();
    let write = |path: &str, text: &str| {
        let path = folder.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("pack.toml", "name = \"tools\"");
    write("data/items/axe.toml", "value = 4\n");
    std::fs::write(folder.path().join("axe.png"), [0xff, 0xfe]).unwrap();
    let pack = Pack::dir(folder.path()).with_place("packs/tools/");
    let before = pack.stamp();
    let mut stack = PackStack::new();
    stack.push(base()).push(pack.clone());
    let load = stack.load(&registry()).unwrap();
    assert_eq!(load.origin["items"]["axe"], "tools");
    assert_eq!(pack.stamp(), before);
    write(
        "data/items/pick.toml",
        "like = \"axe\"\nmaterial = \"./pick\"\n",
    );
    assert_ne!(pack.stamp(), before);
    let error = stack.load(&registry()).unwrap_err().to_string();
    // The place is in front of it.
    assert!(error.contains("packs/tools/pick"), "{error}");
}
