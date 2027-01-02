//! The UI components in a running app, used with the mouse and keyboard the
//! way a player, a script or an AI does.
use quasar_components::{AssetRoot, Camera, CameraPicture, Elsewhere, InLevel, Level, ViewedLevel};
use quasar_input::{
    Binding, Bindings, Button, GamepadAxis, GamepadButton, InputEvent, InputState, Key, MouseButton,
};
use quasar_runtime::prelude::*;
use quasar_systems::ui::*;
use quasar_ui::Rect;
use std::time::Duration;

/// What the game saw.
#[derive(Resource, Default)]
struct Seen {
    actions: Vec<(String, UiActionKind)>,
    /// The same, read in ticks.
    ticks: Vec<String>,
    clicks: u32,
    escapes: u32,
    letters: u32,
}

fn app() -> App {
    let mut app = App::new();
    app.add_plugins(UiPlugin)
        .init_resource::<VirtualInput>()
        .init_resource::<Seen>()
        .add_systems(
            Frame,
            |mut seen: ResMut<Seen>, mut actions: MessageReader<UiAction>, input: Res<Input>| {
                for a in actions.read() {
                    seen.actions.push((a.action.clone(), a.kind));
                }
                seen.clicks += u32::from(input.0.mouse_pressed(MouseButton::Left));
                seen.escapes += u32::from(input.0.pressed(Key::Escape));
                seen.letters += u32::from(input.0.pressed(Key::KeyW));
            },
        )
        .add_systems(
            FixedTick,
            |mut seen: ResMut<Seen>, mut actions: MessageReader<UiAction>| {
                for a in actions.read() {
                    seen.ticks.push(a.action.clone());
                }
            },
        );
    app.startup();
    app
}

/// Gives commands, separated by `;`, one frame each.
fn play(app: &mut App, commands: &str) {
    for command in commands.split(';') {
        let mut input = app.world_mut().resource_mut::<VirtualInput>();
        input.apply(&command.trim().parse().unwrap());
        frame(app);
    }
    // Clicks and taps let go a frame later.
    frame(app);
}

fn frame(app: &mut App) {
    VirtualInput::fill(app.world_mut());
    app.frame(Duration::from_millis(16));
}

fn click(app: &mut App, entity: Entity) {
    let r = rect(app, entity);
    let (x, y) = (r.x + r.width / 2.0, r.y + r.height / 2.0);
    play(app, &format!("cursor {x} {y}; click left"));
}

fn rect(app: &mut App, entity: Entity) -> Rect {
    frame(app);
    let screen = app.world().resource::<UiScreen>();
    screen.rect(entity).expect("it is on the screen")
}

fn seen(app: &App) -> &Seen {
    app.world().resource::<Seen>()
}

fn get<C: Component + Clone>(app: &App, entity: Entity) -> C {
    app.world().get::<C>(entity).unwrap().clone()
}

fn screen(app: &App) -> &UiScreen {
    app.world().resource::<UiScreen>()
}

/// A menu with one of each control.
struct Menu {
    panel: Entity,
    button: Entity,
    slider: Entity,
    toggle: Entity,
    text: Entity,
    choice: Entity,
}

fn menu(app: &mut App, panel: UiPanel) -> Menu {
    let w = app.world_mut();
    let panel = w.spawn((panel, UiPlace::at(UiAnchor::Center))).id();
    let mut slider = UiSlider::new(20.0, 0.0, 100.0, "volume");
    slider.step = 10.0;
    let mut child = |bundle: UiChild| {
        let e = match bundle {
            UiChild::Button(c) => w.spawn(c),
            UiChild::Slider(c) => w.spawn(c),
            UiChild::Toggle(c) => w.spawn(c),
            UiChild::Text(c) => w.spawn(c),
            UiChild::Choice(c) => w.spawn(c),
        }
        .id();
        w.entity_mut(panel).add_child(e);
        e
    };
    Menu {
        panel,
        button: child(UiChild::Button(UiButton::new("Start", "start"))),
        slider: child(UiChild::Slider(slider)),
        toggle: child(UiChild::Toggle(UiToggle::new("Music", false, "music"))),
        text: child(UiChild::Text(UiTextBox::new("Name", "name"))),
        choice: child(UiChild::Choice(UiChoice::new(
            ["Easy", "Normal", "Hard"],
            1,
            "level",
        ))),
    }
}

enum UiChild {
    Button(UiButton),
    Slider(UiSlider),
    Toggle(UiToggle),
    Text(UiTextBox),
    Choice(UiChoice),
}

#[test]
fn things_are_where_their_place_says() {
    let mut app = app();
    let w = app.world_mut();
    let size = UiPlace::default().with_size(100.0, 50.0);
    let mut at = |anchor, margin| {
        let place = UiPlace {
            anchor,
            margin,
            ..size
        };
        w.spawn((UiPicture::default(), place)).id()
    };
    let corner = at(UiAnchor::BottomRight, 10.0);
    let middle = at(UiAnchor::Center, 0.0);
    let moved = w
        .spawn((UiPicture::default(), size.with_offset(5.0, 7.0)))
        .id();
    let all = w.spawn((UiPicture::default(), UiPlace::everywhere())).id();
    assert_eq!(
        rect(&mut app, corner),
        Rect::new(1170.0, 660.0, 100.0, 50.0)
    );
    assert_eq!(rect(&mut app, middle), Rect::new(590.0, 335.0, 100.0, 50.0));
    assert_eq!(rect(&mut app, moved), Rect::new(5.0, 7.0, 100.0, 50.0));
    assert_eq!(rect(&mut app, all), Rect::new(0.0, 0.0, 1280.0, 720.0));

    // A window of twice the size shows everything twice as large, and a
    // wide one has more room at the sides.
    app.insert_resource(WindowSize {
        width: 2560,
        height: 1440,
        scale_factor: 1.0,
    });
    assert_eq!(
        rect(&mut app, middle),
        Rect::new(1180.0, 670.0, 200.0, 100.0)
    );
    app.insert_resource(WindowSize {
        width: 2000,
        height: 720,
        scale_factor: 1.0,
    });
    assert_eq!(
        rect(&mut app, corner),
        Rect::new(1890.0, 660.0, 100.0, 50.0)
    );
}

