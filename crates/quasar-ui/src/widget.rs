use crate::math::{Edges, Rect, Vec2};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct NodeId(pub(crate) u64);

impl NodeId {
    /// Stands for a node that no longer exists: the `from` a
    /// [`FocusNavigator`](crate::FocusNavigator) gets while focus is
    /// anchored where a removed node was ([`FocusAnchor`](crate::FocusAnchor)).
    pub const DETACHED: Self = Self(u64::MAX);
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ActionId(pub u64);

impl ActionId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }
}

/// What a root lies above: each layer is painted over those before it and gets
/// the pointer first. Within a layer, a root added later lies above.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub enum Layer {
    #[default]
    Normal,
    /// What a game shows all the time: health, a map.
    Hud,
    /// What opens for a while: menus, dialogs, a console.
    Overlay,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Length {
    #[default]
    Auto,
    Fixed(f32),
    Percent(f32),
    Fill,
}

impl Length {
    pub const fn fixed(value: f32) -> Self {
        Self::Fixed(value)
    }
    pub const fn percent(value: f32) -> Self {
        Self::Percent(value)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
    Stretch,
}

/// Nine-point (plus stretch) placement inside a parent's content area.
///
/// Anchors apply to roots and to children of [`PanelLayout::Absolute`]
/// panels; stack and grid layouts position children themselves and ignore
/// them. The item's margin insets the anchored edge(s) and its offset is
/// added afterwards, so `Anchor::BottomRight` with a 16-unit margin keeps a
/// HUD element 16 units from both edges at any viewport size.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Anchor {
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
    /// Fills the parent area minus margins on both axes.
    Stretch,
}

impl Anchor {
    /// Horizontal and vertical factors: 0 = start, 0.5 = centre, 1 = end.
    /// `None` means stretch on that axis.
    pub const fn factors(self) -> (Option<f32>, Option<f32>) {
        match self {
            Self::TopLeft => (Some(0.0), Some(0.0)),
            Self::Top => (Some(0.5), Some(0.0)),
            Self::TopRight => (Some(1.0), Some(0.0)),
            Self::Left => (Some(0.0), Some(0.5)),
            Self::Center => (Some(0.5), Some(0.5)),
            Self::Right => (Some(1.0), Some(0.5)),
            Self::BottomLeft => (Some(0.0), Some(1.0)),
            Self::Bottom => (Some(0.5), Some(1.0)),
            Self::BottomRight => (Some(1.0), Some(1.0)),
            Self::Stretch => (None, None),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayoutItem {
    pub width: Length,
    pub height: Length,
    pub margin: Edges,
    pub offset: Vec2,
    pub align: Align,
    /// The point of the screen or of an absolute panel that this keeps to.
    /// With `None` a root is at the top left, and what is in an absolute panel
    /// goes by `align`.
    pub anchor: Option<Anchor>,
}

impl LayoutItem {
    pub const fn auto() -> Self {
        Self {
            width: Length::Auto,
            height: Length::Auto,
            margin: Edges::ZERO,
            offset: Vec2::ZERO,
            align: Align::Start,
            anchor: None,
        }
    }
    pub const fn fill() -> Self {
        Self {
            width: Length::Fill,
            height: Length::Fill,
            margin: Edges::ZERO,
            offset: Vec2::ZERO,
            align: Align::Stretch,
            anchor: None,
        }
    }
    pub const fn size(width: Length, height: Length) -> Self {
        Self {
            width,
            height,
            margin: Edges::ZERO,
            offset: Vec2::ZERO,
            align: Align::Start,
            anchor: None,
        }
    }
    pub const fn with_margin(mut self, margin: Edges) -> Self {
        self.margin = margin;
        self
    }
    pub const fn with_align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }
    pub const fn with_offset(mut self, offset: Vec2) -> Self {
        self.offset = offset;
        self
    }
    pub const fn with_anchor(mut self, anchor: Anchor) -> Self {
        self.anchor = Some(anchor);
        self
    }
    /// An auto-sized item placed at `anchor`.
    pub const fn anchored(anchor: Anchor) -> Self {
        Self::auto().with_anchor(anchor)
    }
}

/// How a [`Widget::Label`] breaks lines.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LabelWrap {
    /// One line per explicit `\n`; text never wraps.
    #[default]
    None,
    /// Greedy word wrapping at the label's width limit. Words longer than the
    /// limit break between characters.
    Word,
    /// Wraps like [`LabelWrap::Word`] into at most this many lines, the last
    /// ending in "…" when there is more text. `lines: 1` is one line cut to
    /// the room it has. See [`crate::shorten_text`] for text a game draws.
    Shorten { lines: u32 },
}

#[cfg(feature = "text")]
impl From<LabelWrap> for quasar_text::TextWrap {
    fn from(wrap: LabelWrap) -> Self {
        match wrap {
            LabelWrap::None => quasar_text::TextWrap::None,
            LabelWrap::Word | LabelWrap::Shorten { .. } => quasar_text::TextWrap::WordOrGlyph,
        }
    }
}

/// Border painted by a [`NodeStyle`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Border {
    /// Width in logical units (scaled by the UI scale).
    pub width: f32,
    pub color: Color,
}

/// How a part of a text differs from the text around it
/// ([`RichSpan::Run`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct TextLook {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

impl TextLook {
    pub const PLAIN: Self = Self {
        bold: false,
        italic: false,
        underline: false,
        strike: false,
    };
    pub const fn bold(self) -> Self {
        Self { bold: true, ..self }
    }
    pub const fn italic(self) -> Self {
        Self {
            italic: true,
            ..self
        }
    }
    pub const fn underline(self) -> Self {
        Self {
            underline: true,
            ..self
        }
    }
    pub const fn strike(self) -> Self {
        Self {
            strike: true,
            ..self
        }
    }
}

