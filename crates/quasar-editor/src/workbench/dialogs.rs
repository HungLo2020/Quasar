//! The dialogs: forms, help, and what to do with unsaved work.
use super::*;

/// The guide on the web.
pub(super) const GUIDE: &str = "https://hunglo2020.github.io/Quasar/";

/// What a dialog that is only to be read shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Help {
    Shortcuts,
    About,
    /// A title and its lines ([`Workbench::tell`]).
    Told(String, Vec<String>),
}

/// What to do about unsaved work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Answer {
    Save,
    Discard,
    Cancel,
}

/// The open question about unsaved work.
#[derive(Clone, Debug)]
pub(super) struct Ask {
    pub(super) leaving: Leaving,
    pub(super) lost: Vec<crate::unsaved::Unsaved>,
    /// Why saving failed.
    pub(super) error: Option<String>,
}

/// The box of a dialog in the upper middle of the window, over a dim
/// backdrop that takes the clicks behind it.
pub(super) fn dialog(ui: &mut Ui, rect: Rect, width: f32, height: f32) -> NodeId {
    let backdrop = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        },
        LayoutItem::fill(),
        Layer::Overlay,
        true,
    );
    ui.set_modal(Some(backdrop));
    let _ = ui.set_style(
        backdrop,
        Some(NodeStyle::filled(quasar_ui::Color::rgba(0, 0, 0, 110))),
    );
    let dialog = add(
        ui,
        backdrop,
        vstack(6.0, Edges::all(12.0)),
        LayoutItem {
            width: Length::Fixed(width),
            height: Length::Fixed(height),
            offset: Vec2::new(
                (rect.width - width) / 2.0,
                (rect.height * 0.22).max(MENU_HEIGHT + 8.0),
            ),
            ..LayoutItem::auto()
        },
    );
    let theme = ui.theme().clone();
    let _ = ui.set_style(
        dialog,
        Some(NodeStyle {
            background: Some(theme.panel_alt),
            border: Some(quasar_ui::Border {
                width: 1.0,
                color: theme.accent,
            }),
            radius: 6.0,
            ..NodeStyle::default()
        }),
    );
    dialog
}

/// The dialog for an action's arguments: a field per argument, the error,
/// Cancel and the action's button.
pub(super) fn build_form(
    ui: &mut Ui,
    form: &crate::form::Form,
    rect: Rect,
    row: f32,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
) {
    use crate::form::FormKind;
    let width = (rect.width * 0.4).clamp(420.0, 620.0);
    let extra = usize::from(form.error.is_some()) + 2 * usize::from(!form.description.is_empty());
    let height =
        row * (form.fields.len() + extra + 2) as f32 + 6.0 * (form.fields.len() + 4) as f32 + 24.0;
    let dialog = dialog(ui, rect, width, height);
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    add(ui, dialog, label(&form.title, TextStyle::Heading), line);
    if !form.description.is_empty() {
        add(
            ui,
            dialog,
            Widget::wrapped_label(UiText::literal(&form.description), TextStyle::Small, None),
            LayoutItem::size(Length::Fill, Length::Fixed(row * 2.0)),
        );
    }
    let label_width = 124.0;
    for (i, field) in form.fields.iter().enumerate() {
        let r = add(ui, dialog, hstack(6.0, Edges::ZERO), line);
        let name = if field.required {
            format!("{} *", field.label)
        } else {
            field.label.clone()
        };
        add(
            ui,
            r,
            label(&name, TextStyle::Small),
            fixed(label_width, row).with_align(quasar_ui::Align::Center),
        );
        let input = match &field.kind {
            FormKind::Choice(options) => add(
                ui,
                r,
                Widget::Select {
                    label: UiText::literal(""),
                    options: options.iter().map(UiText::literal).collect(),
                    selected: field.choice.min(options.len().saturating_sub(1)),
                    action: None,
                },
                LayoutItem::fill(),
            ),
            FormKind::Bool => add(
                ui,
                r,
                Widget::Checkbox {
                    label: UiText::literal(""),
                    checked: field.choice == 1,
                    action: None,
                },
                LayoutItem::fill(),
            ),
            _ => add(
                ui,
                r,
                text_input(&field.text, &field.hint),
                LayoutItem::fill(),
            ),
        };
        if !field.hint.is_empty() {
            let _ = ui.set_tooltip(input, Some(quasar_ui::Tooltip::text(field.hint.clone())));
        }
        parts.form_inputs.push((input, i));
        parts.named.push((format!("form:{}", field.key), input));
    }
    if let Some(error) = &form.error {
        let e = add(ui, dialog, label(error, TextStyle::Small), line);
        let _ = ui.set_text_color(e, Some(quasar_ui::Color::rgb(240, 110, 100)));
    }
    let buttons = add(ui, dialog, hstack(8.0, Edges::ZERO), line);
    add(ui, buttons, Widget::Spacer, LayoutItem::fill());
    let a = cmd(parts, Command::FormCancel);
    let b = add(ui, buttons, button("Cancel", a), fixed(96.0, row));
    parts.named.push(("button:form cancel".into(), b));
    let a = cmd(parts, Command::FormSubmit);
    let b = add(ui, buttons, button(&form.button, a), fixed(150.0, row));
    accent_button(ui, b);
    parts.named.push(("button:form submit".into(), b));
}

