//! What is on the screen in front of the game: menus, buttons, score,
//! health bars.
//!
//! These are plain data. Quasar's own `UiPlugin` in `quasar-systems` lays them out, answers the mouse and keyboard and
//! registers them for scenes and the editor. The standard renderer adds the
//! plugin and draws them.
//!
//! An entity with one of [`UiPanel`], [`UiLabel`], [`UiButton`],
//! [`UiPicture`], [`UiBar`], [`UiSlider`], [`UiToggle`], [`UiTextBox`],
//! [`UiChoice`], [`UiSlot`] or [`UiSlots`] is on the screen. [`UiPlace`] says where. An entity below a
//! [`UiPanel`] in the scene is placed inside that panel.
//!
//! Sizes are in points. A window of [`UiSettings::size`] (1280 by 720) has
//! one pixel to a point, and everything grows and shrinks with the window.
//!
//! ```
//! use quasar_components::ui::*;
//! # use quasar_ecs::prelude::*;
//! fn pause_menu(mut commands: Commands) {
//!     commands
//!         .spawn((UiPanel::menu(), UiPlace::at(UiAnchor::Center)))
//!         .with_children(|menu| {
//!             menu.spawn(UiLabel::new("Paused").with_size(40.0));
//!             menu.spawn(UiButton::new("Resume", "resume"));
//!             menu.spawn(UiButton::new("Quit", "quit"));
//!         });
//! }
//! fn answer(mut actions: MessageReader<UiAction>) {
//!     for action in actions.read() {
//!         if action.clicked("resume") {
//!             // ...
//!         }
//!     }
//! }
//! # let _ = (pause_menu, answer);
//! ```
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::ops::Range;

/// The part of the screen (or of a [`UiLayout::Free`] panel) something is
/// placed against.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiAnchor {
    #[default]
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

/// Where something of the UI is. Without this it is at the top left, or
/// next in its panel, and as large as it needs to be.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPlace {
    /// The place on the screen, or in a panel with the `free` layout. Other
    /// panels place what is in them themselves.
    pub anchor: UiAnchor,
    /// Moves it right and down, in points.
    pub offset: [f32; 2],
    /// Width and height in points; 0 is as large as it needs to be.
    pub size: [f32; 2],
    /// Fills the width, or the height, that is left.
    pub fill: [bool; 2],
    /// Space around it, in points.
    pub margin: f32,
    /// Lower ones come first in a panel. On the screen, higher ones are in
    /// front.
    pub order: i32,
    /// Hides it and everything in it.
    pub hidden: bool,
}

impl UiPlace {
    pub fn at(anchor: UiAnchor) -> Self {
        Self {
            anchor,
            ..Self::default()
        }
    }
    /// Covers the whole screen (or the panel it is in).
    pub fn everywhere() -> Self {
        Self {
            fill: [true, true],
            ..Self::default()
        }
    }
    pub fn with_offset(mut self, right: f32, down: f32) -> Self {
        self.offset = [right, down];
        self
    }
    pub fn with_size(mut self, width: f32, height: f32) -> Self {
        self.size = [width, height];
        self
    }
    pub fn with_margin(mut self, margin: f32) -> Self {
        self.margin = margin;
        self
    }
    pub fn with_order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }
}

/// How a [`UiPanel`] places what is in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiLayout {
    /// Below each other.
    #[default]
    Column,
    /// Next to each other.
    Row,
    /// In rows of [`UiPanel::columns`].
    Grid,
    /// Each at its own [`UiPlace::anchor`].
    Free,
}

/// Where things go across a column, a row or a label's width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiAlign {
    #[default]
    Start,
    Center,
    End,
    /// As wide as the column (or as high as the row).
    Stretch,
}

