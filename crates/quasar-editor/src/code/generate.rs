//! Writing the game's code from the editor: new components and systems,
//! and fields added to a component (`code.component.new`,
//! `code.system.new`, `code.field.add`).
//!
//! A project made from the template keeps one component per file in
//! `game/src/components/` and one system per file in `game/src/systems/`.
//! Each file has a `register(app)` function, and each folder's `mod.rs`
//! lists the files and calls them. The editor rewrites `mod.rs` from the
//! folder's files whenever it adds one, so the list is never edited by hand;
//! every other line of a component or system file belongs to the person.
//!
//! The text goes through the code editor (opened, replaced, saved), so open
//! tabs, undo and rust-analyzer see every change.
use super::{CodeWorkspace, workspace};
use crate::{ActionInfo, Editor};
use quasar_document::Pos;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Schedules a new system can run in.
pub const SCHEDULES: [&str; 6] = [
    "FixedTick",
    "PreTick",
    "PostTick",
    "Startup",
    "Frame",
    "Shutdown",
];

/// The game crate's `src` folder, relative to the project root: `game/src`
/// in a template project, else `src`.
pub fn game_src(root: &Path) -> Result<String, String> {
    for dir in ["game/src", "src"] {
        if root.join(dir).join("lib.rs").is_file() {
            return Ok(dir.into());
        }
    }
    Err(format!(
        "{}: no game library (game/src/lib.rs or src/lib.rs)",
        root.display()
    ))
}

/// `move_player` for `MovePlayer`, `movePlayer` or `move player`.
pub fn snake(name: &str) -> String {
    let mut out = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            if prev_lower && !out.ends_with('_') {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            prev_lower = false;
        } else if c.is_ascii_alphanumeric() {
            out.push(c);
            prev_lower = true;
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
            prev_lower = false;
        }
    }
    out.trim_end_matches('_').to_string()
}

/// `MovePlayer` for `move_player` or `MovePlayer`.
pub fn pascal(name: &str) -> String {
    snake(name)
        .split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect()
}

const KEYWORDS: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
    "false", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut",
    "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true", "type", "unsafe",
    "use", "where", "while", "abstract", "become", "box", "do", "final", "macro", "override",
    "priv", "try", "typeof", "unsized", "virtual", "yield",
];

fn check_ident(name: &str, what: &str) -> Result<(), String> {
    let ok = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !ok || KEYWORDS.contains(&name) || name == "mod" || name == "register" {
        return Err(format!("{what} `{name}` is not a usable Rust name"));
    }
    Ok(())
}

/// Checks a field type: Rust type syntax only (paths, generics, arrays,
/// tuples), so nothing else can be slipped into the file.
fn check_type(ty: &str) -> Result<(), String> {
    let ok = !ty.trim().is_empty()
        && ty
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_:<>[]();, ".contains(c))
        && ty.matches('<').count() == ty.matches('>').count()
        && ty.matches('[').count() == ty.matches(']').count()
        && ty.matches('(').count() == ty.matches(')').count();
    if !ok {
        return Err(format!("`{ty}` is not a field type"));
    }
    Ok(())
}

/// A component field: its name, Rust type, default and doc comment.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub ty: String,
    /// The default as a Rust expression.
    pub default: String,
    pub doc: String,
}

impl Field {
    /// A field from action arguments: `{name, type, default?, doc?}`.
    /// `default` is a JSON value matched to the type (`1.5`, `[1, 0, 0]`,
    /// `"text"`, `true`), or `default_rust` a Rust expression.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let name = v["name"].as_str().ok_or("a field needs a name")?.trim();
        let name = snake(name);
        check_ident(&name, "field name")?;
        let ty = v["type"].as_str().ok_or("a field needs a type")?.trim();
        check_type(ty)?;
        let default = match (v.get("default_rust"), v.get("default")) {
            (Some(Value::String(e)), _) => {
                if e.contains(['{', '}', '\n']) {
                    return Err("default_rust must be one expression".into());
                }
                e.clone()
            }
            (_, Some(d)) if !d.is_null() => rust_value(ty, d)?,
            _ => "Default::default()".into(),
        };
        let doc = v["doc"]
            .as_str()
            .map(|d| d.replace('\n', " "))
            .unwrap_or_default();
        Ok(Self {
            name,
            ty: ty.into(),
            default,
            doc,
        })
    }
}

