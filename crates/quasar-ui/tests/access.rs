//! Accessibility (#43): the tree assistive technology reads, and its
//! requests going through the same paths as keys and clicks.
use quasar_ui::{
    AccessRequest, AccessRole, ActionId, Edges, Layer, LayoutItem, Length, MonospaceMeasure,
    PanelLayout, Rect, StackDirection, Tooltip, Ui, UiEvent, UiFrame, UiInput, UiText, UiValue,
    Vec2, Widget,
};

const VIEW: Rect = Rect::new(0.0, 0.0, 400.0, 400.0);

fn frame(ui: &mut Ui, access: Vec<AccessRequest>) -> UiFrame {
    let input = UiInput {
        access,
        ..UiInput::default()
    };
    ui.update(
        &input,
        VIEW,
        1.0,
        Edges::ZERO,
        &MonospaceMeasure,
        1.0 / 60.0,
    )
}

fn stack() -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap: 2.0,
        },
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    }
}

fn row() -> LayoutItem {
    LayoutItem::size(Length::Fill, Length::Fixed(20.0))
}

struct Form {
    ui: Ui,
    ok: quasar_ui::NodeId,
    volume: quasar_ui::NodeId,
    vsync: quasar_ui::NodeId,
    name: quasar_ui::NodeId,
    mode: quasar_ui::NodeId,
    icon: quasar_ui::NodeId,
}

fn form() -> Form {
    let mut ui = Ui::new(quasar_ui::Theme::modern());
    let root = ui.add_root(stack(), LayoutItem::fill(), Layer::Normal, false);
    // A plain layout panel: left out, its children lifted.
    let inner = ui.add_child(root, stack(), LayoutItem::fill()).unwrap();
    let label = Widget::label(UiText::literal("Settings"), quasar_ui::TextStyle::Heading);
    ui.add_child(inner, label, row()).unwrap();
    let volume = Widget::Slider {
        label: UiText::literal("Volume"),
        value: 0.5,
        min: 0.0,
        max: 1.0,
        step: 0.1,
        action: Some(ActionId(2)),
    };
    let volume = ui.add_child(inner, volume, row()).unwrap();
    let vsync = Widget::Checkbox {
        label: UiText::literal("VSync"),
        checked: false,
        action: None,
    };
    let vsync = ui.add_child(inner, vsync, row()).unwrap();
    let name = Widget::TextInput {
        text: "Ada".into(),
        placeholder: UiText::literal("Name"),
        cursor: 3,
        anchor: 3,
        max_len: 16,
        password: false,
        action: None,
    };
    let name = ui.add_child(inner, name, row()).unwrap();
    let mode = Widget::Select {
        label: UiText::literal("Mode"),
        options: vec![UiText::literal("Windowed"), UiText::literal("Fullscreen")],
        selected: 0,
        action: None,
    };
    let mode = ui.add_child(inner, mode, row()).unwrap();
    let icon = Widget::Button {
        text: UiText::literal("⚙"),
        action: Some(ActionId(3)),
    };
    let icon = ui.add_child(inner, icon, row()).unwrap();
    ui.set_access_name(icon, Some("Options".into())).unwrap();
    ui.set_tooltip(icon, Some(Tooltip::text("Opens the options")))
        .unwrap();
    let ok = Widget::Button {
        text: UiText::keyed("ok", "OK"),
        action: Some(ActionId(1)),
    };
    let ok = ui.add_child(inner, ok, row()).unwrap();
    frame(&mut ui, Vec::new());
    Form {
        ui,
        ok,
        volume,
        vsync,
        name,
        mode,
        icon,
    }
}

