//! What the panels do with widget events, the pointer and keys.
use super::build::find_request;
use super::{CodePanels, Field, KeyFocus, SideRow, req};
use crate::code::view::ViewCommand;
use crate::code::workspace::{SidePane, workspace};
use crate::keys::KeyPress;
use crate::{ActionRequest, Editor};
use quasar_document::{Motion, Pos, TextCommand};
use quasar_lsp::Severity;
use quasar_ui::{NodeId, Ui, UiEvent, UiValue, Vec2};
use serde_json::json;
use std::time::{Duration, Instant};

impl CodePanels {
    /// Handles a widget event of the panels. Returns whether it was theirs.
    /// `perform` runs an action request as the workbench does.
    pub fn handle(
        &mut self,
        editor: &mut Editor,
        event: &UiEvent,
        perform: &mut dyn FnMut(&mut Editor, ActionRequest),
    ) -> bool {
        let field = |id: &NodeId| {
            self.parts
                .fields
                .iter()
                .find(|(n, _)| n == id)
                .map(|(_, f)| *f)
        };
        match event {
            UiEvent::Changed {
                id,
                value: UiValue::UInt(row),
            } if Some(*id) == self.parts.side => {
                let Some(r) = self.parts.rows.get(*row as usize).cloned() else {
                    return true;
                };
                match r {
                    SideRow::Folder(p) => {
                        perform(editor, req("code.panel", json!({"toggle_folder": p})))
                    }
                    SideRow::File(p) => {
                        perform(editor, req("code.open", json!({"path": p})));
                        self.focus = KeyFocus::Code;
                    }
                    SideRow::Hit { path, line, col } => {
                        perform(
                            editor,
                            req(
                                "code.open",
                                json!({"path": path, "line": line + 1, "col": col + 1}),
                            ),
                        );
                        self.focus = KeyFocus::Code;
                    }
                    SideRow::Problem { path, line, col } => {
                        let rel = workspace(editor).relative(&path);
                        perform(
                            editor,
                            req(
                                "code.open",
                                json!({"path": rel, "line": line + 1, "col": col + 1}),
                            ),
                        );
                        self.focus = KeyFocus::Code;
                    }
                }
                true
            }
            UiEvent::TextChanged { id, text } => match field(id) {
                Some(Field::Find) => {
                    let ws = workspace(editor);
                    if let Some(f) = ws.active_file_mut() {
                        f.find.search.query = text.clone();
                        f.find_here();
                    }
                    ws.touch();
                    true
                }
                Some(Field::Replace) => {
                    if let Some(f) = workspace(editor).active_file_mut() {
                        f.find.replace = text.clone();
                    }
                    true
                }
                Some(Field::Filter) => {
                    self.filter = text.clone();
                    self.want_field = Some(Field::Filter);
                    true
                }
                Some(_) => true,
                None => false,
            },
            UiEvent::Submitted { id, text } => match field(id) {
                Some(Field::Find) => {
                    let ws = workspace(editor);
                    if let Some(f) = ws.active_file() {
                        let request = find_request(ws, f, json!({"query": text}));
                        perform(editor, request);
                    }
                    self.want_field = Some(Field::Find);
                    true
                }
                Some(Field::Replace) => {
                    let ws = workspace(editor);
                    if let Some(f) = ws.active_file() {
                        let request = find_request(ws, f, json!({"replace": text}));
                        perform(editor, request);
                    }
                    self.want_field = Some(Field::Replace);
                    true
                }
                Some(Field::GoTo) => {
                    if let Ok(n) = text.trim().parse::<usize>() {
                        let ws = workspace(editor);
                        if let Some(i) = ws.active {
                            ws.edit(i, TextCommand::GoToLine { line: n });
                        }
                        ws.goto_open = false;
                        ws.touch();
                    }
                    self.focus = KeyFocus::Code;
                    true
                }
                Some(Field::Search) => {
                    perform(editor, req("code.search", json!({"query": text})));
                    self.want_field = Some(Field::Search);
                    true
                }
                Some(Field::Filter) => {
                    let mut scored: Vec<(i64, String)> = workspace(editor)
                        .all_files()
                        .into_iter()
                        .filter_map(|p| {
                            crate::code::workspace::fuzzy(&p.to_lowercase(), &text.to_lowercase())
                                .map(|s| (s, p))
                        })
                        .collect();
                    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
                    if let Some((_, p)) = scored.into_iter().next() {
                        perform(editor, req("code.open", json!({"path": p})));
                        self.filter.clear();
                        self.focus = KeyFocus::Code;
                    }
                    true
                }
                Some(Field::Rename) => {
                    self.rename_open = false;
                    perform(editor, req("code.rename", json!({"name": text})));
                    self.focus = KeyFocus::Code;
                    true
                }
                None => false,
            },
            UiEvent::PointerPressed { id, .. } => {
                // A press anywhere else takes the keyboard away.
                if Some(*id) == self.parts.code {
                    self.focus = KeyFocus::Code;
                } else if Some(*id) == self.parts.term {
                    self.focus = KeyFocus::Terminal;
                } else {
                    self.focus = KeyFocus::None;
                }
                false
            }
            _ => false,
        }
    }

