# Game UI

Menus, HUDs and inventories are made of components with names that start with
`Ui`. An entity with one of them is drawn on the screen, scales with the window and
works with mouse, keyboard and gamepad. You can lay the UI out in a scene file, in
the [editor](editor.md) or in code.

Tools and programs that build large interfaces in code can use the
[UI library](ui.md) directly.

## A first menu

The feature `render` and `StandardRenderPlugin` include the UI. A server that
loads scenes with a UI in them needs the feature `game-ui` and `UiPlugin`.

This is a pause menu in a scene file. It starts hidden:

```json
{ "id": "menu", "components": {
    "PauseMenu": {},
    "UiPanel": { "align": "stretch", "menu": true },
    "UiPlace": { "anchor": "center", "hidden": true } } },
{ "id": "title", "parent": "menu", "components": {
    "UiLabel": { "text": "Paused", "size": 36, "align": "center" } } },
{ "id": "volume", "parent": "menu", "components": {
    "UiSlider": { "value": 100, "max": 100, "step": 5, "action": "volume" } } },
{ "id": "resume", "parent": "menu", "components": {
    "UiButton": { "text": "Resume", "action": "resume" } } }
```

`PauseMenu` is a component of your own that marks the menu, so that a system can find
it. Controls send a `UiAction` message with the name in their `action` field and
keep their value in their own component:

<!-- sample: #[derive(Resource)] struct Settings { volume: f32 } -->
```rust
use serde::{Deserialize, Serialize};

#[derive(Component, Default, Serialize, Deserialize)]
struct PauseMenu {} // the braces are what `{}` in the scene file needs

fn pause_menu(
    input: Res<Input>,
    mut actions: MessageReader<UiAction>,
    sliders: Query<&UiSlider>,
    mut menus: Query<&mut UiPlace, With<PauseMenu>>,
    mut settings: ResMut<Settings>,
) {
    if input.0.pressed(Key::Escape) {
        for mut place in &mut menus {
            place.hidden = !place.hidden;
        }
    }
    for action in actions.read() {
        if action.clicked("resume") {
            for mut place in &mut menus {
                place.hidden = true;
            }
        }
        if action.changed("volume") && let Ok(slider) = sliders.get(action.entity) {
            settings.volume = slider.value / 100.0;
        }
    }
}

app.register_component::<PauseMenu>();
app.add_systems(Frame, pause_menu);
```

