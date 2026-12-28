//! The project's code: open files (tabs), the file tree, project-wide
//! search, and the `code.*` actions that the window, the console, scripts
//! and agents share.
use super::lsp::LanguageServer;
use super::view::{CodeCommand, CodeEditor, Diagnostic};
use crate::{ActionInfo, Editor};
use quasar_document::{Pos, Search, TextCommand};
use quasar_lsp::{CompletionItem, Severity};
use quasar_syntax::Language;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Folders the file tree and project search skip.
pub const SKIP_DIRS: &[&str] = &[
    "target",
    ".git",
    ".quasar",
    "node_modules",
    ".quasar-recovery",
];

/// Files larger than this are not opened (bytes).
pub const MAX_FILE: u64 = 256 << 20;
/// Files larger than this are only opened: project search and the language
/// server pass them over.
pub const MAX_CODE: u64 = 16 << 20;

/// One project-wide search hit.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SearchHit {
    /// Path relative to the project root, with `/`.
    pub path: String,
    pub line: usize,
    pub col: usize,
    pub text: String,
}

/// A problem in any file (from `cargo check` or the language server).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Problem {
    pub path: PathBuf,
    #[serde(flatten)]
    pub diagnostic: Diagnostic,
}

/// Which list the Code panel's side shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SidePane {
    #[default]
    Files,
    Search,
    Problems,
    Hidden,
}

/// The completion popup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Completion {
    pub items: Vec<CompletionItem>,
    pub selected: usize,
    /// Where the word being completed starts (offset).
    pub start: usize,
}

impl Completion {
    /// Items matching what was typed since `start` (fuzzy: the typed
    /// characters in order, case-insensitive), best first.
    pub fn filtered(&self, typed: &str) -> Vec<&CompletionItem> {
        if typed.is_empty() {
            // The server's order, best first.
            return self.items.iter().collect();
        }
        let t = typed.to_lowercase();
        let mut scored: Vec<(i64, &CompletionItem)> = self
            .items
            .iter()
            .filter_map(|i| fuzzy(&i.filter.to_lowercase(), &t).map(|s| (s, i)))
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.label.len().cmp(&b.1.label.len())));
        scored.into_iter().map(|(_, i)| i).collect()
    }
}

/// A fuzzy match score (higher is better), or `None`.
pub fn fuzzy(hay: &str, needle: &str) -> Option<i64> {
    if needle.is_empty() {
        return Some(0);
    }
    let mut score = 0i64;
    let mut it = hay.char_indices();
    let mut last = None;
    for n in needle.chars() {
        let (i, _) = it.by_ref().find(|(_, h)| *h == n)?;
        score += match last {
            Some(l) if i == l + 1 => 5,
            _ => 1,
        };
        if i == 0 {
            score += 10;
        }
        last = Some(i);
    }
    if hay.starts_with(needle) {
        score += 50;
    }
    Some(score - hay.len() as i64 / 8)
}

/// Hover text shown over the code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoverInfo {
    pub at: Pos,
    pub text: String,
}

/// The code editor's state, kept as an [`Editor`] extension.
pub struct CodeWorkspace {
    pub root: PathBuf,
    pub files: Vec<CodeEditor>,
    pub active: Option<usize>,
    /// Folders open in the tree (relative, `/`).
    pub expanded: std::collections::BTreeSet<String>,
    pub side: SidePane,
    pub search: String,
    pub search_hits: Vec<SearchHit>,
    pub problems: Vec<Problem>,
    pub completion: Option<Completion>,
    pub hover: Option<HoverInfo>,
    /// Whether the find bar is open (and its replace row).
    pub find_open: bool,
    pub goto_open: bool,
    /// Breaks long lines at the panel's width.
    pub wrap: bool,
    /// The language server, when one runs.
    pub lsp: Option<LanguageServer>,
    /// Why there is no language server (shown in the status line).
    pub lsp_status: String,
    /// Bumped by every change the panel shows.
    pub revision: u64,
    /// The last `cargo check` (running, or its summary).
    pub build_status: String,
    /// Where the finished game was built last.
    pub built: Option<PathBuf>,
    pub build: Option<super::build::CargoCheck>,
    /// When the open files were last looked at on disk.
    files_checked: Option<std::time::Instant>,
    /// `format_on_save` from quasar.toml.
    pub format_on_save: bool,
}

impl std::fmt::Debug for CodeWorkspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeWorkspace")
            .field("root", &self.root)
            .field("files", &self.files.len())
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