/// `value` as a Rust expression of type `ty`.
pub fn rust_value(ty: &str, value: &Value) -> Result<String, String> {
    let ty = ty.replace(' ', "");
    let bad = || format!("{value} is not a {ty}");
    let float = |v: &Value| -> Result<String, String> {
        let f = v.as_f64().ok_or_else(bad)?;
        Ok(if f.fract() == 0.0 && f.abs() < 1e15 {
            format!("{f:.1}")
        } else {
            format!("{f}")
        })
    };
    Ok(match ty.as_str() {
        "f32" | "f64" => float(value)?,
        "u8" | "u16" | "u32" | "u64" | "usize" => value.as_u64().ok_or_else(bad)?.to_string(),
        "i8" | "i16" | "i32" | "i64" | "isize" => value.as_i64().ok_or_else(bad)?.to_string(),
        "bool" => value.as_bool().ok_or_else(bad)?.to_string(),
        "String" => format!("{:?}.into()", value.as_str().ok_or_else(bad)?),
        t if t.starts_with('[') && t.ends_with(']') => {
            let (elem, len) = t[1..t.len() - 1].rsplit_once(';').ok_or_else(bad)?;
            let items = value.as_array().ok_or_else(bad)?;
            if len.parse::<usize>().ok() != Some(items.len()) {
                return Err(bad());
            }
            let items: Result<Vec<_>, _> = items.iter().map(|v| rust_value(elem, v)).collect();
            format!("[{}]", items?.join(", "))
        }
        _ => return Err(format!("give default_rust for a field of type {ty}")),
    })
}

/// The text of a new component file.
pub fn component_file(name: &str, doc: &str, fields: &[Field]) -> String {
    let doc = if doc.is_empty() {
        format!("The `{name}` component.")
    } else {
        doc.to_string()
    };
    let mut s = format!(
        "//! The `{name}` component.\nuse quasar::prelude::*;\nuse serde::{{Deserialize, Serialize}};\n\n/// {doc}\n#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]\n#[serde(default)]\npub struct {name} {{\n"
    );
    for f in fields {
        s += &field_decl(f);
    }
    s += &format!(
        "}}\n\nimpl Default for {name} {{\n    fn default() -> Self {{\n        Self {{\n"
    );
    for f in fields {
        s += &format!("            {}: {},\n", f.name, f.default);
    }
    s += &format!(
        "        }}\n    }}\n}}\n\n/// Registers [`{name}`] so scenes and the editor know it.\npub fn register(app: &mut App) {{\n    app.register_component::<{name}>();\n    app.world_mut()\n        .resource_mut::<TypeRegistry>()\n        .with_default::<{name}>();\n}}\n"
    );
    s
}

fn field_decl(f: &Field) -> String {
    let doc = if f.doc.is_empty() {
        String::new()
    } else {
        format!("    /// {}\n", f.doc)
    };
    format!("{doc}    pub {}: {},\n", f.name, f.ty)
}

/// One query term of a new system: a component, read or written.
#[derive(Clone, Debug, PartialEq)]
pub struct QueryTerm {
    pub component: String,
    pub write: bool,
}