/// A box that holds other parts of the UI: those below it in the scene.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPanel {
    pub layout: UiLayout,
    pub align: UiAlign,
    /// Things in a row, for [`UiLayout::Grid`].
    pub columns: u32,
    /// Space between things, in points.
    pub gap: f32,
    /// Space inside the edge, in points.
    pub padding: f32,
    /// Red, green, blue and alpha, 0 to 1. With an alpha of 0 only its
    /// contents show, and clicks between them reach the game.
    pub color: [f32; 4],
    /// Roundness of the corners, in points.
    pub radius: f32,
    /// Width of the line around it, in points.
    pub border: f32,
    pub border_color: [f32; 4],
    /// A `.png` in the asset folder drawn behind the contents, tinted by
    /// `color`. May be empty.
    pub image: String,
    /// Pixels at each edge of `image` that keep their shape when it is
    /// stretched (a frame or a rounded box). 0 stretches all of it.
    pub slice: f32,
    /// Contents that do not fit can be scrolled.
    pub scroll: bool,
    /// Width of the bar at the right edge that shows how far it is scrolled
    /// and can be dragged, in points. 0 is none.
    pub scroll_bar: f32,
    /// The colour of that bar.
    pub scroll_bar_color: [f32; 4],
    /// Takes over while it is shown: the arrow keys, Tab and Enter work its
    /// controls, and neither the game nor other parts of the UI get input.
    pub menu: bool,
}

impl Default for UiPanel {
    fn default() -> Self {
        Self {
            layout: UiLayout::Column,
            align: UiAlign::Start,
            columns: 2,
            gap: 10.0,
            padding: 16.0,
            color: [0.09, 0.1, 0.13, 0.88],
            radius: 8.0,
            border: 0.0,
            border_color: [1.0, 1.0, 1.0, 0.2],
            image: String::new(),
            slice: 0.0,
            scroll: false,
            scroll_bar: 0.0,
            scroll_bar_color: [1.0, 1.0, 1.0, 0.35],
            menu: false,
        }
    }
}

impl UiPanel {
    /// A menu: a column of equally wide controls that takes over the input.
    pub fn menu() -> Self {
        Self {
            align: UiAlign::Stretch,
            padding: 24.0,
            menu: true,
            ..Self::default()
        }
    }
    /// Holds things without being seen.
    pub fn invisible(layout: UiLayout) -> Self {
        Self {
            layout,
            padding: 0.0,
            color: [0.0; 4],
            ..Self::default()
        }
    }
    pub fn with_layout(mut self, layout: UiLayout) -> Self {
        self.layout = layout;
        self
    }
    pub fn with_color(mut self, color: [f32; 4]) -> Self {
        self.color = color;
        self
    }
}

/// Words on the screen. (`Text` puts words in the world.)
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiLabel {
    pub text: String,
    /// Height of the letters, in points.
    pub size: f32,
    pub color: [f32; 4],
    pub align: UiAlign,
    /// Goes on in the next line when there is no more room.
    pub wrap: bool,
    /// A dark shadow that keeps it readable in front of the game.
    pub shadow: bool,
}

impl Default for UiLabel {
    fn default() -> Self {
        Self {
            text: "Label".into(),
            size: 20.0,
            color: [1.0; 4],
            align: UiAlign::Start,
            wrap: true,
            shadow: false,
        }
    }
}

impl UiLabel {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
    pub fn with_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
    pub fn with_color(mut self, color: [f32; 4]) -> Self {
        self.color = color;
        self
    }
    pub fn with_shadow(mut self) -> Self {
        self.shadow = true;
        self
    }
}

/// Something to click. A click sends a [`UiAction`].
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiButton {
    pub text: String,
    /// The name the game knows it by: see [`UiAction::clicked`].
    pub action: String,
    /// Height of the letters, in points.
    pub size: f32,
    /// It gets lighter under the mouse and darker while pressed.
    pub color: [f32; 4],
    pub text_color: [f32; 4],
    /// Roundness of the corners, in points.
    pub radius: f32,
    /// A `.png` in the asset folder drawn instead of a plain box, tinted by
    /// `color`. May be empty.
    pub image: String,
    /// As in [`UiPanel::slice`].
    pub slice: f32,
    pub enabled: bool,
}

/// The blue of buttons, bars and sliders.
const BLUE: [f32; 4] = [0.2, 0.44, 0.82, 1.0];
/// Behind sliders, bars and text boxes.
const DARK: [f32; 4] = [0.0, 0.0, 0.0, 0.55];

impl Default for UiButton {
    fn default() -> Self {
        Self {
            text: "Button".into(),
            action: String::new(),
            size: 20.0,
            color: BLUE,
            text_color: [1.0; 4],
            radius: 6.0,
            image: String::new(),
            slice: 0.0,
            enabled: true,
        }
    }
}