/// One run of a [`Widget::RichText`].
#[derive(Clone, Debug, PartialEq)]
pub enum RichSpan {
    /// Words; wrapping happens at spaces.
    Text(UiText),
    /// Words with a look of their own, and a color other than the widget's.
    /// They go on right where the text before them ends, also within a word.
    Run {
        text: UiText,
        color: Option<Color>,
        look: TextLook,
    },
    /// An inline image of `width` x `height` logical units, drawn from the
    /// renderer texture registered for `image` (as [`Widget::Image`]), and
    /// centred on the text row.
    Image {
        image: u64,
        source: Option<Rect>,
        width: f32,
        height: f32,
    },
    /// Text in a key-cap box, for input prompts.
    Key(UiText),
    /// A forced line break.
    Break,
}

impl RichSpan {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text(UiText::literal(text.into()))
    }
    pub fn run(text: impl Into<String>, color: Option<Color>, look: TextLook) -> Self {
        let text = UiText::literal(text.into());
        Self::Run { text, color, look }
    }
    pub fn key(text: impl Into<String>) -> Self {
        Self::Key(UiText::literal(text.into()))
    }
    pub const fn image(image: u64, width: f32, height: f32) -> Self {
        Self::Image {
            image,
            source: None,
            width,
            height,
        }
    }
}

/// One positioned piece of laid-out rich text (physical units, relative
/// to the widget's top-left corner).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RichItem {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub kind: RichKind,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RichKind {
    Text(String, Option<Color>, TextLook),
    Key(String),
    Image { image: u64, source: Option<Rect> },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RichLayout {
    pub items: Vec<RichItem>,
    pub size: Vec2,
}

/// Key-cap padding as a fraction of the font size.
pub(crate) const KEY_PAD: f32 = 0.35;

/// What [`layout_rich`] needs to know about the text around the spans.
pub(crate) struct RichRoom {
    /// Font size and height of a line of text (physical units).
    pub font: f32,
    pub line: f32,
    pub scale: f32,
    /// The widest a row may be.
    pub limit: f32,
}

impl RichRoom {
    pub fn new(
        measure: &dyn TextMeasure,
        style: TextStyle,
        font: f32,
        scale: f32,
        limit: f32,
    ) -> Self {
        Self {
            font,
            line: measure.measure_style("M", style, font).y.max(0.0),
            scale,
            limit,
        }
    }
}

struct RichPiece {
    kind: RichKind,
    width: f32,
    height: f32,
    /// Whether a space precedes this piece on the same row.
    spaced: bool,
    /// Starts a new row.
    breaks: bool,
    /// Goes on with the word of the piece before.
    glued: bool,
}

/// Cuts text into words, or into lines if it doesn't wrap, which then keep
/// their spaces.
#[derive(Default)]
struct RichWords {
    pieces: Vec<RichPiece>,
    space: bool,
    breaks: bool,
}

impl RichWords {
    fn push(&mut self, kind: RichKind, width: f32, height: f32) {
        let spaced = std::mem::take(&mut self.space);
        let breaks = std::mem::take(&mut self.breaks);
        let is_text = |kind: &RichKind| matches!(kind, RichKind::Text(..));
        let after_text = self.pieces.last().is_some_and(|last| is_text(&last.kind));
        self.pieces.push(RichPiece {
            glued: !spaced && !breaks && after_text && is_text(&kind),
            kind,
            width,
            height,
            spaced: spaced && !breaks,
            breaks,
        });
    }

    fn new_row(&mut self) {
        // A row without anything in it is a row, too.
        if self.breaks {
            self.push(
                RichKind::Text(String::new(), None, TextLook::PLAIN),
                0.0,
                0.0,
            );
        }
        (self.breaks, self.space) = (true, false);
    }
}

/// Lays out `spans` into rows no wider than the limit (physical units).
/// `measure` returns a text run's physical width at the widget's size.
pub(crate) fn layout_rich(
    spans: &[RichSpan],
    resolve: impl Fn(&UiText) -> String,
    measure: impl Fn(&str, TextLook) -> f32,
    room: &RichRoom,
) -> RichLayout {
    let &RichRoom {
        font,
        line: line_height,
        scale,
        limit,
    } = room;
    let wraps = limit.is_finite();
    let mut words = RichWords::default();
    for span in spans {
        match span {
            RichSpan::Text(text) | RichSpan::Run { text, .. } => {
                let (color, look) = match span {
                    RichSpan::Run { color, look, .. } => (*color, *look),
                    _ => (None, TextLook::PLAIN),
                };
                let text = resolve(text);
                let push = |words: &mut RichWords, word: &str| {
                    let kind = RichKind::Text(word.to_owned(), color, look);
                    words.push(kind, measure(word, look), line_height);
                };
                for (index, line) in text.split('\n').enumerate() {
                    if index > 0 {
                        words.new_row();
                    }
                    if !wraps {
                        if !line.is_empty() {
                            push(&mut words, line);
                        }
                        continue;
                    }
                    words.space |= line.starts_with(char::is_whitespace);
                    for (index, word) in line.split_whitespace().enumerate() {
                        words.space |= index > 0;
                        push(&mut words, word);
                    }
                    words.space |= line.ends_with(char::is_whitespace);
                }
            }
            RichSpan::Key(text) => {
                let text = resolve(text);
                let width = measure(&text, TextLook::PLAIN) + font * KEY_PAD * 2.0;
                words.push(RichKind::Key(text), width, font * 1.25);
            }
            RichSpan::Image {
                image,
                source,
                width,
                height,
            } => {
                let (image, source) = (*image, *source);
                let (width, height) = (width.max(0.0) * scale, height.max(0.0) * scale);
                words.push(RichKind::Image { image, source }, width, height);
            }
            RichSpan::Break => words.new_row(),
        }
    }
    let rows = rich_rows(words.pieces, &measure, limit);
    let space = measure(" ", TextLook::PLAIN);
    let mut layout = RichLayout::default();
    let mut y = 0.0f32;
    for row in rows {
        let height = row.iter().map(|p| p.height).fold(line_height, f32::max);
        let mut x = 0.0f32;
        for piece in row {
            if piece.spaced {
                x += space;
            }
            let width = match &piece.kind {
                // Runs of several words, measured as they are drawn.
                RichKind::Text(run, _, look) => measure(run, *look),
                _ => piece.width,
            };
            if !matches!(&piece.kind, RichKind::Text(run, ..) if run.is_empty()) {
                layout.items.push(RichItem {
                    x,
                    y: y + (height - piece.height) * 0.5,
                    width,
                    height: piece.height,
                    kind: piece.kind,
                });
            }
            x += width;
        }
        layout.size.x = layout.size.x.max(x);
        y += height;
    }
    layout.size.y = y;
    layout
}

