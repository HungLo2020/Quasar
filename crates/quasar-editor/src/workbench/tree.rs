//! The scene tree: rows with icons, selecting several, dragging nodes to
//! another place, renaming in place and the right-click menu.
use super::*;
use quasar_ui::tree::TreeDrop;
use quasar_ui::{Icon, ListRow, ListRowPart};

/// How far a row is inset for each level, in logical units.
const INDENT: f32 = 14.0;
const ICON: f32 = 14.0;

/// A drag of nodes in the tree.
#[derive(Clone, Debug)]
pub(super) struct RowDrag {
    start: [f32; 2],
    active: bool,
    /// Selects only this row when the press turns out to be a click.
    click: Option<String>,
}

impl RowDrag {
    /// Whether it has moved the pointer enough to drag something.
    pub(super) fn active(&self) -> bool {
        self.active
    }
}

/// Where nodes let go in the tree go.
struct Landing {
    row: usize,
    place: TreeDrop,
    parent: Option<String>,
    before: Option<String>,
}

/// A row of the tree as it is shown.
#[derive(Clone, Debug)]
pub(super) struct TreeRow {
    pub(super) id: String,
    label: String,
    depth: usize,
    has_children: bool,
    open: bool,
    matched: bool,
}

pub(super) fn rows(tree: &Tree<String>) -> Vec<TreeRow> {
    let row = |place| {
        tree.row(place).map(|row| TreeRow {
            id: row.id.clone(),
            label: row.label.to_owned(),
            depth: row.depth,
            has_children: row.has_children,
            open: row.open,
            matched: row.matched,
        })
    };
    (0..tree.shown().len()).filter_map(row).collect()
}

/// The tree's rows: their text and their looks.
pub(super) fn looks(
    editor: &Editor,
    rows: &[TreeRow],
    theme: &Theme,
) -> (Vec<UiText>, Vec<ListRow>) {
    let state = editor.state();
    let nodes = xform::node_index(editor.scene());
    let [selection, hidden, locked] =
        [&state.selection, &state.hidden, &state.locked].map(|ids| crate::view::id_set(ids));
    let row = |r: &TreeRow| {
        let mut end = Vec::new();
        if locked.contains(r.id.as_str()) {
            end.push(Icon::new("lock").sized(ICON));
        }
        let hidden = hidden.contains(r.id.as_str());
        if hidden {
            end.push(Icon::new("hide").sized(ICON));
        }
        let icon = nodes.get(r.id.as_str()).map(|n| crate::marks::icon(n));
        ListRow {
            indent: r.depth as f32 * INDENT,
            open: r.has_children.then_some(r.open),
            icon: icon.map(|name| Icon::new(name).sized(ICON)),
            selected: selection.contains(r.id.as_str()),
            color: (hidden || !r.matched).then_some(theme.dim_text),
            end,
        }
    };
    let text = rows.iter().map(|r| UiText::literal(r.label.clone()));
    (text.collect(), rows.iter().map(row).collect())
}

impl Workbench {
    fn select(&mut self, editor: &mut Editor, ids: Vec<String>, mode: SelectMode) {
        self.perform_action(editor, EditorAction::Select { ids, mode });
    }

