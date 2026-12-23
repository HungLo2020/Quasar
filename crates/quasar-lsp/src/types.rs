//! What servers answer, read from their JSON.
use quasar_document::{Change, Document, Edit, Pos, expand_snippet};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ops::Range,
    path::{Path, PathBuf},
};

/// A place in a text: a line and a column in UTF-16 units, both from 0.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Position {
    pub line: usize,
    pub character: usize,
}

impl Position {
    pub fn of(document: &Document, offset: usize) -> Self {
        let (line, character) = document.utf16_pos(offset);
        Self { line, character }
    }

    /// The byte offset in `document`, or the nearest there is.
    pub fn offset(self, document: &Document) -> usize {
        document.offset_of_utf16_pos(self.line, self.character)
    }

    /// As a line and a column in characters, given the line's text.
    pub fn pos(self, line: &str) -> Pos {
        let mut units = 0;
        let col = line
            .chars()
            .take_while(|c| {
                units += c.len_utf16();
                units <= self.character
            })
            .count();
        Pos::new(self.line, col)
    }

    pub(crate) fn read(v: &Value) -> Self {
        let number = |v: &Value| {
            v.as_u64()
                .map_or(0, |n| n.min(u64::from(u32::MAX)) as usize)
        };
        Self {
            line: number(&v["line"]),
            character: number(&v["character"]),
        }
    }
}

pub(crate) fn read_range(v: &Value) -> Range<Position> {
    let start = Position::read(&v["start"]);
    start..Position::read(&v["end"]).max(start)
}

pub(crate) fn json_range(r: &Range<Position>) -> Value {
    json!({"start": r.start, "end": r.end})
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

/// `file://` address of an absolute path.
pub fn uri(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !s.starts_with('/') {
        out.push('/');
    }
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~:".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The path of a `file://` address.
pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?.as_bytes();
    let mut out = Vec::with_capacity(rest.len());
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == b'%'
            && let Some(hex) = rest.get(i + 1..i + 3)
            && let Ok(hex) = std::str::from_utf8(hex)
            && let Ok(b) = u8::from_str_radix(hex, 16)
        {
            out.push(b);
            i += 3;
        } else {
            out.push(rest[i]);
            i += 1;
        }
    }
    let s = String::from_utf8(out).ok()?;
    // `file:///C:/x` on Windows.
    let drive = s.len() > 3 && s.starts_with('/') && s.as_bytes()[2] == b':';
    Some(PathBuf::from(if drive { &s[1..] } else { &s[..] }))
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    #[default]
    Error,
    Warning,
    Info,
    Hint,
}

/// A problem in a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub range: Range<Position>,
    pub severity: Severity,
    pub message: String,
    /// The tool that found it, and its name for this kind of problem.
    pub source: String,
    pub code: String,
}

impl Diagnostic {
    pub(crate) fn read(v: &Value) -> Self {
        Self {
            range: read_range(&v["range"]),
            severity: match v["severity"].as_u64() {
                Some(2) => Severity::Warning,
                Some(3) => Severity::Info,
                Some(4) => Severity::Hint,
                _ => Severity::Error,
            },
            message: text(&v["message"]),
            source: text(&v["source"]),
            code: match &v["code"] {
                Value::Number(n) => n.to_string(),
                code => text(code),
            },
        }
    }

    pub(crate) fn json(&self) -> Value {
        let mut v = json!({
            "range": json_range(&self.range),
            "severity": self.severity as u8 + 1,
            "message": self.message,
        });
        if !self.source.is_empty() {
            v["source"] = json!(self.source);
        }
        if !self.code.is_empty() {
            v["code"] = json!(self.code);
        }
        v
    }

    /// Moves it along with an edit, until the server reports anew.
    pub fn follow(&mut self, change: &Change) {
        let (start, old_end) = (change.start, change.end);
        let last = change.text.rsplit('\n').next().unwrap_or_default();
        let units = last.encode_utf16().count();
        let new_end = if change.new_breaks == 0 {
            (start.0, start.1 + units)
        } else {
            (start.0 + change.new_breaks, units)
        };
        for p in [&mut self.range.start, &mut self.range.end] {
            let at = (p.line, p.character);
            let to = if at <= start {
                at
            } else if at < old_end {
                new_end
            } else if at.0 == old_end.0 {
                (new_end.0, new_end.1 + (at.1 - old_end.1))
            } else {
                (at.0 + new_end.0 - old_end.0, at.1)
            };
            (p.line, p.character) = to;
        }
    }
}