impl UiButton {
    pub fn new(text: impl Into<String>, action: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            action: action.into(),
            ..Self::default()
        }
    }
    pub fn with_color(mut self, color: [f32; 4]) -> Self {
        self.color = color;
        self
    }
    pub fn with_size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

/// A picture on the screen. (`Sprite` puts one in the world.)
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPicture {
    /// A `.png` in the asset folder; empty is a plain box.
    pub image: String,
    /// The part of `image` it shows: left, top, width and height in pixels.
    /// All zero is all of it.
    pub area: [f32; 4],
    /// Blend between the picture's pixels; turn it off for pixel art.
    pub smooth: bool,
    pub tint: [f32; 4],
    /// As in [`UiPanel::slice`].
    pub slice: f32,
}

impl Default for UiPicture {
    fn default() -> Self {
        Self {
            image: String::new(),
            area: [0.0; 4],
            smooth: true,
            tint: [1.0; 4],
            slice: 0.0,
        }
    }
}

impl UiPicture {
    pub fn new(image: impl Into<String>) -> Self {
        Self {
            image: image.into(),
            ..Self::default()
        }
    }
}

/// Shows how much there is of something: health, progress.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiBar {
    pub value: f32,
    pub max: f32,
    pub color: [f32; 4],
    pub back_color: [f32; 4],
    /// Roundness of the corners, in points.
    pub radius: f32,
}

impl Default for UiBar {
    fn default() -> Self {
        Self {
            value: 50.0,
            max: 100.0,
            color: BLUE,
            back_color: DARK,
            radius: 4.0,
        }
    }
}

impl UiBar {
    pub fn new(value: f32, max: f32) -> Self {
        Self {
            value,
            max,
            ..Self::default()
        }
    }
    pub fn with_color(mut self, color: [f32; 4]) -> Self {
        self.color = color;
        self
    }
    /// How full it is, 0 to 1.
    pub fn fraction(&self) -> f32 {
        let full = self.value / self.max;
        if full.is_finite() {
            full.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// A handle to drag. The UI changes `value` and sends a [`UiAction`].
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSlider {
    pub value: f32,
    pub min: f32,
    pub max: f32,
    /// The value moves in steps of this; 0 is smooth.
    pub step: f32,
    /// How far a key press moves it; 0 is one step, or a twentieth of the way.
    pub key_step: f32,
    /// Left and Right change it only after Enter or Space, until one of them
    /// is pressed again. Before that they move the focus, as they do from a
    /// button.
    pub edit_first: bool,
    /// The name the game knows it by: see [`UiAction::changed`].
    pub action: String,
    pub color: [f32; 4],
    pub back_color: [f32; 4],
    pub enabled: bool,
}

impl Default for UiSlider {
    fn default() -> Self {
        Self {
            value: 0.5,
            min: 0.0,
            max: 1.0,
            step: 0.0,
            key_step: 0.0,
            edit_first: false,
            action: String::new(),
            color: BLUE,
            back_color: DARK,
            enabled: true,
        }
    }
}

impl UiSlider {
    pub fn new(value: f32, min: f32, max: f32, action: impl Into<String>) -> Self {
        Self {
            value,
            min,
            max,
            action: action.into(),
            ..Self::default()
        }
    }
}

/// An on/off switch. The UI changes `on` and sends a [`UiAction`].
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiToggle {
    pub on: bool,
    pub text: String,
    /// The name the game knows it by: see [`UiAction::changed`].
    pub action: String,
    /// Height of the letters, in points.
    pub size: f32,
    /// While on.
    pub color: [f32; 4],
    /// While off.
    pub back_color: [f32; 4],
    pub text_color: [f32; 4],
    pub enabled: bool,
}

impl Default for UiToggle {
    fn default() -> Self {
        Self {
            on: false,
            text: "Switch".into(),
            action: String::new(),
            size: 20.0,
            color: BLUE,
            back_color: DARK,
            text_color: [1.0; 4],
            enabled: true,
        }
    }
}

impl UiToggle {
    pub fn new(text: impl Into<String>, on: bool, action: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            on,
            action: action.into(),
            ..Self::default()
        }
    }
}

/// One line of text to type in. The UI changes `text` and sends a
/// [`UiAction`] for each change and for Enter.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiTextBox {
    pub text: String,
    /// Shown while it is empty.
    pub hint: String,
    /// The name the game knows it by: see [`UiAction::changed`] and
    /// [`UiAction::submitted`].
    pub action: String,
    /// Most characters; 0 is no limit.
    pub limit: u32,
    /// Shows stars instead of the text.
    pub password: bool,
    /// Height of the letters, in points.
    pub size: f32,
    pub text_color: [f32; 4],
    pub back_color: [f32; 4],
    pub enabled: bool,
}

impl Default for UiTextBox {
    fn default() -> Self {
        Self {
            text: String::new(),
            hint: "Type here".into(),
            action: String::new(),
            limit: 0,
            password: false,
            size: 20.0,
            text_color: [1.0; 4],
            back_color: DARK,
            enabled: true,
        }
    }
}

impl UiTextBox {
    pub fn new(hint: impl Into<String>, action: impl Into<String>) -> Self {
        Self {
            hint: hint.into(),
            action: action.into(),
            ..Self::default()
        }
    }
}

/// A list to choose one thing from. The UI changes `chosen` and sends a
/// [`UiAction`].
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiChoice {
    pub options: Vec<String>,
    /// The position in `options`, from 0.
    pub chosen: u32,
    /// The name the game knows it by: see [`UiAction::changed`].
    pub action: String,
    /// Height of the letters, in points.
    pub size: f32,
    pub color: [f32; 4],
    pub text_color: [f32; 4],
    pub enabled: bool,
}

impl Default for UiChoice {
    fn default() -> Self {
        Self {
            options: vec!["One".into(), "Two".into(), "Three".into()],
            chosen: 0,
            action: String::new(),
            size: 20.0,
            color: [0.22, 0.25, 0.31, 1.0],
            text_color: [1.0; 4],
            enabled: true,
        }
    }
}

impl UiChoice {
    pub fn new<T: Into<String>>(
        options: impl IntoIterator<Item = T>,
        chosen: u32,
        action: impl Into<String>,
    ) -> Self {
        Self {
            options: options.into_iter().map(Into::into).collect(),
            chosen,
            action: action.into(),
            ..Self::default()
        }
    }
}

/// More about something, shown while the mouse is on it or the keyboard
/// works it. Goes beside another component of the UI.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiTip {
    /// The first line, in larger letters. May be empty.
    pub title: String,
    pub text: String,
}

