//! What each panel shows.
use super::*;

pub(super) struct PanelState<'a> {
    pub(super) tree: &'a mut TreeState,
    pub(super) tree_rows: &'a mut Vec<TreeRow>,
    pub(super) tree_scroll: usize,
    pub(super) revealed: &'a mut Vec<String>,
    pub(super) folded: &'a std::collections::BTreeSet<String>,
    pub(super) link_scale: Option<bool>,
    pub(super) asset_index: &'a mut usize,
    pub(super) asset_items: &'a mut Vec<AssetItem>,
    pub(super) asset_folder: &'a mut Option<String>,
    pub(super) browser: &'a mut Option<AssetBrowser>,
    pub(super) assets_dirty: &'a mut bool,
    pub(super) thumbs: &'a mut BTreeMap<String, u64>,
    pub(super) width: f32,
    pub(super) row: f32,
}

/// A column that fills `parent` and scrolls. It keeps its place while the UI
/// is rebuilt with the same `key`.
pub(super) fn scroll_panel(ui: &mut Ui, parent: NodeId, key: &str) -> NodeId {
    let panel = Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap: 3.0,
        },
        // Beside the scroll bar.
        padding: Edges {
            right: 10.0,
            ..Edges::ZERO
        },
        clip: true,
        scrollable: true,
    };
    let panel = add(ui, parent, panel, LayoutItem::fill());
    let _ = ui.set_key(panel, Some(key.to_owned()));
    panel
}

pub(super) fn build_panel(
    ui: &mut Ui,
    content: NodeId,
    panel: &str,
    editor: &Editor,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    s: PanelState<'_>,
) {
    let row = s.row;
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let state = editor.state();
    match panel {
        VIEWPORT => {
            parts.viewport = Some(add(
                ui,
                content,
                quasar_ui::viewport::viewport_widget(VIEWPORT_KIND, Vec2::new(64.0, 64.0)),
                LayoutItem::fill(),
            ));
        }
        SCENE => scene_panel(ui, content, editor, parts, cmd, s),
        INSPECTOR => {
            let look = inspector::Look {
                folded: s.folded,
                link_scale: s.link_scale,
                row,
                width: s.width - 22.0,
            };
            // Another node is shown from its top.
            let key = format!("scroll:{INSPECTOR}:{}", state.primary().unwrap_or(""));
            let list = scroll_panel(ui, content, &key);
            inspector::build_inspector(ui, list, editor, parts, cmd, &look);
        }
        ASSETS => assets_panel(ui, content, editor, parts, cmd, s),
        CONSOLE => console_panel(ui, content, editor, parts, row),
        HISTORY => history_panel(ui, content, editor, parts, cmd, row),
        PROFILER => profiler_panel(ui, content, editor, row),
        MEMORY => memory_panel(ui, content, editor, row),
        _ => match editor.plugins().panel(panel) {
            Some(p) => {
                let items = (p.build)(editor);
                // Blocks take the height that there is, so nothing scrolls.
                let fills = |item: &PanelItem| matches!(item, PanelItem::Blocks { .. });
                if items.iter().any(fills) {
                    plugin_items(ui, content, &items, parts, cmd, row);
                    return;
                }
                // Plugin panels (a tile palette...) can be taller than
                // their dock: they scroll.
                let scroll = scroll_panel(ui, content, &format!("scroll:{panel}"));
                plugin_items(ui, scroll, &items, parts, cmd, row);
            }
            None => {
                add(
                    ui,
                    content,
                    label(&format!("{panel}: no such panel"), TextStyle::Dim),
                    line,
                );
            }
        },
    }
    for (name, node) in [("input:filter", parts.filter), ("input:name", parts.name)] {
        if let Some(node) = node
            && !parts.named.iter().any(|(n, _)| n == name)
        {
            parts.named.push((name.into(), node));
        }
    }
}

