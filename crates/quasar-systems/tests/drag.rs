//! Things of the UI that are dragged with the mouse, keyboard and gamepad:
//! a hand of cards and a table with three places for them.
use quasar_components::AssetRoot;
use quasar_input::Key;
use quasar_runtime::prelude::*;
use quasar_systems::ui::*;
use std::time::Duration;

struct Game {
    app: App,
    hand: Entity,
    cards: Vec<Entity>,
    places: Vec<Entity>,
}

/// Everything that was sent.
#[derive(Resource, Default)]
struct Sent(Vec<UiDragged>);

/// The rule of the game: a card lies where it was put.
fn lay(mut drags: MessageReader<UiDragged>, mut sent: ResMut<Sent>, mut commands: Commands) {
    for drag in drags.read() {
        if let UiDragStep::PutDown { on: Some(on), .. } = drag.step {
            commands.entity(drag.entity).insert(ChildOf(on));
        }
        sent.0.push(drag.clone());
    }
}

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

fn game(menu: bool) -> Game {
    let mut app = App::new();
    app.add_plugins(UiPlugin)
        .init_resource::<VirtualInput>()
        .init_resource::<Sent>()
        .add_systems(Frame, lay);
    let world = app.world_mut();
    let panel = UiPanel {
        menu,
        ..UiPanel::default()
    };
    let menu = world.spawn((panel, UiPlace::at(UiAnchor::Center))).id();
    let row = UiPanel::invisible(UiLayout::Row);
    let hand = (row.clone(), UiDrop::of("card"), ChildOf(menu));
    let hand = world.spawn(hand).id();
    let size = UiPlace::default().with_size(60.0, 90.0);
    let cards = ["one", "two"].map(|name| {
        let look = UiPanel::default().with_color(RED);
        let card = (look, UiDrag::new("card"), UiTip::new(name, ""), size);
        let card = world.spawn((card, ChildOf(hand))).id();
        world.spawn((UiLabel::new(name), ChildOf(card)));
        card
    });
    let table = world.spawn((row, ChildOf(menu))).id();
    let places = ["card", "card", "coin"].map(|kind| {
        let place = (UiPanel::default(), UiDrop::of(kind), size, ChildOf(table));
        world.spawn(place).id()
    });
    app.startup();
    let mut game = Game {
        app,
        hand,
        cards: cards.into(),
        places: places.into(),
    };
    game.frame();
    game
}

impl Game {
    fn frame(&mut self) {
        VirtualInput::fill(self.app.world_mut());
        self.app.frame(Duration::from_millis(16));
    }

    /// Commands, separated by `;`, one frame each.
    fn play(&mut self, commands: &str) {
        for command in commands.split(';') {
            let mut input = self.app.world_mut().resource_mut::<VirtualInput>();
            input.apply(&command.trim().parse().unwrap());
            self.frame();
        }
        self.frame();
    }

    fn middle(&self, of: Entity) -> [f32; 2] {
        let middle = self.screen().rect(of).expect("it is on the screen");
        let middle = middle.center();
        [middle.x, middle.y]
    }

    fn go(&mut self, to: Entity) {
        let [x, y] = self.middle(to);
        self.play(&format!("cursor {x} {y}"));
    }

    fn screen(&self) -> &UiScreen {
        self.app.world().resource::<UiScreen>()
    }

    fn screen_mut(&mut self) -> Mut<'_, UiScreen> {
        self.app.world_mut().resource_mut::<UiScreen>()
    }

    /// What was sent since the last time.
    fn sent(&mut self) -> Vec<UiDragged> {
        std::mem::take(&mut self.app.world_mut().resource_mut::<Sent>().0)
    }

    fn steps(&mut self) -> Vec<UiDragStep> {
        self.sent().into_iter().map(|d| d.step).collect()
    }

    fn is_on(&self, card: usize, place: Entity) -> bool {
        let parent = self.app.world().get::<ChildOf>(self.cards[card]);
        parent.unwrap().parent() == place
    }

    fn drawn(&mut self) -> UiDrawing {
        #[derive(Resource)]
        struct Drawing(UiDrawing);
        fn draw(
            mut screen: ResMut<UiScreen>,
            entities: UiEntities,
            settings: Res<UiSettings>,
            root: Res<AssetRoot>,
            mut commands: Commands,
        ) {
            let drawing = screen.draw(&entities, &settings, &root, [1280, 720]);
            commands.insert_resource(Drawing(drawing));
        }
        self.app.world_mut().run_system_cached(draw).unwrap();
        let drawing = self.app.world_mut().remove_resource::<Drawing>();
        drawing.unwrap().0
    }
}