    /// A press on the tree.
    pub(super) fn press_tree(
        &mut self,
        editor: &mut Editor,
        button: PointerButton,
        p: Vec2,
        modifiers: quasar_ui::Modifiers,
    ) {
        let hit = self.parts.tree.and_then(|t| self.ui.list_row_at(t, p));
        let row = hit.and_then(|(i, part)| Some((self.tree_rows.get(i)?.clone(), part)));
        let Some((row, part)) = row else {
            if !editor.state().selection.is_empty() {
                self.perform_action(editor, EditorAction::SelectNone {});
            }
            if button == PointerButton::Secondary {
                self.open_context_menu(editor, p);
            }
            return;
        };
        let selected = editor.state().selection.contains(&row.id);
        match button {
            PointerButton::Primary if part == ListRowPart::Arrow => {
                self.tree.set_open(&row.id, !row.open);
                self.generation += 1;
            }
            PointerButton::Primary if matches!(part, ListRowPart::End(_)) => {
                let ids = Some(vec![row.id.clone()]);
                let first = part == ListRowPart::End(0);
                let action = if first && editor.state().locked.contains(&row.id) {
                    EditorAction::NodeLock { ids, locked: false }
                } else {
                    EditorAction::NodeHide { ids, hidden: false }
                };
                self.perform_action(editor, action);
            }
            PointerButton::Primary if modifiers.shift => {
                let place = |id: &str| self.tree_rows.iter().position(|r| r.id == id);
                let to = place(&row.id).unwrap_or(0);
                let from = editor.state().primary().and_then(place).unwrap_or(to);
                let mut ids: Vec<String> = self.tree_rows[from.min(to)..=from.max(to)]
                    .iter()
                    .map(|r| r.id.clone())
                    .collect();
                // The one it began at stays the main one.
                if to > from {
                    ids.reverse();
                }
                self.select(editor, ids, SelectMode::Replace);
            }
            PointerButton::Primary if modifiers.control => {
                self.select(editor, vec![row.id], SelectMode::Toggle);
            }
            PointerButton::Primary => {
                if !selected {
                    self.select(editor, vec![row.id.clone()], SelectMode::Replace);
                }
                self.drag = Some(Drag::Rows(RowDrag {
                    start: [p.x, p.y],
                    active: false,
                    click: selected.then_some(row.id),
                }));
            }
            PointerButton::Secondary => {
                if !selected {
                    self.select(editor, vec![row.id], SelectMode::Replace);
                }
                self.open_context_menu(editor, p);
            }
            _ => {}
        }
    }

    /// Where the selection would go when it is let go at `p`.
    fn row_landing(&self, editor: &Editor, p: [f32; 2]) -> Option<Landing> {
        let rect = self.part("tree")?;
        if !rect.contains(Vec2::new(p[0], p[1])) {
            return None;
        }
        let height = self.theme.row_height * self.scale;
        let offset = p[1] - rect.y;
        let index = (offset / height) as usize + self.tree_scroll();
        let Some(row) = self.tree_rows.get(index) else {
            // Below them all.
            return Some(Landing {
                row: self.tree_rows.len().checked_sub(1)?,
                place: TreeDrop::After,
                parent: None,
                before: None,
            });
        };
        let place = quasar_ui::tree::drop_position(offset % height, height);
        let parent = editor.scene().node(&row.id)?.parent.clone();
        let next = self.tree_rows.get(index + 1);
        let (parent, before) = match place {
            TreeDrop::Into => (Some(row.id.clone()), None),
            TreeDrop::Before => (parent, Some(row.id.clone())),
            // Under an open node comes its first child.
            TreeDrop::After if row.open => (Some(row.id.clone()), next.map(|r| r.id.clone())),
            TreeDrop::After => {
                let mut below = self.tree_rows[index + 1..].iter();
                let next = below.find(|r| r.depth <= row.depth);
                let next = next.filter(|r| r.depth == row.depth);
                (parent, next.map(|r| r.id.clone()))
            }
        };
        let roots = xform::roots_of(editor.scene(), &editor.state().selection);
        let mut above = parent.clone();
        while let Some(id) = above {
            if roots.contains(&id) {
                return None; // Into itself.
            }
            above = editor.scene().node(&id).and_then(|n| n.parent.clone());
        }
        Some(Landing {
            row: index,
            place,
            parent,
            before,
        })
    }

    /// Goes on with a press on a row: past a few pixels it drags the
    /// selected nodes to another place.
    pub(super) fn continue_rows(
        &mut self,
        editor: &mut Editor,
        down: bool,
        p: [f32; 2],
        mut drag: RowDrag,
    ) {
        let Some(tree) = self.parts.tree else {
            self.drag = None;
            return;
        };
        drag.active |= view::dragged(drag.start, p);
        let landing = drag.active.then(|| self.row_landing(editor, p)).flatten();
        if down {
            if drag.active {
                self.scroll_towards(tree, p);
            }
            let shown = landing.map(|l| (l.row, l.place));
            let _ = self.ui.set_list_drop(tree, shown);
            self.drag = Some(Drag::Rows(drag));
            return;
        }
        self.drag = None;
        let _ = self.ui.set_list_drop(tree, None);
        match landing {
            Some(to) => self.perform_action(
                editor,
                EditorAction::NodeReparent {
                    ids: None,
                    parent: to.parent,
                    before: to.before,
                    keep_local: false,
                },
            ),
            None if drag.active => {
                let at = Vec2::new(p[0], p[1]);
                if self.part("assets").is_some_and(|r| r.contains(at)) {
                    let folder = editor.state().asset_folder.trim_matches('/');
                    let path = (!folder.is_empty()).then(|| format!("{folder}/"));
                    let save = EditorAction::PrefabSave {
                        id: None,
                        path,
                        replace: false,
                    };
                    self.perform_action(editor, save);
                }
            }
            None => {
                if let Some(id) = drag.click {
                    self.select(editor, vec![id], SelectMode::Replace);
                }
            }
        }
    }

