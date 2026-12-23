//! The dialogs about work that exists twice: a recovery copy left by an
//! editor that stopped, and a file that another program changed.
use super::*;
use crate::recovery::RecoveryInfo;

/// The recovery copy to ask about first: the scene's (without a path), or that
/// of an open document.
pub(super) fn waiting(editor: &Editor) -> Option<(Option<String>, &RecoveryInfo)> {
    if let Some(info) = editor.scene_recovery() {
        return Some((None, info));
    }
    let docs = editor.documents();
    let mut paths = docs.paths().into_iter();
    paths.find_map(|p| docs.recovery(&p).map(|info| (Some(p), info)))
}

/// What another program changed under unsaved changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Conflict {
    Scene(String),
    Document(String),
}

impl Conflict {
    pub(super) fn of(editor: &Editor) -> Option<Self> {
        let scene = editor.state().scene_path.as_ref();
        if let Some(path) = scene.filter(|_| editor.scene_conflict()) {
            return Some(Self::Scene(path.display().to_string()));
        }
        let docs = editor.documents();
        let mut paths = docs.paths().into_iter();
        paths
            .find(|p| docs.has_conflict(p) && docs.is_dirty(p))
            .map(Self::Document)
    }
}

/// A question with a text of three lines and the buttons that answer it; the
/// last one is the one to press.
struct Question<'a> {
    title: &'a str,
    text: String,
    buttons: Vec<(&'a str, &'a str, Command)>,
}

fn build(
    ui: &mut Ui,
    question: Question,
    rect: Rect,
    row: f32,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
) {
    let width = (rect.width * 0.4).clamp(420.0, 560.0);
    let dialog = dialog(ui, rect, width, row * 5.0 + 24.0);
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    add(ui, dialog, label(question.title, TextStyle::Heading), line);
    add(
        ui,
        dialog,
        Widget::wrapped_label(UiText::literal(question.text), TextStyle::Body, None),
        LayoutItem::size(Length::Fill, Length::Fixed(row * 3.0)),
    );
    let buttons = add(ui, dialog, hstack(8.0, Edges::ZERO), line);
    add(ui, buttons, Widget::Spacer, LayoutItem::fill());
    let last = question.buttons.len() - 1;
    for (i, (name, text, command)) in question.buttons.into_iter().enumerate() {
        let a = cmd(parts, command);
        let width = if text.len() > 8 { 150.0 } else { 96.0 };
        let b = add(ui, buttons, button(text, a), fixed(width, row));
        if i == last {
            accent_button(ui, b);
        }
        parts.named.push((format!("button:{name}"), b));
    }
}

/// Offers a recovery copy: restore it or discard it.
pub(super) fn build_recovery(
    ui: &mut Ui,
    editor: &Editor,
    (document, info): (Option<String>, &RecoveryInfo),
    rect: Rect,
    row: f32,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
) {
    let scene = editor.state().scene_path.as_ref();
    let scene = scene.and_then(|p| p.file_name());
    let scene = scene.map(|n| n.to_string_lossy().into_owned());
    let name = document.as_deref().or(scene.as_deref());
    let holds = match (&document, info.nodes) {
        (Some(_), _) => String::new(),
        (None, 1) => ", with 1 node".into(),
        (None, n) => format!(", with {n} nodes"),
    };
    let text = format!(
        "The editor stopped without saving {}. There is a recovery copy from {}{holds}. Restore \
         it to keep working on those changes (they stay unsaved until you save), or discard it.",
        name.unwrap_or("this unsaved scene"),
        info.age(),
    );
    let recover = |discard: bool| {
        act(match &document {
            Some(path) => EditorAction::DocRecover {
                path: path.clone(),
                discard,
            },
            None => EditorAction::SceneRecover { discard },
        })
    };
    let question = Question {
        title: "Recover unsaved changes?",
        text,
        buttons: vec![
            ("recovery discard", "Discard", recover(true)),
            ("recovery restore", "Restore", recover(false)),
        ],
    };
    build(ui, question, rect, row, parts, cmd);
}

/// Asks which of two versions stays, after saving was refused.
pub(super) fn build_conflict(
    ui: &mut Ui,
    conflict: Conflict,
    rect: Rect,
    row: f32,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
) {
    let (name, theirs, mine) = match conflict {
        Conflict::Scene(path) => (
            path.clone(),
            EditorAction::SceneOpen {
                path,
                discard: true,
            },
            EditorAction::SceneSave {
                path: None,
                force: true,
                replace: false,
            },
        ),
        Conflict::Document(path) => (
            path.clone(),
            EditorAction::DocReload { path: path.clone() },
            EditorAction::DocSave {
                path: Some(path),
                force: true,
            },
        ),
    };
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let question = Question {
        title: "Which version do you want to keep?",
        text: format!(
            "Another program changed {name} while you had unsaved changes to it. The version \
             that you don't keep is lost."
        ),
        buttons: vec![
            ("conflict cancel", "Cancel", Command::CloseConflict),
            ("conflict theirs", "Take the file's", act(theirs)),
            ("conflict mine", "Keep mine", act(mine)),
        ],
    };
    build(ui, question, rect, row, parts, cmd);
}
