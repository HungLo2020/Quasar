//! The toolbar and the status bar.
use super::*;

/// The toolbar while it is filled, from left to right.
struct Tools<'a> {
    ui: &'a mut Ui,
    parts: &'a mut Parts,
    theme: Theme,
    bar: NodeId,
    /// How wide what is in it so far is.
    left: f32,
}

impl Tools<'_> {
    /// How wide a button is.
    fn wide(&self, text: &str) -> f32 {
        text.chars().count() as f32 * self.theme.font_size * 0.62 + 18.0
    }

    fn group(&mut self) -> NodeId {
        let g = add(
            self.ui,
            self.bar,
            hstack(2.0, Edges::all(2.0)),
            LayoutItem::size(Length::Auto, Length::Fill),
        );
        self.left += 12.0;
        let style = NodeStyle::filled(self.theme.panel).with_radius(5.0);
        let _ = self.ui.set_style(g, Some(style));
        g
    }

    /// A button without a frame of its own, called `name` ([`Workbench::part`]).
    fn plain(
        &mut self,
        group: NodeId,
        name: &str,
        text: &str,
        width: f32,
        command: Command,
    ) -> NodeId {
        let action = self.parts.command(command);
        let node = add(
            self.ui,
            group,
            button(text, action),
            LayoutItem::size(Length::Fixed(width), Length::Fill),
        );
        let style = NodeStyle::transparent().with_radius(4.0);
        let _ = self.ui.set_style(node, Some(style));
        self.parts.named.push((format!("button:{name}"), node));
        node
    }

    /// A button that shows whether it is `on`.
    fn toggle(&mut self, group: NodeId, name: &str, text: &str, on: bool, action: EditorAction) {
        let width = self.wide(text);
        self.left += width + 2.0;
        let node = self.plain(group, name, text, width, act(action));
        let theme = &self.theme;
        let colors = WidgetColors {
            background: Some(if on {
                theme.button_active
            } else {
                Color::TRANSPARENT
            }),
            text: Some(if on {
                theme.text
            } else {
                theme.dim_text.lerp(theme.text, 0.5)
            }),
            ..WidgetColors::default()
        };
        let _ = self.ui.set_colors(node, Some(colors));
    }

    /// The gizmo, the view and the tools of plugins.
    fn editing(&mut self, editor: &Editor) {
        let state = editor.state();
        let g = state.gizmo;
        let group = self.group();
        for (label, mode) in [
            ("Move", GizmoMode::Move),
            ("Rotate", GizmoMode::Rotate),
            ("Scale", GizmoMode::Scale),
        ] {
            let on = g.mode == mode;
            self.toggle(group, label, label, on, gizmo_mode(mode));
        }
        let group = self.group();
        for (label, space) in [("World", GizmoSpace::World), ("Local", GizmoSpace::Local)] {
            let set = EditorAction::GizmoSet {
                mode: None,
                space: Some(space),
                snap: None,
            };
            self.toggle(group, label, label, g.space == space, set);
        }
        let snap = EditorAction::GizmoSet {
            mode: None,
            space: None,
            snap: Some(!g.snap),
        };
        self.toggle(group, "Snap", "Snap", g.snap, snap);
        let group = self.group();
        for (label, mode) in [("2D", ViewMode::TwoD), ("3D", ViewMode::ThreeD)] {
            let on = state.camera.mode == mode;
            self.toggle(group, label, label, on, EditorAction::ViewMode { mode });
        }
        let tools = editor.plugins().tools.iter().filter(|tool| {
            let active = state.tool.as_ref() == Some(&tool.id);
            active || tool.useful.as_ref().is_none_or(|useful| useful(editor))
        });
        let tools: Vec<_> = tools.collect();
        if !tools.is_empty() {
            let group = self.group();
            let none = EditorAction::ToolSelect { tool: None };
            self.toggle(group, "Select", "Select", state.tool.is_none(), none);
            for tool in tools {
                let on = state.tool.as_deref() == Some(tool.id.as_str());
                let select = EditorAction::ToolSelect {
                    tool: Some(tool.id.clone()),
                };
                self.toggle(group, &tool.label, &tool.label, on, select);
            }
        }
    }

    /// The play controls stay in the middle of the window, or as near as
    /// there is room, also when more appears beside them.
    fn playing(&mut self, editor: &Editor, width: f32, row: f32) {
        let play = editor.state().play.mode;
        let mut labels = ["▶  Play", "❚❚  Pause", "▸❚  Step", "■  Stop"];
        let room =
            |t: &Self, labels: [&str; 4]| labels.map(|l| t.wide(l)).iter().sum::<f32>() + 10.0;
        // Pictures alone where the window is too narrow for the words.
        if self.left + room(self, labels) + self.wide("Commands") + 60.0 > width {
            labels = ["▶", "❚❚", "▸❚", "■"];
        }
        let controls = room(self, labels);
        let views_and_commands = self.wide("Game view") + self.wide("Scene view") + 140.0;
        let middle = (width - controls) * 0.5;
        let latest = width - controls - views_and_commands;
        let gap = middle.min(latest) - 16.0 - self.left;
        if gap > 0.0 {
            add(self.ui, self.bar, Widget::Spacer, fixed(gap, row));
        }
        let group = self.group();
        let (start, pause) = (play == PlayMode::Playing, play == PlayMode::Paused);
        for (name, text, on, action) in [
            (
                "Play",
                labels[0],
                start,
                EditorAction::Play { process: false },
            ),
            ("Pause", labels[1], pause, EditorAction::Pause {}),
            ("Step", labels[2], false, EditorAction::Step { ticks: 1 }),
            ("Stop", labels[3], false, EditorAction::Stop { keep: false }),
        ] {
            self.toggle(group, name, text, on, action);
        }
        if play == PlayMode::Stopped {
            for (name, node) in &self.parts.named {
                if matches!(name.as_str(), "button:Pause" | "button:Stop") {
                    let _ = self.ui.set_enabled(*node, false);
                }
            }
        }
    }

    /// The states of the running game and which view of it shows.
    fn played(&mut self, editor: &Editor, measure: &dyn TextMeasure) {
        let states = editor.play_states();
        if !states.is_empty() {
            let now: Vec<String> = states.iter().map(|s| s.now.join(" + ")).collect();
            let text = format!("State: {}  ▾", now.join(", "));
            let group = self.group();
            let font = self.theme.font_size;
            let width = measure.measure_style(&text, TextStyle::Body, font).x + 24.0;
            self.plain(group, "State", &text, width, Command::PlayStates);
        }
        let play = &editor.state().play;
        if play.mode != PlayMode::Stopped && !play.process {
            let group = self.group();
            for (label, view) in [
                ("Game view", PlayView::Game),
                ("Scene view", PlayView::Scene),
            ] {
                let on = play.view == view;
                self.toggle(group, label, label, on, EditorAction::PlayView { view });
            }
        }
    }

    /// The command palette, for everything else, at the right.
    fn commands(&mut self, width: f32, row: f32) {
        let space = LayoutItem::size(Length::Fill, Length::Fixed(row));
        add(self.ui, self.bar, Widget::Spacer, space);
        let group = self.group();
        // Without its keys where the window is too narrow for them.
        let text = if width < 1250.0 {
            "Commands"
        } else {
            "Commands  Ctrl+Shift+P"
        };
        let node = self.plain(group, "Commands", text, self.wide(text), Command::Palette);
        let colors = WidgetColors {
            background: Some(Color::TRANSPARENT),
            text: Some(self.theme.dim_text),
            ..WidgetColors::default()
        };
        let _ = self.ui.set_colors(node, Some(colors));
    }
}