    /// Takes the keyboard when the pointer pressed outside the text areas
    /// (on widgets that do not report presses).
    pub fn pointer_pressed_at(&mut self, p: Vec2) {
        let inside = |r: Option<quasar_ui::Rect>| r.is_some_and(|r| r.contains(p));
        self.focus = if inside(self.code_rect) {
            KeyFocus::Code
        } else if inside(self.term_rect) {
            KeyFocus::Terminal
        } else {
            KeyFocus::None
        };
    }

    /// Pointer input in the text areas (from the frame's events).
    pub fn pointer(&mut self, editor: &mut Editor, ui: &Ui, events: &[UiEvent]) {
        #[cfg(feature = "terminal")]
        use quasar_terminal::{Pointer, PointerKind};
        use quasar_ui::viewport::{ViewportEvent, viewport_events};
        if let Some(node) = self.parts.code {
            for e in events {
                // A screen reader moved the cursor.
                if let UiEvent::TextSelected { id, anchor, focus } = e
                    && *id == node
                {
                    self.focus = KeyFocus::Code;
                    let ws = workspace(editor);
                    if let Some(f) = ws.active_file_mut() {
                        f.select_places(*anchor, *focus);
                    }
                    ws.touch();
                }
            }
            let bottom = node_rect(ui, node).map_or(f32::MAX, |r| self.view_size(r)[1]);
            for e in viewport_events(events, node) {
                match e {
                    ViewportEvent::Pressed {
                        button: quasar_ui::PointerButton::Primary,
                        position,
                        modifiers,
                        clicks,
                    } => {
                        self.focus = KeyFocus::Code;
                        let ws = workspace(editor);
                        ws.completion = None;
                        ws.hover = None;
                        ws.touch();
                        let Some(i) = ws.active.filter(|_| position.y < bottom) else {
                            continue;
                        };
                        let point = [position.x, position.y];
                        let f = &mut ws.files[i];
                        f.press(point, clicks, modifiers.shift, modifiers.alt);
                        if (modifiers.control || modifiers.super_key) && clicks == 1 {
                            crate::code::lsp::ensure(ws);
                            if let Some(lsp) = ws.lsp.as_mut() {
                                lsp.definition(&ws.files[i]);
                            }
                        }
                    }
                    ViewportEvent::Dragged {
                        button: quasar_ui::PointerButton::Primary,
                        position,
                        ..
                    } => {
                        let ws = workspace(editor);
                        if let Some(f) = ws.active_file_mut() {
                            f.drag([position.x, position.y]);
                        }
                        ws.touch();
                    }
                    ViewportEvent::Released {
                        button: quasar_ui::PointerButton::Primary,
                        ..
                    } => {
                        if let Some(f) = workspace(editor).active_file_mut() {
                            f.release();
                        }
                    }
                    ViewportEvent::Scrolled {
                        delta, modifiers, ..
                    } => {
                        let ws = workspace(editor);
                        let (cols, lines) = if modifiers.shift {
                            (-delta.y * 6.0, 0.0)
                        } else {
                            (-delta.x * 6.0, -delta.y * 3.0)
                        };
                        if let Some(f) = ws.active_file_mut() {
                            f.glide_by([cols * self.cell.0, lines * self.cell.1]);
                        }
                        ws.hover = None;
                        ws.touch();
                    }
                    _ => {}
                }
            }
        }
        #[cfg(feature = "terminal")]
        if let Some(node) = self.parts.term {
            let origin = node_rect(ui, node)
                .map(|r| Vec2::new(r.x, r.y))
                .unwrap_or(Vec2::ZERO);
            for e in viewport_events(events, node) {
                // Touchpads scroll by less than a line at a time.
                let (mut notches, mut lines) = (1, 0);
                let (position, modifiers, button, kind) = match e {
                    ViewportEvent::Pressed {
                        button,
                        position,
                        modifiers,
                        ..
                    } => (position, modifiers, button, PointerKind::Press),
                    ViewportEvent::Dragged {
                        button,
                        position,
                        modifiers,
                        ..
                    } => (position, modifiers, button, PointerKind::Drag),
                    ViewportEvent::Released {
                        button,
                        position,
                        modifiers,
                    } => (position, modifiers, button, PointerKind::Release),
                    ViewportEvent::Scrolled {
                        delta,
                        position,
                        modifiers,
                    } => {
                        let [notch, line] = &mut self.term_wheel;
                        notches = notch.add(delta.y).unsigned_abs();
                        lines = line.add(delta.y * 3.0);
                        let kind = if delta.y > 0.0 {
                            PointerKind::WheelUp
                        } else {
                            PointerKind::WheelDown
                        };
                        (position, modifiers, quasar_ui::PointerButton::Primary, kind)
                    }
                };
                let Some((line, col)) = self.term_cell(origin + position) else {
                    continue;
                };
                let Some(t) = crate::terminal::terminals(editor).active_mut() else {
                    break;
                };
                if kind == PointerKind::Press {
                    self.focus = KeyFocus::Terminal;
                }
                // A program that asked for the mouse gets it, unless Shift
                // is held or a selection is being made.
                let event = Pointer {
                    kind,
                    button: match button {
                        quasar_ui::PointerButton::Secondary => 2,
                        quasar_ui::PointerButton::Middle => 1,
                        _ => 0,
                    },
                    line,
                    col: col as usize,
                    ctrl: modifiers.control,
                    shift: modifiers.shift,
                    alt: modifiers.alt,
                };
                if !t.is_selecting() && t.takes_pointer(&event) {
                    for _ in 0..notches {
                        if t.pointer(event).is_err() {
                            break;
                        }
                    }
                    continue;
                }
                match e {
                    ViewportEvent::Pressed {
                        button: quasar_ui::PointerButton::Primary,
                        clicks,
                        ..
                    } => t.select_start(line, col, clicks),
                    ViewportEvent::Pressed {
                        button: quasar_ui::PointerButton::Middle,
                        ..
                    } => {
                        if let Some(text) = self.clipboard_get() {
                            self.report(t.paste(&text));
                        }
                    }
                    ViewportEvent::Dragged { .. } => t.select_to(line, col),
                    ViewportEvent::Released { .. } if t.is_selecting() => {
                        t.select_end();
                        if let Some(text) = t.selected_text() {
                            // Copy on select, as terminals do.
                            self.clipboard_set(text);
                        }
                    }
                    ViewportEvent::Scrolled { .. } => t.scroll(lines),
                    _ => {}
                }
            }
        }
    }

