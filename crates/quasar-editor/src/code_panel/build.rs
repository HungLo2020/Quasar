//! The widgets of the panels.
use super::{CODE, CODE_KIND, CodePanels, Field, KeyFocus, SIDE_WIDTH, SideRow, TERMINAL, req};
use crate::code::view::CodeEditor;
use crate::code::workspace::{CodeWorkspace, SidePane};
use crate::{ActionRequest, Editor};
use quasar_lsp::Severity;
use quasar_ui::{
    ActionId, Edges, LayoutItem, Length, NodeId, PanelLayout, StackDirection, TextStyle, Ui,
    UiText, Vec2, Widget, WidgetColors,
};
use serde_json::{Value, json};

fn add(ui: &mut Ui, parent: NodeId, widget: Widget, item: LayoutItem) -> NodeId {
    ui.add_child(parent, widget, item).expect("parent exists")
}

fn hstack(gap: f32) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Horizontal,
            gap,
        },
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    }
}

fn vstack(gap: f32, padding: Edges) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap,
        },
        padding,
        clip: true,
        scrollable: false,
    }
}

fn button(text: &str, action: ActionId) -> Widget {
    Widget::Button {
        text: UiText::literal(text),
        action: Some(action),
    }
}

fn text_input(text: &str, placeholder: &str) -> Widget {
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

fn w(text: &str) -> f32 {
    text.chars().count() as f32 * 8.0 + 18.0
}

/// A `code.find` with what the find bar of `f` is set to, and `more`.
pub(super) fn find_request(ws: &CodeWorkspace, f: &CodeEditor, more: Value) -> ActionRequest {
    let search = &f.find.search;
    let mut args = json!({
        "path": ws.relative(&f.path),
        "query": search.query,
        "case_sensitive": search.case_sensitive,
        "whole_word": search.whole_word,
        "regex": search.regex,
    });
    if let (Some(args), Value::Object(more)) = (args.as_object_mut(), more) {
        args.extend(more);
    }
    req("code.find", args)
}

impl CodePanels {
    /// Builds a panel's widgets into `content`. `cmd` turns an action
    /// request into a button action.
    pub fn build(
        &mut self,
        ui: &mut Ui,
        content: NodeId,
        panel: &str,
        editor: &Editor,
        cmd: &mut dyn FnMut(ActionRequest) -> ActionId,
        row: f32,
    ) {
        match panel {
            CODE => self.build_code(ui, content, editor, cmd, row),
            TERMINAL => self.build_terminal(ui, content, editor, cmd, row),
            _ => {}
        }
    }

    /// Puts the keyboard where these panels want it, once the rebuilt
    /// widgets have taken over what the old ones were doing.
    pub fn place_focus(&mut self, ui: &mut Ui) {
        // Kept until the panel with the field is on screen.
        if let Some(field) = self.want_field
            && let Some((node, _)) = self.parts.fields.iter().find(|(_, f)| *f == field)
        {
            self.want_field = None;
            self.focus = KeyFocus::None;
            ui.focus(Some(*node));
        } else if ui.focused_text().is_some() {
            // Someone types in a field.
        } else if self.focus == KeyFocus::Code
            && let Some(n) = self.parts.code
        {
            ui.focus(Some(n));
        } else if self.focus == KeyFocus::Terminal
            && let Some(n) = self.parts.term
        {
            ui.focus(Some(n));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn field(
        &mut self,
        ui: &mut Ui,
        parent: NodeId,
        text: &str,
        placeholder: &str,
        width: Length,
        field: Field,
        row: f32,
    ) -> NodeId {
        let n = ui
            .add_child(
                parent,
                text_input(text, placeholder),
                LayoutItem::size(width, Length::Fixed(row)),
            )
            .expect("parent exists");
        // A stable key: the panels are rebuilt often, and the keyboard and
        // the caret stay in the field.
        let _ = ui.set_key(n, Some(format!("code:{field:?}")));
        self.parts.fields.push((n, field));
        n
    }

    fn build_code(
        &mut self,
        ui: &mut Ui,
        content: NodeId,
        editor: &Editor,
        cmd: &mut dyn FnMut(ActionRequest) -> ActionId,
        row: f32,
    ) {
        let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
        let Some(ws) = editor.extension::<CodeWorkspace>() else {
            add(
                ui,
                content,
                Widget::Label {
                    text: UiText::literal("Code editor starting..."),
                    style: TextStyle::Dim,
                    wrap: Default::default(),
                    max_width: None,
                },
                line,
            );
            return;
        };
        let theme = ui.theme().clone();
        // Tabs and tools.
        let bar = add(ui, content, hstack(2.0), line);
        for (i, f) in ws.files.iter().enumerate() {
            let name = f
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let label = if f.is_dirty() {
                format!("{name} ●")
            } else {
                name
            };
            let a = cmd(req("code.panel", json!({"activate": i})));
            let b = add(
                ui,
                bar,
                button(&label, a),
                LayoutItem::size(Length::Fixed(w(&label)), Length::Fixed(row)),
            );
            if ws.active == Some(i) {
                let _ = ui.set_colors(
                    b,
                    Some(WidgetColors {
                        background: Some(theme.button_active),
                        ..WidgetColors::default()
                    }),
                );
            }
            let x = cmd(req("code.close", json!({"path": ws.relative(&f.path)})));
            add(
                ui,
                bar,
                button("×", x),
                LayoutItem::size(Length::Fixed(18.0), Length::Fixed(row)),
            );
        }
        add(
            ui,
            bar,
            Widget::Spacer,
            LayoutItem::size(Length::Fill, Length::Fixed(row)),
        );
        let (errors, warnings) = ws.error_count();
        let problems = format!("Problems {errors}/{warnings}");
        // Another program changed the file under unsaved edits.
        let choices = [
            ("Keep mine", req("code.save", json!({"force": true}))),
            ("Take the file's", req("code.reload", json!({}))),
        ];
        let conflict = ws.active_file().is_some_and(|f| f.conflict());
        for (text, request) in [
            (
                "Files",
                req(
                    "code.panel",
                    json!({"side": if ws.side == SidePane::Files { "hidden" } else { "files" }}),
                ),
            ),
            (
                "Search",
                req(
                    "code.panel",
                    json!({"side": if ws.side == SidePane::Search { "hidden" } else { "search" }}),
                ),
            ),
            (
                problems.as_str(),
                req(
                    "code.panel",
                    json!({"side": if ws.side == SidePane::Problems { "hidden" } else { "problems" }}),
                ),
            ),
            ("Check", req("build.check", json!({}))),
            ("Format", req("code.format", json!({}))),
            ("Save", req("code.save", json!({}))),
        ]
        .into_iter()
        .chain(choices.into_iter().filter(|_| conflict))
        {
            let a = cmd(request);
            let b = add(
                ui,
                bar,
                button(text, a),
                LayoutItem::size(Length::Fixed(w(text)), Length::Fixed(row)),
            );
            let on = matches!(
                (text, ws.side),
                ("Files", SidePane::Files) | ("Search", SidePane::Search)
            ) || text.starts_with("Problems") && ws.side == SidePane::Problems
                || text == "Check" && ws.build.is_some();
            if on {
                let _ = ui.set_colors(
                    b,
                    Some(WidgetColors {
                        background: Some(theme.button_active),
                        ..WidgetColors::default()
                    }),
                );
            }
        }
        // Side list and code area.
        let body = add(ui, content, hstack(3.0), LayoutItem::fill());
        if ws.side != SidePane::Hidden {
            // Search hits and problems are long lines: give them more room.
            let total = self.code_rect.map_or(900.0, |r| r.width) + self.side_width;
            let width = match ws.side {
                SidePane::Problems | SidePane::Search => (total * 0.42).clamp(SIDE_WIDTH, 620.0),
                _ => SIDE_WIDTH,
            };
            self.side_width = width + 3.0;
            let side = add(
                ui,
                body,
                vstack(3.0, Edges::ZERO),
                LayoutItem::size(Length::Fixed(width), Length::Fill),
            );
            let mut items = Vec::new();
            match ws.side {
                SidePane::Files => {
                    let filter = self.filter.clone();
                    self.field(
                        ui,
                        side,
                        &filter,
                        "go to file (Ctrl+P)",
                        Length::Fill,
                        Field::Filter,
                        row,
                    );
                    if filter.is_empty() {
                        for (path, depth, dir, open) in ws.tree() {
                            let name = path.rsplit('/').next().unwrap_or(&path).to_owned();
                            let icon = match (dir, open) {
                                (true, true) => "▾ ",
                                (true, false) => "▸ ",
                                _ => "  ",
                            };
                            items.push(UiText::literal(format!(
                                "{}{icon}{name}",
                                "  ".repeat(depth)
                            )));
                            self.parts.rows.push(if dir {
                                SideRow::Folder(path)
                            } else {
                                SideRow::File(path)
                            });
                        }
                    } else {
                        let mut scored: Vec<(i64, String)> = ws
                            .all_files()
                            .into_iter()
                            .filter_map(|p| {
                                crate::code::workspace::fuzzy(
                                    &p.to_lowercase(),
                                    &filter.to_lowercase(),
                                )
                                .map(|s| (s, p))
                            })
                            .collect();
                        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                        for (_, p) in scored.into_iter().take(200) {
                            items.push(UiText::literal(p.clone()));
                            self.parts.rows.push(SideRow::File(p));
                        }
                    }
                }
                SidePane::Search => {
                    let q = ws.search.clone();
                    self.field(
                        ui,
                        side,
                        &q,
                        "search the project",
                        Length::Fill,
                        Field::Search,
                        row,
                    );
                    for hit in &ws.search_hits {
                        items.push(UiText::literal(format!(
                            "{}:{}  {}",
                            hit.path,
                            hit.line + 1,
                            hit.text
                        )));
                        self.parts.rows.push(SideRow::Hit {
                            path: hit.path.clone(),
                            line: hit.line,
                            col: hit.col,
                        });
                    }
                }
                SidePane::Problems => {
                    let status = if ws.build_status.is_empty() {
                        match ws.error_count() {
                            (0, 0) => "No problems. Check looks for them".to_owned(),
                            (e, w) => format!("{}, {}", count(e, "error"), count(w, "warning")),
                        }
                    } else {
                        ws.build_status.clone()
                    };
                    add(
                        ui,
                        side,
                        Widget::Label {
                            text: UiText::literal(status),
                            style: TextStyle::Small,
                            wrap: Default::default(),
                            max_width: None,
                        },
                        line,
                    );
                    for p in &ws.problems {
                        let mark = match p.diagnostic.severity {
                            Severity::Error => "✗",
                            Severity::Warning => "⚠",
                            _ => "·",
                        };
                        let first = p.diagnostic.message.lines().next().unwrap_or("");
                        let file = ws.relative(&p.path);
                        let file = file.rsplit('/').next().unwrap_or(&file).to_owned();
                        items.push(UiText::literal(format!(
                            "{mark} {file}:{}  {first}",
                            p.diagnostic.start.line + 1
                        )));
                        self.parts.rows.push(SideRow::Problem {
                            path: p.path.clone(),
                            line: p.diagnostic.start.line,
                            col: p.diagnostic.start.col,
                        });
                    }
                }
                SidePane::Hidden => {}
            }
            let n = items.len();
            self.parts.side = Some(add(
                ui,
                side,
                Widget::List {
                    items,
                    selected: n,
                    scroll: 0,
                    action: None,
                },
                LayoutItem::fill(),
            ));
        }
        if ws.side == SidePane::Hidden {
            self.side_width = 0.0;
        }
        let main = add(ui, body, vstack(2.0, Edges::ZERO), LayoutItem::fill());
        self.parts.code = Some(add(
            ui,
            main,
            Widget::Custom {
                kind: CODE_KIND,
                size: Vec2::new(64.0, 64.0),
                focusable: true,
            },
            LayoutItem::fill(),
        ));
        // Find, go to line and rename bars.
        if let Some(f) = ws.active_file() {
            if ws.find_open {
                self.find_bar(ui, main, ws, f, cmd, row);
            }
            if ws.goto_open {
                let bar = add(ui, main, hstack(3.0), line);
                self.field(
                    ui,
                    bar,
                    "",
                    "go to line",
                    Length::Fixed(160.0),
                    Field::GoTo,
                    row,
                );
            }
            if self.rename_open {
                let bar = add(ui, main, hstack(3.0), line);
                let word = quasar_document::word_at(f.document(), f.primary().head);
                let current = f.document().slice(word);
                self.field(
                    ui,
                    bar,
                    &current,
                    "new name",
                    Length::Fixed(220.0),
                    Field::Rename,
                    row,
                );
                add(
                    ui,
                    bar,
                    Widget::Label {
                        text: UiText::literal("Enter renames everywhere"),
                        style: TextStyle::Small,
                        wrap: Default::default(),
                        max_width: None,
                    },
                    LayoutItem::size(Length::Fill, Length::Fixed(row)),
                );
            }
        }
    }

    fn find_bar(
        &mut self,
        ui: &mut Ui,
        main: NodeId,
        ws: &CodeWorkspace,
        f: &CodeEditor,
        cmd: &mut dyn FnMut(ActionRequest) -> ActionId,
        row: f32,
    ) {
        let bar = add(
            ui,
            main,
            hstack(3.0),
            LayoutItem::size(Length::Fill, Length::Fixed(row)),
        );
        let q = f.find.search.query.clone();
        self.field(ui, bar, &q, "find", Length::Fixed(220.0), Field::Find, row);
        let n = f.find_matches().map_or(0, |m| m.len());
        let count = format!("{n} found");
        add(
            ui,
            bar,
            Widget::Label {
                text: UiText::literal(count.clone()),
                style: TextStyle::Small,
                wrap: Default::default(),
                max_width: None,
            },
            LayoutItem::size(Length::Fixed(w(&count)), Length::Fixed(row)),
        );
        for (text, request) in [
            ("▲", find_request(ws, f, json!({"backward": true}))),
            ("▼", find_request(ws, f, json!({}))),
        ] {
            let a = cmd(request);
            add(
                ui,
                bar,
                button(text, a),
                LayoutItem::size(Length::Fixed(24.0), Length::Fixed(row)),
            );
        }
        if f.replacing {
            let r = f.find.replace.clone();
            self.field(
                ui,
                bar,
                &r,
                "replace",
                Length::Fixed(180.0),
                Field::Replace,
                row,
            );
            for (text, all) in [("Replace", false), ("All", true)] {
                let more = json!({"replace": r, "all": all});
                let a = cmd(find_request(ws, f, more));
                add(
                    ui,
                    bar,
                    button(text, a),
                    LayoutItem::size(Length::Fixed(w(text)), Length::Fixed(row)),
                );
            }
        }
        let a = cmd(req("code.panel", json!({"find": false})));
        add(
            ui,
            bar,
            Widget::Spacer,
            LayoutItem::size(Length::Fill, Length::Fixed(row)),
        );
        add(
            ui,
            bar,
            button("×", a),
            LayoutItem::size(Length::Fixed(22.0), Length::Fixed(row)),
        );
    }

    #[allow(unused_variables)]
    fn build_terminal(
        &mut self,
        ui: &mut Ui,
        content: NodeId,
        editor: &Editor,
        cmd: &mut dyn FnMut(ActionRequest) -> ActionId,
        row: f32,
    ) {
        let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
        #[cfg(not(feature = "terminal"))]
        {
            add(
                ui,
                content,
                Widget::Label {
                    text: UiText::literal("This editor was built without the terminal feature."),
                    style: TextStyle::Dim,
                    wrap: Default::default(),
                    max_width: None,
                },
                line,
            );
        }
        #[cfg(feature = "terminal")]
        {
            let theme = ui.theme().clone();
            let bar = add(ui, content, hstack(2.0), line);
            if let Some(terms) = editor.extension::<crate::terminal::Terminals>() {
                for (i, t) in terms.list.iter().enumerate() {
                    let mut title = t.title();
                    if title.chars().count() > 28 {
                        let tail: Vec<char> = title.chars().rev().take(27).collect();
                        title = format!("…{}", tail.into_iter().rev().collect::<String>());
                    }
                    let mut label = format!("{}: {title}", i + 1);
                    if t.exit_code().is_some() {
                        label.push_str(" (exited)");
                    }
                    let a = cmd(req("terminal.select", json!({"id": i})));
                    let b = add(
                        ui,
                        bar,
                        button(&label, a),
                        LayoutItem::size(Length::Fixed(w(&label)), Length::Fixed(row)),
                    );
                    if terms.active == i {
                        let _ = ui.set_colors(
                            b,
                            Some(WidgetColors {
                                background: Some(theme.button_active),
                                ..WidgetColors::default()
                            }),
                        );
                    }
                    let x = cmd(req("terminal.close", json!({"id": i})));
                    add(
                        ui,
                        bar,
                        button("×", x),
                        LayoutItem::size(Length::Fixed(18.0), Length::Fixed(row)),
                    );
                }
            }
            let a = cmd(req("terminal.new", json!({})));
            add(
                ui,
                bar,
                button("+ Terminal", a),
                LayoutItem::size(Length::Fixed(w("+ Terminal")), Length::Fixed(row)),
            );
            add(
                ui,
                bar,
                Widget::Spacer,
                LayoutItem::size(Length::Fill, Length::Fixed(row)),
            );
            self.parts.term = Some(add(
                ui,
                content,
                Widget::Custom {
                    kind: super::TERM_KIND,
                    size: Vec2::new(64.0, 64.0),
                    focusable: true,
                },
                LayoutItem::fill(),
            ));
        }
    }
}

/// "1 error", "2 errors".
pub(super) fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}