/// A replacement in a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEdit {
    pub range: Range<Position>,
    pub text: String,
}

impl TextEdit {
    pub(crate) fn read(v: &Value) -> Self {
        Self {
            range: read_range(&v["range"]),
            text: text(&v["newText"]),
        }
    }

    pub(crate) fn read_list(v: &Value) -> Vec<Self> {
        list(v).map(Self::read).collect()
    }

    /// The same edit for [`Document::apply`]. Give all edits of one answer
    /// to one `apply`: their places are in the text before any of them.
    pub fn for_document(&self, document: &Document) -> Edit {
        let start = self.range.start.offset(document);
        Edit::new(
            start..self.range.end.offset(document).max(start),
            self.text.clone(),
        )
    }
}

/// One step of a [`WorkspaceEdit`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "op")]
pub enum FileChange {
    Edit {
        path: PathBuf,
        edits: Vec<TextEdit>,
    },
    Create {
        path: PathBuf,
        overwrite: bool,
    },
    Rename {
        from: PathBuf,
        to: PathBuf,
        overwrite: bool,
    },
    Delete {
        path: PathBuf,
    },
}

/// Changes to several files, such as a rename. The application makes them,
/// in order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceEdit {
    pub changes: Vec<FileChange>,
}

impl WorkspaceEdit {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// How many replacements it makes in all.
    pub fn edit_count(&self) -> usize {
        self.changes
            .iter()
            .map(|c| match c {
                FileChange::Edit { edits, .. } => edits.len(),
                _ => 0,
            })
            .sum()
    }

    pub(crate) fn read(v: &Value) -> Self {
        let mut changes: Vec<FileChange> = Vec::new();
        let mut edit = |uri: &Value, edits: &Value| {
            let Some(path) = uri.as_str().and_then(path_of) else {
                return;
            };
            let edits = TextEdit::read_list(edits);
            // Several edits of one file in a row are made together.
            if let Some(FileChange::Edit {
                path: last,
                edits: all,
            }) = changes.last_mut()
                && *last == path
            {
                all.extend(edits);
            } else if !edits.is_empty() {
                changes.push(FileChange::Edit { path, edits });
            }
        };
        let Some(steps) = v["documentChanges"].as_array() else {
            for (uri, edits) in v["changes"].as_object().into_iter().flatten() {
                edit(&json!(uri), edits);
            }
            return Self { changes };
        };
        if steps.iter().all(|s| s["kind"].is_null()) {
            for step in steps {
                edit(&step["textDocument"]["uri"], &step["edits"]);
            }
            return Self { changes };
        }
        for step in steps {
            let path = |name: &str| step[name].as_str().and_then(path_of);
            let overwrite = step["options"]["overwrite"] == true;
            let change = match step["kind"].as_str() {
                Some("create") => path("uri").map(|path| FileChange::Create { path, overwrite }),
                Some("delete") => path("uri").map(|path| FileChange::Delete { path }),
                Some("rename") => {
                    path("oldUri")
                        .zip(path("newUri"))
                        .map(|(from, to)| FileChange::Rename {
                            from,
                            to,
                            overwrite,
                        })
                }
                _ => step["textDocument"]["uri"]
                    .as_str()
                    .and_then(path_of)
                    .map(|path| FileChange::Edit {
                        path,
                        edits: TextEdit::read_list(&step["edits"]),
                    }),
            };
            changes.extend(change);
        }
        Self { changes }
    }
}

/// A place in a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub path: PathBuf,
    pub range: Range<Position>,
}

impl Location {
    fn read(v: &Value) -> Option<Self> {
        let (uri, range) = if v["targetUri"].is_string() {
            let range = ["targetSelectionRange", "targetRange"]
                .iter()
                .map(|name| &v[*name])
                .find(|r| r.is_object())?;
            (&v["targetUri"], range)
        } else {
            (&v["uri"], &v["range"])
        };
        Some(Self {
            path: path_of(uri.as_str()?)?,
            range: read_range(range),
        })
    }

    pub(crate) fn read_list(v: &Value) -> Vec<Self> {
        match v {
            Value::Array(all) => all.iter().filter_map(Self::read).collect(),
            _ => Self::read(v).into_iter().collect(),
        }
    }
}

