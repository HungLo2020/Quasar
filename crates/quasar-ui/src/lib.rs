//! Reusable, renderer-independent in-game UI.
//!
//! `quasar-ui` owns retained widgets, layout, focus, interaction state and
//! caller-defined actions. It owns no window, GPU, ECS or scene graph. A game
//! advances the UI with its own input snapshot and draws the resulting layout
//! itself or through the optional `render2d` adapter.
//!
//! ```
//! use quasar_ui::{ActionId, LayoutItem, Layer, MonospaceMeasure, Rect, Theme, Ui, UiInput, Widget};
//!
//! let mut ui = Ui::new(Theme::retro());
//! let root = ui.add_root(
//!     Widget::Panel {
//!         layout: quasar_ui::PanelLayout::Stack {
//!             direction: quasar_ui::StackDirection::Vertical,
//!             gap: 8.0,
//!         },
//!         padding: quasar_ui::Edges::all(16.0),
//!         clip: true,
//!         scrollable: false,
//!     },
//!     LayoutItem::fill(),
//!     Layer::Normal,
//!     false,
//! );
//! ui.add_child(
//!     root,
//!     Widget::Button {
//!         text: quasar_ui::UiText::literal("Start"),
//!         action: Some(ActionId::new(1)),
//!     },
//!     LayoutItem::auto(),
//! )?;
//! ui.update(
//!     &UiInput::default(),
//!     Rect::new(0.0, 0.0, 320.0, 200.0),
//!     1.0,
//!     quasar_ui::Edges::ZERO,
//!     &MonospaceMeasure,
//!     1.0 / 60.0,
//! );
//! assert_eq!(ui.layout_entries().len(), 2);
//! # Ok::<(), quasar_ui::UiError>(())
//! ```
pub mod access;
pub mod browser;
pub mod console;
pub mod data_list;
pub mod dock;
mod drag;
mod events;
mod focus;
mod history;
mod icon;
pub mod inspector;
mod interact;
mod layout;
mod line;
mod list_rows;
mod locale;
mod math;
pub mod menu;
mod number;
mod overflow;
mod paint;
mod paint_scope;
mod paint_widgets;
mod picture;
mod pointer;
pub mod property;
mod rebuild;
mod row_slots;
mod scroll_bar;
pub mod search;
mod section;
mod select;
pub mod selection;
mod shorten;
mod slider;
pub mod split;
mod sprite;
mod text_area;
mod theme;
pub mod tree;
mod ui;
mod values;
pub mod viewport;
#[cfg(feature = "viewport-gpu")]
pub mod viewport_target;
mod wheel;
mod widget;

pub use access::{
    AccessNode, AccessRange, AccessRequest, AccessRole, AccessRow, AccessTextArea, AccessTextPlace,
    AccessTextRun, AccessTree, AccessUpdate,
};
pub use drag::DRAG_THRESHOLD;
pub use events::{UiInputEvent, UiKey};
pub use focus::{
    DirectionalNavigator, FocusAnchor, FocusDirection, FocusNavigation, FocusNavigator,
};
pub use history::HistoryLimits;
pub use icon::{Icon, IconImage};
pub use line::{
    CharFilter, DOUBLE_CLICK_SECONDS, LineEdit, LineEditor, LineRules, PastePolicy, WordModifier,
    caret_blink_visible, filter_digits, next_word, next_word_by, previous_word, previous_word_by,
    word_at, word_at_by,
};
pub use list_rows::{ListRow, ListRowPart};
pub use locale::{LocaleError, Localization, StringTable};
pub use math::{Edges, Rect, Vec2};
pub use overflow::{SlideOffset, TextOverflow, slide_back_and_forth};
pub use paint::{PaintCommand, PaintSink};
pub use paint_scope::{Blend, PaintMask, PaintMatrix, PaintTransform, PaintedNode, PlacedMask};
pub use picture::{Picture, PictureFit, PictureProgress, WantedPicture};
pub use pointer::{
    ActiveTooltip, ButtonState, Clipboard, CursorHint, DoubleClick, DragPayload, DragState,
    DropTarget, FnClipboard, MemoryClipboard, Modifiers, PointerButton, Tooltip, TooltipPlacement,
};
pub use row_slots::RowKey;
pub use scroll_bar::{ScrollBar, ScrollBarPlace, ShownScrollBar};
pub use shorten::{shorten_lines, shorten_text};
pub use slider::{SliderKeys, SliderOptions};
pub use sprite::{SliceMode, SlicePiece, SpriteSlice, SpriteStyle, ThemeSprites, nine_slice};
pub use theme::{Color, SelectionStyle, TextStyle, Theme};
pub use ui::{HoverPolicy, Ui, UiError, UiNode, UiResult};
pub use wheel::WheelSteps;
pub use widget::{
    ActionId, Align, Anchor, Border, Gradient, LabelWrap, Layer, LayoutEntry, LayoutItem, Length,
    MonospaceMeasure, NodeId, NodeStyle, PanelLayout, RichSpan, StackDirection, TextLook,
    TextMeasure, UiEvent, UiFrame, UiInput, UiText, UiValue, Widget, WidgetColors, WidgetState,
    WrapRules, rounded_border_spans, rounded_rect_spans, wrap_greedy,
};

pub mod color_picker;
#[cfg(feature = "input")]
mod controls;
pub use color_picker::ColorPicker;
#[cfg(feature = "input")]
pub use controls::{AXIS_CAPTURE_THRESHOLD, ControlEntry, ControlsOutcome, ControlsScreen};
#[cfg(feature = "controls-file")]
pub use controls::{load_bindings, save_bindings};
#[cfg(feature = "input")]
mod commands;
#[cfg(feature = "input")]
pub use commands::{Command, CommandConflict, Commands};
#[cfg(feature = "input")]
mod input;
#[cfg(feature = "input")]
pub use input::{
    UiBindings, events_from_frame_input, events_from_input_state, from_frame_input,
    from_input_state, modifiers, ui_key,
};

#[cfg(feature = "render2d")]
mod picture_text;
#[cfg(feature = "render2d")]
pub use picture_text::{PictureFace, PictureText};
#[cfg(feature = "render2d")]
mod render2d;
#[cfg(feature = "render2d")]
pub use render2d::{BitmapTextMeasure, UiRenderer};

#[cfg(feature = "config")]
mod config;
#[cfg(feature = "config")]
pub use config::{config_to_value, value_to_config};

#[cfg(feature = "text")]
mod text;
#[cfg(feature = "text")]
pub use text::{FontFaceStyle, ShapedTextMeasure, UiTextStyles};
#[cfg(feature = "text-render2d")]
pub use text::{TextRenderer, TextRendererOptions};