#[test]
fn panels_place_what_is_in_them() {
    let mut app = app();
    let w = app.world_mut();
    let panel = |layout, align| UiPanel {
        layout,
        align,
        gap: 10.0,
        padding: 20.0,
        ..UiPanel::default()
    };
    let small = UiPlace::default().with_size(40.0, 20.0);
    let column = w.spawn(panel(UiLayout::Column, UiAlign::End)).id();
    let first = w.spawn((UiPicture::default(), small, ChildOf(column))).id();
    // A group without a component of the UI changes nothing.
    let group = w.spawn(ChildOf(column)).id();
    let wide = small.with_size(100.0, 30.0);
    let second = w.spawn((UiPicture::default(), wide, ChildOf(group))).id();
    // Its order puts it on top.
    let title = small.with_order(-1);
    let title = w.spawn((UiPicture::default(), title, ChildOf(column))).id();
    let right = UiPlace::at(UiAnchor::TopRight);
    let row = w
        .spawn((panel(UiLayout::Row, UiAlign::Stretch), right))
        .id();
    let tall = small.with_size(40.0, 60.0);
    let tall = w.spawn((UiPicture::default(), tall, ChildOf(row))).id();
    let bar = w.spawn((UiBar::default(), ChildOf(row))).id();

    assert_eq!(rect(&mut app, column), Rect::new(0.0, 0.0, 140.0, 130.0));
    assert_eq!(rect(&mut app, title), Rect::new(80.0, 20.0, 40.0, 20.0));
    assert_eq!(rect(&mut app, first), Rect::new(80.0, 50.0, 40.0, 20.0));
    assert_eq!(rect(&mut app, second), Rect::new(20.0, 80.0, 100.0, 30.0));
    let r = rect(&mut app, row);
    assert_eq!((r.right(), r.height), (1280.0, 100.0));
    assert_eq!(rect(&mut app, bar).height, 60.0);
    assert_eq!(rect(&mut app, bar).x, rect(&mut app, tall).right() + 10.0);
    // What is stretched still has the room it needs.
    let stretched = panel(UiLayout::Column, UiAlign::Stretch);
    let stretched = app.world_mut().spawn(stretched).id();
    let wide = UiToggle::new("A switch with quite a long name", true, "");
    let wide = (wide, ChildOf(stretched));
    let wide = app.world_mut().spawn(wide).id();
    let r = rect(&mut app, stretched);
    assert_eq!(rect(&mut app, wide).width, r.width - 40.0);
    assert!(r.width > 360.0, "{r:?}");

    // Hiding the panel, or a group in it, hides what is inside.
    app.world_mut().entity_mut(group).insert(UiPlace {
        hidden: true,
        ..UiPlace::default()
    });
    frame(&mut app);
    assert!(screen(&app).rect(second).is_none());
    assert!(screen(&app).rect(first).is_some());
    app.world_mut().entity_mut(column).insert(UiPlace {
        hidden: true,
        ..UiPlace::default()
    });
    frame(&mut app);
    assert!(screen(&app).rect(first).is_none());
}

#[test]
fn long_labels_go_on_in_the_next_line_of_their_panel() {
    let mut app = app();
    let w = app.world_mut();
    let panel = (UiPanel::default(), UiPlace::default().with_size(200.0, 0.0));
    let panel = w.spawn(panel).id();
    let words = "The quick brown fox jumps over the lazy dog";
    let label = w.spawn((UiLabel::new(words), ChildOf(panel))).id();
    let one = w.spawn((UiLabel::new("One"), ChildOf(panel))).id();
    let (r, one) = (rect(&mut app, label), rect(&mut app, one));
    assert!(r.width <= 168.0, "{r:?}");
    assert!(r.height >= one.height * 2.9, "{r:?} {one:?}");
    assert!(rect(&mut app, panel).height > r.height + one.height);
}

#[test]
fn controls_work_with_the_mouse_and_the_game_does_not_see_it() {
    let mut app = app();
    let m = menu(&mut app, UiPanel::default());
    click(&mut app, m.button);
    click(&mut app, m.toggle);
    // Three quarters along the slider, then dragged past its end.
    let r = rect(&mut app, m.slider);
    let (x, y) = (r.x + r.width * 0.74, r.y + r.height / 2.0);
    play(&mut app, &format!("cursor {x} {y}; mousedown left"));
    assert_eq!(get::<UiSlider>(&app, m.slider).value, 70.0);
    play(&mut app, "cursor 1270 700; mouseup left");
    assert_eq!(get::<UiSlider>(&app, m.slider).value, 100.0);
    assert!(get::<UiToggle>(&app, m.toggle).on);
    // Opens the list, and chooses its last row.
    click(&mut app, m.choice);
    let r = rect(&mut app, m.choice);
    let (x, y) = (r.x + 20.0, r.bottom() + 34.0 * 2.5);
    play(&mut app, &format!("cursor {x} {y}; click left"));
    assert_eq!(get::<UiChoice>(&app, m.choice).chosen, 2);

    use UiActionKind::*;
    let actions: Vec<_> = seen(&app)
        .actions
        .iter()
        .map(|(a, k)| (a.as_str(), *k))
        .collect();
    assert_eq!(
        actions,
        [
            ("start", Clicked),
            ("music", Changed),
            ("volume", Changed),
            ("volume", Changed),
            ("level", Changed),
        ]
    );
    // Ticks are rarer than frames here, but miss nothing.
    assert_eq!(seen(&app).ticks.len(), 5);
    assert_eq!(seen(&app).clicks, 0);
    // Nor a click on the panel itself, only one beside it.
    let r = rect(&mut app, m.panel);
    play(
        &mut app,
        &format!("cursor {} {}; click left", r.x + 4.0, r.y + 4.0),
    );
    assert_eq!(seen(&app).clicks, 0);
    assert!(screen(&app).pointer_over());
    play(&mut app, "cursor 10 10; click left");
    assert_eq!(seen(&app).clicks, 1);
    assert!(!screen(&app).pointer_over());
}