#[test]
fn the_tree_names_roles_values_and_states() {
    let mut f = form();
    f.ui.set_localized("ok", "Accept");
    frame(&mut f.ui, Vec::new());
    let tree = f.ui.access_tree();
    assert_eq!(
        tree.outline(),
        "label \"Settings\"\nslider \"Volume\" = \"0.5\" [focused]\ncheckbox \"VSync\" [unchecked]\n\
         textbox \"Name\" = \"Ada\"\ncombobox \"Mode\" = \"Windowed\" [closed]\nbutton \"Options\"\nbutton \"Accept\"\n"
    );
    let options = tree.get(f.icon).unwrap();
    assert_eq!(options.description.as_deref(), Some("Opens the options"));
    assert!(options.bounds.width > 0.0 && options.focusable);
    let volume = tree.get(f.volume).unwrap();
    assert_eq!(volume.range.unwrap().max, 1.0);
    assert_eq!(
        tree.find("Mode").unwrap().options,
        ["Windowed", "Fullscreen"]
    );
    assert_eq!(tree.find("Name").unwrap().role, AccessRole::TextInput);
    // Disabled and hidden widgets.
    f.ui.set_enabled(f.vsync, false).unwrap();
    f.ui.set_visible(f.mode, false).unwrap();
    frame(&mut f.ui, Vec::new());
    let tree = f.ui.access_tree();
    assert!(tree.get(f.vsync).unwrap().disabled);
    assert!(tree.get(f.mode).is_none());
}

#[test]
fn requests_act_like_input() {
    let mut f = form();
    let out = frame(&mut f.ui, vec![AccessRequest::Click(f.ok)]);
    assert!(out.events.contains(&UiEvent::Pressed(ActionId(1))));
    assert_eq!(f.ui.focused(), Some(f.ok));
    let out = frame(
        &mut f.ui,
        vec![AccessRequest::SetValue(f.volume, UiValue::Float(2.0))],
    );
    assert!(out.events.contains(&UiEvent::Changed {
        id: f.volume,
        value: UiValue::Float(1.0)
    }));
    assert!(out.events.contains(&UiEvent::Pressed(ActionId(2))));
    let out = frame(&mut f.ui, vec![AccessRequest::Decrement(f.volume)]);
    assert!(
        matches!(out.events.iter().find(|e| matches!(e, UiEvent::Changed { .. })),
        Some(UiEvent::Changed { value: UiValue::Float(v), .. }) if (*v - 0.9).abs() < 1e-4)
    );
    let out = frame(&mut f.ui, vec![AccessRequest::Click(f.vsync)]);
    assert!(out.events.contains(&UiEvent::Changed {
        id: f.vsync,
        value: UiValue::Bool(true)
    }));
    let out = frame(
        &mut f.ui,
        vec![AccessRequest::SetValue(
            f.name,
            UiValue::Text("Grace".into()),
        )],
    );
    assert!(out.events.contains(&UiEvent::TextChanged {
        id: f.name,
        text: "Grace".into()
    }));
    frame(
        &mut f.ui,
        vec![AccessRequest::SetValue(f.mode, UiValue::UInt(1))],
    );
    let tree = f.ui.access_tree();
    assert_eq!(
        tree.get(f.mode).unwrap().value.as_deref(),
        Some("Fullscreen")
    );
    assert_eq!(tree.get(f.name).unwrap().value.as_deref(), Some("Grace"));
    // Out-of-range choices and disabled targets do nothing.
    let out = frame(
        &mut f.ui,
        vec![AccessRequest::SetValue(f.mode, UiValue::UInt(9))],
    );
    assert!(
        !out.events
            .iter()
            .any(|e| matches!(e, UiEvent::Changed { .. }))
    );
    f.ui.set_enabled(f.ok, false).unwrap();
    let out = frame(&mut f.ui, vec![AccessRequest::Click(f.ok)]);
    assert!(out.events.is_empty());
}

#[test]
fn a_click_on_a_choice_opens_its_options() {
    let mut f = form();
    let changed = |frame: &UiFrame| {
        let is_change = |e: &&UiEvent| matches!(e, UiEvent::Changed { .. });
        frame.events.iter().filter(is_change).count()
    };
    let expanded = |f: &Form| f.ui.access_tree().get(f.mode).unwrap().expanded;
    assert_eq!(expanded(&f), Some(false));
    let out = frame(&mut f.ui, vec![AccessRequest::Click(f.mode)]);
    assert_eq!(changed(&out), 0);
    assert_eq!(
        (f.ui.open_select(), expanded(&f)),
        (Some(f.mode), Some(true))
    );
    // Requests work while it is open, and a second click closes it.
    let out = frame(&mut f.ui, vec![AccessRequest::Increment(f.mode)]);
    assert_eq!(changed(&out), 1);
    let out = frame(&mut f.ui, vec![AccessRequest::Click(f.mode)]);
    assert_eq!((changed(&out), f.ui.open_select()), (0, None));
    // Anything else closes it first.
    frame(&mut f.ui, vec![AccessRequest::Click(f.mode)]);
    let out = frame(&mut f.ui, vec![AccessRequest::Click(f.ok)]);
    assert!(out.events.contains(&UiEvent::Pressed(ActionId(1))));
    assert_eq!(f.ui.open_select(), None);
}

