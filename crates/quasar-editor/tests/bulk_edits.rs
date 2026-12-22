//! Edits of many nodes at once give what the same edits do one by one.
use quasar_editor::{ActionRequest, EditCommand, EditSession, Editor, OpenSchema};
use quasar_scene::{NoAssets, Node, Scene};

/// 40 groups of 10 nodes, each group's nodes below one another.
fn scene() -> Scene {
    let mut scene = Scene::new("bulk");
    for i in 0..400 {
        scene.nodes.push(Node {
            id: format!("n{i}"),
            parent: (i % 10 != 0).then(|| format!("n{}", i - 1)),
            ..Node::default()
        });
    }
    scene
}

fn session() -> EditSession {
    EditSession::new(scene(), OpenSchema, NoAssets).unwrap()
}

#[test]
fn removals_together_are_removals_one_by_one() {
    // Every third group from its middle, in no order.
    let doomed: Vec<EditCommand> = (0..40)
        .rev()
        .filter(|g| g % 3 == 0)
        .map(|g| EditCommand::RemoveNode {
            id: format!("n{}", g * 10 + 4),
        })
        .collect();
    let mut one_by_one = session();
    for c in &doomed {
        one_by_one.apply(c.clone()).unwrap();
    }
    let mut together = session();
    let batch = EditCommand::Batch { commands: doomed };
    together.apply(batch).unwrap();
    assert_eq!(together.scene(), one_by_one.scene());
    assert_eq!(together.scene().nodes.len(), 400 - 14 * 6);
    together.undo().unwrap();
    assert_eq!(together.scene(), &scene());
    for _ in 0..14 {
        one_by_one.undo().unwrap();
    }
    assert_eq!(one_by_one.scene(), &scene());
}

#[test]
fn a_batch_that_fails_changes_nothing() {
    let remove = |id: &str| EditCommand::RemoveNode { id: id.into() };
    let add = |id: &str| EditCommand::AddNode {
        id: id.into(),
        parent: None,
        name: String::new(),
    };
    let mut many: Vec<_> = (0..20).map(|i| add(&format!("new{i}"))).collect();
    // n5 is gone with n0.
    let gone = vec![add("x"), remove("n0"), remove("n5")];
    many.push(add("new3"));
    for commands in [gone, many] {
        let mut s = session();
        assert!(s.apply(EditCommand::Batch { commands }).is_err());
        assert_eq!(s.scene(), &scene());
    }
    // A name is free again after its node is removed in the same batch.
    let mut s = session();
    let mut commands: Vec<_> = (0..20).map(|i| add(&format!("new{i}"))).collect();
    commands.extend([remove("n0"), add("n0"), add("n5")]);
    s.apply(EditCommand::Batch { commands }).unwrap();
    assert_eq!(s.scene().nodes.len(), 412);
}

/// Copying, moving and undoing thousands of nodes takes a moment, not minutes.
#[test]
fn thousands_of_nodes_are_arranged_at_once() {
    let mut many = Scene::new("many");
    many.nodes.push(Node {
        id: "group".into(),
        ..Node::default()
    });
    for i in 1..=10_000 {
        many.nodes.push(Node {
            id: format!("box{i}"),
            ..Node::default()
        });
    }
    let start = many.clone();
    let boxes: Vec<String> = (1..=10_000).map(|i| format!("box{i}")).collect();
    let mut e = Editor::new(many, std::sync::Arc::new(OpenSchema), ".").unwrap();
    let mut act = |name: &str, args| e.perform(ActionRequest::new(name, args)).unwrap();
    let begun = std::time::Instant::now();
    let copies = act("node.duplicate", serde_json::json!({"ids": boxes}));
    assert_eq!(copies["ids"][1], "box10001");
    let args = serde_json::json!({"ids": boxes, "parent": "group"});
    act("node.reparent", args);
    act("undo", serde_json::json!({}));
    act("undo", serde_json::json!({}));
    assert!(begun.elapsed().as_secs() < 30, "{:?}", begun.elapsed());
    assert_eq!(e.scene(), &start);
}
