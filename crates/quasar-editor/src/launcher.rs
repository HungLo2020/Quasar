//! The project launcher (feature `gui`): the window `quasar-editor` opens
//! outside a project. It lists recent projects, makes new ones from the
//! game template ([`crate::newproject`]) and opens a project by building
//! its own editor (`cargo build -p <name>-editor`, with Cargo's progress
//! shown) and starting it.
//!
//! Everything it does has a command line too, for scripts and agents:
//! `quasar-editor new PATH`, `quasar-editor open PATH` and
//! `quasar-editor projects`.
use crate::newproject::{self, BuildEvent, EditorBuild, NewProject, QuasarSource, RecentProjects};
use quasar_ui::{
    ActionId, Edges, Layer, LayoutItem, Length, NodeId, PanelLayout, Rect, StackDirection,
    TextMeasure, TextStyle, Ui, UiEvent, UiInput, UiText, Widget,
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
/// Lines of Cargo output shown.
const LOG_LINES: usize = 10;

#[derive(Default)]
struct Parts {
    list: Option<NodeId>,
    folder: Option<NodeId>,
    name: Option<NodeId>,
    source: Option<NodeId>,
    open_path: Option<NodeId>,
    status: Option<NodeId>,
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
    /// Crates compiled so far by the running build.
    compiled: usize,
    build: Option<EditorBuild>,
    /// The editor that was built and should start (the window then closes).
    pub launch: Option<(PathBuf, PathBuf)>,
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
fn project_name(root: &Path) -> String {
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
            compiled: 0,
            build: None,
            launch: None,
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

    /// Whether an editor build is running.
    pub fn building(&self) -> bool {
        self.build.is_some()
    }

    fn save_list(&mut self) {
        if let Some(path) = &self.list_path
            && let Err(e) = self.recent.save(path)
        {
            self.status = format!("could not save the project list: {e}");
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
            kind: newproject::Starter::default(),
        })?;
        self.recent.touch(&made.root);
        self.selected = 0;
        self.save_list();
        self.status = format!("made {} in {}", made.name, made.root.display());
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
        if self.build.is_some() {
            return Err("an editor is already building".into());
        }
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
        self.save_list();
        self.log.clear();
        self.compiled = 0;
        self.status = format!(
            "building {}'s editor (the first build takes a few minutes)",
            project_name(&root)
        );
        self.generation += 1;
        Ok(())
    }

    /// Reads the build's progress.
    pub fn poll(&mut self) {
        let Some(build) = self.build.as_mut() else {
            return;
        };
        for event in build.poll() {
            match event {
                BuildEvent::Line(line) => {
                    if line.trim_start().starts_with("Compiling ") {
                        self.compiled += 1;
                        self.status = format!(
                            "building {}'s editor: {} crates compiled (the first build takes a few minutes)",
                            project_name(&build.root),
                            self.compiled
                        );
                    }
                    self.log.push(line);
                    let extra = self.log.len().saturating_sub(200);
                    self.log.drain(..extra);
                }
                BuildEvent::Built(exe) => {
                    self.status = "starting the editor".into();
                    self.launch = Some((exe, build.root.clone()));
                }
                BuildEvent::Failed(e) => self.status = e,
            }
        }
        if self.launch.is_some() || self.status.contains("fail") || self.status.contains("did not")
        {
            self.build = None;
            self.generation += 1;
        }
    }

    fn act(&mut self, action: ActionId) {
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
                    self.save_list();
                    self.status =
                        format!("removed {} from the list (its files stay)", root.display());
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
            _ => Ok(()),
        };
        if let Err(e) = result {
            self.status = e;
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
        self.launch.is_some()
    }

    /// Changes when the window should draw again.
    pub fn paint_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.generation.hash(&mut h);
        self.status.hash(&mut h);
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
        self.build_ui();
        self.built = Some(key);
        self.ui.layout(rect, 1.0, Edges::ZERO, measure);
        self.refresh_text();
    }

    fn build_ui(&mut self) {
        use StackDirection::{Horizontal, Vertical};
        let theme = crate::workbench::editor_theme();
        let r = theme.row_height.max(24.0);
        let mut ui = Ui::new(theme);
        let mut parts = Parts::default();
        let root = ui.add_root(
            panel(Vertical, 10.0, Edges::all(18.0)),
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        let add = |ui: &mut Ui, parent: NodeId, w: Widget, item: LayoutItem| {
            ui.add_child(parent, w, item).expect("launcher parent")
        };
        let head = add(
            &mut ui,
            root,
            panel(Horizontal, 10.0, Edges::ZERO),
            row(r + 6.0),
        );
        add(
            &mut ui,
            head,
            label("Quasar", TextStyle::Heading),
            LayoutItem::auto().with_align(quasar_ui::Align::Center),
        );
        add(
            &mut ui,
            head,
            label(
                &format!("{} · project launcher", env!("CARGO_PKG_VERSION")),
                TextStyle::Dim,
            ),
            LayoutItem::fill().with_align(quasar_ui::Align::Center),
        );
        let body = add(
            &mut ui,
            root,
            panel(Horizontal, 18.0, Edges::ZERO),
            LayoutItem::size(Length::Fill, Length::Fill),
        );
        // Recent projects and opening a folder.
        let left = add(
            &mut ui,
            body,
            panel(Vertical, 6.0, Edges::ZERO),
            LayoutItem::size(Length::Fill, Length::Fill),
        );
        add(
            &mut ui,
            left,
            label("Recent projects (double-click to open)", TextStyle::Body),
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
                    "  (missing)"
                };
                UiText::literal(format!("{}   {}{missing}", project_name(p), tilde(p)))
            })
            .collect();
        let empty = items.is_empty();
        let list = add(
            &mut ui,
            left,
            Widget::List {
                items: if empty {
                    vec![UiText::literal("No projects yet: make one on the right.")]
                } else {
                    items
                },
                selected: if empty { usize::MAX } else { self.selected },
                scroll: 0,
                action: None,
            },
            LayoutItem::size(Length::Fill, Length::Fill),
        );
        if !empty {
            parts.list = Some(list);
        }
        let buttons = add(&mut ui, left, panel(Horizontal, 6.0, Edges::ZERO), row(r));
        let open_button = add(
            &mut ui,
            buttons,
            button("Open", OPEN_SELECTED),
            sized(90.0, r),
        );
        if !empty {
            crate::workbench::accent_button(&mut ui, open_button);
        }
        add(
            &mut ui,
            buttons,
            button("Remove from list", REMOVE),
            sized(150.0, r),
        );
        add(
            &mut ui,
            left,
            label("Open a project folder", TextStyle::Dim),
            row(r),
        );
        let open = add(&mut ui, left, panel(Horizontal, 6.0, Edges::ZERO), row(r));
        parts.open_path = Some(add(
            &mut ui,
            open,
            input(&self.open_path, "~/games/mygame"),
            LayoutItem::size(Length::Fill, Length::Fixed(r)),
        ));
        add(
            &mut ui,
            open,
            button("Open folder", OPEN_FOLDER),
            sized(110.0, r),
        );
        // A new project.
        let right = add(
            &mut ui,
            body,
            panel(Vertical, 6.0, Edges::ZERO),
            LayoutItem::size(Length::Fixed(400.0), Length::Fill),
        );
        add(
            &mut ui,
            right,
            label("New project", TextStyle::Body),
            row(r),
        );
        add(
            &mut ui,
            right,
            label("Name (any title, e.g. Space Game)", TextStyle::Dim),
            row(r),
        );
        parts.name = Some(add(&mut ui, right, input(&self.name, "Space Game"), row(r)));
        add(
            &mut ui,
            right,
            label(
                "Folder (new or empty; ~/games/<name> when blank)",
                TextStyle::Dim,
            ),
            row(r),
        );
        parts.folder = Some(add(
            &mut ui,
            right,
            input(&self.folder, "~/games/space-game"),
            row(r),
        ));
        add(
            &mut ui,
            right,
            label(
                "Quasar: release tag, branch or local checkout",
                TextStyle::Dim,
            ),
            row(r),
        );
        parts.source = Some(add(
            &mut ui,
            right,
            input(&self.source, &format!("v{}", env!("CARGO_PKG_VERSION"))),
            row(r),
        ));
        parts.plan = Some(add(&mut ui, right, label("", TextStyle::Small), row(r)));
        let create = add(
            &mut ui,
            right,
            button("Create and open", CREATE),
            sized(160.0, r),
        );
        crate::workbench::accent_button(&mut ui, create);
        // Status and build output.
        let status_row = add(&mut ui, root, panel(Horizontal, 8.0, Edges::ZERO), row(r));
        parts.status = Some(add(
            &mut ui,
            status_row,
            label(&self.status, TextStyle::Body),
            LayoutItem::size(Length::Fill, Length::Fixed(r)),
        ));
        if self.build.is_some() {
            add(
                &mut ui,
                status_row,
                button("Cancel", CANCEL),
                sized(90.0, r),
            );
        }
        let log = add(
            &mut ui,
            root,
            panel(Vertical, 0.0, Edges::all(6.0)),
            LayoutItem::size(Length::Fill, Length::Fixed(LOG_LINES as f32 * 17.0 + 12.0)),
        );
        let _ = ui.set_colors(
            log,
            Some(quasar_ui::WidgetColors {
                background: Some(quasar_ui::Color::rgb(20, 22, 28)),
                ..Default::default()
            }),
        );
        for _ in 0..LOG_LINES {
            parts
                .log
                .push(add(&mut ui, log, label("", TextStyle::Small), row(17.0)));
        }
        if let Some(shared) = &self.clipboard {
            ui.set_clipboard(crate::code_panel::ui_clipboard(shared));
        }
        self.ui = ui;
        self.parts = parts;
    }
}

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
    }
}

