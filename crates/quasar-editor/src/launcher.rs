//! The project launcher (feature `gui`): the window `quasar-editor` opens
//! outside a project. It lists recent projects, makes new ones from the
//! game template ([`crate::newproject`]) and opens a project by building
//! its own editor (`cargo build -p <name>-editor`, with Cargo's progress
//! shown) and starting it. The launcher closes when that editor's window is
//! open; an editor that stops before says here why.
//!
//! Everything it does has a command line too, for scripts and agents:
//! `quasar-editor new PATH`, `quasar-editor open PATH` and
//! `quasar-editor projects`.
use crate::newproject::{
    self, BuildEvent, EditorBuild, NewProject, QuasarSource, RecentProjects, StartedEditor, Starter,
};
use quasar_ui::{
    ActionId, Edges, Layer, LayoutItem, Length, NodeId, NodeStyle, PanelLayout, Rect,
    StackDirection, TextMeasure, TextStyle, Ui, UiEvent, UiInput, UiText, Widget,
};
use std::path::{Path, PathBuf};

/// How the launcher runs.
#[derive(Clone, Debug, Default)]
pub struct LauncherOptions {
    /// Close after this many frames (smoke tests).
    pub quit_after: Option<u64>,
    /// The project list file; [`RecentProjects::default_path`] when left out.
    pub list: Option<PathBuf>,
}

const OPEN_SELECTED: ActionId = ActionId::new(1);
const REMOVE: ActionId = ActionId::new(2);
const CREATE: ActionId = ActionId::new(3);
const OPEN_FOLDER: ActionId = ActionId::new(4);
const CANCEL: ActionId = ActionId::new(5);
/// Choosing `Starter::ALL[i]` is this plus `i`.
const STARTER: u64 = 10;
/// Lines of Cargo output shown.
const LOG_LINES: usize = 10;
/// Where Rust is to be had.
const RUST_PAGE: &str = "https://rustup.rs";

#[derive(Default)]
struct Parts {
    list: Option<NodeId>,
    folder: Option<NodeId>,
    name: Option<NodeId>,
    source: Option<NodeId>,
    open_path: Option<NodeId>,
    status: Option<NodeId>,
    bar: Option<NodeId>,
    /// What Create will make (package name and folder).
    plan: Option<NodeId>,
    log: Vec<NodeId>,
}

/// What the launcher shows and does, without a window (tests drive it
/// with [`Launcher::update`]).
pub struct Launcher {
    list_path: Option<PathBuf>,
    pub recent: RecentProjects,
    pub selected: usize,
    /// The new-project form.
    pub folder: String,
    pub name: String,
    /// A release tag, a branch, or the path of a Quasar checkout; this
    /// editor's release when empty.
    pub source: String,
    pub open_path: String,
    pub status: String,
    pub log: Vec<String>,
    /// What a new project starts as.
    pub kind: Starter,
    /// The status is about something that went wrong.
    failed: bool,
    /// Crates done and all of them, of the running build.
    progress: (usize, usize),
    build: Option<EditorBuild>,
    /// The editor that was built and is opening its window.
    starting: Option<StartedEditor>,
    /// Its window is open: the launcher is done.
    done: bool,
    /// What the Rust compiler calls itself, or what is wrong with it.
    rust: Result<String, String>,
    ui: Ui,
    parts: Parts,
    /// The system clipboard for the text fields.
    pub clipboard: Option<crate::code_panel::SharedClipboard>,
    generation: u64,
    built: Option<(u64, [u32; 4])>,
}

fn panel(direction: StackDirection, gap: f32, padding: Edges) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack { direction, gap },
        padding,
        clip: true,
        scrollable: false,
    }
}

fn label(text: &str, style: TextStyle) -> Widget {
    Widget::Label {
        text: UiText::literal(text),
        style,
        wrap: quasar_ui::LabelWrap::None,
        max_width: None,
    }
}

fn button(text: &str, action: ActionId) -> Widget {
    Widget::Button {
        text: UiText::literal(text),
        action: Some(action),
    }
}

fn input(text: &str, placeholder: &str) -> Widget {
    Widget::TextInput {
        text: text.to_owned(),
        placeholder: UiText::literal(placeholder),
        cursor: text.chars().count(),
        anchor: text.chars().count(),
        max_len: 4096,
        password: false,
        action: None,
    }
}

fn row(h: f32) -> LayoutItem {
    LayoutItem::size(Length::Fill, Length::Fixed(h))
}

fn sized(w: f32, h: f32) -> LayoutItem {
    LayoutItem::size(Length::Fixed(w), Length::Fixed(h))
}

/// `~/x` with the home folder.
fn expand(path: &str) -> PathBuf {
    let path = path.trim();
    if let Some(rest) = path.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(path)
}