#[test]
fn a_press_belongs_to_where_it_began() {
    let mut app = app();
    let m = menu(&mut app, UiPanel::default());
    let r = rect(&mut app, m.button);
    let (x, y) = (r.x + 10.0, r.y + 10.0);
    // Pressed on the button and let go elsewhere: no click, for nobody.
    play(
        &mut app,
        &format!("cursor {x} {y}; mousedown left; cursor 5 5"),
    );
    let held = app.world().resource::<Input>();
    assert!(!held.0.mouse_held(MouseButton::Left));
    play(&mut app, "mouseup left");
    // Pressed in the game: the game keeps it over the button.
    play(&mut app, &format!("mousedown left; cursor {x} {y}"));
    let held = app.world().resource::<Input>();
    assert!(held.0.mouse_held(MouseButton::Left));
    play(&mut app, "mouseup left");
    assert!(seen(&app).actions.is_empty(), "{:?}", seen(&app).actions);
    assert_eq!(seen(&app).clicks, 1);
}

#[test]
fn typing_goes_to_the_text_box_only() {
    let mut app = app();
    let m = menu(&mut app, UiPanel::default());
    app.world_mut().get_mut::<UiTextBox>(m.text).unwrap().limit = 5;
    play(&mut app, "press W; release W");
    assert_eq!(seen(&app).letters, 1);
    click(&mut app, m.text);
    assert!(screen(&app).typing());
    play(
        &mut app,
        "text Mat; press W; text w; release W; tap Backspace",
    );
    play(&mut app, "text t; tap ArrowLeft; text -; text too long");
    assert_eq!(get::<UiTextBox>(&app, m.text).text, "Mat-t");
    assert_eq!(seen(&app).letters, 1, "the game does not walk meanwhile");
    // The game may change it while someone types.
    app.world_mut().get_mut::<UiTextBox>(m.text).unwrap().text = "Max".into();
    play(&mut app, "text !; tap Enter");
    assert_eq!(get::<UiTextBox>(&app, m.text).text, "Max!");
    let last = seen(&app).actions.last().unwrap();
    assert_eq!(last, &("name".to_owned(), UiActionKind::Submitted));
    // Enter ends it, and so do Escape and a click elsewhere.
    assert!(!screen(&app).typing());
    click(&mut app, m.text);
    play(&mut app, "tap Escape");
    assert!(!screen(&app).typing());
    assert_eq!(seen(&app).escapes, 0);
    click(&mut app, m.text);
    play(&mut app, "cursor 5 5; click left");
    assert!(!screen(&app).typing());
    play(&mut app, "tap W");
    assert_eq!(seen(&app).letters, 2);
}

/// The named actions the game sees, held or just pressed, after `command`.
fn actions_during(app: &mut App, command: &str) -> Vec<&'static str> {
    let mut input = app.world_mut().resource_mut::<VirtualInput>();
    input.apply(&command.parse().unwrap());
    frame(app);
    let input = &app.world().resource::<Input>().0;
    ["walk", "jump", "fire"]
        .into_iter()
        .filter(|name| input.action(name).pressed || input.action(name).held())
        .collect()
}

#[test]
fn the_ui_takes_only_the_actions_of_what_it_uses() {
    let mut app = app();
    let mut bindings = Bindings::default();
    bindings
        .bind("walk", Binding::key(Key::KeyW))
        .bind("walk", Binding::gamepad_axis(GamepadAxis::LeftStickY))
        .bind("jump", Binding::gamepad_button(GamepadButton::South))
        .bind(
            "fire",
            Binding::Button {
                button: Button::Mouse(MouseButton::Left),
            },
        );
    app.insert_resource(ActionBindings::new(bindings));
    let m = menu(&mut app, UiPanel::default());
    let during = actions_during;
    frame(&mut app);
    assert_eq!(during(&mut app, "press W"), ["walk"]);
    during(&mut app, "release W");

    click(&mut app, m.text);
    assert!(screen(&app).typing());
    assert!(during(&mut app, "press W").is_empty());
    during(&mut app, "release W");
    // The stick still walks, and its owner's A button belongs to the box.
    assert_eq!(during(&mut app, "padaxis left_stick_y 1"), ["walk"]);
    assert_eq!(during(&mut app, "padpress south"), ["walk"]);
    during(&mut app, "padrelease south");
    during(&mut app, "releaseall");
    assert!(!screen(&app).typing());
    assert_eq!(during(&mut app, "padpress south"), ["jump"]);
    during(&mut app, "releaseall");

    // A click on the UI fires nothing, one beside it does.
    let r = rect(&mut app, m.button);
    during(&mut app, &format!("cursor {} {}", r.x + 4.0, r.y + 4.0));
    assert!(during(&mut app, "mousedown left").is_empty());
    during(&mut app, "mouseup left");
    during(&mut app, "cursor 5 5");
    assert_eq!(during(&mut app, "mousedown left"), ["fire"]);
}

