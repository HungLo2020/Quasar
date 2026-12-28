//! Shortcuts, and who gets the keys.
use super::*;

/// The keys shortcuts can use, with their names in a chord: letters, digits,
/// `num0` to `num9` on the number pad, `f1` to `f12`, `up`, `space`, `/` and
/// so on.
pub(crate) fn chord_keys() -> &'static [(Key, String)] {
    const NAMED: &[(Key, &str)] = &[
        (Key::Delete, "delete"),
        (Key::Escape, "escape"),
        (Key::Home, "home"),
        (Key::End, "end"),
        (Key::PageUp, "pageup"),
        (Key::PageDown, "pagedown"),
        (Key::Insert, "insert"),
        (Key::Backspace, "backspace"),
        (Key::Enter, "enter"),
        (Key::Tab, "tab"),
        (Key::Space, "space"),
        (Key::ArrowUp, "up"),
        (Key::ArrowDown, "down"),
        (Key::ArrowLeft, "left"),
        (Key::ArrowRight, "right"),
        (Key::Minus, "-"),
        (Key::Equal, "="),
        (Key::Comma, ","),
        (Key::Period, "."),
        (Key::Slash, "/"),
        (Key::Backslash, "\\"),
        (Key::Semicolon, ";"),
        (Key::Quote, "'"),
        (Key::Backquote, "`"),
        (Key::BracketLeft, "["),
        (Key::BracketRight, "]"),
    ];
    static KEYS: std::sync::OnceLock<Vec<(Key, String)>> = std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        let letters = ('A'..='Z').map(|c| (format!("Key{c}"), c.to_ascii_lowercase().to_string()));
        let digits = (0..=9).map(|d| (format!("Digit{d}"), d.to_string()));
        let pad = (0..=9).map(|d| (format!("Numpad{d}"), format!("num{d}")));
        let functions = (1..=12).map(|f| (format!("F{f}"), format!("f{f}")));
        let all = letters.chain(digits).chain(pad).chain(functions);
        let named = NAMED.iter().map(|(key, name)| (*key, (*name).to_owned()));
        all.filter_map(|(code, name)| Some((Key::from_name(&code)?, name)))
            .chain(named)
            .collect()
    })
}

/// A chord in the form shortcuts use: lower case, modifiers first in the
/// order ctrl, alt, shift (`Shift+Ctrl+B` is `ctrl+shift+b`). Refuses keys
/// that no shortcut can use.
pub fn normalize_chord(chord: &str) -> Result<String, String> {
    let parts: Vec<String> = chord
        .split('+')
        .map(|p| p.trim().to_ascii_lowercase())
        .collect();
    let (key, mods) = parts.split_last().ok_or("empty chord")?;
    if key.is_empty() {
        return Err(format!("'{chord}' has no key"));
    }
    if !chord_keys().iter().any(|(_, name)| name == key) {
        return Err(format!(
            "no key '{key}' in '{chord}': a key is a letter, a digit, num0 to num9, f1 to f12, \
             a sign such as / or one of delete, escape, home, end, pageup, pagedown, insert, \
             backspace, enter, tab, space, up, down, left, right"
        ));
    }
    let mut out = Vec::new();
    for m in ["ctrl", "alt", "shift"] {
        if mods
            .iter()
            .any(|x| x == m || (m == "ctrl" && x == "control"))
        {
            out.push(m.to_owned());
        }
    }
    if let Some(bad) = mods
        .iter()
        .find(|x| !["ctrl", "control", "alt", "shift"].contains(&x.as_str()))
    {
        return Err(format!("unknown modifier '{bad}' in '{chord}'"));
    }
    out.push(key.clone());
    Ok(out.join("+"))
}

/// The keys of the editor for Help > Keyboard shortcuts, by what they are
/// for.
pub(super) const SHORTCUTS: &[(&str, &str)] = &[
    ("Play, pause, step, stop", "F5, F6, F7, F8"),
    ("Build new code and reopen", "Ctrl+Shift+R"),
    ("Every command", "Ctrl+Shift+P or F1"),
    ("Save, open a scene", "Ctrl+S, Ctrl+O"),
    ("Undo, redo", "Ctrl+Z, Ctrl+Shift+Z"),
    ("Move, rotate, scale", "W, E, R"),
    ("Look at the selection", "F"),
    ("Duplicate, delete", "Ctrl+D, Delete"),
    ("Find a file, find in all files", "Ctrl+P, Ctrl+Shift+F"),
    ("Go to line, complete (in code)", "Ctrl+G, Ctrl+Space"),
    ("Maximize the panel", "Ctrl+M"),
];