    /// Per-frame upkeep: sizes, background work, hover after the pointer
    /// rests. `composing` is what an input method has so far and its cursor.
    pub fn update(
        &mut self,
        editor: &mut Editor,
        ui: &Ui,
        pointer: Option<Vec2>,
        composing: (&str, usize),
        dt: f32,
    ) {
        self.code_rect = self.parts.code.and_then(|n| node_rect(ui, n));
        self.term_rect = self.parts.term.and_then(|n| node_rect(ui, n));
        let ws = workspace(editor);
        ws.poll();
        // Also of a build that a script or a remote connection began.
        if ws.build_status != self.build_seen {
            self.build_seen.clone_from(&ws.build_status);
            if !ws.build_status.is_empty() {
                self.status = Some(ws.build_status.clone());
            }
        }
        if !ws.files.is_empty() {
            crate::code::lsp::ensure(ws);
        }
        let wrap = ws.wrap;
        if let Some(rect) = self.code_rect
            && let Some(f) = ws.active_file_mut()
        {
            f.update_view(self.view_size(rect), wrap, dt);
            let composing = if self.focus == KeyFocus::Code && ui.focused_text().is_none() {
                composing
            } else {
                ("", 0)
            };
            if (self.composing.0.as_str(), self.composing.1) != composing {
                f.compose(composing.0, composing.1);
                self.composing = (composing.0.to_owned(), composing.1);
            }
        }
        // Hover after the pointer rests on code for 0.6 s (in the window
        // that shows the code: another window leaves it alone).
        match (pointer, self.code_rect) {
            (_, None) => {}
            (Some(p), Some(r)) if r.contains(p) && self.focus != KeyFocus::Terminal => {
                let key = [p.x, p.y];
                match &mut self.rest {
                    Some((at, since, asked)) if *at == key => {
                        if !*asked && since.elapsed() > Duration::from_millis(600) {
                            *asked = true;
                            let ws = workspace(editor);
                            let hit = ws.active_file().and_then(|f| {
                                let hit = f.view().hit(f.text_editor(), [p.x - r.x, p.y - r.y]);
                                hit.on_text.then(|| f.document().pos(hit.offset))
                            });
                            // Only over the text, not past the line's end.
                            if let Some(at) = hit {
                                // Over an error or warning, show its message
                                // (what the person wants to read there).
                                let problem = ws
                                    .active_file()
                                    .and_then(|f| diagnostics_at(&f.diagnostics, at));
                                if ws.completion_shown() > 0 {
                                } else if let Some(text) = problem {
                                    ws.hover = Some(crate::code::workspace::HoverInfo { at, text });
                                    ws.touch();
                                    self.pointer_hover = true;
                                } else if let (Some(i), Some(lsp)) = (ws.active, ws.lsp.as_mut()) {
                                    lsp.hover(&ws.files[i], at);
                                    self.pointer_hover = true;
                                }
                            }
                        }
                    }
                    _ => {
                        self.rest = Some((key, Instant::now(), false));
                        let ws = workspace(editor);
                        if ws.hover.take().is_some() {
                            ws.touch();
                        }
                    }
                }
            }
            _ => {
                self.rest = None;
                // A hover the pointer asked for goes when the pointer leaves.
                if self.pointer_hover {
                    self.pointer_hover = false;
                    let ws = workspace(editor);
                    if ws.hover.take().is_some() {
                        ws.touch();
                    }
                }
            }
        }
        #[cfg(feature = "terminal")]
        {
            let terms = crate::terminal::terminals(editor);
            terms.poll();
            if let Some(rect) = self.term_rect
                && let Some(t) = terms.active_mut()
            {
                let (cw, ch) = self.cell;
                let cols = ((rect.width - 12.0) / cw).floor().max(10.0) as usize;
                let lines = ((rect.height - 8.0) / ch).floor().max(3.0) as usize;
                t.resize(cols, lines);
            }
            // The panel opens a shell the first time it is shown.
            if self.parts.term.is_some() && terms.list.is_empty() {
                let root = editor
                    .project_root()
                    .map(std::path::Path::to_path_buf)
                    .or_else(|| std::env::current_dir().ok())
                    .unwrap_or_default();
                let terms = crate::terminal::terminals(editor);
                if let Err(e) = terms.open(&root, Vec::new()) {
                    self.status = Some(e);
                }
            }
        }
    }