/// The text of a new system file.
pub fn system_file(
    name: &str,
    doc: &str,
    schedule: &str,
    query: &[QueryTerm],
    uses_components: bool,
) -> String {
    let doc = if doc.is_empty() {
        format!("The `{name}` system.")
    } else {
        doc.to_string()
    };
    let mut s = format!("//! The `{name}` system.\n");
    if uses_components {
        s += "#[allow(unused_imports)]\nuse crate::components::*;\n";
    }
    s += "use quasar::prelude::*;\n\n";
    s += &format!("/// {doc}\n");
    let ticked = schedule == "FixedTick";
    let mut params = Vec::new();
    if ticked {
        params.push("clock: Res<Clock>".to_string());
    }
    let bindings: Vec<String> = query
        .iter()
        .map(|t| {
            let b = snake(&t.component);
            if t.write { format!("mut {b}") } else { b }
        })
        .collect();
    let types: Vec<String> = query
        .iter()
        .map(|t| format!("&{}{}", if t.write { "mut " } else { "" }, t.component))
        .collect();
    let (bind, ty) = match query.len() {
        0 => (String::new(), String::new()),
        1 => (bindings[0].clone(), types[0].clone()),
        _ => (
            format!("({})", bindings.join(", ")),
            format!("({})", types.join(", ")),
        ),
    };
    if !query.is_empty() {
        let m = if query.iter().any(|t| t.write) {
            "mut "
        } else {
            ""
        };
        params.push(format!("{m}query: Query<{ty}>"));
    }
    s += &format!("pub fn {name}({}) {{\n", params.join(", "));
    if ticked {
        s += "    let dt = clock.step_duration().as_secs_f32();\n";
    }
    let used: Vec<String> = ticked
        .then(|| "dt".to_string())
        .into_iter()
        .chain(query.iter().map(|t| {
            let b = snake(&t.component);
            if t.write { format!("&mut {b}") } else { b }
        }))
        .collect();
    let touch = match used.len() {
        0 => String::new(),
        1 => format!("let _ = {};", used[0]),
        _ => format!("let _ = ({});", used.join(", ")),
    };
    if query.is_empty() {
        s += "    // Write the system here.\n";
        if !touch.is_empty() {
            s += &format!("    {touch}\n");
        }
    } else {
        let iter = if query.iter().any(|t| t.write) {
            "&mut query"
        } else {
            "&query"
        };
        s += &format!(
            "    for {bind} in {iter} {{\n        // Write the system here.\n        {touch}\n    }}\n"
        );
    }
    s += &format!(
        "}}\n\n/// Adds [`{name}()`] to the app.\npub fn register(app: &mut App) {{\n    app.add_systems({schedule}, {name});\n}}\n"
    );
    s
}

/// Rewrites a folder's `mod.rs` from its files. `kind` is "components" or
/// "systems". What the files make public is re-exported, whatever it is
/// called, so that changing a file never breaks this one.
pub fn mod_file(kind: &str, dir: &Path) -> String {
    // Each with whether it has a `register` to call.
    let mut names: Vec<(String, bool)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_string();
            (p.extension()? == "rs" && stem != "mod" && check_ident(&stem, "").is_ok()).then(|| {
                let text = std::fs::read_to_string(&p).unwrap_or_default();
                (stem, text.contains("pub fn register("))
            })
        })
        .collect();
    names.sort();
    let what = if kind == "components" {
        "The game's components, one per file"
    } else {
        "The game's systems, one per file"
    };
    let mut s = format!(
        "//! {what}.\n//!\n{LIST} when it adds one\n//! (Code > New {}), so leave it to the editor: a file here with a\n//! `register(app)` function is listed next time. The other files are yours.\n",
        if kind == "components" {
            "component"
        } else {
            "system"
        }
    );
    s += "use quasar::prelude::*;\n\n";
    for (stem, _) in &names {
        s += &format!("pub mod {stem};\n");
    }
    if !names.is_empty() {
        s += "\n";
        for (stem, _) in &names {
            s += &format!("pub use {stem}::*;\n");
        }
        s += "\n";
    }
    names.retain(|(_, registers)| *registers);
    s += &format!(
        "/// Registers every {} in this folder.\n",
        if kind == "components" {
            "component"
        } else {
            "system"
        },
    );
    if names.is_empty() {
        s += "pub fn register(_app: &mut App) {}\n";
        return s;
    }
    s += "pub fn register(app: &mut App) {\n";
    for (stem, _) in &names {
        s += &format!("    {stem}::register(app);\n");
    }
    s += "}\n";
    s
}

