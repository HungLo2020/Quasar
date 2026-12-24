//! Pointer buttons, modifier keys, double-click timing and the extra
//! interaction types (tooltips, drag and drop, clipboard) used by [`crate::Ui`].
use crate::{Color, NodeId, Rect, RichSpan, Vec2};

/// The pointer shape that suits what is under the pointer, for hosts that
/// can set one (`quasar_window::GameWindow::set_cursor_shape` has a shape
/// for each). [`crate::Ui::cursor_at`] and
/// [`crate::dock::DockArea::cursor`] report one.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CursorHint {
    /// The ordinary arrow.
    #[default]
    Default,
    /// Something clickable, like a link.
    Pointer,
    /// Text that can be selected or typed into.
    Text,
    /// Over a splitter between left and right panels.
    ResizeHorizontal,
    /// Over a splitter between upper and lower panels.
    ResizeVertical,
    /// Moving something (dragging a tab).
    Move,
    /// Something that can be dragged.
    Grab,
    /// Dragging.
    Grabbing,
    /// Picking a point precisely.
    Crosshair,
    /// Can't drop or act here.
    NotAllowed,
    /// Busy, but still usable.
    Progress,
}

/// Keyboard modifiers held during an input event.
///
/// Mirrors `quasar_input::Modifiers` without depending on it; the optional
/// `input` adapter converts between them.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    /// The Windows/Command/Super key.
    pub super_key: bool,
}

impl Modifiers {
    pub const NONE: Self = Self {
        shift: false,
        control: false,
        alt: false,
        super_key: false,
    };
    pub const SHIFT: Self = Self {
        shift: true,
        ..Self::NONE
    };
    pub const CONTROL: Self = Self {
        control: true,
        ..Self::NONE
    };
    pub const ALT: Self = Self {
        alt: true,
        ..Self::NONE
    };
    pub const SUPER: Self = Self {
        super_key: true,
        ..Self::NONE
    };
    pub const fn is_empty(self) -> bool {
        !(self.shift || self.control || self.alt || self.super_key)
    }
}

impl std::ops::BitOr for Modifiers {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self {
            shift: self.shift || other.shift,
            control: self.control || other.control,
            alt: self.alt || other.alt,
            super_key: self.super_key || other.super_key,
        }
    }
}

/// A pointer (mouse) button.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PointerButton {
    /// Usually the left button.
    Primary,
    /// Usually the right button.
    Secondary,
    Middle,
    Back,
    Forward,
}

impl PointerButton {
    pub const ALL: [Self; 5] = [
        Self::Primary,
        Self::Secondary,
        Self::Middle,
        Self::Back,
        Self::Forward,
    ];
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Primary => 0,
            Self::Secondary => 1,
            Self::Middle => 2,
            Self::Back => 3,
            Self::Forward => 4,
        }
    }
}

/// One button's state for a frame.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct ButtonState {
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
}

impl ButtonState {
    /// Pressed this frame and still down.
    pub const PRESSED: Self = Self {
        down: true,
        pressed: true,
        released: false,
    };
    /// Released this frame.
    pub const RELEASED: Self = Self {
        down: false,
        pressed: false,
        released: true,
    };
    /// Held from an earlier frame.
    pub const HELD: Self = Self {
        down: true,
        pressed: false,
        released: false,
    };
    pub const fn any(self) -> bool {
        self.down || self.pressed || self.released
    }
}

/// Double-click detection settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DoubleClick {
    /// Longest time between two presses, in seconds (summed `dt`).
    pub interval: f32,
    /// Largest pointer travel between the presses, in logical units.
    pub distance: f32,
}

impl Default for DoubleClick {
    fn default() -> Self {
        Self {
            interval: crate::DOUBLE_CLICK_SECONDS as f32,
            distance: 4.0,
        }
    }
}

/// Where a tooltip appears.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TooltipPlacement {
    /// Beside the pointer, offset by this many logical units, moving with it.
    FollowCursor { offset: Vec2 },
    /// Like that, but near the bottom of the window it slides up beside the
    /// pointer, instead of going above it. An `offset` with a negative `y`
    /// starts it above the pointer.
    BesideCursor { offset: Vec2 },
    /// Below the node, left-aligned, `gap` logical units away (above it when
    /// there is no room below).
    Below { gap: f32 },
    /// Right of the node, top-aligned (left of it when there is no room).
    Right { gap: f32 },
}