/// Greedy rows of whole words. Text of one look that follows each other in a
/// row becomes a single run.
fn rich_rows(
    pieces: Vec<RichPiece>,
    measure: &impl Fn(&str, TextLook) -> f32,
    limit: f32,
) -> Vec<Vec<RichPiece>> {
    fn add(row: &mut Vec<RichPiece>, mut piece: RichPiece) {
        piece.spaced &= !row.is_empty();
        if let RichKind::Text(word, color, look) = &piece.kind
            && let Some(last) = row.last_mut()
            && let RichKind::Text(run, last_color, last_look) = &mut last.kind
            && (color, look) == (&*last_color, &*last_look)
        {
            if piece.spaced {
                run.push(' ');
            }
            run.push_str(word);
            return;
        }
        row.push(piece);
    }
    let space = measure(" ", TextLook::PLAIN);
    let mut rows: Vec<Vec<RichPiece>> = vec![Vec::new()];
    let mut x = 0.0f32;
    let mut pieces = pieces.into_iter().peekable();
    while let Some(first) = pieces.next() {
        // A word of several looks stays in one row.
        let mut word = vec![first];
        while let Some(more) = pieces.next_if(|piece| piece.glued) {
            word.push(more);
        }
        let width: f32 = word.iter().map(|piece| piece.width).sum();
        let row = rows.last().expect("a row");
        let gap = if word[0].spaced && !row.is_empty() {
            space
        } else {
            0.0
        };
        if word[0].breaks || (!row.is_empty() && x + gap + width > limit + 0.5) {
            rows.push(Vec::new());
            x = 0.0;
        } else {
            x += gap;
        }
        if width <= limit + 0.5 || !matches!(word[0].kind, RichKind::Text(..)) {
            x += width;
            let row = rows.last_mut().expect("a row");
            word.into_iter().for_each(|piece| add(row, piece));
            continue;
        }
        // Wider than any row: it goes on in the next one after any letter.
        for piece in word {
            let RichKind::Text(text, color, look) = piece.kind else {
                continue;
            };
            let part = |text: String, spaced| RichPiece {
                width: 0.0,
                kind: RichKind::Text(text, color, look),
                spaced,
                ..piece
            };
            let (mut run, mut spaced) = (String::new(), piece.spaced);
            let mut end = x;
            for letter in text.chars() {
                run.push(letter);
                let wider = x + measure(&run, look);
                if wider > limit + 0.5 && end > 0.0 {
                    run.pop();
                    if !run.is_empty() {
                        let full = std::mem::take(&mut run);
                        add(rows.last_mut().expect("a row"), part(full, spaced));
                    }
                    rows.push(Vec::new());
                    run.push(letter);
                    (x, spaced) = (0.0, false);
                    end = measure(&run, look);
                } else {
                    end = wider;
                }
            }
            x = end;
            add(rows.last_mut().expect("a row"), part(run, spaced));
        }
    }
    rows
}

/// Per-node colour overrides for a widget's own painting; `None` fields
/// keep the theme colour. Set with [`crate::Ui::set_colors`] (or
/// [`crate::Ui::set_text_color`] for just the text).
///
/// - `text`: label text of any style, and the text of buttons, checkboxes,
///   sliders, selects, bindings and fields (for example rarity-coloured
///   item names).
/// - `accent`: selected values (select option, binding value, tab).
/// - `background`, `hover`, `active`: a button's (and select's / binding's)
///   fill at rest, hovered or focused, and pressed. A button whose
///   [`NodeStyle`] has a background paints no theme fill at rest, so the
///   style shows through and only hover/press tints are drawn over it.
/// - `track`, `fill`: checkbox box and mark, slider and progress track and
///   fill, text-field background (`track`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WidgetColors {
    pub text: Option<Color>,
    pub accent: Option<Color>,
    pub background: Option<Color>,
    pub hover: Option<Color>,
    pub active: Option<Color>,
    pub track: Option<Color>,
    pub fill: Option<Color>,
}

impl WidgetColors {
    pub const fn text(color: Color) -> Self {
        Self {
            text: Some(color),
            accent: None,
            background: None,
            hover: None,
            active: None,
            track: None,
            fill: None,
        }
    }
    /// Button colours at rest, hovered and pressed.
    pub const fn button(background: Color, hover: Color, active: Color) -> Self {
        Self {
            text: None,
            accent: None,
            background: Some(background),
            hover: Some(hover),
            active: Some(active),
            track: None,
            fill: None,
        }
    }
    pub const fn with_text(mut self, color: Color) -> Self {
        self.text = Some(color);
        self
    }
    pub const fn with_track(mut self, color: Color) -> Self {
        self.track = Some(color);
        self
    }
    pub const fn with_fill(mut self, color: Color) -> Self {
        self.fill = Some(color);
        self
    }
    pub const fn with_accent(mut self, color: Color) -> Self {
        self.accent = Some(color);
        self
    }
}

/// The colours one node paints with: the theme merged with the node's
/// [`WidgetColors`] and style, and its text in [`crate::Theme::disabled`] if
/// it is not enabled.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Paint {
    pub text: Color,
    pub dim_text: Color,
    pub accent: Color,
    pub button: Color,
    pub button_hover: Color,
    pub button_active: Color,
    pub track: Color,
    pub fill: Color,
    /// Corner radius (logical units) for widget fills.
    pub radius: f32,
}