/// Something that can be typed here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    /// `function`, `struct`, `keyword` and so on, or nothing.
    pub kind: String,
    /// Its type or signature.
    pub detail: String,
    pub documentation: String,
    /// What to insert; a snippet when `snippet` is set, for
    /// [`expand_snippet`].
    pub insert: String,
    pub snippet: bool,
    /// What it replaces; the word before the cursor when `None`.
    pub replace: Option<Range<Position>>,
    /// What typed text is compared with.
    pub filter: String,
    /// More edits to make with it, such as an import.
    pub more_edits: Vec<TextEdit>,
    pub preselect: bool,
}

impl CompletionItem {
    /// What to insert as plain text, without tab stops.
    pub fn plain_text(&self) -> String {
        if self.snippet {
            expand_snippet(&self.insert, "", "    ").text
        } else {
            self.insert.clone()
        }
    }

    fn read(v: &Value) -> Self {
        const KINDS: [&str; 26] = [
            "",
            "text",
            "method",
            "function",
            "constructor",
            "field",
            "variable",
            "class",
            "interface",
            "module",
            "property",
            "unit",
            "value",
            "enum",
            "keyword",
            "snippet",
            "color",
            "file",
            "reference",
            "folder",
            "enum member",
            "constant",
            "struct",
            "event",
            "operator",
            "type parameter",
        ];
        let label = text(&v["label"]);
        let edit = &v["textEdit"];
        let insert = edit["newText"]
            .as_str()
            .or_else(|| v["insertText"].as_str())
            .unwrap_or(&label)
            .to_owned();
        let range = [&edit["range"], &edit["insert"]]
            .into_iter()
            .find(|r| r.is_object());
        Self {
            kind: name(&KINDS, &v["kind"]),
            detail: text(&v["detail"]),
            documentation: plain_text(&v["documentation"]),
            insert,
            snippet: v["insertTextFormat"] == 2,
            replace: range.map(read_range),
            filter: v["filterText"].as_str().unwrap_or(&label).to_owned(),
            more_edits: TextEdit::read_list(&v["additionalTextEdits"]),
            preselect: v["preselect"] == true,
            label,
        }
    }
}

fn name(names: &[&str], kind: &Value) -> String {
    let i = kind.as_u64().unwrap_or(0) as usize;
    names.get(i).copied().unwrap_or("").to_owned()
}

/// The answer to a request for completions, best first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Completions {
    pub items: Vec<CompletionItem>,
    /// Ask again after more was typed: there are more than these.
    pub incomplete: bool,
}

impl Completions {
    pub(crate) fn read(v: &Value) -> Self {
        let from = if v.is_array() { v } else { &v["items"] };
        let mut items: Vec<(&str, CompletionItem)> = list(from)
            .map(|i| {
                let sort = i["sortText"].as_str().or(i["label"].as_str());
                (sort.unwrap_or_default(), CompletionItem::read(i))
            })
            .collect();
        items.sort_by(|a, b| a.0.cmp(b.0));
        Self {
            items: items.into_iter().map(|(_, item)| item).collect(),
            incomplete: v["isIncomplete"] == true,
        }
    }
}

/// Something named in a file or a project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    /// `function`, `struct`, `module` and so on.
    pub kind: String,
    /// A signature, or what it is in.
    pub detail: String,
    /// Its file; `None` when it is in the file that was asked about.
    pub path: Option<PathBuf>,
    /// Its name in the text.
    pub range: Range<Position>,
    /// How deep it is inside others.
    pub depth: usize,
}

impl Symbol {
    pub(crate) fn read_list(v: &Value) -> Vec<Self> {
        let mut out = Vec::new();
        for symbol in list(v) {
            Self::read(symbol, 0, &mut out);
        }
        out
    }

    fn read(v: &Value, depth: usize, out: &mut Vec<Self>) {
        const KINDS: [&str; 27] = [
            "",
            "file",
            "module",
            "namespace",
            "package",
            "class",
            "method",
            "property",
            "field",
            "constructor",
            "enum",
            "interface",
            "function",
            "variable",
            "constant",
            "string",
            "number",
            "boolean",
            "array",
            "object",
            "key",
            "null",
            "enum member",
            "struct",
            "event",
            "operator",
            "type parameter",
        ];
        let location = &v["location"];
        let range = if location.is_object() {
            &location["range"]
        } else {
            &v["selectionRange"]
        };
        let detail = [&v["detail"], &v["containerName"]]
            .into_iter()
            .find_map(Value::as_str);
        out.push(Self {
            name: text(&v["name"]),
            kind: name(&KINDS, &v["kind"]),
            detail: detail.unwrap_or_default().to_owned(),
            path: location["uri"].as_str().and_then(path_of),
            range: read_range(range),
            depth,
        });
        // A bound on how deep a server can make this go.
        if depth < 64 {
            for child in list(&v["children"]) {
                Self::read(child, depth + 1, out);
            }
        }
    }
}