#[test]
fn a_menu_works_with_the_keyboard_and_a_gamepad() {
    let mut app = app();
    let hud = app
        .world_mut()
        .spawn(UiButton::new("In the game", "hud"))
        .id();
    // Without a menu, keys are the game's.
    play(&mut app, "tap Enter; tap Tab; tap Enter; tap W");
    assert!(seen(&app).actions.is_empty());
    assert_eq!(seen(&app).letters, 1);

    let m = menu(&mut app, UiPanel::menu());
    frame(&mut app);
    assert_eq!(screen(&app).menu(), Some(m.panel));
    assert_eq!(screen(&app).focused(), Some(m.button));
    // The first key only shows where the keyboard is.
    play(&mut app, "tap ArrowDown");
    assert_eq!(screen(&app).focused(), Some(m.button));
    play(&mut app, "tap Enter; tap ArrowDown; tap ArrowRight");
    assert_eq!(get::<UiSlider>(&app, m.slider).value, 30.0);
    play(
        &mut app,
        "padpress d_pad_down; padrelease d_pad_down; padpress south",
    );
    assert!(get::<UiToggle>(&app, m.toggle).on);
    // Past the text box to the choice: left and right change it, down goes on.
    play(&mut app, "tap ArrowDown; tap ArrowDown; tap ArrowRight");
    assert_eq!(get::<UiChoice>(&app, m.choice).chosen, 2);
    // Enter opens its list, where up and down choose, and closes it again.
    play(&mut app, "tap Enter");
    assert_eq!(get::<UiChoice>(&app, m.choice).chosen, 2);
    play(&mut app, "tap ArrowUp; tap Enter");
    assert_eq!(get::<UiChoice>(&app, m.choice).chosen, 1);
    play(&mut app, "tap ArrowUp");
    assert_eq!(screen(&app).focused(), Some(m.text));
    play(&mut app, "tap ArrowUp; tap W");
    let clicked = ("start".to_owned(), UiActionKind::Clicked);
    assert_eq!(seen(&app).actions[0], clicked);
    assert_eq!(seen(&app).letters, 1, "the game does not see keys");
    assert_eq!(seen(&app).escapes, 0);
    play(&mut app, "tap Escape");
    assert_eq!(seen(&app).escapes, 1, "but it can close the menu");

    // Clicks beside the menu do nothing, not even on other buttons.
    let before = seen(&app).actions.len();
    click(&mut app, hud);
    play(&mut app, "cursor 1200 700; click left");
    assert_eq!(seen(&app).actions.len(), before);
    assert_eq!(seen(&app).clicks, 0);
    app.world_mut().entity_mut(m.panel).despawn();
    click(&mut app, hud);
    assert_eq!(seen(&app).actions.last().unwrap().0, "hud");
}

#[test]
fn arrows_pass_a_slider_that_is_edited_first() {
    let mut app = app();
    let m = menu(&mut app, UiPanel::menu());
    let mut slider = app.world_mut().get_mut::<UiSlider>(m.slider).unwrap();
    (slider.edit_first, slider.key_step) = (true, 25.0);
    frame(&mut app);
    play(&mut app, "tap ArrowDown; tap ArrowDown; tap ArrowRight");
    assert_eq!(get::<UiSlider>(&app, m.slider).value, 20.0);
    // The menu is built again after each change, and editing goes on.
    app.world_mut().resource_mut::<UiScreen>().focus(m.slider);
    play(&mut app, "tap Enter; tap ArrowRight; tap ArrowRight");
    assert_eq!(get::<UiSlider>(&app, m.slider).value, 70.0);
    play(&mut app, "tap Enter; tap ArrowRight");
    assert_eq!(get::<UiSlider>(&app, m.slider).value, 70.0);
}

#[test]
fn a_menu_gets_the_cursor_and_gives_it_back() {
    let mut app = app();
    init_window(&mut app);
    let captured = |app: &mut App, on| {
        app.world_mut()
            .resource_mut::<WindowState>()
            .cursor_captured = on;
    };
    let wish = |app: &mut App| {
        let mut requests = app.world_mut().resource_mut::<WindowRequests>();
        requests.cursor_capture.take()
    };
    captured(&mut app, true);
    let button = app.world_mut().spawn(UiButton::new("a", "a")).id();
    // The cursor of a first-person game is nowhere: no clicks on the HUD.
    click(&mut app, button);
    assert_eq!((seen(&app).actions.len(), seen(&app).clicks), (0, 1));
    assert_eq!(wish(&mut app), None);
    let m = menu(&mut app, UiPanel::menu());
    frame(&mut app);
    assert_eq!(wish(&mut app), Some(false));
    captured(&mut app, false);
    frame(&mut app);
    assert_eq!(wish(&mut app), None);
    app.world_mut().entity_mut(m.panel).despawn();
    frame(&mut app);
    assert_eq!(wish(&mut app), Some(true));
}

fn init_window(app: &mut App) {
    quasar_runtime::init_window_resources(app);
}

#[test]
fn a_panel_scrolls_and_clips_what_does_not_fit() {
    let mut app = app();
    let w = app.world_mut();
    let list = UiPanel {
        scroll: true,
        padding: 0.0,
        gap: 0.0,
        ..UiPanel::default()
    };
    let list = w
        .spawn((list, UiPlace::default().with_size(200.0, 100.0)))
        .id();
    let place = UiPlace::default().with_size(200.0, 50.0);
    let rows: Vec<Entity> = (0..10)
        .map(|i| {
            let button = UiButton::new(format!("{i}"), format!("{i}"));
            w.spawn((button, place, ChildOf(list))).id()
        })
        .collect();
    assert_eq!(rect(&mut app, rows[9]).y, 450.0);
    play(&mut app, "cursor 50 50; scroll 0 -100");
    assert_eq!(rect(&mut app, rows[9]).y, 50.0);
    // Changing the UI keeps the place.
    app.world_mut().get_mut::<UiButton>(rows[9]).unwrap().text = "Last".into();
    assert_eq!(rect(&mut app, rows[9]).y, 50.0);
    click(&mut app, rows[9]);
    assert_eq!(seen(&app).actions.last().unwrap().0, "9");
    // What was scrolled away cannot be clicked where it would be.
    play(&mut app, "cursor 50 130; click left");
    assert_eq!(seen(&app).actions.len(), 1);
}