impl CodeWorkspace {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let mut expanded = std::collections::BTreeSet::new();
        for dir in ["game", "game/src", "src"] {
            expanded.insert(dir.to_owned());
        }
        Self {
            root: root.into(),
            files: Vec::new(),
            active: None,
            expanded,
            side: SidePane::Files,
            search: String::new(),
            search_hits: Vec::new(),
            problems: Vec::new(),
            completion: None,
            hover: None,
            find_open: false,
            goto_open: false,
            wrap: false,
            lsp: None,
            lsp_status: String::new(),
            revision: 0,
            build_status: String::new(),
            built: None,
            build: None,
            files_checked: None,
            format_on_save: false,
        }
    }

    /// A path relative to the root (or absolute) as an absolute path,
    /// refusing ones outside the project.
    pub fn resolve(&self, path: &str) -> Result<PathBuf, String> {
        let p = Path::new(path);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.root.join(p)
        };
        let norm = normalize(&full);
        let root = normalize(&self.root);
        if !norm.starts_with(&root) {
            return Err(format!("{path} is outside the project"));
        }
        Ok(norm)
    }

    /// [`Self::resolve`], also for a file outside the project that is open
    /// (see [`super::lsp::goto`]).
    pub fn locate(&self, path: &str) -> Result<PathBuf, String> {
        let named = Path::new(path);
        match self.index_of(named) {
            Some(_) => Ok(named.to_path_buf()),
            None => self.resolve(path),
        }
    }

    /// `path` relative to the root, with `/`.
    pub fn relative(&self, path: &Path) -> String {
        path.strip_prefix(&self.root)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    }

    pub fn active_file(&self) -> Option<&CodeEditor> {
        self.active.and_then(|i| self.files.get(i))
    }

    pub fn active_file_mut(&mut self) -> Option<&mut CodeEditor> {
        self.active.and_then(|i| self.files.get_mut(i))
    }

    pub fn index_of(&self, path: &Path) -> Option<usize> {
        self.files.iter().position(|f| f.path == path)
    }

    /// Opens (or switches to) a file; a missing file opens empty and is
    /// written on save.
    pub fn open(&mut self, path: &str) -> Result<usize, String> {
        let full = self.locate(path)?;
        if let Some(i) = self.index_of(&full) {
            self.active = Some(i);
            self.touch();
            return Ok(i);
        }
        let editor = if full.exists() {
            let size = std::fs::metadata(&full).map(|m| m.len()).unwrap_or(0);
            if size > MAX_FILE {
                return Err(format!("{path} is too large to open ({size} bytes)"));
            }
            CodeEditor::open(&full)?
        } else {
            CodeEditor::new(&full, "")
        };
        self.files.push(editor);
        let i = self.files.len() - 1;
        self.active = Some(i);
        // Expand the folders leading to it.
        let rel = self.relative(&full);
        let mut acc = String::new();
        for part in rel
            .split('/')
            .take(rel.split('/').count().saturating_sub(1))
        {
            if !acc.is_empty() {
                acc.push('/');
            }
            acc.push_str(part);
            self.expanded.insert(acc.clone());
        }
        self.apply_problems(i);
        if let Some(lsp) = &mut self.lsp {
            lsp.open(&self.files[i]);
        }
        #[cfg(feature = "gui")]
        super::shader::text_changed(self, i);
        self.touch();
        Ok(i)
    }

    /// Closes a file (refused with unsaved changes unless `force`).
    pub fn close(&mut self, i: usize, force: bool) -> Result<(), String> {
        let f = self.files.get(i).ok_or("no such file")?;
        if f.is_dirty() && !force {
            return Err(format!(
                "{} has unsaved changes; save it or close with force",
                self.relative(&f.path)
            ));
        }
        let f = self.files.remove(i);
        if let Some(lsp) = &mut self.lsp {
            lsp.client.close(&f.path);
        }
        #[cfg(feature = "gui")]
        super::shader::closed(&f.path);
        self.active = if self.files.is_empty() {
            None
        } else {
            let active = self.active.unwrap_or(0);
            // The files after the closed one moved up.
            let active = active - usize::from(active > i);
            Some(active.min(self.files.len() - 1))
        };
        self.completion = None;
        self.hover = None;
        self.touch();
        Ok(())
    }

    /// Moves a file of the project on disk; when it is open, it stays so
    /// under its new name.
    pub fn rename_file(&mut self, from: &Path, to: &Path, overwrite: bool) -> Result<(), String> {
        let from = self.resolve(&from.to_string_lossy())?;
        let to = self.resolve(&to.to_string_lossy())?;
        if to.exists() && !overwrite {
            return Err(format!("{} already exists", self.relative(&to)));
        }
        let failed = |e: std::io::Error| format!("{}: {e}", from.display());
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder).map_err(failed)?;
        }
        std::fs::rename(&from, &to).map_err(failed)?;
        for f in &mut self.files {
            let Ok(rest) = f.path.strip_prefix(&from) else {
                continue;
            };
            // Joining nothing would add a slash.
            let new = if rest.as_os_str().is_empty() {
                to.clone()
            } else {
                to.join(rest)
            };
            if let Some(lsp) = &mut self.lsp {
                lsp.client.close(&f.path);
            }
            #[cfg(feature = "gui")]
            super::shader::closed(&f.path);
            f.set_path(new);
            if let Some(lsp) = &mut self.lsp {
                lsp.open(f);
            }
        }
        self.touch();
        Ok(())
    }

    pub fn save(&mut self, i: usize) -> Result<(), String> {
        self.save_with(i, false)
    }

    /// [`Self::save`]; with `force`, also over changes by other programs.
    pub fn save_with(&mut self, i: usize, force: bool) -> Result<(), String> {
        if self.format_on_save && self.files[i].language() == Language::RUST {
            // Formatting failures (a syntax error) never block saving.
            let _ = super::build::format_file(&mut self.files[i]);
        }
        let saved = self.files[i].save(force);
        // A refusal shows in the panel too.
        self.touch();
        saved?;
        if let Some(lsp) = &mut self.lsp {
            let f = &self.files[i];
            lsp.client.saved(&f.path, f.document());
        }
        #[cfg(feature = "gui")]
        super::shader::text_changed(self, i);
        Ok(())
    }

    pub fn save_all(&mut self) -> Result<usize, String> {
        let mut n = 0;
        for i in 0..self.files.len() {
            if self.files[i].is_dirty() {
                self.save(i)?;
                n += 1;
            }
        }
        Ok(n)
    }

    pub fn dirty_count(&self) -> usize {
        self.files.iter().filter(|f| f.is_dirty()).count()
    }

    pub fn touch(&mut self) {
        self.revision += 1;
    }

    /// The items the completion popup shows now: none when it is closed,
    /// or when the cursor left the word it was opened for.
    pub fn completion_shown(&self) -> usize {
        let (Some(c), Some(f)) = (&self.completion, self.active_file()) else {
            return 0;
        };
        let head = f.primary().head;
        if head < c.start {
            return 0;
        }
        let typed = f.document().slice(c.start..head);
        if !typed.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
            return 0;
        }
        c.filtered(&typed).len()
    }

    /// Runs a command on the active file (or `path`).
    pub fn edit(&mut self, i: usize, command: impl Into<CodeCommand>) -> bool {
        let command = command.into();
        let typed = matches!(command, CodeCommand::Text(TextCommand::Type { .. }));
        let changed = self.files[i].run(command);
        if changed {
            self.hover = None;
            self.text_changed(i);
            if !typed {
                self.completion = None;
            }
        }
        self.touch();
        changed
    }

    /// Tells those who read the file about its new text: the language server,
    /// and the viewport, which shows a shader before it is saved.
    pub fn text_changed(&mut self, i: usize) {
        if let Some(lsp) = &mut self.lsp {
            let f = &self.files[i];
            lsp.client.sync(&f.path, f.document());
        }
        #[cfg(feature = "gui")]
        super::shader::text_changed(self, i);
    }

    /// Reloads files changed on disk that have no unsaved edits.
    pub fn reload_changed(&mut self) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0..self.files.len() {
            if self.files[i].reload_if_changed().unwrap_or(false) {
                out.push(self.relative(&self.files[i].path.clone()));
                self.text_changed(i);
            }
        }
        if !out.is_empty() {
            self.touch();
        }
        out
    }

    /// The tree rows: (relative path, depth, is folder, expanded).
    pub fn tree(&self) -> Vec<(String, usize, bool, bool)> {
        let mut out = Vec::new();
        self.walk_tree(&self.root.clone(), "", 0, &mut out);
        out
    }

    fn walk_tree(
        &self,
        dir: &Path,
        rel: &str,
        depth: usize,
        out: &mut Vec<(String, usize, bool, bool)>,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut items: Vec<(bool, String)> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                let is_dir = e.file_type().ok()?.is_dir();
                if is_dir && SKIP_DIRS.contains(&name.as_str()) {
                    return None;
                }
                if name == ".gitkeep" || name == "Cargo.lock" {
                    return None;
                }
                Some((is_dir, name))
            })
            .collect();
        items.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then(a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });
        for (is_dir, name) in items {
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let open = is_dir && self.expanded.contains(&path);
            out.push((path.clone(), depth, is_dir, open));
            if open {
                self.walk_tree(&dir.join(&name), &path, depth + 1, out);
            }
        }
    }

    /// Text files under the root, relative (skipping build folders).
    pub fn all_files(&self) -> Vec<String> {
        let mut out = Vec::new();
        fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for e in entries.filter_map(|e| e.ok()) {
                let name = e.file_name().to_string_lossy().into_owned();
                let path = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                };
                match e.file_type() {
                    Ok(t) if t.is_dir() => {
                        if !SKIP_DIRS.contains(&name.as_str()) {
                            walk(&e.path(), &path, out);
                        }
                    }
                    Ok(t) if t.is_file() => out.push(path),
                    _ => {}
                }
            }
        }
        walk(&self.root, "", &mut out);
        out.sort();
        out
    }

    /// Searches every text file (open buffers as edited) for `query`
    /// (case-insensitive unless it has capitals); at most `limit` hits.
    pub fn search_project(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        if query.is_empty() {
            return Vec::new();
        }
        let case = query.chars().any(char::is_uppercase);
        let q = if case {
            query.to_owned()
        } else {
            query.to_lowercase()
        };
        let mut hits = Vec::new();
        for rel in self.all_files() {
            let full = self.root.join(&rel);
            let text = match self.index_of(&full) {
                Some(i) => self.files[i].text(),
                None => {
                    if std::fs::metadata(&full).map(|m| m.len()).unwrap_or(0) > MAX_CODE {
                        continue;
                    }
                    match std::fs::read(&full) {
                        Ok(bytes) if !bytes.contains(&0) => {
                            String::from_utf8_lossy(&bytes).into_owned()
                        }
                        _ => continue,
                    }
                }
            };
            for (n, line) in text.lines().enumerate() {
                let hay = if case {
                    line.to_owned()
                } else {
                    line.to_lowercase()
                };
                if let Some(b) = hay.find(&q) {
                    hits.push(SearchHit {
                        path: rel.clone(),
                        line: n,
                        col: hay[..b].chars().count(),
                        text: line.trim().chars().take(200).collect(),
                    });
                    if hits.len() >= limit {
                        return hits;
                    }
                }
            }
        }
        hits
    }

    /// Sets the problems of every file (from `cargo check`), keeping the
    /// language server's own for open files.
    pub fn set_problems(&mut self, problems: Vec<Problem>, source: &str) {
        self.problems.retain(|p| p.diagnostic.source != source);
        // Notes that point into the toolchain or other crates are context
        // for an error here, not problems to fix: keep this project's.
        let root = std::fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        self.problems.extend(problems.into_iter().filter(|p| {
            p.path.is_relative() || p.path.starts_with(&root) || p.path.starts_with(&self.root)
        }));
        // rust-analyzer runs the same checks live: one entry per place.
        let live: std::collections::BTreeSet<(PathBuf, Pos, Severity)> = self
            .problems
            .iter()
            .filter(|p| p.diagnostic.source == "rust-analyzer")
            .map(|p| (p.path.clone(), p.diagnostic.start, p.diagnostic.severity))
            .collect();
        self.problems.retain(|p| {
            p.diagnostic.source != "cargo"
                || !live.contains(&(p.path.clone(), p.diagnostic.start, p.diagnostic.severity))
        });
        self.problems.sort_by(|a, b| {
            (a.diagnostic.severity, &a.path, a.diagnostic.start).cmp(&(
                b.diagnostic.severity,
                &b.path,
                b.diagnostic.start,
            ))
        });
        for i in 0..self.files.len() {
            self.apply_problems(i);
        }
        self.touch();
    }

    fn apply_problems(&mut self, i: usize) {
        let path = self.files[i].path.clone();
        self.files[i].diagnostics = self
            .problems
            .iter()
            .filter(|p| p.path == path)
            .map(|p| p.diagnostic.clone())
            .collect();
    }

    pub fn error_count(&self) -> (usize, usize) {
        let e = self
            .problems
            .iter()
            .filter(|p| p.diagnostic.severity == Severity::Error)
            .count();
        let w = self
            .problems
            .iter()
            .filter(|p| p.diagnostic.severity == Severity::Warning)
            .count();
        (e, w)
    }

    /// Polls background work: language server messages, `cargo check` and,
    /// once a second, files changed by other programs. Returns whether
    /// anything changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        if self
            .files_checked
            .is_none_or(|t| t.elapsed().as_secs_f32() >= 1.0)
        {
            changed = !self.reload_changed().is_empty();
            self.files_checked = Some(std::time::Instant::now());
        }
        if let Some(build) = &mut self.build
            && let Some(result) = build.poll()
        {
            self.build = None;
            let (problems, summary) = result;
            self.build_status = summary;
            self.set_problems(problems, "cargo");
            changed = true;
        } else if let Some(line) = self.build.as_mut().and_then(|b| b.progress()) {
            self.build_status = line;
            changed = true;
        }
        if self.lsp.is_some() {
            changed |= super::lsp::pump(self);
        }
        if changed {
            self.touch();
        }
        changed
    }
}