/// The call the cursor is in.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signature {
    pub label: String,
    /// The bytes of `label` that are the parameter being typed.
    pub parameter: Option<Range<usize>>,
    pub documentation: String,
}

impl Signature {
    pub(crate) fn read(v: &Value) -> Option<Self> {
        let index = |v: &Value| v.as_u64().unwrap_or(0) as usize;
        let signatures = v["signatures"].as_array()?;
        let s = signatures
            .get(index(&v["activeSignature"]))
            .or(signatures.first())?;
        let label = text(&s["label"]);
        let active = [&s["activeParameter"], &v["activeParameter"]]
            .into_iter()
            .find(|v| v.is_u64())
            .map_or(0, index);
        let parameter = match &s["parameters"][active]["label"] {
            Value::String(_) => {
                // The parameters are in the label in their order, so that one
                // is found after those before it.
                let mut from = label.find('(').map_or(0, |open| open + 1);
                let mut found = None;
                for parameter in list(&s["parameters"]).take(active + 1) {
                    let name = parameter["label"].as_str().unwrap_or_default();
                    found = label[from..]
                        .find(name)
                        .map(|at| from + at..from + at + name.len());
                    from = found.as_ref().map_or(from, |range| range.end);
                }
                found
            }
            Value::Array(ends) if ends.len() == 2 => {
                // Counted in UTF-16 units.
                let byte = |units: usize| {
                    let mut seen = 0;
                    label
                        .char_indices()
                        .find(|(_, c)| {
                            let here = seen >= units;
                            seen += c.len_utf16();
                            here
                        })
                        .map_or(label.len(), |(i, _)| i)
                };
                let start = byte(index(&ends[0]));
                Some(start..byte(index(&ends[1])).max(start))
            }
            _ => None,
        };
        Some(Self {
            parameter,
            documentation: plain_text(&s["documentation"]),
            label,
        })
    }
}

/// Something the server can do here: a fix or a refactoring.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CodeAction {
    pub title: String,
    /// `quickfix`, `refactor.extract` and so on.
    pub kind: String,
    pub preferred: bool,
    /// The changes to make first.
    pub edit: Option<WorkspaceEdit>,
    /// Then what to run on the server, with
    /// [`Client::run_command`](crate::Client::run_command).
    pub command: Option<Value>,
}

impl CodeAction {
    pub(crate) fn read_list(v: &Value) -> Vec<Self> {
        list(v)
            .filter(|a| a["disabled"].is_null())
            .map(|a| {
                let bare = a["command"].is_string();
                Self {
                    title: text(&a["title"]),
                    kind: text(&a["kind"]),
                    preferred: a["isPreferred"] == true,
                    edit: a["edit"]
                        .is_object()
                        .then(|| WorkspaceEdit::read(&a["edit"])),
                    command: if bare {
                        Some(a.clone())
                    } else {
                        Some(a["command"].clone()).filter(Value::is_object)
                    },
                }
            })
            .collect()
    }
}

/// Documentation as plain text: Markdown fences and rules go, links keep
/// their words.
pub(crate) fn plain_text(v: &Value) -> String {
    let whole = match v {
        Value::Array(parts) => {
            let parts: Vec<String> = parts.iter().map(plain_text).collect();
            return parts
                .into_iter()
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
        }
        Value::String(s) => s,
        _ => v["value"].as_str().unwrap_or_default(),
    };
    let mut out: Vec<String> = Vec::new();
    for line in whole.lines().filter(|l| !l.trim_start().starts_with("```")) {
        let line = if line.trim() == "---" {
            String::new()
        } else {
            without_links(line)
        };
        // At most one blank line in a row.
        if line.trim().is_empty() && out.last().is_some_and(|p| p.trim().is_empty()) {
            continue;
        }
        out.push(line);
    }
    out.join("\n").trim().to_owned()
}