impl Workbench {
    /// Segmented groups on the left, play controls in the middle.
    pub(super) fn build_toolbar(
        &self,
        ui: &mut Ui,
        root: NodeId,
        editor: &Editor,
        parts: &mut Parts,
        measure: &dyn TextMeasure,
    ) {
        let (rect, row) = (self.rect, self.theme.row_height);
        let tool_row = Rect::new(rect.x, rect.y + MENU_HEIGHT, rect.width, TOOLBAR_HEIGHT);
        let padding = Edges::new(6.0, 4.0, 6.0, 4.0);
        let bar = add(ui, root, hstack(10.0, padding), self.placed(tool_row));
        let _ = ui.set_style(bar, Some(NodeStyle::filled(self.theme.background)));
        let mut tools = Tools {
            ui,
            parts,
            theme: self.theme.clone(),
            bar,
            left: 0.0,
        };
        tools.editing(editor);
        tools.playing(editor, rect.width, row);
        tools.played(editor, measure);
        tools.commands(rect.width, row);
    }

    pub(super) fn build_status(&self, ui: &mut Ui, root: NodeId, parts: &mut Parts) {
        let rect = self.rect;
        let status_row = Rect::new(
            rect.x,
            rect.y + rect.height - STATUS_HEIGHT,
            rect.width,
            STATUS_HEIGHT,
        );
        let status_bar = add(
            ui,
            root,
            hstack(0.0, Edges::new(8.0, 0.0, 8.0, 0.0)),
            self.placed(status_row),
        );
        let _ = ui.set_style(
            status_bar,
            Some(NodeStyle::filled(
                self.theme.background.lerp(Color::BLACK, 0.18),
            )),
        );
        parts.status = Some(add(
            ui,
            status_bar,
            label(&self.status, TextStyle::Small),
            LayoutItem::fill(),
        ));
    }
}