#[test]
fn a_touchpad_scrolls_a_panel_and_the_game_does_not_see_it() {
    #[derive(Resource, Default)]
    struct Turns(usize);
    let mut app = app();
    init_window(&mut app);
    app.init_resource::<Turns>().add_systems(
        Frame,
        |mut turns: ResMut<Turns>, input: Res<Input>| {
            let turned = |e: &&InputEvent| matches!(e, InputEvent::Scroll { .. });
            turns.0 += input.0.events().iter().filter(turned).count();
        },
    );
    let w = app.world_mut();
    let list = UiPanel {
        scroll: true,
        padding: 0.0,
        ..UiPanel::default()
    };
    let list = (list, UiPlace::default().with_size(200.0, 100.0));
    let list = w.spawn(list).id();
    let place = UiPlace::default().with_size(200.0, 500.0);
    let inside = w
        .spawn((UiButton::new("a", "a"), place, ChildOf(list)))
        .id();
    assert_eq!(rect(&mut app, inside).y, 0.0);
    // Two fingers that move by these pixels in one frame.
    let swipe = |app: &mut App, pixels: &[f64]| {
        let mut state = InputState::default();
        state.cursor_moved(50.0, 50.0);
        for y in pixels {
            state.scroll((0.0, 0.0), (0.0, *y));
        }
        app.world_mut().resource_mut::<Input>().0 = state.frame(1);
        app.frame(Duration::from_millis(16));
        (rect(app, inside).y, app.world().resource::<Turns>().0)
    };
    assert_eq!(swipe(&mut app, &[-7.0]), (-7.0, 0));
    assert_eq!(swipe(&mut app, &[-13.0, 5.0]), (-15.0, 0));
    // There and back in one frame is the panel's too.
    assert_eq!(swipe(&mut app, &[-5.0, 5.0]), (-15.0, 0));
    // A captured cursor is nowhere, so the game gets it.
    let mut window = app.world_mut().resource_mut::<WindowState>();
    window.cursor_captured = true;
    assert_eq!(swipe(&mut app, &[-5.0]), (-15.0, 1));
}

#[test]
fn a_scroll_bar_shows_over_the_contents_and_can_be_dragged() {
    let mut app = app();
    let w = app.world_mut();
    let color = [0.0, 0.5, 0.0, 1.0];
    let list = UiPanel {
        scroll: true,
        scroll_bar: 8.0,
        scroll_bar_color: color,
        padding: 0.0,
        gap: 0.0,
        ..UiPanel::default()
    };
    let list = w
        .spawn((list, UiPlace::default().with_size(200.0, 100.0)))
        .id();
    let place = UiPlace::default().with_size(200.0, 50.0);
    let rows: Vec<Entity> = (0..10)
        .map(|i| {
            let button = UiButton::new(format!("{i}"), format!("{i}"));
            w.spawn((button, place, ChildOf(list))).id()
        })
        .collect();
    // It is the last thing drawn: 24 of 100 points, at the right edge.
    let drawing = drawn(&mut app);
    let UiShape::Box {
        rect: thumb,
        color: shown,
        ..
    } = drawing.shapes.last().unwrap().shape
    else {
        panic!("a bar");
    };
    let expected = Rect::new(192.0, 0.0, 8.0, 24.0);
    assert_eq!((thumb, shown), (expected, color));
    play(&mut app, "cursor 196 10; mousedown left");
    play(&mut app, "cursor 196 86");
    play(&mut app, "mouseup left");
    assert_eq!(rect(&mut app, rows[9]).y, 50.0);
    assert!(seen(&app).actions.is_empty());
    // Without anything to scroll there is none.
    for row in &rows[1..] {
        app.world_mut().despawn(*row);
    }
    let drawing = drawn(&mut app);
    let is_bar = |s: &UiShapeItem| matches!(s.shape, UiShape::Box { color: c, .. } if c == color);
    assert!(!drawing.shapes.iter().any(is_bar));
}

/// A 3 by 5 PNG file (its header; nothing reads the rest).
fn png(path: &std::path::Path, width: u32, height: u32) {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn the_drawing_has_every_part_and_says_what_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    png(&dir.path().join("heart.png"), 30, 20);
    let mut app = app();
    app.insert_resource(AssetRoot::folder(dir.path()));
    menu(&mut app, UiPanel::default());
    let w = app.world_mut();
    let heart = w
        .spawn((UiPicture::new("heart.png"), UiPlace::at(UiAnchor::Top)))
        .id();
    w.spawn(UiPicture::new("nothing.png"));
    w.resource_mut::<UiSettings>().font = "no.ttf".into();
    let r = rect(&mut app, heart);
    assert_eq!((r.width, r.height), (30.0, 20.0));
    let problems: Vec<String> = screen(&app).problems().map(str::to_owned).collect();
    assert_eq!(problems.len(), 2, "{problems:?}");

    app.add_systems(
        Extract,
        |mut screen: ResMut<UiScreen>,
         entities: UiEntities,
         settings: Res<UiSettings>,
         root: Res<AssetRoot>,
         mut commands: Commands| {
            let drawing = screen.draw(&entities, &settings, &root, [640, 360]);
            commands.insert_resource(Drawn(drawing));
        },
    );
    frame(&mut app);
    let drawing = &app.world().resource::<Drawn>().0;
    // For the size asked for, not the window's.
    assert_eq!(drawing.size, [640, 360]);
    let text = |wanted: &str| {
        let mut shapes = drawing.shapes.iter();
        shapes.any(|s| matches!(&s.shape, UiShape::Text { text, .. } if text == wanted))
    };
    for wanted in ["Start", "Music", "Name", "Normal"] {
        assert!(text(wanted), "{wanted} is missing");
    }
    assert!(!text("Easy"), "the list is closed");
    let picture = (drawing.shapes.iter()).find_map(|s| match &s.shape {
        UiShape::Picture { rect, image, .. } if image == "heart.png" => Some(*rect),
        _ => None,
    });
    assert_eq!(picture, Some(Rect::new(312.5, 0.0, 15.0, 10.0)));
}

