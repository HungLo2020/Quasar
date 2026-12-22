//! The game's content: its kinds of things, blocks and other tables.
//!
//! The files are what counts ([`quasar_systems::content`]); this lists what
//! they come to, with all packs on top of each other, and puts kinds into
//! the scene. When a file changes, the lists and the scene do too.
//!
//! Actions: `content.list {table?}`, `content.get {table, id}` and
//! `content.place {kind, at?, parent?, id?}` (undoable). The inspector has
//! a dropdown with all kinds for a `Kind`.
use super::GameApp;
use crate::plugin::{EditorPlugin, Panel, PanelItem};
use crate::schema::Schema;
use crate::{ActionInfo, ActionRequest, Editor, EditorAction, SharedSchema};
use quasar_components::AssetRoot;
use quasar_ecs::world::World;
use quasar_reflect::TypeRegistry;
use quasar_systems::content::{Content, ready, reload_if_changed};
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

/// The table whose records are entities.
const KINDS: &str = "kinds";
/// The component that names one.
const KIND: &str = "Kind";

/// The names of all kinds, for the inspector.
#[derive(Clone, Debug, Default)]
pub struct KindNames(Arc<RwLock<Vec<String>>>);

struct WithKinds {
    schema: SharedSchema,
    names: KindNames,
}

/// `schema`, with the kinds of the game as the choices for a `Kind`. The
/// names are to be an extension of the editor.
pub fn with_kinds(schema: SharedSchema) -> (SharedSchema, KindNames) {
    let names = KindNames::default();
    let all = names.clone();
    (Arc::new(WithKinds { schema, names }), all)
}

impl Schema for WithKinds {
    fn known(&self, component: &str) -> bool {
        self.schema.known(component)
    }
    fn check(&self, component: &str, value: &Value) -> Result<(), String> {
        self.schema.check(component, value)
    }
    fn components(&self) -> Vec<String> {
        self.schema.components()
    }
    fn default_value(&self, component: &str) -> Option<Value> {
        self.schema.default_value(component)
    }
    fn normalize(&self, component: &str, value: &Value) -> Option<Value> {
        self.schema.normalize(component, value)
    }
    fn field_order(&self, component: &str, value: &Value) -> Vec<String> {
        self.schema.field_order(component, value)
    }
    fn choices(&self, component: &str, value: &Value, path: &str) -> Vec<String> {
        if component != KIND || !path.is_empty() {
            return self.schema.choices(component, value, path);
        }
        let mut names = self.names.0.read().expect("only names").clone();
        // One that isn't there (yet) is shown as it is.
        if let Some(now) = value.as_str()
            && !names.is_empty()
            && !names.iter().any(|n| n == now)
        {
            names.insert(0, now.to_owned());
        }
        names
    }
}

/// The content as the game would load it. An extension of the [`Editor`].
struct Lists(Mutex<State>);

struct State {
    /// Only what [`Content`] needs.
    world: World,
    revision: u64,
}

impl Lists {
    fn new(editor: &Editor) -> Self {
        let mut world = World::new();
        if let Some(GameApp(make)) = editor.extension::<GameApp>() {
            let mut game = make();
            let game = game.world_mut();
            if let Some(content) = game.remove_resource::<Content>() {
                world.insert_resource(content);
                world.insert_resource(game.remove_resource::<TypeRegistry>().unwrap_or_default());
                world.insert_resource(AssetRoot(editor.assets_root().to_owned()));
            }
        }
        Self(Mutex::new(State { world, revision: 0 }))
    }
}

/// The lists as the files are now.
fn now(editor: &Editor) -> Option<MutexGuard<'_, State>> {
    let lists = editor.extension::<Lists>()?;
    let mut state = lists.0.lock().unwrap_or_else(|e| e.into_inner());
    let is_first = state.revision == 0;
    if is_first {
        ready(&mut state.world);
    }
    if is_first || reload_if_changed(&mut state.world) {
        state.revision += 1;
        let kinds = state.world.get_resource::<Content>();
        let kinds = kinds.map_or(Vec::new(), |c| c.ids(KINDS).to_vec());
        if let Some(names) = editor.extension::<KindNames>() {
            *names.0.write().expect("only names") = kinds;
        }
    }
    Some(state)
}

/// Another number whenever the content was loaded again.
pub fn revision(editor: &Editor) -> u64 {
    now(editor).map_or(0, |state| state.revision)
}

fn with<T>(editor: &Editor, look: impl FnOnce(&Content) -> Result<T, String>) -> Result<T, String> {
    let state = now(editor).ok_or("there is no game to ask for its content")?;
    let content = state.world.get_resource::<Content>();
    look(content.ok_or("this game has no ContentPlugin")?)
}

/// `file` as the code editor opens it.
fn in_project(editor: &Editor, file: &Path) -> Option<String> {
    let root = editor.project_root()?;
    let full = |p: &Path| p.canonicalize().ok();
    let file = full(file)?;
    let inside = file.strip_prefix(full(root)?).ok()?;
    Some(inside.to_string_lossy().replace('\\', "/"))
}