    /// Scrolls the tree while something is dragged at its upper or lower
    /// edge.
    fn scroll_towards(&mut self, tree: NodeId, p: [f32; 2]) {
        let Some(rect) = self.part("tree") else {
            return;
        };
        let height = self.theme.row_height * self.scale;
        let at = self.tree_scroll();
        let to = if p[1] < rect.y + height * 0.5 {
            at.saturating_sub(1)
        } else if p[1] > rect.y + rect.height - height * 0.5 {
            at + 1
        } else {
            return;
        };
        let _ = self.ui.set_list_scroll(tree, to);
    }

    /// Types a new name over the selected node's row.
    pub(super) fn begin_rename(&mut self, editor: &Editor) {
        let Some(id) = editor.state().primary() else {
            self.status = "select what to rename first".into();
            return;
        };
        if self.tree_row_point(id).is_none() {
            // It is folded away or scrolled off: ask in a dialog.
            let id = id.to_owned();
            self.open_form(editor, "node.rename");
            if let Some(form) = &mut self.form {
                form.set("id", &id);
                form.set("to", &id);
            }
            return;
        }
        self.renaming = Some(id.to_owned());
        self.generation += 1;
    }

    /// Ends renaming; `text` is the new name, if it gets one.
    pub(super) fn end_rename(&mut self, editor: &mut Editor, text: Option<&str>) {
        let Some(id) = self.renaming.take() else {
            return;
        };
        self.generation += 1;
        let Some(to) = text.map(str::trim).filter(|to| !to.is_empty() && *to != id) else {
            return;
        };
        let mentions = {
            let action = EditorAction::NodeRename {
                id: id.clone(),
                to: to.into(),
            };
            self.perform_action(editor, action);
            let result = self.out.performed.last().map(|(_, result)| result);
            // The press that ended it may be on a row, before the next build.
            if let Some(Ok(_)) = result
                && let Some(row) = self.tree_rows.iter_mut().find(|r| r.id == id)
            {
                row.id = to.to_owned();
            }
            let mentions = result.and_then(|r| r.as_ref().ok()?["mentions"].as_array());
            mentions.map_or_else(Vec::new, |all| {
                all.iter().filter_map(|m| m.as_str()).collect::<Vec<_>>()
            })
        };
        if !mentions.is_empty() {
            self.status = format!("Renamed. Still the old name: {}", mentions.join(", "));
        }
    }

    /// Where the field for a new name goes: over the row's label.
    pub(super) fn rename_rect(&self) -> Option<Rect> {
        let id = self.renaming.as_ref()?;
        let rect = self.part("tree")?;
        let at = self.tree_row_point(id)?;
        let row = self.tree_rows.iter().find(|r| r.id == *id)?;
        let height = self.theme.row_height * self.scale;
        let left = (self.theme.padding + row.depth as f32 * INDENT + ICON * 2.0 + 8.0) * self.scale;
        let left = left.min(rect.width * 0.6);
        Some(Rect::new(
            rect.x + left,
            at.y - height / 2.0,
            rect.width - left,
            height,
        ))
    }

    /// Copies the selection, for this editor and as text for others.
    pub(super) fn copy_nodes(&mut self, editor: &mut Editor) -> bool {
        self.perform_action(editor, EditorAction::NodeCopy { ids: None });
        let Some((_, Ok(copied))) = self.out.performed.last() else {
            return false;
        };
        let count = copied["nodes"].as_array().map_or(0, Vec::len);
        let text = serde_json::to_string_pretty(copied).unwrap_or_default();
        self.code.clipboard_set(text);
        self.status = match count {
            1 => "Copied".into(),
            n => format!("Copied {n} nodes"),
        };
        true
    }