/// Clears the keyboard part of `input`, leaving pointer and modifiers.
pub(super) fn strip_keys(input: &mut UiInput) {
    input.up = false;
    input.down = false;
    input.left = false;
    input.right = false;
    input.next = false;
    input.previous = false;
    input.activate = false;
    input.cancel = false;
    input.text.clear();
    input.backspace = false;
    input.delete = false;
    input.home = false;
    input.end = false;
    input.preedit.clear();
    input.select_all = false;
    input.copy = false;
    input.cut = false;
    input.paste = false;
    input.page_up = false;
    input.page_down = false;
}

/// What a chord does unless the preferences say otherwise. Keys without Ctrl
/// type a letter while a field has the focus.
fn built_in(chord: &str, typing: bool) -> Option<EditorAction> {
    Some(match chord {
        "ctrl+z" => EditorAction::Undo {},
        "ctrl+shift+z" | "ctrl+y" => EditorAction::Redo {},
        "ctrl+s" => SAVE,
        "ctrl+d" => EditorAction::NodeDuplicate { ids: None },
        "ctrl+a" if !typing => EditorAction::SelectAll {},
        "delete" if !typing => EditorAction::NodeDelete { ids: None },
        "escape" if !typing => EditorAction::SelectNone {},
        "w" if !typing => gizmo_mode(GizmoMode::Move),
        "e" if !typing => gizmo_mode(GizmoMode::Rotate),
        "r" if !typing => gizmo_mode(GizmoMode::Scale),
        "f" if !typing => EditorAction::CameraFocus { ids: None },
        "end" if !typing => EditorAction::NodeDrop { ids: None },
        "num1" if !typing => side(ViewSide::Front),
        "ctrl+num1" => side(ViewSide::Back),
        "num3" if !typing => side(ViewSide::Right),
        "ctrl+num3" => side(ViewSide::Left),
        "num7" if !typing => side(ViewSide::Top),
        "ctrl+num7" => side(ViewSide::Bottom),
        "f5" => EditorAction::Play { process: false },
        "f6" => EditorAction::Pause {},
        "f7" => EditorAction::Step { ticks: 1 },
        "f8" => EditorAction::Stop { keep: false },
        _ => return None,
    })
}

impl Workbench {
    /// Runs a keyboard chord such as `ctrl+z`, `delete`, `w` or `f5` that
    /// was pressed in the main window. Single keys are ignored while a text
    /// field has focus. Returns what was performed.
    pub fn shortcut(&mut self, editor: &mut Editor, chord: &str) -> WorkbenchOutput {
        self.press_chord(editor, chord);
        std::mem::take(&mut self.out)
    }

    /// [`Self::shortcut`] for a chord that was pressed in floating window
    /// `id`.
    pub fn float_shortcut(&mut self, editor: &mut Editor, id: u32, chord: &str) -> WorkbenchOutput {
        self.in_float(editor, id, |bench, editor| bench.press_chord(editor, chord));
        std::mem::take(&mut self.out)
    }

