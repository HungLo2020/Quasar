# quasar-ui

Renderer-independent retained UI shared by games, development tools and the
optional Quasar editor. The controls support main menus, pause screens, options
dialogs, HUD widgets, modal confirmations and overlays, and the editor's
docked workbench is built from the same widgets. Games can use it
independently, without requiring a Quasar app runner, ECS, editor or one
specific renderer.

The editor and the tile map tools use these same public widgets and Quasar's
window/input/rendering infrastructure on one caller-owned VulkanicGAL
device/frame, without Qt/KDE/GTK or a separate editor UI framework. General
controls belong in `quasar-ui`; editor-specific workflows belong in
`quasar-editor`. Docking (`dock::DockArea`), trees, property inspectors, live
embedded viewports and an accessibility tree are implemented; tables are not
yet. See the [shared UI architecture](../../docs/ui.md).

`quasar-ui` owns a retained widget tree, layout, focus, modal scopes,
interaction state, text editing and caller-defined actions. It owns no window,
GPU device, swapchain, ECS or scene graph. A game advances the UI with its own
input snapshot and draws the resulting layout itself or through the optional
`quasar-render-2d` adapter on the same caller-owned VulkanicGAL frame.

```sh
cargo run --release -p quasar-ui --example ui_benchmark
cargo test -p quasar-ui
cargo test -p quasar-ui --features input,config
```

## Feature matrix

| Feature | Default | Adds | Effect |
|---|---|---|---|
| *(none)* | yes | — | Core widget tree, layout, focus, events, themes, localisation (`StringTable`, `Localization`). No graphics or input crates. |
| `input` | no | `quasar-input` | `UiBindings`, preferred `from_frame_input`, `from_input_state` adapters and the `ControlsScreen`. |
| `controls-file` | no | `input`, `config` (TOML/JSON, storage) | `save_bindings` / `load_bindings` for controls-screen persistence. |
| `render2d` | no | `quasar-render-2d` | `UiRenderer` painter and `BitmapTextMeasure`. |
| `config` | no | `quasar-config` | `config_to_value` / `value_to_config` bridges. |
| `serde` | no | `serde` | `Theme` serialization. |
| `text` | no | `quasar-text` | `ShapedTextMeasure`, `UiTextStyles`, shaped caret/hit and grapheme editing. |
| `text-render2d` | no | `text` + `quasar-render-2d/text` | `TextRenderer` for widget text, selection, carets and IME preedit. |
| `icons` | no | `quasar-icons`, `render2d` | Named icons on buttons, labels, menu items and list rows (`Ui::set_icon`, `Ui::set_list_rows`, `UiRenderer::prepare_icons`). |
| `pictures` | no | `quasar-pictures` | `Ui::load_pictures` fills `Image` nodes from files in the background (`Ui::set_picture`). |
| `pictures-gpu` | no | `pictures`, `render2d` | `UiRenderer::prepare_pictures` uploads them and frees the old ones. |

The core crate has no graphics, window or ECS dependency. Every optional
adapter is additive and can be omitted.

## Composition model

A `Ui` owns nodes keyed by `NodeId`. Each node has a `Widget`, a `LayoutItem`,
a `Layer` and optional modal flag. Roots are added with `add_root`; children
with `add_child`. Layout and interaction run in one `update` call.

```rust
use quasar_ui::{
    ActionId, Edges, LayoutItem, Layer, MonospaceMeasure, PanelLayout, Rect, StackDirection,
    Theme, Ui, UiInput, UiText, Widget,
};

let mut ui = Ui::new(Theme::retro());
let panel = ui.add_root(
    Widget::Panel {
        layout: PanelLayout::Stack { direction: StackDirection::Vertical, gap: 8.0 },
        padding: Edges::all(16.0),
        clip: true,
        scrollable: false,
    },
    LayoutItem::fill(),
    Layer::Normal,
    false,
);
ui.add_child(
    panel,
    Widget::Label {
        text: UiText::literal("PAUSED"),
        style: quasar_ui::TextStyle::Heading,
    },
    LayoutItem::auto(),
)?;
ui.add_child(
    panel,
    Widget::Button {
        text: UiText::literal("Resume"),
        action: Some(ActionId::new(1)),
    },
    LayoutItem::auto(),
)?;

let frame = ui.update(
    &UiInput::default(),
    Rect::new(0.0, 0.0, 1280.0, 720.0),
    1.0,
    Edges::ZERO,
    &MonospaceMeasure,
    1.0 / 60.0,
);
assert!(ui.focused().is_some());
# Ok::<(), quasar_ui::UiError>(())
```