/// Struct names deriving `Component` in `text`, in order.
pub fn component_names(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut derive_component = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("#[derive(") && t.contains("Component") {
            derive_component = true;
        } else if let Some(rest) = t
            .strip_prefix("pub struct ")
            .or_else(|| t.strip_prefix("struct "))
        {
            if derive_component {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                out.push(name);
            }
            derive_component = false;
        } else if !t.starts_with("#[") && !t.starts_with("///") && !t.is_empty() {
            derive_component = false;
        }
    }
    out
}

/// Edits the game's `lib.rs` so it uses `mod_name` (`pub mod components;`)
/// and calls `mod_name::register(app)` in its plugin's `build`. Returns the
/// new text, or None when it already does. Errors when no plugin `build`
/// is found, with what to add by hand.
pub fn wire_lib(lib: &str, mod_name: &str) -> Result<Option<String>, String> {
    let decl = format!("pub mod {mod_name};");
    let call = format!("{mod_name}::register(app);");
    let has_decl = lib
        .lines()
        .any(|l| l.trim() == decl || l.trim() == format!("mod {mod_name};"));
    let has_call = lib.contains(&call);
    if has_decl && has_call {
        return Ok(None);
    }
    let mut lines: Vec<String> = lib.lines().map(String::from).collect();
    if !has_call {
        let at = lines
            .iter()
            .position(|l| l.contains("fn build(&self, app: &mut App)") && l.trim_end().ends_with('{'))
            .ok_or_else(|| {
                format!("add `{call}` to your game plugin's build function (no `fn build(&self, app: &mut App) {{` found in lib.rs)")
            })?;
        // At the end of `build`, after the plugins it adds.
        let indent: String = lines[at]
            .chars()
            .take_while(|c| c.is_whitespace())
            .collect();
        let close = format!("{indent}}}");
        let end = at
            + lines[at..]
                .iter()
                .position(|l| l.trim_end() == close)
                .ok_or("the plugin's build function is not closed")?;
        lines.insert(end, format!("{indent}    {call}"));
    }
    if !has_decl {
        // After the last top-level `mod`/`pub mod`, else after the last
        // top-level `use`, else after the crate docs.
        let last = |p: &dyn Fn(&str) -> bool| lines.iter().rposition(|l| p(l));
        let at = last(&|l: &str| l.starts_with("pub mod ") || l.starts_with("mod "))
            .or_else(|| last(&|l: &str| l.starts_with("use ")))
            .map(|i| i + 1)
            .or_else(|| lines.iter().position(|l| !l.starts_with("//!")))
            .unwrap_or(0);
        lines.insert(at, decl);
    }
    let mut text = lines.join("\n");
    text.push('\n');
    Ok(Some(text))
}

/// Finds the file defining component `name` under `src`.
fn find_component(root: &Path, src: &str, name: &str) -> Option<PathBuf> {
    let direct = root
        .join(src)
        .join("components")
        .join(format!("{}.rs", snake(name)));
    let mut files = vec![direct];
    let mut stack = vec![root.join(src)];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "rs") {
                files.push(p);
            }
        }
    }
    files.into_iter().find(|p| {
        std::fs::read_to_string(p).is_ok_and(|t| component_names(&t).iter().any(|n| n == name))
    })
}