/// The dialog of a Help menu entry.
pub(super) fn build_help(
    ui: &mut Ui,
    help: &Help,
    editor: &Editor,
    rect: Rect,
    row: f32,
    close: ActionId,
) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let (title, rows): (&str, Vec<(String, String)>) = match help {
        Help::Shortcuts => {
            let own = editor.state().shortcuts.iter();
            let built_in = SHORTCUTS.iter().map(|(what, keys)| (*what, *keys));
            let own = own.map(|(chord, line)| (line.as_str(), chord.as_str()));
            let all = built_in.chain(own);
            (
                "Keyboard shortcuts",
                all.map(|(a, b)| (a.to_owned(), b.to_owned())).collect(),
            )
        }
        Help::Told(title, lines) => {
            let height = row * (2 + 3 * lines.len()) as f32 + 24.0 + 6.0 * lines.len() as f32;
            let dialog = dialog(ui, rect, 620.0, height);
            add(ui, dialog, label(title, TextStyle::Heading), line);
            for text in lines {
                let text = Widget::wrapped_label(UiText::literal(text), TextStyle::Body, None);
                let item = LayoutItem::size(Length::Fill, Length::Fixed(row * 3.0));
                add(ui, dialog, text, item);
            }
            help_close(ui, dialog, close, row);
            return;
        }
        Help::About => {
            let project = editor.project_root().map(|r| r.display().to_string());
            (
                "About Quasar",
                vec![
                    ("Quasar".into(), env!("CARGO_PKG_VERSION").into()),
                    (
                        "Project".into(),
                        project.unwrap_or_else(|| "none".to_owned()),
                    ),
                    ("Guide".into(), GUIDE.into()),
                ],
            )
        }
    };
    let height = row * (rows.len() + 2) as f32 + 6.0 * (rows.len() + 2) as f32 + 24.0;
    let dialog = dialog(ui, rect, 560.0, height);
    add(ui, dialog, label(title, TextStyle::Heading), line);
    for (what, keys) in &rows {
        let r = add(ui, dialog, hstack(6.0, Edges::ZERO), line);
        let left = fixed(250.0, row).with_align(quasar_ui::Align::Center);
        add(ui, r, label(what, TextStyle::Body), left);
        let right = LayoutItem::size(Length::Fill, Length::Fixed(row));
        let right = right.with_align(quasar_ui::Align::Center);
        add(ui, r, label(keys, TextStyle::Dim), right);
    }
    help_close(ui, dialog, close, row);
}

