//! The game's content: its kinds of things, blocks and other tables.
//!
//! The files are what counts ([`quasar_systems::content`]); this lists what
//! they come to, with all packs on top of each other, changes their fields
//! and puts kinds into the scene. When a file changes, the lists and the
//! scene do too.
//!
//! Actions: `content.list {table?}`, `content.get {table, id}`,
//! `content.set {table, id, field, value}` and
//! `content.place {kind, at?, parent?, id?}` (the last two undoable). The
//! panel shows the record `{table, id}` of the tool settings `content`. The
//! inspector has a dropdown with all kinds for a `Kind`.
use super::GameApp;
use super::fields::tidy;
use crate::docs::{Document, DocumentKind};
use crate::plugin::{EditorPlugin, Panel, PanelItem};
use crate::schema::Schema;
use crate::{ActionInfo, ActionRequest, Editor, EditorAction, SharedSchema};
use quasar_components::AssetRoot;
use quasar_ecs::world::World;
use quasar_reflect::TypeRegistry;
use quasar_systems::content::{Content, ready, reload, reload_if_changed};
use quasar_ui::property::PropertyValue;
use record::{Place, spaced};
use serde_json::{Map, Value, json};
use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

mod record;

/// The kind of document a file with records is, once it is changed.
const FILE: &str = "content";
/// The tool settings with the record that the panel shows.
const SHOWN: &str = "content";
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
                world.insert_resource(AssetRoot(editor.assets().clone()));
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
        state.loaded(editor);
    }
    Some(state)
}

impl State {
    fn loaded(&mut self, editor: &Editor) {
        self.revision += 1;
        let kinds = self.world.get_resource::<Content>();
        let kinds = kinds.map_or(Vec::new(), |c| c.ids(KINDS).to_vec());
        if let Some(names) = editor.extension::<KindNames>() {
            *names.0.write().expect("only names") = kinds;
        }
    }

    fn problem(&self) -> Option<&str> {
        self.world.get_resource::<Content>()?.problem()
    }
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

/// A file with records while it is changed: its text, so that comments and
/// the way it is written stay.
struct ContentDoc(String);

impl Document for ContentDoc {
    /// `{"text": ...}`: all of the file.
    fn apply(&mut self, op: &Value) -> Result<Value, String> {
        let new = text(op, "text")?;
        if new == self.0 {
            return Ok(Value::Null);
        }
        let old = std::mem::replace(&mut self.0, new.to_owned());
        Ok(json!({ "text": old }))
    }