impl UiTip {
    pub fn new(title: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            text: text.into(),
        }
    }
}

/// How something of the UI combines with what is under it ([`UiEffect`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiBlend {
    /// Over it, as far as it is opaque.
    #[default]
    Alpha,
    /// Adds light: glows and flashes.
    Add,
    /// White turns what is under it into its opposite: a crosshair that shows
    /// on any background.
    Invert,
    /// Darkens: white changes nothing, black gives black.
    Multiply,
}

/// Turns, scales, masks or blends something of the UI: a map that turns with
/// the player, a compass needle, a round frame, a glow. Goes beside another
/// component of the UI.
///
/// It changes how things look, not where they are: other parts don't move,
/// and the mouse finds a control where it would be without this. So it may
/// change every frame at almost no cost.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiEffect {
    /// Turns it with everything in it, in degrees, clockwise.
    pub angle: f32,
    /// Makes it with everything in it wider and higher.
    pub scale: [f32; 2],
    /// The point it turns and grows around, as a part of its size: 0 is the
    /// left or the top, 1 the right or the bottom.
    pub pivot: [f32; 2],
    /// A `.png` in the asset folder that covers it. It and everything in it
    /// show only where the picture is opaque. Empty is none.
    pub mask: String,
    /// The part of `mask` to use, as in [`UiPicture::area`].
    pub mask_area: [f32; 4],
    /// For it alone, not for what is in it.
    pub blend: UiBlend,
}

impl Default for UiEffect {
    fn default() -> Self {
        Self {
            angle: 0.0,
            scale: [1.0; 2],
            pivot: [0.5; 2],
            mask: String::new(),
            mask_area: [0.0; 4],
            blend: UiBlend::Alpha,
        }
    }
}