/// Inserts `field` into struct `name` in `text` (and into its
/// `impl Default`, when it has one written out).
pub fn add_field(text: &str, name: &str, field: &Field) -> Result<String, String> {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines
        .iter()
        .position(|l| {
            let t = l.trim();
            t == format!("pub struct {name} {{") || t == format!("struct {name} {{")
        })
        .ok_or_else(|| format!("no `struct {name} {{` with named fields"))?;
    let end = start
        + lines[start..]
            .iter()
            .position(|l| l.trim_end() == "}")
            .ok_or_else(|| format!("struct {name} is not closed"))?;
    let exists = lines[start..end].iter().any(|l| {
        let t = l.trim().trim_start_matches("pub ");
        t.starts_with(&format!("{}:", field.name))
    });
    if exists {
        return Err(format!("{name} already has a field `{}`", field.name));
    }
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    let decl = field_decl(field);
    // Lines to put before the one at an index, and lines in place of one.
    let mut insert = vec![(end, decl.trim_end_matches('\n').to_string())];
    // The default impl's `Self {` block, when the default is written out.
    let header = format!("impl Default for {name} {{");
    let derives_default = lines[..start]
        .iter()
        .rev()
        .take_while(|l| l.trim().starts_with("#[") || l.trim().starts_with("///"))
        .any(|l| l.contains("derive(") && l.contains("Default"));
    if let Some(h) = lines.iter().position(|l| l.trim() == header) {
        let s = h + lines[h..]
            .iter()
            .position(|l| l.trim().starts_with("Self {"))
            .ok_or_else(|| format!("impl Default for {name} has no `Self {{` block"))?;
        let value = format!("{}: {}", field.name, field.default);
        let t = lines[s].trim_end();
        if t.trim() == "Self {" {
            let e = s + lines[s..]
                .iter()
                .position(|l| l.trim() == "}")
                .ok_or("impl Default is not closed")?;
            let indent: String = lines[s].chars().take_while(|c| c.is_whitespace()).collect();
            insert.push((e, format!("{indent}    {value},")));
        } else if let Some(body) = t.strip_suffix('}') {
            // `Self { a: 1 }` on one line.
            let body = body.trim_end().trim_end_matches(',');
            let sep = if body.trim_end().ends_with('{') {
                " "
            } else {
                ", "
            };
            out[s] = format!("{body}{sep}{value} }}");
        } else {
            return Err(format!(
                "impl Default for {name}: can't place the new field"
            ));
        }
    } else if !derives_default {
        return Err(format!(
            "{name} has no Default (derive it or write impl Default)"
        ));
    } else if field.default != "Default::default()" {
        return Err(format!(
            "{name} derives Default, so a field can't have its own default; write impl Default for {name} first"
        ));
    }
    // Insert from the bottom up so indices stay valid.
    insert.sort();
    for (at, line) in insert.into_iter().rev() {
        out.insert(at, line);
    }
    let mut text = out.join("\n");
    text.push('\n');
    Ok(text)
}

/// Replaces `rel`'s text through the code editor and saves it.
fn write(ws: &mut CodeWorkspace, rel: &str, text: &str) -> Result<(), String> {
    let full = ws.resolve(rel)?;
    if let Some(dir) = full.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let i = ws.open(rel)?;
    if ws.files[i].text() == text {
        return Ok(());
    }
    let new = ws.files[i].text().is_empty();
    ws.files[i].set_text(text);
    if new {
        // Read from the top, not from the end of what was written.
        ws.files[i].go_to(Pos::new(0, 0));
    }
    ws.text_changed(i);
    ws.save(i)?;
    Ok(())
}

/// Reads `rel` as edited (an open buffer) or from disk.
fn read(ws: &CodeWorkspace, rel: &str) -> Result<String, String> {
    let full = ws.resolve(rel)?;
    match ws.index_of(&full) {
        Some(i) => Ok(ws.files[i].text()),
        None => std::fs::read_to_string(&full).map_err(|e| format!("{rel}: {e}")),
    }
}

/// What tells a `mod.rs` that the editor wrote from one that a person did.
const LIST: &str = "//! The editor writes this list from the folder's files";

/// Fails when [`refresh_module`] can't list a new file `module` without
/// losing or missing something. Asked before anything is written.
fn check_module(ws: &CodeWorkspace, src: &str, kind: &str, module: &str) -> Result<(), String> {
    let rel = format!("{src}/{kind}/{module}.rs");
    let full = ws.resolve(&rel)?;
    if full.exists() || ws.index_of(&full).is_some() {
        return Err(format!("{rel} already exists"));
    }
    let list = format!("{src}/{kind}/mod.rs");
    let full = ws.resolve(&list)?;
    if full.exists() || ws.index_of(&full).is_some() {
        let text = read(ws, &list)?;
        if !text.trim().is_empty() && !text.contains(LIST) {
            return Err(format!(
                "{list} is not the editor's own list, so it stays as it is: write {rel} yourself, and add `pub mod {module};` and `{module}::register(app);` there"
            ));
        }
    }
    wire_lib(&read(ws, &format!("{src}/lib.rs"))?, kind).map(|_| ())
}