/// The Rust there is (`1.97.0`), or what to tell a person without one.
fn find_rust() -> Result<String, String> {
    let get = |text: &str| -> Option<(u32, u32)> {
        let mut parts = text.split('.').map(|p| p.parse().ok());
        Some((parts.next()??, parts.next()??))
    };
    let out = std::process::Command::new("cargo")
        .arg("--version")
        .output()
        .map_err(|_| {
            format!(
                "Rust is not installed, and Quasar builds games with it: get it at {RUST_PAGE}, then start this again"
            )
        })?;
    let text = String::from_utf8_lossy(&out.stdout);
    let version = text.split_whitespace().nth(1).unwrap_or_default();
    let needed = env!("CARGO_PKG_RUST_VERSION");
    if get(version) < get(needed) {
        return Err(format!(
            "Rust {version} is too old, Quasar needs {needed}: run `rustup update`, then start this again"
        ));
    }
    Ok(version.to_owned())
}

/// Reads the Quasar field: empty is this release, an existing folder a
/// local checkout, `v1.2.3` a tag, anything else a branch.
pub fn parse_source(text: &str) -> QuasarSource {
    let text = text.trim();
    if text.is_empty() {
        return QuasarSource::this_release();
    }
    let path = expand(text);
    if path.join("crates/quasar").is_dir() {
        return QuasarSource::Path(std::fs::canonicalize(&path).unwrap_or(path));
    }
    // Meant as a folder, so making the project says there is no Quasar in it.
    if text.starts_with(['/', '~', '.', '\\']) || Path::new(text).is_absolute() {
        return QuasarSource::Path(path);
    }
    let tag = text
        .strip_prefix('v')
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
    if tag {
        QuasarSource::Tag(text.to_owned())
    } else {
        QuasarSource::Branch(text.to_owned())
    }
}

