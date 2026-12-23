//! Panels in windows of their own.
use super::*;

/// Size of a floating panel window when its panel's size is unknown.
const FLOAT_SIZE: (f32, f32) = (480.0, 600.0);

/// One floating panel window's UI: the workbench swaps it in while it
/// updates that window, so panels build and behave as in the main window.
pub(super) struct FloatSurface {
    pub(super) id: u32,
    pub(super) ui: Ui,
    pub(super) parts: Parts,
    pub(super) code: crate::code_panel::CodeSurface,
    /// The window's own dock, holding the float's panels.
    pub(super) dock: DockArea,
    pub(super) rect: Rect,
    pub(super) scale: f32,
    pub(super) built: Option<BuildKey>,
    pub(super) last_pointer: Option<Vec2>,
    pub(super) drag: Option<Drag>,
    pub(super) tree_scroll: usize,
    /// The window's place on the screen.
    pub(super) origin: Option<Vec2>,
}

impl FloatSurface {
    fn new(float: &quasar_ui::dock::DockFloat, theme: &Theme) -> Self {
        let mut dock = DockArea::new(float.layout());
        dock.tear_off = true;
        Self {
            id: float.id,
            ui: Ui::new(theme.clone()),
            parts: Parts::default(),
            code: Default::default(),
            dock,
            rect: Rect::new(0.0, 0.0, 480.0, 600.0),
            scale: 1.0,
            built: None,
            last_pointer: None,
            drag: None,
            tree_scroll: 0,
            origin: None,
        }
    }
}

/// A floating panel window the host should show.
#[derive(Clone, Debug, PartialEq)]
pub struct FloatWindow {
    pub id: u32,
    /// The window title: its panels' names.
    pub title: String,
    /// `[x, y, width, height]` on the screen, once known.
    pub rect: Option<[f32; 4]>,
}

impl Workbench {
    /// The floating panel windows the host should show.
    pub fn float_windows(&self) -> Vec<FloatWindow> {
        self.dock
            .floating()
            .iter()
            .map(|f| FloatWindow {
                id: f.id,
                title: f.panels().join(", "),
                rect: f.rect,
            })
            .collect()
    }

    /// A floating window's UI, for painting.
    pub fn float_ui(&self, id: u32) -> Option<&Ui> {
        self.floats.iter().find(|f| f.id == id).map(|f| &f.ui)
    }

    /// The code editor and terminal text areas in a floating window's UI.
    pub fn float_code_nodes(&self, id: u32) -> (Option<NodeId>, Option<NodeId>) {
        self.floats
            .iter()
            .find(|f| f.id == id)
            .map_or((None, None), |f| {
                crate::code_panel::CodePanels::surface_nodes(&f.code)
            })
    }

    /// The pointer shape for a floating window.
    pub fn float_cursor(&self, id: u32) -> CursorHint {
        let Some(f) = self.floats.iter().find(|f| f.id == id) else {
            return CursorHint::Default;
        };
        let dock = f.dock.cursor();
        if dock != CursorHint::Default {
            return dock;
        }
        let Some(p) = f.last_pointer else {
            return CursorHint::Default;
        };
        let (code, term) = crate::code_panel::CodePanels::surface_nodes(&f.code);
        let over = |node: Option<NodeId>| {
            node.and_then(|n| f.ui.layout_entries().iter().find(|e| e.id == n))
                .is_some_and(|e| e.rect.contains(p))
        };
        if over(code) || over(term) {
            return CursorHint::Text;
        }
        f.ui.cursor_at(Some(p))
    }

    /// Records where the host shows floating window `id` (`[x, y, width,
    /// height]` on the screen). Saved with the layout's next change.
    pub fn set_float_rect(&mut self, id: u32, rect: [f32; 4]) {
        self.dock.set_float_rect(id, rect);
    }