fn scene_panel(
    ui: &mut Ui,
    content: NodeId,
    editor: &Editor,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    s: PanelState<'_>,
) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(s.row));
    let state = editor.state();
    if let Some(before) = editor.scene_before() {
        let name = before.file_name().unwrap_or_default().to_string_lossy();
        let name = name.split('.').next().unwrap_or_default();
        let a = cmd(parts, Command::Act(EditorAction::PrefabClose {}.into()));
        let text = format!("Back to {name}");
        let b = add(ui, content, button(&text, a), line);
        let _ = ui.set_icon(b, Some(quasar_ui::Icon::new("arrow-left").sized(14.0)));
        accent_button(ui, b);
        parts.named.push(("button:Back".into(), b));
    }
    parts.filter = Some(add(
        ui,
        content,
        text_input(&state.filter, "Filter nodes…"),
        line,
    ));
    let items: Vec<TreeItem> = editor
        .scene()
        .nodes
        .iter()
        .map(|n| {
            let label = if n.name.is_empty() || n.name == n.id {
                n.id.clone()
            } else {
                format!("{} ({})", n.name, n.id)
            };
            TreeItem::new(n.id.clone(), n.parent.as_deref(), label)
        })
        .collect();
    s.tree.filter = state.filter.clone();
    if *s.revealed != state.selection {
        s.tree
            .reveal_all(&items, state.selection.iter().map(String::as_str));
    }
    let news = *s.revealed != state.selection;
    s.revealed.clone_from(&state.selection);
    *s.tree_rows = s.tree.rows(&items);
    let (text, looks) = tree::looks(editor, s.tree_rows, ui.theme());
    let selected = state
        .primary()
        .and_then(|p| s.tree_rows.iter().position(|r| r.id == p))
        .unwrap_or(s.tree_rows.len());
    parts.show_row = (news && selected < s.tree_rows.len()).then_some(selected);
    parts.tree = Some(add(
        ui,
        content,
        Widget::List {
            items: text,
            selected,
            scroll: s.tree_scroll.min(s.tree_rows.len().saturating_sub(1)),
            action: None,
        },
        LayoutItem::fill(),
    ));
    if let Some(tree) = parts.tree {
        let _ = ui.set_list_rows(tree, looks);
        let _ = ui.set_pointer_events(tree, true);
    }
    let a = cmd(parts, Command::Add { inside: false });
    let b = add(ui, content, button("Add", a), line);
    let _ = ui.set_icon(b, Some(quasar_ui::Icon::new("add").sized(14.0)));
    accent_button(ui, b);
    parts.named.push(("button:Add".into(), b));
}

fn console_panel(ui: &mut Ui, content: NodeId, editor: &Editor, parts: &mut Parts, row: f32) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let log = editor.log();
    // Moving panels and switching tabs (layout.set) is not news.
    let shown: Vec<_> = log.iter().filter(|e| e.action != "layout.set").collect();
    let items: Vec<UiText> = shown
        .iter()
        .skip(shown.len().saturating_sub(300))
        .map(|e| {
            let args = if e.args.is_null() || e.args == json!({}) {
                String::new()
            } else {
                let text = e.args.to_string();
                if text.chars().count() > 140 {
                    format!(" {}…", text.chars().take(140).collect::<String>())
                } else {
                    format!(" {text}")
                }
            };
            UiText::literal(match &e.error {
                None => format!("✓ {}{args}", e.action),
                Some(err) => format!("✗ {}{args}: {err}", e.action),
            })
        })
        .collect();
    let n = items.len();
    let list = add(
        ui,
        content,
        Widget::List {
            items,
            selected: n,
            scroll: n.saturating_sub(8),
            action: None,
        },
        LayoutItem::fill(),
    );
    parts.console_list = Some(list);
    let input = add(
        ui,
        content,
        text_input("", "action, e.g. camera.zoom factor=0.5"),
        line,
    );
    parts.console = Some(input);
    parts.named.push(("input:console".into(), input));
}