/// Writes a folder's `mod.rs` and wires it into `lib.rs`. Returns the
/// files changed.
fn refresh_module(ws: &mut CodeWorkspace, src: &str, kind: &str) -> Result<Vec<String>, String> {
    let dir = ws.root.join(src).join(kind);
    let mod_rel = format!("{src}/{kind}/mod.rs");
    write(ws, &mod_rel, &mod_file(kind, &dir))?;
    let mut changed = vec![mod_rel];
    let lib_rel = format!("{src}/lib.rs");
    if let Some(text) = wire_lib(&read(ws, &lib_rel)?, kind)? {
        write(ws, &lib_rel, &text)?;
        changed.push(lib_rel);
    }
    Ok(changed)
}

fn field_schema() -> Value {
    json!({"type": "object", "properties": {
        "name": {"type": "string"},
        "type": {"type": "string", "description": "Rust type, e.g. f32, u32, bool, String, [f32; 3]"},
        "default": {"description": "JSON value matching the type"},
        "default_rust": {"type": "string", "description": "The default as a Rust expression"},
        "doc": {"type": "string"}
    }, "required": ["name", "type"]})
}

/// Asks the window to rebuild and reopen the editor once the new code is
/// saved, so the inspector knows new components (`reload: false` skips it).
fn request_reload(editor: &mut Editor, args: &Value) -> bool {
    let wanted = args["reload"].as_bool().unwrap_or(true);
    if wanted {
        crate::reload::request(editor);
    }
    wanted
}