#[derive(Resource)]
struct Drawn(UiDrawing);

/// Draws as a renderer does, in the window's size.
fn drawn(app: &mut App) -> UiDrawing {
    let system =
        |mut screen: ResMut<UiScreen>,
         entities: UiEntities,
         settings: Res<UiSettings>,
         root: Res<AssetRoot>| { screen.draw(&entities, &settings, &root, [1280, 720]) };
    app.world_mut().run_system_cached(system).unwrap()
}

#[test]
fn effects_turn_mask_and_blend_what_an_entity_shows() {
    let mut app = app();
    let w = app.world_mut();
    let color = |red: f32| [red, 0.0, 0.0, 1.0];
    let of = |red| UiPanel {
        color: color(red),
        layout: UiLayout::Free,
        padding: 0.0,
        ..UiPanel::default()
    };
    let place = |x, y, side| UiPlace::default().with_offset(x, y).with_size(side, side);
    let frame = w.spawn((
        of(0.1),
        place(100.0, 100.0, 200.0),
        UiEffect::masked("round.png"),
    ));
    let frame = frame.id();
    let mut turned = UiEffect::turned(90.0);
    turned.blend = UiBlend::Add;
    let map = w.spawn((of(0.2), place(0.0, 0.0, 200.0), turned)).id();
    let mark = w.spawn((of(0.3), place(150.0, 0.0, 50.0))).id();
    w.entity_mut(frame).add_child(map);
    w.entity_mut(map).add_child(mark);
    w.spawn((of(0.4), place(500.0, 0.0, 50.0)));

    let drawing = drawn(&mut app);
    let item = |red: f32| {
        let mut shapes = drawing.shapes.iter();
        let found =
            shapes.find(|s| matches!(&s.shape, UiShape::Box { color: c, .. } if *c == color(red)));
        found.unwrap_or_else(|| panic!("{red} is not drawn"))
    };
    let around = Rect::new(100.0, 100.0, 200.0, 200.0);
    for (red, is_turned, blend) in [
        (0.1, false, UiBlend::Alpha),
        (0.2, true, UiBlend::Add),
        (0.3, true, UiBlend::Alpha),
    ] {
        let item = item(red);
        assert_eq!(item.matrix.is_some(), is_turned, "{red}");
        assert_eq!(item.blend, blend, "{red}");
        let mask = item.mask.as_ref().expect("all of it is in the frame");
        assert_eq!((mask.image.as_str(), mask.rect), ("round.png", around));
        assert_eq!(mask.matrix, None);
    }
    assert_eq!((item(0.4).matrix, &item(0.4).mask), (None, &None));
    // The mark at the top right goes to the bottom right.
    let UiShape::Box { rect: at, .. } = item(0.3).shape else {
        unreachable!()
    };
    let to = item(0.3).matrix.unwrap().bounds(at);
    let wanted = Rect::new(250.0, 250.0, 50.0, 50.0);
    assert!(
        (to.x - wanted.x).abs() < 0.01 && (to.y - wanted.y).abs() < 0.01,
        "{to:?}"
    );
    // To the mouse and to editors it is where its place says.
    assert_eq!(rect(&mut app, mark), at);

    // Another angle shows at once, and one that is no number turns nothing.
    app.world_mut().get_mut::<UiEffect>(map).unwrap().angle = 45.0;
    let before = drawing.shapes[2].matrix;
    assert_ne!(drawn(&mut app).shapes[2].matrix, before);
    app.world_mut().get_mut::<UiEffect>(map).unwrap().angle = f32::NAN;
    assert_eq!(drawn(&mut app).shapes[2].matrix, None);
    app.world_mut().entity_mut(frame).remove::<UiEffect>();
    assert_eq!(drawn(&mut app).shapes[2].mask, None);
}

#[test]
fn every_component_is_registered_with_a_default_that_loads() {
    let app = app();
    let registry = app.world().resource::<quasar_reflect::TypeRegistry>();
    for name in [
        "UiPlace",
        "UiPanel",
        "UiLabel",
        "UiButton",
        "UiPicture",
        "UiBar",
        "UiSlider",
        "UiToggle",
        "UiTextBox",
        "UiEffect",
        "UiChoice",
        "UiSettings",
    ] {
        let r = registry.get(name).unwrap_or_else(|| panic!("{name}"));
        let default = r.default_value().unwrap();
        r.check(&default).unwrap();
        // Hand-written files name only what differs.
        r.check(&serde_json::json!({})).unwrap();
    }
}

/// How long a large UI takes. Run with `--release --ignored --nocapture`.
#[test]
#[ignore = "timing"]
fn cost() {
    let mut app = app();
    let w = app.world_mut();
    for _ in 0..20 {
        let panel = w.spawn(UiPanel::default()).id();
        for i in 0..50 {
            w.spawn((UiLabel::new(format!("Label {i}")), ChildOf(panel)));
        }
    }
    frame(&mut app);
    let time = |app: &mut App, what: &str, change: &mut dyn FnMut(&mut App, u32)| {
        let start = std::time::Instant::now();
        for i in 0..100 {
            change(app, i);
            frame(app);
        }
        println!("{what}: {:?} a frame", start.elapsed() / 100);
    };
    time(&mut app, "1000 labels", &mut |_, _| {});
    let score = app.world_mut().spawn(UiLabel::new("0")).id();
    let mut change = move |app: &mut App, i: u32| {
        app.world_mut().get_mut::<UiLabel>(score).unwrap().text = i.to_string();
    };
    time(&mut app, "1000 labels, one changing", &mut change);
}

