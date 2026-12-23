//! A colour picker: a square of shades, a bar of hues, a bar for how solid
//! it is, and fields for a `#rrggbb` code and the strength.
//!
//! Colours are linear RGB or RGBA numbers, as renderers take them; they are
//! shown and typed in sRGB, as on screen. A colour that gives off light may
//! be stronger than 1: [`ColorPicker`] keeps that strength apart, so picking
//! another colour keeps it.
use crate::math::{Edges, Rect, Vec2};
use crate::widget::*;
use crate::{Anchor, Color, Gradient, PointerButton, TextStyle, Ui, UiResult};

/// Height of the hue and alpha bars, in logical units.
const BAR: f32 = 16.0;
const GAP: f32 = 6.0;
/// Size of the ring in the square, in logical units.
const RING: f32 = 11.0;

/// `[r, g, b]` or `[r, g, b, a]` in linear numbers as a colour to paint;
/// stronger ones than 1 as their hue.
pub fn shown(linear: &[f32]) -> Color {
    let at = |i: usize| linear.get(i).copied().unwrap_or(0.0).max(0.0);
    let peak = at(0).max(at(1)).max(at(2)).max(1.0);
    let byte = |i: usize| (to_srgb(at(i) / peak) * 255.0).round() as u8;
    let alpha = linear.get(3).copied().unwrap_or(1.0).clamp(0.0, 1.0);
    Color::rgba(byte(0), byte(1), byte(2), (alpha * 255.0).round() as u8)
}

