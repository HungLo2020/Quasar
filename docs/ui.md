# UI library

`quasar-ui` is a library for building interfaces in code: layout, widgets, keyboard
and gamepad focus, text editing, themes, docking and translation. The Quasar editor
is built with it, and it suits tools, desktop programs and games that don't use the
ECS.

For the menus and HUD of a component-based game, start with [Game
UI](game-ui.md). It uses this library and needs much less code.

## A first screen

A `Ui` keeps a tree of widgets between frames. You build the tree once and change
it when something changes:

```rust
use quasar_ui::*;

const START: ActionId = ActionId::new(1);

let mut ui = Ui::new(Theme::modern());
let menu = ui.add_root(
    Widget::Panel {
        layout: PanelLayout::Stack { direction: StackDirection::Vertical, gap: 8.0 },
        padding: Edges::all(16.0),
        clip: true,
        scrollable: false,
    },
    LayoutItem::anchored(Anchor::Center),
    Layer::Normal,
    false, // not modal
);
ui.add_child(
    menu,
    Widget::label(UiText::literal("My game"), TextStyle::Heading),
    LayoutItem::auto(),
)?;
ui.add_child(
    menu,
    Widget::Button { text: UiText::literal("Start"), action: Some(START) },
    LayoutItem::auto(),
)?;

// Every frame:
let input = UiInput::default();
let window = Rect::new(0.0, 0.0, 1280.0, 720.0);
let frame = ui.update(&input, window, 1.0, Edges::ZERO, &MonospaceMeasure, 1.0 / 60.0);
for event in &frame.events {
    if *event == UiEvent::Pressed(START) {
        println!("start the game");
    }
}
```