#[test]
fn text_can_be_written_in_letters_of_a_picture() {
    const FNT: &str = "info size=8\n\
        common lineHeight=10 base=7\n\
        page id=0 file=\"letters.png\"\n\
        char id=32 x=0 y=0 width=0 height=0 xoffset=0 yoffset=0 xadvance=4\n\
        char id=105 x=0 y=0 width=1 height=7 xoffset=0 yoffset=0 xadvance=2\n\
        char id=109 x=2 y=0 width=7 height=7 xoffset=0 yoffset=0 xadvance=8\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("fonts")).unwrap();
    std::fs::write(dir.path().join("fonts/small.fnt"), FNT).unwrap();
    let mut app = app();
    app.insert_resource(AssetRoot::folder(dir.path()));
    let w = app.world_mut();
    w.resource_mut::<UiSettings>().font = "fonts/small.fnt".into();
    let label = |text: &str| UiLabel {
        size: 16.0,
        shadow: true,
        ..UiLabel::new(text)
    };
    let own = w
        .spawn((label("im mi"), UiPlace::at(UiAnchor::TopLeft)))
        .id();
    let wrapped = UiLabel {
        wrap: true,
        ..label("mm im mmm")
    };
    let place = UiPlace::at(UiAnchor::Bottom).with_size(50.0, 0.0);
    let wrapped = w.spawn((wrapped, place)).id();
    let other = w.spawn((label("im ä"), UiPlace::at(UiAnchor::Top))).id();
    let r = rect(&mut app, own);
    // 48 wide, and rounded up.
    assert_eq!((r.width, r.height), (49.0, 20.0));
    // "mm im" is 56 wide, so every word has its line.
    assert_eq!(rect(&mut app, wrapped).height, 60.0);
    // Quasar's own font has the letter that this one lacks, and writes all of
    // that text. In this one the rest is 28 wide.
    assert!(rect(&mut app, other).width > 30.0);
    assert_eq!(screen(&app).problems().count(), 0);

    let drawing = drawn(&mut app);
    let UiFont::Pictures(font) = &drawing.font else {
        panic!("another font: {:?}", drawing.font);
    };
    assert_eq!(font.pages, ["fonts/letters.png"]);
    let places = drawing.shapes.iter().filter_map(|s| match &s.shape {
        UiShape::Text { text, rect, .. } if text == "im mi" => Some(rect.x),
        _ => None,
    });
    // The shadow is one of the font's pixels away.
    assert_eq!(places.collect::<Vec<_>>(), [r.x + 2.0, r.x]);
}

#[test]
fn a_long_choice_shows_the_options_around_the_chosen_one() {
    let mut app = app();
    let names: Vec<String> = (0..60).map(|i| format!("Option {i}")).collect();
    let names = names.iter().map(String::as_str);
    let panel = app
        .world_mut()
        .spawn((UiPanel::menu(), UiPlace::at(UiAnchor::Center)))
        .with_child(UiChoice::new(names, 40, "language"))
        .id();
    frame(&mut app);
    assert_eq!(screen(&app).menu(), Some(panel));
    play(&mut app, "tap ArrowDown; tap Enter");
    let drawing = drawn(&mut app);
    let texts = drawing.shapes.iter().filter_map(|s| match &s.shape {
        UiShape::Text { text, .. } if text.starts_with("Option") => Some(text.as_str()),
        _ => None,
    });
    let texts: Vec<_> = texts.collect();
    assert!(texts.len() > 5 && texts.len() < 60, "{texts:?}");
    // In the control itself and in its list.
    assert_eq!(texts.iter().filter(|t| **t == "Option 40").count(), 2);
}

#[test]
fn text_comes_from_and_goes_to_the_clipboard() {
    let mut app = app();
    let m = menu(&mut app, UiPanel::default());
    let clipboard = quasar_ui::MemoryClipboard {
        text: Some("example.com:7777".into()),
    };
    let mut screen = app.world_mut().resource_mut::<UiScreen>();
    screen.set_clipboard(Box::new(clipboard));
    click(&mut app, m.text);
    let command = if cfg!(target_os = "macos") {
        "SuperLeft"
    } else {
        "ControlLeft"
    };
    play(
        &mut app,
        &format!("press {command}; tap V; release {command}"),
    );
    assert_eq!(get::<UiTextBox>(&app, m.text).text, "example.com:7777");
}

/// What a screen shows that has never seen anything else.
fn drawn_anew(app: &mut App) -> UiDrawing {
    let screen = std::mem::take(&mut *app.world_mut().resource_mut::<UiScreen>());
    let drawing = drawn(app);
    app.insert_resource(screen);
    drawing
}