fn history_panel(
    ui: &mut Ui,
    content: NodeId,
    editor: &Editor,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    row: f32,
) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let tools = add(ui, content, hstack(3.0, Edges::ZERO), line);
    for (text, action) in [
        ("Undo", EditorAction::Undo {}),
        ("Redo", EditorAction::Redo {}),
    ] {
        let a = cmd(parts, act(action));
        let b = add(ui, tools, button(text, a), fixed(56.0, row));
        parts.named.push((format!("button:{text}"), b));
    }
    let history = editor.session().history();
    let items: Vec<UiText> = history
        .iter()
        .enumerate()
        .map(|(i, c)| UiText::literal(format!("{:>3}   {}", i + 1, c.summary())))
        .collect();
    let n = items.len();
    add(
        ui,
        content,
        Widget::List {
            items,
            selected: n.saturating_sub(1),
            scroll: n.saturating_sub(8),
            action: None,
        },
        LayoutItem::fill(),
    );
}

fn profiler_panel(ui: &mut Ui, content: NodeId, editor: &Editor, row: f32) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let state = editor.state();
    let st = editor.stats();
    let f = st.frames();
    let a = st.actions();
    let ms = |us: f64| format!("{:.2} ms", us / 1000.0);
    let (frames, redraws) = st.redraws();
    let lines = [
        "Editor frames (CPU, last 240)".to_owned(),
        format!(
            "  mean {}   p99 {}   max {}",
            ms(f.mean),
            ms(f.p99 as f64),
            ms(f.max as f64)
        ),
        format!("  redrawn {redraws} of {frames} frames (idle frames skip drawing)"),
        "Actions (last 240)".to_owned(),
        format!(
            "  mean {}   p99 {}   max {}   (target: under 1 ms)",
            ms(a.mean),
            ms(a.p99 as f64),
            ms(a.max as f64)
        ),
        format!(
            "Play: {:?}, tick {}{}",
            state.play.mode,
            state.play.tick,
            if state.play.process {
                " (own process)"
            } else {
                ""
            }
        ),
    ];
    for l in lines {
        add(ui, content, label(&l, TextStyle::Small), line);
    }
    let items: Vec<UiText> = st
        .recent_actions(40)
        .into_iter()
        .map(|(n, us)| UiText::literal(format!("{:>9}  {n}", ms(us as f64))))
        .collect();
    add(
        ui,
        content,
        Widget::List {
            items,
            selected: 0,
            scroll: 0,
            action: None,
        },
        LayoutItem::fill(),
    );
}

fn memory_panel(ui: &mut Ui, content: NodeId, editor: &Editor, row: f32) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let st = editor.stats();
    let mut lines = Vec::new();
    match st.memory() {
        Some(m) => {
            lines.push(format!(
                "Heap: {} live, {} peak, {} allocations",
                crate::stats::bytes(m.live_bytes),
                crate::stats::bytes(m.peak_bytes),
                m.allocations
            ));
        }
        None => {
            lines.push("Heap: not counted (the binary installs no counting allocator)".to_owned())
        }
    }
    let scene = editor.scene();
    let components: usize = scene.nodes.iter().map(|n| n.components.len()).sum();
    lines.push(format!(
        "Scene: {} nodes, {} components, {} as text",
        scene.nodes.len(),
        components,
        crate::stats::bytes(scene.to_text().len() as u64)
    ));
    lines.push(format!(
        "Undo: {} steps; log: {} actions",
        editor.session().undo_len(),
        editor.log().len()
    ));
    let docs = editor.documents().paths();
    lines.push(format!("Plugin documents open: {}", docs.len()));
    for d in docs.iter().take(8) {
        let dirty = if editor.documents().is_dirty(d) {
            " (changed)"
        } else {
            ""
        };
        lines.push(format!("  {d}{dirty}"));
    }
    if let Some(live) = editor.live_scene() {
        lines.push(format!("Play world: {} nodes", live.nodes.len()));
    }
    for l in lines {
        add(ui, content, label(&l, TextStyle::Small), line);
    }
}