pub use window::{run, screenshot};

mod window {
    use super::*;
    use quasar_app::{
        AppConfig, AppContext, Application, DesktopApplication, Flow, RenderPolicy, TimingConfig,
    };
    use quasar_frame::{CompletionPolicy, FrameSurface, Gpu};
    use quasar_input::{Binding, Bindings, Key};
    use quasar_render_2d::{Canvas, Color, DisplayOptions, LoadOp, RenderState2D, Textures};
    use quasar_ui::{ShapedTextMeasure, UiBindings, UiRenderer, from_frame_input};
    use quasar_window::{DesktopConfig, WindowConfig};
    use std::time::Duration;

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

    struct App {
        launcher: Launcher,
        measure: ShapedTextMeasure,
        text: Option<quasar_ui::TextRenderer>,
        gpu: Option<Gpu>,
        surface: Option<FrameSurface>,
        view: Option<View>,
        quit_after: Option<u64>,
        gate: (String, u64, u8),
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
            let input = from_frame_input(context.input, &UiBindings::default());
            let rect = Rect::new(0.0, 0.0, context.size.0 as f32, context.size.1 as f32);
            let done = self.launcher.update(
                &input,
                rect,
                &self.measure,
                context.timing.frame_elapsed.as_secs_f32(),
            );
            if done && let Some((exe, root)) = self.launcher.launch.take() {
                match newproject::launch_editor(&exe, &root, &[]) {
                    Ok(_) => return Ok(Flow::Exit),
                    Err(e) => self.launcher.status = e,
                }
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
                let ui = self.launcher.ui();
                surface
                    .render(gpu, CompletionPolicy::Poll, |gpu, target| {
                        view.ui
                            .prepare_text(&mut view.state, gpu, &mut view.textures, ui)?;
                        let mut canvas = Canvas::new(target.width, target.height)
                            .map_err(|e| quasar_frame::error(e.to_string()))?;
                        canvas.clear = Color([30, 33, 40, 255]);
                        view.ui.draw(&mut canvas, ui);
                        let prepared = view.state.prepare(
                            gpu,
                            &canvas,
                            &view.textures,
                            target,
                            DisplayOptions::default(),
                            LoadOp::Clear,
                        )?;
                        Ok(vec![prepared.commands])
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
                size: (1100, 700),
                minimum_size: (800, 520),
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
            .render(&gpu, |gpu, t| {
                view.ui
                    .prepare_text(&mut view.state, gpu, &mut view.textures, ui)?;
                let mut canvas = Canvas::new(t.width, t.height)
                    .map_err(|e| quasar_frame::error(e.to_string()))?;
                canvas.clear = Color([30, 33, 40, 255]);
                view.ui.draw(&mut canvas, ui);
                let prepared = view.state.prepare(
                    gpu,
                    &canvas,
                    &view.textures,
                    t,
                    DisplayOptions::default(),
                    LoadOp::Clear,
                )?;
                Ok(vec![prepared.commands])
            })
            .map_err(|e| e.to_string())?;
        let image =
            quasar_frame::Image::new(size.0, size.1, report.rgba).map_err(|e| e.to_string())?;
        image.write_png(path).map_err(|e| e.to_string())?;
        drop(view);
        target.release(&gpu).map_err(|e| e.to_string())?;
        gpu.wait().map_err(|e| e.to_string())
    }
}