#[test]
fn things_are_dragged_with_the_mouse() {
    let mut game = game(false);
    let (card, place) = (game.cards[0], game.places[1]);
    game.go(card);
    game.play("mousedown left");
    let at = game.middle(place);
    game.go(place);
    assert_eq!(game.screen().dragged(), Some(card));
    game.play("mouseup left");
    let put = UiDragStep::PutDown {
        on: Some(place),
        at,
        carried: false,
    };
    assert_eq!(game.steps(), [UiDragStep::PickedUp, put]);
    assert!(game.is_on(0, place));
    assert_eq!(game.screen().dragged(), None);
    // Where nothing takes it: the game hears where.
    game.go(card);
    game.play("mousedown right; cursor 5 6; mouseup right");
    let sent = game.sent();
    assert!(sent.iter().all(|d| d.secondary && d.kind == "card"));
    let put = UiDragStep::PutDown {
        on: None,
        at: [5.0, 6.0],
        carried: false,
    };
    assert_eq!(sent[1].step, put);
    // Not a place for cards.
    game.go(card);
    game.play("mousedown left");
    game.go(game.places[2]);
    game.play("mouseup left");
    assert!(game.is_on(0, place));
}

#[test]
fn a_click_picks_up_and_the_next_puts_down() {
    let mut game = game(false);
    let (card, place) = (game.cards[1], game.places[0]);
    game.go(card);
    game.play("press ShiftLeft; click left; release ShiftLeft");
    let sent = game.sent();
    assert!(sent[0].shift && !sent[0].secondary);
    game.go(place);
    // The next part goes on from where it is.
    game.play("click right");
    assert!(game.is_on(1, place));
    assert!(game.sent()[0].secondary);
    assert!(game.screen_mut().pick_up(card));
    assert_eq!(game.screen().dragged(), Some(card));
    // Escape is not for the game then.
    #[derive(Resource, Default)]
    struct Left(u32);
    game.app.init_resource::<Left>().add_systems(
        Frame,
        |input: Res<Input>, mut left: ResMut<Left>| {
            left.0 += u32::from(input.0.pressed(Key::Escape));
        },
    );
    game.play("tap Escape");
    assert_eq!(game.steps(), [UiDragStep::LetGo]);
    game.play("tap Escape");
    assert_eq!(game.app.world().resource::<Left>().0, 1);
    // The game lets go without a message.
    game.screen_mut().pick_up(card);
    game.screen_mut().let_go();
    game.frame();
    assert_eq!(game.steps(), []);
}

#[test]
fn a_gamepad_and_the_keyboard_drag_in_a_menu() {
    let mut game = game(true);
    let (cards, places) = (game.cards.clone(), game.places.clone());
    // The first key shows where the keyboard is.
    game.play("tap ArrowRight; tap ArrowRight");
    assert_eq!(game.screen().focused(), Some(cards[1]));
    game.play("tap ArrowLeft; padpress south; padrelease south");
    assert_eq!(game.screen().dragged(), Some(cards[0]));
    game.play("padpress d_pad_down; padrelease d_pad_down; padpress south; padrelease south");
    assert!(game.is_on(0, places[0]));
    // On with it from where it is now.
    assert_eq!(game.screen().focused(), Some(cards[0]));
    game.sent();
    game.play("padpress west; padrelease west; tap ArrowRight; padpress north; padrelease north");
    let sent = game.sent();
    assert_eq!(sent.len(), 2);
    assert!(sent[0].secondary && sent[1].shift && !sent[1].secondary);
    assert!(game.is_on(0, places[1]));
    game.play("tap Enter; padpress east; padrelease east");
    assert_eq!(game.steps(), [UiDragStep::PickedUp, UiDragStep::LetGo]);
    // Of a panel it is what is in it.
    let hand = game.hand;
    game.screen_mut().focus(hand);
    game.frame();
    assert_eq!(game.screen().focused(), Some(cards[1]));
}

#[test]
fn what_is_gone_is_not_dragged() {
    for step in 0..3 {
        let mut game = game(true);
        let card = game.cards[0];
        game.go(card);
        game.play("click left");
        let world = game.app.world_mut();
        match step {
            0 => world.get_mut::<UiPlace>(card).unwrap().hidden = true,
            1 => _ = world.entity_mut(card).remove::<UiDrag>(),
            _ => _ = world.despawn(card),
        }
        game.frame();
        let sent = game.sent();
        assert_eq!(sent.len(), 2, "{step}");
        assert_eq!((sent[1].entity, sent[1].step), (card, UiDragStep::LetGo));
        assert_eq!(game.screen().dragged(), None);
    }
}