impl UiEffect {
    /// Turned around its middle.
    pub fn turned(degrees: f32) -> Self {
        Self {
            angle: degrees,
            ..Self::default()
        }
    }
    /// Seen through a picture.
    pub fn masked(mask: impl Into<String>) -> Self {
        Self {
            mask: mask.into(),
            ..Self::default()
        }
    }
    pub fn blended(blend: UiBlend) -> Self {
        Self {
            blend,
            ..Self::default()
        }
    }
    pub fn with_pivot(mut self, x: f32, y: f32) -> Self {
        self.pivot = [x, y];
        self
    }
}

/// A box with a picture and a number: something to craft or buy, or one slot
/// of an entity's [`UiStacks`].
///
/// Alone it is a button: it shows `image` and `count`, and a click sends a
/// [`UiAction`]. With `stacks` it shows what is in that `slot`, which can be
/// dragged to other slots; see [`UiSlots`].
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSlot {
    /// A `.png` in the asset folder. May be empty.
    pub image: String,
    /// As in [`UiPicture::area`].
    pub area: [f32; 4],
    /// As in [`UiPicture::smooth`].
    pub smooth: bool,
    /// Shown in the corner if it is more than 1.
    pub count: u32,
    /// The name the game knows it by: see [`UiAction::clicked`].
    pub action: String,
    /// The name of the entity with the [`UiStacks`]. May be empty.
    pub stacks: String,
    /// That entity itself, instead of its name.
    #[serde(skip)]
    pub entity: Option<Entity>,
    pub slot: u32,
    /// Draws the line around it: this one is in the player's hand.
    pub selected: bool,
    pub color: [f32; 4],
    pub select_color: [f32; 4],
    /// Roundness of the corners, in points.
    pub radius: f32,
    pub enabled: bool,
}

/// Behind what is in a slot.
const SLOT: [f32; 4] = [0.2, 0.22, 0.28, 0.9];
/// Around the slot in the player's hand.
const SELECTED: [f32; 4] = [1.0, 1.0, 1.0, 0.95];

impl Default for UiSlot {
    fn default() -> Self {
        Self {
            image: String::new(),
            area: [0.0; 4],
            smooth: true,
            count: 1,
            action: String::new(),
            stacks: String::new(),
            entity: None,
            slot: 0,
            selected: false,
            color: SLOT,
            select_color: SELECTED,
            radius: 6.0,
            enabled: true,
        }
    }
}

impl UiSlot {
    /// Something to click.
    pub fn new(image: impl Into<String>, count: u32, action: impl Into<String>) -> Self {
        Self {
            image: image.into(),
            count,
            action: action.into(),
            ..Self::default()
        }
    }
    /// A slot of an entity's [`UiStacks`].
    pub fn of(stacks: Entity, slot: u32) -> Self {
        Self {
            entity: Some(stacks),
            slot,
            ..Self::default()
        }
    }
}

/// What a slot shows: a picture and a number.
#[derive(Clone, Debug, PartialEq)]
pub struct UiStack {
    /// A `.png` in the asset folder. Without one the first letters of the
    /// tip's title are shown.
    pub image: String,
    /// As in [`UiPicture::area`].
    pub area: [f32; 4],
    /// As in [`UiPicture::smooth`].
    pub smooth: bool,
    /// Shown in the corner if it is more than 1.
    pub count: u32,
    /// Shown while the mouse is on the slot.
    pub tip: UiTip,
}

impl Default for UiStack {
    fn default() -> Self {
        Self {
            image: String::new(),
            area: [0.0; 4],
            smooth: true,
            count: 1,
            tip: UiTip::default(),
        }
    }
}

/// What is in an entity's slots, for [`UiSlots`] to show: one entry for each
/// slot, `None` for an empty one.
///
/// The game fills it from what it keeps itself: items, spells, cards. When
/// someone drags a stack, the UI changes nothing; it sends a [`UiStackMove`].
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct UiStacks(pub Vec<Option<UiStack>>);

impl UiStacks {
    /// What is in a slot.
    pub fn get(&self, slot: u32) -> Option<&UiStack> {
        self.0.get(slot as usize)?.as_ref().filter(|s| s.count > 0)
    }
}

