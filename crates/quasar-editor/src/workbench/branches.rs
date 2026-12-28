//! Rows that lie in each other, in a plugin's panel ([`PanelItem::Tree`]).
use super::*;
use crate::plugin::{PanelTree, PanelTreeRow, RowTone};
use quasar_ui::tree::TreeDrop;
use quasar_ui::{Icon, ListRow};

/// How far a row is inset for each level.
const INDENT: f32 = 14.0;
const ICON: f32 = 14.0;
/// The color of [`RowTone::Good`].
const GOOD: Color = Color::rgb(110, 190, 90);

/// A tree on screen.
pub(super) struct Branches {
    item: PanelTree,
    list: NodeId,
}

/// A press on a row, and where it was.
#[derive(Clone, Debug)]
pub(super) struct BranchDrag {
    start: [f32; 2],
    row: String,
    active: bool,
}

/// Where a row that is let go goes.
struct Landing {
    row: usize,
    place: TreeDrop,
    into: String,
    before: Option<String>,
}

pub(super) fn build(ui: &mut Ui, parent: NodeId, item: &PanelTree, parts: &mut Parts, row: f32) {
    let theme = ui.theme().clone();
    let look = |r: &PanelTreeRow| ListRow {
        indent: r.depth as f32 * INDENT,
        icon: Some(Icon::new(r.icon).sized(ICON)),
        color: match r.tone {
            RowTone::Usual => None,
            RowTone::Dim => Some(theme.dim_text),
            RowTone::Good => Some(GOOD),
            RowTone::Bad => Some(theme.danger),
        },
        ..ListRow::default()
    };
    let texts = item.rows.iter().map(|r| UiText::literal(r.label.clone()));
    let list = add(
        ui,
        parent,
        Widget::List {
            items: texts.collect(),
            selected: item.rows.iter().position(|r| r.on).unwrap_or(0),
            scroll: 0,
            action: None,
        },
        LayoutItem::size(Length::Fill, Length::Fixed(row * item.rows.len() as f32)),
    );
    let _ = ui.set_list_rows(list, item.rows.iter().map(look).collect());
    let _ = ui.set_pointer_events(list, true);
    parts.named.push(("branches".into(), list));
    parts.branches = Some(Branches {
        item: item.clone(),
        list,
    });
}

impl Branches {
    /// The row that `row` is directly in.
    fn parent(&self, row: usize) -> Option<usize> {
        let rows = &self.item.rows;
        (0..row).rev().find(|i| rows[*i].depth < rows[row].depth)
    }

    /// The next row that lies beside `row`.
    fn next(&self, row: usize) -> Option<usize> {
        let rows = &self.item.rows;
        let below = (row + 1..rows.len()).find(|i| rows[*i].depth <= rows[row].depth);
        below.filter(|i| rows[*i].depth == rows[row].depth)
    }

    /// Where `dragged` goes when it is let go at `place` of `row`.
    fn landing(&self, dragged: &str, row: usize, place: TreeDrop) -> Option<Landing> {
        let rows = &self.item.rows;
        let into = |row: usize, before: Option<usize>, at: usize, place: TreeDrop| Landing {
            row: at,
            place,
            into: rows[row].name.clone(),
            before: before.map(|i| rows[i].name.clone()),
        };
        let has_inside = rows.get(row + 1).is_some_and(|r| r.depth > rows[row].depth);
        let landing = match place {
            TreeDrop::Into if rows[row].into => into(row, None, row, place),
            TreeDrop::After if rows[row].into && has_inside => into(row, Some(row + 1), row, place),
            TreeDrop::Before => into(self.parent(row)?, Some(row), row, place),
            _ => into(self.parent(row)?, self.next(row), row, TreeDrop::After),
        };
        // Neither into itself nor where it is already.
        let mut above = rows.iter().position(|r| r.name == landing.into);
        while let Some(i) = above {
            if rows[i].name == dragged {
                return None;
            }
            above = self.parent(i);
        }
        let stays = landing.before.as_deref() == Some(dragged);
        (!stays).then_some(landing)
    }
}

fn with(request: &ActionRequest, args: Value) -> ActionRequest {
    let mut request = request.clone();
    if let (Some(all), Value::Object(args)) = (request.args.as_object_mut(), args) {
        all.extend(args);
    }
    request
}

impl Workbench {
    /// Whether the event was one in such a tree.
    pub(super) fn branches_event(&mut self, editor: &mut Editor, event: &UiEvent) -> bool {
        let Some(tree) = &self.parts.branches else {
            return false;
        };
        let select = |row: usize| {
            let row = tree.item.rows.get(row)?;
            let request = with(&tree.item.select, json!({ "node": row.name }));
            Some((row.name.clone(), row.on, request))
        };
        match event {
            // The arrow keys; a press comes as `PointerPressed`.
            UiEvent::Changed {
                id,
                value: UiValue::UInt(row),
            } if *id == tree.list => {
                if let Some((_, false, request)) = select(*row as usize)
                    && !self.pressed
                {
                    self.perform(editor, request);
                }
                true
            }
            UiEvent::PointerPressed {
                id,
                button: PointerButton::Primary,
                position,
                ..
            } if *id == tree.list => {
                let Some(rect) = self.node_rect(*id) else {
                    return true;
                };
                let p = Vec2::new(rect.x + position.x, rect.y + position.y);
                let row = self.ui.list_row_at(*id, p).map(|(row, _)| row);
                if let Some((row, on, request)) = row.and_then(select) {
                    self.drag = Some(Drag::Branch(BranchDrag {
                        start: [p.x, p.y],
                        row,
                        active: false,
                    }));
                    if !on {
                        self.perform(editor, request);
                    }
                }
                true
            }
            _ => false,
        }
    }

    fn branch_landing(&self, dragged: &str, p: [f32; 2]) -> Option<Landing> {
        let tree = self.parts.branches.as_ref()?;
        let rect = self.node_rect(tree.list)?;
        if !rect.contains(Vec2::new(p[0], p[1])) {
            return None;
        }
        let height = rect.height / tree.item.rows.len().max(1) as f32;
        let offset = p[1] - rect.y;
        let row = ((offset / height) as usize).min(tree.item.rows.len().checked_sub(1)?);
        let place = quasar_ui::tree::drop_position(offset - row as f32 * height, height);
        tree.landing(dragged, row, place)
    }

    /// Goes on with a press on a row: past a few pixels it goes along.
    pub(super) fn continue_branch(
        &mut self,
        editor: &mut Editor,
        down: bool,
        p: [f32; 2],
        mut drag: BranchDrag,
    ) {
        let Some(tree) = &self.parts.branches else {
            self.drag = None;
            return;
        };
        let (list, shift) = (tree.list, tree.item.shift.clone());
        drag.active |= view::dragged(drag.start, p);
        let landing = drag.active.then(|| self.branch_landing(&drag.row, p));
        let landing = landing.flatten();
        if down {
            let shown = landing.map(|l| (l.row, l.place));
            let _ = self.ui.set_list_drop(list, shown);
            self.drag = Some(Drag::Branch(drag));
            return;
        }
        self.drag = None;
        let _ = self.ui.set_list_drop(list, None);
        if let Some(to) = landing {
            let args = json!({"node": drag.row, "into": to.into, "before": to.before});
            self.perform(editor, with(&shift, args));
        }
    }
}