#[test]
fn it_is_drawn_at_the_mouse_and_its_place_gets_lighter() {
    let mut game = game(true);
    let card = |game: &mut Game| {
        let shapes = game.drawn().shapes;
        let found = shapes.iter().rposition(|s| match &s.shape {
            UiShape::Box { color, .. } => color[1] == color[2] && color[0] > 0.9,
            _ => false,
        });
        let UiShape::Box { rect, .. } = shapes[found.unwrap()].shape else {
            unreachable!()
        };
        (rect.center(), shapes.len() - found.unwrap())
    };
    let first = game.cards[0];
    game.go(first);
    game.play("click left");
    let place = game.places[0];
    let brightness = |game: &mut Game| {
        let rect = game.screen().rect(place).unwrap();
        let shapes = game.drawn().shapes;
        let mut found = shapes.iter().filter_map(|s| match &s.shape {
            UiShape::Box { rect: r, color, .. } if *r == rect => Some(color[0]),
            _ => None,
        });
        found.next().unwrap()
    };
    let before = brightness(&mut game);
    game.play("cursor 900 80");
    // In front of everything, with its label.
    let (at, from_the_end) = card(&mut game);
    assert_eq!((at.x, at.y), (900.0, 80.0));
    assert_eq!(from_the_end, 2);
    game.go(place);
    assert!(brightness(&mut game) > before);
}

#[test]
fn a_menu_keeps_things_from_what_is_behind_it() {
    let mut game = game(true);
    let outside = (
        UiPanel::default(),
        UiDrop::default(),
        UiPlace::at(UiAnchor::BottomLeft).with_size(60.0, 60.0),
    );
    let outside = game.app.world_mut().spawn(outside).id();
    game.frame();
    game.go(game.cards[0]);
    game.play("mousedown left");
    game.go(outside);
    game.play("mouseup left");
    let steps = game.steps();
    assert!(matches!(steps[1], UiDragStep::PutDown { on: None, .. }));
}

fn text(game: &mut Game, wanted: &str) -> Option<quasar_ui::Rect> {
    let shapes = game.drawn().shapes;
    shapes.iter().rev().find_map(|s| match &s.shape {
        UiShape::Text { rect, text, .. } if text == wanted => Some(*rect),
        _ => None,
    })
}

#[test]
fn tips_stay_on_the_screen() {
    let mut game = game(true);
    let world = game.app.world_mut();
    for (i, card) in game.cards.iter().enumerate() {
        let tip = UiTip::new("Card", format!("About {i}."));
        world.entity_mut(*card).insert(tip);
    }
    game.go(game.cards[0]);
    assert_eq!(text(&mut game, "About 0."), None);
    for _ in 0..30 {
        game.frame();
    }
    let tip = text(&mut game, "About 0.").expect("there is a tip");
    let [x, y] = game.middle(game.cards[0]);
    assert!(tip.x > x && tip.y > y, "{tip:?}");
    // On to the next without a wait; a place has none.
    game.go(game.cards[1]);
    assert!(text(&mut game, "About 1.").is_some());
    game.play("click left");
    assert_eq!(text(&mut game, "About 1."), None);
    game.play("tap Escape");
    // In the corner of the screen.
    let long = "word ".repeat(40);
    let place = UiPlace::at(UiAnchor::BottomRight).with_order(1);
    let panel = UiPanel {
        menu: true,
        ..UiPanel::default()
    };
    let world = game.app.world_mut();
    let corner = world.spawn((panel, place)).id();
    let button = (UiButton::new("Craft", "craft"), UiTip::new("Craft", &long));
    let button = world.spawn((button, ChildOf(corner))).id();
    game.frame();
    let r = game.screen().rect(button).unwrap();
    game.play(&format!("cursor {} {}", r.right() - 2.0, r.bottom() - 2.0));
    for _ in 0..30 {
        game.frame();
    }
    let tip = text(&mut game, &long).expect("there is a tip");
    assert!(tip.right() <= 1280.0 && tip.bottom() <= 720.0, "{tip:?}");
    assert!(tip.height > 50.0 && tip.width < 341.0, "{tip:?}");
}