    fn press_chord(&mut self, editor: &mut Editor, chord: &str) {
        if self.flying() {
            return;
        }
        let typing = self.ui_field_focused();
        let chord = normalize_chord(chord).unwrap_or_else(|_| chord.to_ascii_lowercase());
        // Saving or playing includes the field being typed into.
        if matches!(chord.as_str(), "ctrl+s" | "f5" | "f7") {
            self.commit_field(editor, self.ui.focused());
        }
        if self.popup_chord(editor, &chord) {
            return;
        }
        if !self.code.allows_shortcut(&chord) && self.palette.is_none() {
            return;
        }
        if self.palette.is_some() && chord == "escape" {
            self.close_palette();
            return;
        }
        if chord == "ctrl+shift+p" || chord == "f1" {
            self.open_palette();
            return;
        }
        if chord == "escape" && self.dock.cancel_drag() {
            self.generation += 1;
            return;
        }
        if chord == "ctrl+m" {
            self.run(editor, Command::Maximize);
            return;
        }
        if !typing && self.blocks_chord(editor, &chord) {
            return;
        }
        let own = match chord.as_str() {
            "f2" => Some(Command::Rename),
            "ctrl+c" => Some(Command::Copy),
            "ctrl+x" => Some(Command::Cut),
            "ctrl+v" => Some(Command::Paste),
            "shift+a" | "ctrl+shift+a" => Some(Command::Add {
                inside: chord == "ctrl+shift+a",
            }),
            _ => None,
        };
        if let Some(command) = own.filter(|_| !typing)
            && !editor.state().shortcuts.contains_key(&chord)
        {
            self.run(editor, command);
            return;
        }
        // Keys without Ctrl or Alt type text while a field has focus.
        let plain = !chord.starts_with("ctrl+") && !chord.starts_with("alt+");
        if !(typing && plain)
            && let Some(line) = editor.state().shortcuts.get(&chord).cloned()
        {
            match ActionRequest::parse_command(&line) {
                Ok(request) => self.perform(editor, request),
                Err(e) => {
                    self.status = format!("shortcut {chord}: {e}");
                    self.generation += 1;
                }
            }
            return;
        }
        match chord.as_str() {
            "ctrl+o" => {
                self.run(editor, Command::Form("scene.open".into()));
            }
            "ctrl+p" | "ctrl+shift+f" => {
                let side = if chord == "ctrl+p" { "files" } else { "search" };
                let request = ActionRequest::new("code.panel", json!({"side": side}));
                self.run(editor, Command::ShowAct(CODE.into(), request));
            }
            "ctrl+shift+r" => {
                self.perform(editor, ActionRequest::new("editor.reload", json!({})));
            }
            _ => {
                if let Some(action) = built_in(&chord, typing) {
                    self.perform_action(editor, action);
                }
            }
        }
    }

    /// An open popup or dialog owns the keyboard: Escape closes it. True when
    /// there is one.
    fn popup_chord(&mut self, editor: &mut Editor, chord: &str) -> bool {
        if chord == "escape" && (self.context.take().is_some() | self.menubar.open.take().is_some())
        {
            self.generation += 1;
            return true;
        }
        if self.renaming.is_some() {
            // The field owns the keyboard.
            if chord == "escape" {
                self.end_rename(editor, None);
            }
            return true;
        }
        if self.picking.is_some() && chord == "escape" {
            self.picking = None;
            self.generation += 1;
            return true;
        }
        if self.adding.is_some() {
            match chord {
                "escape" => self.close_add(),
                "up" => self.step_add(editor, -1),
                "down" => self.step_add(editor, 1),
                _ => {}
            }
            return true;
        }
        if self.form.is_some() {
            // The dialog owns the keyboard: Escape cancels, the rest types.
            if chord == "escape" {
                self.form = None;
                self.after_save = None;
                self.generation += 1;
            }
            return true;
        }
        if self.help.is_some() {
            if chord == "escape" {
                self.help = None;
                self.generation += 1;
            }
            return true;
        }
        if self.ask.is_some() {
            // Enter presses the button that has the focus: Save first.
            if chord == "escape" {
                self.answer(editor, Answer::Cancel);
            }
            return true;
        }
        if self.resolving {
            if chord == "escape" {
                self.close_conflict();
            }
            return true;
        }
        false
    }

    /// Gives key presses to the code editor or terminal when one has the
    /// keyboard. Returns true when they were taken; the window then skips
    /// its own shortcuts for them.
    ///
    /// These are the main window's keys, [`Self::float_keys`] a floating
    /// one's.
    pub fn keys(&mut self, editor: &mut Editor, keys: &[crate::keys::KeyPress]) -> bool {
        if self.game_takes_input(editor) {
            return true;
        }
        if keys.is_empty()
            || self.palette.is_some()
            || self.adding.is_some()
            || self.renaming.is_some()
            || self.form.is_some()
            || self.ask.is_some()
            || self.resolving
            || self.help.is_some()
            || self.ui_field_focused()
        {
            return false;
        }
        let (mut done, mut leaving) = (Vec::new(), Vec::new());
        let taken = self.code.keys(editor, keys, &mut |ed, r| {
            perform_or_ask(ed, r, &mut done, &mut leaving)
        });
        self.record(done);
        for leaving in leaving {
            self.leave(editor, leaving);
        }
        if let Some(status) = self.code.status.take() {
            self.status = status;
        }
        self.refresh_code_key(editor);
        taken
    }

    /// [`Self::keys`] for keys pressed in floating window `id`.
    pub fn float_keys(
        &mut self,
        editor: &mut Editor,
        id: u32,
        keys: &[crate::keys::KeyPress],
    ) -> bool {
        let taken = self.in_float(editor, id, |bench, editor| bench.keys(editor, keys));
        taken.unwrap_or(false)
    }
}