    /// Moves `panel` into a floating window of its own (at `rect` on the
    /// screen, or where the host likes). The Viewport stays.
    pub fn float_panel(
        &mut self,
        editor: &mut Editor,
        panel: &str,
        rect: Option<[f32; 4]>,
    ) -> bool {
        if self.dock.float(panel, rect).is_some() {
            self.commit_layout(editor);
            true
        } else {
            false
        }
    }

    /// Puts floating window `id`'s panels back in the main window, where
    /// they were (the person closed the window, or chose to dock them).
    pub fn dock_float(&mut self, editor: &mut Editor, id: u32) -> Vec<String> {
        let panels = self.dock.dock_back(id);
        if !panels.is_empty() {
            self.commit_layout(editor);
            self.status = format!("{} back in the main window", panels.join(", "));
        }
        panels
    }

    /// Makes a surface for each float in the layout (and drops surfaces
    /// of floats that went), and keeps each float window's dock in step
    /// with the layout.
    pub(super) fn sync_floats(&mut self) {
        if self.current_float.is_some() {
            return;
        }
        let floating = self.dock.floating().to_vec();
        self.floats
            .retain(|s| floating.iter().any(|f| f.id == s.id));
        for f in &floating {
            match self.floats.iter_mut().find(|s| s.id == f.id) {
                Some(surface) => {
                    if surface.dock.layout().root != f.root {
                        surface.dock.set_layout(f.layout());
                        surface.built = None;
                    }
                }
                None => self.floats.push(FloatSurface::new(f, &self.theme)),
            }
        }
    }

    /// Swaps float `i`'s surface with the main window's (twice restores).
    fn swap_surface(&mut self, i: usize) {
        let f = &mut self.floats[i];
        std::mem::swap(&mut self.ui, &mut f.ui);
        std::mem::swap(&mut self.parts, &mut f.parts);
        self.code.swap_surface(&mut f.code);
        std::mem::swap(&mut self.dock, &mut f.dock);
        std::mem::swap(&mut self.rect, &mut f.rect);
        std::mem::swap(&mut self.scale, &mut f.scale);
        std::mem::swap(&mut self.built, &mut f.built);
        std::mem::swap(&mut self.last_pointer, &mut f.last_pointer);
        std::mem::swap(&mut self.drag, &mut f.drag);
        std::mem::swap(&mut self.tree_scroll, &mut f.tree_scroll);
        self.current_float = match self.current_float {
            Some(_) => None,
            None => Some(f.id),
        };
    }

    /// Runs one frame of floating window `id`: its input, at `rect` (its
    /// size, from 0,0) and `origin` (its place on the screen).
    #[allow(clippy::too_many_arguments)]
    pub fn update_float(
        &mut self,
        editor: &mut Editor,
        id: u32,
        input: &UiInput,
        rect: Rect,
        scale: f32,
        measure: &dyn TextMeasure,
        dt: f32,
        origin: Option<Vec2>,
    ) -> WorkbenchOutput {
        self.sync_layout(editor);
        self.sync_floats();
        let Some(i) = self.floats.iter().position(|f| f.id == id) else {
            return WorkbenchOutput::default();
        };
        self.floats[i].origin = origin;
        self.in_float(editor, id, |bench, editor| {
            if bench.rect != rect || bench.scale != scale {
                bench.built = None;
            }
            bench.rect = rect;
            bench.scale = scale;
            bench.frame(editor, input, measure, dt);
            bench.ensure_built(editor, measure);
        });
        std::mem::take(&mut self.out)
    }

    /// Runs `f` with floating window `id`'s surface in place of the main
    /// window's; `None` when there is no such window.
    pub(super) fn in_float<T>(
        &mut self,
        editor: &mut Editor,
        id: u32,
        f: impl FnOnce(&mut Self, &mut Editor) -> T,
    ) -> Option<T> {
        let i = self.floats.iter().position(|f| f.id == id)?;
        self.swap_surface(i);
        let out = f(self, editor);
        self.swap_surface(i);
        self.after_float(editor, i);
        Some(out)
    }