The arguments of `update` are the input, the window in pixels, the pixels per
layout unit, the edges to keep free (such as a phone's notch), how text is measured,
and the seconds since the last frame.

[Desktop Notes](https://github.com/HungLo2020/Quasar/tree/main/examples/desktop-notes)
is a complete program.

## Input and drawing

Add `quasar-ui` to your `Cargo.toml` with the features you need. None are on by
default:

| Feature | Adds |
|---|---|
| `input` | Input from `quasar-input`, and the [controls screen](#controls-screen) |
| `render2d` | `UiRenderer`, which draws with `quasar-render-2d` |
| `text-render2d` | Drawing with real [fonts](text.md) instead of the built-in 5x7 letters |
| `text` | Measuring with real fonts, for your own renderer |
| `icons` | Named icons on buttons and in lists |
| `pictures`, `pictures-gpu` | Pictures loaded from files in the background, and drawing them |
| `controls-file` | Saving key bindings |
| `viewport-gpu` | 3D views inside a panel |
| `accesskit` | Screen readers |
| `config`, `serde`, `math` | Settings values, serializable themes, conversions to `quasar-math` types |

With `input` and `render2d`, a frame looks like this:

<!-- sample: use quasar::input::FrameInput; use quasar_render_2d::Canvas; use quasar_ui::Edges;
let (mut input, mut ui, mut canvas): (FrameInput, quasar_ui::Ui, Canvas) = todo!(); let window = quasar_ui::Rect::ZERO; let dt = 0.0; -->
```rust
use quasar::input::{Button, MouseButton};
use quasar_ui::{BitmapTextMeasure, UiBindings, UiRenderer, events_from_frame_input};

let mut painter = UiRenderer::new(); // keep it between frames

let events = events_from_frame_input(&input, &UiBindings::default());
let frame = ui.apply_events(&events, window, 1.0, Edges::ZERO, &BitmapTextMeasure, dt);
if frame.consumed_pointer {
    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle,
                   MouseButton::Back, MouseButton::Forward] {
        input.consume_button_and_actions(Button::Mouse(button));
    }
    input.consume_pointer();
    input.consume_scroll();
}
if frame.consumed_keyboard {
    input.consume_keyboard();
}
if frame.consumed_text {
    input.consume_text();
}
painter.draw(&mut canvas, &ui);
```

`consumed_pointer`, `consumed_keyboard` and `consumed_text` say what the UI used.
Consume the same input before later game or application systems read it.
`consume_pointer` hides pointer position and button events, not scrolling or
bound actions. Use `consume_button_and_actions` before it for the mouse buttons
your application binds (including any additional `MouseButton::Other` values),
and `consume_scroll` for the wheel. Committed text is consumed separately from
keyboard transitions. Relative motion likewise has its own
`consume_relative_motion` method; consume it when a modal or pointer policy
must block mouse look, not simply whenever the UI handles a click.

The arrow keys, Tab, Enter and Escape work without setup. For a gamepad or other
keys, [bind](input.md#actions) the actions `ui_up`, `ui_down`, `ui_left`,
`ui_right`, `ui_next`, `ui_previous`, `ui_activate` and `ui_cancel`.

[Text](text.md#text-in-the-ui) shows the setup for real fonts.

The number in an `Image` stands for a texture that you give the painter with
`set_texture`. For one you rendered yourself on a transparent background, such as a
preview of an item, use `set_premultiplied_texture`. Its edges come out too dark
otherwise.

Pictures are scaled with the filter of the canvas's `DisplayOptions`. `set_filter` gives one picture its own,
such as `Filter::Linear` for a map between sharp icons.

`Ui::paint_list` returns drawing commands for a renderer of your own. Use one `Ui`
per window.

## Layout

A `LayoutItem` describes how a widget sits in its parent. Width and height are
`Auto`, `Fixed`, `Percent` or `Fill`, and there are builders for margin, alignment,
offset and `anchor`. A panel arranges its children with a `PanelLayout`:

- `Stack`: a column or a row.
- `Grid`: a fixed number of columns.
- `AutoGrid`: as many columns of at least `min_width` as fit, so that cards wrap to
  new rows when the window gets narrower.
- `Absolute`: children sit at their own offset or anchor.

A panel with `clip` cuts off what goes past its edges. With `scrollable` it scrolls
with the mouse wheel or a touchpad. The built-in themes show no scroll bars; set
`Theme::scroll_bar` to a width to show them everywhere, or call `set_scroll_bar` for
one panel.

A wheel reports lines and a touchpad physical pixels, so `UiInput` has both: `scroll`
and `scroll_pixels`. If you build the events yourself, they are `UiInputEvent::Scroll`
and `UiInputEvent::ScrollPixels`. A panel follows the fingers exactly; a list moves by
whole rows, and small movements add up until they make one. In widgets of your own,
`Ui::scroll_lines(&input)` gives both as lines, often less than one, and `WheelSteps`
adds them up to whole steps.

The `Layer` of a root says what lies on top, for drawing and for the mouse: `Hud` is
above `Normal`, and `Overlay`, for menus and dialogs, is above both. Within a layer the
root you added last is on top. For pixel art, `set_pixel_grid(Some(n))` rounds the layout to
whole pixels at scale `n`.

## Widgets

| Widget | Purpose | Main event |
|---|---|---|
| `Panel` | Arranges other widgets | |
| `Label` | Text. Use `Widget::label`, `wrapped_label`, or `shortened_label` to end long text in "…" | |
| `RichText` | [Mixed styles, key caps and pictures](#rich-text) | |
| `Button` | | `Pressed(ActionId)`, or `Activated` without an action |
| `Checkbox` | | `Changed`, a `Bool` |
| `Slider` | A number in a range | `Changed`, a `Float`; `Settled` when let go |
| `NumberInput` | A number to type or step | `Changed`, a `Number` |
| `Select` | One of several options, in a drop-down | `Changed`, a `UInt` |
| `Tabs` | One of several, in a row | `Changed`, a `UInt` |
| `TextInput` | One line of text, optionally a password | `TextChanged`, `Submitted` |
| `TextArea` | Several lines. Ctrl+Enter submits | `TextChanged`, `Submitted` |
| `Section` | A heading that opens and closes a panel. Use `Ui::add_section` | `Changed`, a `Bool` |
| `Progress` | A bar. `set_progress(id, None)` animates it when the total is unknown | |
| `Image` | A picture | |
| `List` | Rows of text | `Changed`, a `UInt` |
| `VirtualList` | Thousands of rows that you draw; only visible rows cost anything | `Changed`, a `UInt` |
| `Binding` | A key binding, for the controls screen | `RebindRequested` |
| `Custom` | A space that you draw into, such as a map or a model preview | Pointer events |
| `Spacer` | Empty space | |

For lists whose rows hold widgets, and for trees, inspectors and resizable panes, see
[Lists, trees and inspectors](ui-data.md). There is no table widget.

`Ui::add_child` returns a `NodeId`. Use it to read and change the widget later: for
example `set_text`, `set_enabled`, `set_visible` or `number`. `Changed` events
carry the id too.

Long text runs over the edge of a button or tab by default. `set_text_overflow` can
shorten it, or slide it back and forth. `set_slider` changes how a slider reacts to
keys and where its label is.

Any widget can also have:

- a tooltip: `set_tooltip(id, Some(Tooltip::text("Save the game")))`. With
  `on_focus` it also appears beside the focused widget, for keyboard users.
- drag and drop: `set_drag_source` with a `DragPayload`, and `set_drop_target` with
  the kinds it accepts. The UI sends `DragStarted`, `Dropped` and `DragCancelled`.
  With `ui.set_click_to_carry(true)` players can also click to pick up and click to
  put down, or use Enter and the arrow keys. `pick_up` starts that from code.
- an icon: `set_icon(id, Some(Icon::new("save")))`, with the feature `icons`.
- pointer events of its own, such as `PointerPressed` and `HoverEnter`, with
  `set_pointer_events`.

## Focus and modal dialogs

Tab and Shift+Tab move the keyboard focus, and Enter activates. By default the
arrow keys go through the widgets in order. For grids and menus with several
columns, let them move to the nearest widget in their direction:

<!-- sample: use quasar_ui::*; let mut ui = Ui::new(Theme::modern()); -->
```rust
ui.set_focus_navigation(FocusNavigation::Directional);
```

`set_focus_navigator` takes a rule of your own. `focus(Some(id))` moves the focus
from code.

Hovering a button also focuses it, so that a menu never highlights two. For desktop
programs, where hover and focus are separate, use
`set_hover_policy(HoverPolicy::Independent)`.

For a dialog, add a root with `modal: true` and call `set_modal(Some(root))`: the
focus stays inside, and nothing behind it reacts. Remove the root to close it. Escape sends `Cancelled`; what that closes is up to you.

### Rebuilding the tree

Many programs find it simpler to rebuild part of the tree than to update it.
Give the widgets keys, and the focus stays where it was:

<!-- sample: use quasar_ui::*; let mut ui = Ui::new(Theme::modern()); let button = ui.add_root(Widget::Spacer, LayoutItem::auto(), Layer::Normal, false); -->
```rust
ui.set_key(button, Some("item-42".into()))?;
```

`remove(id)` removes a widget and its children, and `clear()` removes everything. If
you create a new `Ui` every frame instead, call `carry_scroll(&old)` before its first
layout and `carry_from(&old)` after it. That keeps the caret, unsubmitted text,
drags and pressed buttons.

## Themes and styles

`Theme::modern()`, `light()` and `retro()` are ready to use. `Theme::for_desktop`
follows the system's light or dark setting. All colors, sizes and gaps are public
fields, and `Theme::sprites` replaces the flat boxes with stretchable pictures.

Single widgets can look different:

<!-- sample: use quasar_ui::*; let mut ui = Ui::new(Theme::modern()); let title = ui.add_root(Widget::label(UiText::literal("x"), TextStyle::Body), LayoutItem::auto(), Layer::Normal, false); -->
```rust
let shade = Gradient::vertical(Color::rgb(40, 60, 120), Color::rgb(20, 30, 60));
ui.set_style(title, Some(NodeStyle::shaded(shade).with_radius(4.0)))?;
ui.set_text_color(title, Some(Color::rgb(255, 220, 120)))?;
```

`set_colors` changes the colors of a control's states, `set_text_size` its text, and
`set_sprites` its pictures. `NodeStyle::with_blend` adds, multiplies or inverts what
is behind.

`set_paint_transform` turns or scales a widget and its children, and `set_mask`
shows them through a picture's alpha. Neither affects layout or clicks. Angles are
in radians:

<!-- sample: use quasar_ui::*; let mut ui = Ui::new(Theme::modern()); let needle = ui.add_root(Widget::Spacer, LayoutItem::auto(), Layer::Normal, false); let speed = 1.0; -->
```rust
ui.set_paint_transform(needle, Some(PaintTransform::turned(speed).with_pivot(0.5, 1.0)))?;
```

`Theme::contrast_ratio` computes the WCAG contrast of two colors, to check that text
is readable.

## Rich text

`Widget::RichText` combines text runs with their own color and look, key caps, and
pictures. It wraps like a label:

```rust
use quasar_ui::{Color, RichSpan, TextLook};

let spans = vec![
    RichSpan::text("Dana found "),
    RichSpan::run("Old Lantern", Some(Color::rgb(90, 200, 255)), TextLook::PLAIN.bold()),
    RichSpan::text("!"),
];
```

`RichSpan::Key` draws a key cap, for hints such as "Press [F]", and
`RichSpan::Image` an inline picture.

## Text fields

`TextInput` and `TextArea` handle selection, word movement, copy and paste, and
input methods for languages such as Japanese. `set_text_filter` limits which
characters can be typed, `set_caret_blink` makes the caret blink, and
`set_select_on_focus` lets the first click select everything, as number fields do.

Copy and paste work inside the program from the start. For the system clipboard, pass
the `Clipboard` of [`quasar-window`](windows.md) to `set_clipboard`, wrapped in an
`FnClipboard`.

The lines of a `TextArea` break where the language allows it: after spaces and hyphens,
between the characters of Chinese and Japanese, but never at a nonbreaking space or
before a closing bracket. A word wider than the box breaks between characters, and an
accent or a family emoji stays whole. A single character wider than the box is cut off
at its edge. This needs shaped fonts (`ShapedTextMeasure`); with a bitmap font, lines
break at spaces only. In text that mixes Arabic or Hebrew with English, each line keeps
the direction of its paragraph.

`TextArea` has no syntax highlighting. For code or long documents, see
[Text editors and terminals](text-editors.md).

`LineEditor` is the same editing without a widget, for text you draw yourself. Call
`apply` with each frame's `UiInput` and it returns what changed. Builders set the
maximum length, what separates words and what happens to pasted line breaks.

### Undo and redo

Every text field takes back its own edits with Ctrl+Z, and does them again with
Ctrl+Shift+Z or Ctrl+Y. On a Mac it is Cmd. The letters are the ones the keyboard
layout types, so this also works on German and French keyboards.

Typing goes back word by word. A paste, a cut and a deleted selection are one step
each, and the selection comes back with them. For a menu, use `undo_text`,
`redo_text`, `can_undo_text` and `can_redo_text`:

```rust
use quasar_ui::{HistoryLimits, NodeId, Ui, UiResult};

fn undo_clicked(ui: &mut Ui, notes: NodeId) {
    if ui.can_undo_text(notes) {
        ui.undo_text(notes);
    }
}

fn remember_more(ui: &mut Ui, notes: NodeId) -> UiResult<()> {
    ui.set_text_history(notes, HistoryLimits { steps: 1000, bytes: 1 << 20 })
}
```

- A field remembers 200 steps and 256 KiB of changed text. The oldest steps go first.
- Password fields remember nothing. For a `LineEditor` that holds a secret, pass
  `HistoryLimits::NONE` to `with_history`.
- When your program sets another text, the steps before it are gone. A UI that is
  [built anew](#rebuilding-the-tree) keeps them for a field whose text is the same.
- A focused field takes the keys, even with nothing left to undo. Your program's own
  undo should run only for keys that the UI did not consume.

## Menus, pickers and views

These modules build common tool interfaces out of the widgets above. For lists, trees,
inspectors and resizable panes, see [their own page](ui-data.md).

| Module | Provides |
|---|---|
| [`menu`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-ui/src/menu.rs) | Menu bars and context menus with shortcut labels and check marks |
| [`ColorPicker`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-ui/src/color_picker.rs) | A color square with hue and opacity bars and a hex field |
| [`viewport`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-ui/src/viewport.rs) | Mouse input for a 2D or 3D view inside a panel. `viewport_target` (feature `viewport-gpu`) gives your renderer the texture to draw it to |

A menu item names a command, and choosing it gives `MenuEvent::Chosen(command)`. Its
`shortcut` is only the text at the right; `Commands` makes the keys work.

### Keyboard shortcuts

`Commands` (feature `input`) lists the commands of a program with their keys. It puts
the keys into the menus and turns key presses into the same command names that the
menus give:

<!-- sample: use quasar_ui::{*, menu::{Menu, MenuItem}}; let has_note = true;
let (mut ui, keyboard) = (Ui::new(Theme::modern()), quasar_input::InputState::default().frame(0));
let area = Rect::new(0.0, 0.0, 1280.0, 720.0); fn act(command: &str) {} -->
```rust
use quasar_input::KeyLayout;

let mut commands = Commands::new([
    Command::new("save").key("Ctrl+S"),
    Command::new("redo").key("Ctrl+Shift+Z").key("Ctrl+Y"),
    Command::new("note.delete").key("Delete").only_in("notes"),
]);

// Before you build the menus:
let mut menus = [Menu::new("File", vec![MenuItem::new("Save", "save")])];
commands.enable("note.delete", has_note);
commands.fill(&mut menus, &KeyLayout::new());

// Each frame, once for each window with that window's input:
let input = from_frame_input(&keyboard, &UiBindings::default());
let frame = ui.update(&input, area, 1.0, Edges::ZERO, &MonospaceMeasure, 0.016);
for command in commands.pressed(&keyboard, &frame, &["notes"]) {
    act(&command); // what MenuEvent::Chosen calls too
}
```

- **Exact keys.** Ctrl+Shift+S doesn't also give the command of Ctrl+S. Ctrl stands
  for Cmd too, a letter is the one the key types, and a Mac shows `⌘S`.
- **The interface goes first.** While a text field has the focus, letters are typed
  and Ctrl+C and Ctrl+Z belong to the field; Ctrl+S still works. Nothing happens while
  a word is composed with an input method.
- **Dialogs and menus** stop all commands except those with `in_dialogs()`.
- **Places.** The last argument of `pressed` names the parts of the window that are
  active, the innermost first. A command with `only_in` works only there, and goes
  before one with the same keys that works everywhere.
- **Disabled commands** are gray in the menu, and their keys do nothing.
- **Held keys** give a command once. `repeats()` gives it again and again.

To let people choose keys, change `shortcuts` of a command, look for `conflicts()`,
and save `shortcuts()`, a table of names and texts such as `"Ctrl+S"`.
`set_shortcuts` takes it back; commands that are not in the file keep their keys.

For the controls of a game, which are held or come from a controller, use
[actions](input.md#actions) instead.

## Docking

A `DockArea` holds panels that users resize, rearrange as tabs, maximize and
close:

<!-- sample: use quasar_ui::{*, dock::*}; let mut ui = Ui::new(Theme::modern());
let root = ui.add_root(Widget::Panel { layout: PanelLayout::Absolute, padding: Edges::ZERO, clip: true, scrollable: false }, LayoutItem::fill(), Layer::Normal, false);
let area = Rect::new(0.0, 0.0, 1280.0, 720.0); let input = UiInput::default(); -->
```rust
let mut dock = DockArea::new(DockLayout::new(DockNode::split(
    DockAxis::Horizontal,
    0.75,
    DockNode::tabs(&["Map"]),
    DockNode::tabs(&["Party", "Log"]),
)));
dock.set_fixed(&["Map"]); // can't be closed

// Build the UI. `root` is a panel with `PanelLayout::Absolute` at 0, 0.
let text_width = |text: &str| MonospaceMeasure.measure(text, 14.0).x;
for (panel, rect) in dock.build(&mut ui, root, Vec2::ZERO, area, &text_width) {
    // Add the widgets of `panel` at `rect`.
}
dock.finish(&mut ui, root, Vec2::ZERO);

// After `ui.update`:
let frame = ui.update(&input, area, 1.0, Edges::ZERO, &MonospaceMeasure, 0.016);
let mut changes: Vec<DockAreaEvent> = frame.events.iter().filter_map(|e| dock.event(e)).collect();
changes.extend(dock.pointer(input.pointer, input.primary_down));
changes.extend(dock.wheel(input.pointer, ui.scroll_lines(&input)));
```

Rebuild the UI when there are changes. On `DockAreaEvent::Changed`, `Activated` and
`Closed`, also save `dock.layout()`; the feature `serde` makes it serializable.
`dock.show("Log")` reopens a closed panel where it was.

Panels can also float in their own windows. Set `dock.tear_off`; when a tab is
dragged out you get `DockAreaEvent::TornOff`. Call `float`, open a window with a
second `DockArea` for it, and use `dock_back` when it closes.

`dock.cursor()` and `ui.cursor_at` return which mouse cursor to show.

## Localization

Give texts a key and a fallback, then install a table per language:

<!-- sample: use quasar_ui::{Theme, Ui}; let mut ui = Ui::new(Theme::modern()); -->
```rust
use quasar_ui::{Localization, StringTable, UiText};

let english = StringTable::parse("en", "menu.start = Start\nparty.one = {n} hero\nparty.other = {n} heroes")?;
let spanish = StringTable::parse("es", "menu.start = Empezar")?;

let localization = Localization::negotiate("es-MX", &[english, spanish], "en");
ui.set_localization(&localization);

let start = UiText::keyed("menu.start", "Start");
let party = localization.format_count("party", "{n} heroes", 3, &[("n", "3")]);
```

`negotiate` looks in `es-MX`, then `es`, then the default language. `format` fills in
`{name}` placeholders. `format_count` also picks between the endings `.zero`, `.one`
and `.other`.

To find problems, `Ui::missing_keys` lists texts on screen without a translation, and
`StringTable::pseudo` makes a fake language with longer words, which reveals text that
doesn't fit.

## Controls screen

`ControlsScreen` (feature `input`) lists actions and lets players rebind them, for
keyboard and mouse or for a gamepad:

<!-- sample: use quasar_ui::*; use quasar::input::{Bindings, FrameInput};
let (mut ui, panel, bindings, defaults, input, frame): (Ui, NodeId, Bindings, Bindings, FrameInput, UiFrame) = todo!(); -->
```rust
const RESET: ActionId = ActionId::new(20);
let entries = vec![
    ControlEntry::new("jump", UiText::literal("Jump")),
    ControlEntry::new("fire", UiText::literal("Fire")),
];
let mut controls = ControlsScreen::new(entries, &bindings, defaults);
controls.build(&mut ui, panel, RESET)?;

// Every frame, after `ui.update`:
for event in &frame.events {
    controls.handle_event(&mut ui, event)?;
}
if let ControlsOutcome::Rebound { .. } = controls.capture(&mut ui, &input.pressed_buttons())? {
    let changed = controls.bindings(); // use and save these
}
```

Pressing Escape cancels. An action with an axis, such as moving left and right, asks
for two keys. For gamepad sticks, also call `capture_axes`. Actions that share a key
are marked, and `conflicts()` lists them. With the feature `controls-file`,
`save_bindings` and `load_bindings` store the result. Loading keeps defaults for
actions that are new since the file was saved.

[Input](input.md) covers bindings in general.

## Console

`quasar_ui::console` is an in-game command line with history and completion. You
describe commands by their syntax:

```rust
use quasar_ui::console::{ArgKind, Choice, CommandSet};

let mut commands = CommandSet::<Vec<&str>>::new();
commands
    .kind("item", ArgKind::choices(|items: &Vec<&str>, _| {
        items.iter().map(|name| Choice::new(*name, "")).collect()
    }))
    .kind("count", ArgKind::Number { min: 1, max: 99 })
    .command("give <item> [count]", "Add items");

let items = vec!["sword", "shield"];
let command = commands.parse("give sword 3", &items)?;
assert_eq!(command.number(1), Some(3));
```

`Console` is the overlay. Each frame, call `handle` with the command set and the
input, run the command if it returns `ConsoleOutcome::Command`, and call `build` to
add its widgets to a `Ui`.

[Console and remote control](tools.md) covers developer commands for games made with
components.

## Redrawing on demand and screen readers

A desktop program shouldn't redraw when nothing changes. `Ui::next_change()` returns
the seconds until the UI will look different without input, or `None`. The [app
runner](app-runner.md) can sleep until then.

`Ui::access_tree` describes the interface for screen readers, and the feature
`accesskit` connects it to the operating system. Give widgets without text, such as
icon buttons, a name with `set_access_name`.