impl Default for TooltipPlacement {
    fn default() -> Self {
        Self::FollowCursor {
            offset: Vec2::new(12.0, 12.0),
        }
    }
}

impl TooltipPlacement {
    /// Where a tooltip of this `size` goes, so that it stays in `viewport`
    /// as far as it fits: for tooltips that belong to no node. All in
    /// physical units, which are logical ones times `scale`. `anchor` is
    /// what it is about.
    pub fn place(
        self,
        pointer: Vec2,
        anchor: Rect,
        size: Vec2,
        viewport: Rect,
        scale: f32,
    ) -> Rect {
        let beside = |x: f32| {
            let right = pointer.x + x * scale;
            match right + size.x > viewport.right() {
                true => pointer.x - x * scale - size.x,
                false => right,
            }
        };
        let (x, y) = match self {
            Self::FollowCursor { offset } => {
                // Flip to the other side of the cursor before clamping.
                let below = pointer.y + offset.y * scale;
                let y = match below + size.y > viewport.bottom() {
                    true => pointer.y - offset.y * scale - size.y,
                    false => below,
                };
                (beside(offset.x), y)
            }
            Self::BesideCursor { offset } => (beside(offset.x), pointer.y + offset.y * scale),
            Self::Below { gap } => {
                let below = anchor.bottom() + gap * scale;
                let y = match below + size.y > viewport.bottom() {
                    true => anchor.y - gap * scale - size.y,
                    false => below,
                };
                (anchor.x, y)
            }
            Self::Right { gap } => {
                let right = anchor.right() + gap * scale;
                let x = match right + size.x > viewport.right() {
                    true => anchor.x - gap * scale - size.x,
                    false => right,
                };
                (x, anchor.y)
            }
        };
        let x = x.min(viewport.right() - size.x).max(viewport.x);
        let y = y.min(viewport.bottom() - size.y).max(viewport.y);
        Rect::new(x, y, size.x, size.y)
    }
}

/// A hover tooltip attached to a node with [`crate::Ui::set_tooltip`].
#[derive(Clone, Debug, PartialEq)]
pub struct Tooltip {
    /// Rich content: text runs, key caps and inline images.
    pub content: Vec<RichSpan>,
    /// Hover time before it appears, in seconds.
    pub delay: f32,
    pub placement: TooltipPlacement,
    /// Where it appears for the widget with the focus, while keys or a
    /// controller are used. `None`: only for the pointer.
    pub on_focus: Option<TooltipPlacement>,
    /// Wrap width in logical units.
    pub max_width: Option<f32>,
    /// The size of a tooltip that the game draws itself, in logical units:
    /// in the `rect` of [`crate::Ui::active_tooltip`], after the UI. Then
    /// `content` is only for screen readers.
    pub size: Option<Vec2>,
}

impl Tooltip {
    /// Plain text after the default delay, following the cursor.
    pub fn text(text: impl Into<String>) -> Self {
        Self::rich(vec![RichSpan::text(text)])
    }
    pub fn rich(content: Vec<RichSpan>) -> Self {
        Self {
            content,
            delay: 0.5,
            placement: TooltipPlacement::default(),
            on_focus: None,
            max_width: Some(240.0),
            size: None,
        }
    }
    pub fn with_delay(mut self, seconds: f32) -> Self {
        self.delay = seconds;
        self
    }
    pub fn with_placement(mut self, placement: TooltipPlacement) -> Self {
        self.placement = placement;
        self
    }
    /// Also for the widget with the focus, placed like this.
    pub fn on_focus(mut self, placement: TooltipPlacement) -> Self {
        self.on_focus = Some(placement);
        self
    }
    /// Drawn by the game, with this [`size`](Self::size).
    pub fn with_size(mut self, size: Vec2) -> Self {
        self.size = Some(size);
        self
    }
}

/// The tooltip currently shown, placed in physical units and kept on screen.
#[derive(Clone, Debug, PartialEq)]
pub struct ActiveTooltip {
    pub node: NodeId,
    /// The tooltip box, inside the viewport.
    pub rect: crate::Rect,
    pub content: Vec<RichSpan>,
    /// Whether the game draws it ([`Tooltip::size`]).
    pub is_own: bool,
    /// Wrap width of the content in physical units.
    pub wrap: f32,
}