#[test]
fn every_change_shows_at_once() {
    let mut app = app();
    let w = app.world_mut();
    let group = w.spawn(UiPlace::default()).id();
    let panel = w.spawn((UiPanel::default(), ChildOf(group))).id();
    let other = w
        .spawn((
            UiPanel::default(),
            UiPlace::at(UiAnchor::Center).with_size(50.0, 50.0),
        ))
        .id();
    let label = w
        .spawn((UiLabel::new("one"), UiPlace::default(), ChildOf(panel)))
        .id();
    let button = w.spawn((UiButton::new("Go", "go"), ChildOf(panel))).id();
    let bar = w.spawn((UiBar::default(), ChildOf(panel))).id();
    let slider = w
        .spawn((UiSlider::new(2.0, 0.0, 9.0, "s"), ChildOf(panel)))
        .id();
    let level = w.spawn(Level::new("cave")).id();
    w.init_resource::<ViewedLevel>();
    type Step = Box<dyn Fn(&mut World)>;
    fn on<C: Component<Mutability = quasar_ecs::component::Mutable>>(
        e: Entity,
        change: fn(&mut C),
    ) -> Step {
        Box::new(move |w: &mut World| change(&mut w.get_mut::<C>(e).unwrap()))
    }
    let steps: Vec<Step> = vec![
        on::<UiLabel>(label, |l| l.text = "a longer one".into()),
        on::<UiLabel>(label, |l| l.color = [1.0, 0.0, 0.0, 1.0]),
        on::<UiLabel>(label, |l| l.size = 40.0),
        on::<UiPanel>(panel, |p| p.color = [0.0, 1.0, 0.0, 1.0]),
        on::<UiPanel>(panel, |p| p.gap = 30.0),
        on::<UiPanel>(panel, |p| p.align = UiAlign::End),
        on::<UiButton>(button, |b| b.text = "Go on".into()),
        on::<UiButton>(button, |b| b.enabled = false),
        on::<UiBar>(bar, |b| b.value = 0.3),
        on::<UiSlider>(slider, |s| s.value = 7.0),
        on::<UiPlace>(label, |p| p.margin = 9.0),
        Box::new(move |w| {
            w.entity_mut(panel).insert_children(0, &[slider]);
        }),
        on::<UiPlace>(group, |p| p.hidden = true),
        Box::new(move |w| {
            w.entity_mut(panel).insert(ChildOf(other));
        }),
        Box::new(move |w| {
            w.entity_mut(panel).remove::<ChildOf>();
        }),
        Box::new(move |w| {
            w.entity_mut(slider).remove::<UiSlider>();
        }),
        Box::new(move |w| {
            w.entity_mut(other).insert(InLevel::new(level));
        }),
        Box::new(move |w| w.resource_mut::<ViewedLevel>().instead = Some(InLevel::new(level))),
        Box::new(move |w| {
            w.despawn(bar);
        }),
    ];
    let mut before = drawn(&mut app);
    for (i, step) in steps.into_iter().enumerate() {
        step(app.world_mut());
        // Whether input or drawing comes first after it.
        if i % 2 == 0 {
            frame(&mut app);
        }
        let now = drawn(&mut app);
        assert!(now != before, "step {i} changes nothing");
        let anew = drawn_anew(&mut app);
        assert!(now == anew, "step {i}: {now:#?} {anew:#?}");
        before = now;
    }
}

#[test]
fn problems_are_told_while_something_has_them() {
    let folder = tempfile::tempdir().unwrap();
    png(&folder.path().join("heart.png"), 30, 20);
    let mut app = app();
    app.insert_resource(AssetRoot::folder(folder.path()));
    let picture = |image: &str| UiPicture {
        image: image.into(),
        ..UiPicture::default()
    };
    let e = app.world_mut().spawn(picture("hart.png")).id();
    let problems = |app: &mut App, change: &dyn Fn(EntityWorldMut)| {
        change(app.world_mut().entity_mut(e));
        frame(app);
        screen(app).problems().count()
    };
    assert_eq!(problems(&mut app, &|_| {}), 1);
    let right = |mut e: EntityWorldMut| {
        e.insert(picture("heart.png"));
    };
    let wrong = |mut e: EntityWorldMut| {
        e.insert(picture("hart.png"));
    };
    assert_eq!(problems(&mut app, &right), 0);
    assert_eq!(problems(&mut app, &wrong), 1);
    assert_eq!(problems(&mut app, &|e| e.despawn()), 0);
}

#[test]
fn a_picture_from_a_camera_is_as_large_as_the_camera_makes_it() {
    let mut app = app();
    let w = app.world_mut();
    let shown = UiPicture::new("camera:mirror");
    let shown = w.spawn((shown, UiPlace::default())).id();
    let picture = CameraPicture {
        name: "mirror".into(),
        size: [200, 100],
        ..CameraPicture::default()
    };
    let camera = w.spawn((Camera::default(), picture)).id();
    assert_eq!(rect(&mut app, shown), Rect::new(0.0, 0.0, 200.0, 100.0));
    let mut picture = app.world_mut().get_mut::<CameraPicture>(camera).unwrap();
    picture.size = [300, 50];
    assert_eq!(rect(&mut app, shown), Rect::new(0.0, 0.0, 300.0, 50.0));
    let screen = app.world().resource::<UiScreen>();
    assert_eq!(screen.problems().count(), 0);
}

#[test]
fn a_picture_is_as_large_as_that_of_the_camera_that_is_shown() {
    let mut app = app();
    let w = app.world_mut();
    let sized = |size| CameraPicture {
        name: "preview".into(),
        size,
        ..CameraPicture::default()
    };
    let other = w.spawn(Level::default()).id();
    // Older ones that don't draw it: another player's, one without a camera and
    // one in another level.
    w.spawn((Camera::default(), sized([10, 10]), Elsewhere));
    w.spawn(sized([20, 20]));
    w.init_resource::<ViewedLevel>();
    w.spawn((Camera::default(), sized([30, 30]), InLevel::new(other)));
    let shown = UiPicture::new("camera:preview");
    let shown = w.spawn((shown, UiPlace::default())).id();
    assert_eq!(rect(&mut app, shown).width, 64.0, "nothing draws it yet");
    let w = app.world_mut();
    let first = w.spawn((Camera::default(), sized([200, 100]))).id();
    let second = w.spawn((Camera::default(), sized([300, 50]))).id();
    let size = |app: &mut App| {
        let r = rect(app, shown);
        [r.width, r.height]
    };
    assert_eq!(size(&mut app), [200.0, 100.0], "the first of two");
    app.world_mut().despawn(first);
    assert_eq!(size(&mut app), [300.0, 50.0]);
    let mut view = app.world_mut().resource_mut::<ViewedLevel>();
    view.instead = Some(InLevel::new(other));
    assert_eq!(size(&mut app), [30.0, 30.0], "the level that is seen");
    app.world_mut().resource_mut::<ViewedLevel>().instead = None;
    assert_eq!(size(&mut app), [300.0, 50.0]);
    let mut picture = app.world_mut().get_mut::<CameraPicture>(second).unwrap();
    picture.size = [0, u32::MAX];
    let most = CameraPicture::MOST as f32;
    assert_eq!(size(&mut app), [1.0, most]);
}