fn help_close(ui: &mut Ui, dialog: NodeId, close: ActionId, row: f32) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let buttons = add(ui, dialog, hstack(8.0, Edges::ZERO), line);
    add(ui, buttons, Widget::Spacer, LayoutItem::fill());
    let b = add(ui, buttons, button("Close", close), fixed(96.0, row));
    accent_button(ui, b);
}

/// Performs a request of the code panels, unless it loses unsaved work: that
/// is asked about first.
pub(super) fn perform_or_ask(
    editor: &mut Editor,
    request: ActionRequest,
    done: &mut Vec<(ActionRequest, Result<Value, String>)>,
    leaving: &mut Vec<Leaving>,
) {
    let ask = Leaving::Perform(request.clone());
    if ask.loses(editor).is_empty() {
        let result = editor.perform(request.clone());
        done.push((request, result));
    } else {
        leaving.push(ask);
    }
}

/// The dialog that asks before unsaved work is lost ([`crate::unsaved`]).
pub(super) fn build_unsaved(
    ui: &mut Ui,
    ask: &Ask,
    rect: Rect,
    row: f32,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
) {
    const SHOWN: usize = 6;
    let width = (rect.width * 0.4).clamp(420.0, 560.0);
    let more = ask.lost.len().saturating_sub(SHOWN);
    let lines = ask.lost.len().min(SHOWN) + usize::from(more > 0);
    let height = row * (lines + 3 + usize::from(ask.error.is_some())) as f32 + 60.0;
    let dialog = dialog(ui, rect, width, height);
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    add(
        ui,
        dialog,
        label(ask.leaving.question(), TextStyle::Heading),
        line,
    );
    add(
        ui,
        dialog,
        label("These have changes that are not saved:", TextStyle::Body),
        line,
    );
    for item in ask.lost.iter().take(SHOWN) {
        let text = format!("    {}", item.title());
        add(ui, dialog, label(&text, TextStyle::Body), line);
    }
    if more > 0 {
        let text = format!("    and {more} more");
        add(ui, dialog, label(&text, TextStyle::Dim), line);
    }
    if let Some(error) = &ask.error {
        let e = add(ui, dialog, label(error, TextStyle::Small), line);
        let _ = ui.set_text_color(e, Some(quasar_ui::Color::rgb(240, 110, 100)));
    }
    let buttons = add(ui, dialog, hstack(8.0, Edges::ZERO), line);
    let a = cmd(parts, Command::Leave(Answer::Discard));
    let b = add(ui, buttons, button("Don't save", a), fixed(110.0, row));
    parts.named.push(("button:unsaved discard".into(), b));
    add(ui, buttons, Widget::Spacer, LayoutItem::fill());
    let a = cmd(parts, Command::Leave(Answer::Cancel));
    let b = add(ui, buttons, button("Cancel", a), fixed(96.0, row));
    parts.named.push(("button:unsaved cancel".into(), b));
    let a = cmd(parts, Command::Leave(Answer::Save));
    let b = add(ui, buttons, button("Save", a), fixed(120.0, row));
    accent_button(ui, b);
    parts.named.push(("button:unsaved save".into(), b));
}

