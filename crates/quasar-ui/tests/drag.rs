//! Drag and drop without holding a button: with clicks and with keys.
use quasar_ui::{
    ActionId, DragPayload, DropTarget, Edges, FocusNavigation, Layer, LayoutItem, Length,
    Modifiers, MonospaceMeasure, NodeId, PanelLayout, PointerButton, Rect, StackDirection, Theme,
    Ui, UiEvent, UiFrame, UiInputEvent, UiKey, UiText, Vec2, Widget,
};

const CARD: u64 = 1;
const COIN: u64 = 2;
use PointerButton::{Primary, Secondary};

fn row(gap: f32) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Horizontal,
            gap,
        },
        padding: Edges::ZERO,
        clip: false,
        scrollable: false,
    }
}

/// Four places of 40 by 40 in a row, with 20 between them, and a button. In
/// the first is a card, in the second another. The last takes only coins.
struct Table {
    ui: Ui,
    places: Vec<NodeId>,
    cards: Vec<NodeId>,
    button: NodeId,
}

fn table() -> Table {
    let mut ui = Ui::new(Theme::modern());
    ui.set_focus_navigation(FocusNavigation::Directional);
    ui.set_click_to_carry(true);
    let root = ui.add_root(row(20.0), LayoutItem::fill(), Layer::Normal, false);
    let size = LayoutItem::size(Length::fixed(40.0), Length::fixed(40.0));
    let places: Vec<_> = [CARD, CARD, CARD, COIN]
        .iter()
        .map(|kind| {
            let place = ui.add_child(root, row(0.0), size).unwrap();
            let target = DropTarget::kinds([*kind]);
            ui.set_drop_target(place, Some(target)).unwrap();
            place
        })
        .collect();
    let cards = (0..2)
        .map(|i| {
            let card = ui.add_child(places[i], Widget::Spacer, size).unwrap();
            let payload = DragPayload::new(CARD, i as u64);
            ui.set_drag_source(card, Some(payload)).unwrap();
            card
        })
        .collect();
    let button = Widget::Button {
        text: UiText::literal("Go"),
        action: Some(ActionId(9)),
    };
    let button = ui.add_child(root, button, size).unwrap();
    let mut table = Table {
        ui,
        places,
        cards,
        button,
    };
    table.send(&[]);
    table
}

impl Table {
    fn send(&mut self, events: &[UiInputEvent]) -> UiFrame {
        let view = Rect::new(0.0, 0.0, 400.0, 300.0);
        let measure = &MonospaceMeasure;
        (self.ui).apply_events(events, view, 1.0, Edges::ZERO, measure, 0.016)
    }
    fn go(&mut self, x: f32) -> UiFrame {
        self.send(&[UiInputEvent::PointerMoved(Vec2::new(x, 20.0))])
    }
    fn button(&mut self, button: PointerButton, pressed: bool) -> UiFrame {
        self.send(&[UiInputEvent::Button { button, pressed }])
    }
    fn click(&mut self, x: f32, button: PointerButton) -> Vec<UiEvent> {
        self.go(x);
        let mut events = self.button(button, true).events;
        events.extend(self.button(button, false).events);
        events
    }
    fn key(&mut self, key: UiKey) -> Vec<UiEvent> {
        self.key_with(key, Modifiers::NONE)
    }
    fn key_with(&mut self, key: UiKey, modifiers: Modifiers) -> Vec<UiEvent> {
        self.send(&[UiInputEvent::Key { key, modifiers }]).events
    }
}

/// The drops among `events`: the target, the button and where.
fn drops(events: &[UiEvent]) -> Vec<(Option<NodeId>, PointerButton, Vec2, bool)> {
    let drops = events.iter().filter_map(|e| match e {
        UiEvent::Dropped {
            target,
            button,
            position,
            carried,
            ..
        } => Some((*target, *button, *position, *carried)),
        _ => None,
    });
    drops.collect()
}

fn started(events: &[UiEvent]) -> Option<(NodeId, PointerButton)> {
    events.iter().find_map(|e| match e {
        UiEvent::DragStarted { source, button, .. } => Some((*source, *button)),
        _ => None,
    })
}

fn is_cancelled(events: &[UiEvent]) -> bool {
    let mut events = events.iter();
    events.any(|e| matches!(e, UiEvent::DragCancelled { .. }))
}

#[test]
fn a_click_picks_up_and_the_next_puts_down() {
    let mut t = table();
    assert_eq!(
        started(&t.click(20.0, Secondary)),
        Some((t.cards[0], Secondary))
    );
    assert!(t.ui.drag().unwrap().carried);
    t.go(140.0);
    let drag = t.ui.drag().unwrap();
    assert_eq!((drag.over, drag.pointer.x), (Some(t.places[2]), 140.0));
    let events = t.click(140.0, Primary);
    let at = Vec2::new(140.0, 20.0);
    assert_eq!(drops(&events), [(Some(t.places[2]), Primary, at, true)]);
    // The click that puts down does not pick up what is there.
    t.click(20.0, Primary);
    let events = t.click(80.0, Primary);
    assert_eq!(drops(&events).len(), 1);
    assert_eq!(started(&events), None);
    assert!(t.ui.drag().is_none());
}