    fn save(&self) -> Result<Vec<u8>, String> {
        Ok(self.0.clone().into_bytes())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn at<'a>(record: &'a Value, field: &str) -> Option<&'a Value> {
    field
        .split('.')
        .try_fold(record, |value, name| value.get(name))
}

/// What someone typed for `field`. Where it holds something else than text,
/// in this record or in others, that is read as JSON.
fn read_value(content: &Content, table: &str, id: &str, field: &str, value: &Value) -> Value {
    let Some(typed) = value.as_str() else {
        return tidy(value);
    };
    let ids = content.ids(table).iter().map(String::as_str);
    let mut now = std::iter::once(id)
        .chain(ids)
        .filter_map(|id| at(content.record(table, id)?, field));
    match (now.next(), serde_json::from_str(typed)) {
        (Some(Value::String(_)), _) | (_, Err(_)) => value.clone(),
        (_, Ok(read)) => read,
    }
}

/// The file that has the last word on a record: where it is, and its name
/// among the assets.
fn file_of(editor: &Editor, table: &str, id: &str) -> Result<(PathBuf, String), String> {
    let file = with(editor, |content| {
        if content.record(table, id).is_none() {
            return Err(format!("there is no '{id}' in '{table}'"));
        }
        let file = content.files(table, id).last().cloned();
        file.ok_or_else(|| format!("'{id}' is in the program and not in a file"))
    })?;
    let path = match file.strip_prefix(editor.assets_root()) {
        Ok(path) => path.to_string_lossy().replace('\\', "/"),
        Err(_) => return Err(format!("{} is not in the asset folder", file.display())),
    };
    Ok((file, path))
}

fn set(editor: &mut Editor, args: &Value) -> Result<Value, String> {
    let (table, id) = (text(args, "table")?, text(args, "id")?);
    let field = text(args, "field")?;
    if field == "id" {
        return Err("others know it by its id; change that in the file".into());
    }
    let value = with(editor, |content| {
        let value = args.get("value").unwrap_or(&Value::Null);
        Ok(read_value(content, table, id, field, value))
    })?;
    let (file, path) = file_of(editor, table, id)?;
    editor.act(EditorAction::DocOpen {
        path: path.clone(),
        kind: Some(FILE.into()),
        activate: false,
    })?;
    let doc = editor.documents().get_as::<ContentDoc>(&path);
    let old = doc.ok_or("the file is open as something else")?.0.clone();
    let is_one = file.file_stem().is_some_and(|name| name == id)
        && (file.parent().and_then(Path::file_name)).is_some_and(|name| name == table);
    let place = Place {
        is_json: file.extension().is_some_and(|e| e == "json"),
        table: (!is_one).then_some(table),
        id,
    };
    let new = record::set(&old, place, field, &value).map_err(|e| format!("{path}: {e}"))?;
    let is_changed = editor.documents().is_dirty(&path);
    try_text(editor, &file, &new, is_changed.then_some(old))?;
    editor.edit_document(Some(&path), &json!({ "text": new }))
}

/// Loads the content with `text` for a file. If that brings a mistake into
/// it, all is as before, with `old` as the draft of the file.
fn try_text(editor: &Editor, file: &Path, text: &str, old: Option<String>) -> Result<(), String> {
    use quasar_assets::drafts;
    let mut state = now(editor).ok_or("there is no game to ask for its content")?;
    let was_right = state.problem().is_none();
    drafts::set(file, Some(text.as_bytes().to_vec()));
    let result = reload(&mut state.world);
    if let (true, Err(_)) = (was_right, &result) {
        drafts::set(file, old.map(String::into_bytes));
        let _ = reload(&mut state.world);
        return result;
    }
    state.loaded(editor);
    Ok(())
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
    let id = string("id").unwrap_or_else(|| editor.unused_id(kind));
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
        let load = |_: &Path, bytes: &[u8]| {
            let text = String::from_utf8(bytes.to_vec()).map_err(|e| e.to_string())?;
            Ok(Box::new(ContentDoc(text)) as Box<dyn Document>)
        };
        // Not by a suffix: a double click opens them as text.
        editor.register_document(DocumentKind::new(FILE, "", load).live())?;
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
                "content.set",
                "Changes a field of a record in the file that has the last word on it, and leaves the rest of that file as it is; undoable. Without a value the field is taken out. A value the game refuses changes nothing. `doc.save` writes the file.",
                json!({
                    "type": "object",
                    "properties": {
                        "table": string(),
                        "id": string(),
                        "field": {"type": "string", "description": "its name; one inside another with a dot: drops.meat"},
                        "value": {"title": "Value", "description": "text, or JSON for anything else: 5, true, [1, 2]"},
                    },
                    "required": ["table", "id", "field"],
                    "additionalProperties": false,
                }),
                false,
            ),
            set,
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

/// Shows a record in the panel, or all of them again.
fn show(table: Value, id: Value) -> ActionRequest {
    let shown = json!({"table": table, "id": id});
    ActionRequest::new("tool.set", json!({"tool": SHOWN, "settings": shown}))
}

fn panel(editor: &Editor) -> Vec<PanelItem> {
    let shown = editor.tool_settings(SHOWN);
    if let (Some(table), Some(id)) = (shown["table"].as_str(), shown["id"].as_str())
        && let Ok(items) = record_page(editor, table, id)
    {
        return items;
    }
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
            row.push(PanelItem::button("Edit", show(json!(name), json!(id))));
            row.extend(open_file(record));
            items.push(PanelItem::Row(row));
        }
    }
    items
}

/// A button for the file of a record in [`list`].
fn open_file(record: &Value) -> Option<PanelItem> {
    let file = record["files"].as_array()?.last()?;
    let open = ActionRequest::new("code.open", json!({ "path": file }));
    Some(PanelItem::button("Open file", open))
}