#[test]
fn changes_list_only_what_changed() {
    let mut f = form();
    let before = f.ui.access_tree();
    frame(&mut f.ui, Vec::new());
    assert!(f.ui.access_tree().changes_since(&before).is_empty());
    frame(&mut f.ui, vec![AccessRequest::Click(f.vsync)]);
    let after = f.ui.access_tree();
    let changes = after.changes_since(&before);
    let ids: Vec<_> = changes.nodes.iter().map(|n| n.id).collect();
    // The checkbox changed state and took focus from the slider (the
    // first focusable widget).
    assert_eq!(ids, vec![f.volume, f.vsync]);
    assert_eq!(changes.focus, Some(f.vsync));
}

#[test]
fn a_modal_dialog_keeps_requests_inside_it() {
    let mut f = form();
    let dialog =
        f.ui.add_root(stack(), LayoutItem::fill(), Layer::Overlay, true);
    let yes = Widget::Button {
        text: UiText::literal("Yes"),
        action: Some(ActionId(9)),
    };
    let yes = f.ui.add_child(dialog, yes, row()).unwrap();
    f.ui.set_modal(Some(dialog));
    frame(&mut f.ui, Vec::new());
    let tree = f.ui.access_tree();
    assert_eq!(tree.get(dialog).unwrap().role, AccessRole::Dialog);
    assert_eq!(tree.get(dialog).unwrap().children, vec![yes]);
    let out = frame(&mut f.ui, vec![AccessRequest::Click(f.ok)]);
    assert!(!out.events.contains(&UiEvent::Pressed(ActionId(1))));
    let out = frame(&mut f.ui, vec![AccessRequest::Click(yes)]);
    assert!(out.events.contains(&UiEvent::Pressed(ActionId(9))));
}

#[cfg(feature = "accesskit")]
#[test]
fn accesskit_updates_and_requests_round_trip() {
    use quasar_ui::access::{ACCESSKIT_ROOT, AccessBridge};
    let mut f = form();
    let mut bridge = AccessBridge::default();
    let full = bridge.update(&f.ui, "Game", false).unwrap();
    assert!(full.tree.is_some());
    assert_eq!(full.nodes.len(), 8);
    let (_, root) = &full.nodes[0];
    assert_eq!(root.role(), accesskit::Role::Window);
    assert_eq!(full.focus, accesskit::NodeId(ok_kit(&full, "Volume")));
    assert_eq!(full.nodes[0].0, ACCESSKIT_ROOT);
    assert!(bridge.update(&f.ui, "Game", false).is_none());
    let tree = f.ui.access_tree();
    let ok = tree.find("OK").unwrap();
    let click = accesskit::ActionRequest {
        action: accesskit::Action::Click,
        target_tree: accesskit::TreeId::ROOT,
        target_node: accesskit::NodeId(ok_kit(&full, "OK")),
        data: None,
    };
    let requests = bridge.requests(&[click]);
    assert_eq!(requests, vec![AccessRequest::Click(ok.id)]);
    let out = frame(&mut f.ui, requests);
    assert!(out.events.contains(&UiEvent::Pressed(ActionId(1))));
    let set = accesskit::ActionRequest {
        action: accesskit::Action::SetValue,
        target_tree: accesskit::TreeId::ROOT,
        target_node: accesskit::NodeId(ok_kit(&full, "Mode")),
        data: Some(accesskit::ActionData::Value("Fullscreen".into())),
    };
    let requests = bridge.requests(&[set]);
    assert_eq!(
        requests,
        vec![AccessRequest::SetValue(f.mode, UiValue::UInt(1))]
    );
    frame(&mut f.ui, requests);
    let changes = bridge.update(&f.ui, "Game", false).unwrap();
    assert!(changes.tree.is_none());
    assert!(
        changes.nodes.len() <= 3,
        "{} nodes resent",
        changes.nodes.len()
    );
}