#[test]
fn putting_down_does_not_click_what_is_there() {
    let mut t = table();
    t.click(20.0, Primary);
    let events = t.click(260.0, Primary);
    assert_eq!(drops(&events)[0].0, None);
    let pressed = UiEvent::Pressed(ActionId(9));
    assert!(!events.contains(&pressed), "{events:?}");
    assert!(t.click(260.0, Primary).contains(&pressed));
}

#[test]
fn a_held_drag_ends_with_the_button_or_waits_where_it_began() {
    let mut t = table();
    t.go(20.0);
    t.button(Primary, true);
    assert_eq!(started(&t.go(80.0).events), Some((t.cards[0], Primary)));
    assert!(!t.ui.drag().unwrap().carried);
    let events = t.button(Primary, false).events;
    let at = Vec2::new(80.0, 20.0);
    assert_eq!(drops(&events), [(Some(t.places[1]), Primary, at, false)]);
    // A click by an unsteady hand.
    t.go(20.0);
    t.button(Primary, true);
    t.go(30.0);
    assert_eq!(drops(&t.button(Primary, false).events), []);
    assert!(t.ui.drag().unwrap().carried);
}

#[test]
fn keys_pick_up_carry_and_put_down() {
    let mut t = table();
    // Tab goes to what can be picked up and to the button, not to places.
    let stops: Vec<_> = (0..3)
        .map(|_| {
            t.key(UiKey::Next);
            t.ui.focused().unwrap()
        })
        .collect();
    assert_eq!(stops, [t.cards[1], t.button, t.cards[0]]);
    let events = t.key(UiKey::Activate);
    assert_eq!(started(&events), Some((t.cards[0], Primary)));
    // Now it goes to the places that take a card.
    t.key(UiKey::Right);
    assert_eq!(t.ui.focused(), Some(t.places[1]));
    t.key(UiKey::Next);
    assert_eq!(t.ui.focused(), Some(t.places[2]));
    t.key(UiKey::Right);
    assert_eq!(t.ui.focused(), Some(t.places[2]));
    assert_eq!(t.ui.drag().unwrap().over, Some(t.places[2]));
    let events = t.key(UiKey::Activate);
    let middle = Vec2::new(140.0, 20.0);
    assert_eq!(drops(&events), [(Some(t.places[2]), Primary, middle, true)]);
    // The game moves nothing, so the focus waits there, and goes on.
    t.send(&[]);
    assert_eq!(t.ui.focused(), Some(t.places[2]));
    t.key(UiKey::Left);
    assert_eq!(t.ui.focused(), Some(t.cards[1]));
    // Ctrl is the other button.
    let events = t.key_with(UiKey::Activate, Modifiers::CONTROL);
    assert_eq!(started(&events), Some((t.cards[1], Secondary)));
    // Right away it goes back.
    let events = t.key(UiKey::Activate);
    assert_eq!(drops(&events)[0].0, Some(t.places[1]));
}

#[test]
fn the_focus_follows_what_was_put_down() {
    let mut t = table();
    t.ui.focus(Some(t.cards[0]));
    t.key(UiKey::Activate);
    t.key(UiKey::Right);
    t.key(UiKey::Activate);
    assert_eq!(t.ui.focused(), Some(t.places[1]));
    // The card that is there now.
    t.send(&[]);
    assert_eq!(t.ui.focused(), Some(t.cards[1]));
}

#[test]
fn escape_only_lets_go() {
    let mut t = table();
    t.click(20.0, Primary);
    let events = t.key(UiKey::Cancel);
    assert!(is_cancelled(&events));
    assert!(!events.contains(&UiEvent::Cancelled));
    assert!(t.key(UiKey::Cancel).contains(&UiEvent::Cancelled));
}

#[test]
fn the_game_can_keep_a_drag_going() {
    let mut t = table();
    t.click(20.0, Primary);
    t.click(80.0, Secondary);
    t.ui.pick_up(t.cards[0]).unwrap();
    assert!(t.ui.pick_up(t.places[0]).is_err());
    assert_eq!(t.go(140.0).events.len(), 1);
    assert_eq!(drops(&t.click(140.0, Secondary)).len(), 1);
}

#[test]
fn a_dialog_ends_a_drag_from_behind_it() {
    let mut t = table();
    t.click(20.0, Primary);
    t.ui.set_modal(Some(t.places[2]));
    assert!(is_cancelled(&t.send(&[]).events));
}

#[test]
fn buttons_are_clicked_and_only_dragged_when_held() {
    let mut t = table();
    let payload = DragPayload::new(CARD, 7);
    t.ui.set_drag_source(t.button, Some(payload)).unwrap();
    let events = t.click(260.0, Primary);
    assert!(events.contains(&UiEvent::Pressed(ActionId(9))));
    assert!(t.ui.drag().is_none());
    t.button(Primary, true);
    assert!(started(&t.go(140.0).events).is_some());
}