fn to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn to_linear(v: f32) -> f32 {
    if v <= 0.040_45 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Hue, saturation and value, each 0 to 1, from sRGB. A grey has no hue and
/// black no saturation; `was` lends them.
fn to_hsv([r, g, b]: [f32; 3], was: [f32; 3]) -> [f32; 3] {
    let max = r.max(g).max(b);
    let range = max - r.min(g).min(b);
    if max <= 0.0 {
        return [was[0], was[1], 0.0];
    }
    if range <= 1e-6 {
        return [was[0], 0.0, max];
    }
    let sixth = if max == r {
        ((g - b) / range).rem_euclid(6.0)
    } else if max == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    [sixth / 6.0, range / max, max]
}

fn from_hsv([hue, saturation, value]: [f32; 3]) -> [f32; 3] {
    [5.0, 3.0, 1.0].map(|n: f32| {
        let k = (n + hue * 6.0) % 6.0;
        value - value * saturation * k.min(4.0 - k).clamp(0.0, 1.0)
    })
}

fn color(srgb: [f32; 3]) -> Color {
    let [r, g, b] = srgb.map(|v| (v * 255.0).round() as u8);
    Color::rgb(r, g, b)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Part {
    Square,
    Hue,
    Alpha,
}

/// See the module docs. Keep it while the picker is open, build it into a
/// panel with [`ColorPicker::build`] and hand it the events.
#[derive(Clone, Debug)]
pub struct ColorPicker {
    hsv: [f32; 3],
    alpha: Option<f32>,
    strength: f32,
    parts: Vec<(Part, NodeId)>,
    code: Option<NodeId>,
    strength_field: Option<NodeId>,
}

impl ColorPicker {
    /// A picker for linear `[r, g, b]` or `[r, g, b, a]`.
    pub fn new(linear: &[f32]) -> Self {
        let mut out = Self {
            hsv: [0.0; 3],
            alpha: None,
            strength: 1.0,
            parts: Vec::new(),
            code: None,
            strength_field: None,
        };
        out.set(linear);
        out
    }

    /// Shows another colour, such as one typed elsewhere.
    pub fn set(&mut self, linear: &[f32]) {
        if self.color().len() == linear.len()
            && (self.color().iter().zip(linear)).all(|(a, b)| (a - b).abs() < 1e-3)
        {
            return;
        }
        let at = |i: usize| linear.get(i).copied().unwrap_or(0.0).max(0.0);
        let rgb = [at(0), at(1), at(2)];
        self.strength = rgb.iter().copied().fold(1.0, f32::max);
        self.hsv = to_hsv(rgb.map(|v| to_srgb(v / self.strength)), self.hsv);
        self.alpha = linear.get(3).map(|a| a.clamp(0.0, 1.0));
    }

    /// The colour in linear numbers, as many as it was made with.
    pub fn color(&self) -> Vec<f32> {
        let rgb = from_hsv(self.hsv).map(|v| to_linear(v) * self.strength);
        let round = |v: f32| (v * 1e4).round() / 1e4;
        rgb.into_iter().chain(self.alpha).map(round).collect()
    }

    /// The colour as `#rrggbb`, without its strength.
    pub fn code(&self) -> String {
        let c = color(from_hsv(self.hsv));
        format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
    }

    /// The height it takes at `width`, with rows of `row` for the fields.
    pub fn height(&self, width: f32, row: f32) -> f32 {
        let bars = if self.alpha.is_some() { 2.0 } else { 1.0 };
        width * 0.7 + bars * (BAR + GAP) + 2.0 * (row + GAP)
    }

    /// Adds the picker to `parent`, a vertical stack, `width` wide.
    pub fn build(&mut self, ui: &mut Ui, parent: NodeId, width: f32, row: f32) -> UiResult<()> {
        self.parts.clear();
        let [hue, saturation, value] = self.hsv;
        let pure = color(from_hsv([hue, 1.0, 1.0]));
        // The square: white to the hue, and black from below.
        let size = Vec2::new(width, width * 0.7);
        let square = area(ui, parent, size)?;
        let white = Gradient::horizontal(Color::rgb(255, 255, 255), pure);
        shade(ui, square, 0.0, size, white)?;
        let black = Color::rgba(0, 0, 0, 0);
        let dark = Gradient::vertical(black, black.with_alpha(255));
        shade(ui, square, 0.0, size, dark)?;
        let ring = LayoutItem::size(Length::Fixed(RING), Length::Fixed(RING)).with_offset(
            Vec2::new(saturation * size.x, (1.0 - value) * size.y)
                - Vec2::new(RING * 0.5, RING * 0.5),
        );
        let ring = ui.add_child(square, panel(PanelLayout::Absolute), ring)?;
        let edge = if value > 0.6 && saturation < 0.6 {
            Color::rgb(20, 20, 20)
        } else {
            Color::rgb(255, 255, 255)
        };
        let style = NodeStyle::filled(color(from_hsv(self.hsv)));
        let style = style.with_border(2.0, edge).with_radius(RING * 0.5);
        ui.set_style(ring, Some(style))?;
        self.touch(ui, square, Part::Square, size)?;

        let size = Vec2::new(width, BAR);
        let bar = area(ui, parent, size)?;
        for i in 0..6 {
            let at = |i: i32| color(from_hsv([i as f32 / 6.0, 1.0, 1.0]));
            let sixth = Vec2::new(width / 6.0, BAR);
            let part = Gradient::horizontal(at(i), at(i + 1));
            shade(ui, bar, sixth.x * i as f32, sixth, part)?;
        }
        mark(ui, bar, hue * width)?;
        self.touch(ui, bar, Part::Hue, size)?;
        if let Some(alpha) = self.alpha {
            let bar = area(ui, parent, size)?;
            let solid = color(from_hsv(self.hsv));
            let back = ui.theme().background;
            shade(ui, bar, 0.0, size, Gradient::horizontal(back, solid))?;
            mark(ui, bar, alpha * width)?;
            self.touch(ui, bar, Part::Alpha, size)?;
        }

        let code = self.code();
        let label = UiText::keyed("picker.code", "Code");
        self.code = Some(field(ui, parent, label, &code, "picker:code", row)?);
        let strength = format!("{}", (self.strength * 1e3).round() / 1e3);
        let key = "picker:strength";
        let label = UiText::keyed("picker.strength", "Strength");
        self.strength_field = Some(field(ui, parent, label, &strength, key, row)?);
        Ok(())
    }

    /// The part to press on over the whole of `parent`.
    fn touch(&mut self, ui: &mut Ui, parent: NodeId, part: Part, size: Vec2) -> UiResult<()> {
        let touch = Widget::Custom {
            kind: crate::property::DRAG_HANDLE_KIND,
            size,
            focusable: false,
        };
        let id = ui.add_child(parent, touch, LayoutItem::fill())?;
        ui.set_key(id, Some(format!("picker:{part:?}")))?;
        self.parts.push((part, id));
        Ok(())
    }

    /// The node of the `#rrggbb` field, once built.
    pub fn code_node(&self) -> Option<NodeId> {
        self.code
    }

    /// The node of the strength field, once built.
    pub fn strength_node(&self) -> Option<NodeId> {
        self.strength_field
    }

    /// Takes an event of the `ui` it was built into. Returns whether the
    /// change is final (a release, a typed field) when it changes the
    /// colour, and the text that is no colour as an error.
    pub fn handle(&mut self, ui: &Ui, event: &UiEvent) -> Option<Result<bool, String>> {
        let (id, position, last) = match event {
            UiEvent::PointerPressed {
                id,
                position,
                button: PointerButton::Primary,
                ..
            }
            | UiEvent::Dragged {
                id,
                position,
                button: PointerButton::Primary,
                ..
            } => (id, *position, false),
            UiEvent::PointerReleased {
                id,
                position,
                button: PointerButton::Primary,
                ..
            } => (id, *position, true),
            UiEvent::Submitted { id, text } if Some(*id) == self.code => {
                return Some(self.take_code(text).map(|()| true));
            }
            UiEvent::Submitted { id, text } if Some(*id) == self.strength_field => {
                let strength = text.trim().parse::<f32>().ok();
                let Some(strength) = strength.filter(|v| v.is_finite() && *v > 0.0) else {
                    return Some(Err(format!("'{text}' is not a strength above 0")));
                };
                self.strength = strength;
                return Some(Ok(true));
            }
            _ => return None,
        };
        let (part, _) = self.parts.iter().find(|(_, node)| node == id)?;
        let rect: Rect = ui.layout_entries().iter().find(|e| e.id == *id)?.rect;
        let x = (position.x / rect.width.max(1.0)).clamp(0.0, 1.0);
        let y = (position.y / rect.height.max(1.0)).clamp(0.0, 1.0);
        match part {
            Part::Square => (self.hsv[1], self.hsv[2]) = (x, 1.0 - y),
            Part::Hue => self.hsv[0] = x,
            Part::Alpha => self.alpha = Some(x),
        }
        Some(Ok(last))
    }

    /// Takes `#rrggbb`, `#rrggbbaa` or `#rgb`, with or without the `#`.
    fn take_code(&mut self, text: &str) -> Result<(), String> {
        let wrong = || format!("'{text}' is not a colour like #ffcc00");
        let digits: Option<Vec<u32>> = (text.trim().trim_start_matches('#').chars())
            .map(|c| c.to_digit(16))
            .collect();
        let digits = digits.ok_or_else(wrong)?;
        let bytes: Vec<f32> = match digits.len() {
            3 => digits.iter().map(|d| (d * 17) as f32 / 255.0).collect(),
            6 | 8 => (digits.chunks(2))
                .map(|d| (d[0] * 16 + d[1]) as f32 / 255.0)
                .collect(),
            _ => return Err(wrong()),
        };
        self.hsv = to_hsv([bytes[0], bytes[1], bytes[2]], self.hsv);
        if let (Some(alpha), Some(typed)) = (&mut self.alpha, bytes.get(3)) {
            *alpha = *typed;
        }
        Ok(())
    }
}

fn panel(layout: PanelLayout) -> Widget {
    Widget::Panel {
        layout,
        padding: Edges::ZERO,
        clip: false,
        scrollable: false,
    }
}

fn area(ui: &mut Ui, parent: NodeId, size: Vec2) -> UiResult<NodeId> {
    let mut item = LayoutItem::size(Length::Fixed(size.x), Length::Fixed(size.y));
    item.margin.bottom = GAP;
    let area = ui.add_child(parent, panel(PanelLayout::Absolute), item)?;
    ui.set_style(area, Some(NodeStyle::transparent()))?;
    Ok(area)
}

fn shade(ui: &mut Ui, parent: NodeId, x: f32, size: Vec2, gradient: Gradient) -> UiResult<()> {
    let item = LayoutItem::size(Length::Fixed(size.x), Length::Fixed(size.y));
    let item = item.with_offset(Vec2::new(x, 0.0));
    let part = ui.add_child(parent, panel(PanelLayout::Absolute), item)?;
    ui.set_style(part, Some(NodeStyle::shaded(gradient)))
}

/// A line across a bar.
fn mark(ui: &mut Ui, bar: NodeId, x: f32) -> UiResult<()> {
    let item = LayoutItem::size(Length::Fixed(4.0), Length::Fixed(BAR + 4.0));
    let item = item.with_offset(Vec2::new(x - 2.0, -2.0));
    let line = ui.add_child(bar, panel(PanelLayout::Absolute), item)?;
    let style = NodeStyle::filled(Color::rgb(255, 255, 255));
    ui.set_style(line, Some(style.with_border(1.0, Color::rgb(20, 20, 20))))
}

fn field(
    ui: &mut Ui,
    parent: NodeId,
    label: UiText,
    text: &str,
    key: &str,
    row: f32,
) -> UiResult<NodeId> {
    let layout = PanelLayout::Stack {
        direction: StackDirection::Horizontal,
        gap: 4.0,
    };
    let mut item = LayoutItem::size(Length::Fill, Length::Fixed(row));
    item.margin.bottom = GAP;
    let line = ui.add_child(parent, panel(layout), item)?;
    ui.set_style(line, Some(NodeStyle::transparent()))?;
    let label = Widget::label(label, TextStyle::Small);
    let item = LayoutItem::size(Length::Fixed(64.0), Length::Fixed(row));
    ui.add_child(line, label, item.with_anchor(Anchor::Left))?;
    let input = Widget::TextInput {
        text: text.to_owned(),
        placeholder: UiText::literal(""),
        cursor: text.len(),
        anchor: text.len(),
        max_len: 16,
        password: false,
        action: None,
    };
    let input = ui.add_child(line, input, LayoutItem::fill())?;
    ui.set_key(input, Some(key.to_owned()))?;
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Layer, MonospaceMeasure, Theme, UiInput};

    fn near(a: &[f32], b: &[f32]) {
        assert_eq!(a.len(), b.len());
        let same = a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-3);
        assert!(same, "{a:?} is not {b:?}");
    }

    #[test]
    fn colours_come_back_as_they_went_in() {
        for c in [
            vec![1.0, 0.85, 0.1, 1.0],
            vec![0.0, 0.0, 0.0],
            vec![0.2, 0.2, 0.2],
            vec![0.05, 0.4, 0.9, 0.5],
            vec![4.0, 2.0, 0.5],
        ] {
            near(&ColorPicker::new(&c).color(), &c);
        }
        assert_eq!(ColorPicker::new(&[1.0, 0.0, 0.0]).code(), "#ff0000");
        assert_eq!(shown(&[8.0, 0.0, 0.0]), Color::rgb(255, 0, 0));
    }

    #[test]
    fn it_is_picked_by_hand_and_by_code() {
        let mut picker = ColorPicker::new(&[2.0, 0.0, 0.0, 1.0]);
        let mut ui = Ui::new(Theme::modern());
        let stack = PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap: 0.0,
        };
        let root = ui.add_root(panel(stack), LayoutItem::fill(), Layer::Normal, false);
        picker.build(&mut ui, root, 200.0, 24.0).unwrap();
        let window = Rect::new(0.0, 0.0, 300.0, 400.0);
        let press = |ui: &mut Ui, picker: &mut ColorPicker, at: Vec2, down: bool| {
            let input = UiInput {
                pointer: Some(at),
                primary_down: down,
                primary_pressed: down,
                primary_released: !down,
                ..UiInput::default()
            };
            let frame = ui.update(&input, window, 1.0, Edges::ZERO, &MonospaceMeasure, 0.0);
            let results = frame.events.iter().filter_map(|e| picker.handle(ui, e));
            results.last()
        };
        // A third of the way along the hues is green; the strength stays.
        let bar = Vec2::new(200.0 / 3.0, 140.0 + GAP + 8.0);
        assert_eq!(press(&mut ui, &mut picker, bar, true), Some(Ok(false)));
        near(&picker.color(), &[0.0, 2.0, 0.0, 1.0]);
        assert_eq!(press(&mut ui, &mut picker, bar, false), Some(Ok(true)));
        // Another button does nothing.
        let hues = picker.parts.iter().find(|(part, _)| *part == Part::Hue);
        let right = UiEvent::PointerPressed {
            id: hues.unwrap().1,
            button: PointerButton::Secondary,
            position: Vec2::ZERO,
            modifiers: Default::default(),
            clicks: 1,
        };
        assert_eq!(picker.handle(&ui, &right), None);
        near(&picker.color(), &[0.0, 2.0, 0.0, 1.0]);
        // The top left corner is white.
        press(&mut ui, &mut picker, Vec2::new(0.0, 0.0), true);
        near(&picker.color(), &[2.0, 2.0, 2.0, 1.0]);

        let code = picker.code_node().unwrap();
        let typed = |text: &str| UiEvent::Submitted {
            id: code,
            text: text.into(),
        };
        assert!(picker.handle(&ui, &typed("blue")).unwrap().is_err());
        assert_eq!(picker.handle(&ui, &typed("0000ff80")), Some(Ok(true)));
        near(&picker.color(), &[0.0, 0.0, 2.0, 0.502]);
    }
}