/// Registers `code.component.new`, `code.system.new` and `code.field.add`.
pub(super) fn install(editor: &mut Editor) -> Result<(), String> {
    editor.register_action(
        ActionInfo::new(
            "code.component.new",
            "Writes a new component in game/src/components/<name>.rs, registers it, and (in the window) rebuilds and reopens the editor so the inspector knows it",
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "Type name, e.g. Health"},
                "doc": {"type": "string"},
                "fields": {"type": "array", "items": field_schema()},
                "open": {"type": "boolean", "description": "Open the file in the code editor (default true)"},
                "reload": {"type": "boolean", "description": "Rebuild and reopen the editor window (default true)"}
            }, "required": ["name"]}), false),
        |editor, args| {
            let name = pascal(args["name"].as_str().unwrap_or_default());
            check_ident(&name, "component name")?;
            let fields: Vec<Field> = args["fields"]
                .as_array()
                .map(|a| a.iter().map(Field::from_json).collect::<Result<_, _>>())
                .transpose()?
                .unwrap_or_default();
            let ws = workspace(editor);
            let src = game_src(&ws.root)?;
            if let Some(p) = find_component(&ws.root, &src, &name) {
                return Err(format!("{name} already exists in {}", ws.relative(&p)));
            }
            check_module(ws, &src, "components", &snake(&name))?;
            let rel = format!("{src}/components/{}.rs", snake(&name));
            let text = component_file(&name, args["doc"].as_str().unwrap_or_default(), &fields);
            write(ws, &rel, &text)?;
            let mut changed = vec![rel.clone()];
            changed.extend(refresh_module(ws, &src, "components")?);
            if args["open"].as_bool().unwrap_or(true) {
                let i = ws.open(&rel)?;
                ws.active = Some(i);
            }
            let reload = request_reload(editor, args);
            Ok(json!({"component": name, "path": rel, "changed": changed, "reload": reload}))
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "code.system.new",
            "Writes a new system in game/src/systems/<name>.rs over a query of components, and adds it to a schedule",
            json!({"type": "object", "properties": {
                "name": {"type": "string", "description": "Function name, e.g. move_player"},
                "doc": {"type": "string"},
                "schedule": {"type": "string", "enum": SCHEDULES, "description": "Default FixedTick"},
                "query": {"type": "array", "items": {"type": "object", "properties": {
                    "component": {"type": "string"},
                    "write": {"type": "boolean"}
                }, "required": ["component"]}},
                "open": {"type": "boolean"},
                "reload": {"type": "boolean"}
            }, "required": ["name"]}), false),
        |editor, args| {
            let name = snake(args["name"].as_str().unwrap_or_default());
            check_ident(&name, "system name")?;
            let schedule = args["schedule"].as_str().unwrap_or("FixedTick");
            if !SCHEDULES.contains(&schedule) {
                return Err(format!("schedule must be one of {}", SCHEDULES.join(", ")));
            }
            let query: Vec<QueryTerm> = args["query"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|t| {
                    let c = t["component"].as_str().unwrap_or_default().trim();
                    check_type(c)?;
                    Ok(QueryTerm {
                        component: c.into(),
                        write: t["write"].as_bool().unwrap_or(false),
                    })
                })
                .collect::<Result<_, String>>()?;
            let ws = workspace(editor);
            let src = game_src(&ws.root)?;
            let rel = format!("{src}/systems/{name}.rs");
            check_module(ws, &src, "systems", &name)?;
            let uses = ws.root.join(&src).join("components/mod.rs").is_file();
            let text = system_file(
                &name,
                args["doc"].as_str().unwrap_or_default(),
                schedule,
                &query,
                uses,
            );
            write(ws, &rel, &text)?;
            let mut changed = vec![rel.clone()];
            changed.extend(refresh_module(ws, &src, "systems")?);
            if args["open"].as_bool().unwrap_or(true) {
                let i = ws.open(&rel)?;
                ws.active = Some(i);
            }
            let reload = request_reload(editor, args);
            Ok(json!({"system": name, "path": rel, "changed": changed, "reload": reload}))
        },
    )?;
    let mut schema = field_schema();
    schema["properties"]["component"] = json!({"type": "string"});
    schema["properties"]["reload"] = json!({"type": "boolean"});
    schema["required"] = json!(["component", "name", "type"]);
    editor.register_action(
        ActionInfo::new(
            "code.field.add",
            "Adds a field (with its default) to a component's struct in the game's code",
            schema,
            false,
        ),
        |editor, args| {
            let name = args["component"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .to_string();
            check_ident(&name, "component name")?;
            let field = Field::from_json(args)?;
            let ws = workspace(editor);
            let src = game_src(&ws.root)?;
            let path = find_component(&ws.root, &src, &name)
                .ok_or_else(|| format!("no component {name} in {src}"))?;
            let rel = ws.relative(&path);
            let text = add_field(&read(ws, &rel)?, &name, &field)?;
            write(ws, &rel, &text)?;
            let reload = request_reload(editor, args);
            Ok(json!({"path": rel, "field": field.name, "reload": reload}))
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(snake("MovePlayer"), "move_player");
        assert_eq!(snake("move player"), "move_player");
        assert_eq!(snake("HP"), "hp");
        assert_eq!(pascal("move_player"), "MovePlayer");
        assert_eq!(pascal("Health"), "Health");
        assert!(check_ident("fn", "x").is_err());
        assert!(check_type("Vec<u32>").is_ok());
        assert!(check_type("u32 } fn evil() {").is_err());
    }

    #[test]
    fn values() {
        assert_eq!(rust_value("f32", &json!(1)).unwrap(), "1.0");
        assert_eq!(rust_value("f32", &json!(0.25)).unwrap(), "0.25");
        assert_eq!(
            rust_value("[f32; 3]", &json!([1, 0.5, 0])).unwrap(),
            "[1.0, 0.5, 0.0]"
        );
        assert_eq!(
            rust_value("String", &json!("a\"b")).unwrap(),
            "\"a\\\"b\".into()"
        );
        assert!(rust_value("u32", &json!(-1)).is_err());
        assert!(rust_value("Vec3", &json!(1)).is_err());
    }

    #[test]
    fn components_and_fields() {
        let f = Field::from_json(
            &json!({"name": "hp", "type": "f32", "default": 100, "doc": "Hit points."}),
        )
        .unwrap();
        let text = component_file("Health", "", &[f]);
        assert!(text.contains("    /// Hit points.\n    pub hp: f32,\n}"));
        assert!(text.contains("            hp: 100.0,\n"));
        assert_eq!(component_names(&text), ["Health"]);
        let armor =
            Field::from_json(&json!({"name": "armor", "type": "u32", "default": 3})).unwrap();
        let text = add_field(&text, "Health", &armor).unwrap();
        assert!(text.contains("    pub hp: f32,\n    pub armor: u32,\n}"));
        assert!(text.contains("            hp: 100.0,\n            armor: 3,\n"));
        assert!(add_field(&text, "Health", &armor).is_err());
        // A derived Default takes fields without their own default.
        let derived = "#[derive(Component, Default)]\npub struct Spin {\n    pub speed: f32,\n}\n";
        let plain = Field::from_json(&json!({"name": "axis", "type": "[f32; 3]"})).unwrap();
        assert!(
            add_field(derived, "Spin", &plain)
                .unwrap()
                .contains("pub axis: [f32; 3],\n}")
        );
        assert!(add_field(derived, "Spin", &armor).is_err());
        let one_line = "pub struct Spin {\n    pub speed: f32,\n}\n\nimpl Default for Spin {\n    fn default() -> Self {\n        Self { speed: 0.0 }\n    }\n}\n";
        let text = add_field(one_line, "Spin", &armor).unwrap();
        assert!(
            text.contains("        Self { speed: 0.0, armor: 3 }\n"),
            "{text}"
        );
        // The default may stand above the struct.
        let above = "impl Default for Spin {\n    fn default() -> Self {\n        Self {\n            speed: 0.0,\n        }\n    }\n}\n\npub struct Spin {\n    pub speed: f32,\n}\n";
        let text = add_field(above, "Spin", &armor).unwrap();
        assert!(text.contains("            speed: 0.0,\n            armor: 3,\n        }\n"));
        assert!(text.contains("    pub speed: f32,\n    pub armor: u32,\n}\n"));
    }

    #[test]
    fn systems() {
        let q = [
            QueryTerm {
                component: "Transform".into(),
                write: true,
            },
            QueryTerm {
                component: "Health".into(),
                write: false,
            },
        ];
        let text = system_file("regen", "", "FixedTick", &q, true);
        assert!(text.contains(
            "pub fn regen(clock: Res<Clock>, mut query: Query<(&mut Transform, &Health)>) {"
        ));
        assert!(text.contains("for (mut transform, health) in &mut query {"));
        assert!(text.contains("app.add_systems(FixedTick, regen);"));
        let text = system_file("hello", "", "Startup", &[], false);
        assert!(text.contains("pub fn hello() {"));
    }

    #[test]
    fn wires_lib() {
        let lib = "//! Game.\nuse quasar::prelude::*;\n\npub mod render;\n\nimpl Plugin for G {\n    fn build(&self, app: &mut App) {\n        app.add_plugins(X);\n    }\n}\n";
        let out = wire_lib(lib, "components").unwrap().unwrap();
        assert!(out.contains("pub mod render;\npub mod components;\n"));
        assert!(
            out.contains(
                "        app.add_plugins(X);\n        components::register(app);\n    }\n"
            )
        );
        assert_eq!(wire_lib(&out, "components").unwrap(), None);
        assert!(wire_lib("//! x\n", "systems").is_err());
    }

    #[test]
    fn mod_lists_files() {
        let dir = std::env::temp_dir().join(format!("quasar-gen-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("health.rs"), component_file("Health", "", &[])).unwrap();
        std::fs::write(dir.join("mod.rs"), "old").unwrap();
        let text = mod_file("components", &dir);
        assert!(text.contains("pub mod health;\n\npub use health::*;\n"));
        assert!(text.contains("pub fn register(app: &mut App) {\n    health::register(app);\n}"));
        // A file of helpers is a module like the others.
        std::fs::write(dir.join("math.rs"), "pub fn half() {}\n").unwrap();
        let text = mod_file("components", &dir);
        assert!(text.contains("pub use math::*;\n") && !text.contains("math::register"));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(mod_file("systems", &dir).contains("pub fn register(_app: &mut App) {}\n"));
    }
}