/// `[text](address)` becomes `text`; other brackets stay.
fn without_links(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[')
        && let Some(close) = rest[open..].find("](").map(|c| open + c)
        && let Some(end) = rest[close..].find(')').map(|e| close + e)
    {
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..close]);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_round_trip() {
        for path in ["/home/me/my game/src/lib.rs", "/tmp/ünï %41/猫#1.rs"] {
            assert_eq!(path_of(&uri(Path::new(path))).unwrap(), Path::new(path));
        }
        assert_eq!(uri(Path::new("/a b")), "file:///a%20b");
        assert_eq!(uri(Path::new(r"C:\x\y.rs")), "file:///C:/x/y.rs");
        assert_eq!(
            path_of("file:///C:/x/y.rs").unwrap(),
            Path::new("C:/x/y.rs")
        );
        assert_eq!(path_of("https://x"), None);
        assert_eq!(path_of("file:///a%ZZ%2").unwrap(), Path::new("/a%ZZ%2"));
    }

    #[test]
    fn markdown_becomes_plain_text() {
        let read = |s: &str| plain_text(&json!({"kind": "markdown", "value": s}));
        assert_eq!(
            read("```rust\npub struct Spin\n```\n\nTurns an entity."),
            "pub struct Spin\n\nTurns an entity."
        );
        assert_eq!(
            read("```rust\nm::T\n```\n\n---\n\nAdds a [`G`](https://docs.rs/g) and [x]."),
            "m::T\n\nAdds a `G` and [x]."
        );
        assert_eq!(plain_text(&json!(["a", {"value": "b"}, ""])), "a\n\nb");
        assert_eq!(plain_text(&Value::Null), "");
    }

    #[test]
    fn positions_count_utf16() {
        let d = Document::new("a\n👍b猫c");
        let at = Position::of(&d, d.len() - 1);
        assert_eq!((at.line, at.character), (1, 4));
        assert_eq!(at.offset(&d), d.len() - 1);
        assert_eq!(at.pos("👍b猫c"), Pos::new(1, 3));
        let far = Position {
            line: 9,
            character: 9,
        };
        assert_eq!(far.offset(&d), d.len());
    }

    #[test]
    fn signatures_mark_the_parameter() {
        let s = |v: Value| Signature::read(&v).unwrap();
        let one = s(json!({"activeParameter": 1, "signatures": [
            {"label": "f(猫: A, b: B)", "parameters": [{"label": [2, 6]}, {"label": [8, 12]}]}]}));
        assert_eq!(&one.label[one.parameter.unwrap()], "b: B");
        let two = s(json!({"signatures": [{"label": "g(x)", "parameters": [{"label": "x"}]}]}));
        assert_eq!(two.parameter, Some(2..3));
        let named = |label: &str, names: [&str; 2], active: usize| {
            let names = names.map(|name| json!({"label": name}));
            s(json!({"activeParameter": active, "signatures": [
                {"label": label, "parameters": names}]}))
            .parameter
        };
        // Not in the function's name, and not the one before it.
        assert_eq!(named("print(int, x)", ["int", "x"], 0), Some(6..9));
        assert_eq!(named("add(int, int)", ["int", "int"], 1), Some(9..12));
        assert_eq!(named("int -> int", ["int", "int"], 1), Some(7..10));
        assert_eq!(named("f(a)", ["a", "gone"], 1), None);
        assert_eq!(named("f(a)", ["a", "a"], 5), None);
        assert_eq!(Signature::read(&json!({"signatures": []})), None);
        assert_eq!(Signature::read(&Value::Null), None);
    }

    #[test]
    fn workspace_edits_in_both_forms() {
        let range =
            json!({"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 2}});
        let edit = json!({"range": range, "newText": "x"});
        let old = WorkspaceEdit::read(&json!({"changes": {"file:///a.rs": [edit, edit]}}));
        assert_eq!(old.edit_count(), 2);
        let new = WorkspaceEdit::read(&json!({"documentChanges": [
            {"textDocument": {"uri": "file:///a.rs", "version": 1}, "edits": [edit]},
            {"kind": "rename", "oldUri": "file:///a.rs", "newUri": "file:///b.rs"},
            {"kind": "create", "uri": "file:///c.rs", "options": {"overwrite": true}},
            {"textDocument": {"uri": "file:///c.rs"}, "edits": [edit]},
            {"kind": "delete", "uri": "file:///d.rs"},
        ]}));
        assert_eq!(new.changes.len(), 5);
        assert_eq!(new.edit_count(), 2);
        let c = PathBuf::from("/c.rs");
        assert_eq!(
            new.changes[2],
            FileChange::Create {
                path: c,
                overwrite: true
            }
        );
        assert!(WorkspaceEdit::read(&Value::Null).is_empty());
    }
}