#[cfg_attr(not(feature = "render2d"), allow(dead_code))]
impl Paint {
    pub(crate) fn new(
        theme: &crate::Theme,
        colors: Option<&WidgetColors>,
        style: Option<&NodeStyle>,
        enabled: bool,
    ) -> Self {
        let c = colors.copied().unwrap_or_default();
        // Text that is not to be seen stays so.
        let ink = |color: Color| match enabled || color.a == 0 {
            true => color,
            false => theme.disabled,
        };
        let styled_background =
            style.is_some_and(|s| s.background.is_some() || s.gradient.is_some());
        Self {
            text: ink(c.text.unwrap_or(theme.text)),
            dim_text: ink(c.text.unwrap_or(theme.dim_text)),
            accent: ink(c.accent.unwrap_or(theme.accent)),
            button: c.background.unwrap_or(if styled_background {
                Color::TRANSPARENT
            } else {
                theme.button
            }),
            button_hover: c.hover.unwrap_or(theme.button_hover),
            button_active: c.active.unwrap_or(theme.button_active),
            track: c.track.unwrap_or(theme.track),
            fill: c.fill.unwrap_or(theme.fill),
            radius: style.map_or(0.0, |s| s.radius),
        }
    }
    /// Like [`crate::Theme::color`], with the node's text override.
    pub(crate) fn color(&self, style: crate::TextStyle) -> Color {
        match style {
            crate::TextStyle::Body | crate::TextStyle::Heading => self.text,
            crate::TextStyle::Small => self.dim_text,
            crate::TextStyle::Dim => self.dim_text.with_alpha(190),
        }
    }
}

/// A colour for each corner of a rectangle, blended in between.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Gradient {
    pub top_left: Color,
    pub top_right: Color,
    pub bottom_left: Color,
    pub bottom_right: Color,
}

impl Gradient {
    /// From the top down.
    pub const fn vertical(top: Color, bottom: Color) -> Self {
        Self {
            top_left: top,
            top_right: top,
            bottom_left: bottom,
            bottom_right: bottom,
        }
    }
    /// From left to right.
    pub const fn horizontal(left: Color, right: Color) -> Self {
        Self {
            top_left: left,
            top_right: right,
            bottom_left: left,
            bottom_right: right,
        }
    }
    /// `[top left, top right, bottom left, bottom right]`, as
    /// `Canvas::gradient_rect` in `quasar-render-2d` takes them.
    pub const fn corners(&self) -> [Color; 4] {
        [
            self.top_left,
            self.top_right,
            self.bottom_left,
            self.bottom_right,
        ]
    }
    /// Whether nothing of it can be seen.
    pub fn is_transparent(&self) -> bool {
        self.corners().iter().all(|color| color.a == 0)
    }
    /// The gradient of `part` when this one covers `whole`.
    pub fn part(&self, whole: Rect, part: Rect) -> Self {
        let at = |x: f32, y: f32| {
            let across = (x - whole.x) / whole.width;
            let down = (y - whole.y) / whole.height;
            self.top_left
                .lerp(self.top_right, across)
                .lerp(self.bottom_left.lerp(self.bottom_right, across), down)
        };
        Self {
            top_left: at(part.x, part.y),
            top_right: at(part.right(), part.y),
            bottom_left: at(part.x, part.bottom()),
            bottom_right: at(part.right(), part.bottom()),
        }
    }
}

/// Per-node visual override.
///
/// A node with a style paints exactly this background, border and corner
/// radius instead of the theme's panel colour. `background: None` is
/// transparent, so a full-screen HUD root can host widgets without covering
/// the scene. Styles also apply behind non-panel widgets.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NodeStyle {
    pub background: Option<Color>,
    /// Painted over `background`: a shaded title bar, a menu that fades out
    /// at one edge.
    pub gradient: Option<Gradient>,
    pub border: Option<Border>,
    /// Corner radius in logical units; 0 draws square corners.
    pub radius: f32,
    /// How all that the node paints itself, widget included, combines with
    /// what is under it. Its children are painted as they say.
    pub blend: crate::Blend,
}

impl NodeStyle {
    /// No background, no border.
    pub const fn transparent() -> Self {
        Self {
            background: None,
            gradient: None,
            border: None,
            radius: 0.0,
            blend: crate::Blend::Alpha,
        }
    }
    pub const fn filled(color: Color) -> Self {
        Self {
            background: Some(color),
            gradient: None,
            border: None,
            radius: 0.0,
            blend: crate::Blend::Alpha,
        }
    }
    /// Only a gradient behind the widget.
    pub const fn shaded(gradient: Gradient) -> Self {
        Self::transparent().with_gradient(gradient)
    }
    pub const fn with_gradient(mut self, gradient: Gradient) -> Self {
        self.gradient = Some(gradient);
        self
    }
    pub const fn with_border(mut self, width: f32, color: Color) -> Self {
        self.border = Some(Border { width, color });
        self
    }
    pub const fn with_radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }
    pub const fn with_blend(mut self, blend: crate::Blend) -> Self {
        self.blend = blend;
        self
    }
}

/// Horizontal spans that cover `rect` with rounded corners of `radius`
/// (physical units). Renderers draw these as plain rectangles, so rounded
/// corners need no shader support. Returns one rectangle when `radius` is 0.
pub fn rounded_rect_spans(rect: Rect, radius: f32) -> Vec<Rect> {
    if !rect.valid() || rect.width <= 0.0 || rect.height <= 0.0 {
        return Vec::new();
    }
    let radius = radius.max(0.0).min(rect.width * 0.5).min(rect.height * 0.5);
    if radius < 0.5 {
        return vec![rect];
    }
    let rows = radius.ceil() as usize;
    let row_height = radius / rows as f32;
    let mut spans = Vec::with_capacity(rows * 2 + 1);
    let inset = |row: usize| {
        // Distance from the corner circle's centre to the row centre.
        let dy = radius - (row as f32 + 0.5) * row_height;
        radius - (radius * radius - dy * dy).max(0.0).sqrt()
    };
    for row in 0..rows {
        let dx = inset(row);
        spans.push(Rect::new(
            rect.x + dx,
            rect.y + row as f32 * row_height,
            rect.width - dx * 2.0,
            row_height,
        ));
    }
    spans.push(Rect::new(
        rect.x,
        rect.y + radius,
        rect.width,
        rect.height - radius * 2.0,
    ));
    for row in 0..rows {
        let dx = inset(row);
        spans.push(Rect::new(
            rect.x + dx,
            rect.bottom() - (row as f32 + 1.0) * row_height,
            rect.width - dx * 2.0,
            row_height,
        ));
    }
    spans.retain(|span| span.width > 0.0 && span.height > 0.0);
    spans
}