/// `path` with the home folder as `~`.
fn tilde(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

/// A project's name: `name` in its `quasar.toml`, else the folder's.
pub(crate) fn project_name(root: &Path) -> String {
    crate::Project::load(root)
        .ok()
        .map(|p| p.name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| {
            root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        })
}

impl Launcher {
    pub fn new(options: &LauncherOptions) -> Self {
        let list_path = options.list.clone().or_else(RecentProjects::default_path);
        let recent = list_path
            .as_deref()
            .map(RecentProjects::load)
            .unwrap_or_default();
        Self {
            list_path,
            recent,
            selected: 0,
            folder: String::new(),
            name: String::new(),
            source: String::new(),
            open_path: String::new(),
            status: "Make a game project, or open one".into(),
            log: Vec::new(),
            kind: Starter::default(),
            failed: false,
            progress: (0, 0),
            build: None,
            starting: None,
            done: false,
            rust: find_rust(),
            ui: Ui::new(crate::workbench::editor_theme()),
            parts: Parts::default(),
            clipboard: None,
            generation: 0,
            built: None,
        }
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    /// Whether an editor builds or starts.
    pub fn is_busy(&self) -> bool {
        self.build.is_some() || self.starting.is_some()
    }

    fn fail(&mut self, status: String) {
        self.status = status;
        self.failed = true;
        self.generation += 1;
    }

    /// Saves the project list and says `status`, and what went wrong.
    fn save_list(&mut self, status: String) {
        self.status = status;
        if let Some(path) = &self.list_path
            && let Err(e) = self.recent.save(path)
        {
            self.status += &format!(" (could not save the project list: {e})");
        }
    }

    /// Makes a project from the form.
    pub fn create(&mut self) -> Result<PathBuf, String> {
        let Some(folder) = self.new_folder() else {
            return Err("type a name or a folder for the new project".into());
        };
        let path = std::path::absolute(folder).map_err(|e| e.to_string())?;
        let made = newproject::create(&NewProject {
            path,
            name: Some(self.name.trim().to_owned()).filter(|n| !n.is_empty()),
            quasar: Some(parse_source(&self.source)),
            no_git: false,
            kind: self.kind,
        })?;
        self.recent.touch(&made.root);
        self.selected = 0;
        self.save_list(format!("made {} in {}", made.name, made.root.display()));
        // The form is done; the next project starts blank.
        self.folder.clear();
        self.name.clear();
        self.generation += 1;
        Ok(made.root)
    }

    /// The folder Create makes: the typed one, else `~/games/<package>`.
    fn new_folder(&self) -> Option<PathBuf> {
        if !self.folder.trim().is_empty() {
            return Some(expand(&self.folder));
        }
        let package = newproject::package_name(&self.name);
        if package.is_empty() {
            return None;
        }
        Some(expand(&format!("~/games/{package}")))
    }

    /// One line saying what Create will make.
    fn plan_text(&self) -> String {
        let folder = self.new_folder();
        let package = if self.name.trim().is_empty() {
            folder
                .as_deref()
                .and_then(|f| f.file_name())
                .map(|n| newproject::package_name(&n.to_string_lossy()))
                .unwrap_or_default()
        } else {
            newproject::package_name(&self.name)
        };
        match (folder, package.is_empty()) {
            (None, _) => "Type a name: the folder can come from it".into(),
            (Some(_), true) => "The name needs a letter or digit".into(),
            (Some(f), false) => format!("Makes package {package} in {}", tilde(&f)),
        }
    }

    /// Starts building the project at `root`'s editor; it opens when built.
    pub fn open(&mut self, root: &Path) -> Result<(), String> {
        if self.is_busy() {
            return Err("another project is opening already".into());
        }
        self.rust.clone()?;
        let root = std::fs::canonicalize(root).map_err(|e| format!("{}: {e}", root.display()))?;
        if !newproject::is_project(&root) {
            return Err(format!(
                "{} is not a Quasar project (no quasar.toml and editor/Cargo.toml)",
                root.display()
            ));
        }
        self.build = Some(EditorBuild::start(&root)?);
        self.recent.touch(&root);
        self.selected = 0;
        self.log.clear();
        self.progress = (0, 0);
        let name = project_name(&root);
        self.save_list(format!("Opening {name}: getting ready to build it"));
        self.generation += 1;
        Ok(())
    }

    /// Reads how the build and the start of the editor are getting on.
    pub fn poll(&mut self) {
        if let Some(editor) = &mut self.starting {
            match editor.poll() {
                Ok(open) => self.done = open,
                Err(said) => {
                    self.log.extend(said.lines().map(str::to_owned));
                    self.starting = None;
                    self.fail("The project's editor stopped as it started; this is why:".into());
                }
            }
        }
        let Some(build) = &mut self.build else {
            return;
        };
        let name = project_name(&build.root);
        for event in build.poll() {
            match event {
                BuildEvent::Line(line) => {
                    if line.contains("Blocking waiting") {
                        self.status = format!("Opening {name}: another build has to end first");
                    }
                    self.log.push(line);
                    let extra = self.log.len().saturating_sub(200);
                    self.log.drain(..extra);
                }
                BuildEvent::Progress { done, total } => {
                    // Asks of the build only what is not there yet.
                    let first = if total > 100 {
                        " (once: the next time, and the next project, take seconds)"
                    } else {
                        ""
                    };
                    self.progress = (done, total);
                    self.status = format!("Building {name}: {done} of {total}{first}");
                }
                BuildEvent::Built(exe) => {
                    let started = StartedEditor::start(&exe, &build.root);
                    self.build = None;
                    self.generation += 1;
                    match started {
                        Ok(editor) => {
                            self.starting = Some(editor);
                            self.status = format!("Opening {name}");
                        }
                        Err(e) => self.fail(e),
                    }
                    return;
                }
                BuildEvent::Failed { problems, .. } => {
                    self.build = None;
                    if !problems.is_empty() {
                        self.log
                            .retain(|l| !l.starts_with("error: could not compile"));
                    }
                    // The errors are what matters, not the crates after them.
                    if let Some(i) = self.log.iter().position(|l| l.starts_with("error")) {
                        self.log.drain(..i);
                        self.log.truncate(LOG_LINES);
                    }
                    self.fail(format!("{name} did not build; this is why:"));
                    return;
                }
            }
        }
    }

    fn act(&mut self, action: ActionId) {
        self.failed = false;
        let result = match action {
            OPEN_SELECTED => match self.recent.projects.get(self.selected).cloned() {
                Some(root) => self.open(&root),
                None => Err("no project is selected".into()),
            },
            REMOVE => {
                if let Some(root) = self.recent.projects.get(self.selected).cloned() {
                    self.recent.remove(&root);
                    self.selected = self
                        .selected
                        .min(self.recent.projects.len().saturating_sub(1));
                    let root = root.display();
                    self.save_list(format!("removed {root} from the list (its files stay)"));
                }
                Ok(())
            }
            CREATE => self.create().and_then(|root| self.open(&root)),
            OPEN_FOLDER => {
                if self.open_path.trim().is_empty() {
                    Err("type a project folder to open".into())
                } else {
                    let path = expand(&self.open_path);
                    self.open(&path)
                }
            }
            CANCEL => {
                if let Some(mut b) = self.build.take() {
                    b.cancel();
                    self.status = "Build cancelled: Open the project to build it again".into();
                }
                Ok(())
            }
            other => {
                let i = other.0.checked_sub(STARTER).map(|i| i as usize);
                if let Some(kind) = i.and_then(|i| Starter::ALL.get(i)) {
                    self.kind = *kind;
                }
                Ok(())
            }
        };
        if let Err(e) = result {
            self.fail(e);
        }
        self.generation += 1;
    }

    fn handle(&mut self, event: &UiEvent) {
        let p = &self.parts;
        match event {
            UiEvent::Pressed(action) => self.act(*action),
            UiEvent::Changed {
                id,
                value: quasar_ui::UiValue::UInt(i),
            } if Some(*id) == p.list => {
                self.selected = *i as usize;
            }
            UiEvent::DoubleClicked { id, .. } if Some(*id) == p.list => {
                self.act(OPEN_SELECTED);
            }
            UiEvent::TextChanged { id, text } => {
                let id = Some(*id);
                if id == p.folder {
                    self.folder = text.clone();
                } else if id == p.name {
                    self.name = text.clone();
                } else if id == p.source {
                    self.source = text.clone();
                } else if id == p.open_path {
                    self.open_path = text.clone();
                }
            }
            UiEvent::Submitted { id, text } => {
                let id = Some(*id);
                if id == p.open_path {
                    self.open_path = text.clone();
                    self.act(OPEN_FOLDER);
                } else if id == p.folder || id == p.name || id == p.source {
                    self.act(CREATE);
                }
            }
            _ => {}
        }
    }

    /// Runs one frame. True when the launcher is done (an editor started).
    pub fn update(
        &mut self,
        input: &UiInput,
        rect: Rect,
        measure: &dyn TextMeasure,
        dt: f32,
    ) -> bool {
        self.poll();
        self.ensure_built(rect, measure);
        let frame = self.ui.update(input, rect, 1.0, Edges::ZERO, measure, dt);
        for event in &frame.events {
            self.handle(event);
        }
        self.poll();
        self.ensure_built(rect, measure);
        self.refresh_text();
        self.done
    }

    /// Changes when the window should draw again.
    pub fn paint_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.generation.hash(&mut h);
        self.status.hash(&mut h);
        self.progress.hash(&mut h);
        self.folder.hash(&mut h);
        self.name.hash(&mut h);
        self.log.len().hash(&mut h);
        self.log.last().hash(&mut h);
        h.finish()
    }

    fn refresh_text(&mut self) {
        if let Some(status) = self.parts.status {
            let _ = self.ui.set_text(status, UiText::literal(&self.status));
        }
        if let Some(plan) = self.parts.plan {
            let _ = self.ui.set_text(plan, UiText::literal(self.plan_text()));
        }
        if let Some(bar) = self.parts.bar {
            let (done, total) = self.progress;
            let part = (total > 0).then(|| done as f32 / total as f32);
            let _ = self.ui.set_progress(bar, part);
        }
        let start = self.log.len().saturating_sub(LOG_LINES);
        for (i, node) in self.parts.log.iter().enumerate() {
            let line = self.log.get(start + i).map_or("", String::as_str);
            let _ = self.ui.set_text(*node, UiText::literal(line));
        }
    }

    fn ensure_built(&mut self, rect: Rect, measure: &dyn TextMeasure) {
        let key = (
            self.generation,
            [rect.x, rect.y, rect.width, rect.height].map(f32::to_bits),
        );
        if self.built == Some(key) {
            return;
        }
        let old = self.build_ui();
        // A new project starts with its name.
        if self.built.is_none() && self.recent.projects.is_empty() {
            self.ui.focus(self.parts.name);
        } else {
            self.ui.carry_from(&old);
        }
        self.built = Some(key);
        self.ui.layout(rect, 1.0, Edges::ZERO, measure);
        self.refresh_text();
    }

    /// Builds the window's content; the one from before.
    fn build_ui(&mut self) -> Ui {
        use StackDirection::{Horizontal, Vertical};
        let theme = crate::workbench::editor_theme();
        let r = theme.row_height.max(28.0);
        let mut ui = Ui::new(theme.clone());
        let mut parts = Parts::default();
        let root = ui.add_root(
            panel(Vertical, 14.0, Edges::all(20.0)),
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        let _ = ui.set_style(root, Some(NodeStyle::filled(theme.background)));
        let add = |ui: &mut Ui, parent: NodeId, w: Widget, item: LayoutItem| {
            ui.add_child(parent, w, item).expect("launcher parent")
        };
        // A panel only for its layout.
        let group = |ui: &mut Ui, parent: NodeId, gap: f32, item: LayoutItem| {
            let node = add(ui, parent, panel(Horizontal, gap, Edges::ZERO), item);
            let _ = ui.set_style(node, Some(NodeStyle::transparent()));
            node
        };
        let card = |ui: &mut Ui, parent: NodeId, item: LayoutItem| {
            let node = add(ui, parent, panel(Vertical, 8.0, Edges::all(16.0)), item);
            let _ = ui.set_style(node, Some(NodeStyle::filled(theme.panel).with_radius(8.0)));
            node
        };
        let centred = |item: LayoutItem| item.with_align(quasar_ui::Align::Center);
        let head = group(&mut ui, root, 10.0, row(r));
        let title = add(
            &mut ui,
            head,
            label("Quasar", TextStyle::Heading),
            centred(LayoutItem::auto()),
        );
        let _ = ui.set_text_size(title, Some(22.0));
        add(
            &mut ui,
            head,
            label(env!("CARGO_PKG_VERSION"), TextStyle::Dim),
            centred(LayoutItem::auto()),
        );
        add(&mut ui, head, Widget::Spacer, LayoutItem::fill());
        match &self.rust {
            Ok(version) => {
                let text = format!("Rust {version}");
                let item = centred(LayoutItem::auto());
                add(&mut ui, head, label(&text, TextStyle::Dim), item);
            }
            Err(e) => {
                let item = centred(LayoutItem::auto());
                let node = add(&mut ui, head, label(e, TextStyle::Body), item);
                let _ = ui.set_text_color(node, Some(PROBLEM));
            }
        }
        let body = group(&mut ui, root, 14.0, LayoutItem::fill());
        // Recent projects and opening a folder.
        let left = card(&mut ui, body, LayoutItem::fill());
        add(
            &mut ui,
            left,
            label("Your projects", TextStyle::Heading),
            row(r),
        );
        let items: Vec<UiText> = self
            .recent
            .projects
            .iter()
            .map(|p| {
                let missing = if newproject::is_project(p) {
                    ""
                } else {
                    "  (not there any more)"
                };
                UiText::literal(format!("{}   {}{missing}", project_name(p), tilde(p)))
            })
            .collect();
        let empty = items.is_empty();
        if empty {
            let text = "None yet. Make one on the right, or open a folder that has one below.";
            let hint = Widget::wrapped_label(UiText::literal(text), TextStyle::Dim, None);
            add(&mut ui, left, hint, row(48.0));
            add(&mut ui, left, Widget::Spacer, LayoutItem::fill());
        } else {
            let list = Widget::List {
                items,
                selected: self.selected,
                scroll: 0,
                action: None,
            };
            parts.list = Some(add(&mut ui, left, list, LayoutItem::fill()));
            let buttons = group(&mut ui, left, 8.0, row(r));
            let open = button("Open", OPEN_SELECTED);
            let open = add(&mut ui, buttons, open, sized(120.0, r));
            crate::workbench::accent_button(&mut ui, open);
            add(
                &mut ui,
                buttons,
                button("Remove from list", REMOVE),
                sized(150.0, r),
            );
        }
        let open = group(&mut ui, left, 8.0, row(r));
        parts.open_path = Some(add(
            &mut ui,
            open,
            input(
                &self.open_path,
                "A project's folder, e.g. ~/games/space-game",
            ),
            LayoutItem::size(Length::Fill, Length::Fixed(r)),
        ));
        add(
            &mut ui,
            open,
            button("Open folder", OPEN_FOLDER),
            sized(120.0, r),
        );
        // A new project.
        let right = card(
            &mut ui,
            body,
            LayoutItem::size(Length::Fixed(430.0), Length::Fill),
        );
        add(
            &mut ui,
            right,
            label("New project", TextStyle::Heading),
            row(r),
        );
        let kinds = group(&mut ui, right, 8.0, row(r));
        for (i, kind) in Starter::ALL.into_iter().enumerate() {
            let text = format!("{} game", kind.id().to_uppercase());
            let node = add(
                &mut ui,
                kinds,
                button(&text, ActionId::new(STARTER + i as u64)),
                LayoutItem::size(Length::Fill, Length::Fixed(r)),
            );
            if kind == self.kind {
                crate::workbench::accent_button(&mut ui, node);
            }
        }
        add(
            &mut ui,
            right,
            Widget::wrapped_label(UiText::literal(self.kind.about()), TextStyle::Dim, None),
            row(r),
        );
        let field = |ui: &mut Ui, title: &str, text: &str, hint: &str| {
            add(ui, right, label(title, TextStyle::Small), row(18.0));
            Some(add(ui, right, input(text, hint), row(r)))
        };
        parts.name = field(&mut ui, "Name", &self.name, "Space Game");
        let hint = "~/games/ and the name";
        parts.folder = field(&mut ui, "Folder", &self.folder, hint);
        let release = format!("v{} (this release)", env!("CARGO_PKG_VERSION"));
        let title = "Quasar version: a release, a branch or a folder with its code";
        parts.source = field(&mut ui, title, &self.source, &release);
        add(&mut ui, right, Widget::Spacer, LayoutItem::fill());
        parts.plan = Some(add(&mut ui, right, label("", TextStyle::Small), row(18.0)));
        let create = button("Create and open", CREATE);
        let create = add(&mut ui, right, create, row(r + 4.0));
        crate::workbench::accent_button(&mut ui, create);
        // How it is going, and what Cargo says.
        let status_row = group(&mut ui, root, 8.0, row(r));
        let status = add(
            &mut ui,
            status_row,
            label(&self.status, TextStyle::Body),
            centred(LayoutItem::size(Length::Fill, Length::Auto)),
        );
        if self.failed {
            let _ = ui.set_text_color(status, Some(PROBLEM));
        }
        parts.status = Some(status);
        if self.is_busy() {
            let bar = Widget::Progress {
                label: UiText::literal(""),
                value: 0.0,
                max: 0.0,
            };
            parts.bar = Some(add(&mut ui, root, bar, row(10.0)));
        }
        if self.build.is_some() {
            let cancel = button("Cancel", CANCEL);
            add(&mut ui, status_row, cancel, sized(90.0, r));
        }
        if self.is_busy() || self.failed && !self.log.is_empty() {
            let log = add(
                &mut ui,
                root,
                panel(Vertical, 0.0, Edges::all(8.0)),
                row(LOG_LINES as f32 * 17.0 + 16.0),
            );
            let _ = ui.set_style(
                log,
                Some(NodeStyle::filled(quasar_ui::Color::rgb(20, 22, 28)).with_radius(6.0)),
            );
            for _ in 0..LOG_LINES {
                parts
                    .log
                    .push(add(&mut ui, log, label("", TextStyle::Small), row(17.0)));
            }
        }
        if let Some(shared) = &self.clipboard {
            ui.set_clipboard(crate::code_panel::ui_clipboard(shared));
        }
        self.parts = parts;
        std::mem::replace(&mut self.ui, ui)
    }
}

/// The colour of what went wrong.
const PROBLEM: quasar_ui::Color = quasar_ui::Color::rgb(240, 120, 108);

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_ui::BitmapTextMeasure;

    fn launcher(dir: &Path) -> Launcher {
        Launcher::new(&LauncherOptions {
            quit_after: None,
            list: Some(dir.join("projects.json")),
        })
    }

    #[test]
    fn sources() {
        assert_eq!(parse_source(""), QuasarSource::this_release());
        assert_eq!(parse_source("v0.2.31"), QuasarSource::Tag("v0.2.31".into()));
        assert_eq!(parse_source("main"), QuasarSource::Branch("main".into()));
        assert!(matches!(parse_source("/nowhere"), QuasarSource::Path(_)));
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert!(matches!(
            parse_source(repo.to_str().unwrap()),
            QuasarSource::Path(_)
        ));
    }

    #[test]
    fn creates_lists_and_removes_projects() {
        let dir = tempfile::tempdir().unwrap();
        let mut l = launcher(dir.path());
        let rect = Rect::new(0.0, 0.0, 1100.0, 700.0);
        assert!(!l.update(&UiInput::default(), rect, &BitmapTextMeasure, 0.016));
        // Typing in the form arrives as text events.
        let folder = l.parts.folder.unwrap();
        l.handle(&UiEvent::TextChanged {
            id: folder,
            text: dir.path().join("spacegame").display().to_string(),
        });
        let root = l.create().unwrap();
        assert!(newproject::is_project(&root));
        assert_eq!(
            newproject::editor_package(&root).unwrap(),
            "spacegame-editor"
        );
        // The list file has it, and a new launcher shows it.
        let again = launcher(dir.path());
        assert_eq!(again.recent.projects, vec![root.clone()]);
        // Making it again refuses a folder with files.
        assert!(l.create().is_err());
        // Opening a folder that is not a project explains why.
        l.open_path = dir.path().display().to_string();
        l.act(OPEN_FOLDER);
        assert!(l.status.contains("not a Quasar project"), "{}", l.status);
        l.act(REMOVE);
        assert!(l.recent.projects.is_empty());
        assert!(launcher(dir.path()).recent.projects.is_empty());
        l.update(&UiInput::default(), rect, &BitmapTextMeasure, 0.016);
        // A list that can't be written is no secret.
        l.list_path = Some(root.join("quasar.toml/projects.json"));
        l.recent.touch(&root);
        l.act(REMOVE);
        assert!(l.status.starts_with("removed"), "{}", l.status);
        assert!(l.status.contains("could not save"), "{}", l.status);
    }
}

pub use window::{run, screenshot};

mod window {
    use super::*;
    use quasar_app::{
        AppConfig, AppContext, Application, DesktopApplication, Flow, RenderPolicy, TimingConfig,
    };
    use quasar_frame::{CompletionPolicy, FrameSurface, Gpu, GraphicsResult, RenderTarget};
    use quasar_input::{Binding, Bindings, Key};
    use quasar_render_2d::{Canvas, Color, DisplayOptions, LoadOp, RenderState2D, Textures};
    use quasar_ui::{ShapedTextMeasure, UiRenderer};
    use quasar_window::{DesktopConfig, WindowConfig};
    use std::time::Duration;
    use vulkanic_gal::CommandBuffer;

    #[derive(Debug)]
    struct Error(String);

    impl std::fmt::Display for Error {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }

    impl std::error::Error for Error {}

    fn err(e: impl std::fmt::Display) -> Error {
        Error(e.to_string())
    }

    struct View {
        state: RenderState2D,
        textures: Textures,
        ui: UiRenderer,
    }

    impl View {
        fn commands(
            &mut self,
            gpu: &Gpu,
            target: &RenderTarget,
            ui: &Ui,
            zoom: f32,
        ) -> GraphicsResult<Vec<CommandBuffer>> {
            if let Some(text) = self.ui.text_mut() {
                text.set_density(zoom);
            }
            self.ui
                .prepare_text(&mut self.state, gpu, &mut self.textures, ui)?;
            let problem = |e: quasar_render_2d::Error| quasar_frame::error(e.to_string());
            let mut canvas = Canvas::new(target.width, target.height).map_err(problem)?;
            canvas.clear = Color([30, 33, 40, 255]);
            let size = [target.width, target.height].map(|v| v as f32 / zoom);
            canvas
                .set_projection((zoom != 1.0).then_some(size))
                .map_err(problem)?;
            self.ui.draw(&mut canvas, ui);
            let prepared = self.state.prepare(
                gpu,
                &canvas,
                &self.textures,
                target,
                DisplayOptions::default(),
                LoadOp::Clear,
            )?;
            Ok(vec![prepared.commands])
        }
    }

    struct App {
        launcher: Launcher,
        measure: ShapedTextMeasure,
        text: Option<quasar_ui::TextRenderer>,
        gpu: Option<Gpu>,
        surface: Option<FrameSurface>,
        view: Option<View>,
        quit_after: Option<u64>,
        gate: (String, u64, u8),
        /// Pixels to a unit of the interface.
        zoom: f32,
        /// The person's settings, for the size of the interface.
        prefs: crate::prefs::Preferences,
    }

    impl App {
        fn init(&mut self, context: &mut AppContext<'_>) -> Result<(), Error> {
            if self.view.is_some() {
                return Ok(());
            }
            let window = context.window.ok_or_else(|| Error("no window".into()))?;
            let size = window.inner_size();
            let (gpu, surface) =
                FrameSurface::for_window(window.shared_native(), size.width, size.height)
                    .map_err(err)?;
            let mut ui = UiRenderer::new();
            if let Some(text) = self.text.take() {
                ui.enable_text(text);
            }
            self.view = Some(View {
                state: RenderState2D::new(&gpu).map_err(err)?,
                textures: Textures::default(),
                ui,
            });
            self.gpu = Some(gpu);
            self.surface = Some(surface);
            Ok(())
        }

        fn release(&mut self) -> Result<(), Error> {
            if let Some(gpu) = self.gpu.take() {
                gpu.wait().map_err(err)?;
                self.view = None;
                self.surface = None;
            }
            Ok(())
        }
    }

    impl Application for App {
        type Error = Error;

        fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), Error> {
            self.init(context)
        }

        fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Error> {
            self.zoom = self.prefs.zoom(context.scale_factor);
            let input = crate::gui::window_input(context.input, self.zoom);
            let rect = crate::gui::units((0.0, 0.0), context.size, self.zoom);
            let done = self.launcher.update(
                &input,
                rect,
                &self.measure,
                context.timing.frame_elapsed.as_secs_f32(),
            );
            if done {
                return Ok(Flow::Exit);
            }
            if let Some(window) = context.window {
                let hint = self.launcher.ui().cursor_at(input.pointer);
                window.set_cursor_shape(crate::gui::cursor_shape(hint));
            }
            // Draw only when something changed (and once more after).
            let key = (format!("{input:?}"), self.launcher.paint_key());
            if key.0 != self.gate.0 || key.1 != self.gate.1 {
                self.gate = (key.0, key.1, 2);
            }
            // The bar moves while nobody knows how long it takes.
            if self.launcher.is_busy() && self.launcher.progress.1 == 0 {
                self.gate.2 = self.gate.2.max(1);
            }
            if self.gate.2 > 0 {
                self.gate.2 -= 1;
                context.request_redraw();
            }
            if self.quit_after.is_some_and(|n| context.frame >= n) {
                return Ok(Flow::Exit);
            }
            Ok(Flow::Continue)
        }

        fn render(&mut self, _: &mut AppContext<'_>) -> Result<Flow, Error> {
            if let (Some(gpu), Some(surface), Some(view)) =
                (&mut self.gpu, &mut self.surface, &mut self.view)
            {
                let (ui, zoom) = (self.launcher.ui(), self.zoom);
                surface
                    .render(gpu, CompletionPolicy::Poll, |gpu, target| {
                        view.commands(gpu, target, ui, zoom)
                    })
                    .map_err(err)?;
            }
            Ok(Flow::Continue)
        }

        fn suspended(&mut self, _: &mut AppContext<'_>) -> Result<(), Error> {
            self.release()
        }

        fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), Error> {
            self.release()
        }
    }

    impl DesktopApplication for App {
        fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), Error> {
            self.init(context)
        }

        fn configure_window(
            &mut self,
            window: &mut quasar_window::GameWindow,
        ) -> Result<(), Error> {
            let mut bindings = Bindings::default();
            bindings
                .bind("ui_up", Binding::key(Key::ArrowUp))
                .bind("ui_down", Binding::key(Key::ArrowDown))
                .bind("ui_left", Binding::key(Key::ArrowLeft))
                .bind("ui_right", Binding::key(Key::ArrowRight))
                .bind("ui_next", Binding::key(Key::Tab))
                .bind("ui_activate", Binding::key(Key::Enter))
                .bind("ui_cancel", Binding::key(Key::Escape));
            window.input.set_bindings(bindings).map_err(err)?;
            let _ = window.capture_cursor(false);
            Ok(())
        }

        fn window_event(
            &mut self,
            context: &mut AppContext<'_>,
            event: &quasar_window::winit::event::WindowEvent,
        ) -> Result<(), Error> {
            use quasar_window::winit::event::WindowEvent;
            if matches!(
                event,
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
            ) && let (Some(window), Some(surface), Some(view), Some(gpu)) = (
                context.window,
                &mut self.surface,
                &mut self.view,
                &mut self.gpu,
            ) {
                let size = window.inner_size();
                let _ = surface.finish(gpu);
                let _ = view.state.release_targets(gpu);
                surface.resize(size.width, size.height);
            }
            Ok(())
        }
    }

    /// Opens the launcher window.
    pub fn run(options: LauncherOptions) -> Result<(), String> {
        let (measure, text) = crate::gui::editor_text()?;
        let config = AppConfig {
            window: WindowConfig {
                title: "Quasar".into(),
                application_id: "quasar-launcher".into(),
                size: (1100, 760),
                minimum_size: (860, 600),
                fullscreen: false,
                resizable: true,
                ..Default::default()
            },
            desktop: DesktopConfig::for_application("quasar-launcher"),
            timing: TimingConfig::Variable,
            render: RenderPolicy::Manual,
            max_frame_wait: Duration::from_millis(16),
            frame_interval: None,
            pacing: quasar_app::FramePacing::Wait,
            desktop_errors: Default::default(),
        };
        quasar_app::run(
            App {
                launcher: {
                    let mut l = Launcher::new(&options);
                    l.clipboard = Some(crate::gui::system_clipboard());
                    l
                },
                measure,
                text: Some(text),
                gpu: None,
                surface: None,
                view: None,
                quit_after: options.quit_after,
                gate: (String::new(), 0, 0),
                zoom: 1.0,
                prefs: crate::prefs::Preferences::default_path()
                    .and_then(|path| crate::prefs::Preferences::load(&path).ok())
                    .unwrap_or_default(),
            },
            config,
        )
        .map_err(|e| e.to_string())
    }

    /// Draws the launcher offscreen to a PNG (docs and tests).
    pub fn screenshot(
        options: &LauncherOptions,
        size: (u32, u32),
        path: &Path,
    ) -> Result<(), String> {
        let gpu = Gpu::headless().map_err(|e| e.to_string())?;
        let target =
            quasar_frame::OffscreenTarget::new(&gpu, size.0, size.1).map_err(|e| e.to_string())?;
        let (measure, text) = crate::gui::editor_text()?;
        let mut launcher = Launcher::new(options);
        let rect = Rect::new(0.0, 0.0, size.0 as f32, size.1 as f32);
        launcher.update(&UiInput::default(), rect, &measure, 0.0);
        let mut view = View {
            state: RenderState2D::new(&gpu).map_err(|e| e.to_string())?,
            textures: Textures::default(),
            ui: UiRenderer::new(),
        };
        view.ui.enable_text(text);
        let ui = launcher.ui();
        let report = target
            .render(&gpu, |gpu, t| view.commands(gpu, t, ui, 1.0))
            .map_err(|e| e.to_string())?;
        let image =
            quasar_frame::Image::new(size.0, size.1, report.rgba).map_err(|e| e.to_string())?;
        image.write_png(path).map_err(|e| e.to_string())?;
        drop(view);
        target.release(&gpu).map_err(|e| e.to_string())?;
        gpu.wait().map_err(|e| e.to_string())
    }
}