    /// Puts the keyboard in the field that finds a file by its name, or with
    /// `search` in the one that searches the project's text, once the Code
    /// panel shows it.
    pub fn focus_find(&mut self, search: bool) {
        self.want_field = Some(if search { Field::Search } else { Field::Filter });
    }

    /// Whether a workbench shortcut should still run while a panel has the
    /// keyboard.
    pub fn allows_shortcut(&self, chord: &str) -> bool {
        match self.focus {
            KeyFocus::None => true,
            _ => matches!(chord, "ctrl+shift+p" | "f1" | "f5" | "f6" | "f7" | "f8"),
        }
    }

    /// Keys for the panel that has the keyboard. Returns whether they were
    /// taken.
    pub fn keys(
        &mut self,
        editor: &mut Editor,
        keys: &[KeyPress],
        perform: &mut dyn FnMut(&mut Editor, ActionRequest),
    ) -> bool {
        match self.focus {
            KeyFocus::None => false,
            KeyFocus::Code => {
                for k in keys {
                    self.code_key(editor, k, perform);
                }
                !keys.is_empty()
            }
            KeyFocus::Terminal => {
                #[cfg(feature = "terminal")]
                for k in keys {
                    self.term_key(editor, k, perform);
                }
                !keys.is_empty()
            }
        }
    }