/// The fields of one record, to change them.
fn record_page(editor: &Editor, table: &str, id: &str) -> Result<Vec<PanelItem>, String> {
    let lists = list(editor, Some(table))?;
    let records = lists["tables"][table].as_array().into_iter().flatten();
    let listed = records.into_iter().find(|r| r["id"] == id);
    let listed = listed.ok_or_else(|| format!("there is no '{id}' in '{table}'"))?;
    let file = file_of(editor, table, id);
    let path = file.as_ref().map_or("", |(_, path)| path);
    let star = if editor.documents().is_dirty(path) {
        " *"
    } else {
        ""
    };
    let mut row = vec![PanelItem::button(
        "All content",
        show(Value::Null, Value::Null),
    )];
    if !star.is_empty() {
        let save = ActionRequest::new("doc.save", json!({ "path": path }));
        row.push(PanelItem::button("Save", save));
    }
    row.extend(open_file(listed));
    let mut items = vec![
        PanelItem::heading(format!("{id} ({table}){star}")),
        PanelItem::Row(row),
    ];
    if let Some(problem) = lists["problem"].as_str() {
        items.push(PanelItem::text(format!("Not loaded: {problem}")));
    }
    with(editor, |content| {
        let records = content.ids(table).iter();
        let records: Vec<&Value> = records.filter_map(|id| content.record(table, id)).collect();
        let record = content.record(table, id).unwrap_or(&Value::Null);
        let set = ActionRequest::new("content.set", json!({"table": table, "id": id}));
        if let Err(why) = &file {
            items.push(PanelItem::text(why.as_str()));
            return Ok(());
        }
        add_fields(&mut items, record, "", &records, &set);
        // What others have and this one doesn't.
        let names = records
            .iter()
            .filter_map(|r| r.as_object())
            .flat_map(Map::keys);
        let mut more: Vec<&str> = names.map(String::as_str).collect();
        more.sort_unstable();
        more.dedup();
        more.retain(|name| record.get(name).is_none());
        if !more.is_empty() {
            let more = more.join(", ");
            items.push(PanelItem::text(format!("Others here also have: {more}")));
        }
        items.push(PanelItem::ask("Add a field…", set));
        Ok(())
    })?;
    Ok(items)
}

/// Inputs for all that is in `value`, which is the field `of` of a record.
/// Tables inside it come last, each under its name.
fn add_fields(
    items: &mut Vec<PanelItem>,
    value: &Value,
    of: &str,
    records: &[&Value],
    set: &ActionRequest,
) {
    let fields = || value.as_object().into_iter().flatten();
    let path = |name: &str| match of {
        "" => name.to_owned(),
        of => format!("{of}.{name}"),
    };
    let inputs = fields().filter(|(name, v)| !v.is_object() && *name != "id");
    let inputs = inputs.map(|(name, value)| {
        let mut set = set.clone();
        set.args["field"] = json!(path(name));
        let value = property(name, value, &path(name), records);
        PanelItem::field(name, value, set, "value")
    });
    items.push(PanelItem::Grid {
        min_width: 290.0,
        items: inputs.collect(),
    });
    for (name, value) in fields().filter(|(_, v)| v.is_object()) {
        items.push(PanelItem::heading(path(name)));
        add_fields(items, value, &path(name), records, set);
    }
}

/// How a field is changed: `records` are those that may have it too.
fn property(name: &str, value: &Value, field: &str, records: &[&Value]) -> PropertyValue {
    match value {
        Value::Bool(on) => PropertyValue::Bool(*on),
        Value::Number(n) => {
            // Whole, if it is in all records.
            let is_whole = |r: &&Value| at(r, field).is_none_or(|v| !v.is_f64());
            let integer = !n.is_f64() && records.iter().all(is_whole);
            PropertyValue::Number {
                value: n.as_f64().unwrap_or_default(),
                speed: if integer { 0.2 } else { 0.05 },
                integer,
            }
        }
        Value::String(text) => {
            let is_file = Path::new(text).extension().is_some() && text.contains('/');
            match is_file && !text.contains(char::is_whitespace) {
                true => PropertyValue::Asset(text.clone()),
                false => PropertyValue::Text(text.clone()),
            }
        }
        Value::Array(all) if (2..=4).contains(&all.len()) && all.iter().all(Value::is_number) => {
            PropertyValue::Numbers {
                values: all.iter().filter_map(Value::as_f64).collect(),
                speed: 0.05,
                color: all.len() > 2 && name.ends_with("color"),
            }
        }
        value => PropertyValue::Text(spaced(value)),
    }
}