fn list(editor: &Editor, table: Option<&str>) -> Result<Value, String> {
    with(editor, |content| {
        if let Some(t) = table.filter(|t| content.ids(t).is_empty()) {
            let all: Vec<_> = content.tables().collect();
            return Err(format!(
                "there is no table '{t}'; there is {}",
                all.join(", ")
            ));
        }
        let mut tables = Map::new();
        for name in content.tables().filter(|n| table.is_none_or(|t| t == *n)) {
            let records = content.ids(name).iter().map(|id| {
                let files = content.files(name, id).iter();
                let files: Vec<_> = files.filter_map(|f| in_project(editor, f)).collect();
                json!({"id": id, "pack": content.origin(name, id), "files": files})
            });
            tables.insert(name.to_owned(), records.collect());
        }
        Ok(json!({"packs": content.packs(), "problem": content.problem(), "tables": tables}))
    })
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    let found = args.get(key).and_then(Value::as_str);
    found.ok_or_else(|| format!("'{key}' is required"))
}

fn place(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let kind = text(args, "kind")?;
    let record = with(editor, |content| {
        content.record(KINDS, kind).cloned().ok_or_else(|| {
            let all = content.ids(KINDS).join(", ");
            format!("there is no kind '{kind}'; there is {all}")
        })
    })?;
    let mut components = Map::new();
    components.insert(KIND.to_owned(), json!(kind));
    // The size stays what the kind says, but where it is does not.
    let own = &record["components"]["Transform"];
    if own.is_object() || args.get("at").is_some() {
        let at = match args.get("at") {
            Some(_) => super::vec3_arg(args, "at")?,
            None => editor.state().camera.target,
        };
        let mut transform = own.as_object().cloned().unwrap_or_default();
        transform.insert("translation".into(), json!(at));
        components.insert("Transform".into(), Value::Object(transform));
    }
    let string = |key: &str| args.get(key).and_then(Value::as_str).map(str::to_owned);
    let id = string("id").unwrap_or_else(|| editor.unused_id(kind, &[]));
    editor.act(EditorAction::NodeCreate {
        id: Some(id),
        parent: string("parent"),
        name: None,
        components,
    })
}

/// See the [module](self).
#[derive(Clone, Copy, Debug, Default)]
pub struct ContentPlugin;

impl EditorPlugin for ContentPlugin {
    fn name(&self) -> &str {
        "content"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        let lists = Lists::new(editor);
        editor.set_extension(lists);
        let string = || json!({"type": "string"});
        editor.register_action(
            ActionInfo::new(
                "content.list",
                "The game's content by table (kinds, blocks, ...): ids, packs and files.",
                json!({"type": "object", "properties": {"table": string()}, "additionalProperties": false}),
                false,
            ),
            |editor, args| list(editor, args.get("table").and_then(Value::as_str)),
        )?;
        editor.register_action(
            ActionInfo::new(
                "content.get",
                "One record of the game's content, with everything it takes from others and from packs.",
                json!({"type": "object", "properties": {"table": string(), "id": string()}, "required": ["table", "id"], "additionalProperties": false}),
                false,
            ),
            |editor, args| {
                let (table, id) = (text(args, "table")?, text(args, "id")?);
                with(editor, |content| {
                    let record = content.record(table, id).cloned();
                    record.ok_or_else(|| format!("there is no '{id}' in '{table}'"))
                })
            },
        )?;
        editor.register_action(
            ActionInfo::new(
                "content.place",
                "Adds a node of a kind to the scene, where the view looks unless `at` says where; undoable.",
                json!({"type": "object", "properties": {"kind": string(), "at": {"type": "array", "items": {"type": "number"}}, "parent": string(), "id": string()}, "required": ["kind"], "additionalProperties": false}),
                true,
            ),
            place,
        )?;
        editor.add_panel(Panel::new("Content", panel));
        Ok(())
    }
}

fn panel(editor: &Editor) -> Vec<PanelItem> {
    let lists = match list(editor, None) {
        Ok(lists) => lists,
        Err(e) => return vec![PanelItem::text(e)],
    };
    let mut items = Vec::new();
    if let Some(problem) = lists["problem"].as_str() {
        items.push(PanelItem::text(format!("Not loaded: {problem}")));
    }
    let tables = lists["tables"].as_object().into_iter().flatten();
    // What can be placed comes first.
    let mut tables: Vec<_> = tables.collect();
    tables.sort_by_key(|(name, _)| *name != KINDS);
    for (name, records) in tables {
        items.push(PanelItem::heading(name.as_str()));
        for record in records.as_array().into_iter().flatten() {
            let id = record["id"].as_str().unwrap_or_default();
            let pack = record["pack"].as_str().unwrap_or_default();
            let mut row = vec![PanelItem::text(format!("{id} ({pack})"))];
            if name == KINDS {
                let place = ActionRequest::new("content.place", json!({"kind": id}));
                row.push(PanelItem::button("Place", place));
            }
            let files = record["files"].as_array();
            if let Some(file) = files.and_then(|f| f.last()) {
                let open = ActionRequest::new("code.open", json!({"path": file}));
                row.push(PanelItem::button("Open file", open));
            }
            items.push(PanelItem::Row(row));
        }
    }
    items
}