The menu takes the input, but the game behind it goes on. [Pausing](whole-games.md#pausing)
shows how to stop it.

To change what is shown, change the components: set a label's `text`, a bar's
`value` or a place's `hidden`.

## Placing things on the screen

`UiPlace` positions a part of the UI. All lengths are in points. A 1280 by 720
window has one pixel per point, and the UI scales with the window.

| Field | Default | Meaning |
|---|---|---|
| `anchor` | `top_left` | The edge, corner or `center` of the screen it stays at |
| `offset` | `[0, 0]` | Distance from there, to the right and down |
| `size` | `[0, 0]` | Width and height. 0 takes the size of the content |
| `fill` | `[false, false]` | Fill the available width or height |
| `margin` | 0 | Space around it |
| `order` | 0 | Within a panel, lower comes first. On the screen, higher is in front |
| `hidden` | false | Hides it and everything in it |

An entity below a `UiPanel` in the hierarchy goes inside that panel, and the
panel's layout decides its position. `anchor` and `offset` then only apply if the
layout is `free`.

In code, `UiPlace` has shorthands:

```rust
commands.spawn((
    UiPlace::at(UiAnchor::TopRight).with_offset(-20.0, 20.0),
    UiLabel { text: "Score 0".into(), size: 28.0, ..Default::default() },
));
```

## Panels

A `UiPanel` arranges its children with a `layout`: `column` (default), `row`,
`grid` with a number of `columns`, or `free`. Further fields:

- `align`: `start`, `center`, `end` or `stretch`, across the layout's direction
- `gap` between children and `padding` around them
- `color`, `border`, `border_color` and `radius` for the background
- `image` for a picture as background, with `slice` for borders that keep their
  size when it stretches. `color` tints it and is nearly black by default, so set it
  to `[1, 1, 1, 1]`. The same goes for the `image` and the blue `color` of a `UiButton`
- `scroll` to scroll what doesn't fit with the mouse wheel or a touchpad, and
  `scroll_bar`, a width, to show a bar that can be dragged
- `menu`, see [Menus](#menus-and-input)

`UiPanel::invisible(layout)` only arranges. A panel without a visible background
lets clicks between its children through to the game.

## Labels and controls

| Component | Shows | Sends |
|---|---|---|
| `UiLabel` | Text, wrapped by default | |
| `UiPicture` | A picture, an `area` of one, or what a [camera](rendering-3d.md#cameras-that-draw-into-a-picture) sees | |
| `UiBar` | `value` out of `max`, for health or progress | |
| `UiButton` | A button with text, a picture or both | `clicked` |
| `UiToggle` | A checkbox | `changed` |
| `UiSlider` | A number between `min` and `max` | `changed` |
| `UiChoice` | One of several `options` | `changed` |
| `UiTextBox` | A line of text to edit, with `hint`, `limit` and `password` | `changed`, and `submitted` on Enter |
| `UiDrag`, `UiDrop` | Lets another part be [dragged](#drag-and-drop), or take what is dragged | `UiDragged` |

Colors, sizes and corner radii are fields of each component; see
[`ui.rs`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-components/src/ui.rs)
for all of them.

A slider's `step` is what its value snaps to and `key_step` how far a key press
moves it. On a page full of sliders, set `edit_first`: the arrow keys then move
between controls until Enter or Space is pressed on one.

Add a `UiTip` with a `title` and `text` to any part of the UI to show a tooltip
when the mouse or the keyboard focus stays on it.

## Menus and input

A visible panel with `menu` set takes over the input:

- The arrow keys, Tab and Enter work its controls, and so does a gamepad (feature
  `gamepads`).
- The mouse cursor is released.
- The game gets no input except Escape and the gamepad's Start button, so that it
  can close the menu.

Outside a menu, the mouse works the controls and the game keeps the
keyboard. A click on the UI never reaches the game, nor do keys while someone types
in a text box.

`UiScreen` is a resource with the current state: `pointer_over()`, `typing()`,
`menu()`, `focused()`, and `rect(entity)` for where something is on the screen.
`focus(entity)` moves the keyboard focus.

If your own system in `InputSchedule` reads input, run it `.after(UiSystems)` so
that it doesn't see what the UI has used. Run it `.before(UiSystems)` to see
everything, such as the I that closes the inventory it opened.

## Drag and drop

Any part of the UI can be dragged: an item, a card, a skill, a row of a list. Put a
`UiDrag` beside it, and a `UiDrop` on the places that take it:

```json
{ "id": "hand", "components": {
    "UiPanel": { "layout": "row", "gap": 6 },
    "UiPlace": { "anchor": "bottom" },
    "UiDrop": { "accepts": ["card"] } } },
{ "id": "ace", "parent": "hand", "components": {
    "UiPicture": { "image": "cards/ace.png" },
    "UiPlace": { "size": [80, 120] },
    "UiDrag": { "kind": "card" } } }
```

`kind` is a name that you choose. A `UiDrop` with an empty `accepts` takes every
kind. An entity can have both components.

While something is dragged, it is drawn at the mouse with everything in it. The UI
doesn't move it anywhere: when the player puts it down, it goes back to its place and
your game gets a `UiDragged` message. Your system decides what the drop does:

```rust
fn play_cards(mut drags: MessageReader<UiDragged>, mut commands: Commands) {
    for drag in drags.read().filter(|d| d.kind == "card") {
        if let UiDragStep::PutDown { on: Some(place), .. } = drag.step {
            // The card moves to the panel it was dropped on.
            commands.entity(drag.entity).insert(ChildOf(place));
        }
    }
}

app.add_systems(InputSchedule, play_cards.after(UiSystems));
```

`step` is one of three:

- `PickedUp`.
- `PutDown`. `on` is the entity with the `UiDrop`, or `None` if nothing there takes
  this kind. `at` is the position on the screen, for dropping things into the world.
- `LetGo`. The player cancelled, or the entity left the screen.

The controls work without any code. Keyboard and gamepad need a menu that is open:

| | Mouse | Keyboard | Gamepad |
|---|---|---|---|
| Pick up or put down | Drag, or click twice | Enter | A |
| The same, with `secondary` set | Right button | Ctrl+Enter | X |
| The same, with `shift` set | Shift+click | Shift+Enter | Y |
| Choose a place | Move | Arrow keys | D-pad or stick |
| Cancel | | Escape | B |

What `secondary` and `shift` mean is up to your game, such as taking half of a stack.
While a menu is open, only the parts in it can be dragged or dropped on.

A `UiButton` or another control with a `UiDrag` keeps its own click. It can only be
dragged with the mouse.

`UiScreen` has `dragged`, `pick_up` and `let_go` to follow or change a drag from code.

For an inventory, [Delve's `items.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/delve/src/items.rs)
is a short one to copy from: a row of slots whose items change places.
[Outpost's `slots.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/outpost/src/slots.rs)
adds chests, half stacks, Shift+click and throwing things away.

## Turning, masks and blending

`UiEffect` changes how a part of the UI is drawn without affecting the layout, so it
can change every frame. This is a round minimap that turns with the player:

<!-- sample: let heading = 30.0; -->
```rust
let frame = commands.spawn((
    UiPlace::at(UiAnchor::TopRight).with_size(200.0, 200.0),
    UiPanel::invisible(UiLayout::Free),
    UiEffect::masked("ui/round.png"),
)).id();
commands.spawn((ChildOf(frame), UiPicture::new("ui/map.png"), UiEffect::turned(-heading)));
```

- `angle` (degrees, clockwise) and `scale` apply to the entity and its children.
  `pivot` is the point that stays in place: `[0.5, 1.0]` is the middle of the
  bottom edge, for a needle.
- `mask` shows the entity and its children through a picture's alpha. With nested
  masks, only the innermost applies.
- `blend` applies to the entity alone: `add` for glows, `multiply` to darken,
  `invert` for a crosshair that shows on any background.

Mouse clicks go by the position without the effect.

## Font and scale

`UiSettings` is a resource:

```rust
app.insert_resource(UiSettings {
    font: "fonts/pixel.fnt".into(),
    size: [1920.0, 1080.0],
    ..Default::default()
});
```

`font` is a `.ttf`, `.otf` or BMFont `.fnt` file in the asset folder. The default is
DejaVu Sans, which also fills in for characters missing from a [bitmap
font](text.md#bitmap-fonts). `size` is the window size at which one point is one
pixel. Multiply the size of the whole UI with `scale`, for an option in your
settings menu. `focus_color` is the outline around the focused control.

## In the editor

The UI is drawn over the scene. Click a part to select it, drag it to move it, and
drag its edges to resize it. Parts in a column, row or grid are placed by their
panel. View > Game UI hides it.

In a game with several [levels](whole-games.md), UI that belongs to a level only
shows while that level is on screen. Put a HUD that should always show outside
the levels.

[Island Chase](https://github.com/HungLo2020/Quasar/tree/main/examples/island-chase)
is a small game with its whole UI in a scene file.