    fn code_key(
        &mut self,
        editor: &mut Editor,
        k: &KeyPress,
        perform: &mut dyn FnMut(&mut Editor, ActionRequest),
    ) {
        let chord = k.chord();
        let ws = workspace(editor);
        let Some(i) = ws.active else {
            if chord == "ctrl+p" {
                ws.side = SidePane::Files;
                self.want_field = Some(Field::Filter);
                ws.touch();
            }
            return;
        };
        // The completion popup takes navigation keys (only while it shows:
        // a list the cursor has left must not swallow Enter).
        if ws.completion.is_some() && ws.completion_shown() == 0 {
            ws.completion = None;
        }
        if let Some(c) = &ws.completion {
            let typed = {
                let f = &ws.files[i];
                f.document().slice(c.start..f.primary().head)
            };
            let n = c.filtered(&typed).len();
            match chord.as_str() {
                "up" => {
                    let c = ws.completion.as_mut().expect("open");
                    c.selected = (c.selected + n.max(1) - 1) % n.max(1);
                    ws.touch();
                    return;
                }
                "down" => {
                    let c = ws.completion.as_mut().expect("open");
                    c.selected = (c.selected + 1) % n.max(1);
                    ws.touch();
                    return;
                }
                "enter" | "tab" => {
                    let item = c
                        .filtered(&typed)
                        .get(c.selected.min(n.saturating_sub(1)))
                        .map(|i| (*i).clone());
                    let start = c.start;
                    ws.completion = None;
                    if let Some(item) = item {
                        crate::code::lsp::accept(ws, i, &item, start);
                    }
                    return;
                }
                "escape" => {
                    ws.completion = None;
                    ws.touch();
                    return;
                }
                _ => {}
            }
        }
        let typed_text = (!k.ctrl && !(k.alt && k.key.chars().count() == 1))
            .then(|| match (k.key.as_str(), &k.text) {
                ("space", _) => Some(" ".to_owned()),
                (_, Some(t)) if !t.is_empty() && !t.chars().all(char::is_control) => {
                    Some(t.clone())
                }
                _ => None,
            })
            .flatten();
        if let Some(text) = typed_text {
            ws.edit(i, TextCommand::Type { text: text.clone() });
            // Completion: refilter while open; ask after `.`, `::` or the
            // second letter of a word.
            let f = &ws.files[i];
            let head = f.primary().head;
            let (_, word) = f.typed_word();
            let after_path = f.document().slice(head.saturating_sub(2)..head) == "::";
            if let Some(c) = &ws.completion {
                if head < c.start || !text.chars().all(|c| c.is_alphanumeric() || c == '_') {
                    ws.completion = None;
                } else {
                    let c = ws.completion.as_mut().expect("open");
                    c.selected = 0;
                }
            }
            if ws.completion.is_none()
                && f.selections().len() == 1
                && (text == "."
                    || after_path
                    || (word.chars().count() == 2
                        && text.chars().all(|c| c.is_alphanumeric() || c == '_')))
                && let Some(lsp) = ws.lsp.as_mut()
            {
                lsp.complete(&ws.files[i]);
            }
            return;
        }
        let cmd = |c: TextCommand| Some(c);
        let mv = |motion: Motion| {
            Some(TextCommand::Move {
                motion,
                select: k.shift,
            })
        };
        let command = match chord.as_str() {
            "enter" | "shift+enter" => cmd(TextCommand::Newline),
            "backspace" | "shift+backspace" => cmd(TextCommand::Backspace),
            "ctrl+backspace" => cmd(TextCommand::DeleteWordLeft),
            "delete" => cmd(TextCommand::Delete),
            "ctrl+delete" => cmd(TextCommand::DeleteWordRight),
            "tab" => cmd(TextCommand::Indent),
            "shift+tab" => cmd(TextCommand::Outdent),
            "left" | "shift+left" => mv(Motion::Left),
            "right" | "shift+right" => mv(Motion::Right),
            "up" | "shift+up" => mv(Motion::Up),
            "down" | "shift+down" => mv(Motion::Down),
            "ctrl+left" | "ctrl+shift+left" => mv(Motion::WordLeft),
            "ctrl+right" | "ctrl+shift+right" => mv(Motion::WordRight),
            "home" | "shift+home" => mv(Motion::LineStart),
            "end" | "shift+end" => mv(Motion::LineEnd),
            "ctrl+home" | "ctrl+shift+home" => mv(Motion::DocStart),
            "ctrl+end" | "ctrl+shift+end" => mv(Motion::DocEnd),
            "pageup" | "shift+pageup" => mv(Motion::PageUp),
            "pagedown" | "shift+pagedown" => mv(Motion::PageDown),
            "ctrl+shift+\\" | "ctrl+m" => mv(Motion::MatchingBracket),
            "alt+up" => cmd(TextCommand::MoveLines { down: false }),
            "alt+down" => cmd(TextCommand::MoveLines { down: true }),
            "ctrl+alt+up" => cmd(TextCommand::AddCursor { down: false }),
            "ctrl+alt+down" => cmd(TextCommand::AddCursor { down: true }),
            "ctrl+a" => cmd(TextCommand::SelectAll),
            "ctrl+l" => cmd(TextCommand::SelectLine),
            "ctrl+d" => cmd(TextCommand::AddNextOccurrence),
            "ctrl+/" | "ctrl+shift+/" => cmd(TextCommand::ToggleComment),
            "ctrl+shift+d" | "alt+shift+down" => cmd(TextCommand::DuplicateLines),
            "ctrl+shift+k" => cmd(TextCommand::DeleteLines),
            "ctrl+z" => cmd(TextCommand::Undo),
            "ctrl+shift+z" | "ctrl+y" => cmd(TextCommand::Redo),
            "escape" => {
                ws.hover = None;
                ws.find_open = false;
                ws.goto_open = false;
                self.rename_open = false;
                cmd(TextCommand::Collapse)
            }
            _ => None,
        };
        if let Some(c) = command {
            ws.edit(i, c);
            if ws.completion.is_some() && matches!(chord.as_str(), "backspace" | "left" | "right") {
                let f = &ws.files[i];
                if ws
                    .completion
                    .as_ref()
                    .is_some_and(|c| f.primary().head < c.start)
                {
                    ws.completion = None;
                }
            }
            return;
        }
        let path = ws.relative(&ws.files[i].path);
        match chord.as_str() {
            "ctrl+c" => {
                let text = ws.files[i].copy_text();
                self.clipboard_set(text);
            }
            "ctrl+x" => {
                let text = ws.files[i].cut();
                ws.text_changed(i);
                ws.touch();
                self.clipboard_set(text);
            }
            "ctrl+v" => {
                if let Some(text) = self.clipboard_get() {
                    let ws = workspace(editor);
                    ws.files[i].paste(&text);
                    ws.text_changed(i);
                    ws.touch();
                }
            }
            "ctrl+s" => perform(editor, req("code.save", json!({"path": path}))),
            "ctrl+shift+s" => perform(editor, req("code.save", json!({"all": true}))),
            "ctrl+w" => perform(editor, req("code.close", json!({"path": path}))),
            "ctrl+tab" | "ctrl+pagedown" => {
                let n = ws.files.len();
                perform(editor, req("code.panel", json!({"activate": (i + 1) % n})));
            }
            "ctrl+shift+tab" | "ctrl+pageup" => {
                let n = ws.files.len();
                perform(
                    editor,
                    req("code.panel", json!({"activate": (i + n - 1) % n})),
                );
            }
            "ctrl+f" | "ctrl+h" => {
                let sel = ws.files[i].selected_text();
                if !sel.is_empty() && !sel.contains('\n') {
                    ws.files[i].find.search.query = sel;
                }
                perform(
                    editor,
                    req(
                        "code.panel",
                        json!({"find": true, "replace": chord == "ctrl+h"}),
                    ),
                );
                self.want_field = Some(Field::Find);
            }
            "f3" | "shift+f3" => {
                let f = &ws.files[i];
                if !f.find.search.query.is_empty() {
                    let request = find_request(ws, f, json!({"backward": k.shift}));
                    perform(editor, request);
                }
            }
            "ctrl+g" => {
                perform(editor, req("code.panel", json!({"goto": true})));
                self.want_field = Some(Field::GoTo);
            }
            "ctrl+p" => {
                perform(editor, req("code.panel", json!({"side": "files"})));
                self.want_field = Some(Field::Filter);
            }
            "ctrl+shift+f" => {
                let sel = ws.files[i].selected_text();
                if !sel.is_empty() && !sel.contains('\n') {
                    perform(editor, req("code.search", json!({"query": sel})));
                } else {
                    perform(editor, req("code.panel", json!({"side": "search"})));
                }
                self.want_field = Some(Field::Search);
            }
            "ctrl+space" => {
                crate::code::lsp::ensure(ws);
                match ws.lsp.as_mut() {
                    Some(lsp) => lsp.complete(&ws.files[i]),
                    None => self.status = Some(ws.lsp_status.clone()),
                }
            }
            "ctrl+k" => {
                self.pointer_hover = false;
                let file = &ws.files[i];
                if let Some(text) = diagnostics_at(&file.diagnostics, file.cursor()) {
                    ws.hover = Some(crate::code::workspace::HoverInfo {
                        at: file.cursor(),
                        text,
                    });
                    ws.touch();
                    return;
                }
                if let Some(lsp) = ws.lsp.as_mut() {
                    lsp.hover(file, file.cursor());
                }
            }
            "f12" => perform(editor, req("code.definition", json!({"wait": false}))),
            "shift+f12" => {
                if let Some(lsp) = ws.lsp.as_mut() {
                    lsp.references(&ws.files[i]);
                }
            }
            "f2" => {
                self.rename_open = true;
                self.want_field = Some(Field::Rename);
                ws.touch();
            }
            "ctrl+shift+i" | "alt+shift+f" => {
                perform(editor, req("code.format", json!({"path": path})))
            }
            "ctrl+b" => perform(editor, req("build.check", json!({}))),
            "ctrl+shift+[" | "ctrl+shift+]" => {
                ws.edit(i, ViewCommand::ToggleFold { line: None });
            }
            "alt+z" => {
                let wrap = !ws.wrap;
                perform(editor, req("code.panel", json!({"wrap": wrap})));
            }
            _ => {}
        }
    }
}

/// A node's rect from the last layout.
fn node_rect(ui: &Ui, node: NodeId) -> Option<quasar_ui::Rect> {
    ui.layout_entries()
        .iter()
        .find(|e| e.id == node)
        .map(|e| e.rect)
}

/// The messages of the diagnostics under `at`, most severe first.
fn diagnostics_at(diagnostics: &[crate::code::view::Diagnostic], at: Pos) -> Option<String> {
    let key = |p: Pos| (p.line, p.col);
    let mut hits: Vec<&crate::code::view::Diagnostic> = diagnostics
        .iter()
        .filter(|d| {
            let end = if d.end == d.start {
                Pos::new(d.start.line, d.start.col + 1)
            } else {
                d.end
            };
            key(d.start) <= key(at) && key(at) <= key(end)
        })
        .collect();
    if hits.is_empty() {
        return None;
    }
    hits.sort_by_key(|d| d.severity as u8);
    let text = hits
        .iter()
        .map(|d| {
            let kind = match d.severity {
                Severity::Error => "error",
                Severity::Warning => "warning",
                _ => "note",
            };
            let source = if d.source.is_empty() {
                String::new()
            } else {
                format!(" ({})", d.source)
            };
            format!("{kind}{source}: {}", d.message)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(text)
}