#[test]
fn without_it_only_held_drags_work() {
    let mut t = table();
    t.ui.set_click_to_carry(false);
    t.send(&[]);
    assert_eq!(started(&t.click(20.0, Primary)), None);
    t.key(UiKey::Next);
    assert_eq!(t.ui.focused(), Some(t.button));
}

/// The drop carries the original record ID, not the current contents of the
/// source widget. Assert the full identity and exactly one drop.
fn assert_payload_drop(
    events: &[UiEvent],
    source: NodeId,
    target: NodeId,
    payload: DragPayload,
    carried: bool,
) {
    let actual: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            UiEvent::Dropped {
                source,
                target,
                payload,
                carried,
                ..
            } => Some((*source, *target, *payload, *carried)),
            _ => None,
        })
        .collect();
    assert_eq!(actual, [(source, Some(target), payload, carried)]);
    assert!(!is_cancelled(events));
}

#[test]
fn a_click_carry_keeps_its_payload_when_the_source_is_refreshed() {
    let mut t = table();
    let original = DragPayload::new(CARD, 0);
    let replacement = DragPayload::new(CARD, 42);
    t.click(20.0, Primary);
    assert!(t.ui.drag().unwrap().carried);
    assert_eq!(t.ui.drag().unwrap().payload, original);
    t.ui.set_drag_source(t.cards[0], Some(replacement)).unwrap();
    let events = t.click(140.0, Primary);
    assert_payload_drop(&events, t.cards[0], t.places[2], original, true);
    assert!(t.ui.drag().is_none());

    // The refresh took effect for the next pickup, not for the active drag.
    t.click(20.0, Primary);
    assert_eq!(t.ui.drag().unwrap().payload, replacement);
    let events = t.click(140.0, Primary);
    assert_payload_drop(&events, t.cards[0], t.places[2], replacement, true);
}

#[test]
fn a_held_drag_keeps_its_payload_when_the_source_is_refreshed() {
    let mut t = table();
    let original = DragPayload::new(CARD, 0);
    t.go(20.0);
    t.button(Primary, true);
    t.go(140.0);
    assert!(!t.ui.drag().unwrap().carried);
    assert_eq!(t.ui.drag().unwrap().payload, original);
    t.ui.set_drag_source(t.cards[0], Some(DragPayload::new(CARD, 42)))
        .unwrap();
    let events = t.button(Primary, false).events;
    assert_payload_drop(&events, t.cards[0], t.places[2], original, false);
    assert!(t.ui.drag().is_none());
}

#[test]
fn a_keyboard_carry_keeps_its_payload_when_the_source_is_refreshed() {
    let mut t = table();
    let original = DragPayload::new(CARD, 0);
    t.ui.focus(Some(t.cards[0]));
    t.key(UiKey::Activate);
    assert_eq!(t.ui.drag().unwrap().payload, original);
    t.ui.set_drag_source(t.cards[0], Some(DragPayload::new(CARD, 42)))
        .unwrap();
    t.key(UiKey::Right);
    let events = t.key(UiKey::Activate);
    assert_payload_drop(&events, t.cards[0], t.places[1], original, true);
    assert!(t.ui.drag().is_none());
}

#[test]
fn removing_a_drag_source_cancels_once_and_does_not_pick_up_its_replacement() {
    let original = DragPayload::new(CARD, 0);
    let replacement = DragPayload::new(CARD, 42);
    // Both held and click carry must cancel if the source disappears.
    for carried in [true, false] {
        let mut t = table();
        let source = t.cards[0];
        t.go(20.0);
        t.button(Primary, true);
        if carried {
            t.button(Primary, false);
        } else {
            t.go(140.0);
        }
        assert_eq!(t.ui.drag().unwrap().carried, carried);
        assert_eq!(t.ui.drag().unwrap().payload, original);
        t.ui.remove(source).unwrap();
        let size = LayoutItem::size(Length::fixed(40.0), Length::fixed(40.0));
        let new = t.ui.add_child(t.places[0], Widget::Spacer, size).unwrap();
        t.ui.set_drag_source(new, Some(replacement)).unwrap();
        let events = t.send(&[]).events;
        let cancelled: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                UiEvent::DragCancelled { source, payload } => Some((*source, *payload)),
                _ => None,
            })
            .collect();
        assert_eq!(cancelled, [(source, original)]);
        assert!(drops(&events).is_empty());
        assert!(t.ui.drag().is_none());
        assert!(!is_cancelled(&t.send(&[]).events));
        if !carried {
            assert!(drops(&t.button(Primary, false).events).is_empty());
        }
        assert!(drops(&t.click(140.0, Primary)).is_empty());
        t.click(20.0, Primary);
        assert_eq!(t.ui.drag().unwrap().payload, replacement);
        let events = t.click(140.0, Primary);
        assert_payload_drop(&events, new, t.places[2], replacement, true);
    }
}