/// Removes `.` and `..` components without touching the disk.
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Search hits for agents, with 1-based lines and columns like the other
/// `code.*` actions.
pub fn hits_json(hits: &[SearchHit]) -> Value {
    Value::Array(
        hits.iter()
            .map(|h| json!({"path": h.path, "line": h.line + 1, "col": h.col + 1, "text": h.text}))
            .collect(),
    )
}

/// The workspace of `editor`, made on first use at the project root (or
/// the working directory).
pub fn workspace(editor: &mut Editor) -> &mut CodeWorkspace {
    if editor.extension::<CodeWorkspace>().is_none() {
        let root = editor
            .project_root()
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let mut ws = CodeWorkspace::new(normalize(&std::path::absolute(&root).unwrap_or(root)));
        ws.format_on_save = crate::Project::load(&ws.root).is_ok_and(|p| p.format_on_save);
        editor.set_extension(ws);
    }
    editor.extension_mut::<CodeWorkspace>().expect("just set")
}

fn path_arg() -> Value {
    json!({"type": "string", "description": "File path relative to the project root; the active file when left out"})
}

/// The file an action means: `args.path` (opened if needed) or the active one.
fn target(ws: &mut CodeWorkspace, args: &Value) -> Result<usize, String> {
    match args.get("path").and_then(Value::as_str) {
        Some(p) => ws.open(p),
        None => ws.active.ok_or_else(|| "no file is open".into()),
    }
}