/// Someone wants to move what is in a slot (a message). The game does it, if
/// its rules allow it.
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct UiStackMove {
    /// The entity with the [`UiStacks`].
    pub from: Entity,
    pub slot: u32,
    /// Where to; it may be the same entity. `None` is out of the UI, to
    /// throw it away.
    pub to: Option<Entity>,
    /// Any of these slots there.
    pub slots: Range<u32>,
    /// At most this many.
    pub count: u32,
    /// It may change places with something else that is there.
    pub swap: bool,
}

/// Slots of an entity's [`UiStacks`], in rows: a backpack, a chest, a hotbar.
///
/// With the mouse, drag a stack or click it and click where it should go.
/// The right button takes half, and puts down one. Shift-click sends a stack
/// to the other slots on the screen. In a menu, Enter or a gamepad's A does
/// the same as a click, Ctrl+Enter or X as the right button, and Shift+Enter
/// or Y as a Shift-click.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSlots {
    /// The name of the entity with the [`UiStacks`].
    pub stacks: String,
    /// That entity itself, instead of its name: the chest just opened.
    #[serde(skip)]
    pub entity: Option<Entity>,
    /// The first slot to show.
    pub first: u32,
    /// How many; 0 is all from the first.
    pub count: u32,
    /// Slots in a row.
    pub columns: u32,
    /// Width and height of a slot, in points.
    pub size: f32,
    /// Space between slots, in points.
    pub gap: f32,
    /// Draws the line around one: it is in the player's hand.
    pub selected: Option<u32>,
    pub color: [f32; 4],
    pub select_color: [f32; 4],
    /// Roundness of the corners, in points.
    pub radius: f32,
}

impl Default for UiSlots {
    fn default() -> Self {
        Self {
            stacks: String::new(),
            entity: None,
            first: 0,
            count: 0,
            columns: 10,
            size: 56.0,
            gap: 6.0,
            selected: None,
            color: SLOT,
            select_color: SELECTED,
            radius: 6.0,
        }
    }
}

impl UiSlots {
    /// The slots of the entity with this name.
    pub fn new(stacks: impl Into<String>, columns: u32) -> Self {
        Self {
            stacks: stacks.into(),
            columns,
            ..Self::default()
        }
    }
    /// An entity's slots.
    pub fn of(stacks: Entity, columns: u32) -> Self {
        Self {
            entity: Some(stacks),
            columns,
            ..Self::default()
        }
    }
    /// Only `count` slots, from `first`.
    pub fn with_range(mut self, first: u32, count: u32) -> Self {
        (self.first, self.count) = (first, count);
        self
    }
}

/// How the UI is shown (a resource).
#[derive(Resource, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiSettings {
    /// The screen the UI is made for, in points. It is scaled so that this
    /// much fits in the window; there is more room at the sides, or above
    /// and below, in a window of another shape.
    pub size: [f32; 2],
    /// Makes all of it larger or smaller (an option for the player).
    pub scale: f32,
    /// A `.ttf`, `.otf` or `.fnt` in the asset folder for all text; empty is
    /// Quasar's own (DejaVu Sans). A `.fnt` is a font whose letters are parts
    /// of a picture beside it, in the text format of BMFont.
    pub font: String,
    /// The line around the control the keyboard works.
    pub focus_color: [f32; 4],
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            size: [1280.0, 720.0],
            scale: 1.0,
            font: String::new(),
            focus_color: [1.0, 0.82, 0.3, 1.0],
        }
    }
}

/// What someone did with a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiActionKind {
    /// A button.
    Clicked,
    /// The value of a slider, switch, text box or choice; the component has
    /// the new one.
    Changed,
    /// Enter in a text box.
    Submitted,
}

/// Someone used a control (a message).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub struct UiAction {
    pub entity: Entity,
    /// The control's `action`.
    pub action: String,
    pub kind: UiActionKind,
}

impl UiAction {
    fn is(&self, action: &str, kind: UiActionKind) -> bool {
        self.kind == kind && self.action == action
    }
    /// Whether the button with this `action` was clicked.
    pub fn clicked(&self, action: &str) -> bool {
        self.is(action, UiActionKind::Clicked)
    }
    /// Whether the control with this `action` has a new value.
    pub fn changed(&self, action: &str) -> bool {
        self.is(action, UiActionKind::Changed)
    }
    /// Whether Enter was pressed in the text box with this `action`.
    pub fn submitted(&self, action: &str) -> bool {
        self.is(action, UiActionKind::Submitted)
    }
}