`update` returns a `UiFrame` containing the events produced this frame, the
focused node, whether input was consumed, and whether the UI is modal or
capturing a rebind. Games decide what an event means; the crate never invents
game semantics.

### Widgets

| Widget | Purpose | Focusable |
|---|---|---|
| `Panel` | Stack/grid/absolute container, padding, clipping, scrolling | no |
| `Label` | Literal or localized text with `Body`/`Heading`/`Small`/`Dim` style | no |
| `Button` | Keyboard activation or pointer release over original target | yes |
| `Slider` | Bounded, stepped float value; `SliderOptions` for its text and keys | yes |
| `Checkbox` | Boolean toggle | yes |
| `Select` | One-of-many choice; a click opens a drop-down of its options (mouse, arrows, Enter, Escape) | yes |
| `Tabs` | One-of-many tab row | yes |
| `TextInput` | Committed text, cursor/anchor, max length, password | yes |
| `Progress` | Read-only bar; without a total it moves to and fro (`Ui::set_progress`) | no |
| `Image` | Texture id + source rect + size + tint, or a picture from a file (`Ui::set_picture`) | no |
| `List` | Selectable rows that fill the list's height, scroll with the wheel and keep the keyboard selection in view (`Ui::list_scroll`, `scroll_list_to`, `list_at_end`) | yes |
| `VirtualList` | Thousands of fixed-height rows; paints only the rows in view, as slots the game fills | yes |
| `NumberInput` | A number to type or step with keys and buttons, kept within limits | yes |
| `TextArea` | Text of several lines: wraps, scrolls, selects, copies and pastes | yes |
| `Section` | A heading that opens and closes the panel under it (`Ui::add_section`) | yes |
| `RichText` | Words, key caps and inline images in wrapped rows | no |
| `Custom` | A cell the game paints itself, with layout, clipping, hit tests and pointer events | when `focusable` |
| `Binding` | Rebindable action label/value row | yes |
| `Spacer` | Flexible gap | no |