/// What is being dragged. `kind` selects which drop targets accept it; `id`
/// is the game's item.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DragPayload {
    pub kind: u64,
    pub id: u64,
}

impl DragPayload {
    pub const fn new(kind: u64, id: u64) -> Self {
        Self { kind, id }
    }
}

/// Which payloads a drop target accepts.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DropTarget {
    /// Accepted payload kinds; empty accepts every kind.
    pub accepts: Vec<u64>,
}

impl DropTarget {
    pub fn any() -> Self {
        Self::default()
    }
    pub fn kinds(kinds: impl IntoIterator<Item = u64>) -> Self {
        Self {
            accepts: kinds.into_iter().collect(),
        }
    }
    pub fn accepts(&self, payload: DragPayload) -> bool {
        self.accepts.is_empty() || self.accepts.contains(&payload.kind)
    }
}

/// A drag in progress, see [`crate::Ui::drag`].
#[derive(Clone, Debug, PartialEq)]
pub struct DragState {
    pub source: NodeId,
    pub payload: DragPayload,
    pub button: PointerButton,
    /// Accepting targets entered so far, in order, each listed once. A
    /// right-button drag across inventory slots lists every slot it crossed.
    pub path: Vec<NodeId>,
    /// The accepting target under the pointer, or the one with the focus
    /// while keys are used.
    pub over: Option<NodeId>,
    /// Pointer position in physical units. While keys are used, a point
    /// beside the middle of what has the focus.
    pub pointer: Vec2,
    /// No button holds it: the next click or Enter puts it down. See
    /// [`crate::Ui::set_click_to_carry`].
    pub carried: bool,
}

/// Text clipboard used by text fields for Ctrl+C, Ctrl+X and Ctrl+V.
///
/// [`crate::Ui`] starts with a [`MemoryClipboard`], so copy and paste work
/// inside the game with no platform code; install a system clipboard (for
/// example `quasar_window::Clipboard` through [`FnClipboard`]) with
/// [`crate::Ui::set_clipboard`].
///
/// Clipboards are `Send + Sync` so a [`crate::Ui`] can be shared by
/// reference across threads (every method takes `&mut self`, so a backend
/// needs no locking of its own for that).
pub trait Clipboard: Send + Sync {
    fn get(&mut self) -> Option<String>;
    fn set(&mut self, text: String);
}

/// An in-process clipboard.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MemoryClipboard {
    pub text: Option<String>,
}

impl Clipboard for MemoryClipboard {
    fn get(&mut self) -> Option<String> {
        self.text.clone()
    }
    fn set(&mut self, text: String) {
        self.text = Some(text);
    }
}

/// A clipboard made from two closures, for wiring a platform clipboard the
/// UI crate does not know about:
///
/// ```
/// use std::sync::{Arc, Mutex};
/// use quasar_ui::{Clipboard, FnClipboard};
/// let system = Arc::new(Mutex::new(String::new())); // stands in for quasar_window::Clipboard
/// let (get, set) = (system.clone(), system.clone());
/// let mut clipboard = FnClipboard::new(
///     move || Some(get.lock().unwrap().clone()),
///     move |text| *set.lock().unwrap() = text,
/// );
/// clipboard.set("hi".into());
/// assert_eq!(clipboard.get().as_deref(), Some("hi"));
/// ```
pub struct FnClipboard<G, S> {
    get: G,
    set: S,
}

impl<G, S> FnClipboard<G, S>
where
    G: FnMut() -> Option<String> + Send + Sync,
    S: FnMut(String) + Send + Sync,
{
    pub fn new(get: G, set: S) -> Self {
        Self { get, set }
    }
}

impl<G, S> Clipboard for FnClipboard<G, S>
where
    G: FnMut() -> Option<String> + Send + Sync,
    S: FnMut(String) + Send + Sync,
{
    fn get(&mut self) -> Option<String> {
        (self.get)()
    }
    fn set(&mut self, text: String) {
        (self.set)(text)
    }
}

/// Default tooltip background, used when the theme has no tooltip sprite.
pub(crate) fn tooltip_colors(theme: &crate::Theme) -> (Color, Color) {
    (theme.panel.with_alpha(245), theme.focus)
}