/// Spans that cover a `width`-thick border around `rect` with rounded corners.
pub fn rounded_border_spans(rect: Rect, radius: f32, width: f32) -> Vec<Rect> {
    if width <= 0.0 || !rect.valid() {
        return Vec::new();
    }
    let width = width.min(rect.width * 0.5).min(rect.height * 0.5);
    let radius = radius.max(0.0).min(rect.width * 0.5).min(rect.height * 0.5);
    if radius < 0.5 {
        return vec![
            Rect::new(rect.x, rect.y, rect.width, width),
            Rect::new(rect.x, rect.bottom() - width, rect.width, width),
            Rect::new(rect.x, rect.y + width, width, rect.height - width * 2.0),
            Rect::new(
                rect.right() - width,
                rect.y + width,
                width,
                rect.height - width * 2.0,
            ),
        ];
    }
    let outer = rounded_rect_spans(rect, radius);
    let inner_rect = Rect::new(
        rect.x + width,
        rect.y + width,
        rect.width - width * 2.0,
        rect.height - width * 2.0,
    );
    let inner_radius = (radius - width).max(0.0);
    let mut spans = Vec::new();
    for span in outer {
        let middle = span.y + span.height * 0.5;
        let inner = if middle < inner_rect.y || middle > inner_rect.bottom() {
            None
        } else {
            let dy = if middle < inner_rect.y + inner_radius {
                inner_rect.y + inner_radius - middle
            } else if middle > inner_rect.bottom() - inner_radius {
                middle - (inner_rect.bottom() - inner_radius)
            } else {
                0.0
            };
            let dx = if inner_radius > 0.0 && dy > 0.0 {
                inner_radius - (inner_radius * inner_radius - dy * dy).max(0.0).sqrt()
            } else {
                0.0
            };
            Some((inner_rect.x + dx, inner_rect.right() - dx))
        };
        match inner {
            Some((left, right)) if right > left => {
                spans.push(Rect::new(span.x, span.y, left - span.x, span.height));
                spans.push(Rect::new(right, span.y, span.right() - right, span.height));
            }
            _ => spans.push(span),
        }
    }
    spans.retain(|span| span.width > 0.0 && span.height > 0.0);
    spans
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StackDirection {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PanelLayout {
    Stack {
        direction: StackDirection,
        gap: f32,
    },
    Grid {
        columns: u32,
        gap: f32,
    },
    /// A grid with as many equal columns of at least `min_width` logical
    /// units as fit the panel's width, so cards reflow when a window
    /// resizes.
    AutoGrid {
        min_width: f32,
        gap: f32,
    },
    Absolute,
}

impl Default for PanelLayout {
    fn default() -> Self {
        Self::Stack {
            direction: StackDirection::Vertical,
            gap: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UiText {
    pub key: Option<String>,
    pub fallback: String,
}

impl UiText {
    pub fn literal(value: impl Into<String>) -> Self {
        Self {
            key: None,
            fallback: value.into(),
        }
    }
    pub fn keyed(key: impl Into<String>, fallback: impl Into<String>) -> Self {
        Self {
            key: Some(key.into()),
            fallback: fallback.into(),
        }
    }
    pub fn key(key: impl Into<String>) -> Self {
        Self {
            key: Some(key.into()),
            fallback: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Widget {
    Panel {
        layout: PanelLayout,
        padding: Edges,
        clip: bool,
        scrollable: bool,
    },
    Label {
        text: UiText,
        style: TextStyle,
        /// Line breaking. [`LabelWrap::Word`] wraps at the narrowest of the
        /// available width, a fixed/percent item width and `max_width`, and
        /// the label's height grows with its line count during layout.
        wrap: LabelWrap,
        /// Optional wrap limit in logical units.
        max_width: Option<f32>,
    },
    /// Text with inline images and key caps (button prompts such as
    /// "Press \[F\] to open"), laid out in rows and word-wrapped like a
    /// label. See [`RichSpan`].
    RichText {
        spans: Vec<RichSpan>,
        style: TextStyle,
        wrap: LabelWrap,
        /// Optional wrap limit in logical units.
        max_width: Option<f32>,
    },
    Button {
        text: UiText,
        action: Option<ActionId>,
    },
    Slider {
        label: UiText,
        value: f32,
        min: f32,
        max: f32,
        step: f32,
        action: Option<ActionId>,
    },
    Checkbox {
        label: UiText,
        checked: bool,
        action: Option<ActionId>,
    },
    Select {
        label: UiText,
        options: Vec<UiText>,
        selected: usize,
        action: Option<ActionId>,
    },
    Tabs {
        tabs: Vec<UiText>,
        selected: usize,
        action: Option<ActionId>,
    },
    TextInput {
        text: String,
        placeholder: UiText,
        cursor: usize,
        anchor: usize,
        max_len: usize,
        password: bool,
        action: Option<ActionId>,
    },
    /// A number to type or step with the arrow keys, PageUp/PageDown (ten
    /// steps) or its two buttons, kept between `min` and `max`. Enter or
    /// moving focus away takes what is typed and sends [`UiEvent::Changed`]
    /// with a [`UiValue::Number`].
    NumberInput {
        label: UiText,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        /// Digits after the decimal point (0 for whole numbers).
        decimals: u8,
        action: Option<ActionId>,
    },
    /// Text of several lines that wraps at the box's width: typing,
    /// selection, clipboard, and scrolling with the wheel and the caret.
    /// Enter breaks the line; Ctrl+Enter sends [`UiEvent::Submitted`].
    TextArea {
        text: String,
        placeholder: UiText,
        cursor: usize,
        anchor: usize,
        max_len: usize,
        /// Lines it shows when its height is automatic.
        rows: u32,
        action: Option<ActionId>,
    },
    /// A heading that opens and closes the node `body`, usually the panel
    /// after it: make both with [`crate::Ui::add_section`]. A click or Enter
    /// toggles it, Right opens and Left closes, each sending
    /// [`UiEvent::Changed`].
    Section {
        title: UiText,
        open: bool,
        body: Option<NodeId>,
        action: Option<ActionId>,
    },
    /// The handle between two panes, as [`crate::split::SplitPanes`] adds
    /// them. The arrows send [`UiEvent::Changed`] with where it should go,
    /// Enter [`UiEvent::Activated`], and Delete or Backspace
    /// [`UiEvent::Reset`]; it does not move by itself.
    Splitter {
        label: UiText,
        /// [`StackDirection::Horizontal`] between panes side by side.
        direction: StackDirection,
        /// The size of the pane before it, in logical units.
        value: f32,
        min: f32,
        max: f32,
        step: f32,
    },
    /// How much is done. `max` 0 means that nobody knows the total: part of
    /// the bar then moves to and fro ([`crate::Ui::next_change`] says when a
    /// program that sleeps should draw again).
    Progress {
        label: UiText,
        value: f32,
        max: f32,
    },
    Image {
        image: u64,
        source: Option<Rect>,
        size: Vec2,
        /// Multiplied with the picture's colour; white leaves it as it is.
        tint: Color,
    },
    List {
        items: Vec<UiText>,
        selected: usize,
        scroll: usize,
        action: Option<ActionId>,
    },
    Binding {
        label: UiText,
        action: String,
        value: String,
    },
    Spacer,
    /// A cell the game draws itself (an item slot with a 3D item, a model
    /// preview, a map). It takes part in layout at `size` logical units,
    /// clipping, hit testing and, when `focusable`, keyboard focus. It always
    /// reports pointer events ([`UiEvent::PointerPressed`] and friends, with
    /// node-local positions) and appears in the paint list as
    /// [`crate::PaintCommand::Custom`]. `kind` is the game's tag.
    Custom {
        kind: u64,
        size: Vec2,
        focusable: bool,
    },
    /// A list of `rows` rows of `row_height` logical units that only paints
    /// the rows in view, so it stays fast with many thousands of rows. Each
    /// visible row is a [`crate::PaintCommand::ListRow`] slot the game fills;
    /// [`crate::Ui::visible_rows`] says which rows those are. Up/Down,
    /// PageUp/PageDown and Home/End move the selection (emitting
    /// [`UiEvent::Changed`] with the row index); a click selects; Enter or a
    /// double-click fires `action`. The scroll offset lives in
    /// [`crate::UiNode::scroll`]; see [`crate::Ui::scroll_to_row`].
    VirtualList {
        rows: usize,
        row_height: f32,
        selected: Option<usize>,
        action: Option<ActionId>,
    },
}

impl Widget {
    /// A single-line label (explicit `\n` still breaks lines).
    pub fn label(text: UiText, style: TextStyle) -> Self {
        Self::Label {
            text,
            style,
            wrap: LabelWrap::None,
            max_width: None,
        }
    }
    /// A word-wrapped label, optionally limited to `max_width` logical units.
    pub fn wrapped_label(text: UiText, style: TextStyle, max_width: Option<f32>) -> Self {
        Self::Label {
            text,
            style,
            wrap: LabelWrap::Word,
            max_width,
        }
    }

    /// A label cut to at most `lines` lines, ending in "…" when text is
    /// left over.
    pub fn shortened_label(text: UiText, style: TextStyle, lines: u32) -> Self {
        Self::Label {
            text,
            style,
            wrap: LabelWrap::Shorten { lines },
            max_width: None,
        }
    }

    /// Whether the person types text in it.
    pub(crate) fn takes_text(&self) -> bool {
        matches!(
            self,
            Self::TextInput { .. } | Self::TextArea { .. } | Self::NumberInput { .. }
        )
    }

    pub fn focusable(&self) -> bool {
        matches!(
            self,
            Self::Button { .. }
                | Self::Slider { .. }
                | Self::Checkbox { .. }
                | Self::Select { .. }
                | Self::Tabs { .. }
                | Self::TextInput { .. }
                | Self::TextArea { .. }
                | Self::NumberInput { .. }
                | Self::Section { .. }
                | Self::Splitter { .. }
                | Self::List { .. }
                | Self::Binding { .. }
                | Self::VirtualList { .. }
                | Self::Custom {
                    focusable: true,
                    ..
                }
        )
    }
}

use crate::pointer::{ButtonState, DragPayload, Modifiers, PointerButton};
use crate::theme::{Color, TextStyle};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WidgetState {
    pub hovered: bool,
    pub pressed: bool,
    pub hover_t: f32,
    pub focus_t: f32,
    pub press_t: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutEntry {
    pub id: NodeId,
    pub rect: Rect,
    /// Clip for hit testing and children: the parent's clip intersected
    /// with `rect`.
    pub clip: Rect,
    /// Clip the node paints under: `clip`, or the parent's clip when the
    /// node has [`UiNode::paint_overflow`](crate::UiNode::paint_overflow).
    pub paint_clip: Rect,
    /// The parent's clip.
    pub parent_clip: Rect,
    pub layer: Layer,
}

impl LayoutEntry {
    /// Whether any of the node can be seen. Nodes scrolled out of their panel
    /// are laid out but not painted.
    pub fn in_view(&self) -> bool {
        self.paint_clip.width > 0.0 && self.paint_clip.height > 0.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiValue {
    Float(f32),
    /// A [`Widget::NumberInput`]'s value.
    Number(f64),
    Bool(bool),
    UInt(u32),
    Text(String),
}

impl UiValue {
    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Self::Float(value) => Some(*value),
            Self::Number(value) => Some(*value as f32),
            Self::UInt(value) => Some(*value as f32),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Float(value) => Some(f64::from(*value)),
            Self::UInt(value) => Some(f64::from(*value)),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiEvent {
    Pressed(ActionId),
    Changed {
        id: NodeId,
        value: UiValue,
    },
    TextChanged {
        id: NodeId,
        text: String,
    },
    Submitted {
        id: NodeId,
        text: String,
    },
    /// The person let go of a [`Widget::Slider`], or changed it with a key: a
    /// program that writes a file or an undo step for each change does so
    /// now, and not at every [`UiEvent::Changed`] of a drag.
    Settled {
        id: NodeId,
    },
    FocusChanged(Option<NodeId>),
    RebindRequested {
        id: NodeId,
        action: String,
    },
    RebindCaptured {
        id: NodeId,
        action: String,
        value: String,
    },
    Cancelled,
    /// A pointer button went down on a node that reports pointer events
    /// ([`Widget::Custom`] nodes and nodes given
    /// [`crate::Ui::set_pointer_events`]). `position` is node-local, in
    /// physical units; `clicks` counts quick repeated presses (2 for a
    /// double-click).
    PointerPressed {
        id: NodeId,
        button: PointerButton,
        position: Vec2,
        modifiers: Modifiers,
        clicks: u32,
    },
    /// The button released after a [`UiEvent::PointerPressed`] on `id`;
    /// `inside` says whether the pointer is still over the node.
    PointerReleased {
        id: NodeId,
        button: PointerButton,
        position: Vec2,
        modifiers: Modifiers,
        inside: bool,
    },
    /// The second press of a double-click (on pointer-event nodes, lists and
    /// virtual lists).
    DoubleClicked {
        id: NodeId,
        button: PointerButton,
        position: Vec2,
        modifiers: Modifiers,
    },
    /// The pointer moved while a button pressed on `id` is held.
    Dragged {
        id: NodeId,
        button: PointerButton,
        position: Vec2,
        delta: Vec2,
        modifiers: Modifiers,
    },
    /// Scrolling over a pointer-event node, in lines. A touchpad gives small
    /// parts of them ([`Ui::scroll_lines`](crate::Ui::scroll_lines)); for
    /// whole steps, use [`WheelSteps`](crate::WheelSteps).
    Scrolled {
        id: NodeId,
        delta: Vec2,
        position: Vec2,
        modifiers: Modifiers,
    },
    HoverEnter {
        id: NodeId,
    },
    HoverLeave {
        id: NodeId,
    },
    /// A key for a focused list with rows of widgets
    /// ([`crate::data_list::DataList`]).
    RowKey {
        id: NodeId,
        key: crate::RowKey,
        modifiers: Modifiers,
    },
    /// A focused [`Widget::Custom`] or [`Widget::Splitter`] was activated from
    /// the keyboard, or a [`Widget::Button`] without an action was pressed in
    /// any way.
    Activated {
        id: NodeId,
    },
    /// Delete or Backspace on a focused [`Widget::Splitter`].
    Reset {
        id: NodeId,
    },
    /// A screen reader selected text in a cell with
    /// [`crate::Ui::set_access_text`], or moved its cursor.
    TextSelected {
        id: NodeId,
        anchor: crate::AccessTextPlace,
        focus: crate::AccessTextPlace,
    },
    /// The pointer moved far enough with a button held on a drag source, or a
    /// click or a key picked it up ([`crate::Ui::set_click_to_carry`]).
    DragStarted {
        source: NodeId,
        payload: DragPayload,
        button: PointerButton,
        modifiers: Modifiers,
    },
    /// The drag entered an accepting drop target. Entering targets one after
    /// another reports each in order.
    DragEntered {
        target: NodeId,
        payload: DragPayload,
    },
    DragLeft {
        target: NodeId,
        payload: DragPayload,
    },
    /// The button was released, or a click or a key put down what was
    /// `carried` ([`crate::DragState::carried`]). `target` is the accepting
    /// target there, if any; `path` lists every accepting target entered, in
    /// order.
    Dropped {
        source: NodeId,
        target: Option<NodeId>,
        payload: DragPayload,
        /// The one that put it down.
        button: PointerButton,
        path: Vec<NodeId>,
        /// Where, in physical units. With a key it is the middle of the
        /// target.
        position: Vec2,
        modifiers: Modifiers,
        carried: bool,
    },
    /// Escape or removal of the source ended the drag. When the window loses
    /// focus the button counts as released: that is a [`UiEvent::Dropped`].
    DragCancelled {
        source: NodeId,
        payload: DragPayload,
    },
}

#[derive(Clone, Debug, Default)]
pub struct UiInput {
    pub pointer: Option<Vec2>,
    pub primary_down: bool,
    pub primary_pressed: bool,
    pub primary_released: bool,
    /// Lines, as mouse wheels count them. Up is positive.
    pub scroll: Vec2,
    /// Physical pixels, as touchpads count them, besides `scroll` and not
    /// instead of it. Down for the fingers is positive, and moves the contents
    /// down with them.
    pub scroll_pixels: Vec2,
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub next: bool,
    pub previous: bool,
    pub activate: bool,
    pub cancel: bool,
    pub text: String,
    pub backspace: bool,
    pub delete: bool,
    pub home: bool,
    pub end: bool,
    pub shift: bool,
    /// Text that an input method is still composing: painted at the caret, not
    /// yet part of the field's text.
    pub preedit: String,
    /// Preedit cursor as a character index.
    pub preedit_cursor: usize,
    pub select_all: bool,
    /// The other pointer buttons (the primary button keeps its
    /// `primary_*` fields).
    pub secondary: ButtonState,
    pub middle: ButtonState,
    pub back: ButtonState,
    pub forward: ButtonState,
    /// Modifiers held this frame. `shift` above is kept for older callers;
    /// either sets Shift.
    pub modifiers: Modifiers,
    /// Copy, cut and paste requests (Ctrl+C, Ctrl+X, Ctrl+V) for the focused
    /// text field, served through [`crate::Ui::set_clipboard`].
    pub copy: bool,
    pub cut: bool,
    pub paste: bool,
    /// Undo and redo (Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y) in the focused text
    /// field.
    pub undo: bool,
    pub redo: bool,
    pub page_up: bool,
    pub page_down: bool,
    /// Requests from assistive technology this frame (see
    /// [`crate::access`]), handled like the matching key or click.
    pub access: Vec<crate::AccessRequest>,
}

impl UiInput {
    /// A button's state; the primary button reads the `primary_*` fields.
    pub fn button(&self, button: PointerButton) -> ButtonState {
        match button {
            PointerButton::Primary => ButtonState {
                down: self.primary_down,
                pressed: self.primary_pressed,
                released: self.primary_released,
            },
            PointerButton::Secondary => self.secondary,
            PointerButton::Middle => self.middle,
            PointerButton::Back => self.back,
            PointerButton::Forward => self.forward,
        }
    }
    /// Sets a button's state.
    pub fn with_button(mut self, button: PointerButton, state: ButtonState) -> Self {
        match button {
            PointerButton::Primary => {
                self.primary_down = state.down;
                self.primary_pressed = state.pressed;
                self.primary_released = state.released;
            }
            PointerButton::Secondary => self.secondary = state,
            PointerButton::Middle => self.middle = state,
            PointerButton::Back => self.back = state,
            PointerButton::Forward => self.forward = state,
        }
        self
    }
    pub fn with_modifiers(mut self, modifiers: Modifiers) -> Self {
        self.modifiers = modifiers;
        self
    }
    /// Modifiers including the legacy `shift` flag.
    pub fn active_modifiers(&self) -> Modifiers {
        let mut modifiers = self.modifiers;
        modifiers.shift |= self.shift;
        modifiers
    }
    pub fn with_pointer(mut self, x: f32, y: f32) -> Self {
        self.pointer = Some(Vec2::new(x, y));
        self
    }
    pub fn pressed(mut self) -> Self {
        self.primary_pressed = true;
        self.primary_down = true;
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct UiFrame {
    pub events: Vec<UiEvent>,
    pub focus: Option<NodeId>,
    pub consumed: bool,
    pub consumed_pointer: bool,
    pub consumed_keyboard: bool,
    pub consumed_text: bool,
    pub modal: bool,
    pub capturing: bool,
    /// Modifiers in effect for this frame's events.
    pub modifiers: Modifiers,
}

/// Where the lines of a [`Widget::TextArea`] may break.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum WrapRules {
    /// After spaces, and between any two code points of a word that is wider
    /// than the box.
    #[default]
    Spaces,
    /// By the rules of Unicode for all languages, and never inside a
    /// character made of several code points. Needs the feature `text`;
    /// without it this is [`Self::Spaces`].
    Unicode,
}

pub trait TextMeasure {
    /// Returns the physical text extent for a physical font size.
    fn measure(&self, text: &str, size: f32) -> Vec2;

    /// Measures with a semantic style. Bitmap and monospace implementations
    /// can ignore the style; shaped text uses it for family and weight.
    fn measure_style(&self, text: &str, _style: TextStyle, size: f32) -> Vec2 {
        self.measure(text, size)
    }

    /// Measures a run with a look of its own. Implementations that show no
    /// looks can leave this out; bold and italic letters are often wider.
    fn measure_look(&self, text: &str, style: TextStyle, _look: TextLook, size: f32) -> Vec2 {
        self.measure_style(text, style, size)
    }

    /// Returns the character index nearest to a horizontal layout position, or
    /// `None` when the implementation has no shaped hit-testing.
    fn caret_index(&self, _text: &str, _style: TextStyle, _size: f32, _x: f32) -> Option<usize> {
        None
    }

    /// Returns the horizontal caret position for a character index, or `None`.
    fn caret_x(&self, _text: &str, _style: TextStyle, _size: f32, _index: usize) -> Option<f32> {
        None
    }

    /// Previous editing boundary (grapheme cluster where supported).
    fn previous_boundary(&self, text: &str, index: usize) -> usize {
        index.min(text.chars().count()).saturating_sub(1)
    }

    /// Next editing boundary (grapheme cluster where supported).
    fn next_boundary(&self, text: &str, index: usize) -> usize {
        (index + 1).min(text.chars().count())
    }

    /// How the lines of a [`Widget::TextArea`] break. A measure that shapes
    /// text answers [`WrapRules::Unicode`].
    fn wrap_rules(&self) -> WrapRules {
        WrapRules::Spaces
    }

    /// The parts of one line that hold the characters `start..end`, each as
    /// its left edge and width. Text that mixes writing directions can have
    /// several.
    fn selection_spans(
        &self,
        text: &str,
        style: TextStyle,
        size: f32,
        start: usize,
        end: usize,
    ) -> Vec<(f32, f32)> {
        let x_of = |index| crate::line::line_caret_x(self, text, style, size, index);
        let (from, to) = (x_of(start), x_of(end));
        vec![(from, to - from)]
    }

    /// Breaks `text` into lines no wider than `max_width` (physical units).
    /// The default is greedy word wrapping over [`Self::measure_style`], which
    /// suits bitmap and monospace measures; shaped measures override it.
    fn wrap_lines(&self, text: &str, style: TextStyle, size: f32, max_width: f32) -> Vec<String> {
        wrap_greedy(text, max_width, |part| {
            self.measure_style(part, style, size).x
        })
    }

    /// Extent of `text` wrapped at `max_width` (physical units).
    fn measure_wrapped(&self, text: &str, style: TextStyle, size: f32, max_width: f32) -> Vec2 {
        let lines = self.wrap_lines(text, style, size, max_width);
        let line_height = self.measure_style("M", style, size).y.max(0.0);
        let width = lines
            .iter()
            .map(|line| self.measure_style(line, style, size).x)
            .fold(0.0, f32::max);
        Vec2::new(width, line_height * lines.len().max(1) as f32)
    }
}

/// Greedy word wrapping with a caller-supplied width function.
///
/// Explicit `\n` always breaks. Runs of spaces between words collapse to the
/// single space measured with the next word; a word wider than `max_width`
/// is split between characters so no line overflows unless one character
/// alone is wider than the limit. Non-finite or non-positive limits disable
/// wrapping.
pub fn wrap_greedy(text: &str, max_width: f32, width: impl Fn(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        if !max_width.is_finite() || max_width <= 0.0 {
            lines.push(paragraph.to_owned());
            continue;
        }
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if width(&candidate) <= max_width {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            if width(word) <= max_width {
                line = word.to_owned();
                continue;
            }
            for ch in word.chars() {
                let mut next = line.clone();
                next.push(ch);
                if !line.is_empty() && width(&next) > max_width {
                    lines.push(std::mem::take(&mut line));
                    line.push(ch);
                } else {
                    line = next;
                }
            }
        }
        lines.push(line);
    }
    lines
}

pub struct MonospaceMeasure;

impl TextMeasure for MonospaceMeasure {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        Vec2::new(text.chars().count() as f32 * size * 0.6, size)
    }
}