`UiText::keyed(key, fallback)` and `Ui::set_localized` provide localization
without embedding a translation engine. Text measurement is a `TextMeasure`
trait; `MonospaceMeasure` is core, `BitmapTextMeasure` (feature `render2d`)
matches the 6×7 bitmap font used by `quasar-render-2d`, and `PictureText` (same
feature) uses fonts drawn on a sheet
([guide](../../docs/text.md#picture-fonts)).

### Layout

`LayoutItem` supports `Auto`, `Fixed`, `Percent` and `Fill` lengths, margins,
offsets and `Start`/`Center`/`End`/`Stretch` alignment. Panels lay out children
as a vertical/horizontal stack, a fixed-column grid or absolutely positioned.
Panels with `clip` clip descendants to their rect; `scrollable` panels clamp
`scroll` to the content extent and report `content_size`, padding included. Layout is computed in
physical pixels: `update` takes a viewport `Rect`, a DPI `scale` and safe-area
`Edges`, so resizing and DPI changes need no widget rebuild.

### Focus, modal scopes and input isolation

- `Ui` focuses the first focusable node automatically on first update;
  `focus(Some(id))` or `set_modal(Some(id))` set the initial focus explicitly.
- After rebuilding a screen into a new `Ui`, `carry_from(&old)` keeps focus,
  caret, unsubmitted text, held buttons, drags and the open list of the same nodes
  (same key from `set_key`, or same ID, kind and place). `carry_scroll(&old)`,
  before the first `layout`, keeps the scroll of panels with the same key.
- Modal roots/children trap focus: nodes outside the modal subtree are not in
  `focus_order` and do not receive pointer or keyboard input.
- `UiFrame::consumed`, `consumed_pointer`, `consumed_keyboard` and
  `consumed_text` report exactly what the UI claimed. Games suppress gameplay
  input for those channels only, so a text field can consume typing while mouse
  look still works if the pointer was not consumed.
- Pointer capture and slider drags survive pointer movement outside the widget.
- Rebinding uses `begin_rebind`, `finish_rebind` and `cancel_rebind`; while
  capturing, navigation and gameplay bindings are isolated and the game decides
  how to turn the captured event into a binding string.
- Navigation: `next`/`previous` cycle focus order. `up`/`down` change a focused
  list/select/tab selection or otherwise cycle focus. `left`/`right` adjust
  sliders/selects/tabs or move the text caret.
  `set_focus_navigation(FocusNavigation::Directional)` makes every arrow move
  focus to the nearest widget in that direction on screen instead;
  `set_focus_navigator` plugs in a game's own `FocusNavigator` rule. `activate` activates the focused control; `cancel` emits
  `Cancelled` and clears text-field focus when applicable. The caller owns
  page and modal dismissal.
- Rebuilds keep the keyboard position: `remove(id)` / `clear()` leave a
  `FocusAnchor` where the focused node was. A rebuilt node with the same
  `set_key` key takes focus at once; otherwise the next arrow or Tab moves
  from the anchor. `focus_memory` / `set_focus_anchor` carry it into a fresh
  `Ui`.
- Focus feedback changes immediately. Keyboard/controller navigation suppresses
  stationary-pointer hover until the mouse moves again. Hover follows menu
  choices without stealing text editing focus; `set_hover_policy(HoverPolicy::Independent)`
  keeps hover from moving focus at all (desktop style).
  `set_hover_pass_through` lets a node's hover reach the widget under it. Hit tests are
  half-open (`Rect::contains`; `contains_inclusive` keeps the old test), so a
  point on a shared edge hits exactly one widget. Buttons activate on release
  over the original target, allowing drag-away cancellation; tabs select the
  clicked tab.

### Text editing

`TextInput` supports committed text, cursor and anchor selection, insertion,
backspace/delete, home/end, Select All, shift/drag selection and grapheme-aware
movement. Text arrives as a separate `UiInput::text` string so IME/committed
text is not confused with physical key state; `UiInput::preedit` carries
uncommitted composition text. Games own validation and submit handling through
`TextChanged` and `Submitted`. `LineEditor` is the same editing as a value the
game owns; its word boundaries (`with_word_boundary`), paste line-break policy
(`PastePolicy`) and word modifier (`WordModifier`) can be set per editor.

With feature `text`, `ShapedTextMeasure` uses `quasar-text` for styled
measurement, fallback and bidi. Its caret/hit methods and the renderer's glyph
positions come from the same shaped layout. With `text-render2d`,
`TextRenderer` warms layouts, keeps a cached glyph atlas and draws labels,
buttons, sliders, lists, text fields and HUD-style labels without replacing the
existing widget API. `UiRenderer::prepare_text` uploads only changed atlas pages;
`UiRenderer::draw` keeps the bitmap path unchanged unless text was enabled.

### Themes and accessibility

`Theme::retro()` and `Theme::modern()` provide pixel-art and modern palettes.
Every colour, size, row height, padding, gap, border and focus width is a public
field; games can build their own `Theme`. `Theme::contrast_ratio` implements the
WCAG 2.x relative-luminance formula for auditing foreground/background pairs.
Widgets expose hover and press transition amounts and immediate focus state
(`WidgetState::focus_t` switches between 0 and 1), so keyboard users get visible
focus as mouse users do. Labels are literal or
localized text; no widget depends on colour alone to convey state.

`Ui::access_tree` describes the interface for assistive technology: every
visible widget with its role (button, checkbox, slider, text input, list,
dialog, ...), name, value, state and bounds. `Ui::set_access_name` and
`set_access_description` override what is read out; tooltips are the default
description. A `Widget::Custom` cell that draws text gives its text, rows and
selection with `set_access_text`; selecting there arrives as
`UiEvent::TextSelected`. Requests from a screen reader (`AccessRequest::Focus`,
`Click`, `SetValue`, `Increment`, `Decrement`, `SelectText`) go in `UiInput::access` and act like the
same input from a person, respecting modals and disabled widgets. Feature
`accesskit` adds `AccessBridge`, which turns the tree into AccessKit updates
(only what changed after the first) and AccessKit actions back into requests;
`quasar-window`'s `accesskit` feature connects it to the platform.

### Pointer input, custom nodes and game-facing widgets

- Every pointer button (`PointerButton::{Primary, Secondary, Middle, Back,
  Forward}`) and `Modifiers` reach the UI through `UiInput`. `Widget::Custom`
  nodes, and built-in nodes opted in with `Ui::set_pointer_events`, report
  `PointerPressed`/`PointerReleased`/`DoubleClicked`/`Dragged`/`Scrolled`/
  `HoverEnter`/`HoverLeave` with node-local positions. `Ui::set_double_click`
  tunes the double-click interval and distance, also for selecting words and
  opening list rows.
  A press on such a node does not reach a button or field behind it.
- `Ui::set_paint_transform` turns and scales a node with its children,
  `Ui::set_mask` shows them through a picture, `NodeStyle::with_blend` adds,
  multiplies or inverts, and the theme's `text_selection`, `caret` and
  `caret_blend` do the same for selected text and carets.
- `Ui::set_paint_overflow` lets a node paint past its own rect (clipped by its
  parent) for focus rings, shadows and selection frames; hit tests keep the
  node's rect. Scroll ranges are measured without the current scroll.
- `Widget::Custom { kind, size, focusable }` is a cell the game draws itself
  (item slots, model previews, maps). It takes part in layout, clipping, hit
  testing and focus, and appears in the paint list as `PaintCommand::Custom`.
- `Ui::set_tooltip` attaches rich tooltips with a delay and placement
  (follow cursor, below, right); they stay inside the viewport.
- `Ui::set_drag_source` / `Ui::set_drop_target` give drag and drop with typed
  payloads, any button, an ordered path of crossed targets, a drag preview slot
  and `Ui::cancel_drag`.
- `Widget::VirtualList` paints only visible rows (`PaintCommand::ListRow`), so
  lists with millions of rows cost the same per frame as short ones; keyboard,
  page, home/end, click and double-click are built in.
- Text fields copy, cut and paste through `Ui::set_clipboard` (an in-process
  `MemoryClipboard` by default; wire `quasar_window::Clipboard` through
  `FnClipboard`). Password fields paste but never copy or cut.

### Sprites and pixel-perfect layout

`Theme::sprites` (`ThemeSprites`) and `Ui::set_sprites` draw widget
backgrounds as nine-slice atlas sprites (`SpriteSlice`, stretched or tiled)
with per-state variants (normal, hovered, pressed, disabled, focused).
`SpriteSlice::whole(image)` stretches a whole texture, for one whose size only
the renderer knows.
`Ui::set_pixel_grid(Some(n))` resolves layout and text in whole logical pixels
multiplied by `n`, so every integer scale gives identical relative positions. A
panel's content is laid out from the panel as drawn and keeps its place in it at
every window size.

## Rendering

`Ui::paint_list(&measure)` (or `Ui::paint_into` with a `PaintSink`) turns the
laid-out tree into a renderer-neutral list of `PaintCommand`s: rects, gradients, borders,
sprites, nine-slices, text runs placed with the game's own `TextMeasure`,
balanced clip push/pop pairs and slots for custom content. A game with its own
GUI renderer draws that list; `UiRenderer` below is just another consumer.

The core crate emits `LayoutEntry { id, rect, clip, layer, .. }` plus the widget
and its resolved text/state. Any renderer can consume that list. With feature
`render2d`:

```rust
use quasar_ui::UiRenderer;

let mut painter = UiRenderer::new();
painter.set_texture(image_id, texture_id); // for Widget::Image
painter.draw(&mut canvas, &ui);             // appends ordered quads
```

`UiRenderer::draw` only appends quads to the caller's `quasar_render_2d::Canvas`.
The caller still owns the canvas, textures, target, render pass and submission,
so UI can be composited in the same GAL frame as 2D/3D/custom passes in whatever
order the game requires. `Layer::{Normal, Overlay, Hud}` is preserved on each
layout entry for callers that draw layers separately.

## Measurements

`cargo run --release -p quasar-ui --example ui_benchmark` (129 nodes, 10 000
updates, release build on the development machine):

| Metric | Value |
|---|---|
| Update (layout + interaction) | ~22–28 µs/update |
| Layout p50 | ~20–25 µs |
| Layout p99 | ~27–43 µs |
| Events emitted | 276 over the run |

These are single-machine measurements for regression tracking, not a portability
claim. Layout is O(nodes) per update and allocates only event/measure buffers.

## Testing

| Suite | Coverage |
|---|---|
| `tests/layout.rs` | Stack/grid/absolute layout, DPI and safe area, scrolling/clipping, mouse and keyboard actions, sliders/checkboxes/lists/text fields, modal focus trapping and rebinding isolation, localization and contrast |
| `tests/integration.rs` | `quasar-input` adapter, config value round-trip, bounded interaction sequences |
| `tests/interaction.rs` | Immediate focus, mouse/keyboard switching, release/cancel behavior, hidden/disabled targets, tab hit testing, text focus and consumed-frame stationary clicks/slider drags |
| `tests/overflow_and_sliders.rs` | Labels that slide or are cut, sliders with one text in the middle, their editing state, key step and pictures |
| `tests/text.rs` | Styled/fallback shaping, caret-to-hit consistency, grapheme editing, selection, scrolling and IME preedit |
| `src/render2d.rs` tests | Slider value precision derived from the configured step |
| `tests/pointer.rs` | Every pointer button, modifiers, double clicks, hover/scroll events, custom nodes (hit test, focus, clipping, paint slots) and list double-click |
| `tests/paint_and_widgets.rs` | Paint list order/clips/measure, nine-slice state sprites and 2D renderer replay, pixel grid scales 1–6, tooltips, drag and drop, virtual lists (one million rows), clipboard and password fields, input adapter mapping |
| `tests/render.rs` | Vulkan offscreen bitmap/shaped text, 2× DPI, clipping, resizing, atlas reuse and resource balance (ignored without a Vulkan device) |

## Demo usage

- [Falling Sand](../../examples/falling-sand) uses `Theme::retro()`, a retro
  pixel menu stack and a TOML-persisted game-owned UI settings file.
- [Starfall](../../examples/starfall) uses `Theme::modern()` with real TTF text:
  `DejaVu Sans` plus a Devanagari fallback, Greek/Cyrillic/Hebrew/Arabic bidi
  labels, a Unicode callsign text field with IME preedit, and persisted options.
- [Falling Sand](../../examples/falling-sand) deliberately retains the bitmap
  5×7 retro path, proving the font dependencies are optional.

## Limitations

- The default renderer has no built-in font rasterizer or atlas: text is
  measured by a supplied `TextMeasure` and drawn by the game/renderer. `render2d`
  uses the existing bitmap font; `text`/`text-render2d` add shaped TTF/OTF text
  and glyph atlases.
- Rich text and inline images use `Widget::RichText`. Labels are single-line unless created with
  `Widget::wrapped_label` (`LabelWrap::Word`), which wraps in both the bitmap and
  shaped paths and grows the label height during layout. Long text is the caller's responsibility to
  truncate or clip.
- No animations beyond hover/press transitions and no tween/timeline
  integration.
- No built-in persistence, validation or translation loading; `config` only
  bridges values. Games own schema, validation and file format (both demos use
  game-owned TOML).
- `List` draws all items; use `Widget::VirtualList` for long lists.
- Docking (`dock`, `dock::DockArea`, with scrolling tab bars when tabs
  overflow and panels torn off into floating windows), trees (`tree`), property inspectors (`property`)
  and a colour picker (`ColorPicker`) exist; tables are not built yet. `CursorHint` (`Ui::cursor_at`,
  `DockArea::cursor`) says which pointer shape suits what is under the
  pointer.
- One `Ui` targets one viewport; a second window (`quasar-app`'s
  `open_window`) uses its own `Ui`.