fn file_state(ws: &CodeWorkspace, i: usize) -> Value {
    let f = &ws.files[i];
    let p = f.cursor();
    json!({
        "path": ws.relative(&f.path),
        "line": p.line + 1,
        "col": p.col + 1,
        "lines": f.document().line_count(),
        "dirty": f.is_dirty(),
        "read_only": f.read_only,
        "language": f.language().name(),
        "selections": f.selections().len(),
    })
}

/// Registers the `code.*` actions.
pub fn install(editor: &mut Editor) -> Result<(), String> {
    let mut add = |info: ActionInfo,
                   f: fn(&mut CodeWorkspace, &Value) -> Result<Value, String>|
     -> Result<(), String> {
        editor.register_action(info, move |editor, args| f(workspace(editor), args))
    };
    add(
        ActionInfo::new(
            "code.open",
            "Opens a file in the code editor (a new file when it does not exist), optionally at a line",
            json!({"type": "object", "properties": {
                "path": {"type": "string"},
                "line": {"type": "integer", "minimum": 1},
                "col": {"type": "integer", "minimum": 1}
            }, "required": ["path"]}),
            false,
        ),
        |ws, args| {
            let i = ws.open(args["path"].as_str().unwrap_or_default())?;
            if let Some(line) = args.get("line").and_then(Value::as_u64) {
                let col = args.get("col").and_then(Value::as_u64).unwrap_or(1).max(1) as usize - 1;
                ws.files[i].go_to(Pos::new(line.max(1) as usize - 1, col));
            }
            Ok(file_state(ws, i))
        },
    )?;
    add(
        ActionInfo::new(
            "code.close",
            "Closes a file; refused when it has unsaved changes unless force is true",
            json!({"type": "object", "properties": {"path": path_arg(), "force": {"type": "boolean"}}}),
            false,
        ),
        |ws, args| {
            let i = target(ws, args)?;
            ws.close(i, args["force"].as_bool().unwrap_or(false))?;
            Ok(Value::Null)
        },
    )?;
    add(
        ActionInfo::new(
            "code.save",
            "Saves a file (all changed files with all=true). Refuses a file that another program changed since it was opened unless force",
            json!({"type": "object", "properties": {"path": path_arg(), "all": {"type": "boolean"}, "force": {"type": "boolean"}}}),
            false,
        ),
        |ws, args| {
            if args["all"].as_bool().unwrap_or(false) {
                return Ok(json!({"saved": ws.save_all()?}));
            }
            let i = target(ws, args)?;
            ws.save_with(i, args["force"].as_bool().unwrap_or(false))?;
            Ok(file_state(ws, i))
        },
    )?;
    add(
        ActionInfo::new(
            "code.reload",
            "Takes a file's text from disk again, also over unsaved edits (as one undoable edit)",
            json!({"type": "object", "properties": {"path": path_arg()}}),
            false,
        ),
        |ws, args| {
            let i = target(ws, args)?;
            ws.files[i].reload()?;
            ws.text_changed(i);
            ws.touch();
            Ok(file_state(ws, i))
        },
    )?;
    add(
        ActionInfo::new(
            "code.edit",
            "Runs editing commands on a file, like keys typed in the code editor: {\"op\": \"type\", \"text\": \"x\"}, {\"op\": \"move\", \"motion\": \"line_end\"}, {\"op\": \"click\", \"line\": 0, \"col\": 4}, toggle_comment, duplicate_lines, undo, ...",
            json!({"type": "object", "properties": {
                "path": path_arg(),
                "commands": {"type": "array", "items": {"type": "object", "required": ["op"]}, "description": "CodeCommand values (lines and columns from 0)"}
            }, "required": ["commands"]}),
            false,
        ),
        |ws, args| {
            let i = target(ws, args)?;
            let commands: Vec<CodeCommand> = serde_json::from_value(args["commands"].clone())
                .map_err(|e| format!("commands: {e}"))?;
            if commands.iter().any(CodeCommand::edits) {
                ws.files[i].writable()?;
            }
            for c in commands {
                ws.edit(i, c);
            }
            Ok(file_state(ws, i))
        },
    )?;
    add(
        ActionInfo::new(
            "code.write",
            "Replaces a file's whole text in the editor (as one undoable edit) and saves it unless save is false",
            json!({"type": "object", "properties": {
                "path": {"type": "string"},
                "text": {"type": "string"},
                "save": {"type": "boolean"}
            }, "required": ["path", "text"]}),
            false,
        ),
        |ws, args| {
            let i = ws.open(args["path"].as_str().unwrap_or_default())?;
            ws.files[i].writable()?;
            let text = args["text"].as_str().unwrap_or_default();
            if ws.files[i].set_text(text) {
                ws.hover = None;
                ws.completion = None;
            }
            ws.text_changed(i);
            ws.touch();
            if args["save"].as_bool().unwrap_or(true) {
                ws.save(i)?;
            }
            Ok(file_state(ws, i))
        },
    )?;
    add(
        ActionInfo::new(
            "code.read",
            "Returns a file's text as edited (lines from start to end, 1-based, inclusive)",
            json!({"type": "object", "properties": {
                "path": path_arg(),
                "start": {"type": "integer", "minimum": 1},
                "end": {"type": "integer", "minimum": 1}
            }}),
            false,
        ),
        |ws, args| {
            let text = match args.get("path").and_then(Value::as_str) {
                Some(p) => {
                    let full = ws.locate(p)?;
                    match ws.index_of(&full) {
                        Some(i) => ws.files[i].text(),
                        None => std::fs::read_to_string(&full).map_err(|e| format!("{p}: {e}"))?,
                    }
                }
                None => ws.active_file().ok_or("no file is open")?.text(),
            };
            let start = args
                .get("start")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .max(1) as usize;
            let end = args.get("end").and_then(Value::as_u64).map(|e| e as usize);
            if start == 1 && end.is_none() {
                return Ok(Value::String(text));
            }
            let lines: Vec<&str> = text.lines().collect();
            let end = end.unwrap_or(lines.len()).min(lines.len());
            Ok(Value::String(
                lines.get(start - 1..end).unwrap_or(&[]).join("\n"),
            ))
        },
    )?;
    add(
        ActionInfo::new(
            "code.find",
            "Finds text in a file and selects the next match; replace with replace (all=true for every match)",
            json!({"type": "object", "properties": {
                "path": path_arg(),
                "query": {"type": "string"},
                "replace": {"type": "string"},
                "all": {"type": "boolean"},
                "case_sensitive": {"type": "boolean"},
                "whole_word": {"type": "boolean"},
                "regex": {"type": "boolean", "description": "query is a regular expression; replace may use $1"},
                "backward": {"type": "boolean"}
            }, "required": ["query"]}),
            false,
        ),
        |ws, args| {
            let i = target(ws, args)?;
            let f = &mut ws.files[i];
            f.find.search = Search {
                query: args["query"].as_str().unwrap_or_default().into(),
                case_sensitive: args["case_sensitive"].as_bool().unwrap_or(false),
                whole_word: args["whole_word"].as_bool().unwrap_or(false),
                regex: args["regex"].as_bool().unwrap_or(false),
            };
            let n = f.find_matches()?.len();
            let out = if let Some(r) = args.get("replace").and_then(Value::as_str) {
                f.writable()?;
                f.find.replace = r.into();
                if args["all"].as_bool().unwrap_or(false) {
                    json!({"replaced": f.replace_all()})
                } else {
                    json!({"replaced": usize::from(f.replace_one())})
                }
            } else {
                let hit = f.find_next(args["backward"].as_bool().unwrap_or(false));
                match hit {
                    Some(h) => {
                        let p = f.document().pos(h.start);
                        json!({"matches": n, "line": p.line + 1, "col": p.col + 1})
                    }
                    None => json!({"matches": 0}),
                }
            };
            ws.text_changed(i);
            ws.touch();
            Ok(out)
        },
    )?;
    add(
        ActionInfo::new(
            "code.search",
            "Searches every file in the project (case-insensitive unless the query has capitals)",
            json!({"type": "object", "properties": {"query": {"type": "string"}, "limit": {"type": "integer"}}, "required": ["query"]}),
            false,
        ),
        |ws, args| {
            let q = args["query"].as_str().unwrap_or_default().to_owned();
            let limit = args["limit"].as_u64().unwrap_or(500) as usize;
            ws.search_hits = ws.search_project(&q, limit);
            ws.search = q;
            ws.side = SidePane::Search;
            ws.touch();
            Ok(hits_json(&ws.search_hits))
        },
    )?;
    add(
        ActionInfo::new(
            "code.files",
            "Lists the project's files (skipping target and .git)",
            json!({"type": "object"}),
            false,
        ),
        |ws, _| Ok(json!(ws.all_files())),
    )?;
    add(
        ActionInfo::new(
            "code.state",
            "The code editor's open files, the active one with its cursor, and the problem counts",
            json!({"type": "object"}),
            false,
        ),
        |ws, _| {
            let (errors, warnings) = ws.error_count();
            Ok(json!({
                "root": ws.root,
                "open": (0..ws.files.len()).map(|i| file_state(ws, i)).collect::<Vec<_>>(),
                "active": ws.active.map(|i| ws.relative(&ws.files[i].path)),
                "errors": errors,
                "warnings": warnings,
                "language_server": if ws.lsp.is_some() { "running" } else { ws.lsp_status.as_str() },
                "build": ws.build_status,
            }))
        },
    )?;
    add(
        ActionInfo::new(
            "code.problems",
            "Errors and warnings from cargo check and the language server",
            json!({"type": "object", "properties": {"path": {"type": "string"}}}),
            false,
        ),
        |ws, args| {
            let filter = args
                .get("path")
                .and_then(Value::as_str)
                .map(|p| ws.locate(p))
                .transpose()?;
            let list: Vec<Value> = ws
                .problems
                .iter()
                .filter(|p| filter.as_ref().is_none_or(|f| *f == p.path))
                .map(|p| {
                    json!({
                        "path": ws.relative(&p.path),
                        "line": p.diagnostic.start.line + 1,
                        "col": p.diagnostic.start.col + 1,
                        "severity": p.diagnostic.severity,
                        "message": p.diagnostic.message,
                        "source": p.diagnostic.source,
                    })
                })
                .collect();
            Ok(Value::Array(list))
        },
    )?;
    add(
        ActionInfo::new(
            "code.panel",
            "Shows a list beside the code: files, search, problems or hidden; opens or closes the find bar; wraps long lines",
            json!({"type": "object", "properties": {
                "side": {"enum": ["files", "search", "problems", "hidden"]},
                "find": {"type": "boolean"},
                "replace": {"type": "boolean"},
                "goto": {"type": "boolean"},
                "wrap": {"type": "boolean", "description": "Breaks long lines at the panel's width"},
                "toggle_folder": {"type": "string"},
                "activate": {"type": "integer", "description": "Switches to the open file at this tab index"}
            }}),
            false,
        ),
        |ws, args| {
            if let Some(side) = args.get("side").and_then(Value::as_str) {
                ws.side = match side {
                    "files" => SidePane::Files,
                    "search" => SidePane::Search,
                    "problems" => SidePane::Problems,
                    _ => SidePane::Hidden,
                };
            }
            if let Some(f) = args.get("find").and_then(Value::as_bool) {
                ws.find_open = f;
                ws.goto_open = false;
            }
            if let Some(r) = args.get("replace").and_then(Value::as_bool)
                && let Some(f) = ws.active_file_mut()
            {
                f.replacing = r;
            }
            if let Some(g) = args.get("goto").and_then(Value::as_bool) {
                ws.goto_open = g;
                ws.find_open = false;
            }
            if let Some(wrap) = args.get("wrap").and_then(Value::as_bool) {
                ws.wrap = wrap;
            }
            if let Some(dir) = args.get("toggle_folder").and_then(Value::as_str)
                && !ws.expanded.remove(dir)
            {
                ws.expanded.insert(dir.to_owned());
            }
            if let Some(i) = args.get("activate").and_then(Value::as_u64)
                && (i as usize) < ws.files.len()
            {
                ws.active = Some(i as usize);
                ws.completion = None;
            }
            ws.touch();
            Ok(Value::Null)
        },
    )?;
    super::lsp::install(editor)?;
    super::build::install(editor)?;
    super::generate::install(editor)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_ranks_prefixes_first() {
        let c = Completion {
            items: ["spawn", "despawn", "spin", "Spin"]
                .iter()
                .map(|l| CompletionItem {
                    label: (*l).into(),
                    filter: (*l).into(),
                    ..CompletionItem::default()
                })
                .collect(),
            selected: 0,
            start: 0,
        };
        let got: Vec<&str> = c.filtered("sp").iter().map(|i| i.label.as_str()).collect();
        assert_eq!(got[..2], ["spin", "Spin"]);
        assert!(got.contains(&"despawn"));
        assert!(c.filtered("xyz").is_empty());
    }

    #[test]
    fn files_search_and_resolve() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("game/src")).unwrap();
        std::fs::create_dir_all(dir.path().join("target/debug")).unwrap();
        std::fs::write(dir.path().join("game/src/lib.rs"), "pub struct Spin;\n").unwrap();
        std::fs::write(dir.path().join("target/debug/x.rs"), "Spin").unwrap();
        let mut ws = CodeWorkspace::new(dir.path());
        assert_eq!(ws.all_files(), vec!["game/src/lib.rs".to_owned()]);
        let hits = ws.search_project("spin", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].col, 11);
        assert!(ws.resolve("../outside.rs").is_err());
        let i = ws.open("game/src/lib.rs").unwrap();
        ws.edit(i, TextCommand::Type { text: "x".into() });
        assert!(ws.close(i, false).is_err());
        ws.save(i).unwrap();
        ws.close(i, false).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("game/src/lib.rs")).unwrap(),
            "xpub struct Spin;\n"
        );
        let tree = ws.tree();
        assert!(tree.iter().any(|(p, _, dir, _)| p == "game/src" && *dir));
        assert!(!tree.iter().any(|(p, ..)| p.starts_with("target")));
    }

    #[test]
    fn changes_by_other_programs_are_taken_or_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.rs");
        std::fs::write(&path, "one\n").unwrap();
        let mut ws = CodeWorkspace::new(dir.path());
        let i = ws.open("a.rs").unwrap();
        std::fs::write(&path, "two, theirs\n").unwrap();
        assert!(ws.poll(), "nothing to lose, so the new text shows");
        assert_eq!(ws.files[i].text(), "two, theirs\n");
        assert!(!ws.files[i].is_dirty());

        let typed = || TextCommand::Type { text: "x".into() };
        ws.edit(i, typed());
        std::fs::write(&path, "three\n").unwrap();
        assert!(ws.reload_changed().is_empty());
        let refused = ws.save(i).unwrap_err();
        assert!(refused.contains("code.reload"), "{refused}");
        assert!(ws.files[i].conflict() && ws.files[i].is_dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "three\n");
        ws.save_with(i, true).unwrap();
        assert!(!ws.files[i].conflict());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "two, theirsx\n");

        ws.edit(i, typed());
        std::fs::write(&path, "four\n").unwrap();
        assert!(ws.save(i).is_err());
        ws.files[i].reload().unwrap();
        assert!(!ws.files[i].conflict() && !ws.files[i].is_dirty());
        assert_eq!(ws.files[i].text(), "four\n");
        ws.edit(i, TextCommand::Undo);
        assert_eq!(ws.files[i].text(), "two, theirsxx\n", "nothing is lost");
    }
}