impl Workbench {
    /// Opens a form for `action`'s arguments (New component, New system, Add
    /// field, and any palette action that needs arguments).
    pub fn open_form(&mut self, editor: &Editor, action: &str) {
        let Some(info) = editor.actions().into_iter().find(|a| a.name == action) else {
            self.status = format!("no action {action}");
            self.generation += 1;
            return;
        };
        let Some(mut form) =
            crate::form::Form::for_action(&info.name, &info.description, &info.args)
        else {
            self.status = format!("{action} takes no arguments: run it from the palette");
            self.generation += 1;
            return;
        };
        if action == "preferences.set" {
            form.title = "Preferences".into();
            form.button = "Save".into();
            let order = crate::prefs::shown(editor).map(|(key, _)| key);
            form.fields
                .sort_by_key(|f| order.iter().position(|k| *k == f.key));
            form = form.with_choices("ui_scale", crate::prefs::sizes(editor));
            for (key, value) in crate::prefs::shown(editor) {
                form.set(key, &value);
            }
        }
        if action == "scene.open"
            && let Some(root) = editor.project_root()
        {
            let scenes: Vec<String> = crate::refs::scene_files(root)
                .iter()
                .filter_map(|p| p.strip_prefix(root).ok())
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .collect();
            if !scenes.is_empty() {
                form = form.with_choices("path", scenes);
            }
        }
        // Arguments that are pictures of the asset folder.
        let properties = info.args["properties"].as_object();
        for (key, about) in properties.into_iter().flatten() {
            if about["format"] == "picture" {
                let assets = AssetBrowser::new(editor.assets_root());
                let pictures = assets.entries().iter().map(|e| e.path.clone());
                let mut pictures: Vec<String> =
                    pictures.filter(|p| crate::assets::is_picture(p)).collect();
                let needed = info.args["required"].as_array();
                if !pictures.is_empty() && !needed.is_some_and(|r| r.contains(&json!(key))) {
                    pictures.insert(0, String::new());
                }
                form = form.with_choices(key, pictures);
            }
        }
        #[cfg(feature = "animation")]
        if action == "timeline.track.add" {
            form = form.with_choices("track", crate::tools::timeline::free_tracks(editor));
        }
        #[cfg(feature = "behaviour-trees")]
        if action == "tree.add" {
            let mut actions = crate::tools::trees::action_names(editor);
            actions.insert(0, String::new());
            form = form.with_choices("action", actions);
        }
        if action == "particles.new" {
            let flat = editor.state().camera.mode == ViewMode::TwoD;
            form.set("flat", &flat.to_string());
        }
        if action == "code.field.add" {
            let mut components = editor.schema().components();
            components.retain(|c| crate::about::about(c).is_none());
            form = form.with_choices("component", components);
            if let Some(selected) = editor
                .state()
                .primary()
                .and_then(|id| editor.scene().node(id))
                .and_then(|n| {
                    n.components
                        .keys()
                        .find(|c| crate::about::about(c).is_none())
                        .cloned()
                })
            {
                form.set("component", &selected);
            }
        }
        self.form = Some(form);
        self.form_focus = 0;
        self.generation += 1;
    }

    /// Shows `lines` in a dialog until the person closes it.
    pub fn tell(&mut self, title: &str, lines: Vec<String>) {
        self.help = Some(Help::Told(title.to_owned(), lines));
        self.generation += 1;
    }

    /// Closes the window, or asks first when something is unsaved. True
    /// when it may close now.
    pub fn request_quit(&mut self, editor: &mut Editor) -> bool {
        self.leave(editor, Leaving::Quit);
        self.out.quit
    }

    /// Goes ahead with `leaving`, or asks first when it loses unsaved work.
    pub(super) fn leave(&mut self, editor: &mut Editor, leaving: Leaving) {
        match leaving {
            Leaving::Perform(request) => self.perform(editor, request),
            Leaving::Quit => {
                let lost = leaving.loses(editor);
                if lost.is_empty() {
                    self.out.quit = true;
                } else {
                    self.ask_first(leaving, lost);
                }
            }
        }
    }

    pub(super) fn ask_first(&mut self, leaving: Leaving, lost: Vec<crate::unsaved::Unsaved>) {
        self.ask = Some(Ask {
            leaving,
            lost,
            error: None,
        });
        self.generation += 1;
    }

    /// Whether the window asks about unsaved work.
    pub fn asks_to_save(&self) -> bool {
        self.ask.is_some()
    }