    /// Pastes the nodes on the clipboard, or those copied last.
    pub(super) fn paste_nodes(&mut self, editor: &mut Editor) {
        let nodes = self.code.clipboard_get().and_then(|text| {
            let mut value: Value = serde_json::from_str(&text).ok()?;
            serde_json::from_value(value.get_mut("nodes")?.take()).ok()
        });
        let action = EditorAction::NodePaste {
            nodes,
            parent: None,
        };
        self.perform_action(editor, action);
    }

    /// Opens the scene tree's menu at `at`, for the selection.
    pub fn open_context_menu(&mut self, editor: &Editor, at: Vec2) {
        let state = editor.state();
        let ids = &state.selection;
        let mut items = vec![MenuItem::new("Add...", "ui:add").icon("add")];
        if !ids.is_empty() {
            items.push(MenuItem::new("Add inside...", "ui:add:inside"));
        }
        let paste = MenuItem::new("Paste", "ui:paste")
            .shortcut("Ctrl+V")
            .icon("paste");
        if ids.is_empty() {
            items.push(paste.separated());
        } else {
            let [hidden, locked] =
                [&state.hidden, &state.locked].map(|ids| crate::view::id_set(ids));
            let hide = !ids.iter().all(|id| hidden.contains(id.as_str()));
            let lock = !ids.iter().all(|id| locked.contains(id.as_str()));
            let hiding = EditorAction::NodeHide {
                ids: None,
                hidden: hide,
            };
            let locking = EditorAction::NodeLock {
                ids: None,
                locked: lock,
            };
            let out = EditorAction::NodeReparent {
                ids: None,
                parent: None,
                before: None,
                keep_local: false,
            };
            let top = |id: &String| {
                let node = editor.scene().node(id);
                node.is_some_and(|n| n.parent.is_none())
            };
            items.extend([
                MenuItem::new("Rename", "ui:rename")
                    .shortcut("F2")
                    .icon("edit")
                    .enabled(ids.len() == 1)
                    .separated(),
                MenuItem::new(
                    "Duplicate",
                    act_text(EditorAction::NodeDuplicate { ids: None }),
                )
                .shortcut("Ctrl+D"),
                MenuItem::new("Copy", "ui:copy")
                    .shortcut("Ctrl+C")
                    .icon("copy"),
                MenuItem::new("Cut", "ui:cut")
                    .shortcut("Ctrl+X")
                    .icon("cut"),
                paste,
                MenuItem::new("Delete", act_text(EditorAction::NodeDelete { ids: None }))
                    .shortcut("Del")
                    .icon("delete"),
            ]);
            let node = state.primary().and_then(|id| editor.scene().node(id));
            if node.is_some_and(|n| n.instance.is_some()) {
                let open = EditorAction::PrefabOpen {
                    id: None,
                    path: None,
                };
                items.extend([
                    MenuItem::new("Open prefab", act_text(open))
                        .icon("open")
                        .separated(),
                    MenuItem::new(
                        "Unpack prefab",
                        act_text(EditorAction::PrefabUnpack { ids: None }),
                    ),
                ]);
            } else {
                let save = EditorAction::PrefabSave {
                    id: None,
                    path: None,
                    replace: false,
                };
                items.push(
                    MenuItem::new("Save as prefab", act_text(save))
                        .icon("package")
                        .enabled(ids.len() == 1)
                        .separated(),
                );
            }
            items.extend([
                MenuItem::new("Focus", act_text(EditorAction::CameraFocus { ids: None }))
                    .shortcut("F")
                    .separated(),
                MenuItem::new(if hide { "Hide" } else { "Show" }, act_text(hiding)).icon(if hide {
                    "hide"
                } else {
                    "show"
                }),
                MenuItem::new(if lock { "Lock" } else { "Unlock" }, act_text(locking))
                    .icon(if lock { "lock" } else { "unlock" }),
                MenuItem::new("Move to top level", act_text(out)).enabled(!ids.iter().all(top)),
            ]);
        }
        let anchor = Rect::new(at.x, at.y, 0.0, 0.0);
        self.open_menu_near(items, anchor);
    }
}
