//! The command palette.
use super::*;

/// Actions matching a palette search, best first: names that start with
/// the text, then names that contain it, then descriptions that do.
pub fn palette_matches(actions: &[crate::ActionInfo], text: &str) -> Vec<crate::ActionInfo> {
    let word = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut scored: Vec<(u8, &crate::ActionInfo)> = actions
        .iter()
        .filter_map(|a| {
            let name = a.name.to_ascii_lowercase();
            let score = if word.is_empty() || name.starts_with(&word) {
                0
            } else if name.contains(&word) {
                1
            } else if a.description.to_ascii_lowercase().contains(&word) {
                2
            } else {
                return None;
            };
            Some((score, a))
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    scored.into_iter().map(|(_, a)| a.clone()).collect()
}

/// Required argument names of an action.
fn required_args(info: &crate::ActionInfo) -> Vec<String> {
    info.args
        .get("required")
        .and_then(Value::as_array)
        .map(|r| {
            r.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

impl Workbench {
    /// Opens the command palette (Ctrl+Shift+P or F1): every action of the
    /// editor and its plugins, searchable; Enter runs the first match, or a
    /// typed line such as `camera.zoom factor=0.5`.
    pub fn open_palette(&mut self) {
        self.palette = Some(String::new());
        self.generation += 1;
    }

    pub fn close_palette(&mut self) {
        self.palette = None;
        self.generation += 1;
    }

    pub fn palette_open(&self) -> bool {
        self.palette.is_some()
    }

    /// Runs a palette choice: the action if it needs no arguments,
    /// otherwise its name in the palette for the arguments.
    pub(super) fn choose(&mut self, editor: &mut Editor, info: crate::ActionInfo) {
        let required = required_args(&info);
        if required.is_empty() {
            self.palette = None;
            self.perform(editor, ActionRequest::new(info.name.clone(), json!({})));
        } else if crate::form::Form::for_action(&info.name, &info.description, &info.args).is_some()
        {
            self.palette = None;
            self.open_form(editor, &info.name);
        } else {
            self.palette = Some(format!("{} ", info.name));
            self.status = format!(
                "{} needs {}: type them as key=value",
                info.name,
                required.join(", ")
            );
        }
        self.generation += 1;
    }

    pub(super) fn submit_palette(&mut self, editor: &mut Editor, text: &str) {
        let text = text.trim();
        if text.contains(char::is_whitespace) || text.starts_with('{') {
            match ActionRequest::parse_command(text) {
                Ok(request) => {
                    self.palette = None;
                    self.perform(editor, request);
                }
                Err(e) => self.status = format!("palette: {e}"),
            }
            self.generation += 1;
            return;
        }
        if let Some(exact) = editor.actions().into_iter().find(|a| a.name == text) {
            return self.choose(editor, exact);
        }
        match palette_matches(&editor.actions(), text).into_iter().next() {
            Some(first) => self.choose(editor, first),
            None => {
                self.status = format!("no action matches '{text}'");
                self.generation += 1;
            }
        }
    }

    /// The palette over the window, while it is open.
    pub(super) fn build_palette(&mut self, ui: &mut Ui, editor: &Editor, parts: &mut Parts) {
        let Some(text) = &self.palette else {
            return;
        };
        let (rect, row) = (self.rect, self.theme.row_height);
        self.palette_items = palette_matches(&editor.actions(), text);
        let shown = self.palette_items.len().min(14);
        let width = (rect.width * 0.5).clamp(320.0, 720.0);
        let height = row * (shown as f32 + 2.0) + 16.0;
        let pal = ui.add_root(
            vstack(4.0, Edges::all(6.0)),
            LayoutItem {
                width: Length::Fixed(width),
                height: Length::Fixed(height),
                offset: Vec2::new((rect.width - width) / 2.0, MENU_HEIGHT + 8.0),
                ..LayoutItem::auto()
            },
            Layer::Overlay,
            false,
        );
        let theme = ui.theme().clone();
        let _ = ui.set_style(
            pal,
            Some(NodeStyle {
                background: Some(theme.panel_alt),
                border: Some(quasar_ui::Border {
                    width: 1.0,
                    color: theme.accent,
                }),
                radius: 4.0,
                ..NodeStyle::default()
            }),
        );
        let input = add(
            ui,
            pal,
            text_input(text, "type an action, or name key=value ..."),
            LayoutItem::size(Length::Fill, Length::Fixed(row)),
        );
        let items: Vec<UiText> = self.palette_items[..shown]
            .iter()
            .map(|a| UiText::literal(format!("{}  —  {}", a.name, a.description)))
            .collect();
        let list = add(
            ui,
            pal,
            Widget::List {
                items,
                selected: 0,
                scroll: 0,
                action: None,
            },
            LayoutItem::fill(),
        );
        parts.palette_input = Some(input);
        parts.palette_list = Some(list);
        parts.named.push(("input:palette".into(), input));
        parts.named.push(("palette".into(), list));
    }
}