#[cfg(feature = "accesskit")]
fn ok_kit(update: &accesskit::TreeUpdate, label: &str) -> u64 {
    update
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some(label))
        .unwrap()
        .0
        .0
}

/// A custom cell that draws two rows of text.
fn text_cell() -> (Ui, quasar_ui::NodeId, quasar_ui::AccessTextArea) {
    use quasar_ui::{AccessTextArea, AccessTextPlace, AccessTextRun};
    let mut ui = Ui::new(quasar_ui::Theme::modern());
    let widget = Widget::Custom {
        kind: 7,
        size: Vec2::new(200.0, 100.0),
        focusable: true,
    };
    let cell = ui.add_root(widget, LayoutItem::default(), Layer::Hud, false);
    let run = |text: &str, y: f32| AccessTextRun {
        text: text.into(),
        bounds: Rect::new(0.0, y, 8.0 * text.len() as f32, 16.0),
        lengths: vec![1; text.len()],
        positions: (0..text.len()).map(|i| 8.0 * i as f32).collect(),
        widths: vec![8.0; text.len()],
        words: vec![0],
        ..AccessTextRun::default()
    };
    let at = |run, character| AccessTextPlace { run, character };
    let area = AccessTextArea {
        runs: vec![run("one\n", 0.0), run("two", 16.0)],
        selection: Some((at(0, 1), at(1, 2))),
    };
    ui.set_access_text(cell, Some(area.clone())).unwrap();
    frame(&mut ui, Vec::new());
    (ui, cell, area)
}

#[test]
fn a_custom_cell_gives_its_text_and_hears_of_selections() {
    let (mut ui, cell, area) = text_cell();
    let tree = ui.access_tree();
    let node = &tree.nodes[&cell];
    assert_eq!(node.text.as_deref(), Some(&area));
    assert_eq!(area.text(), "one\ntwo");
    let (anchor, focus) = area.selection.unwrap();
    let out = frame(
        &mut ui,
        vec![AccessRequest::SelectText(cell, focus, anchor)],
    );
    let heard = out.events.iter().any(|e| {
        matches!(e, UiEvent::TextSelected { anchor: a, focus: f, .. } if (*a, *f) == (focus, anchor))
    });
    assert!(heard, "{:?}", out.events);
}

#[cfg(feature = "accesskit")]
#[test]
fn accesskit_reads_the_rows_of_a_custom_cell() {
    use quasar_ui::access::AccessBridge;
    let (ui, cell, area) = text_cell();
    let mut bridge = AccessBridge::default();
    let full = bridge.update(&ui, "Notes", false).unwrap();
    let runs: Vec<_> = full
        .nodes
        .iter()
        .filter(|(_, n)| n.role() == accesskit::Role::TextRun)
        .collect();
    let texts: Vec<_> = runs.iter().filter_map(|(_, n)| n.value()).collect();
    assert_eq!(texts, ["one\n", "two"]);
    let (id, parent) = full
        .nodes
        .iter()
        .find(|(_, n)| n.children().contains(&runs[0].0))
        .unwrap();
    let selection = *parent.text_selection().unwrap();
    assert_eq!(selection.focus.node, runs[1].0);
    assert_eq!(selection.focus.character_index, 2);
    // The reader selects the same text back.
    let requests = bridge.requests(&[accesskit::ActionRequest {
        action: accesskit::Action::SetTextSelection,
        target_tree: accesskit::TreeId::ROOT,
        target_node: *id,
        data: Some(accesskit::ActionData::SetTextSelection(selection)),
    }]);
    let (anchor, focus) = area.selection.unwrap();
    assert_eq!(
        requests,
        vec![AccessRequest::SelectText(cell, anchor, focus)]
    );
}