    /// Applies what a float's update asked of the main layout.
    fn after_float(&mut self, editor: &mut Editor, i: usize) {
        let id = self.floats[i].id;
        let mut changed = false;
        if std::mem::take(&mut self.float_dirty) {
            let root = self.floats[i].dock.layout().root.clone();
            changed |= self.dock.set_float_root(id, root);
        }
        for panel in std::mem::take(&mut self.pending_show) {
            changed |= self.dock.show(&panel);
        }
        if let Some((panel, at)) = self.pending_tear.take() {
            let origin = self.floats.get(i).and_then(|f| f.origin);
            if self.tear_from_float(id, &panel, at, origin) {
                changed = true;
                self.status = if self.dock.layout().in_tree(&panel) {
                    format!("{panel} is back in the main window")
                } else {
                    format!("{panel} floats in its own window")
                };
            }
        }
        if changed {
            self.commit_layout(editor);
        }
        self.sync_floats();
    }

    /// A tab dragged out of float `id` and let go at `at` (in that
    /// window): over the main window it docks where it was let go; else
    /// it gets a window of its own (unless it is alone in its float).
    fn tear_from_float(&mut self, id: u32, panel: &str, at: Vec2, origin: Option<Vec2>) -> bool {
        let Some(origin) = origin else {
            return false;
        };
        let screen = Vec2::new(origin.x + at.x, origin.y + at.y);
        if let Some(main) = self.screen
            && main.contains(screen)
        {
            let local = Vec2::new(
                screen.x - main.x + self.rect.x,
                screen.y - main.y + self.rect.y,
            );
            return self.dock.drop_panel_at(panel, local) || self.dock.unfloat_panel(panel);
        }
        let alone = self
            .dock
            .floating()
            .iter()
            .find(|f| f.id == id)
            .is_some_and(|f| f.panels().len() == 1);
        if alone {
            return false;
        }
        let size = self
            .dock
            .floating()
            .iter()
            .find(|f| f.id == id)
            .and_then(|f| f.rect)
            .map_or(FLOAT_SIZE, |r| (r[2], r[3]));
        self.dock
            .float(
                panel,
                Some([screen.x - 40.0, screen.y - 12.0, size.0, size.1]),
            )
            .is_some()
    }

    /// A tab torn out of the main window at `at`: it floats there, at its
    /// size in the dock.
    pub(super) fn tear_from_main(&mut self, editor: &mut Editor, panel: &str, at: Vec2) {
        let size = self.dock.frame().stack_of(panel).map_or(FLOAT_SIZE, |s| {
            (s.rect.width.max(320.0), s.rect.height.max(240.0))
        });
        let rect = self.screen.map(|main| {
            [
                main.x + at.x - self.rect.x - 40.0,
                main.y + at.y - self.rect.y - 12.0,
                size.0,
                size.1,
            ]
        });
        if self.float_panel(editor, panel, rect) {
            self.status = format!(
                "{panel} floats in its own window: drag its tab back or close the window to dock it"
            );
        }
    }

    /// Gives the panel that was used last a window of its own.
    pub(super) fn float_panel_in_use(&mut self, editor: &mut Editor) {
        let panel = self
            .last_panel
            .clone()
            .filter(|p| p != VIEWPORT && self.dock.layout().in_tree(p))
            .or_else(|| {
                self.dock
                    .frame()
                    .stacks
                    .iter()
                    .filter_map(|s| s.active.clone())
                    .find(|p| p != VIEWPORT)
            });
        match panel {
            Some(panel) => {
                let size = self
                    .dock
                    .frame()
                    .stack_of(&panel)
                    .map_or(FLOAT_SIZE, |s| (s.rect.width, s.rect.height));
                let rect = self
                    .screen
                    .map(|m| [m.x + (m.width - size.0) / 2.0, m.y + 80.0, size.0, size.1]);
                self.float_panel(editor, &panel, rect);
            }
            None => self.status = "no panel to float".into(),
        }
    }
}
