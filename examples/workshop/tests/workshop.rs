//! The workshop driven as a person does, without a window.
use quasar_ui::*;
use workshop::app::{App, Saved};

const WINDOW: Rect = Rect::new(0.0, 0.0, 1200.0, 720.0);

struct Person {
    app: App,
}

impl Person {
    fn new(saved: Saved) -> Self {
        let mut person = Self {
            app: App::new(saved).unwrap(),
        };
        person.wait();
        person
    }

    fn frame(&mut self, input: &UiInput) {
        let measure = &MonospaceMeasure;
        self.app.update(input, WINDOW, 1.0, measure, 0.02).unwrap();
    }

    /// Long enough for the next click not to be a double one.
    fn wait(&mut self) {
        for _ in 0..40 {
            self.frame(&UiInput::default());
        }
    }

    fn pointer(&mut self, at: Vec2, down: bool, pressed: bool) {
        self.frame(&UiInput {
            pointer: Some(at),
            primary_down: down,
            primary_pressed: pressed,
            primary_released: !down,
            ..UiInput::default()
        });
    }

    fn drag(&mut self, from: Vec2, to: Vec2) {
        self.pointer(from, true, true);
        self.pointer(to, true, false);
        self.pointer(to, false, false);
        self.wait();
    }

    fn act(&mut self, command: &str) {
        assert!(self.app.act(command), "{command}");
        self.wait();
    }

    fn middle(&self, node: NodeId) -> Vec2 {
        self.app.ui().rect(node).unwrap().center()
    }

    fn names(&self) -> Vec<&str> {
        let pieces = self.app.vehicle.pieces.iter();
        pieces.map(|piece| piece.name.as_str()).collect()
    }
}

#[test]
fn parts_are_found_and_fitted() {
    let mut p = Person::new(Saved::default());
    let shown = p.app.shop().shown().count();
    assert_eq!(shown, 12_000);
    assert!(p.app.shop().built_rows() < 40, "only what is in view");
    p.act("search kestrel winch");
    let first = *p.app.shop().shown().next().unwrap();
    let count = p.app.vehicle.pieces.len();
    // Onto the driver's seat.
    let from = p.app.shop().row_node(&first).unwrap();
    let to = p.app.tree().list().row_node(&7).unwrap();
    p.drag(p.middle(from), p.middle(to));
    let new = p.app.vehicle.pieces.last().unwrap();
    assert_eq!((new.part, new.parent), (first, Some(7)));
    assert_eq!(p.app.selected(), [new.id]);
    p.act("undo");
    assert_eq!(p.app.vehicle.pieces.len(), count);
    p.act("redo");
    assert_eq!(p.app.vehicle.pieces.len(), count + 1);
}

#[test]
fn several_pieces_are_changed_as_one_step() {
    let mut p = Person::new(Saved::default());
    p.act("piece 8,9,10");
    let lamps = |p: &Person| [8, 9, 10].map(|id| p.app.vehicle.piece(id).unwrap().clone());
    let before = lamps(&p);
    p.act("set level 42");
    assert!(lamps(&p).iter().all(|lamp| lamp.level == 40.0), "on a step");
    // The letter of the place moves them together.
    let grid = p.app.inspector().grids().iter();
    let handle = grid
        .flat_map(|grid| grid.handle_node("at", 0))
        .next()
        .unwrap();
    let from = p.middle(handle);
    p.drag(from, from - Vec2::new(5.0, 0.0));
    for (now, before) in lamps(&p).iter().zip(&before) {
        assert!((now.at[0] - (before.at[0] - 0.5)).abs() < 1e-6);
        assert_eq!(now.at[1], before.at[1]);
    }
    p.act("undo");
    p.act("undo");
    assert_eq!(lamps(&p), before);
    assert!(p.app.act("set name "), "a command it knows");
    assert_eq!(p.app.status, "Every piece needs a name");
    assert_eq!(lamps(&p), before);
}

#[test]
fn pieces_move_with_what_is_on_them_but_not_into_themselves() {
    let mut p = Person::new(Saved::default());
    let row = |p: &Person, id: u32| p.middle(p.app.tree().list().row_node(&id).unwrap());
    // The seat, with its lamp, onto the engine.
    p.drag(row(&p, 7), row(&p, 1));
    assert_eq!(p.app.vehicle.piece(7).unwrap().parent, Some(1));
    assert_eq!(p.app.vehicle.piece(8).unwrap().parent, Some(7));
    let before = p.app.vehicle.clone();
    p.drag(row(&p, 7), row(&p, 8));
    assert_eq!(p.app.vehicle, before);
    p.act("piece 1");
    p.act("remove");
    let names = p.names();
    assert!(!names.contains(&"Engine") && !names.contains(&"Dashboard lamp"));
}

#[test]
fn the_panes_are_as_they_were_left() {
    let mut p = Person::new(Saved::default());
    let plan = p.app.plan().0;
    // The handle between the vehicle and the inspector.
    let from = Vec2::new(plan.right() + 11.0, 300.0);
    p.drag(from, from - Vec2::new(80.0, 0.0));
    let smaller = p.app.plan().0;
    assert_eq!(smaller.width, plan.width - 80.0);
    p.act("fold shop");
    assert!(p.app.plan().0.width > plan.width);
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("workshop.json");
    quasar_storage::write_json(&file, &p.app.saved()).unwrap();
    let saved = quasar_storage::read_json(&file).unwrap().unwrap();
    let mut again = Person::new(saved);
    assert_eq!(again.app.plan(), p.app.plan());
    again.act("panes");
    assert_eq!(again.app.plan().0, plan);
}
