# Shared UI architecture

`quasar-ui` is the independently consumable retained UI foundation for games,
development tools and the optional Quasar editor. Its controls support main
menus, pause screens, settings dialogs, HUD widgets, modal confirmations and
overlays, and the editor's docked workbench is built from the same widgets
([#43](https://github.com/HungLo2020/Quasar/issues/43), done).

A game's own menus and score are easiest made of components, which this crate
turns into widgets: see [Game components](components.md#on-screen-ui) (crate
`quasar-systems`). This page is about the widgets themselves.

## Shared game and editor UI

The optional [editor](editor.md) and its tile map tools use `quasar-ui`,
`quasar-window`, `quasar-input`, `quasar-app`, and Quasar renderers composed on
one caller-owned VulkanicGAL device/frame. They use the same public widgets as
ordinary games, without Qt, KDE widgets, Kirigami, GTK or a separate editor UI
framework. Reusable controls belong in `quasar-ui`; editor-specific
document/workspace coordination belongs in `quasar-editor`.

What was built for the editor is in `quasar-ui` for any game or tool:

- docking with movable, resizable panels ([Docking](#docking)), trees
  (`tree`), property inspectors (`property`) and a colour picker
  (`ColorPicker`)
  ([#44](https://github.com/HungLo2020/Quasar/issues/44)); tables are not
  built yet;
- live embedded 2D/3D viewports on shared GAL targets (`viewport`,
  `viewport_target`, feature `viewport-gpu`)
  ([#45](https://github.com/HungLo2020/Quasar/issues/45));
- an accessibility tree with an AccessKit bridge (feature `accesskit`).

Essential editing operations are also exposed through public Rust APIs and
CLI/headless workflows. Games keep their own world model, ordinary Cargo
commands and the choice of which Quasar crates to adopt.

## Current ownership

The crate owns UI state and layout. It owns no window, GPU device, swapchain,
ECS or scene graph, and it never submits GPU work itself. A game builds a widget
tree, advances it with an input snapshot, decides what each event means, and
draws the resulting layout with its own renderer or through the optional
`quasar-render-2d` adapter.

## Why a retained tree rather than immediate mode

The audited games repeatedly hand-build menus with page stacks, focus indices,
confirmation timers, rebind capture state and input suppression flags:

- **MicroMages** has custom pixel settings pages, fixed key/gamepad mapping,
  rebind capture, pause/input suppression and TOML controls/display/audio.
- **Jackal** has a 256-sized custom menu canvas, page stack, confirmation timer,
  rebind capture, display apply/keep/revert, focus-loss pause and a pixel HUD.
- **MissileCommand** has a pixel HUD, CLI options, a simple pause/help state and
  mouse-capture edges, but no full settings menu.
- **MattMC** has retained `Screen`/widget trees, grid layout, `EditBox`,
  narration/accessibility metadata, options sub-screens and modal dialogs.
- **BlackOps** was not present locally, so no audit was claimed for it.

A retained tree gives every game the parts that were being rewritten: stable
node identity, explicit focus order, modal scopes, pointer capture, drag state,
rebind isolation and consumed-input reporting. It also keeps layout separate
from drawing so a software renderer (Jackal/MissileCommand style) and a GAL
renderer can consume the same tree.

The alternative — immediate mode — was rejected because these games already
retain page/focus state across frames; rebuilding that state per frame would
move semantics into the engine or force every game to duplicate it. A pure
immediate API would also make modal trapping and rebind capture harder to audit.

## Composition model

```text
Ui
├─ Theme { colors, sizes, padding, gap, borders, transition rate }
├─ nodes: BTreeMap<NodeId, UiNode>
│    UiNode { widget, layout item, layer, visible, enabled, modal, state, scroll }
├─ roots: [NodeId]
├─ focus order / current focus
├─ modal scope (node id)
├─ pointer capture / slider drag / rebind capture
└─ localized strings: BTreeMap<key, value>

update(UiInput, viewport, dpi scale, safe area, measure, dt) -> UiFrame
  ├─ layout: stack | grid | absolute
  ├─ interaction: hover, press, drag, keyboard navigation
  ├─ text editing: cursor, anchor, insert/delete, selection
  └─ events: pressed | changed | text | submitted | focus | rebind | cancelled
```

- `add_root(widget, layout, layer, modal)` creates a layer-scoped root.
- `add_child(parent, widget, layout)` inherits the parent's layer.
- `set_visible`, `set_enabled`, `set_text`, `set_value`, `set_checked`,
  `set_selected` and `set_scroll` mutate nodes without rebuilding the tree.
- `set_modal(Some(id))` traps focus and pointer/keyboard input to that subtree.
- `focus(Some(id))` selects a focus target explicitly.
- `update` is the only clock and the only place that produces events. Layout is
  computed in physical pixels from the viewport rect, DPI scale and safe-area
  insets, so resizing and DPI changes do not rebuild widgets.

Games keep ownership of semantics. The crate emits action ids and values; it
does not know that action 7 means "quit" or that a slider is master volume.
Actions are `ActionId(u64)` supplied by the caller. Values are `Float`, `Bool`,
`UInt` or `Text`.

## Layout

`LayoutItem` supports `Auto`, `Fixed`, `Percent` and `Fill` lengths, margins,
offsets and `Start`/`Center`/`End`/`Stretch` alignment. Panels lay out children
as a vertical/horizontal stack, a fixed-column grid or absolute positioning.

- Panels with `clip` clip descendants to their rect.
  `Ui::set_paint_overflow(id, true)` lets one node paint past its own rect,
  clipped only by its parent (focus rings, shadows, glows, badges, selection
  frames that overlap the row above); its hit area stays its own rect.
- With `Theme::scroll_bar` above 0 (its width; the built-in themes have 0)
  panels, lists and virtual lists that hold more than fits show a scroll bar
  over their right edge, to drag or to click beside. `Ui::scroll_bar_at` tells
  whether a point is on one.
- `Ui::set_scroll_bar` gives one of them a `ScrollBar` of its own: where it
  stands (from the right edge, or beside a column in the middle), pictures for
  the track and the thumb, the shortest thumb, and whether a press beside the
  thumb brings it there (`jumps`) or only takes hold of it.
  A game that paints its nodes itself finds them in `Ui::shown_scroll_bars`.
- Panels with `scrollable` clamp `scroll` to the content extent and report
  `content_size` (padding included), measured without the current scroll, so
  the range is the same wherever the panel is scrolled; scrolling never grows unbounded memory.
- Layout is deterministic and bounded; invalid or non-finite values are clamped
  or rejected rather than propagated into draw commands.
- `Layer::{Normal, Overlay, Hud}` is preserved on every `LayoutEntry`, so games
  can draw HUD/overlay layers in their own order. A modal root is drawn with the
  modal panel treatment and a focus border.

## Widgets

| Widget | Behaviour | Focusable |
|---|---|---|
| `Panel` | Stack/grid/absolute container; padding, clip, scroll | no |
| `Label` | Literal/localized text; `Body`/`Heading`/`Small`/`Dim` | no |
| `Button` | Keyboard activation or pointer release over original target → `Pressed(ActionId)` | yes |
| `Slider` | Bounded/stepped float; drag and arrow keys → `Changed` (see [Sliders](#sliders)) | yes |
| `Checkbox` | Boolean toggle → `Changed(Bool)` | yes |
| `Select` | One-of-many choice with a chevron; a click or Enter opens a drop-down of its options (mouse, arrows, Enter, Escape), which scrolls when the window is too small for all → `Changed(UInt)`; `Ui::open_select`, `set_open_select`, `select_option_rect` | yes |
| `Tabs` | One-of-many tab row → `Changed(UInt)` | yes |
| `TextInput` | Committed text, cursor/anchor, max length, password | yes |
| `NumberInput` | A number to type or step, kept within limits (see [Number boxes](#number-boxes)) → `Changed(Number)` | yes |
| `TextArea` | Text of several lines with wrapping and scrolling (see [Text editing](#text-editing)) | yes |
| `Section` | A heading that opens and closes the panel under it (see [Sections](#sections)) → `Changed(Bool)` | yes |
| `Progress` | Read-only bar. `Ui::set_progress(id, Some(0.4))` fills it; `None` shows that the total is unknown, with a part that moves to and fro | no |
| `Image` | Texture id, optional source rect, size, tint (white icons in a player's colour); or a picture from a file with `Ui::set_picture` (see [Pictures from files](desktop-programs.md#pictures-from-files)) | no |
| `List` | Selectable rows that fill the list's height, scroll with the wheel and keep the keyboard selection in view; `Ui::list_scroll`, `set_list_scroll`, `scroll_list_to`, `list_at_end` | yes |
| `VirtualList` | Many thousands of rows of a fixed height; paints only the rows in view (`Ui::visible_rows`, `scroll_to_row`) as slots the game fills | yes |
| `RichText` | Words, key caps and inline images in wrapped rows (see [Rich text](#rich-text)) | no |
| `Custom` | A cell the game paints itself (item slot, model preview, map) that still takes part in layout, clipping, hit tests and pointer events | when `focusable` |
| `Binding` | Rebindable action label/value row | yes |
| `Spacer` | Flexible gap | no |

Text is `UiText::literal(...)` or `UiText::keyed(key, fallback)` resolved through
`Ui::set_localized`. Measurement is the `TextMeasure` trait: core provides
`MonospaceMeasure`; feature `render2d` provides `BitmapTextMeasure`, matching the
6×7 bitmap font used by `quasar-render-2d`; feature `text` provides
`ShapedTextMeasure` backed by `quasar-text`, including fallback, bidi and caret
geometry. For letters drawn on a sheet, `render2d` has `PictureText`
([picture fonts](text.md#picture-fonts)).

## Focus, modality and input isolation

- The first focusable node is focused automatically on the first update unless
  `focus` or `set_modal` already set the target. This fixed the "Enter does
  nothing on first launch" class of bug in the demos.
- `next`/`previous` cycle the focus order. `up`/`down` change a focused
  list/select/tab selection or otherwise cycle focus. `left`/`right` adjust
  sliders/selects/tabs or move the text caret. With
  `Ui::set_focus_navigation(FocusNavigation::Directional)` every arrow instead
  moves focus to the nearest focusable widget in that direction on screen
  (grids, two-column menus, toolbars above lists); the default `TreeOrder`
  keeps tree order. A game with its own rule (a ported game's menus, console
  UI guidelines, grids that wrap) implements `FocusNavigator` and calls
  `Ui::set_focus_navigator(Some(Arc::new(rule)))`: Quasar passes it the
  focused rect and the visible, enabled candidates inside the open modal, and
  it returns the target (`DirectionalNavigator` is the built-in rule, to fall
  back on). `activate` activates the focused control; `cancel` emits
  `Cancelled` and clears text-field focus when applicable. The caller owns
  page and modal dismissal.
- Rebuilding keeps the keyboard user's place. `Ui::remove(id)` removes a
  subtree and `Ui::clear()` every node (a rebuild in place). Removing the
  focused node leaves a `FocusAnchor` (its last rectangle, its key and its
  place in the focus order) and no focused node. At the next layout a
  node with the same key (`Ui::set_key(id, Some(key))`) takes focus with
  no input. Otherwise the next arrow moves from the anchor's rectangle (a
  `FocusNavigator` gets `from = Some((NodeId::DETACHED, rect))`), and Tab /
  Shift+Tab / tree-order arrows go to the node now in the removed node's
  place in the focus order or the one before it. The anchor clears once
  focus lands on a node or the pointer moves, presses or scrolls.
  Activation does nothing while anchored; a game that wants Enter to act on
  the removed widget reads `Ui::focus_anchor()` itself. A focused widget that
  is hidden or disabled, itself or through a parent, loses the focus in the same
  way at the next layout, and the update says `FocusChanged(None)`. A game that builds a
  fresh `Ui` instead carries `old.focus_memory()` over with
  `new.set_focus_anchor(..)`.
- `Ui::set_tooltip` shows more about a node under the pointer, and with
  `Tooltip::on_focus` also about the one with the focus while keys or a
  controller are used. It stays in the window: `TooltipPlacement` says beside
  what. With `Tooltip::with_size` the game draws it, in the `rect` of
  `Ui::active_tooltip`. For a tooltip that belongs to no node, such as one for a
  slot in a grid that the game draws, `TooltipPlacement::place` gives the place
  alone.
- Selection feedback changes in the same update as navigation, without fading
  the previous focus border. Mouse movement selects hovered menu controls;
  keyboard/controller navigation suppresses hover until the mouse moves again
  (`HoverPolicy::FocusFollowsHover`, the default). With
  `Ui::set_hover_policy(HoverPolicy::Independent)` hovering never moves focus
  and `hovered` always says whether the pointer is over a widget, so hover and
  focus can both be highlighted (desktop style).
  `Ui::set_hover_pass_through(id, true)` (Godot's `mouse_filter = PASS`) makes
  the interactive node under a hovered node report `hovered` as well, for a
  text box inside a button whose edge must still light up, or badges and
  overlay labels; presses, clicks and focus still go to the topmost node only.
  Hover does not steal focus
  from a text field being edited, and text fields acquire pointer focus on
  click.
- Hit tests are half-open: `Rect::contains` and `Viewport::contains` include
  the left and top edges but not the right and bottom ones, so a point on an
  edge two widgets share hits exactly one of them. `Rect::contains_inclusive`
  keeps the old test. `Clipboard` is `Send + Sync`, so `Ui` is `Sync`.
- Buttons activate on release over the button where the press began. Dragging
  outside cancels the click; returning inside before release allows activation.
  Tabs select the clicked tab directly.
- Modal subtrees exclude outside nodes from focus order and interaction. This is
  the confirmation-dialog guarantee (quit/restart prompts cannot be bypassed by
  clicking the menu behind them).
- `UiFrame` reports `consumed`, `consumed_pointer`, `consumed_keyboard` and
  `consumed_text` independently. Games suppress only the gameplay channels the
  UI actually claimed. A text field can consume typing while mouse look keeps
  working when the pointer was not consumed.
- Pointer capture and slider drags survive movement outside the widget bounds.
- `FrameInput` consumption masks input for the rest of that frame and clears
  handled edges from the underlying input state. It preserves physical cursor
  position, held buttons and action values for the next frame. Games must keep
  consuming channels each frame while their UI owns them; focus loss remains a
  separate device reset. This lets stationary clicks and held drags work even
  when a menu calls `consume_all()` every frame.
- Rebinding: `begin_rebind`, `finish_rebind`, `cancel_rebind`. While capturing,
  navigation/gameplay input is isolated and the game decides how the next event
  becomes a binding string. This mirrors MicroMages/Jackal rebind flows without
  putting key encoding in the UI crate.

### Shortened text

`Widget::shortened_label(text, style, lines)` (`LabelWrap::Shorten`) shows at
most `lines` lines and ends in "…" when text is left over. `List` rows shorten
the same way. For text a game draws itself, `shorten_text` and `shorten_lines`
return the cut text.

### Text that is too long for its widget

A button, tab, checkbox or slider paints its text over its edge when it has no
room. `Ui::set_text_overflow` changes that for one node:

- `TextOverflow::slide(margin)` slides the text to its end and back inside the
  widget. For another movement, `TextOverflow::Slide` takes a function from
  seconds and the length that doesn't fit to how far the text has moved.
- `TextOverflow::Shorten { margin }` cuts it and ends it in "…".

Text that fits looks the same as without either. `Ui::next_change` counts a
text that slides as something that moves.

### Sliders

`ThemeSprites` has pictures for the track and the handle in every state
(`slider_track`, `slider_handle`) and the size of the handle
(`slider_handle_size`). `Ui::set_slider` gives one slider `SliderOptions`:

- `centered` shows only the label, in the middle. The game words it, such as
  "Music: 50%", and sets it again with `Ui::set_text` when the value changes.
- `keys: SliderKeys::WhileEditing { on_focus }` lets Left and Right move the
  focus until Enter or Space starts editing. The same keys, or moving on, end it.
  With `on_focus`, a click or Tab on the slider starts it too.
  `Ui::slider_editing` tells which one is edited. Its handle has the focused
  picture meanwhile, and before that the track has.
- `key_step` is how far a key press moves the value: Left, Right and Enter,
  which starts over from the end. A drag and a screen reader snap to `step`.

### Reflowing grids

`PanelLayout::AutoGrid { min_width, gap }` puts as many equal columns of at
least `min_width` as fit, so cards move to new rows when the window resizes.

### Number boxes

`Widget::NumberInput` has a label, a value, `min`, `max`, `step` and the digits
it shows after the point.

- Up and Down step it, PageUp and PageDown step ten times. The two buttons step
  too, and repeat while held.
- Typing edits the text. Enter or moving focus away takes it, limited to `min`
  and `max`. Escape, or text that is no number, leaves the value as it was.
- `Changed` with `UiValue::Number` is sent when the value changes, not for each
  key. `Ui::number` and `Ui::set_number` read and set it.

### Sections

`Ui::add_section(parent, title, open, body, item)` adds a heading and the panel
it opens and closes, and returns both. A click or Enter toggles it, Right opens
and Left closes. `Ui::set_section_open` does it from code.

### Sleeping between changes

`Ui::next_change()` says how many seconds until the UI looks different with no
input: 0 while a hover fades, the time to the next caret blink or tooltip, or
`None` when it is still. A program that sleeps
([Desktop programs](app-runner.md#desktop-programs)) passes it to
`AppContext::wake_after`.

## Text editing

`TextArea` is a box of several lines for notes and messages. It wraps at its
width, scrolls with the wheel and the caret, and draws only the lines in view.
Enter breaks the line, Ctrl+Enter sends `Submitted`, and Tab moves on. Up and
Down go by the lines on screen; Ctrl+Home and Ctrl+End reach the ends. It has no
undo and no syntax colours, so it is not a code editor.

`TextInput` supports committed text, cursor and anchor selection, insertion,
backspace/delete, home/end and shift-selection. Committed text arrives as a
separate `UiInput::text` string so IME/OS text is never confused with physical
key state. Validation and submit handling stay in the game through
`TextChanged`/`Submitted`. Password fields mask rendering but keep the same
editing model.

## Themes and accessibility primitives

`Theme::retro()` (pixel-art palette, 14 px body, 24 px rows) and
`Theme::modern()` (16 px body, 30 px rows, blue accent) are ready-made palettes,
and `Theme::light()` is the light counterpart of `modern`. `Theme::for_desktop`
follows the desktop's dark/light setting and accent colour; see
[Desktop programs](desktop-programs.md#dark-light-and-the-accent-colour).
Every colour, font size, row height, padding, gap, border and focus width is a
public field; games can build a custom theme without forking widgets.

`Theme::contrast_ratio(foreground, background)` implements the WCAG 2.x
relative-luminance formula (alpha ignored) so palettes can be audited. Widgets
track `WidgetState { hovered, pressed, hover_t, focus_t, press_t }`. Hover and
press amounts can animate; `focus_t` switches immediately between 0 and 1. Focus
is drawn with a distinct border, so keyboard users get visible focus equivalent to
mouse hover. Text is always literal or localized; no widget conveys state by
colour alone. `Ui::access_tree` describes the interface for screen readers
(roles, names, values, states, bounds; `Ui::set_access_text` for a custom cell
that draws text), screen-reader requests arrive in
`UiInput::access`, and feature `accesskit` (on `quasar-ui`, `quasar-window` and
`quasar-app`) connects it to the platform through AccessKit; see the
[crate README](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-ui/README.md).

## Rendering integration

The core crate produces `LayoutEntry { id, rect, clip, paint_clip, layer }`
(`clip` for hit tests, `paint_clip` for painting) plus each node's
widget, resolved text and transition state. Any renderer can consume this list.

Feature `render2d` adds `UiRenderer`, which appends ordered quads to a caller's
`quasar_render_2d::Canvas`:

```rust
let mut painter = UiRenderer::new();
painter.set_texture(image_id, texture_id);
painter.draw(&mut canvas, &ui);
```

The adapter creates no device, swapchain, target or submission. The caller still
owns the canvas, textures, render pass and submission, so UI is composited in the
same GAL frame as 2D/3D/custom passes in whatever order the game chooses. This
was verified in Falling Sand and Starfall, where the menu is drawn onto the
shared 2D canvas between the game pass and presentation.

## Feature matrix

| Feature | Default | Adds |
|---|---|---|
| *(none)* | yes | Core tree, layout, focus, events, themes |
| `input` | no | `UiBindings`, `from_frame_input`, `from_input_state` |
| `render2d` | no | `UiRenderer`, `BitmapTextMeasure`, `PictureText` |
| `config` | no | `config_to_value`, `value_to_config` |
| `serde` | no | `Theme` serialization |
| `math` | no | `Vec2` to and from `quasar_math::Vec2`, `Rect::min`, `max` and `from_min_max`; on in the `quasar` crate with its `math` |
| `text` | no | `ShapedTextMeasure`, `UiTextStyles` |
| `text-render2d` | no | `TextRenderer` GPU widget text |
| `icons` | no | Named icons on buttons, labels and menu items ([guide](desktop-programs.md#icons)) |

Core has no graphics, window or ECS dependency. Text features are additive;
the default `UiRenderer` and every existing widget API remain bitmap-backed. Every adapter is optional and
additive. `quasar-config` bridging converts only values; games own persistence,
schema and validation. Falling Sand and Starfall both persist a game-owned TOML
file outside the engine config schema.

## Measurements

`cargo run --release -p quasar-ui --example ui_benchmark` builds 129 nodes and
runs 10 000 updates. On the development machine:

| Metric | Value |
|---|---|
| Update (layout + interaction) | ~22–28 µs/update |
| Layout p50 | ~20–25 µs |
| Layout p99 | ~27–43 µs |
| Events | 276 over the run |

These are single-machine regression numbers, not a portability claim. Layout is
O(nodes) per update. The benchmark is kept in the crate so regressions are
measurable rather than anecdotal.

## Verification

- 7 layout/interaction tests: stack/grid/absolute layout, DPI and safe area,
  scroll clamping and clipping, mouse/keyboard actions, sliders/checkboxes/
  lists/text fields, modal focus trapping and rebind isolation, localization and
  contrast.
- 3 integration tests: `quasar-input` adapter, config value round-trip, bounded
  interaction sequences.
- 6 interaction regression tests (the frame-input case requires `input`):
  immediate selection, mouse/keyboard switching, release activation and click
  cancellation, hidden/disabled targets, tab hit testing, preserved text focus,
  and stationary clicks/slider drags across consumed menu frames.
- 3 shaped-text tests: styled measurement/fallback, editing/caret/scroll and
  IME preedit.
- 1 `render2d` unit test: slider value precision follows its step.
- 3 Vulkan render tests (ignored without a device): bitmap UI, shaped UI at 2×
  DPI, clipping/resizing/unchanged-page reuse and resource balance.
- Native verification under Xvfb/Xephyr in both demos: menus render at 1× and
  2× DPI, keyboard apply/cancel, fullscreen/UI-scale persistence and teardown
  balances. Starfall also exercises Unicode fallback and interactive text entry.

## Limitations

- The default renderer has no built-in font rasterizer/atlas; text is measured
  by a supplied `TextMeasure` and drawn by the game or the bitmap font. Enable
  `text`/`text-render2d` for TTF/OTF shaping and glyph atlases (see
  [text](text.md)).
- Labels are single-line by default (rich text with inline images is
  `Widget::RichText`);
  `Widget::wrapped_label` / `LabelWrap::Word` wraps at the available width (or
  `max_width`) and layout grows the label's height, using greedy word wrapping
  for bitmap/monospace measures and shaped wrapping with `quasar-text`.
  Per-node `NodeStyle` backgrounds/borders/radii (including transparent) and
  `Anchor` placement for roots and absolute children cover HUD layouts.
- No animation beyond hover/press transitions and no tween/timeline
  integration.
- No persistence/validation/translation loading. `config` only bridges values;
  both demos own their TOML schema.
- `List` lays out all of its items; use `VirtualList` for very long lists.
- No tables yet. Docking (`dock`), trees (`tree`), property inspectors
  (`property`) and embedded viewports (`viewport`) exist; see
  [Docking](#docking).
- One `Ui` targets one viewport; for several windows (`quasar-app`'s
  `open_window`) use one `Ui` per window.
- Audits are read-only and cover MicroMages, Jackal, MissileCommand and MattMC.
  BlackOps was unavailable locally and was not inspected.

## Docking

`quasar_ui::dock` arranges panels in tab stacks divided by resizable splits.
`DockLayout` is plain data (serializable with the `serde` feature), so a
game saves it in its settings and an agent or test sets it. `DockArea` is the
interactive dock on top of it:

```rust
use quasar_ui::dock::{DockArea, DockAxis, DockLayout, DockNode};

let mut dock = DockArea::new(DockLayout::new(DockNode::split(
    DockAxis::Horizontal,
    0.75,
    DockNode::tabs(&["Map"]),
    DockNode::tabs(&["Party", "Log"]),
)));
dock.set_fixed(&["Map"]); // no close button

// Each frame: `root` is an absolute-layout panel at `origin`.
for (panel, rect) in dock.build(&mut ui, root, origin, area, &|t| measure(t)) {
    // add the panel's widgets at `rect`
}
dock.finish(&mut ui, root, origin); // splitters and drag preview on top
// After `ui.update`:
for event in &frame.events {
    if let Some(change) = dock.event(event) { /* rebuild; save on Changed */ }
}
if let Some(change) = dock.pointer(input.pointer, input.primary_down) { /* same */ }
if let Some(change) = dock.wheel(input.pointer, input.scroll) { /* same */ }
```

People drag splitters to resize, drag tabs to move panels (onto a tab bar, a
side or the middle of a stack, or an outer edge of the dock, with a preview),
close tabs with × or a middle-click, double-click a tab to maximize its
stack, and the host reopens panels with `DockArea::show` (they return where
they were). A tab bar whose tabs don't fit scrolls: the wheel over it
(`DockArea::wheel`) or the ‹ › buttons at its right end move it, and a tab
that is shown, moved or reopened scrolls into view (`DockArea::reveal` does
it for a host); `DockStack::tab_strip` is the part of the bar the tabs show
in, and hidden tabs are never hit.

Panels can float outside the dock in windows of their own. With
`DockArea::tear_off` set, a tab dragged out of the dock and let go reports
`DockAreaEvent::TornOff { panel, at }`; the host calls `DockArea::float(panel,
rect)` and shows each of `DockArea::floating()` (a `DockFloat`: its panels as a
`DockNode`, an id, the host's `rect` and the `home` it docks back to) in a
window, typically a `quasar-app` secondary window with a `DockArea` of its own
over `DockFloat::layout()`. `DockArea::dock_back(id)` returns a float's panels
where they were, `drop_panel_at` docks a panel dragged in from another window
where a drop at that point would land, and `set_float_root` and
`set_float_rect` keep the float's arrangement and place. In `DockLayout` the
floats are the `floating` list (left out of saved JSON when empty, so older
layouts load); `contains` and `panels` include them, the tree operations take a
panel out of its float when they move it into the tree, and `float`,
`dock_back` and `unfloat_panel` do the same as data operations. The editor's
torn-off panels are built this way.

`DockArea::cursor` says which pointer shape suits (resize arrows over
splitters, a move cursor while a tab is dragged) and `Ui::cursor_at` does the
same for widgets (an I-beam over text fields, left-right arrows while a
slider is dragged). Both return a `CursorHint`; a desktop host passes it on
to `quasar_window::GameWindow::set_cursor_shape`, which has a shape for each. The same changes are available as data operations on
`DockLayout`: `dock`, `dock_edge`, `insert_tab`, `remove`, `restore` and
`apply_drop`. Colours come from the theme (`DockStyle::from_theme`) unless
`DockArea::style` is set.

## Localisation

`UiText::keyed(key, fallback)` labels resolve through the strings installed
on a `Ui`. `StringTable::parse` reads a dependency-free `key = value` format
(with `\n`, `\{` escapes); `Localization::negotiate("fr-CA", &tables, "en")`
builds a fallback chain (region, language, default) and
`Ui::set_localization` installs it. Widgets re-measure on the next layout,
so longer translations reflow. `Ui::locale_revision` tells a game when to
re-format dynamic text, and `Localization::format` / `format_count` fill
`{name}` placeholders and pick `.zero` / `.one` / `.other` plural variants.

QA hooks: `Ui::missing_keys` lists keys without a translation in the
current tree, `StringTable::missing_from` compares tables, and
`StringTable::pseudo` builds an accented, ~40% longer pseudo-locale that
exposes clipping. Starfall's menu ships English and Spanish tables.

## Controls screen

With the `input` feature, `ControlsScreen` lists named actions as
`Widget::Binding` rows for the keyboard/mouse or gamepad column. Activating a
row starts a capture; `ControlsScreen::capture` takes this frame's pressed
buttons (`InputState::pressed_buttons` / `FrameInput::pressed_buttons`).
Axis bindings take two presses, buttons of the other device are ignored, and
Escape or Select cancels. Analogue rows (a `Binding::GamepadAxis`, such as a
stick) ignore buttons: `ControlsScreen::capture_axes` takes the gamepad's
processed axes and binds the strongest deflection, inverted when pushed the
negative way; a stick still held from menu navigation must return to rest
first. `with_reset_item` lays out the reset button (for example full width,
like the menu's other buttons) and `reset_node` exposes it for styling. Buttons bound to two listed actions are reported by
`conflicts()`, marked with the theme's danger border and listed in a notice;
the reset button restores defaults. With `controls-file`, `save_bindings`
and `load_bindings` persist TOML or JSON, merging saved files over the
current defaults so actions added by an update get their default binding.
Desktop apps install changed bindings through
`DesktopApplication::take_bindings`. Starfall's options screen uses it.

## Fixes in 0.2.25

- Auto-height panels with a fixed or percent width measure children at
  that width, so wrapped labels in a fixed-width card wrap at the card's
  width.
- `TextRenderer::prepare` warms the wrapped layout of wrapped labels, so
  every line draws on the first frame (offscreen renders no longer need a
  warm-up pass).
- Styled modal panels no longer get the theme focus outline; unstyled ones
  follow `Theme::modal_outline`.
- Slider contents sit inside `Theme::control_inset`, clear of the focus
  outline.

## Per-widget colours and styles

`Ui::set_colors(node, Some(WidgetColors { .. }))` overrides the colours a
widget paints with: text (labels of any style and control text), accent,
the fill of a button, select or binding at rest, hovered or focused, and pressed,
and track/fill for checkboxes, sliders, progress bars and fields.
`Ui::set_text_color` sets just the text, for example rarity-coloured item names.
A widget turned off with `Ui::set_enabled` paints its text in `Theme::disabled`,
whatever its colours are. A node's `NodeStyle` background now
paints beneath the widget and its border above it, so a coloured button
border is always visible; a button whose style has a background paints no
theme fill at rest, so the style shows through with hover and press tints
drawn over it (rounded with the style's radius).

A style can also have a gradient, over its background colour: a paused game that
gets darker towards the bottom, a title bar with some shading, a panel that fades
out at its edge. `Gradient` has a colour for each corner.

```rust
let dim = Gradient::vertical(Color::rgba(0, 0, 0, 60), Color::rgba(0, 0, 0, 200));
ui.set_style(pause_menu, Some(NodeStyle::shaded(dim)))?;
let title = NodeStyle::filled(blue).with_gradient(Gradient::horizontal(Color::TRANSPARENT, dark));
ui.set_style(title_bar, Some(title.with_radius(4.0)))?;
```

In the paint list it is one `PaintCommand::Gradient`, or a few with a rounded
style, which `Canvas::gradient_rect` draws as they are.

### Turning, masks and blend modes

`Ui::set_paint_transform` turns and scales what a node and its children paint:
a map that turns with the player, a compass needle, a gauge, a loading spinner.
`Ui::set_mask` shows a node and its children through a picture's alpha, for
round and shaped frames:

```rust
ui.set_mask(frame, Some(PaintMask::new(ROUND)))?;
// Every frame. Nothing is laid out again.
ui.set_paint_transform(ground, Some(PaintTransform::turned(-heading)))?;
ui.set_paint_transform(needle, Some(PaintTransform::turned(speed).with_pivot(0.5, 1.0)))?;
```

- Angles are in radians, clockwise. The pivot is a part of the node's size, the
  middle by default. Transforms within each other add up.
- Clicks, hovering and focus go by the layout, which doesn't turn.
- A clipping panel in a turned node cuts off at the upright box around it. For
  an exact edge, use a mask.
- A mask turns with its own node, not with its children. In a mask within a mask
  only the inner one counts.

`NodeStyle::with_blend` says how all that a node paints itself combines with
what is under it: `Blend::Alpha` (the default), `Add` for glows and flashes,
`Multiply` for darkening pictures, and `Invert` for a crosshair that shows on
any background.

Selected text and the caret have looks of their own in the theme, for every text
field:

```rust
theme.text_selection = SelectionStyle::INVERTED; // white, inverting, over the text
theme.caret = Some(Color::WHITE);
theme.caret_blend = Blend::Invert;
```

`SelectionStyle` has a `color`, a `blend` and `over_text`. The default is the
theme's selection colour under the text.

In the paint list these are `PushTransform`, `PushMask` and `PushBlend`, each
with its pop. A game with its own renderer keeps a stack of each. A
`PaintMatrix` applies to every rectangle and position until its pop, except
those of `PushClip`, which are on the screen already. A game that paints its
nodes itself, without the list, goes through `Ui::painted_nodes`: each comes with
its transform, mask and clip.

In scenes and with components, `UiEffect` does all of this:
[components](components.md#turning-masks-and-blending).

## Auto layout with fixed sizes

Auto-sized panels measure each child by its fixed `LayoutItem` size when it
has one, so empty panels, spacers, image holders and fixed-width buttons
count at their real size rather than their content.

## Rich text

`Widget::RichText { spans, style, wrap, max_width }` lays out words,
key caps (`RichSpan::Key`, for prompts such as "Press [F]"), inline images
(`RichSpan::Image`, drawn from `UiRenderer` textures like `Widget::Image`) and
forced breaks in rows, word-wrapped like a label and measured with the
active text measure (shaped text included). Keyed spans are localised and
reported by `missing_keys`.

`RichSpan::Run { text, color, look }` is text with a color and a `TextLook` of
its own: bold, italic, underlined, struck through.

```rust
let spans = vec![
    RichSpan::text("Dana found "),
    RichSpan::run("Old Lantern", Some(Color::rgb(90, 200, 255)), TextLook::PLAIN.bold()),
    RichSpan::text("!"),
];
```

Runs follow each other without a gap, also in the middle of a word, and wrap as
one text: a word of several runs stays in one row, and a word that is too long
for any row is cut. Without wrapping, spaces stay as they are. It works with
every kind of font. A game that draws the paint list itself finds the look in
`PaintCommand::Text::look`, and measures it in `TextMeasure::measure_look`.

## Line editing without a persistent tree

`LineEditor` is the editing of `Widget::TextInput` as a value the game owns:
apply a frame's `UiInput` to get typing, IME commits, grapheme-aware cursor
movement, Home/End, Shift selection, select-all, Backspace and Delete, plus
the Enter/Escape/Up/Down/Tab keys it saw. `caret_x`, `selection_x` and
`index_at` use the text measure, so carets are exact on proportional fonts.
UIs that rebuild their widgets every frame use it instead of a `TextInput`.
Its rules can match another editor's exactly: `with_word_boundary(fn(char) ->
bool)` decides what separates words for Ctrl+arrows, Ctrl+Backspace/Delete
and double-click (`|ch| ch == ' '` keeps tabs inside words),
`with_paste_policy` turns pasted line breaks into spaces
(`PastePolicy::LinesToSpaces`, the default), drops them (`DropBreaks`, so
`a\nb` pastes as `ab`) or keeps the first line (`FirstLine`), and
`with_word_modifier(WordModifier::Control)` stops Alt from acting as the word
key. `previous_word_by`, `next_word_by` and `word_at_by` take the same
separator test.
`TextInput` now holds exactly `max_len` characters (it stopped one short)
and truncates over-long pastes instead of rejecting them.

## Developer consoles

`quasar_ui::console` provides a command grammar and an overlay.
`CommandSet` takes syntax strings (`give <item> [count]`) whose argument
kinds are registered as choice lists (which may depend on the game and the
earlier arguments), number ranges or free words. `parse` validates a line
and names the problem in the command that matched furthest; `suggest` lists
completions for the word being typed plus the usage of every command the
line still matches. `Console` keeps the line (a `LineEditor`), a log,
history (Up/Down on an empty line), suggestion selection and Tab
completion, and `build`s its widgets into any `Ui` each frame. Starfall's
backquote console uses it.