    pub(super) fn answer(&mut self, editor: &mut Editor, answer: Answer) {
        use crate::unsaved::UnsavedKind;
        let Some(mut ask) = self.ask.take() else {
            return;
        };
        self.generation += 1;
        match answer {
            Answer::Cancel => {}
            Answer::Discard => match ask.leaving.without_saving() {
                Some(request) => self.perform(editor, request),
                None => {
                    editor.drop_recovery_copies();
                    self.out.quit = true;
                }
            },
            Answer::Save => {
                let new = |u: &&crate::unsaved::Unsaved| u.path.is_empty();
                if ask.lost.iter().any(|u| new(&u)) {
                    // It needs a name first; what was asked goes on after.
                    self.open_form(editor, "scene.save");
                    self.after_save = Some(ask.leaving);
                    return;
                }
                let mut failed = None;
                for item in &ask.lost {
                    let request = match item.kind {
                        UnsavedKind::Scene => SAVE.into(),
                        UnsavedKind::Document => {
                            ActionRequest::new("doc.save", json!({"path": item.path}))
                        }
                        UnsavedKind::Code => {
                            ActionRequest::new("code.save", json!({"path": item.path}))
                        }
                    };
                    if let Err(e) = self.perform_now(editor, request) {
                        failed = Some(e);
                    }
                }
                match failed {
                    None => self.leave(editor, ask.leaving),
                    Some(e) => {
                        ask.lost = ask.leaving.loses(editor);
                        ask.error = Some(e);
                        self.ask = Some(ask);
                    }
                }
            }
        }
    }

    /// The open form, if any.
    pub fn form(&self) -> Option<&crate::form::Form> {
        self.form.as_ref()
    }

    /// Fills a field of the open form (for agents and tests).
    pub fn form_set(&mut self, key: &str, value: &str) {
        if let Some(form) = &mut self.form {
            form.set(key, value);
            self.generation += 1;
        }
    }

    /// Performs the open form's action; on an error the form stays open and
    /// shows it.
    pub fn submit_form(&mut self, editor: &mut Editor) {
        let Some(form) = self.form.clone() else {
            return;
        };
        self.generation += 1;
        let args = match form.args() {
            Ok(args) => args,
            Err(e) => {
                if let Some(f) = &mut self.form {
                    f.error = Some(e);
                }
                return;
            }
        };
        let request = ActionRequest::new(form.action.clone(), args);
        let leaving = Leaving::Perform(request.clone());
        if !leaving.loses(editor).is_empty() {
            self.form = None;
            self.leave(editor, leaving);
            return;
        }
        match self.perform_now(editor, request) {
            Ok(()) => {
                self.form = None;
                if let Some(leaving) = self.after_save.take() {
                    self.leave(editor, leaving);
                }
            }
            Err(e) => {
                if let Some(f) = &mut self.form {
                    f.error = Some(e);
                }
            }
        }
    }

    /// Something in one of the open form's fields. False for the rest.
    pub(super) fn form_event(&mut self, editor: &mut Editor, event: &UiEvent) -> bool {
        let (UiEvent::TextChanged { id, .. }
        | UiEvent::Changed { id, .. }
        | UiEvent::Submitted { id, .. }) = event
        else {
            return false;
        };
        let id = *id;
        let Some(&(_, i)) = self.parts.form_inputs.iter().find(|(n, _)| *n == id) else {
            return false;
        };
        match event {
            UiEvent::TextChanged { text, .. } => {
                // The form holds the text, not the field.
                self.ui.set_edited(id, false);
                if let Some(f) = self.form.as_mut().and_then(|f| f.fields.get_mut(i)) {
                    f.text = text.clone();
                }
                self.form_focus = i;
            }
            UiEvent::Changed { value, .. } => {
                if let Some(f) = self.form.as_mut().and_then(|f| f.fields.get_mut(i)) {
                    f.choice = match value {
                        UiValue::UInt(v) => *v as usize,
                        UiValue::Bool(b) => usize::from(*b),
                        _ => f.choice,
                    };
                }
                self.form_focus = i;
            }
            UiEvent::Submitted { .. } => {
                self.submit_form(editor);
            }
            _ => {}
        }
        true
    }
}
